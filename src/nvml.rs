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

/// The NVIDIA driver's management library. It takes about 20 MB once loaded,
/// so it is used only for power draw, which Windows does not report in watts.
pub struct Nvml {
    module: HMODULE,
    shutdown: Lifecycle,
    handle: GetHandle,
    power: GetValue,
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

    pub fn watts(&self, index: u32) -> Option<f32> {
        let mut device: Device = std::ptr::null_mut();
        let mut milliwatts = 0u32;
        let ok = unsafe {
            (self.handle)(index, &mut device) == 0 && (self.power)(device, &mut milliwatts) == 0
        };
        ok.then_some(milliwatts as f32 / 1000.0)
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
