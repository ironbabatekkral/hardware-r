//! Fan speeds from the BIOS interface of HP gaming laptops (Omen, Victus).
//! Windows only lets administrators call it.
//!
//! The only thing ever set is the maximum speed switch. Setting a speed (0x2E) is
//! left out on purpose: on a Victus 8A22 a level of 0 stops the fans instead of
//! returning them to the BIOS.

use crate::settings::read_string;
use std::ffi::c_void;
use std::time::{Duration, Instant};
use windows::Win32::System::Com::*;
use windows::Win32::System::Registry::HKEY_LOCAL_MACHINE;
use windows::Win32::System::Rpc::{RPC_C_AUTHN_WINNT, RPC_C_AUTHZ_NONE};
use windows::Win32::System::Variant::*;
use windows::Win32::System::Wmi::*;
use windows::core::{BSTR, Error, HSTRING, IUnknown, Interface, PCWSTR, Result, w};

const GAMING: i32 = 0x20008;
/// Both fans at once, in hundreds of rpm.
const FAN_LEVELS: i32 = 0x2D;
/// One fan, in rpm. Older models answer only this.
const FAN_SPEED: i32 = 0x11;
const GET_MAX: i32 = 0x26;
const SET_MAX: i32 = 0x27;

pub fn supported() -> bool {
    read_string(
        HKEY_LOCAL_MACHINE,
        w!("HARDWARE\\DESCRIPTION\\System\\BIOS"),
        w!("SystemManufacturer"),
    )
    .is_some_and(|maker| maker == "HP" || maker == "Hewlett-Packard")
}

/// A BIOS method, named after the number of bytes it returns.
struct Method {
    name: &'static str,
    signature: IWbemClassObject,
}

pub struct Fans {
    services: IWbemServices,
    read: Method,
    write: Method,
    request: IWbemClassObject,
    path: BSTR,
}

impl Fans {
    pub fn open() -> Result<Self> {
        unsafe {
            // Keeps COM alive for every thread the sampler may run on.
            CoIncrementMTAUsage()?;
            let locator: IWbemLocator = CoCreateInstance(&WbemLocator, None, CLSCTX_INPROC_SERVER)?;
            let none = BSTR::new();
            let services = locator.ConnectServer(
                &BSTR::from("root\\wmi"),
                &none,
                &none,
                &none,
                0,
                &none,
                None,
            )?;
            CoSetProxyBlanket(
                &services,
                RPC_C_AUTHN_WINNT,
                RPC_C_AUTHZ_NONE,
                PCWSTR::null(),
                RPC_C_AUTHN_LEVEL_CALL,
                RPC_C_IMP_LEVEL_IMPERSONATE,
                None,
                EOAC_NONE,
            )?;

            let bios = class(&services, "hpqBIntM")?;
            let method = |name: &'static str| {
                let mut signature = None;
                bios.GetMethod(
                    &HSTRING::from(name),
                    0,
                    &mut signature,
                    std::ptr::null_mut(),
                )?;
                signature
                    .map(|signature| Method { name, signature })
                    .ok_or_else(Error::empty)
            };
            let read = method("hpqBIOSInt128")?;
            let write = method("hpqBIOSInt0")?;
            let request = class(&services, "hpqBDataIn")?.SpawnInstance(0)?;

            let instances = services.CreateInstanceEnum(
                &BSTR::from("hpqBIntM"),
                WBEM_FLAG_FORWARD_ONLY | WBEM_FLAG_RETURN_IMMEDIATELY,
                None,
            )?;
            let mut found = [None];
            let mut count = 0;
            instances.Next(WBEM_INFINITE, &mut found, &mut count).ok()?;
            let [Some(instance)] = found else {
                return Err(Error::empty());
            };
            let path = BSTR::try_from(&get(&instance, w!("__PATH"))?)?;
            Ok(Self {
                services,
                read,
                write,
                request,
                path,
            })
        }
    }

    /// Speed of the CPU and GPU fan in rpm.
    pub fn read(&self) -> Result<[u32; 2]> {
        let levels = self.query(FAN_LEVELS, 0);
        if let Ok(data) = &levels
            && (data[0] != 0 || data[1] != 0)
        {
            return Ok([data[0], data[1]].map(|level| u32::from(level) * 100));
        }
        let speed = |fan| {
            self.query(FAN_SPEED, fan)
                .map(|data| u32::from(u16::from_be_bytes([data[2], data[3]])))
        };
        match (speed(0), speed(1)) {
            (Ok(cpu), Ok(gpu)) => Ok([cpu, gpu]),
            // The levels were readable and zero: the fans are standing still.
            _ => levels.map(|_| [0, 0]),
        }
    }

    pub fn is_max(&self) -> Result<bool> {
        self.query(GET_MAX, 0).map(|data| data[0] != 0)
    }

    /// Off returns the fans to the automatic control of the BIOS.
    pub fn set_max(&self, on: bool) -> Result<()> {
        self.call(&self.write, SET_MAX, u8::from(on)).map(|_| ())
    }

    fn query(&self, kind: i32, argument: u8) -> Result<[u8; 128]> {
        let reply = self.call(&self.read, kind, argument)?;
        let mut data = [0u8; 128];
        unsafe {
            VariantToBuffer(
                &get(&reply, w!("Data"))?,
                data.as_mut_ptr() as *mut c_void,
                data.len() as u32,
            )?;
        }
        Ok(data)
    }

    fn call(&self, method: &Method, kind: i32, argument: u8) -> Result<IWbemClassObject> {
        unsafe {
            put(&self.request, w!("Sign"), &buffer(b"SECU")?)?;
            put(&self.request, w!("Command"), &GAMING.into())?;
            put(&self.request, w!("CommandType"), &kind.into())?;
            put(&self.request, w!("Size"), &4i32.into())?;
            put(
                &self.request,
                w!("hpqBData"),
                &buffer(&[argument, 0, 0, 0])?,
            )?;
            let input = method.signature.SpawnInstance(0)?;
            put(
                &input,
                w!("InData"),
                &VARIANT::from(self.request.cast::<IUnknown>()?),
            )?;

            let mut output = None;
            self.services.ExecMethod(
                &self.path,
                &BSTR::from(method.name),
                WBEM_GENERIC_FLAG_TYPE(0),
                None,
                &input,
                Some(&mut output),
                None,
            )?;
            let output = output.ok_or_else(Error::empty)?;
            let reply: IWbemClassObject =
                IUnknown::try_from(&get(&output, w!("OutData"))?)?.cast()?;
            if VariantToUInt32(&get(&reply, w!("rwReturnCode"))?)? != 0 {
                return Err(Error::empty());
            }
            Ok(reply)
        }
    }
}

fn class(services: &IWbemServices, name: &str) -> Result<IWbemClassObject> {
    let mut object = None;
    unsafe {
        services.GetObject(
            &BSTR::from(name),
            WBEM_GENERIC_FLAG_TYPE(0),
            None,
            Some(&mut object),
            None,
        )?;
    }
    object.ok_or_else(Error::empty)
}

fn get(object: &IWbemClassObject, name: PCWSTR) -> Result<VARIANT> {
    let mut value = VARIANT::default();
    unsafe { object.Get(name, 0, &mut value, None, None)? };
    Ok(value)
}

fn put(object: &IWbemClassObject, name: PCWSTR, value: &VARIANT) -> Result<()> {
    unsafe { object.Put(name, 0, value, 0) }
}

fn buffer(bytes: &[u8]) -> Result<VARIANT> {
    unsafe { InitVariantFromBuffer(bytes.as_ptr() as *const c_void, bytes.len() as u32) }
}

/// Turns full speed on when the machine runs hot and off once it has cooled.
#[derive(Default)]
pub struct HeatGuard {
    pub active: bool,
    /// Since when the temperature has called for a change.
    since: Option<Instant>,
}

impl HeatGuard {
    const HEAT_TIME: Duration = Duration::from_secs(3);
    const COOL_TIME: Duration = Duration::from_secs(30);
    const COOL_MARGIN: f32 = 10.0;

    /// Returns whether full speed should now be switched on or off. An unknown
    /// temperature never changes anything.
    pub fn step(&mut self, hottest: Option<f32>, limit: Option<f32>, now: Instant) -> Option<bool> {
        let Some(limit) = limit else {
            self.since = None;
            return std::mem::take(&mut self.active).then_some(false);
        };
        let (due, wait) = if self.active {
            (
                hottest.is_some_and(|t| t <= limit - Self::COOL_MARGIN),
                Self::COOL_TIME,
            )
        } else {
            (hottest.is_some_and(|t| t >= limit), Self::HEAT_TIME)
        };
        if !due {
            self.since = None;
            return None;
        }
        if now - *self.since.get_or_insert(now) < wait {
            return None;
        }
        self.since = None;
        self.active = !self.active;
        Some(self.active)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Feeds one reading per second and returns each switch with its second.
    fn run(guard: &mut HeatGuard, readings: &[(u64, Option<f32>)]) -> Vec<(u64, bool)> {
        let start = Instant::now();
        let mut second = 0;
        let mut switches = Vec::new();
        for &(count, temp) in readings {
            for _ in 0..count {
                let now = start + Duration::from_secs(second);
                if let Some(on) = guard.step(temp, Some(85.0), now) {
                    switches.push((second, on));
                }
                second += 1;
            }
        }
        switches
    }

    #[test]
    fn heats_then_cools() {
        let readings = [(5, Some(70.0)), (20, Some(86.0)), (60, Some(75.0))];
        let switches = run(&mut HeatGuard::default(), &readings);
        assert_eq!(switches, [(8, true), (55, false)]);
    }

    #[test]
    fn short_spike_is_ignored() {
        let readings = [(2, Some(95.0)), (1, Some(80.0)), (2, Some(95.0))];
        assert!(run(&mut HeatGuard::default(), &readings).is_empty());
    }

    #[test]
    fn stays_on_between_the_limits_and_without_a_sensor() {
        let readings = [(5, Some(90.0)), (100, Some(80.0)), (100, None)];
        let mut guard = HeatGuard::default();
        assert_eq!(run(&mut guard, &readings), [(3, true)]);
        assert!(guard.active);
    }

    #[test]
    fn switching_the_guard_off_releases_the_fans() {
        let mut guard = HeatGuard::default();
        run(&mut guard, &[(5, Some(90.0))]);
        assert_eq!(guard.step(Some(90.0), None, Instant::now()), Some(false));
        assert_eq!(guard.step(Some(90.0), None, Instant::now()), None);
    }
}
