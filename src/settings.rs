use std::ffi::c_void;
use windows::Win32::System::Registry::*;
use windows::core::{HSTRING, PCWSTR, w};

const APP: PCWSTR = w!("Software\\hardware-r");
const RUN: PCWSTR = w!("Software\\Microsoft\\Windows\\CurrentVersion\\Run");
const APPROVED: PCWSTR =
    w!("Software\\Microsoft\\Windows\\CurrentVersion\\Explorer\\StartupApproved\\Run");
const GPU_PREFERENCES: PCWSTR = w!("Software\\Microsoft\\DirectX\\UserGpuPreferences");
const PERSONALIZE: PCWSTR = w!("Software\\Microsoft\\Windows\\CurrentVersion\\Themes\\Personalize");
const NAME: PCWSTR = w!("hardware-r");

pub fn wide(buf: &[u16]) -> String {
    let end = buf.iter().position(|&c| c == 0).unwrap_or(buf.len());
    String::from_utf16_lossy(&buf[..end])
}

pub fn read_dword(root: HKEY, key: PCWSTR, name: PCWSTR) -> Option<u32> {
    let mut value = 0u32;
    let mut size = 4u32;
    unsafe {
        RegGetValueW(
            root,
            key,
            name,
            RRF_RT_REG_DWORD,
            None,
            Some(&mut value as *mut u32 as *mut c_void),
            Some(&mut size),
        )
    }
    .is_ok()
    .then_some(value)
}

pub fn read_string(root: HKEY, key: PCWSTR, name: PCWSTR) -> Option<String> {
    let mut buf = [0u16; 512];
    let mut size = size_of_val(&buf) as u32;
    unsafe {
        RegGetValueW(
            root,
            key,
            name,
            RRF_RT_REG_SZ,
            None,
            Some(buf.as_mut_ptr() as *mut c_void),
            Some(&mut size),
        )
    }
    .is_ok()
    .then(|| wide(&buf))
}

fn write_string(key: PCWSTR, name: PCWSTR, value: &str) {
    let value = HSTRING::from(value);
    unsafe {
        let _ = RegSetKeyValueW(
            HKEY_CURRENT_USER,
            key,
            name,
            REG_SZ.0,
            Some(value.as_ptr() as *const c_void),
            (value.len() as u32 + 1) * 2,
        );
    }
}

pub fn get(name: PCWSTR) -> Option<u32> {
    read_dword(HKEY_CURRENT_USER, APP, name)
}

pub fn set(name: PCWSTR, value: u32) {
    unsafe {
        let _ = RegSetKeyValueW(
            HKEY_CURRENT_USER,
            APP,
            name,
            REG_DWORD.0,
            Some(&value as *const u32 as *const c_void),
            4,
        );
    }
}

pub fn light_taskbar() -> bool {
    read_dword(HKEY_CURRENT_USER, PERSONALIZE, w!("SystemUsesLightTheme")) == Some(1)
}

/// Task Manager disables a startup entry by writing an odd first byte under
/// StartupApproved and leaving the Run value in place, so both are checked.
pub fn autostart() -> bool {
    if read_string(HKEY_CURRENT_USER, RUN, NAME).is_none() {
        return false;
    }
    let mut state = [0u8; 12];
    let mut size = 12u32;
    let found = unsafe {
        RegGetValueW(
            HKEY_CURRENT_USER,
            APPROVED,
            NAME,
            RRF_RT_REG_BINARY,
            None,
            Some(state.as_mut_ptr() as *mut c_void),
            Some(&mut size),
        )
    }
    .is_ok();
    !found || state[0] & 1 == 0
}

pub fn set_autostart(on: bool) {
    unsafe {
        let _ = RegDeleteKeyValueW(HKEY_CURRENT_USER, APPROVED, NAME);
    }
    if !on {
        unsafe {
            let _ = RegDeleteKeyValueW(HKEY_CURRENT_USER, RUN, NAME);
        }
    } else if let Ok(exe) = std::env::current_exe() {
        write_string(RUN, NAME, &format!("\"{}\" --tray", exe.display()));
    }
}

pub fn enabled(name: PCWSTR, default: bool) -> bool {
    get(name).map_or(default, |v| v != 0)
}

pub fn first_run() {
    if get(w!("Initialized")).is_none() {
        set_autostart(true);
        set(w!("Initialized"), 1);
    }
}

/// GPUI renders on the first DXGI adapter. On hybrid laptops this keeps the
/// monitor itself on the integrated GPU unless the user chose otherwise.
pub fn prefer_integrated_gpu() {
    let Ok(exe) = std::env::current_exe() else {
        return;
    };
    let name = HSTRING::from(exe.as_os_str());
    let name = PCWSTR(name.as_ptr());
    if read_string(HKEY_CURRENT_USER, GPU_PREFERENCES, name).is_none() {
        write_string(GPU_PREFERENCES, name, "GpuPreference=1;");
    }
}
