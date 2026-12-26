use std::ffi::c_void;
use windows::Win32::Foundation::{FreeLibrary, HMODULE};
use windows::Win32::System::LibraryLoader::{
    GetProcAddress, LOAD_LIBRARY_SEARCH_SYSTEM32, LoadLibraryExW,
};
use windows::core::{PCSTR, s, w};

type Device = *mut c_void;
type Lifecycle = unsafe extern "C" fn() -> i32;
type GetHandle = unsafe extern "C" fn(u32, *mut Device) -> i32;
type GetValue = unsafe extern "C" fn(Device, *mut u32) -> i32;
type GetTyped = unsafe extern "C" fn(Device, i32, *mut u32) -> i32;

/// The NVIDIA driver's management library, loaded only while it is needed.
pub struct Nvml {
    module: HMODULE,
    shutdown: Lifecycle,
    handle: GetHandle,
    temperature: GetTyped,
    clock: GetTyped,
    power: GetValue,
}

pub struct Reading {
    pub temp: Option<f32>,
    pub watts: Option<f32>,
    pub mhz: Option<u32>,
}

impl Nvml {
    pub fn load() -> Option<Self> {
        unsafe {
            let module = LoadLibraryExW(w!("nvml.dll"), None, LOAD_LIBRARY_SEARCH_SYSTEM32).ok()?;
            let nvml = Self::bind(module);
            if nvml.is_none() {
                let _ = FreeLibrary(module);
            }
            nvml
        }
    }

    unsafe fn bind(module: HMODULE) -> Option<Self> {
        let symbol = |name: PCSTR| unsafe { GetProcAddress(module, name) };
        // Signatures follow nvml.h; all entry points are plain C functions.
        unsafe {
            let init: Lifecycle = std::mem::transmute(symbol(s!("nvmlInit_v2"))?);
            let nvml = Self {
                module,
                shutdown: std::mem::transmute(symbol(s!("nvmlShutdown"))?),
                handle: std::mem::transmute(symbol(s!("nvmlDeviceGetHandleByIndex_v2"))?),
                temperature: std::mem::transmute(symbol(s!("nvmlDeviceGetTemperature"))?),
                clock: std::mem::transmute(symbol(s!("nvmlDeviceGetClockInfo"))?),
                power: std::mem::transmute(symbol(s!("nvmlDeviceGetPowerUsage"))?),
            };
            if init() == 0 {
                Some(nvml)
            } else {
                std::mem::forget(nvml);
                None
            }
        }
    }

    pub fn read(&self, index: u32) -> Option<Reading> {
        const GPU_SENSOR: i32 = 0;
        const GRAPHICS_CLOCK: i32 = 0;
        let mut device: Device = std::ptr::null_mut();
        let mut value = 0u32;
        unsafe {
            if (self.handle)(index, &mut device) != 0 {
                return None;
            }
            let ok = |status: i32| status == 0;
            Some(Reading {
                temp: ok((self.temperature)(device, GPU_SENSOR, &mut value))
                    .then_some(value as f32),
                watts: ok((self.power)(device, &mut value)).then_some(value as f32 / 1000.0),
                mhz: ok((self.clock)(device, GRAPHICS_CLOCK, &mut value)).then_some(value),
            })
        }
    }
}

impl Drop for Nvml {
    fn drop(&mut self) {
        unsafe {
            (self.shutdown)();
            let _ = FreeLibrary(self.module);
        }
    }
}
