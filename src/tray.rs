use crate::sampler::{CpuTimes, mean, memory_status};
use crate::settings;
use std::cell::{Cell, RefCell};
use std::ffi::c_void;
use windows::Win32::Foundation::*;
use windows::Win32::Graphics::Gdi::*;
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::UI::Shell::*;
use windows::Win32::UI::WindowsAndMessaging::*;
use windows::core::{PCWSTR, w};

const TRAY_MESSAGE: u32 = WM_APP + 1;
const SAMPLE_MS: u32 = 2000;
const MENU_OPEN: usize = 1;
const MENU_AUTOSTART: usize = 2;
const MENU_EXIT: usize = 3;

#[derive(Default)]
struct Tray {
    times: RefCell<CpuTimes>,
    /// Fill heights and taskbar theme currently drawn in the icon.
    drawn: Cell<Option<(i32, i32, bool)>>,
    added: Cell<bool>,
    icon: Cell<HICON>,
    taskbar_created: Cell<u32>,
}

thread_local! {
    static TRAY: Tray = Tray::default();
}

pub fn run() {
    unsafe {
        let Ok(module) = GetModuleHandleW(None) else {
            return;
        };
        let class = WNDCLASSW {
            lpfnWndProc: Some(window_proc),
            hInstance: module.into(),
            lpszClassName: w!("hardware-r-tray"),
            ..Default::default()
        };
        RegisterClassW(&class);
        // A hidden top-level window: message-only windows miss TaskbarCreated.
        let Ok(window) = CreateWindowExW(
            WINDOW_EX_STYLE(0),
            class.lpszClassName,
            w!("hardware-r tray"),
            WS_OVERLAPPED,
            0,
            0,
            0,
            0,
            None,
            None,
            Some(module.into()),
            None,
        ) else {
            return;
        };
        TRAY.with(|t| {
            t.taskbar_created
                .set(RegisterWindowMessageW(w!("TaskbarCreated")));
            t.times.borrow_mut().update();
        });
        refresh(window);
        SetTimer(Some(window), 1, SAMPLE_MS, None);

        let mut message = MSG::default();
        while GetMessageW(&mut message, None, 0, 0).as_bool() {
            DispatchMessageW(&message);
        }
    }
}

/// Closes the tray process from the window process.
pub fn quit() {
    unsafe {
        if let Ok(tray) = FindWindowW(w!("hardware-r-tray"), PCWSTR::null()) {
            let _ = PostMessageW(Some(tray), WM_CLOSE, WPARAM(0), LPARAM(0));
        }
    }
}

unsafe extern "system" fn window_proc(
    window: HWND,
    message: u32,
    wparam: WPARAM,
    lparam: LPARAM,
) -> LRESULT {
    match message {
        WM_TIMER => refresh(window),
        TRAY_MESSAGE => match lparam.0 as u32 {
            WM_LBUTTONUP => crate::show_window(),
            WM_RBUTTONUP => show_menu(window),
            _ => {}
        },
        WM_DESTROY => unsafe {
            let _ = Shell_NotifyIconW(NIM_DELETE, &icon_data(window));
            PostQuitMessage(0);
        },
        _ if message != 0 && message == TRAY.with(|t| t.taskbar_created.get()) => {
            TRAY.with(|t| {
                t.added.set(false);
                t.drawn.set(None);
            });
            refresh(window);
        }
        _ => return unsafe { DefWindowProcW(window, message, wparam, lparam) },
    }
    LRESULT(0)
}

fn icon_data(window: HWND) -> NOTIFYICONDATAW {
    NOTIFYICONDATAW {
        cbSize: size_of::<NOTIFYICONDATAW>() as u32,
        hWnd: window,
        uID: 1,
        ..Default::default()
    }
}

fn refresh(window: HWND) {
    TRAY.with(|t| {
        let cpu = mean(&t.times.borrow_mut().update());
        let status = memory_status();
        let memory = (status.ullTotalPhys - status.ullAvailPhys) as f32
            / status.ullTotalPhys.max(1) as f32
            * 100.0;

        let size = unsafe { GetSystemMetrics(SM_CXSMICON) };
        let level = |percent: f32| (percent / 100.0 * (size - 2) as f32).round() as i32;
        let look = (level(cpu), level(memory), settings::light_taskbar());

        let mut data = icon_data(window);
        data.uFlags = NIF_TIP | NIF_MESSAGE;
        data.uCallbackMessage = TRAY_MESSAGE;
        let tip = format!("hardware-r\nCPU %{cpu:.0}\nBellek %{memory:.0}");
        for (slot, unit) in data.szTip[..127].iter_mut().zip(tip.encode_utf16()) {
            *slot = unit;
        }
        let redraw = t.drawn.get() != Some(look);
        let previous = t.icon.get();
        if redraw && let Some(icon) = draw_icon(size, look) {
            t.icon.set(icon);
            t.drawn.set(Some(look));
        }
        data.hIcon = t.icon.get();
        data.uFlags |= NIF_ICON;
        let action = if t.added.get() { NIM_MODIFY } else { NIM_ADD };
        // Fails while Explorer is not up yet at logon; the next tick retries.
        t.added
            .set(unsafe { Shell_NotifyIconW(action, &data) }.as_bool());
        if previous != t.icon.get() && !previous.is_invalid() {
            unsafe {
                let _ = DestroyIcon(previous);
            }
        }
    });
}

/// Two level bars: processor on the left, memory on the right.
fn draw_icon(size: i32, (cpu, memory, light): (i32, i32, bool)) -> Option<HICON> {
    let (track, cpu_color, memory_color) = if light {
        (0xFFC4C6C5u32, 0xFF1F7A70u32, 0xFF3A3F40u32)
    } else {
        (0xFF4B4F50, 0xFF7CC4B8, 0xFFECEBE6)
    };
    let gap = (size / 8).max(1);
    let bar = (size - 2 - gap) / 2;
    let mut pixels = vec![0u32; (size * size) as usize];
    for y in 1..size - 1 {
        let height = size - 1 - y;
        for x in 0..bar {
            let row = (y * size) as usize;
            pixels[row + (1 + x) as usize] = if height <= cpu { cpu_color } else { track };
            pixels[row + (1 + bar + gap + x) as usize] = if height <= memory {
                memory_color
            } else {
                track
            };
        }
    }
    let mask = vec![0u8; (size * size) as usize];
    unsafe {
        let color = CreateBitmap(size, size, 1, 32, Some(pixels.as_ptr() as *const c_void));
        let mask = CreateBitmap(size, size, 1, 1, Some(mask.as_ptr() as *const c_void));
        let icon = CreateIconIndirect(&ICONINFO {
            fIcon: true.into(),
            hbmColor: color,
            hbmMask: mask,
            ..Default::default()
        });
        let _ = DeleteObject(color.into());
        let _ = DeleteObject(mask.into());
        icon.ok()
    }
}

fn show_menu(window: HWND) {
    unsafe {
        let Ok(menu) = CreatePopupMenu() else {
            return;
        };
        let autostart = settings::autostart();
        let check = if autostart { MF_CHECKED } else { MF_UNCHECKED };
        let _ = AppendMenuW(menu, MF_STRING, MENU_OPEN, w!("Pencereyi aç"));
        let _ = AppendMenuW(
            menu,
            MF_STRING | check,
            MENU_AUTOSTART,
            w!("Windows ile başlat"),
        );
        let _ = AppendMenuW(menu, MF_SEPARATOR, 0, PCWSTR::null());
        let _ = AppendMenuW(menu, MF_STRING, MENU_EXIT, w!("Çıkış"));
        let _ = SetMenuDefaultItem(menu, MENU_OPEN as u32, 0);

        let mut cursor = POINT::default();
        let _ = GetCursorPos(&mut cursor);
        // Without foreground the menu would stay open when clicking elsewhere.
        let _ = SetForegroundWindow(window);
        let choice = TrackPopupMenu(
            menu,
            TPM_RETURNCMD | TPM_NONOTIFY | TPM_RIGHTBUTTON,
            cursor.x,
            cursor.y,
            None,
            window,
            None,
        );
        let _ = DestroyMenu(menu);
        match choice.0 as usize {
            MENU_OPEN => crate::show_window(),
            MENU_AUTOSTART => settings::set_autostart(!autostart),
            MENU_EXIT => {
                if let Some(open) = crate::find_window() {
                    let _ = PostMessageW(Some(open), WM_CLOSE, WPARAM(0), LPARAM(0));
                }
                let _ = DestroyWindow(window);
            }
            _ => {}
        }
    }
}
