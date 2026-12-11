#![windows_subsystem = "windows"]
use eframe::egui;
use sim_display::config::{self, Config, Rule, WindowRule};
use sim_display::display::{self, MonitorState, Profile};
use sim_display::engine::{self, Cmd, SharedRef};
use sim_display::{sys, tray};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use std::time::{Duration, Instant};

fn modify(sh: &SharedRef, f: impl FnOnce(&mut Config)) {
    let result = {
        let mut g = engine::lock(sh);
        f(&mut g.cfg);
        config::save(&g.cfg)
    };
    engine::notify_changed(sh);
    if let Err(e) = result {
        engine::log(sh, format!("save failed: {e:#}"));
    }
}

fn monitor_label(monitors: &[MonitorState], path: &Option<String>, none_label: &str) -> String {
    match path {
        None => none_label.to_string(),
        Some(p) => monitors
            .iter()
            .find(|m| &m.device_path == p)
            .map(|m| m.name.clone())
            .unwrap_or_else(|| "(monitor not connected)".to_string()),
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Page {
    Overview,
    Layouts,
    Games,
    Automation,
    Settings,
    Activity,
}

fn monitor_map(ui: &mut egui::Ui, monitors: &[MonitorState], height: f32, id_salt: &str) {
    let width = ui.available_width().max(160.0);
    let (canvas, _) = ui.allocate_exact_size(egui::vec2(width, height), egui::Sense::hover());
    let painter = ui.painter_at(canvas);
    painter.rect_filled(canvas, 8.0, egui::Color32::from_rgb(23, 28, 35));

    let connected: Vec<_> = monitors
        .iter()
        .filter(|m| m.width > 0 && m.height > 0)
        .collect();
    if connected.is_empty() {
        painter.text(
            canvas.center(),
            egui::Align2::CENTER_CENTER,
            "No monitor layout available",
            egui::FontId::proportional(14.0),
            egui::Color32::from_rgb(155, 165, 178),
        );
        return;
    }

    let min_x = connected.iter().map(|m| i64::from(m.x)).min().unwrap_or(0);
    let min_y = connected.iter().map(|m| i64::from(m.y)).min().unwrap_or(0);
    let max_x = connected
        .iter()
        .map(|m| i64::from(m.x) + i64::from(m.width))
        .max()
        .unwrap_or(min_x + 1);
    let max_y = connected
        .iter()
        .map(|m| i64::from(m.y) + i64::from(m.height))
        .max()
        .unwrap_or(min_y + 1);
    let span_w = (max_x - min_x).max(1) as f32;
    let span_h = (max_y - min_y).max(1) as f32;
    let inner = canvas.shrink(16.0);
    let scale = (inner.width() / span_w).min(inner.height() / span_h);
    let map_size = egui::vec2(span_w * scale, span_h * scale);
    let origin = inner.center() - map_size * 0.5;
    let colors = [
        egui::Color32::from_rgb(56, 117, 184),
        egui::Color32::from_rgb(46, 151, 139),
        egui::Color32::from_rgb(145, 105, 190),
        egui::Color32::from_rgb(190, 125, 65),
    ];

    for (index, monitor) in connected.iter().enumerate() {
        let rect = egui::Rect::from_min_size(
            origin
                + egui::vec2(
                    (i64::from(monitor.x) - min_x) as f32 * scale,
                    (i64::from(monitor.y) - min_y) as f32 * scale,
                ),
            egui::vec2(monitor.width as f32 * scale, monitor.height as f32 * scale),
        );
        let primary = monitor.x == 0 && monitor.y == 0;
        let fill = colors[index % colors.len()];
        painter.rect_filled(rect, 5.0, fill.gamma_multiply(0.58));
        painter.rect_stroke(
            rect,
            5.0,
            egui::Stroke::new(
                if primary { 2.0_f32 } else { 1.0_f32 },
                if primary {
                    egui::Color32::from_rgb(245, 190, 90)
                } else {
                    fill
                },
            ),
        );
        if rect.width() >= 72.0 && rect.height() >= 42.0 {
            painter.text(
                rect.center() - egui::vec2(0.0, 7.0),
                egui::Align2::CENTER_CENTER,
                format!("Display {}", index + 1),
                egui::FontId::proportional(13.0),
                egui::Color32::WHITE,
            );
            painter.text(
                rect.center() + egui::vec2(0.0, 10.0),
                egui::Align2::CENTER_CENTER,
                format!("{} x {}", monitor.width, monitor.height),
                egui::FontId::proportional(10.0),
                egui::Color32::from_rgb(215, 224, 233),
            );
        } else {
            painter.text(
                rect.center(),
                egui::Align2::CENTER_CENTER,
                format!("{}", index + 1),
                egui::FontId::proportional(13.0),
                egui::Color32::WHITE,
            );
        }
        let hit = ui.interact(
            rect,
            ui.make_persistent_id(("monitor-map", id_salt, index)),
            egui::Sense::hover(),
        );
        hit.on_hover_text(format!(
            "{}\n{} x {} @ {} Hz\nPosition: {}, {}\nScale: {}%{}",
            monitor.name,
            monitor.width,
            monitor.height,
            monitor.refresh,
            monitor.x,
            monitor.y,
            monitor.scale,
            if primary { "\nPrimary display" } else { "" }
        ));
    }
}

struct App {
    shared: SharedRef,
    tray_ok: Arc<AtomicBool>,
    hide_pending: Option<Instant>,
    page: Page,
    monitors: Vec<MonitorState>,
    last_monitor_refresh: Instant,
    last_monitor_error: Option<String>,
    startup_on: bool,
    exclude_text: String,
    exclude_loaded: bool,
    // forms
    cap_name: String,
    sim_name: String,
    sim_hz: u32,
    sim_w: u32,
    sim_h: u32,
    rule_exe: String,
    rule_profile: String,
    rule_launch: String,
    rule_revert: bool,
    rule_alttab: bool,
    rule_isolate: bool,
    rule_keep: Option<String>,
    win_mode: usize, // 0 none, 1 span all, 2 custom rect
    borderless: bool,
    delay_ms: u64,
    rect: [i32; 4],
}

impl App {
    fn new(shared: SharedRef, tray_ok: Arc<AtomicBool>, start_hidden: bool) -> Self {
        let monitors = match display::capture() {
            Ok(monitors) => monitors,
            Err(e) => {
                engine::log(&shared, format!("could not read connected monitors: {e:#}"));
                Vec::new()
            }
        };
        App {
            shared,
            tray_ok,
            hide_pending: if start_hidden {
                Some(Instant::now())
            } else {
                None
            },
            page: Page::Overview,
            monitors,
            last_monitor_refresh: Instant::now(),
            last_monitor_error: None,
            startup_on: sys::startup_enabled(),
            exclude_text: String::new(),
            exclude_loaded: false,
            cap_name: "desktop".into(),
            sim_name: "sim".into(),
            sim_hz: 240,
            sim_w: 1920,
            sim_h: 1080,
            rule_exe: String::new(),
            rule_profile: String::new(),
            rule_launch: String::new(),
            rule_revert: true,
            rule_alttab: false,
            rule_isolate: false,
            rule_keep: None,
            win_mode: 1,
            borderless: true,
            delay_ms: 3000,
            rect: [-1920, 0, 5760, 1080],
        }
    }

    fn refresh_monitors(&mut self) {
        match display::capture() {
            Ok(monitors) => {
                self.monitors = monitors;
                self.last_monitor_error = None;
            }
            Err(e) => {
                let error = format!("{e:#}");
                if self.last_monitor_error.as_deref() != Some(&error) {
                    engine::log(&self.shared, format!("monitor refresh failed: {error}"));
                    self.last_monitor_error = Some(error);
                }
            }
        }
    }
}

impl eframe::App for App {
    fn update(&mut self, ctx: &egui::Context, _frame: &mut eframe::Frame) {
        let focused = ctx.input(|i| i.viewport().focused.unwrap_or(false));
        ctx.request_repaint_after(if focused {
            Duration::from_secs(1)
        } else {
            Duration::from_secs(10)
        });
        if focused
            && matches!(self.page, Page::Overview | Page::Layouts)
            && self.last_monitor_refresh.elapsed() >= Duration::from_secs(2)
        {
            self.refresh_monitors();
            self.last_monitor_refresh = Instant::now();
        }
        let sh = self.shared.clone();
        let (cfg, status, logs, elevated) = {
            let g = engine::lock(&sh);
            let logs = if self.page == Page::Activity {
                g.log.iter().cloned().collect()
            } else {
                Vec::new()
            };
            (g.cfg.clone(), g.status.clone(), logs, g.elevated)
        };
        let tray_ok = self.tray_ok.load(Ordering::Relaxed);
        if !self.exclude_loaded {
            self.exclude_text = cfg.fullscreen.exclude.join("\n");
            self.exclude_loaded = true;
        }

        // close button hides to the tray (only if the tray icon exists)
        if tray_ok && ctx.input(|i| i.viewport().close_requested()) {
            ctx.send_viewport_cmd(egui::ViewportCommand::CancelClose);
            sys::hide_main_window();
        }
        // "start hidden": wait for the tray icon, then hide
        if let Some(t) = self.hide_pending {
            if tray_ok {
                sys::hide_main_window();
                self.hide_pending = None;
            } else if t.elapsed() > Duration::from_secs(4) {
                self.hide_pending = None;
            }
        }

        egui::SidePanel::left("sim-display-navigation")
            .resizable(false)
            .exact_width(188.0)
            .show(ctx, |ui| {
                ui.add_space(12.0);
                ui.heading("SIM DISPLAY");
                ui.small("MONITOR CONTROL");
                ui.add_space(18.0);
                ui.small("WORKSPACE");
                for (page, label) in [
                    (Page::Overview, "Overview"),
                    (Page::Layouts, "Display layouts"),
                    (Page::Games, "Game rules"),
                ] {
                    if ui.selectable_label(self.page == page, label).clicked() {
                        self.page = page;
                    }
                }
                ui.add_space(12.0);
                ui.small("PREFERENCES");
                for (page, label) in [
                    (Page::Automation, "Fullscreen automation"),
                    (Page::Settings, "Settings"),
                    (Page::Activity, "Activity log"),
                ] {
                    if ui.selectable_label(self.page == page, label).clicked() {
                        self.page = page;
                    }
                }
                ui.add_space(24.0);
                ui.separator();
                ui.label(format!(
                    "{} monitors  /  {} profiles",
                    self.monitors.len(),
                    cfg.profiles.len()
                ));
            });

        egui::CentralPanel::default().show(ctx, |ui| {
            let (title, subtitle) = match self.page {
                Page::Overview => ("Overview", "Your display setup at a glance"),
                Page::Layouts => ("Display layouts", "Preview and switch saved monitor arrangements"),
                Page::Games => ("Game rules", "Choose what happens when each game starts"),
                Page::Automation => ("Fullscreen automation", "Control automatic monitor isolation"),
                Page::Settings => ("Settings", "Tune startup and detection behavior"),
                Page::Activity => ("Activity log", "Recent actions and recovery messages"),
            };
            ui.horizontal(|ui| {
                ui.vertical(|ui| {
                    ui.heading(title);
                    ui.label(subtitle);
                });
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    if ui.button("Quit").clicked() {
                        std::process::exit(0);
                    }
                    if ui.button("Restore displays").clicked() {
                        engine::send(&sh, Cmd::Revert);
                    }
                    let status_color = if status == "idle" {
                        egui::Color32::from_rgb(116, 190, 145)
                    } else {
                        egui::Color32::from_rgb(245, 190, 90)
                    };
                    ui.colored_label(status_color, format!("● {status}"));
                });
            });
            ui.separator();

            egui::ScrollArea::vertical().auto_shrink([false, false]).show(ui, |ui| {
                if self.page == Page::Overview {
                    if cfg.profiles.is_empty() {
                        egui::Frame::group(ui.style()).show(ui, |ui| {
                            ui.heading("Set up your first display profile");
                            ui.label("No Rust or command-line setup is needed. Start here:");
                            ui.add_space(6.0);
                            ui.label("1. Save your current desktop so you can restore it later.");
                            ui.horizontal(|ui| {
                                ui.text_edit_singleline(&mut self.cap_name);
                                if ui.button("Capture desktop").clicked() && !self.cap_name.trim().is_empty() {
                                    match display::capture() {
                                        Ok(monitors) => {
                                            let name = self.cap_name.trim().to_string();
                                            modify(&sh, move |c| {
                                                c.profiles.insert(
                                                    name.clone(),
                                                    Profile { name, monitors },
                                                );
                                            });
                                        }
                                        Err(e) => engine::log(&sh, format!("capture failed: {e:#}")),
                                    }
                                }
                            });
                            if self.monitors.len() == 3 {
                                ui.label("2. Optionally create a three-screen game layout.");
                                ui.horizontal(|ui| {
                                    ui.text_edit_singleline(&mut self.sim_name);
                                    if ui.button("Create triple profile").clicked()
                                        && !self.sim_name.trim().is_empty()
                                    {
                                        match display::sim_triple(
                                            self.sim_name.trim(),
                                            self.sim_w,
                                            self.sim_h,
                                            self.sim_hz,
                                        ) {
                                            Ok(profile) => {
                                                let name = self.sim_name.trim().to_string();
                                                modify(&sh, move |c| {
                                                    c.profiles.insert(name, profile);
                                                });
                                            }
                                            Err(e) => engine::log(&sh, format!("triple failed: {e:#}")),
                                        }
                                    }
                                });
                            }
                            ui.label("3. Add a game rule to switch layouts automatically.");
                            if ui.button("Set up a game rule").clicked() {
                                self.page = Page::Games;
                            }
                        });
                        ui.add_space(12.0);
                    }
                    let style = ui.style().clone();
                    ui.columns(4, |columns| {
                        let metrics = [
                            ("CONNECTED DISPLAYS", self.monitors.len().to_string()),
                            ("SAVED LAYOUTS", cfg.profiles.len().to_string()),
                            ("GAME RULES", cfg.rules.len().to_string()),
                            (
                                "GAME WATCHER",
                                if cfg.watcher_enabled { "On" } else { "Off" }.to_string(),
                            ),
                        ];
                        for (column, (label, value)) in columns.iter_mut().zip(metrics) {
                            egui::Frame::group(&style).show(column, |ui| {
                                ui.small(label);
                                ui.heading(value);
                            });
                        }
                    });
                    ui.add_space(12.0);
                    egui::Frame::group(ui.style()).show(ui, |ui| {
                        ui.horizontal(|ui| {
                            ui.heading("Current monitor arrangement");
                            if ui.button("Refresh").clicked() {
                                self.refresh_monitors();
                            }
                        });
                        ui.add_space(8.0);
                        monitor_map(ui, &self.monitors, 220.0, "overview-live");
                        ui.small("Gold outline marks the primary display. Hover over a screen for details.");
                        ui.horizontal_wrapped(|ui| {
                            for monitor in &self.monitors {
                                ui.label(format!(
                                    "{}  {} x {} @ {} Hz",
                                    monitor.name, monitor.width, monitor.height, monitor.refresh
                                ));
                            }
                        });
                    });
                    ui.add_space(12.0);
                    ui.horizontal(|ui| {
                        if ui.button("Manage layouts").clicked() {
                            self.page = Page::Layouts;
                        }
                        if ui.button("Configure game rules").clicked() {
                            self.page = Page::Games;
                        }
                        if !elevated {
                            ui.label("Some games may need administrator access.");
                        }
                    });
                    if !elevated {
                        ui.horizontal(|ui| {
                            ui.label("Not running as administrator.");
                            if ui.button("Restart as administrator").clicked() {
                                match sys::restart_as_admin() {
                                    Ok(()) => std::process::exit(0),
                                    Err(e) => engine::log(&sh, format!("{e:#}")),
                                }
                            }
                        });
                    }
                    if tray_ok {
                        ui.small("Closing this window hides it in the system tray.");
                    }
                }

                // ------------------------------------------------ settings
                if self.page == Page::Settings {
                    egui::CollapsingHeader::new("General").default_open(true).show(ui, |ui| {
                    let mut watch = cfg.watcher_enabled;
                    if ui.checkbox(&mut watch, "Watch for games").changed() {
                        modify(&sh, |c| c.watcher_enabled = watch);
                    }
                    let mut hidden = cfg.start_hidden;
                    if ui.checkbox(&mut hidden, "Start hidden in the tray").changed() {
                        modify(&sh, |c| c.start_hidden = hidden);
                    }
                    let mut st = self.startup_on;
                    if ui.checkbox(&mut st, "Start with Windows").changed() {
                        match sys::set_startup(st) {
                            Ok(msg) => engine::log(&sh, msg),
                            Err(e) => engine::log(&sh, format!("startup: {e:#}")),
                        }
                        self.startup_on = sys::startup_enabled();
                    }
                    ui.horizontal(|ui| {
                        let mut v = cfg.poll_ms;
                        ui.label("process check every");
                        if ui.add(egui::DragValue::new(&mut v).range(250..=10000).suffix(" ms")).changed() {
                            modify(&sh, |c| c.poll_ms = v);
                        }
                        let mut a = cfg.alt_tab_delay_s;
                        ui.label("   alt-tab delay");
                        if ui.add(egui::DragValue::new(&mut a).range(1..=30).suffix(" s")).changed() {
                            modify(&sh, |c| c.alt_tab_delay_s = a);
                        }
                        let mut l = cfg.launch_timeout_s;
                        ui.label("   launch timeout");
                        if ui.add(egui::DragValue::new(&mut l).range(10..=1800).suffix(" s")).changed() {
                            modify(&sh, |c| c.launch_timeout_s = l);
                        }
                    });
                    ui.add_space(8.0);
                    ui.small(format!(
                        "When no enabled or active automation needs monitoring, process and focus polling is skipped. Active process checks run every {} ms; focus checks run only when needed.",
                        cfg.poll_ms.max(250)
                    ));
                    });
                }

                // ------------------------------------------------ auto fullscreen
                if self.page == Page::Automation {
                    egui::CollapsingHeader::new("Automatic: fullscreen game -> other monitors off").default_open(true).show(
                    ui,
                    |ui| {
                        let fs = cfg.fullscreen.clone();
                        let mut en = fs.enabled;
                        if ui.checkbox(&mut en, "Switch the other monitors off when a fullscreen game is detected").changed() {
                            modify(&sh, |c| c.fullscreen.enabled = en);
                        }
                        ui.horizontal(|ui| {
                            let mut d = fs.delay_s;
                            ui.label("must be fullscreen for");
                            if ui.add(egui::DragValue::new(&mut d).range(1..=60).suffix(" s")).changed() {
                                modify(&sh, |c| c.fullscreen.delay_s = d);
                            }
                        });
                        let mut r = fs.restore_on_alt_tab;
                        if ui.checkbox(&mut r, "Bring the monitors back when I alt-tab away (and when the game closes)").changed() {
                            modify(&sh, |c| c.fullscreen.restore_on_alt_tab = r);
                        }
                        egui::ComboBox::from_label("monitor to keep")
                            .selected_text(monitor_label(&self.monitors, &fs.keep, "the monitor the game is on"))
                            .show_ui(ui, |ui| {
                                if ui.selectable_label(fs.keep.is_none(), "the monitor the game is on").clicked() {
                                    modify(&sh, |c| c.fullscreen.keep = None);
                                }
                                for m in &self.monitors {
                                    if ui.selectable_label(fs.keep.as_deref() == Some(m.device_path.as_str()), &m.name).clicked() {
                                        let p = m.device_path.clone();
                                        modify(&sh, move |c| c.fullscreen.keep = Some(p));
                                    }
                                }
                            });
                        ui.label("Never trigger for these programs (one exe per line):");
                        if ui.add(egui::TextEdit::multiline(&mut self.exclude_text).desired_rows(4)).changed() {
                            let list: Vec<String> =
                                self.exclude_text.lines().map(|l| l.trim().to_string()).filter(|l| !l.is_empty()).collect();
                            modify(&sh, move |c| c.fullscreen.exclude = list);
                        }
                    },
                    );
                }

                // ------------------------------------------------ monitors
                if self.page == Page::Layouts {
                    ui.heading("Connected displays");
                    ui.label("The preview preserves the relative position and size of each display.");
                    if ui.button("Refresh displays").clicked() {
                        self.refresh_monitors();
                    }
                    ui.add_space(8.0);
                    egui::Frame::group(ui.style()).show(ui, |ui| {
                        monitor_map(ui, &self.monitors, 210.0, "layouts-live");
                    });
                    ui.small("Gold outline marks the primary display. Hover over a screen for details.");
                    ui.add_space(10.0);
                egui::CollapsingHeader::new("Monitors (live)").default_open(false).show(ui, |ui| {
                    if ui.button("Refresh").clicked() {
                        self.refresh_monitors();
                    }
                    for m in self.monitors.clone() {
                        ui.horizontal(|ui| {
                            ui.monospace(format!(
                                "{:<20} {}x{} @{}Hz ({},{}) {}%",
                                m.name, m.width, m.height, m.refresh, m.x, m.y, m.scale
                            ));
                            if ui.button("Test: keep only this one").clicked() {
                                engine::send(&sh, Cmd::Isolate(Some(m.device_path.clone())));
                            }
                        });
                    }
                    ui.label("Use \"Enable all monitors / restore layout\" at the top to undo a test.");
                });
                ui.separator();

                // ------------------------------------------------ profiles
                ui.heading("Profiles");
                if cfg.profiles.is_empty() {
                    ui.label("No saved layouts yet. Capture your current arrangement below.");
                }
                for (name, p) in &cfg.profiles {
                    egui::Frame::group(ui.style()).show(ui, |ui| {
                    ui.horizontal(|ui| {
                        ui.strong(name);
                        ui.label(format!("{} display(s)", p.monitors.len()));
                    });
                    monitor_map(ui, &p.monitors, 150.0, name);
                    ui.horizontal(|ui| {
                        if ui.button("Apply now").clicked() {
                            engine::send(&sh, Cmd::Apply(name.clone()));
                        }
                        if ui.button("Delete").clicked() {
                            let n = name.clone();
                            modify(&sh, move |c| {
                                c.profiles.remove(&n);
                            });
                        }
                    });
                    for m in &p.monitors {
                        ui.monospace(format!(
                            "   {:<20} {}x{} @{}Hz  ({},{})  {}%",
                            m.name, m.width, m.height, m.refresh, m.x, m.y, m.scale
                        ));
                    }
                    });
                }
                ui.horizontal(|ui| {
                    ui.label("Save current as");
                    ui.text_edit_singleline(&mut self.cap_name);
                    if ui.button("Capture current layout").clicked() && !self.cap_name.is_empty() {
                        match display::capture() {
                            Ok(m) => {
                                let n = self.cap_name.clone();
                                modify(&sh, move |c| {
                                    c.profiles.insert(n.clone(), Profile { name: n, monitors: m });
                                });
                            }
                            Err(e) => engine::log(&sh, format!("capture failed: {e:#}")),
                        }
                    }
                });
                ui.horizontal(|ui| {
                    ui.label("Triple profile");
                    ui.text_edit_singleline(&mut self.sim_name);
                    ui.add(egui::DragValue::new(&mut self.sim_w).range(640..=7680));
                    ui.label("x");
                    ui.add(egui::DragValue::new(&mut self.sim_h).range(480..=4320));
                    ui.add(egui::DragValue::new(&mut self.sim_hz).suffix(" Hz").range(30..=500));
                    if ui.button("Create triple from current monitors").clicked() && !self.sim_name.is_empty() {
                        match display::sim_triple(&self.sim_name, self.sim_w, self.sim_h, self.sim_hz) {
                            Ok(p) => {
                                let n = self.sim_name.clone();
                                modify(&sh, move |c| {
                                    c.profiles.insert(n, p);
                                });
                            }
                            Err(e) => engine::log(&sh, format!("triple failed: {e:#}")),
                        }
                    }
                });
                ui.label("Tip: capture 'desktop' first, while your normal layout is active, then create the triple.");
                ui.separator();
                }

                // ------------------------------------------------ rules
                if self.page == Page::Games {
                ui.horizontal(|ui| {
                    ui.heading("Configured games");
                    ui.label(format!("{}", cfg.rules.len()));
                });
                if cfg.rules.is_empty() {
                    ui.label("No game rules yet. Add one below to automate a game's display setup.");
                }
                for (i, r) in cfg.rules.iter().enumerate() {
                    egui::Frame::group(ui.style()).show(ui, |ui| {
                    ui.horizontal(|ui| {
                        let mut en = r.enabled;
                        if ui.checkbox(&mut en, "Enabled").changed() {
                            modify(&sh, move |c| {
                                if let Some(r) = c.rules.get_mut(i) {
                                    r.enabled = en;
                                }
                            });
                        }
                        ui.strong(&r.exe);
                        if r.launch.as_deref().is_some_and(|l| !l.trim().is_empty()) && ui.button("Launch").clicked() {
                            engine::send(&sh, Cmd::Launch(r.exe.clone()));
                        }
                        if r.window.is_some() && ui.button("Window now").clicked() {
                            engine::send(&sh, Cmd::ApplyWindow(r.exe.clone()));
                        }
                        if ui.button("Delete").clicked() {
                            modify(&sh, move |c| {
                                if i < c.rules.len() {
                                    c.rules.remove(i);
                                }
                            });
                        }
                    });
                    let win = match &r.window {
                        None => "no window rule".to_string(),
                        Some(w) => match w.rect {
                            None => format!("span all monitors, {}ms", w.delay_ms),
                            Some(rc) => format!("rect {:?}, {}ms", rc, w.delay_ms),
                        },
                    };
                    let prof = if r.profile.is_empty() { "no layout change".to_string() } else { format!("profile '{}'", r.profile) };
                    let iso = if r.isolate {
                        format!("only {} stays on", monitor_label(&self.monitors, &r.keep_monitor, "the primary monitor"))
                    } else {
                        "all monitors stay on".to_string()
                    };
                    ui.label(format!(
                        "      {prof} | {iso} | revert: {} | restore on alt-tab: {} | {win}",
                        r.wants_revert(),
                        r.restore_on_alt_tab
                    ));
                    });
                }
                ui.add_space(6.0);
                egui::CollapsingHeader::new("Add a game rule").default_open(true).show(ui, |ui| {
                ui.horizontal(|ui| {
                    ui.label("exe:");
                    ui.text_edit_singleline(&mut self.rule_exe);
                    egui::ComboBox::from_label("profile")
                        .selected_text(if self.rule_profile.is_empty() { "(no layout change)".to_string() } else { self.rule_profile.clone() })
                        .show_ui(ui, |ui| {
                            ui.selectable_value(&mut self.rule_profile, String::new(), "(no layout change)");
                            for n in cfg.profiles.keys() {
                                ui.selectable_value(&mut self.rule_profile, n.clone(), n);
                            }
                        });
                });
                ui.horizontal(|ui| {
                    ui.label("launch target (optional):");
                    ui.text_edit_singleline(&mut self.rule_launch);
                });
                ui.label("   path to an exe/shortcut, or a link like steam://rungameid/266410");
                ui.horizontal(|ui| {
                    ui.checkbox(&mut self.rule_isolate, "switch other monitors off");
                    if self.rule_isolate {
                        self.rule_revert = true;
                        egui::ComboBox::from_label("keep")
                            .selected_text(monitor_label(&self.monitors, &self.rule_keep, "primary monitor"))
                            .show_ui(ui, |ui| {
                                ui.selectable_value(&mut self.rule_keep, None, "primary monitor");
                                for m in &self.monitors {
                                    ui.selectable_value(&mut self.rule_keep, Some(m.device_path.clone()), &m.name);
                                }
                            });
                    }
                });
                ui.horizontal(|ui| {
                    ui.add_enabled(!self.rule_isolate, egui::Checkbox::new(&mut self.rule_revert, "restore when game exits"));
                    ui.checkbox(&mut self.rule_alttab, "restore when I alt-tab away");
                });
                ui.horizontal(|ui| {
                    egui::ComboBox::from_label("window")
                        .selected_text(["no window rule", "span all monitors", "custom rect"][self.win_mode])
                        .show_ui(ui, |ui| {
                            ui.selectable_value(&mut self.win_mode, 0, "no window rule");
                            ui.selectable_value(&mut self.win_mode, 1, "span all monitors");
                            ui.selectable_value(&mut self.win_mode, 2, "custom rect");
                        });
                    if self.win_mode > 0 {
                        ui.checkbox(&mut self.borderless, "borderless");
                        ui.label("delay");
                        ui.add(egui::DragValue::new(&mut self.delay_ms).suffix(" ms").range(0..=60000));
                    }
                });
                if self.win_mode == 2 {
                    ui.horizontal(|ui| {
                        for (v, l) in self.rect.iter_mut().zip(["x", "y", "w", "h"]) {
                            ui.label(l);
                            ui.add(egui::DragValue::new(v));
                        }
                    });
                }
                if ui.button("Add rule").clicked() && !self.rule_exe.trim().is_empty() {
                    let window = match self.win_mode {
                        0 => None,
                        1 => Some(WindowRule { borderless: self.borderless, rect: None, delay_ms: self.delay_ms }),
                        _ => Some(WindowRule { borderless: self.borderless, rect: Some(self.rect), delay_ms: self.delay_ms }),
                    };
                    let launch = Some(self.rule_launch.trim().to_string()).filter(|s| !s.is_empty());
                    let rule = Rule {
                        exe: self.rule_exe.trim().to_string(),
                        profile: self.rule_profile.clone(),
                        revert_on_exit: self.rule_revert || self.rule_isolate,
                        enabled: true,
                        window,
                        launch,
                        isolate: self.rule_isolate,
                        keep_monitor: if self.rule_isolate { self.rule_keep.clone() } else { None },
                        restore_on_alt_tab: self.rule_alttab,
                    };
                    modify(&sh, move |c| c.rules.push(rule));
                    self.rule_exe.clear();
                    self.rule_launch.clear();
                }
                });
                ui.separator();
                }

                // ------------------------------------------------ log
                if self.page == Page::Activity {
                ui.heading("Log");
                if logs.is_empty() {
                    ui.label("No events have been recorded yet.");
                }
                egui::ScrollArea::vertical().id_salt("log").max_height(600.0).stick_to_bottom(true).show(ui, |ui| {
                    for l in &logs {
                        egui::Frame::group(ui.style()).show(ui, |ui| {
                            ui.monospace(l);
                        });
                    }
                });
                }
            });
        });
    }
}

fn main() -> Result<(), eframe::Error> {
    sim_display::init_process();
    let args: Vec<String> = std::env::args().collect();
    let tray_flag = args.iter().any(|a| a == "--tray");
    let elevated_restart = args.iter().any(|a| a == "--elevated");

    if !sys::single_instance(elevated_restart) {
        sys::show_main_window(false);
        return Ok(());
    }

    let shared = engine::new_shared();
    let start_hidden = tray_flag || engine::lock(&shared).cfg.start_hidden;
    engine::spawn(shared.clone());
    let tray_ok = Arc::new(AtomicBool::new(false));
    tray::spawn(shared.clone(), tray_ok.clone());

    let opts = eframe::NativeOptions {
        viewport: egui::ViewportBuilder::default()
            .with_inner_size([1080.0, 820.0])
            .with_title(sys::WINDOW_TITLE),
        ..Default::default()
    };
    eframe::run_native(
        sys::WINDOW_TITLE,
        opts,
        Box::new(move |cc| {
            let mut visuals = egui::Visuals::dark();
            visuals.selection.bg_fill = egui::Color32::from_rgb(34, 111, 101);
            visuals.widgets.active.bg_fill = egui::Color32::from_rgb(43, 139, 125);
            visuals.widgets.hovered.bg_fill = egui::Color32::from_rgb(42, 55, 62);
            cc.egui_ctx.set_visuals(visuals);
            Ok(Box::new(App::new(shared, tray_ok, start_hidden)))
        }),
    )
}
