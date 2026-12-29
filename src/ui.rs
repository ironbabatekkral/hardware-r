use crate::admin::{self, elevate, is_elevated};
use crate::sampler::{
    Battery, Cpu, Disk, Fans, Gpu, HISTORY, History, Memory, Network, Sampler, Snapshot,
};
use crate::{fans, settings};
use gpui::{
    App, Bounds, Context, Div, FocusHandle, FontWeight, Hsla, KeyBinding, PathBuilder, Pixels,
    Role, SharedString, Stateful, TitlebarOptions, Toggled, Window, WindowAppearance, WindowBounds,
    WindowOptions, actions, canvas, div, fill, point, prelude::*, px, rgb, size,
};
use raw_window_handle::{HasWindowHandle, RawWindowHandle};
use std::ffi::c_void;
use std::time::Duration;
use windows::Win32::Foundation::HWND;
use windows::Win32::Graphics::Dwm::{DWMWA_USE_IMMERSIVE_DARK_MODE, DwmSetWindowAttribute};
use windows::Win32::UI::WindowsAndMessaging::{
    ChangeWindowMessageFilterEx, HWND_NOTOPMOST, HWND_TOPMOST, IsIconic, MSGFLT_ALLOW,
    SWP_NOACTIVATE, SWP_NOMOVE, SWP_NOSIZE, SetWindowPos, WM_CLOSE,
};
use windows::core::{PCWSTR, w};

pub const TITLE_WIDE: PCWSTR = w!("hardware-r");
pub const WINDOW_CLASS: PCWSTR = w!("Zed::Window");
const DEFAULT_SIZE: (f32, f32) = (500.0, 820.0);
const MIN_SIZE: (f32, f32) = (440.0, 420.0);
const MARGIN: Pixels = px(20.0);
const TRACE_WIDTH: Pixels = px(80.0);
const READING_WIDTH: Pixels = px(84.0);
const ROW_HEIGHT: f32 = 44.0;
const TALLEST_ROW: f32 = 96.0;
const FAN_MODES_HEIGHT: f32 = 36.0;
const FAN_MODES: [(&str, u32); 2] = [("Oto", 0), ("Maks", 1)];
/// From this window width on, rows stand in two columns.
const TWO_COLUMNS: f32 = 820.0;
const VALUE_WIDTH: Pixels = px(72.0);
const LISTED_APPS: usize = 30;

const HOT_CPU: f32 = 90.0;
const HOT_GPU: f32 = 83.0;
const HOT_DISK: f32 = 70.0;
const FULL_MEMORY: f32 = 90.0;
const LOW_DISK: f64 = 0.05;
const LOW_BATTERY: f32 = 15.0;

actions!(hardware_r, [FocusNext, FocusPrevious, Back]);

/// Neutral graphite and paper. `trace` marks measurements and selection;
/// `warn` appears only when a reading crosses one of the limits above.
#[derive(Clone, Copy)]
struct Theme {
    light: bool,
    background: Hsla,
    text: Hsla,
    muted: Hsla,
    track: Hsla,
    line: Hsla,
    trace: Hsla,
    warn: Hsla,
}

impl Theme {
    fn of(window: &Window, mode: u32) -> Self {
        let light = match mode {
            THEME_DARK => false,
            THEME_LIGHT => true,
            _ => matches!(
                window.appearance(),
                WindowAppearance::Light | WindowAppearance::VibrantLight
            ),
        };
        let [background, text, muted, track, line, trace, warn] = if light {
            [
                0xF5F4F0, 0x1B1F20, 0x5A5F5E, 0xE0DFD9, 0xDAD9D3, 0x1F7A70, 0xB03608,
            ]
        } else {
            [
                0x17191A, 0xECEBE6, 0x9DA09D, 0x2A2D2E, 0x2C2F30, 0x7CC4B8, 0xF58255,
            ]
        }
        .map(|hex| rgb(hex).into());
        Self {
            light,
            background,
            text,
            muted,
            track,
            line,
            trace,
            warn,
        }
    }
}

const THEME_SYSTEM: u32 = 0;
const THEME_DARK: u32 = 1;
const THEME_LIGHT: u32 = 2;

#[derive(Clone, Copy, PartialEq)]
enum Sort {
    Cpu,
    Memory,
    Gpu,
}

/// Stored in the registry by number, so existing values must not move.
#[derive(Clone, Copy, PartialEq)]
enum Kind {
    Cpu = 0,
    Gpu = 1,
    Igpu = 2,
    Memory = 3,
    Disk = 4,
    Network = 5,
    Battery = 6,
    Fan = 7,
}

const KINDS: [(&str, Kind); 8] = [
    ("CPU", Kind::Cpu),
    ("Bellek", Kind::Memory),
    ("GPU", Kind::Gpu),
    ("iGPU", Kind::Igpu),
    ("Fan", Kind::Fan),
    ("Disk", Kind::Disk),
    ("Ağ", Kind::Network),
    ("Pil", Kind::Battery),
];

struct Monitor {
    focus: FocusHandle,
    snapshot: Option<Snapshot>,
    sort: Sort,
    settings_open: bool,
    on_top: bool,
    autostart: bool,
    minimize_to_tray: bool,
    close_to_tray: bool,
    /// Fan mode picked but not applied yet: full speed or automatic.
    fan_request: Option<bool>,
    /// Full fan speed from this temperature on, in °C. 0 is off.
    fan_limit: u32,
    gpu_power: bool,
    elevate: bool,
    interval_secs: u32,
    theme: u32,
    /// The `Kind` shown large at the top.
    headline: u32,
    /// One bit per `Kind` listed below the headline.
    rows: u32,
    show_apps: bool,
    title_bar_light: Option<bool>,
}

pub fn run() {
    gpui_platform::application().run(|cx: &mut App| {
        cx.bind_keys([
            KeyBinding::new("tab", FocusNext, None),
            KeyBinding::new("shift-tab", FocusPrevious, None),
            KeyBinding::new("escape", Back, None),
        ]);
        let options = WindowOptions {
            window_bounds: Some(WindowBounds::Windowed(initial_bounds(cx))),
            window_min_size: Some(size(px(MIN_SIZE.0), px(MIN_SIZE.1))),
            titlebar: Some(TitlebarOptions {
                title: Some("hardware-r".into()),
                ..Default::default()
            }),
            ..Default::default()
        };
        cx.open_window(options, |window, cx| {
            cx.activate(true);
            let monitor = cx.new(|cx| Monitor::new(window, cx));
            let closing = monitor.downgrade();
            window.on_window_should_close(cx, move |window, cx| {
                let _ = closing.update(cx, |this, _| this.leave(window));
                true
            });
            monitor
        })
        .detach();
    });
}

fn initial_bounds(cx: &App) -> Bounds<Pixels> {
    let saved = [w!("X"), w!("Y"), w!("Width"), w!("Height")]
        .map(|name| settings::get(name).map(|v| px(v as i32 as f32)));
    if let [Some(x), Some(y), Some(width), Some(height)] = saved {
        let bounds = Bounds::new(point(x, y), size(width, height));
        if cx
            .displays()
            .iter()
            .any(|d| d.bounds().contains(&bounds.center()))
        {
            return bounds;
        }
    }
    let Some(display) = cx.primary_display().map(|d| d.bounds()) else {
        return Bounds::new(
            point(px(80.), px(80.)),
            size(px(DEFAULT_SIZE.0), px(DEFAULT_SIZE.1)),
        );
    };
    // Bottom right, next to the tray icon it was opened from.
    let taskbar = px(60.0);
    let height = px(DEFAULT_SIZE.1).min(display.size.height - taskbar - px(24.0));
    let corner = display.bottom_right();
    Bounds::new(
        point(
            corner.x - px(DEFAULT_SIZE.0) - px(16.0),
            corner.y - height - taskbar,
        ),
        size(px(DEFAULT_SIZE.0), height),
    )
}

fn save_bounds(window: &Window) {
    if let WindowBounds::Windowed(b) = window.window_bounds() {
        for (name, value) in [
            (w!("X"), b.origin.x),
            (w!("Y"), b.origin.y),
            (w!("Width"), b.size.width),
            (w!("Height"), b.size.height),
        ] {
            settings::set(name, f32::from(value).round() as i32 as u32);
        }
    }
}

fn native_handle(window: &Window) -> Option<isize> {
    match HasWindowHandle::window_handle(window).ok()?.as_raw() {
        RawWindowHandle::Win32(handle) => Some(handle.hwnd.get()),
        _ => None,
    }
}

fn is_minimized(window: &Window) -> bool {
    native_handle(window)
        .is_some_and(|handle| unsafe { IsIconic(HWND(handle as *mut c_void)) }.as_bool())
}

/// GPUI colors the title bar by the Windows theme; this follows ours instead.
fn match_title_bar(window: &Window, light: bool) {
    let Some(handle) = native_handle(window) else {
        return;
    };
    // From another thread, so the resulting messages do not re-enter GPUI.
    std::thread::spawn(move || unsafe {
        let dark = i32::from(!light);
        let _ = DwmSetWindowAttribute(
            HWND(handle as *mut c_void),
            DWMWA_USE_IMMERSIVE_DARK_MODE,
            &dark as *const i32 as *const c_void,
            size_of::<i32>() as u32,
        );
    });
}

fn keep_on_top(window: &Window, on: bool) {
    let Some(handle) = native_handle(window) else {
        return;
    };
    // From another thread, so the resulting messages do not re-enter GPUI.
    std::thread::spawn(move || unsafe {
        let _ = SetWindowPos(
            HWND(handle as *mut c_void),
            Some(if on { HWND_TOPMOST } else { HWND_NOTOPMOST }),
            0,
            0,
            0,
            0,
            SWP_NOMOVE | SWP_NOSIZE | SWP_NOACTIVATE,
        );
    });
}

impl Monitor {
    fn new(window: &mut Window, cx: &mut Context<Self>) -> Self {
        let focus = cx.focus_handle();
        window.focus(&focus, cx);
        cx.observe_window_appearance(window, |this, _, cx| {
            this.title_bar_light = None;
            cx.notify();
        })
        .detach();

        // Closing instead of minimizing ends this process, so GPUI and the
        // graphics driver stop costing anything until the next tray click.
        cx.observe_window_activation(window, |this, window, _| {
            // Fan control needs this process, so then it only minimizes.
            if this.minimize_to_tray && !this.controls_fans() && is_minimized(window) {
                save_bounds(window);
                window.remove_window();
            }
        })
        .detach();

        let on_top = settings::enabled(w!("OnTop"), false);
        if on_top {
            keep_on_top(window, true);
        }

        let handle = native_handle(window).unwrap_or_default();
        if is_elevated() {
            // Otherwise Windows drops the close request of the tray's exit command.
            unsafe {
                let _ = ChangeWindowMessageFilterEx(
                    HWND(handle as *mut c_void),
                    WM_CLOSE,
                    MSGFLT_ALLOW,
                    None,
                );
            }
        }
        cx.spawn(async move |this, cx| {
            let executor = cx.background_executor().clone();
            let mut sampler = executor.spawn(async { Sampler::new() }).await;
            // The first reading needs two measurements, taken close together.
            executor.timer(Duration::from_millis(250)).await;
            loop {
                let Ok((interval, gpu_power, fan_request, fan_limit)) =
                    this.read_with(cx, |this, _| {
                        let limit = (this.fan_limit > 0).then_some(this.fan_limit as f32);
                        (this.interval_secs, this.gpu_power, this.fan_request, limit)
                    })
                else {
                    break;
                };
                let interval = Duration::from_secs(interval.into());
                if unsafe { IsIconic(HWND(handle as *mut c_void)) }.as_bool() {
                    sampler = executor
                        .spawn(async move {
                            sampler.watch_fans(fan_limit);
                            sampler
                        })
                        .await;
                    executor.timer(interval).await;
                    continue;
                }
                let snapshot;
                (sampler, snapshot) = executor
                    .spawn(async move {
                        if let Some(max) = fan_request {
                            sampler.set_fans_max(max);
                        }
                        let snapshot = sampler.sample(interval, gpu_power, fan_limit);
                        (sampler, snapshot)
                    })
                    .await;
                let alive = this.update(cx, |this, cx| {
                    this.autostart = settings::autostart();
                    if this.fan_request == fan_request {
                        this.fan_request = None;
                    }
                    this.snapshot = Some(snapshot);
                    this.order_apps();
                    cx.notify();
                });
                if alive.is_err() {
                    break;
                }
                executor.timer(interval).await;
            }
        })
        .detach();

        Self {
            focus,
            snapshot: None,
            sort: match settings::get(w!("Sort")) {
                Some(1) => Sort::Memory,
                Some(2) => Sort::Gpu,
                _ => Sort::Cpu,
            },
            settings_open: false,
            on_top,
            autostart: settings::autostart(),
            minimize_to_tray: settings::enabled(w!("MinimizeToTray"), true),
            close_to_tray: settings::enabled(w!("CloseToTray"), true),
            fan_request: None,
            fan_limit: settings::get(w!("FanLimit")).unwrap_or(85),
            gpu_power: settings::enabled(w!("GpuPower"), false),
            elevate: settings::enabled(settings::ELEVATE, false),
            interval_secs: settings::get(w!("IntervalSecs")).unwrap_or(1).clamp(1, 5),
            theme: settings::get(w!("Theme")).unwrap_or(THEME_SYSTEM),
            headline: settings::get(w!("Headline")).unwrap_or(Kind::Cpu as u32),
            rows: settings::get(w!("Rows")).unwrap_or(u32::MAX),
            show_apps: settings::enabled(w!("ShowApps"), true),
            title_bar_light: None,
        }
    }

    fn fans_max(&self) -> bool {
        let measured = self.snapshot.as_ref().and_then(|s| s.fans.as_ref());
        self.fan_request
            .unwrap_or_else(|| measured.is_some_and(|fans| fans.max))
    }

    fn controls_fans(&self) -> bool {
        let measured = self.snapshot.as_ref().and_then(|s| s.fans.as_ref());
        measured.is_some_and(|fans| fans.error.is_none()) && (self.fan_limit > 0 || self.fans_max())
    }

    /// Runs before the window closes for good.
    fn leave(&self, window: &Window) {
        save_bounds(window);
        if self.fans_max() {
            // Nobody would be left to turn full speed off again. On its own
            // thread because this one has a different COM apartment.
            let _ = std::thread::spawn(|| fans::Fans::open()?.set_max(false)).join();
        }
        if !self.close_to_tray {
            crate::tray::quit();
        }
    }

    fn pick_fan_mode(&mut self, mode: u32) {
        self.fan_request = Some(mode == 1);
    }

    fn fan_modes(&self, theme: Theme, cx: &mut Context<Self>) -> Div {
        let max = self.fans_max();
        div()
            .flex()
            .gap(px(4.0))
            .children(FAN_MODES.map(|(name, value)| {
                chip(
                    "Fan modu",
                    name,
                    value,
                    max == (value == 1),
                    theme,
                    cx,
                    Self::pick_fan_mode,
                )
            }))
    }

    fn order_apps(&mut self) {
        let sort = self.sort;
        if let Some(snapshot) = &mut self.snapshot {
            snapshot.apps.sort_by(|a, b| {
                match sort {
                    Sort::Cpu => b.cpu.total_cmp(&a.cpu),
                    Sort::Memory => b.memory.cmp(&a.memory),
                    Sort::Gpu => b.gpu.total_cmp(&a.gpu),
                }
                .then(b.memory.cmp(&a.memory))
            });
        }
    }

    fn sort_header(
        &self,
        label: &'static str,
        sort: Sort,
        theme: Theme,
        cx: &mut Context<Self>,
    ) -> Stateful<Div> {
        let active = self.sort == sort;
        div()
            .id(label)
            .role(Role::RadioButton)
            .aria_label(format!("{label} sütununa göre sırala"))
            .aria_toggled(if active {
                Toggled::True
            } else {
                Toggled::False
            })
            .tab_index(0)
            .w(VALUE_WIDTH)
            .h(px(26.0))
            .flex()
            .items_center()
            .justify_end()
            .rounded(px(3.0))
            .border_1()
            .border_color(gpui::transparent_black())
            .cursor_pointer()
            .text_color(if active { theme.text } else { theme.muted })
            .hover(|s| s.text_color(theme.text))
            .active(|s| s.bg(theme.track))
            .focus_visible(|s| s.border_color(theme.trace))
            .child(
                div()
                    .border_b_2()
                    .border_color(if active {
                        theme.trace
                    } else {
                        gpui::transparent_black()
                    })
                    .child(label),
            )
            .on_click(cx.listener(move |this, _, _, cx| {
                this.sort = sort;
                settings::set(w!("Sort"), sort as u32);
                this.order_apps();
                cx.notify();
            }))
    }

    fn apps_table(&self, s: &Snapshot, theme: Theme, cx: &mut Context<Self>) -> Div {
        let number = |text: String, zero: bool| {
            div()
                .w(VALUE_WIDTH)
                .flex_none()
                .text_right()
                .text_color(if zero { theme.muted } else { theme.text })
                .child(text)
        };
        div()
            .flex()
            .flex_col()
            .flex_1()
            .min_h_0()
            .text_size(px(13.0))
            .child(
                div()
                    .flex()
                    .items_center()
                    .flex_none()
                    .px(MARGIN)
                    .pt(px(10.0))
                    .pb(px(2.0))
                    .child(div().flex_1().text_color(theme.muted).child("Uygulama"))
                    .child(self.sort_header("CPU", Sort::Cpu, theme, cx))
                    .child(self.sort_header("Bellek", Sort::Memory, theme, cx))
                    .child(self.sort_header("GPU", Sort::Gpu, theme, cx)),
            )
            .child(
                div()
                    .id("apps")
                    .flex_1()
                    .min_h_0()
                    .overflow_y_scroll()
                    .children(s.apps.iter().take(LISTED_APPS).map(|app| {
                        div()
                            .flex()
                            .items_center()
                            .h(px(24.0))
                            .px(MARGIN)
                            .hover(|s| s.bg(theme.track))
                            .child(
                                div()
                                    .flex()
                                    .flex_1()
                                    .min_w_0()
                                    .gap(px(6.0))
                                    .child(div().truncate().child(app.name.clone()))
                                    .when(app.count > 1, |d| {
                                        d.child(
                                            div()
                                                .flex_none()
                                                .text_color(theme.muted)
                                                .child(app.count.to_string()),
                                        )
                                    }),
                            )
                            .child(number(percent1(app.cpu), app.cpu < 0.05))
                            .child(number(bytes(app.memory), false))
                            .child(number(percent1(app.gpu), app.gpu < 0.05))
                    })),
            )
    }

    fn settings_panel(&self, theme: Theme, cx: &mut Context<Self>) -> Stateful<Div> {
        let found = self.snapshot.as_ref().map(readings).unwrap_or_default();
        let present: Vec<_> = KINDS
            .into_iter()
            .filter(|(_, kind)| found.iter().any(|r| r.kind == *kind))
            .map(|(name, kind)| (name, kind as u32))
            .collect();
        let can_set_fans = self
            .snapshot
            .as_ref()
            .and_then(|s| s.fans.as_ref())
            .is_some_and(|fans| fans.error.is_none());
        let mut headlines = present.clone();
        headlines.retain(|&(_, kind)| kind != Kind::Battery as u32);
        div()
            .id("settings")
            .flex_1()
            .min_h_0()
            .overflow_y_scroll()
            .px(MARGIN)
            .py(px(14.0))
            .child(title("Ayarlar").pb(px(8.0)))
            .child(self.chips(
                "Büyük gösterge",
                "Pencerenin en üstünde durur.",
                &headlines,
                |this, value| this.headline == value,
                theme,
                cx,
                |this, value| {
                    this.headline = value;
                    settings::set(w!("Headline"), value);
                },
            ))
            .child(self.chips(
                "Listelenen satırlar",
                "Büyük göstergenin altında görünenler.",
                &present,
                |this, value| this.rows & 1 << value != 0,
                theme,
                cx,
                |this, value| {
                    this.rows ^= 1 << value;
                    settings::set(w!("Rows"), this.rows);
                },
            ))
            .child(self.toggle(
                "Uygulama listesi",
                "Alttaki CPU, bellek ve GPU tablosu.",
                self.show_apps,
                theme,
                cx,
                |this, _, _| {
                    this.show_apps = !this.show_apps;
                    settings::set(w!("ShowApps"), this.show_apps as u32);
                },
            ))
            .child(self.toggle(
                "Windows ile başlat",
                "Oturum açılınca tepside hazır bekler.",
                self.autostart,
                theme,
                cx,
                |this, _, _| {
                    settings::set_autostart(!this.autostart);
                    this.autostart = settings::autostart();
                },
            ))
            .child(self.toggle(
                "Küçültünce tepsiye in",
                "Pencere tamamen kapanır, belleği geri verir.",
                self.minimize_to_tray,
                theme,
                cx,
                |this, _, _| {
                    this.minimize_to_tray = !this.minimize_to_tray;
                    settings::set(w!("MinimizeToTray"), this.minimize_to_tray as u32);
                },
            ))
            .child(self.toggle(
                "Kapatınca tepsiye in",
                "Kapalıyken pencereyle birlikte tepsi simgesi de kapanır.",
                self.close_to_tray,
                theme,
                cx,
                |this, _, _| {
                    this.close_to_tray = !this.close_to_tray;
                    settings::set(w!("CloseToTray"), this.close_to_tray as u32);
                },
            ))
            .child(self.toggle(
                "Üstte tut",
                "Diğer pencerelerin önünde kalır.",
                self.on_top,
                theme,
                cx,
                |this, window, _| {
                    this.on_top = !this.on_top;
                    settings::set(w!("OnTop"), this.on_top as u32);
                    keep_on_top(window, this.on_top);
                },
            ))
            .child(self.toggle(
                "NVIDIA güç ölçümü",
                "Watt değerini de gösterir, yaklaşık 20 MB bellek ekler.",
                self.gpu_power,
                theme,
                cx,
                |this, _, _| {
                    this.gpu_power = !this.gpu_power;
                    settings::set(w!("GpuPower"), this.gpu_power as u32);
                },
            ))
            .when(fans::supported(), |d| {
                d.child(self.toggle(
                    "Yönetici izni iste",
                    "Fan hızını ve fan ayarlarını açar. UAC onayı bir kez sorulur.",
                    self.elevate,
                    theme,
                    cx,
                    Self::toggle_elevate,
                ))
            })
            .when(can_set_fans, |d| {
                d.child(self.choice(
                    "Fan modu",
                    "Oto'da hızı HP ayarlar. Pencere kapanınca Oto'ya döner.",
                    self.fans_max() as u32,
                    &FAN_MODES,
                    theme,
                    cx,
                    Self::pick_fan_mode,
                ))
                .child(self.choice(
                    "Isınınca Maks",
                    "CPU, GPU ya da iGPU bu sıcaklıkta.",
                    self.fan_limit,
                    &[("Kapalı", 0), ("80 °C", 80), ("85 °C", 85), ("90 °C", 90)],
                    theme,
                    cx,
                    |this, value| {
                        this.fan_limit = value;
                        settings::set(w!("FanLimit"), value);
                    },
                ))
            })
            .child(self.choice(
                "Ölçüm aralığı",
                "Uzun aralık daha az işlemci harcar.",
                self.interval_secs,
                &[("1 sn", 1), ("2 sn", 2), ("5 sn", 5)],
                theme,
                cx,
                |this, value| {
                    this.interval_secs = value;
                    settings::set(w!("IntervalSecs"), value);
                },
            ))
            .child(self.choice(
                "Tema",
                "Sistem, Windows ayarını izler.",
                self.theme,
                &[
                    ("Sistem", THEME_SYSTEM),
                    ("Koyu", THEME_DARK),
                    ("Açık", THEME_LIGHT),
                ],
                theme,
                cx,
                |this, value| {
                    this.theme = value;
                    settings::set(w!("Theme"), value);
                },
            ))
    }

    fn toggle_elevate(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.elevate = !self.elevate;
        settings::set(settings::ELEVATE, self.elevate as u32);
        if is_elevated() {
            let change = if self.elevate {
                admin::install
            } else {
                admin::uninstall
            };
            cx.background_executor()
                .spawn(async move { change() })
                .detach();
            return;
        }
        if !self.elevate {
            return;
        }
        // Reopens as administrator right away. The prompt blocks its caller.
        let answer = cx.background_executor().spawn(async { elevate() });
        cx.spawn_in(window, async move |this, cx| {
            let accepted = answer.await;
            let _ = this.update_in(cx, |this, window, cx| {
                if accepted {
                    save_bounds(window);
                    window.remove_window();
                } else {
                    this.elevate = false;
                    settings::set(settings::ELEVATE, 0);
                    cx.notify();
                }
            });
        })
        .detach();
    }

    #[allow(clippy::too_many_arguments)]
    fn choice(
        &self,
        label: &'static str,
        hint: &'static str,
        current: u32,
        options: &[(&'static str, u32)],
        theme: Theme,
        cx: &mut Context<Self>,
        change: fn(&mut Self, u32),
    ) -> Div {
        div()
            .flex()
            .items_center()
            .justify_between()
            .h(px(52.0))
            .child(setting_text(label, hint, theme))
            .child(
                div()
                    .flex()
                    .gap(px(4.0))
                    .children(options.iter().map(|&(name, value)| {
                        chip(label, name, value, value == current, theme, cx, change)
                    })),
            )
    }

    /// Like `choice`, with the options on their own line because there are many.
    #[allow(clippy::too_many_arguments)]
    fn chips(
        &self,
        label: &'static str,
        hint: &'static str,
        options: &[(&'static str, u32)],
        active: fn(&Self, u32) -> bool,
        theme: Theme,
        cx: &mut Context<Self>,
        change: fn(&mut Self, u32),
    ) -> Div {
        div()
            .flex()
            .flex_col()
            .gap(px(6.0))
            .py(px(8.0))
            .child(setting_text(label, hint, theme))
            .child(
                div()
                    .flex()
                    .flex_wrap()
                    .gap(px(4.0))
                    .children(options.iter().map(|&(name, value)| {
                        chip(label, name, value, active(self, value), theme, cx, change)
                    })),
            )
    }

    fn footer(&self, theme: Theme, cx: &mut Context<Self>) -> Div {
        let label = if self.settings_open {
            "Ölçümlere dön"
        } else {
            "Ayarlar"
        };
        let own = self
            .snapshot
            .iter()
            .flat_map(|s| &s.apps)
            .find(|app| app.name == env!("CARGO_PKG_NAME"));
        div()
            .flex()
            .flex_none()
            .items_center()
            .justify_between()
            .pl(px(12.0))
            .pr(MARGIN)
            .py(px(4.0))
            .border_t_1()
            .border_color(theme.line)
            .child(
                div()
                    .id("settings-button")
                    .role(Role::Button)
                    .aria_label(label)
                    .tab_index(0)
                    .size(px(32.0))
                    .flex()
                    .items_center()
                    .justify_center()
                    .rounded(px(3.0))
                    .border_1()
                    .border_color(gpui::transparent_black())
                    .when(self.settings_open, |d| d.bg(theme.track))
                    .cursor_pointer()
                    .hover(|s| s.bg(theme.track))
                    .focus_visible(|s| s.border_color(theme.trace))
                    .child(gear(theme.text).size(px(20.0)))
                    .on_click(cx.listener(|this, _, _, cx| {
                        this.settings_open = !this.settings_open;
                        cx.notify();
                    })),
            )
            .children(own.map(|app| {
                facts_line(
                    vec![
                        Fact::plain("bu program".into()),
                        Fact::plain(format!("CPU {}", percent1(app.cpu))),
                        Fact::plain(bytes(app.memory)),
                        Fact::plain(format!("GPU {}", percent1(app.gpu))),
                    ],
                    theme,
                )
            }))
    }

    fn toggle(
        &self,
        label: &'static str,
        hint: &'static str,
        on: bool,
        theme: Theme,
        cx: &mut Context<Self>,
        change: fn(&mut Self, &mut Window, &mut Context<Self>),
    ) -> Stateful<Div> {
        div()
            .id(label)
            .role(Role::CheckBox)
            .aria_label(label)
            .aria_toggled(if on { Toggled::True } else { Toggled::False })
            .tab_index(0)
            .flex()
            .items_center()
            .justify_between()
            .h(px(52.0))
            .rounded(px(3.0))
            .border_1()
            .border_color(gpui::transparent_black())
            .cursor_pointer()
            .active(|s| s.bg(theme.track))
            .focus_visible(|s| s.border_color(theme.trace))
            .child(setting_text(label, hint, theme))
            .child(
                div()
                    .size(px(18.0))
                    .p(px(3.0))
                    .rounded(px(2.0))
                    .border_1()
                    .border_color(if on { theme.trace } else { theme.muted })
                    .when(on, |d| d.child(div().size_full().bg(theme.trace))),
            )
            .on_click(cx.listener(move |this, _, window, cx| {
                change(this, window, cx);
                cx.notify();
            }))
    }
}

impl Render for Monitor {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = Theme::of(window, self.theme);
        if self.title_bar_light != Some(theme.light) {
            self.title_bar_light = Some(theme.light);
            match_title_bar(window, theme.light);
        }
        let root = div()
            .id("root")
            .role(Role::Application)
            .aria_label("hardware-r donanım izleyici")
            .track_focus(&self.focus)
            .on_action(cx.listener(|_, _: &FocusNext, window, cx| window.focus_next(cx)))
            .on_action(cx.listener(|_, _: &FocusPrevious, window, cx| window.focus_prev(cx)))
            .on_action(cx.listener(|this, _: &Back, window, cx| {
                if this.settings_open {
                    this.settings_open = false;
                    cx.notify();
                } else {
                    this.leave(window);
                    window.remove_window();
                }
            }))
            .size_full()
            .flex()
            .flex_col()
            .bg(theme.background)
            .text_color(theme.text)
            // DIN lettering, drawn for instrument panels and legible at small sizes.
            .font_family("Bahnschrift")
            .text_size(px(13.0));

        if self.settings_open {
            return root
                .child(self.settings_panel(theme, cx))
                .child(self.footer(theme, cx));
        }
        let Some(s) = &self.snapshot else {
            return root.child(
                div()
                    .p(MARGIN)
                    .text_color(theme.muted)
                    .child("Sensörler okunuyor, ilk ölçüm birazdan."),
            );
        };

        let mut readings = readings(s);
        let top = readings
            .iter()
            .position(|r| r.kind as u32 == self.headline)
            .unwrap_or(0);
        let headline = readings.remove(top);
        readings.retain(|r| self.rows & 1 << r.kind as u32 != 0);
        let can_set_fans = s.fans.as_ref().is_some_and(|fans| fans.error.is_none());
        let headline_fans = can_set_fans && headline.kind == Kind::Fan;
        let cores = (headline.kind == Kind::Cpu).then(|| s.cpu.cores.clone());

        let viewport = window.viewport_size();
        let columns = if viewport.width >= px(TWO_COLUMNS) {
            2
        } else {
            1
        };
        let mut height = ROW_HEIGHT;
        if !self.show_apps {
            // Without the table the rows share the space it leaves.
            let fans_listed = can_set_fans && readings.iter().any(|r| r.kind == Kind::Fan);
            let headline_height = if cores.is_some() { 172.0 } else { 138.0 };
            let modes = u8::from(headline_fans) + u8::from(fans_listed);
            let taken = headline_height + f32::from(modes) * (FAN_MODES_HEIGHT + 4.0) + 60.0;
            let lines = readings.len().div_ceil(columns).max(1) as f32;
            height = ((f32::from(viewport.height) - taken) / lines)
                .floor()
                .clamp(ROW_HEIGHT, TALLEST_ROW);
        }
        let mut cells: Vec<Div> = readings
            .into_iter()
            .map(|r| {
                let fans = can_set_fans && r.kind == Kind::Fan;
                div()
                    .flex_1()
                    .min_w_0()
                    .child(row(r, height, theme))
                    .when(fans, |d| {
                        d.child(
                            self.fan_modes(theme, cx)
                                .h(px(FAN_MODES_HEIGHT))
                                .py(px(4.0)),
                        )
                    })
            })
            .collect();
        if cells.len() % columns != 0 {
            // Keeps the last row in its own column.
            cells.push(div().flex_1().min_w_0());
        }
        let mut lines = Vec::new();
        while !cells.is_empty() {
            let rest = cells.split_off(columns.min(cells.len()));
            lines.push(div().flex().gap(px(40.0)).children(cells));
            cells = rest;
        }

        // Short windows scroll everything above the footer, so the settings
        // button stays reachable at any height.
        root.child(
            div()
                .id("measurements")
                .flex()
                .flex_col()
                .flex_1()
                .min_h_0()
                .overflow_y_scroll()
                .child(headline_panel(headline, cores, theme))
                .when(headline_fans, |d| {
                    d.child(self.fan_modes(theme, cx).px(MARGIN).pb(px(12.0)))
                })
                .when(!lines.is_empty(), |d| {
                    d.child(
                        div()
                            .flex()
                            .flex_col()
                            .flex_none()
                            .px(MARGIN)
                            .py(px(6.0))
                            .border_t_1()
                            .border_color(theme.line)
                            .children(lines),
                    )
                })
                .when(self.show_apps, |d| {
                    d.child(
                        self.apps_table(s, theme, cx)
                            .min_h(px(160.0))
                            .border_t_1()
                            .border_color(theme.line),
                    )
                }),
        )
        .child(self.footer(theme, cx))
    }
}

fn setting_text(label: &'static str, hint: &'static str, theme: Theme) -> Div {
    div()
        .flex()
        .flex_col()
        .gap(px(1.0))
        .child(div().text_size(px(14.0)).child(label))
        .child(
            div()
                .text_size(px(12.0))
                .text_color(theme.muted)
                .child(hint),
        )
}

/// One measured device, drawn either large at the top or as a row.
struct Reading {
    kind: Kind,
    name: String,
    model: String,
    facts: Vec<Fact>,
    /// Shown only at the top, where there is room.
    extra: Vec<Fact>,
    history: Option<(History, f32)>,
    value: (String, &'static str),
    warn: bool,
}

fn readings(s: &Snapshot) -> Vec<Reading> {
    let mut all = vec![cpu_reading(&s.cpu)];
    all.extend(memory_readings(&s.memory));
    all.extend(s.gpus.iter().map(gpu_reading));
    all.extend(s.fans.iter().map(fan_reading));
    all.extend(s.disks.iter().map(disk_reading));
    all.extend(s.network.iter().map(network_reading));
    all.extend(s.battery.iter().map(battery_reading));
    all
}

fn headline_panel(reading: Reading, cores: Option<Vec<f32>>, theme: Theme) -> Div {
    let (number, unit) = reading.value;
    let mut facts = reading.facts;
    facts.extend(reading.extra);
    div()
        .flex()
        .flex_col()
        .flex_none()
        .px(MARGIN)
        .pt(px(14.0))
        .pb(px(12.0))
        .child(
            div()
                .flex()
                .justify_between()
                .gap(px(12.0))
                .child(title(reading.name).flex_none())
                .child(
                    div()
                        .truncate()
                        .text_color(theme.muted)
                        .child(reading.model),
                ),
        )
        .child(
            div()
                .flex()
                .items_end()
                .mt(px(4.0))
                .child(
                    div()
                        .flex()
                        .items_end()
                        .gap(px(6.0))
                        .w(px(if unit.is_empty() { 132.0 } else { 176.0 }))
                        .flex_none()
                        .when(reading.warn, |d| d.text_color(theme.warn))
                        .child(
                            div()
                                .text_size(px(54.0))
                                .line_height(px(58.0))
                                .font_weight(FontWeight::LIGHT)
                                .child(number),
                        )
                        .child(div().pb(px(8.0)).text_size(px(16.0)).child(unit)),
                )
                .children(
                    reading
                        .history
                        .map(|(history, max)| trace(history, max, theme).flex_1().h(px(58.0))),
                ),
        )
        .children(cores.map(|cores| core_bars(cores, theme)))
        .child(facts_line(facts, theme).mt(px(8.0)))
}

fn core_bars(cores: Vec<f32>, theme: Theme) -> gpui::Canvas<()> {
    canvas(
        |_, _, _| {},
        move |bounds, _, window, _| {
            let gap = px(4.0);
            let count = cores.len().max(1) as f32;
            let width = (bounds.size.width + gap) / count - gap;
            for (i, load) in cores.iter().enumerate() {
                let x = bounds.origin.x + (width + gap) * i as f32;
                let height = bounds.size.height * (load / 100.0);
                window.paint_quad(fill(
                    Bounds::new(point(x, bounds.origin.y), size(width, bounds.size.height)),
                    theme.track,
                ));
                window.paint_quad(fill(
                    Bounds::new(point(x, bounds.bottom() - height), size(width, height)),
                    theme.trace,
                ));
            }
        },
    )
    .w_full()
    .h(px(24.0))
    .mt(px(10.0))
}

fn chip(
    group: &'static str,
    name: &'static str,
    value: u32,
    active: bool,
    theme: Theme,
    cx: &mut Context<Monitor>,
    change: fn(&mut Monitor, u32),
) -> Stateful<Div> {
    let label = SharedString::from(format!("{group}: {name}"));
    div()
        .id(label.clone())
        .role(Role::RadioButton)
        .aria_label(label)
        .aria_toggled(if active {
            Toggled::True
        } else {
            Toggled::False
        })
        .tab_index(0)
        .h(px(28.0))
        .px(px(9.0))
        .flex()
        .items_center()
        .rounded(px(3.0))
        .border_1()
        .border_color(if active { theme.muted } else { theme.line })
        .text_color(if active { theme.text } else { theme.muted })
        .when(active, |d| d.bg(theme.track))
        .cursor_pointer()
        .hover(|s| s.text_color(theme.text))
        .active(|s| s.bg(theme.track))
        .focus_visible(|s| s.border_color(theme.trace))
        .child(name)
        .on_click(cx.listener(move |this, _, _, cx| {
            change(this, value);
            cx.notify();
        }))
}

/// Settings glyph: eight teeth around a hub.
fn gear(color: Hsla) -> gpui::Canvas<()> {
    canvas(
        |_, _, _| {},
        move |bounds, _, window, _| {
            let center = bounds.center();
            let unit = bounds.size.width / 20.0;
            let at = |radius: f32, degrees: f32| {
                let (sin, cos) = degrees.to_radians().sin_cos();
                point(
                    center.x + unit * (radius * cos),
                    center.y + unit * (radius * sin),
                )
            };
            let teeth = (0..8).flat_map(|tooth| {
                let middle = tooth as f32 * 45.0;
                [(6.2, -14.0), (8.6, -9.0), (8.6, 9.0), (6.2, 14.0)]
                    .map(|(radius, offset)| at(radius, middle + offset))
            });
            let hub = (0..24).map(|i| at(2.7, i as f32 * 15.0));
            for outline in [teeth.collect::<Vec<_>>(), hub.collect()] {
                let mut path = PathBuilder::stroke(px(1.4));
                path.move_to(outline[0]);
                outline[1..].iter().for_each(|p| path.line_to(*p));
                path.close();
                if let Ok(path) = path.build() {
                    window.paint_path(path, color);
                }
            }
        },
    )
}

struct Fact {
    text: String,
    warn: bool,
}

impl Fact {
    fn plain(text: String) -> Self {
        Self { text, warn: false }
    }

    fn temperature(celsius: f32, limit: f32) -> Self {
        Self {
            text: format!("{celsius:.0} °C"),
            warn: celsius >= limit,
        }
    }
}

fn facts_line(facts: Vec<Fact>, theme: Theme) -> Div {
    div()
        .flex()
        .gap(px(12.0))
        .overflow_hidden()
        .whitespace_nowrap()
        .text_size(px(12.0))
        .text_color(theme.muted)
        .children(facts.into_iter().map(|fact| {
            div()
                .flex_none()
                .when(fact.warn, |d| d.text_color(theme.warn))
                .child(fact.text)
        }))
}

fn title(text: impl Into<SharedString>) -> Div {
    div()
        .text_size(px(14.0))
        .font_weight(FontWeight::SEMIBOLD)
        .child(text.into())
}

fn row(reading: Reading, height: f32, theme: Theme) -> Div {
    let (number, unit) = reading.value;
    let name = if reading.model.is_empty() {
        reading.name
    } else {
        format!("{} · {}", reading.name, reading.model)
    };
    div()
        .flex()
        .items_center()
        .h(px(height))
        .child(
            div()
                .flex()
                .flex_col()
                .flex_1()
                .min_w_0()
                .gap(px(1.0))
                .child(title(name).truncate())
                .child(facts_line(reading.facts, theme)),
        )
        .children(reading.history.map(|(history, max)| {
            trace(history, max, theme)
                .flex_none()
                .w(TRACE_WIDTH)
                .h(px(height - 18.0))
                .ml(px(12.0))
        }))
        .child(
            div()
                .flex()
                .items_end()
                .justify_end()
                .gap(px(3.0))
                .w(READING_WIDTH)
                .flex_none()
                .when(reading.warn, |d| d.text_color(theme.warn))
                .child(div().text_size(px(20.0)).child(number))
                .when(!unit.is_empty(), |d| {
                    d.child(
                        div()
                            .pb(px(3.0))
                            .text_size(px(11.0))
                            .text_color(theme.muted)
                            .child(unit),
                    )
                }),
        )
}

fn cpu_reading(cpu: &Cpu) -> Reading {
    let mut facts = Vec::new();
    if let Some(mhz) = cpu.mhz {
        facts.push(Fact::plain(format!(
            "{} GHz",
            decimal(mhz as f64 / 1000.0, 2)
        )));
    }
    if let Some(temp) = cpu.temp {
        facts.push(Fact::temperature(temp, HOT_CPU));
    }
    facts.push(Fact::plain(format!("{} işlem", cpu.processes)));
    Reading {
        kind: Kind::Cpu,
        name: "CPU".into(),
        model: cpu.name.clone(),
        facts,
        extra: vec![Fact::plain(format!("{} iş parçacığı", cpu.threads))],
        history: Some((cpu.history, 100.0)),
        value: percent(cpu.load),
        warn: false,
    }
}

fn memory_readings(m: &Memory) -> [Reading; 2] {
    [
        ("Bellek", m.used, m.total, m.load, m.history),
        (
            "Sanal bellek",
            m.virtual_used,
            m.virtual_total,
            m.virtual_load,
            m.virtual_history,
        ),
    ]
    .map(|(name, used, total, load, history)| Reading {
        kind: Kind::Memory,
        name: name.into(),
        model: String::new(),
        facts: vec![Fact::plain(format!("{} / {}", bytes(used), bytes(total)))],
        extra: Vec::new(),
        history: Some((history, 100.0)),
        value: percent(load),
        warn: load >= FULL_MEMORY,
    })
}

fn gpu_reading(gpu: &Gpu) -> Reading {
    let mut facts = Vec::new();
    if gpu.asleep {
        facts.push(Fact::plain("boşta, pil için uyandırılmıyor".into()));
    } else {
        if let Some(temp) = gpu.temp {
            facts.push(Fact::temperature(temp, HOT_GPU));
        }
        if let Some(watts) = gpu.watts {
            facts.push(Fact::plain(format!("{watts:.0} W")));
        }
        if let Some(mhz) = gpu.mhz {
            facts.push(Fact::plain(format!("{mhz} MHz")));
        }
        facts.push(Fact::plain(format!(
            "{} / {}",
            bytes(gpu.memory_used),
            bytes(gpu.memory_total)
        )));
    }
    let (kind, name) = if gpu.integrated() {
        (Kind::Igpu, "iGPU")
    } else {
        (Kind::Gpu, "GPU")
    };
    Reading {
        kind,
        name: name.into(),
        model: gpu.name.clone(),
        facts,
        extra: Vec::new(),
        history: Some((gpu.history, 100.0)),
        value: percent(gpu.load),
        warn: false,
    }
}

fn fan_reading(fans: &Fans) -> Reading {
    // Full height at the usual top speed of a laptop fan.
    const FULL: f32 = 5000.0;
    let (mut facts, value) = match &fans.error {
        Some(error) => (
            vec![Fact::plain(format!("okunamadı: {error}"))],
            ("-".into(), ""),
        ),
        None => (
            vec![
                Fact::plain(format!("CPU {}", fans.cpu)),
                Fact::plain(format!("GPU {}", fans.gpu)),
            ],
            (fans.cpu.max(fans.gpu).to_string(), "rpm"),
        ),
    };
    if fans.guarded {
        facts.push(Fact {
            text: "ısındı, Maks açıldı".into(),
            warn: true,
        });
    }
    Reading {
        kind: Kind::Fan,
        name: "Fan".into(),
        model: String::new(),
        facts,
        extra: Vec::new(),
        history: Some((fans.history, fans.history.max().max(FULL))),
        value,
        warn: false,
    }
}

fn disk_reading(disk: &Disk) -> Reading {
    // Same idea as the network trace: background writes should stay flat.
    const QUIET: f32 = 10.0 * 1024.0 * 1024.0;
    let mut facts = vec![Fact {
        text: format!("{} boş", bytes(disk.free)),
        warn: (disk.free as f64) < disk.total as f64 * LOW_DISK,
    }];
    if let Some(temp) = disk.temp {
        facts.push(Fact::temperature(temp, HOT_DISK));
    }
    facts.push(Fact::plain(format!("oku {}", rate(disk.read))));
    facts.push(Fact::plain(format!("yaz {}", rate(disk.write))));
    Reading {
        kind: Kind::Disk,
        name: disk.letters.clone(),
        model: disk.model.clone(),
        facts,
        extra: vec![Fact::plain(format!("etkin %{:.0}", disk.load))],
        history: Some((disk.history, disk.history.max().max(QUIET))),
        value: rate_parts(disk.read + disk.write),
        warn: false,
    }
}

fn network_reading(network: &Network) -> Reading {
    // Scaled to the busiest second shown, but never so far that idle chatter looks busy.
    const QUIET: f32 = 256.0 * 1024.0;
    Reading {
        kind: Kind::Network,
        name: network.name.clone(),
        model: String::new(),
        facts: vec![
            Fact::plain(format!("indirme {}", rate(network.down))),
            Fact::plain(format!("yükleme {}", rate(network.up))),
        ],
        extra: Vec::new(),
        history: Some((network.history, network.history.max().max(QUIET))),
        value: rate_parts(network.down + network.up),
        warn: false,
    }
}

fn battery_reading(battery: &Battery) -> Reading {
    let mut facts = vec![Fact::plain(
        match (battery.on_ac, battery.charging) {
            (_, true) => "şarj oluyor",
            (true, false) => "prizde",
            (false, false) => "pilde",
        }
        .into(),
    )];
    if let Some(watts) = battery.watts {
        facts.push(Fact::plain(format!("{} W", decimal(watts as f64, 1))));
    }
    if let Some(minutes) = battery.minutes_left {
        facts.push(Fact::plain(format!(
            "{} sa {} dk kaldı",
            minutes / 60,
            minutes % 60
        )));
    }
    Reading {
        kind: Kind::Battery,
        name: "Pil".into(),
        model: String::new(),
        facts,
        extra: Vec::new(),
        history: None,
        value: percent(battery.percent),
        warn: !battery.on_ac && battery.percent <= LOW_BATTERY,
    }
}

/// The last 60 readings, newest at the right edge.
fn trace(history: History, max: f32, theme: Theme) -> gpui::Canvas<()> {
    let values = history.0;
    canvas(
        |_, _, _| {},
        move |bounds, _, window, _| {
            let base = bounds.bottom() - px(1.0);
            window.paint_quad(fill(
                Bounds::new(
                    point(bounds.origin.x, base),
                    size(bounds.size.width, px(1.0)),
                ),
                theme.track,
            ));
            let step = bounds.size.width / (HISTORY - 1) as f32;
            let height = bounds.size.height - px(2.0);
            let points: Vec<_> = values
                .iter()
                .enumerate()
                .filter(|(_, v)| !v.is_nan())
                .map(|(i, v)| {
                    point(
                        bounds.origin.x + step * i as f32,
                        base - height * (v / max).clamp(0.0, 1.0),
                    )
                })
                .collect();
            let [first, .., last] = points[..] else {
                return;
            };

            let mut area = PathBuilder::fill();
            area.move_to(point(first.x, base));
            points.iter().for_each(|p| area.line_to(*p));
            area.line_to(point(last.x, base));
            area.close();
            if let Ok(path) = area.build() {
                window.paint_path(path, theme.trace.opacity(0.18));
            }
            let mut line = PathBuilder::stroke(px(1.5));
            line.move_to(first);
            points[1..].iter().for_each(|p| line.line_to(*p));
            if let Ok(path) = line.build() {
                window.paint_path(path, theme.trace);
            }
        },
    )
}

fn decimal(value: f64, digits: usize) -> String {
    format!("{value:.digits$}").replace('.', ",")
}

fn percent(value: f32) -> (String, &'static str) {
    (format!("%{value:.0}"), "")
}

fn percent1(value: f32) -> String {
    format!("%{}", decimal(value as f64, 1))
}

fn bytes(value: u64) -> String {
    const MB: f64 = 1024.0 * 1024.0;
    let mb = value as f64 / MB;
    if mb < 1000.0 {
        format!("{mb:.0} MB")
    } else if mb < 100.0 * 1024.0 {
        format!("{} GB", decimal(mb / 1024.0, 1))
    } else {
        format!("{:.0} GB", mb / 1024.0)
    }
}

fn rate_parts(per_second: f64) -> (String, &'static str) {
    let kb = per_second / 1024.0;
    let mb = kb / 1024.0;
    if kb < 1000.0 {
        (format!("{kb:.0}"), "KB/sn")
    } else if mb < 100.0 {
        (decimal(mb, 1), "MB/sn")
    } else if mb < 1000.0 {
        (format!("{mb:.0}"), "MB/sn")
    } else {
        (decimal(mb / 1024.0, 1), "GB/sn")
    }
}

fn rate(per_second: f64) -> String {
    let (number, unit) = rate_parts(per_second);
    format!("{number} {unit}")
}
