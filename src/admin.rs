//! Starts the window as administrator with a single UAC prompt.
//!
//! The first approval registers a scheduled task that runs with the highest
//! privileges, and later starts go through that task without a prompt. The task
//! runs a copy under Program Files: a task pointing at a file the user can
//! overwrite would hand administrator rights to any program on the machine.

use crate::settings;
use std::ffi::OsString;
use std::os::windows::{ffi::OsStringExt, process::CommandExt};
use std::path::PathBuf;
use std::process::Command;
use windows::Win32::Security::Authentication::Identity::{GetUserNameExW, NameSamCompatible};
use windows::Win32::System::Com::CoTaskMemFree;
use windows::Win32::System::SystemInformation::GetSystemDirectoryW;
use windows::Win32::System::Threading::CREATE_NO_WINDOW;
use windows::Win32::UI::Shell::{
    FOLDERID_ProgramFiles, IsUserAnAdmin, KF_FLAG_DEFAULT, SHGetKnownFolderPath, ShellExecuteW,
};
use windows::Win32::UI::WindowsAndMessaging::{ASFW_ANY, AllowSetForegroundWindow, SW_SHOWNORMAL};
use windows::core::{HSTRING, PWSTR, w};

pub const ELEVATED: &str = "--elevated";
const TASK: &str = "hardware-r";

pub fn is_elevated() -> bool {
    unsafe { IsUserAnAdmin() }.as_bool()
}

/// Starts the window as administrator. Windows asks only when the task is
/// missing or its copy is from another version. False if the user declined.
pub fn elevate() -> bool {
    let Ok(exe) = std::env::current_exe() else {
        return false;
    };
    settings::remember_exe(&exe);
    unsafe {
        let _ = AllowSetForegroundWindow(ASFW_ANY);
    }
    if copy_is_current() && schtasks(&["/run", "/tn", TASK]) {
        return true;
    }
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

/// Registers the task. Needs administrator rights. On failure the next start
/// simply asks again.
pub fn install() {
    if copy_is_current() && schtasks(&["/query", "/tn", TASK]) {
        return;
    }
    let (Some(folder), Some(user), Ok(exe)) = (folder(), user(), std::env::current_exe()) else {
        return;
    };
    let copy = folder.join("hardware-r.exe");
    let definition = folder.join("task.xml");
    if std::fs::create_dir_all(&folder).is_err()
        || (exe != copy && std::fs::copy(&exe, &copy).is_err())
    {
        return;
    }
    let xml = task_xml(&user, &copy.display().to_string());
    let utf16: Vec<u8> = std::iter::once(0xFEFF)
        .chain(xml.encode_utf16())
        .flat_map(u16::to_le_bytes)
        .collect();
    if std::fs::write(&definition, utf16).is_ok() {
        let path = definition.display().to_string();
        schtasks(&["/create", "/f", "/tn", TASK, "/xml", &path]);
        let _ = std::fs::remove_file(&definition);
    }
}

/// Removes the task. The copy stays when this very process runs from it.
pub fn uninstall() {
    schtasks(&["/delete", "/f", "/tn", TASK]);
    if let Some(folder) = folder() {
        let _ = std::fs::remove_file(folder.join("hardware-r.exe"));
        let _ = std::fs::remove_dir(folder);
    }
}

fn copy_is_current() -> bool {
    let (Some(folder), Ok(exe)) = (folder(), std::env::current_exe()) else {
        return false;
    };
    let copy = folder.join("hardware-r.exe");
    if exe == copy {
        return true;
    }
    let size = |path| std::fs::metadata(path).map(|m| m.len()).ok();
    size(&copy).is_some()
        && size(&copy) == size(&exe)
        && matches!((std::fs::read(&copy), std::fs::read(&exe)), (Ok(a), Ok(b)) if a == b)
}

// System paths come from Windows, not from environment variables, because the
// user's own variables also reach elevated processes.
fn folder() -> Option<PathBuf> {
    unsafe {
        let path = SHGetKnownFolderPath(&FOLDERID_ProgramFiles, KF_FLAG_DEFAULT, None).ok()?;
        let folder = PathBuf::from(OsString::from_wide(path.as_wide())).join("hardware-r");
        CoTaskMemFree(Some(path.0 as *const _));
        Some(folder)
    }
}

fn schtasks(arguments: &[&str]) -> bool {
    let mut buf = [0u16; 260];
    let length = unsafe { GetSystemDirectoryW(Some(&mut buf)) } as usize;
    let system = PathBuf::from(OsString::from_wide(&buf[..length.min(buf.len())]));
    Command::new(system.join("schtasks.exe"))
        .args(arguments)
        .creation_flags(CREATE_NO_WINDOW.0)
        .output()
        .is_ok_and(|output| output.status.success())
}

fn user() -> Option<String> {
    let mut buf = [0u16; 512];
    let mut length = buf.len() as u32;
    unsafe {
        GetUserNameExW(
            NameSamCompatible,
            Some(PWSTR(buf.as_mut_ptr())),
            &mut length,
        )
    }
    .then(|| settings::wide(&buf))
}

fn task_xml(user: &str, exe: &str) -> String {
    let escape = |text: &str| text.replace('&', "&amp;").replace('<', "&lt;");
    let (user, exe) = (escape(user), escape(exe));
    // The defaults would stop the window on battery and after three days.
    format!(
        r#"<?xml version="1.0" encoding="UTF-16"?>
<Task version="1.2" xmlns="http://schemas.microsoft.com/windows/2004/02/mit/task">
  <Principals>
    <Principal id="Author">
      <UserId>{user}</UserId>
      <LogonType>InteractiveToken</LogonType>
      <RunLevel>HighestAvailable</RunLevel>
    </Principal>
  </Principals>
  <Settings>
    <MultipleInstancesPolicy>Parallel</MultipleInstancesPolicy>
    <DisallowStartIfOnBatteries>false</DisallowStartIfOnBatteries>
    <StopIfGoingOnBatteries>false</StopIfGoingOnBatteries>
    <AllowStartOnDemand>true</AllowStartOnDemand>
    <ExecutionTimeLimit>PT0S</ExecutionTimeLimit>
    <Priority>5</Priority>
  </Settings>
  <Actions Context="Author">
    <Exec>
      <Command>"{exe}"</Command>
      <Arguments>{ELEVATED}</Arguments>
    </Exec>
  </Actions>
</Task>"#
    )
}
