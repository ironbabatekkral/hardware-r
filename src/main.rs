#![windows_subsystem = "windows"]

//! One executable, two processes. `hardware-r --tray` is a small Win32 process that
//! lives in the notification area. `hardware-r` is the GPUI window, which exits
//! completely when closed so nothing heavy stays in the background.

mod nvml;
mod sampler;
mod settings;
mod tray;
mod ui;

use std::ffi::c_void;
use std::process::Command;
use windows::Win32::Foundation::{ERROR_ALREADY_EXISTS, GetLastError, HWND};
use windows::Win32::System::Threading::*;
use windows::Win32::UI::WindowsAndMessaging::*;
use windows::core::{PCWSTR, w};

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

    if !claim(w!("Local\\hardware-r-window")) {
        show_window();
        return;
    }
    settings::first_run();
    settings::prefer_integrated_gpu();
    // Exits on its own when a tray process is already running.
    spawn_self(Some("--tray"));
    ui::run();
}

/// Holds the named mutex for the life of the process. False if another has it.
fn claim(name: PCWSTR) -> bool {
    unsafe { CreateMutexW(None, false, name).is_ok() && GetLastError() != ERROR_ALREADY_EXISTS }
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
    let Some(window) = find_window() else {
        // The new process may take the foreground from the click that started it.
        unsafe {
            let _ = AllowSetForegroundWindow(ASFW_ANY);
        }
        spawn_self(None);
        return;
    };
    unsafe {
        if IsIconic(window).as_bool() {
            let _ = ShowWindowAsync(window, SW_RESTORE);
        }
        let _ = SetForegroundWindow(window);
    }
}
