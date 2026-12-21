use crate::*;

impl App {
    pub(crate) fn layouts_page(&mut self, ui: &mut egui::Ui) {
        let ipc = self.ipc.clone();
        let elevated = self.elevated;
        let language = self.cached_cfg.language;
        if let Some(warning) = self.profile_warning {
            ui.horizontal(|ui| {
                ui.colored_label(egui::Color32::LIGHT_RED, i18n::text(language, warning));
                if ui.button(i18n::text(language, "Dismiss")).clicked() {
                    self.profile_warning = None;
                }
            });
        }
        if let Some(profile) = self.pending_profile_overwrite.clone() {
            egui::Frame::group(ui.style()).show(ui, |ui| {
                ui.label(i18n::text(
                    language,
                    "A profile with this name already exists. Confirm to replace it.",
                ));
                ui.horizontal(|ui| {
                    if ui
                        .button(i18n::text(language, "Confirm overwrite"))
                        .clicked()
                    {
                        modify(&ipc, move |c| {
                            c.profiles.insert(profile.name.clone(), profile);
                        });
                        self.pending_profile_overwrite = None;
                    }
                    if ui
                        .button(i18n::text(language, "Cancel overwrite"))
                        .clicked()
                    {
                        self.pending_profile_overwrite = None;
                    }
                });
            });
        }
        ui.heading(i18n::text(language, "Connected displays"));
        ui.label(i18n::text(
            language,
            "The preview preserves the relative position and size of each display.",
        ));
        if ui
            .button(i18n::text(language, "Refresh displays"))
            .clicked()
        {
            self.refresh_monitors();
        }
        ui.add_space(8.0);
        egui::Frame::group(ui.style()).show(ui, |ui| {
            monitor_map(ui, &self.monitors, 210.0, "layouts-live", language);
        });
        ui.small(i18n::text(
            language,
            "Gold outline marks the primary display. Hover over a screen for details.",
        ));
        ui.add_space(10.0);
        egui::CollapsingHeader::new(i18n::text(language, "Monitors (live)"))
            .default_open(false)
            .show(ui, |ui| {
                if ui.button(i18n::text(language, "Refresh")).clicked() {
                    self.refresh_monitors();
                }
                for m in &self.monitors {
                    ui.horizontal(|ui| {
                        ui.monospace(format!(
                            "{:<20} {}x{} @{}Hz ({},{}) {}%",
                            m.name, m.width, m.height, m.refresh, m.x, m.y, m.scale
                        ));
                        if ui
                            .button(i18n::text(language, "Test: keep only this one"))
                            .clicked()
                        {
                            send_cmd(&ipc, IpcCmd::Isolate(Some(m.device_path.clone())));
                        }
                    });
                }
                ui.label(i18n::text(
                    language,
                    "Use \"Restore displays\" at the top to undo a test.",
                ));
            });
        ui.separator();

        // ------------------------------------------------ profiles
        ui.heading(i18n::text(language, "Profiles"));
        if self.cached_cfg.profiles.is_empty() {
            ui.label(i18n::text(
                language,
                "No saved layouts yet. Capture your current arrangement below.",
            ));
        }
        for (name, p) in &self.cached_cfg.profiles {
            egui::Frame::group(ui.style()).show(ui, |ui| {
                                ui.horizontal(|ui| {
                                    ui.strong(name);
                                    ui.label(if language == Language::Hungarian {
                                        format!("{} kijelző", p.monitors.len())
                                    } else {
                                        format!("{} display(s)", p.monitors.len())
                                    });
                                });
                                monitor_map(ui, &p.monitors, 150.0, name, language);
                                ui.horizontal(|ui| {
                                    if ui
                                        .button(i18n::text(language, "Apply now"))
                                        .on_hover_text(i18n::text(
                                            language,
                                            "Switch the connected monitors to this saved layout.",
                                        ))
                                        .clicked()
                                    {
                                        send_cmd(&ipc, IpcCmd::Apply(name.clone()));
                                    }
                                    if self.pending_profile_delete.as_deref() == Some(name.as_str())
                                    {
                                        if ui
                                            .button(i18n::text(language, "Confirm delete"))
                                            .clicked()
                                        {
                                            if profile_is_in_use(&self.cached_cfg, name) {
                                                self.profile_warning = Some(
                                                    "This profile is assigned to a game rule. Change that rule before deleting the profile.",
                                                );
                                            } else {
                                                let n = name.clone();
                                                modify(&ipc, move |c| {
                                                    c.profiles.remove(&n);
                                                });
                                                if self
                                                    .pending_profile_overwrite
                                                    .as_ref()
                                                    .is_some_and(|profile| profile.name == *name)
                                                {
                                                    self.pending_profile_overwrite = None;
                                                }
                                            }
                                            self.pending_profile_delete = None;
                                        }
                                        if ui
                                            .button(i18n::text(language, "Cancel deletion"))
                                            .clicked()
                                        {
                                            self.pending_profile_delete = None;
                                        }
                                    } else if ui.button(i18n::text(language, "Delete")).clicked() {
                                        let n = name.clone();
                                        if profile_is_in_use(&self.cached_cfg, &n) {
                                            self.profile_warning = Some(
                                                "This profile is assigned to a game rule. Change that rule before deleting the profile.",
                                            );
                                        } else {
                                            self.pending_profile_delete = Some(n);
                                        }
                                    }
                                });
                                for (mon_idx, m) in p.monitors.iter().enumerate() {
                                    ui.horizontal(|ui| {
                                        ui.monospace(format!(
                                            "   {:<20} {}x{}",
                                            m.name, m.width, m.height
                                        ));
                                        let mut hz = m.refresh;
                                        let hz_resp = ui.add(
                                            egui::DragValue::new(&mut hz)
                                                .suffix(" Hz")
                                                .range(30..=500),
                                        );
                                        if hz_resp.changed() {
                                            let exact = if !hz_resp.dragged() {
                                                display::exact_refresh_for_monitor(m, hz)
                                            } else {
                                                None
                                            };
                                            let prof_name = name.clone();
                                            modify(&ipc, move |c| {
                                                if let Some(prof) = c.profiles.get_mut(&prof_name) {
                                                    if let Some(mon) = prof.monitors.get_mut(mon_idx)
                                                    {
                                                        mon.refresh = hz;
                                                        mon.refresh_exact = exact;
                                                    }
                                                }
                                            });
                                        } else if hz_resp.drag_stopped() {
                                            let exact = display::exact_refresh_for_monitor(m, hz);
                                            let prof_name = name.clone();
                                            modify(&ipc, move |c| {
                                                if let Some(prof) = c.profiles.get_mut(&prof_name) {
                                                    if let Some(mon) = prof.monitors.get_mut(mon_idx)
                                                    {
                                                        mon.refresh_exact = exact;
                                                    }
                                                }
                                            });
                                        }
                                        if ui
                                            .small_button(i18n::text(language, "Max"))
                                            .on_hover_text(i18n::text(
                                                language,
                                                "Set this monitor to its highest supported refresh rate at this resolution.",
                                            ))
                                            .clicked()
                                        {
                                            match display::max_refresh_for_monitor(m) {
                                                Ok((max_hz, exact)) => {
                                                    let prof_name = name.clone();
                                                    modify(&ipc, move |c| {
                                                        if let Some(prof) =
                                                            c.profiles.get_mut(&prof_name)
                                                        {
                                                            if let Some(mon) =
                                                                prof.monitors.get_mut(mon_idx)
                                                            {
                                                                mon.refresh = max_hz;
                                                                mon.refresh_exact = exact;
                                                            }
                                                        }
                                                    });
                                                }
                                                Err(e) => {
                                                    log_msg(&ipc, format!("max hz failed: {e:#}"))
                                                }
                                            }
                                        }
                                        ui.monospace(format!("({},{})  {}%", m.x, m.y, m.scale));
                                    });
                                }
                            });
        }
        ui.horizontal(|ui| {
            ui.label(i18n::text(language, "Save current as"));
            ui.text_edit_singleline(&mut self.cap_name);
            if ui
                .button(i18n::text(language, "Capture current layout"))
                .clicked()
                && !self.cap_name.trim().is_empty()
            {
                match display::capture() {
                    Ok(m) => {
                        let n = self.cap_name.trim().to_string();
                        self.save_or_confirm_profile(
                            &ipc,
                            Profile {
                                name: n,
                                monitors: m,
                                confirmed: true,
                            },
                        );
                    }
                    Err(e) => log_msg(&ipc, format!("capture failed: {e:#}")),
                }
            }
        });
        ui.horizontal_wrapped(|ui| {
                            ui.label(i18n::text(language, "Triple profile"));
                            ui.text_edit_singleline(&mut self.sim_name);
                            ui.checkbox(
                                &mut self.sim_max_hz,
                                i18n::text(language, "Max Hz per monitor"),
                            )
                            .on_hover_text(i18n::text(
                                language,
                                "Each monitor automatically uses its highest supported refresh rate at the chosen resolution.",
                            ));
                            ui.checkbox(
                                &mut self.sim_mixed,
                                i18n::text(language, "Mixed resolution"),
                            );
                            if self.sim_mixed {
                                ui.label(i18n::text(language, "Center"));
                            }
                            ui.add(egui::DragValue::new(&mut self.sim_w).range(640..=7680));
                            ui.label("x");
                            ui.add(egui::DragValue::new(&mut self.sim_h).range(480..=4320));
                            if !self.sim_max_hz {
                                ui.add(
                                    egui::DragValue::new(&mut self.sim_hz)
                                        .suffix(" Hz")
                                        .range(30..=500),
                                );
                            }
                            if self.sim_mixed {
                                ui.label(i18n::text(language, "Sides"));
                                ui.add(
                                    egui::DragValue::new(&mut self.sim_side_w).range(640..=7680),
                                );
                                ui.label("x");
                                ui.add(
                                    egui::DragValue::new(&mut self.sim_side_h).range(480..=4320),
                                );
                                if !self.sim_max_hz {
                                    ui.add(
                                        egui::DragValue::new(&mut self.sim_side_hz)
                                            .suffix(" Hz")
                                            .range(30..=500),
                                    );
                                }
                            }
                            if ui
                                .button(i18n::text(language, "Create triple from current monitors"))
                                .clicked()
                                && !self.sim_name.trim().is_empty()
                            {
                                let (cw, ch, sw, sh) = if self.sim_mixed {
                                    (self.sim_w, self.sim_h, self.sim_side_w, self.sim_side_h)
                                } else {
                                    (self.sim_w, self.sim_h, self.sim_w, self.sim_h)
                                };
                                let res = if self.sim_max_hz {
                                    display::sim_triple_max_hz(self.sim_name.trim(), cw, ch, sw, sh)
                                } else if self.sim_mixed {
                                    display::sim_triple_custom(
                                        self.sim_name.trim(),
                                        cw,
                                        ch,
                                        sw,
                                        sh,
                                        [self.sim_side_hz, self.sim_hz, self.sim_side_hz],
                                    )
                                } else {
                                    display::sim_triple(
                                        self.sim_name.trim(),
                                        cw,
                                        ch,
                                        self.sim_hz,
                                    )
                                };
                                match res {
                                    Ok(p) => self.save_or_confirm_profile(&ipc, p),
                                    Err(e) => log_msg(&ipc, format!("triple failed: {e:#}")),
                                }
                            }
                        });
        ui.label(i18n::text(
                            language,
                            "Tip: capture 'desktop' first, while your normal layout is active, then create the triple.",
                        ));
        ui.add_space(6.0);
        egui::CollapsingHeader::new(i18n::text(
                            language,
                            "NVIDIA Surround & EDID Timing Matcher",
                        ))
                        .default_open(self.nvapi_available)
                        .show(ui, |ui| {
                            ui.small(i18n::text(
                                language,
                                "Matches EDID sync polarities across mixed monitors so NVIDIA Surround + G-Sync can run at full refresh rate (e.g. 5760x1080 @ 240 Hz).",
                            ));
                            if !self.nvapi_available {
                                ui.colored_label(
                                    egui::Color32::from_rgb(240, 185, 95),
                                    i18n::text(
                                        language,
                                        "NVIDIA driver not detected (nvapi64.dll unavailable).",
                                    ),
                                );
                            }
                            ui.horizontal_wrapped(|ui| {
                                ui.label(i18n::text(language, "Per-monitor"));
                                let mut params_changed = false;
                                params_changed |= ui
                                    .add(
                                        egui::DragValue::new(&mut self.surround_w)
                                            .range(640..=7680),
                                    )
                                    .changed();
                                ui.label("x");
                                params_changed |= ui
                                    .add(
                                        egui::DragValue::new(&mut self.surround_h)
                                            .range(480..=4320),
                                    )
                                    .changed();
                                ui.label("@");
                                params_changed |= ui
                                    .add(
                                        egui::DragValue::new(&mut self.surround_hz)
                                            .range(24..=1000)
                                            .suffix(" Hz"),
                                    )
                                    .changed();
                                ui.label(i18n::text(language, "Bezel"));
                                ui.add(
                                    egui::DragValue::new(&mut self.surround_bezel)
                                        .range(0..=500)
                                        .suffix(" px"),
                                );
                                if params_changed
                                    || ui
                                        .button(i18n::text(language, "Check EDID timings"))
                                        .clicked()
                                    || self.edid_report.is_none()
                                {
                                    let edids = edid::read_connected_edids(&self.monitors);
                                    self.edid_report = Some(
                                        edid::check_surround_timing_compatibility(
                                            &edids,
                                            self.surround_w,
                                            self.surround_h,
                                            self.surround_hz,
                                        ),
                                    );
                                }
                            });

                            if let Some(report) = &self.edid_report {
                                if report.all_matched() {
                                    ui.colored_label(
                                        egui::Color32::from_rgb(130, 224, 170),
                                        i18n::text(
                                            language,
                                            "All monitors match — ready for NVIDIA Surround!",
                                        ),
                                    );
                                } else if report.reference_timing.is_none() {
                                    ui.colored_label(
                                        egui::Color32::from_rgb(240, 185, 95),
                                        i18n::text(
                                            language,
                                            "No connected monitor advertises this resolution & Hz in its EDID.",
                                        ),
                                    );
                                }
                                for m in &report.monitors {
                                    let ov_tag = if m.has_override {
                                        format!(" [{}]", i18n::text(language, "EDID override active"))
                                    } else {
                                        String::new()
                                    };
                                    match &m.status {
                                        edid::MonitorMatchStatus::Matched => {
                                            ui.colored_label(
                                                egui::Color32::from_rgb(130, 224, 170),
                                                format!(
                                                    "  • {}: {}{}",
                                                    m.name,
                                                    i18n::text(language, "Matched"),
                                                    ov_tag
                                                ),
                                            );
                                        }
                                        edid::MonitorMatchStatus::PolarityOrTimingMismatch {
                                            current_polarity,
                                            reference_polarity,
                                            current_pclk_khz,
                                            reference_pclk_khz,
                                        } => {
                                            ui.colored_label(
                                                egui::Color32::from_rgb(240, 185, 95),
                                                format!(
                                                    "  • {}: {} ({:.2} MHz) vs {} ({:.2} MHz){}",
                                                    m.name,
                                                    current_polarity,
                                                    f64::from(*current_pclk_khz) / 1000.0,
                                                    reference_polarity,
                                                    f64::from(*reference_pclk_khz) / 1000.0,
                                                    ov_tag
                                                ),
                                            );
                                        }
                                        edid::MonitorMatchStatus::MissingTiming => {
                                            ui.colored_label(
                                                egui::Color32::from_rgb(240, 185, 95),
                                                format!(
                                                    "  • {}: {}{}",
                                                    m.name,
                                                    i18n::text(
                                                        language,
                                                        "Missing timing (can be added via EDID override)",
                                                    ),
                                                    ov_tag
                                                ),
                                            );
                                        }
                                        edid::MonitorMatchStatus::OutOfRange(reason) => {
                                            ui.colored_label(
                                                egui::Color32::from_rgb(245, 130, 115),
                                                format!("  • {}: {reason}{ov_tag}", m.name),
                                            );
                                        }
                                    }
                                }
                            }

                            ui.horizontal_wrapped(|ui| {
                                let needs_patch =
                                    self.edid_report.as_ref().is_some_and(|r| r.needs_patch());
                                if ui
                                    .add_enabled(
                                        elevated && needs_patch,
                                        egui::Button::new(i18n::text(
                                            language,
                                            "Match EDID timings",
                                        )),
                                    )
                                    .on_hover_text(i18n::text(
                                        language,
                                        "Write reversible Windows EDID_OVERRIDE entries so all connected monitors advertise identical timing & sync polarity at the target resolution and Hz, then restart the display adapter.",
                                    ))
                                    .clicked()
                                {
                                    match edid::apply_surround_edid_match(
                                        &self.monitors,
                                        self.surround_w,
                                        self.surround_h,
                                        self.surround_hz,
                                    ) {
                                        Ok(n) if n > 0 => {
                                            self.refresh_monitors();
                                            let edids = edid::read_connected_edids(&self.monitors);
                                            self.edid_report = Some(
                                                edid::check_surround_timing_compatibility(
                                                    &edids,
                                                    self.surround_w,
                                                    self.surround_h,
                                                    self.surround_hz,
                                                ),
                                            );
                                            self.surround_feedback = Some((
                                                true,
                                                i18n::text(
                                                    language,
                                                    "EDID timings matched and display adapter restarted.",
                                                )
                                                .to_string(),
                                            ));
                                        }
                                        Ok(_) => {
                                            self.surround_feedback = Some((
                                                true,
                                                i18n::text(
                                                    language,
                                                    "All monitors already had matching EDID timings.",
                                                )
                                                .to_string(),
                                            ));
                                        }
                                        Err(e) => {
                                            self.surround_feedback =
                                                Some((false, format!("{e:#}")));
                                        }
                                    }
                                }
                                if ui
                                    .add_enabled(
                                        elevated,
                                        egui::Button::new(i18n::text(
                                            language,
                                            "Reset EDID overrides",
                                        )),
                                    )
                                    .on_hover_text(i18n::text(
                                        language,
                                        "Remove all Windows EDID_OVERRIDE entries from connected monitors and restart the display adapter.",
                                    ))
                                    .clicked()
                                {
                                    match edid::clear_edid_overrides(&self.monitors) {
                                        Ok(n) if n > 0 => {
                                            self.refresh_monitors();
                                            let edids = edid::read_connected_edids(&self.monitors);
                                            self.edid_report = Some(
                                                edid::check_surround_timing_compatibility(
                                                    &edids,
                                                    self.surround_w,
                                                    self.surround_h,
                                                    self.surround_hz,
                                                ),
                                            );
                                            self.surround_feedback = Some((
                                                true,
                                                i18n::text(
                                                    language,
                                                    "EDID overrides removed and display adapter restarted.",
                                                )
                                                .to_string(),
                                            ));
                                        }
                                        Ok(_) => {
                                            self.surround_feedback = Some((
                                                true,
                                                i18n::text(
                                                    language,
                                                    "No EDID overrides were present.",
                                                )
                                                .to_string(),
                                            ));
                                        }
                                        Err(e) => {
                                            self.surround_feedback =
                                                Some((false, format!("{e:#}")));
                                        }
                                    }
                                }
                                if ui
                                    .add_enabled(
                                        (elevated || self.scaling_restore_task_ready)
                                            && self.nvapi_available
                                            && self.monitors.len() >= 2,
                                        egui::Button::new(i18n::text(
                                            language,
                                            "Enable Surround now",
                                        )),
                                    )
                                    .clicked()
                                {
                                    send_cmd(
                                        &ipc,
                                        IpcCmd::EnableSurround(SurroundRule {
                                            enabled: true,
                                            monitors: Vec::new(),
                                            width: self.surround_w,
                                            height: self.surround_h,
                                            refresh: self.surround_hz,
                                            bezel_px: self.surround_bezel,
                                        }),
                                    );
                                }
                                if ui
                                    .add_enabled(
                                        self.nvapi_available,
                                        egui::Button::new(i18n::text(
                                            language,
                                            "Exit Surround / Restore",
                                        )),
                                    )
                                    .clicked()
                                {
                                    send_cmd(&ipc, IpcCmd::DisableSurround);
                                }
                            });
                            if !elevated {
                                if self.scaling_restore_task_ready {
                                    ui.small(i18n::text(
                                        language,
                                        "EDID override changes still require administrator access.",
                                    ));
                                } else {
                                    ui.horizontal(|ui| {
                                        ui.label(i18n::text(
                                            language,
                                            "Set up the elevated scaling helper once to enable Surround without running Sim Display as administrator.",
                                        ));
                                        if ui
                                            .add_enabled(
                                                !self.scaling_restore_task_setup_pending,
                                                egui::Button::new(i18n::text(
                                                    language,
                                                    "Set up once",
                                                )),
                                            )
                                            .clicked()
                                        {
                                            let started_wall = std::time::SystemTime::now();
                                            match sys::request_scaling_restore_task_setup() {
                                                Ok(()) => {
                                                    self.scaling_restore_task_setup_pending = true;
                                                    self.scaling_restore_task_setup_started =
                                                        Some(Instant::now());
                                                    self.scaling_restore_task_setup_started_wall =
                                                        Some(started_wall);
                                                    self.last_scaling_restore_task_check =
                                                        Instant::now();
                                                    self.surround_feedback = Some((
                                                        true,
                                                        i18n::text(
                                                            language,
                                                            "Approve the one-time Windows administrator prompt.",
                                                        )
                                                        .to_string(),
                                                    ));
                                                }
                                                Err(e) => {
                                                    self.surround_feedback =
                                                        Some((false, format!("{e:#}")));
                                                }
                                            }
                                        }
                                    });
                                    ui.small(i18n::text(
                                        language,
                                        "After setup, the helper runs only for scaling capture or restore—not in the background or during gameplay.",
                                    ));
                                }
                            }
                            if let Some((ok, msg)) = &self.surround_feedback {
                                let color = if *ok {
                                    egui::Color32::from_rgb(130, 224, 170)
                                } else {
                                    egui::Color32::from_rgb(245, 130, 115)
                                };
                                ui.colored_label(color, msg);
                            }
                        });
        ui.separator();
    }
}
