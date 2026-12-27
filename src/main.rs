#![windows_subsystem = "windows"]

//! One executable, two processes. `hardware-r --tray` is a small Win32 process that
//! lives in the notification area. `hardware-r` is the GPUI window, which exits
//! completely when closed so nothing heavy stays in the background.

mod fans;
mod nvml;
mod sampler;
mod settings;
mod tray;
mod ui;

use std::ffi::c_void;
use std::process::Command;
use std::time::Duration;
use windows::Win32::Foundation::{CloseHandle, ERROR_ALREADY_EXISTS, GetLastError, HWND};
use windows::Win32::System::Threading::*;
use windows::Win32::UI::Shell::{IsUserAnAdmin, ShellExecuteW};
use windows::Win32::UI::WindowsAndMessaging::*;
use windows::core::{HSTRING, PCWSTR, w};

fn main() {
    efficiency_mode();
    let tray = std::env::args().any(|arg| arg == "--tray");
    if tray {
        if claim(w!("Local\\hardware-r-tray")) {
            settings::first_run();
            tray::run();
        }
        return;
    }

    let window = w!("Local\\hardware-r-window");
    if std::env::args().any(|arg| arg == ELEVATED) {
        // The window that asked for this one may still be closing.
        if (0..50).any(|_| claim(window) || pause()) {
            ui::run();
        }
        return;
    }
    if focus_window() {
        return;
    }
    if !is_elevated() {
        settings::first_run();
        // Started from here so that it never inherits administrator rights.
        // Exits on its own when a tray process is already running.
        spawn_self(Some("--tray"));
        if settings::enabled(settings::ELEVATE, false) {
            // A second click while Windows is still asking changes nothing.
            if !claim(w!("Local\\hardware-r-elevating")) || elevate() {
                return;
            }
        }
    }
    if claim(window) {
        ui::run();
    }
}

const ELEVATED: &str = "--elevated";

fn pause() -> bool {
    std::thread::sleep(Duration::from_millis(100));
    false
}

pub fn is_elevated() -> bool {
    unsafe { IsUserAnAdmin() }.as_bool()
}

/// Asks Windows to start the window as administrator. False if the user declined.
pub fn elevate() -> bool {
    let Ok(exe) = std::env::current_exe() else {
        return false;
    };
    let result = unsafe {
        ShellExecuteW(
            None,
            w!("runas"),
            &HSTRING::from(exe.as_path()),
            &HSTRING::from(ELEVATED),
            None,
            SW_SHOWNORMAL,
        )
    };
    // Values up to 32 are error codes.
    result.0 as usize > 32
}

/// Holds the named mutex for the life of the process. False if another has it.
fn claim(name: PCWSTR) -> bool {
    unsafe {
        let Ok(mutex) = CreateMutexW(None, false, name) else {
            return false;
        };
        let taken = GetLastError() == ERROR_ALREADY_EXISTS;
        if taken {
            let _ = CloseHandle(mutex);
        }
        !taken
    }
}

/// Lets Windows run this process at the most efficient clock speed, so a game
/// or build in the foreground does not notice it.
fn efficiency_mode() {
    let throttling = PROCESS_POWER_THROTTLING_STATE {
        Version: PROCESS_POWER_THROTTLING_CURRENT_VERSION,
        ControlMask: PROCESS_POWER_THROTTLING_EXECUTION_SPEED,
        StateMask: PROCESS_POWER_THROTTLING_EXECUTION_SPEED,
    };
    unsafe {
        let _ = SetProcessInformation(
            GetCurrentProcess(),
            ProcessPowerThrottling,
            &throttling as *const _ as *const c_void,
            size_of_val(&throttling) as u32,
        );
    }
}

fn spawn_self(argument: Option<&str>) {
    if let Ok(exe) = std::env::current_exe() {
        let _ = Command::new(exe).args(argument).spawn();
    }
}

pub fn find_window() -> Option<HWND> {
    unsafe { FindWindowW(ui::WINDOW_CLASS, ui::TITLE_WIDE) }.ok()
}

pub fn show_window() {
    if focus_window() {
        return;
    }
    // The new process may take the foreground from the click that started it.
    unsafe {
        let _ = AllowSetForegroundWindow(ASFW_ANY);
    }
    spawn_self(None);
}

fn focus_window() -> bool {
    let Some(window) = find_window() else {
        return false;
    };
    unsafe {
        if IsIconic(window).as_bool() {
            let _ = ShowWindowAsync(window, SW_RESTORE);
        }
        let _ = SetForegroundWindow(window);
    }
    true
}
