use crate::*;

impl App {
    pub(crate) fn overview_page(&mut self, ui: &mut egui::Ui) {
        let ipc = self.ipc.clone();
        let tray_ok = self.tray_ok;
        let elevated = self.elevated;
        let language = self.cached_cfg.language;
        if self.cached_cfg.profiles.is_empty() {
            egui::Frame::group(ui.style()).show(ui, |ui| {
                ui.heading(i18n::text(language, "Set up your first display profile"));
                ui.label(i18n::text(
                    language,
                    "No Rust or command-line setup is needed. Start here:",
                ));
                ui.add_space(6.0);
                ui.label(i18n::text(
                    language,
                    "1. Save your current desktop so you can restore it later.",
                ));
                ui.horizontal(|ui| {
                    ui.text_edit_singleline(&mut self.cap_name);
                    if ui
                        .add_enabled(
                            !self.profile_op_busy,
                            egui::Button::new(i18n::text(language, "Capture desktop")),
                        )
                        .clicked()
                        && !self.cap_name.trim().is_empty()
                    {
                        let name = self.cap_name.trim().to_string();
                        self.spawn_capture_profile(name);
                    }
                });
                if self.monitors.len() == 3 {
                    ui.label(i18n::text(
                        language,
                        "2. Optionally create a three-screen game layout.",
                    ));
                    ui.horizontal(|ui| {
                        ui.text_edit_singleline(&mut self.sim_name);
                        ui.checkbox(
                            &mut self.sim_max_hz,
                            i18n::text(language, "Max Hz per monitor"),
                        );
                        if ui
                            .add_enabled(
                                !self.profile_op_busy,
                                egui::Button::new(i18n::text(language, "Create triple profile")),
                            )
                            .clicked()
                            && !self.sim_name.trim().is_empty()
                        {
                            self.spawn_create_triple(TripleRequest {
                                name: self.sim_name.trim().to_string(),
                                cw: self.sim_w,
                                ch: self.sim_h,
                                sw: self.sim_w,
                                sh: self.sim_h,
                                max_hz: self.sim_max_hz,
                                mixed: false,
                                center_hz: self.sim_hz,
                                side_hz: self.sim_hz,
                            });
                        }
                    });
                }
                ui.label(i18n::text(
                    language,
                    "3. Add a game rule to switch layouts automatically.",
                ));
                if ui
                    .button(i18n::text(language, "Set up a game rule"))
                    .clicked()
                {
                    self.page = Page::Games;
                }
            });
            ui.add_space(12.0);
        }
        let style = ui.style().clone();
        ui.columns(4, |columns| {
            let metrics = [
                ("CONNECTED DISPLAYS", self.monitors.len().to_string()),
                ("SAVED LAYOUTS", self.cached_cfg.profiles.len().to_string()),
                ("GAME RULES", self.cached_cfg.rules.len().to_string()),
                (
                    "GAME WATCHER",
                    i18n::text(
                        language,
                        if self.cached_cfg.watcher_enabled {
                            "On"
                        } else {
                            "Off"
                        },
                    )
                    .to_string(),
                ),
            ];
            for (column, (label, value)) in columns.iter_mut().zip(metrics) {
                egui::Frame::group(&style).show(column, |ui| {
                    ui.small(i18n::text(language, label));
                    ui.heading(value);
                });
            }
        });
        ui.add_space(12.0);
        egui::Frame::group(ui.style()).show(ui, |ui| {
            ui.horizontal(|ui| {
                ui.heading(i18n::text(language, "Current monitor arrangement"));
                if ui.button(i18n::text(language, "Refresh")).clicked() {
                    self.refresh_monitors();
                }
            });
            ui.add_space(8.0);
            monitor_map(ui, &self.monitors, 220.0, "overview-live", language);
            ui.small(i18n::text(
                language,
                "Gold outline marks the primary display. Hover over a screen for details.",
            ));
            ui.horizontal_wrapped(|ui| {
                for (index, monitor) in self.monitors.iter().enumerate() {
                    if index > 0 {
                        ui.weak("|");
                    }
                    ui.label(format!(
                        "{}  {} x {} @ {} Hz",
                        monitor.name, monitor.width, monitor.height, monitor.refresh
                    ));
                }
            });
        });
        ui.add_space(12.0);
        ui.horizontal(|ui| {
            if ui.button(i18n::text(language, "Manage layouts")).clicked() {
                self.page = Page::Layouts;
            }
            if ui
                .button(i18n::text(language, "Configure game rules"))
                .clicked()
            {
                self.page = Page::Games;
            }
            if ui
                .button(i18n::text(language, "Set up fullscreen automation"))
                .clicked()
            {
                self.page = Page::Automation;
            }
            if !elevated {
                ui.label(i18n::text(
                    language,
                    "Some games may need administrator access.",
                ));
            }
        });
        if !elevated {
            ui.horizontal(|ui| {
                ui.label(i18n::text(language, "Not running as administrator."));
                if ui
                    .button(i18n::text(language, "Restart as administrator"))
                    .clicked()
                {
                    match sys::restart_as_admin() {
                        Ok(()) => {
                            self.flush_settings_drafts();
                            wait_pending_modifies(&ipc, Duration::from_secs(2));
                            quit_timeout(
                                &ipc,
                                IpcRequest::QuitWithoutRevert,
                                Duration::from_secs(2),
                            );
                            instant_replay::close_session();
                            std::process::exit(0);
                        }
                        Err(e) => log_msg(&ipc, format!("{e:#}")),
                    }
                }
            });
        }
        if tray_ok {
            ui.small(i18n::text(
                language,
                "Closing this window hides it in the system tray.",
            ));
        }
    }
}
