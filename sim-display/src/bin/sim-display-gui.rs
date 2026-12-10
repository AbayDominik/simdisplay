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
    let mut g = engine::lock(sh);
    f(&mut g.cfg);
    if let Err(e) = config::save(&g.cfg) {
        drop(g);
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

struct App {
    shared: SharedRef,
    tray_ok: Arc<AtomicBool>,
    hide_pending: Option<Instant>,
    monitors: Vec<MonitorState>,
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
        App {
            shared,
            tray_ok,
            hide_pending: if start_hidden { Some(Instant::now()) } else { None },
            monitors: display::capture().unwrap_or_default(),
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
        if let Ok(m) = display::capture() {
            self.monitors = m;
        }
    }
}

impl eframe::App for App {
    fn update(&mut self, ctx: &egui::Context, _frame: &mut eframe::Frame) {
        ctx.request_repaint_after(Duration::from_millis(500));
        let sh = self.shared.clone();
        let (cfg, status, logs, elevated) = {
            let g = engine::lock(&sh);
            (g.cfg.clone(), g.status.clone(), g.log.iter().cloned().collect::<Vec<String>>(), g.elevated)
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

        egui::CentralPanel::default().show(ctx, |ui| {
            egui::ScrollArea::vertical().show(ui, |ui| {
                // ------------------------------------------------ header
                ui.horizontal(|ui| {
                    ui.heading("Sim Display");
                    ui.label(format!("status: {status}"));
                });
                ui.horizontal(|ui| {
                    if elevated {
                        ui.colored_label(egui::Color32::from_rgb(78, 201, 176), "running as administrator");
                    } else {
                        ui.label("not running as administrator");
                        if ui.button("Restart as administrator").clicked() {
                            match sys::restart_as_admin() {
                                Ok(()) => std::process::exit(0),
                                Err(e) => engine::log(&sh, format!("{e:#}")),
                            }
                        }
                    }
                    if ui.button("Enable all monitors / restore layout").clicked() {
                        engine::send(&sh, Cmd::Revert);
                    }
                    if ui.button("Quit app").clicked() {
                        std::process::exit(0);
                    }
                });
                if tray_ok {
                    ui.label("Closing this window hides it to the tray icon. Quit app exits completely.");
                }
                ui.separator();

                // ------------------------------------------------ settings
                egui::CollapsingHeader::new("Settings").default_open(true).show(ui, |ui| {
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
                });

                // ------------------------------------------------ auto fullscreen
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

                // ------------------------------------------------ monitors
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
                for (name, p) in &cfg.profiles {
                    ui.horizontal(|ui| {
                        ui.strong(name);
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
                }
                ui.horizontal(|ui| {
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

                // ------------------------------------------------ rules
                ui.heading("Game rules");
                for (i, r) in cfg.rules.iter().enumerate() {
                    ui.horizontal(|ui| {
                        let mut en = r.enabled;
                        if ui.checkbox(&mut en, "").changed() {
                            modify(&sh, move |c| {
                                if let Some(r) = c.rules.get_mut(i) {
                                    r.enabled = en;
                                }
                            });
                        }
                        ui.strong(&r.exe);
                        if r.launch.as_deref().map_or(false, |l| !l.trim().is_empty()) && ui.button("Launch").clicked() {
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
                }
                ui.add_space(6.0);
                ui.label("Add rule");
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
                ui.separator();

                // ------------------------------------------------ log
                ui.heading("Log");
                egui::ScrollArea::vertical().id_salt("log").max_height(180.0).stick_to_bottom(true).show(ui, |ui| {
                    for l in &logs {
                        ui.monospace(l);
                    }
                });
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
        viewport: egui::ViewportBuilder::default().with_inner_size([820.0, 760.0]).with_title(sys::WINDOW_TITLE),
        ..Default::default()
    };
    eframe::run_native(
        sys::WINDOW_TITLE,
        opts,
        Box::new(move |_cc| Ok(Box::new(App::new(shared, tray_ok, start_hidden)))),
    )
}
