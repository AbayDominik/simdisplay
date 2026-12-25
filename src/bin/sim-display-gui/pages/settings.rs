use crate::*;

fn handle_drag_draft<T: Copy + PartialEq>(
    resp: &egui::Response,
    value: T,
    current: T,
    draft: &mut Option<T>,
    commit: impl FnOnce(T),
) {
    let should_commit = resp.drag_stopped()
        || resp.lost_focus()
        || (!resp.dragged() && !resp.has_focus() && resp.changed());
    if should_commit {
        if value != current {
            commit(value);
        }
        *draft = None;
    } else if resp.dragged() || resp.has_focus() || resp.changed() {
        *draft = Some(value);
    } else {
        *draft = None;
    }
}

impl App {
    pub(crate) fn settings_page(&mut self, ui: &mut egui::Ui) {
        let ipc = self.ipc.clone();
        let tray_ok = self.tray_ok;
        let elevated = self.elevated;
        let language = self.cached_cfg.language;
        egui::CollapsingHeader::new(i18n::text(language, "General"))
                            .default_open(true)
                            .show(ui, |ui| {
                                let mut selected_language = language;
                                egui::ComboBox::from_label(i18n::text(language, "Language"))
                                    .selected_text(i18n::text(
                                        language,
                                        match language {
                                            Language::English => "English",
                                            Language::Hungarian => "Hungarian",
                                        },
                                    ))
                                    .show_ui(ui, |ui| {
                                        ui.selectable_value(
                                            &mut selected_language,
                                            Language::English,
                                            i18n::text(language, "English"),
                                        );
                                        ui.selectable_value(
                                            &mut selected_language,
                                            Language::Hungarian,
                                            i18n::text(language, "Hungarian"),
                                        );
                                    });
                                if selected_language != language {
                                    modify(&ipc, |c| c.language = selected_language);
                                }
                                let mut watch = self.cached_cfg.watcher_enabled;
                                if ui
                                    .checkbox(&mut watch, i18n::text(language, "Watch for games"))
                                    .on_hover_text(i18n::text(
                                        language,
                                        "Monitor configured games and fullscreen apps for automatic actions.",
                                    ))
                                    .changed()
                                {
                                    modify(&ipc, |c| c.watcher_enabled = watch);
                                }
                                let mut hidden = self.cached_cfg.start_hidden;
                                if ui
                                    .checkbox(
                                        &mut hidden,
                                        i18n::text(language, "Start hidden in the tray"),
                                    )
                                    .on_hover_text(i18n::text(
                                        language,
                                        "Start with the main window hidden; the tray icon remains available.",
                                    ))
                                    .changed()
                                {
                                    modify(&ipc, |c| c.start_hidden = hidden);
                                }
                                let mut st = self.startup_on;
                                if ui
                                    .checkbox(&mut st, i18n::text(language, "Start with Windows"))
                                    .on_hover_text(i18n::text(
                                        language,
                                        "Register Sim Display to start automatically when you sign in.",
                                    ))
                                    .changed()
                                {
                                    match sys::set_startup(st) {
                                        Ok(msg) => log_msg(&ipc, msg),
                                        Err(e) => log_msg(&ipc, format!("startup: {e:#}")),
                                    }
                                    self.startup_on = sys::startup_enabled();
                                }
                                let mut cu = self.cached_cfg.check_updates;
                                if ui
                                    .checkbox(
                                        &mut cu,
                                        i18n::text(language, "Check for updates on startup"),
                                    )
                                    .changed()
                                {
                                    modify(&ipc, |c| c.check_updates = cu);
                                }
                                let mut au = self.cached_cfg.auto_update;
                                if ui
                                    .checkbox(
                                        &mut au,
                                        i18n::text(
                                            language,
                                            "Automatically install updates when idle",
                                        ),
                                    )
                                    .changed()
                                {
                                    modify(&ipc, |c| c.auto_update = au);
                                }
                                ui.horizontal(|ui| {
                                    if ui
                                        .add_enabled(
                                            !self.update_checking && !self.update_installing,
                                            egui::Button::new(i18n::text(
                                                language,
                                                "Check for updates now",
                                            )),
                                        )
                                        .clicked()
                                    {
                                        if let Some(IpcResponse::State(snap)) =
                                            ipc_call(&ipc, &IpcRequest::CheckUpdates)
                                        {
                                            self.apply_snapshot(*snap);
                                        }
                                    }
                                    if let Some(m) = &self.update_status {
                                        let rendered = match m.as_str() {
                                            "Checking for updates..." => {
                                                i18n::text(language, "Checking for updates...")
                                                    .to_string()
                                            }
                                            "Downloading and verifying update..." => i18n::text(
                                                language,
                                                "Downloading and verifying update...",
                                            )
                                            .to_string(),
                                            "Up to date" => {
                                                i18n::text(language, "Up to date").to_string()
                                            }
                                            _ => {
                                                if let Some(rest) =
                                                    m.strip_prefix("Update failed: ")
                                                {
                                                    format!(
                                                        "{}{rest}",
                                                        i18n::text(language, "Update failed: ")
                                                    )
                                                } else if let Some(rest) =
                                                    m.strip_prefix("Update check failed: ")
                                                {
                                                    format!(
                                                        "{}{rest}",
                                                        i18n::text(
                                                            language,
                                                            "Update check failed: "
                                                        )
                                                    )
                                                } else {
                                                    m.clone()
                                                }
                                            }
                                        };
                                        ui.label(rendered);
                                    } else {
                                        ui.small(format!("v{}", updater::CURRENT_VERSION));
                                    }
                                });
                                ui.horizontal(|ui| {
                                    ui.label(i18n::text(language, "Emergency restore hotkey"))
                                        .on_hover_text(i18n::text(
                                            language,
                                            "Global shortcut that immediately restores displays (e.g. Ctrl+Alt+Shift+R). Leave empty to disable.",
                                        ));
                                    ui.text_edit_singleline(&mut self.hotkey_draft);
                                    if ui.button(i18n::text(language, "Apply hotkey")).clicked() {
                                        let trimmed = self.hotkey_draft.trim().to_string();
                                        if trimmed.is_empty()
                                            || config::parse_hotkey(&trimmed).is_some()
                                        {
                                            self.hotkey_error = None;
                                            self.hotkey_draft = trimmed.clone();
                                            modify(&ipc, move |c| c.restore_hotkey = trimmed);
                                        } else {
                                            self.hotkey_error = Some(
                                                "Invalid hotkey format. Use modifiers like Ctrl+Alt+Shift+R.",
                                            );
                                        }
                                    }
                                });
                                if let Some(err) = self.hotkey_error {
                                    ui.colored_label(
                                        egui::Color32::LIGHT_RED,
                                        i18n::text(language, err),
                                    );
                                }
                                ui.horizontal(|ui| {
                                    let mut v =
                                        self.draft_poll_ms.unwrap_or(self.cached_cfg.poll_ms);
                                    ui.label(i18n::text(language, "process check every"))
                                        .on_hover_text(i18n::text(
                                            language,
                                            "How often active automation checks whether configured processes are running.",
                                        ));
                                    let poll_resp = ui
                                        .add(
                                            egui::DragValue::new(&mut v)
                                                .range(250..=10000)
                                                .suffix(" ms"),
                                        )
                                        .on_hover_text(i18n::text(
                                            language,
                                            "Lower values detect games sooner but perform process checks more often.",
                                        ));
                                    handle_drag_draft(
                                        &poll_resp,
                                        v,
                                        self.cached_cfg.poll_ms,
                                        &mut self.draft_poll_ms,
                                        |next| modify(&ipc, move |c| c.poll_ms = next),
                                    );
                                    let mut a = self
                                        .draft_alt_tab_delay_s
                                        .unwrap_or(self.cached_cfg.alt_tab_delay_s);
                                    ui.label(i18n::text(language, "   alt-tab delay"))
                                        .on_hover_text(i18n::text(
                                            language,
                                            "Wait this long after focus changes before restoring or reapplying a layout.",
                                        ));
                                    let alt_resp = ui
                                        .add(
                                            egui::DragValue::new(&mut a)
                                                .range(0..=30)
                                                .suffix(" s"),
                                        )
                                        .on_hover_text(i18n::text(
                                            language,
                                            "Use 0 for immediate switching; higher values ignore brief focus changes.",
                                        ));
                                    handle_drag_draft(
                                        &alt_resp,
                                        a,
                                        self.cached_cfg.alt_tab_delay_s,
                                        &mut self.draft_alt_tab_delay_s,
                                        |next| modify(&ipc, move |c| c.alt_tab_delay_s = next),
                                    );
                                    let mut l = self
                                        .draft_launch_timeout_s
                                        .unwrap_or(self.cached_cfg.launch_timeout_s);
                                    ui.label(i18n::text(language, "   launch timeout"))
                                        .on_hover_text(i18n::text(
                                            language,
                                            "How long to wait for a game started with Launch before giving up and restoring displays.",
                                        ));
                                    let launch_resp = ui
                                        .add(
                                            egui::DragValue::new(&mut l)
                                                .range(10..=1800)
                                                .suffix(" s"),
                                        )
                                        .on_hover_text(i18n::text(
                                            language,
                                            "Increase this for games or launchers that take longer to start.",
                                        ));
                                    handle_drag_draft(
                                        &launch_resp,
                                        l,
                                        self.cached_cfg.launch_timeout_s,
                                        &mut self.draft_launch_timeout_s,
                                        |next| modify(&ipc, move |c| c.launch_timeout_s = next),
                                    );
                                });
                                ui.add_space(8.0);
                                let poll_info = i18n::text(language, "When no enabled or active automation needs monitoring, process and focus polling is skipped. Active process checks run every {} ms; focus checks run only when needed.");
                                ui.small(
                                    poll_info.replace(
                                        "{}",
                                        &self
                                            .draft_poll_ms
                                            .unwrap_or(self.cached_cfg.poll_ms)
                                            .max(250)
                                            .to_string(),
                                    ),
                                );
                            });
        ui.add_space(8.0);
        egui::CollapsingHeader::new(i18n::text(language, "Backup & diagnostics"))
                            .default_open(true)
                            .show(ui, |ui| {
                                ui.horizontal_wrapped(|ui| {
                                    if ui
                                        .button(i18n::text(language, "Open data folder"))
                                        .on_hover_text(i18n::text(
                                            language,
                                            "Open %APPDATA%\\sim-display in File Explorer.",
                                        ))
                                        .clicked()
                                    {
                                        match config::dir().and_then(|d| sys::open_folder(&d)) {
                                            Ok(()) => self.settings_feedback = None,
                                            Err(e) => {
                                                self.settings_feedback = Some((
                                                    false,
                                                    format!(
                                                        "{}{e:#}",
                                                        i18n::text(
                                                            language,
                                                            "Could not open folder: "
                                                        )
                                                    ),
                                                ));
                                            }
                                        }
                                    }
                                    if ui
                                        .button(i18n::text(language, "Export config"))
                                        .on_hover_text(i18n::text(
                                            language,
                                            "Save a backup copy of your profiles, rules, and settings as JSON.",
                                        ))
                                        .clicked()
                                    {
                                        if let Some(dest) = rfd::FileDialog::new()
                                            .add_filter("JSON", &["json"])
                                            .set_file_name("sim-display-config.json")
                                            .save_file()
                                        {
                                            let mut normalized = self.cached_cfg.clone();
                                            normalized.normalize();
                                            match serde_json::to_vec_pretty(&normalized)
                                                .map_err(anyhow::Error::from)
                                                .and_then(|bytes| {
                                                    std::fs::write(&dest, bytes)
                                                        .map_err(anyhow::Error::from)
                                                }) {
                                                Ok(()) => {
                                                    self.settings_feedback = Some((
                                                        true,
                                                        i18n::text(
                                                            language,
                                                            "Configuration exported.",
                                                        )
                                                        .to_string(),
                                                    ));
                                                }
                                                Err(e) => {
                                                    self.settings_feedback = Some((
                                                        false,
                                                        format!(
                                                            "{}{e:#}",
                                                            i18n::text(language, "Export failed: ")
                                                        ),
                                                    ));
                                                }
                                            }
                                        }
                                    }
                                    if ui
                                        .button(i18n::text(language, "Import config"))
                                        .on_hover_text(i18n::text(
                                            language,
                                            "Load and validate a previously exported JSON configuration file.",
                                        ))
                                        .clicked()
                                    {
                                        if let Some(src) = rfd::FileDialog::new()
                                            .add_filter("JSON", &["json"])
                                            .pick_file()
                                        {
                                            match std::fs::read(&src)
                                                .map_err(anyhow::Error::from)
                                                .and_then(|bytes| {
                                                    config::parse_and_normalize(&bytes)
                                                }) {
                                                Ok(imported) => {
                                                    modify(&ipc, move |c| *c = imported);
                                                    log_msg(
                                                        &ipc,
                                                        "imported configuration backup".into(),
                                                    );
                                                    self.settings_feedback = Some((
                                                        true,
                                                        i18n::text(
                                                            language,
                                                            "Configuration imported.",
                                                        )
                                                        .to_string(),
                                                    ));
                                                }
                                                Err(e) => {
                                                    self.settings_feedback = Some((
                                                        false,
                                                        format!(
                                                            "{}{e:#}",
                                                            i18n::text(language, "Import failed: ")
                                                        ),
                                                    ));
                                                }
                                            }
                                        }
                                    }
                                    if ui
                                        .button(i18n::text(language, "Copy diagnostics"))
                                        .on_hover_text(i18n::text(
                                            language,
                                            "Copy a privacy-safe summary of your displays, settings, and recent log entries for troubleshooting.",
                                        ))
                                        .clicked()
                                    {
                                        if let Some(IpcResponse::State(snap)) = ipc_call(
                                            &ipc,
                                            &IpcRequest::GetState {
                                                include_logs: true,
                                                since_log_count: 0,
                                                since_cfg_rev: Some(self.cached_cfg_rev),
                                            },
                                        ) {
                                            if let Some(logs) = snap.logs {
                                                self.cached_logs = logs;
                                                self.cached_log_count = snap.log_count;
                                            }
                                        }
                                        let summary = build_diagnostics_summary(
                                            &self.cached_cfg,
                                            &self.monitors,
                                            &self.cached_status,
                                            elevated,
                                            tray_ok,
                                            &self.cached_logs,
                                        );
                                        ui.ctx().copy_text(summary);
                                        self.settings_feedback = Some((
                                            true,
                                            i18n::text(
                                                language,
                                                "Diagnostics copied to clipboard.",
                                            )
                                            .to_string(),
                                        ));
                                    }
                                });
                                if let Some((ok, msg)) = &self.settings_feedback {
                                    let color = if *ok {
                                        egui::Color32::from_rgb(130, 224, 170)
                                    } else {
                                        egui::Color32::from_rgb(245, 130, 115)
                                    };
                                    ui.colored_label(color, msg);
                                }
                            });
    }
}
