//! Fan speeds from the BIOS interface of HP gaming laptops (Omen, Victus).
//! Windows only lets administrators call it. These are queries, nothing is set.

use crate::settings::read_string;
use std::ffi::c_void;
use windows::Win32::System::Com::*;
use windows::Win32::System::Registry::HKEY_LOCAL_MACHINE;
use windows::Win32::System::Rpc::{RPC_C_AUTHN_WINNT, RPC_C_AUTHZ_NONE};
use windows::Win32::System::Variant::*;
use windows::Win32::System::Wmi::*;
use windows::core::{BSTR, Error, IUnknown, Interface, PCWSTR, Result, w};

const GAMING: i32 = 0x20008;
/// Both fans at once, in hundreds of rpm.
const FAN_LEVELS: i32 = 0x2D;
/// One fan, in rpm. Older models answer only this.
const FAN_SPEED: i32 = 0x11;

pub fn supported() -> bool {
    read_string(
        HKEY_LOCAL_MACHINE,
        w!("HARDWARE\\DESCRIPTION\\System\\BIOS"),
        w!("SystemManufacturer"),
    )
    .is_some_and(|maker| maker == "HP" || maker == "Hewlett-Packard")
}

pub struct Fans {
    services: IWbemServices,
    signature: IWbemClassObject,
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

            let mut signature = None;
            class(&services, "hpqBIntM")?.GetMethod(
                w!("hpqBIOSInt128"),
                0,
                &mut signature,
                std::ptr::null_mut(),
            )?;
            let signature = signature.ok_or_else(Error::empty)?;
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
                signature,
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

    fn query(&self, kind: i32, argument: u8) -> Result<[u8; 128]> {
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
            let input = self.signature.SpawnInstance(0)?;
            put(
                &input,
                w!("InData"),
                &VARIANT::from(self.request.cast::<IUnknown>()?),
            )?;

            let mut output = None;
            self.services.ExecMethod(
                &self.path,
                &BSTR::from("hpqBIOSInt128"),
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
            let mut data = [0u8; 128];
            VariantToBuffer(
                &get(&reply, w!("Data"))?,
                data.as_mut_ptr() as *mut c_void,
                data.len() as u32,
            )?;
            Ok(data)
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
