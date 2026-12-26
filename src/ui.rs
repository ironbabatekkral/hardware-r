use crate::sampler::{Battery, Disk, Gpu, HISTORY, History, Network, Sampler, Snapshot};
use crate::settings;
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
    HWND_NOTOPMOST, HWND_TOPMOST, IsIconic, SWP_NOACTIVATE, SWP_NOMOVE, SWP_NOSIZE, SetWindowPos,
};
use windows::core::{PCWSTR, w};

pub const TITLE_WIDE: PCWSTR = w!("hardware-r");
pub const WINDOW_CLASS: PCWSTR = w!("Zed::Window");
const DEFAULT_SIZE: (f32, f32) = (500.0, 820.0);
const MIN_SIZE: (f32, f32) = (440.0, 420.0);
const MARGIN: Pixels = px(20.0);
const TRACE_WIDTH: Pixels = px(92.0);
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

struct Monitor {
    focus: FocusHandle,
    snapshot: Option<Snapshot>,
    sort: Sort,
    settings_open: bool,
    on_top: bool,
    autostart: bool,
    minimize_to_tray: bool,
    gpu_power: bool,
    interval_secs: u32,
    theme: u32,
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
            window.on_window_should_close(cx, |window, _| {
                save_bounds(window);
                true
            });
            cx.activate(true);
            cx.new(|cx| Monitor::new(window, cx))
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
            if this.minimize_to_tray && is_minimized(window) {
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
        cx.spawn(async move |this, cx| {
            let executor = cx.background_executor().clone();
            let mut sampler = executor.spawn(async { Sampler::new() }).await;
            // The first reading needs two measurements, taken close together.
            executor.timer(Duration::from_millis(250)).await;
            loop {
                let Ok((interval, gpu_power)) =
                    this.read_with(cx, |this, _| (this.interval_secs, this.gpu_power))
                else {
                    break;
                };
                let interval = Duration::from_secs(interval.into());
                if unsafe { IsIconic(HWND(handle as *mut c_void)) }.as_bool() {
                    executor.timer(interval).await;
                    continue;
                }
                let snapshot;
                (sampler, snapshot) = executor
                    .spawn(async move {
                        let snapshot = sampler.sample(interval, gpu_power);
                        (sampler, snapshot)
                    })
                    .await;
                let alive = this.update(cx, |this, cx| {
                    this.autostart = settings::autostart();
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
            gpu_power: settings::enabled(w!("GpuPower"), false),
            interval_secs: settings::get(w!("IntervalSecs")).unwrap_or(1).clamp(1, 5),
            theme: settings::get(w!("Theme")).unwrap_or(THEME_SYSTEM),
            title_bar_light: None,
        }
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
        div()
            .id("settings")
            .flex_1()
            .min_h_0()
            .overflow_y_scroll()
            .px(MARGIN)
            .py(px(14.0))
            .child(title("Ayarlar").pb(px(8.0)))
            .child(self.toggle(
                "Windows ile başlat",
                "Oturum açılınca tepside hazır bekler.",
                self.autostart,
                theme,
                cx,
                |this, _| {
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
                |this, _| {
                    this.minimize_to_tray = !this.minimize_to_tray;
                    settings::set(w!("MinimizeToTray"), this.minimize_to_tray as u32);
                },
            ))
            .child(self.toggle(
                "Üstte tut",
                "Diğer pencerelerin önünde kalır.",
                self.on_top,
                theme,
                cx,
                |this, window| {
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
                |this, _| {
                    this.gpu_power = !this.gpu_power;
                    settings::set(w!("GpuPower"), this.gpu_power as u32);
                },
            ))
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

    #[allow(clippy::too_many_arguments)]
    fn choice(
        &self,
        label: &'static str,
        hint: &'static str,
        current: u32,
        options: &'static [(&'static str, u32)],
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
                        let active = value == current;
                        div()
                            .id(name)
                            .role(Role::RadioButton)
                            .aria_label(format!("{label}: {name}"))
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
            .py(px(6.0))
            .border_t_1()
            .border_color(theme.line)
            .child(
                div()
                    .id("settings-button")
                    .role(Role::Button)
                    .aria_label(label)
                    .tab_index(0)
                    .h(px(28.0))
                    .px(px(8.0))
                    .flex()
                    .items_center()
                    .rounded(px(3.0))
                    .border_1()
                    .border_color(gpui::transparent_black())
                    .cursor_pointer()
                    .hover(|s| s.bg(theme.track))
                    .focus_visible(|s| s.border_color(theme.trace))
                    .child(label)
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
        change: fn(&mut Self, &Window),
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
                change(this, window);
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
                    save_bounds(window);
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

        let hardware = div()
            .flex()
            .flex_col()
            .flex_none()
            .px(MARGIN)
            .py(px(6.0))
            .border_t_1()
            .border_b_1()
            .border_color(theme.line)
            .children(memory_rows(s, theme))
            .children(s.gpus.iter().map(|gpu| gpu_row(gpu, theme)))
            .children(s.disks.iter().map(|disk| disk_row(disk, theme)))
            .children(s.network.iter().map(|network| network_row(network, theme)))
            .children(s.battery.iter().map(|battery| battery_row(battery, theme)));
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
                .child(cpu_panel(s, theme))
                .child(hardware)
                .child(self.apps_table(s, theme, cx).min_h(px(160.0))),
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

fn cpu_panel(s: &Snapshot, theme: Theme) -> Div {
    let cpu = &s.cpu;
    let cores = cpu.cores.clone();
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
    facts.push(Fact::plain(format!("{} iş parçacığı", cpu.threads)));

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
                .child(title("CPU"))
                .child(div().text_color(theme.muted).child(cpu.name.clone())),
        )
        .child(
            div()
                .flex()
                .items_end()
                .mt(px(4.0))
                .child(
                    div()
                        .w(px(132.0))
                        .flex_none()
                        .text_size(px(54.0))
                        .line_height(px(58.0))
                        .font_weight(FontWeight::LIGHT)
                        .child(percent(cpu.load)),
                )
                .child(trace(&cpu.history, 100.0, theme).flex_1().h(px(58.0))),
        )
        .child(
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
            .mt(px(10.0)),
        )
        .child(facts_line(facts, theme).mt(px(8.0)))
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

fn row(
    name: String,
    facts: Vec<Fact>,
    history: Option<(&History, f32)>,
    value: Option<f32>,
    warn: bool,
    theme: Theme,
) -> Div {
    div()
        .flex()
        .items_center()
        .h(px(44.0))
        .child(
            div()
                .flex()
                .flex_col()
                .flex_1()
                .min_w_0()
                .gap(px(1.0))
                .child(title(name).truncate())
                .child(facts_line(facts, theme)),
        )
        .children(history.map(|(history, max)| {
            // A row without a headline value gives that room to its trace.
            let width = match value {
                Some(_) => TRACE_WIDTH,
                None => TRACE_WIDTH + VALUE_WIDTH,
            };
            trace(history, max, theme)
                .flex_none()
                .w(width)
                .h(px(26.0))
                .ml(px(12.0))
        }))
        .children(value.map(|value| {
            div()
                .w(VALUE_WIDTH)
                .flex_none()
                .text_right()
                .text_size(px(20.0))
                .when(warn, |d| d.text_color(theme.warn))
                .child(percent(value))
        }))
}

fn memory_rows(s: &Snapshot, theme: Theme) -> [Div; 2] {
    let m = &s.memory;
    [
        ("Bellek", m.used, m.total, m.load, &m.history),
        (
            "Sanal bellek",
            m.virtual_used,
            m.virtual_total,
            m.virtual_load,
            &m.virtual_history,
        ),
    ]
    .map(|(name, used, total, load, history)| {
        row(
            name.into(),
            vec![Fact::plain(format!("{} / {}", bytes(used), bytes(total)))],
            Some((history, 100.0)),
            Some(load),
            load >= FULL_MEMORY,
            theme,
        )
    })
}

fn gpu_row(gpu: &Gpu, theme: Theme) -> Div {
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
    let kind = if gpu.integrated() { "iGPU" } else { "GPU" };
    row(
        format!("{kind} · {}", gpu.name),
        facts,
        Some((&gpu.history, 100.0)),
        Some(gpu.load),
        false,
        theme,
    )
}

fn disk_row(disk: &Disk, theme: Theme) -> Div {
    let mut facts = vec![Fact {
        text: format!("{} boş", bytes(disk.free)),
        warn: (disk.free as f64) < disk.total as f64 * LOW_DISK,
    }];
    if let Some(temp) = disk.temp {
        facts.push(Fact::temperature(temp, HOT_DISK));
    }
    facts.push(Fact::plain(format!("oku {}", rate(disk.read))));
    facts.push(Fact::plain(format!("yaz {}", rate(disk.write))));
    row(
        format!("{} {}", disk.letters, disk.model),
        facts,
        Some((&disk.history, 100.0)),
        Some(disk.load),
        false,
        theme,
    )
}

fn network_row(network: &Network, theme: Theme) -> Div {
    // Scaled to the busiest second shown, but never so far that idle chatter looks busy.
    const QUIET: f32 = 256.0 * 1024.0;
    row(
        network.name.clone(),
        vec![
            Fact::plain(format!("indirme {}", rate(network.down))),
            Fact::plain(format!("yükleme {}", rate(network.up))),
        ],
        Some((&network.history, network.history.max().max(QUIET))),
        None,
        false,
        theme,
    )
}

fn battery_row(battery: &Battery, theme: Theme) -> Div {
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
    row(
        "Pil".into(),
        facts,
        None,
        Some(battery.percent),
        !battery.on_ac && battery.percent <= LOW_BATTERY,
        theme,
    )
}

/// The last 60 readings, newest at the right edge.
fn trace(history: &History, max: f32, theme: Theme) -> gpui::Canvas<()> {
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

fn percent(value: f32) -> String {
    format!("%{value:.0}")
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

fn rate(per_second: f64) -> String {
    let kb = per_second / 1024.0;
    if kb < 1000.0 {
        format!("{kb:.0} KB/sn")
    } else {
        format!("{} MB/sn", decimal(kb / 1024.0, 1))
    }
}
