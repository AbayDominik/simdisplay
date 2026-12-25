use crate::*;

fn arrow_button(ui: &mut egui::Ui, up: bool, enabled: bool, tooltip: &str) -> egui::Response {
    let side = ui.spacing().interact_size.y;
    let resp = ui
        .add_enabled(
            enabled,
            egui::Button::new("").min_size(egui::vec2(side, side)),
        )
        .on_hover_text(tooltip);
    let c = resp.rect.center();
    let color = if enabled {
        ui.visuals().text_color()
    } else {
        ui.visuals().text_color().gamma_multiply(0.4)
    };
    let stroke = egui::Stroke::new(1.6_f32, color);
    let p = ui.painter();
    if up {
        let tip = egui::pos2(c.x, c.y - 4.0);
        p.line_segment([egui::pos2(c.x, c.y + 4.5), tip], stroke);
        p.line_segment([egui::pos2(c.x - 3.5, c.y - 0.5), tip], stroke);
        p.line_segment([egui::pos2(c.x + 3.5, c.y - 0.5), tip], stroke);
    } else {
        let tip = egui::pos2(c.x, c.y + 4.0);
        p.line_segment([egui::pos2(c.x, c.y - 4.5), tip], stroke);
        p.line_segment([egui::pos2(c.x - 3.5, c.y + 0.5), tip], stroke);
        p.line_segment([egui::pos2(c.x + 3.5, c.y + 0.5), tip], stroke);
    }
    resp
}

impl App {
    pub(crate) fn games_page(&mut self, ui: &mut egui::Ui) {
        let ipc = self.ipc.clone();
        let language = self.cached_cfg.language;
        ui.horizontal(|ui| {
            ui.heading(i18n::text(language, "Configured games"));
            ui.label(format!("{}", self.cached_cfg.rules.len()));
        });
        if self.cached_cfg.rules.is_empty() {
            ui.label(i18n::text(
                language,
                "No game rules yet. Add one below to automate a game's display setup.",
            ));
        }
        let rule_count = self.cached_cfg.rules.len();
        for i in 0..rule_count {
            egui::Frame::group(ui.style()).show(ui, |ui| {
                                ui.horizontal(|ui| {
                                    let r = &self.cached_cfg.rules[i];
                                    let mut en = r.enabled;
                                    if ui
                                        .checkbox(&mut en, i18n::text(language, "Enabled"))
                                        .on_hover_text(i18n::text(
                                            language,
                                            "Enable or disable this game's automatic display and window actions.",
                                        ))
                                        .changed()
                                    {
                                        modify(&ipc, move |c| {
                                            if let Some(r) = c.rules.get_mut(i) {
                                                r.enabled = en;
                                            }
                                        });
                                    }
                                    ui.strong(&r.exe);
                                    if arrow_button(
                                        ui,
                                        true,
                                        i > 0,
                                        i18n::text(language, "Move rule up"),
                                    )
                                    .clicked()
                                    {
                                        modify(&ipc, move |c| {
                                            if i > 0 && i < c.rules.len() {
                                                c.rules.swap(i - 1, i);
                                            }
                                        });
                                        if self.edit_rule_index == Some(i) {
                                            self.edit_rule_index = Some(i - 1);
                                        } else if self.edit_rule_index == Some(i - 1) {
                                            self.edit_rule_index = Some(i);
                                        }
                                    }
                                    if arrow_button(
                                        ui,
                                        false,
                                        i + 1 < rule_count,
                                        i18n::text(language, "Move rule down"),
                                    )
                                    .clicked()
                                    {
                                        modify(&ipc, move |c| {
                                            if i + 1 < c.rules.len() {
                                                c.rules.swap(i, i + 1);
                                            }
                                        });
                                        if self.edit_rule_index == Some(i) {
                                            self.edit_rule_index = Some(i + 1);
                                        } else if self.edit_rule_index == Some(i + 1) {
                                            self.edit_rule_index = Some(i);
                                        }
                                    }
                                    if r.launch.as_deref().is_some_and(|l| !l.trim().is_empty())
                                        && ui
                                            .button(i18n::text(language, "Launch"))
                                            .on_hover_text(i18n::text(
                                                language,
                                                "Switch the configured displays, then start this game's launch target.",
                                            ))
                                            .clicked()
                                    {
                                        let key = if r.id.is_empty() {
                                            r.exe.clone()
                                        } else {
                                            r.id.clone()
                                        };
                                        send_cmd(&ipc, IpcCmd::Launch(key));
                                    }
                                    if r.window.is_some()
                                        && ui
                                            .button(i18n::text(language, "Resize window now"))
                                            .on_hover_text(i18n::text(
                                                language,
                                                "Apply this game's saved size, position, and borderless settings immediately.",
                                            ))
                                            .clicked()
                                    {
                                        let key = if r.id.is_empty() {
                                            r.exe.clone()
                                        } else {
                                            r.id.clone()
                                        };
                                        send_cmd(&ipc, IpcCmd::ApplyWindow(key));
                                    }
                                    if ui
                                        .button(i18n::text(language, "Edit"))
                                        .on_hover_text(i18n::text(
                                            language,
                                            "Load this game rule into the editor so you can change and save it.",
                                        ))
                                        .clicked()
                                    {
                                        let rule_copy = self.cached_cfg.rules[i].clone();
                                        self.load_rule_for_edit(i, &rule_copy);
                                    }
                                    if ui
                                        .button(i18n::text(language, "Delete"))
                                        .on_hover_text(i18n::text(
                                            language,
                                            "Remove this game's automatic display and window rule.",
                                        ))
                                        .clicked()
                                    {
                                        modify(&ipc, move |c| {
                                            if i < c.rules.len() {
                                                c.rules.remove(i);
                                            }
                                        });
                                        if self.edit_rule_index == Some(i) {
                                            self.reset_rule_form();
                                        } else if self
                                            .edit_rule_index
                                            .is_some_and(|editing| editing > i)
                                        {
                                            self.edit_rule_index =
                                                self.edit_rule_index.map(|editing| editing - 1);
                                        }
                                    }
                                });
                                let r = &self.cached_cfg.rules[i];
                                let win = match &r.window {
                                    None => i18n::text(language, "no window rule").to_string(),
                                    Some(w) => match w.rect {
                                        None if language == Language::Hungarian => {
                                            format!(
                                                "kiterjesztés minden kijelzőre, {} ms",
                                                w.delay_ms
                                            )
                                        }
                                        None => format!("span all monitors, {}ms", w.delay_ms),
                                        Some(rc) if language == Language::Hungarian => {
                                            format!("egyéni téglalap {:?}, {} ms", rc, w.delay_ms)
                                        }
                                        Some(rc) => format!("rect {:?}, {}ms", rc, w.delay_ms),
                                    },
                                };
                                let prof = if r.profile.is_empty() {
                                    i18n::text(language, "no layout change").to_string()
                                } else if language == Language::Hungarian {
                                    format!("„{}” profil", r.profile)
                                } else {
                                    format!("profile '{}'", r.profile)
                                };
                                let iso = if r.isolate {
                                    if language == Language::Hungarian {
                                        format!(
                                            "csak ez marad bekapcsolva: {}",
                                            monitor_label(
                                                &self.monitors,
                                                &r.keep_monitor,
                                                i18n::text(language, "primary monitor"),
                                                language,
                                            )
                                        )
                                    } else {
                                        format!(
                                            "only {} stays on",
                                            monitor_label(
                                                &self.monitors,
                                                &r.keep_monitor,
                                                "the primary monitor",
                                                language
                                            )
                                        )
                                    }
                                } else if language == Language::Hungarian {
                                    "minden kijelző bekapcsolva marad".to_string()
                                } else {
                                    "all monitors stay on".to_string()
                                };
                                let revert_label = yes_no(language, r.wants_revert());
                                let alt_tab_label = yes_no(language, r.restore_on_alt_tab);
                                let surround_tag = r
                                    .surround
                                    .as_ref()
                                    .filter(|s| s.enabled)
                                    .map(|s| {
                                        format!(
                                            " | NVIDIA Surround {}x{} @ {} Hz",
                                            s.width, s.height, s.refresh
                                        )
                                    })
                                    .unwrap_or_default();
                                if language == Language::Hungarian {
                                    ui.label(format!(
                                        "      {prof}{surround_tag} | {iso} | visszaállítás kilépéskor: {} | visszaállítás Alt-Tabkor: {} | {win}",
                                        revert_label,
                                        alt_tab_label
                                    ));
                                } else {
                                    ui.label(format!(
                                        "      {prof}{surround_tag} | {iso} | revert: {} | restore on alt-tab: {} | {win}",
                                        revert_label,
                                        alt_tab_label
                                    ));
                                }
                            });
        }
        ui.add_space(6.0);
        egui::CollapsingHeader::new(i18n::text(language, "Add a game rule"))
                            .default_open(true)
                            .show(ui, |ui| {
                                ui.horizontal(|ui| {
                                    ui.label(i18n::text(language, "Game executable:"))
                                        .on_hover_text(i18n::text(
                                            language,
                                            "Choose the game's .exe. Sim Display matches its running process by executable name.",
                                        ));
                                    if ui
                                        .text_edit_singleline(&mut self.rule_exe)
                                        .on_hover_text(i18n::text(
                                            language,
                                            "The selected executable name is used to find the running game window.",
                                        ))
                                        .changed()
                                    {
                                        let matches_picked = self
                                            .rule_picked_path
                                            .as_deref()
                                            .and_then(process_name)
                                            .is_some_and(|picked_name| {
                                                picked_name
                                                    .eq_ignore_ascii_case(self.rule_exe.trim())
                                            });
                                        if !matches_picked {
                                            self.rule_picked_path = None;
                                            self.rule_match_exact_path = false;
                                        }
                                    }
                                    if ui
                                        .button(i18n::text(language, "Browse…"))
                                        .on_hover_text(i18n::text(
                                            language,
                                            "Choose an executable file for this game.",
                                        ))
                                        .clicked()
                                    {
                                        if let Some(path) = pick_executable(language) {
                                            let full = path.to_string_lossy().into_owned();
                                            if let Some(name) = process_name(&full) {
                                                self.rule_exe = name;
                                                self.rule_picked_path = Some(full);
                                                self.rule_error = None;
                                            }
                                        }
                                    }
                                    egui::ComboBox::from_label(i18n::text(language, "profile"))
                                        .selected_text(if self.rule_profile.is_empty() {
                                            i18n::text(language, "(no layout change)").to_string()
                                        } else {
                                            self.rule_profile.clone()
                                        })
                                        .show_ui(ui, |ui| {
                                            ui.selectable_value(
                                                &mut self.rule_profile,
                                                String::new(),
                                                i18n::text(language, "(no layout change)"),
                                            );
                                            for n in self.cached_cfg.profiles.keys() {
                                                ui.selectable_value(
                                                    &mut self.rule_profile,
                                                    n.clone(),
                                                    n,
                                                );
                                            }
                                        });
                                });
                                ui.horizontal(|ui| {
                                    ui.label(i18n::text(language, "launch target (optional):"))
                                        .on_hover_text(i18n::text(
                                            language,
                                            "Optional executable, shortcut, or Steam URL used by the Launch button.",
                                        ));
                                    ui.text_edit_singleline(&mut self.rule_launch)
                                        .on_hover_text(i18n::text(
                                            language,
                                            "Leave empty if you only want automatic detection and window resizing.",
                                        ));
                                    if ui
                                        .button(i18n::text(language, "Browse…"))
                                        .on_hover_text(i18n::text(
                                            language,
                                            "Choose a launch target file.",
                                        ))
                                        .clicked()
                                    {
                                        if let Some(path) = pick_executable(language) {
                                            self.rule_launch = path.to_string_lossy().into_owned();
                                        }
                                    }
                                });
                                ui.label(i18n::text(
                                    language,
                                    "   path to an exe/shortcut, or a link like steam://rungameid/266410",
                                ));
                                ui.small(i18n::text(
                                    language,
                                    "Choose the game executable above; the launch target is only needed for the Launch button.",
                                ));
                                ui.horizontal_wrapped(|ui| {
                                    if ui
                                        .checkbox(
                                            &mut self.rule_surround,
                                            i18n::text(
                                                language,
                                                "Use NVIDIA Surround (enables G-Sync across triples)",
                                            ),
                                        )
                                        .on_hover_text(i18n::text(
                                            language,
                                            "Merge connected monitors into one logical NVIDIA Surround display while this game runs so G-Sync stays active, then exit Surround and restore your desktop when the game closes.",
                                        ))
                                        .changed()
                                        && self.rule_surround
                                    {
                                        self.rule_alttab = false;
                                        self.rule_isolate = false;
                                        self.rule_revert = true;
                                        self.win_mode = 0;
                                    }
                                    if self.rule_surround {
                                        ui.label(i18n::text(language, "Per-monitor"));
                                        ui.add(
                                            egui::DragValue::new(&mut self.rule_surround_w)
                                                .range(640..=7680),
                                        );
                                        ui.label("x");
                                        ui.add(
                                            egui::DragValue::new(&mut self.rule_surround_h)
                                                .range(480..=4320),
                                        );
                                        ui.label("@");
                                        ui.add(
                                            egui::DragValue::new(&mut self.rule_surround_hz)
                                                .range(24..=1000)
                                                .suffix(" Hz"),
                                        );
                                        ui.label(i18n::text(language, "Bezel"));
                                        ui.add(
                                            egui::DragValue::new(&mut self.rule_surround_bezel)
                                                .range(0..=500)
                                                .suffix(" px"),
                                        );
                                    }
                                });
                                if self.rule_surround {
                                    ui.small(i18n::text(
                                        language,
                                        "Alt-Tab restore is disabled in NVIDIA Surround mode.",
                                    ));
                                }
                                ui.horizontal(|ui| {
                                    ui.add_enabled(
                                        !self.rule_surround,
                                        egui::Checkbox::new(
                                            &mut self.rule_isolate,
                                            i18n::text(language, "switch other monitors off"),
                                        ),
                                    )
                                    .on_hover_text(i18n::text(
                                        language,
                                        "Turn off every monitor except the selected one while this game is running.",
                                    ));
                                    if self.rule_isolate && !self.rule_surround {
                                        egui::ComboBox::from_label(i18n::text(language, "keep"))
                                            .selected_text(monitor_label(
                                                &self.monitors,
                                                &self.rule_keep,
                                                i18n::text(language, "primary monitor"),
                                                language,
                                            ))
                                            .show_ui(ui, |ui| {
                                                ui.selectable_value(
                                                    &mut self.rule_keep,
                                                    None,
                                                    i18n::text(language, "primary monitor"),
                                                );
                                                for m in &self.monitors {
                                                    ui.selectable_value(
                                                        &mut self.rule_keep,
                                                        Some(m.device_path.clone()),
                                                        &m.name,
                                                    );
                                                }
                                            });
                                    }
                                });
                                ui.horizontal(|ui| {
                                    let forced_revert = self.rule_isolate
                                        || self.rule_alttab
                                        || self.rule_surround;
                                    let mut revert_checked = self.rule_revert || forced_revert;
                                    if ui
                                        .add_enabled(
                                            !forced_revert,
                                            egui::Checkbox::new(
                                                &mut revert_checked,
                                                i18n::text(language, "restore when game exits"),
                                            ),
                                        )
                                        .on_hover_text(i18n::text(
                                            language,
                                            "Restore the saved monitor layout when this game exits.",
                                        ))
                                        .changed()
                                    {
                                        self.rule_revert = revert_checked;
                                    }
                                    if self.rule_surround {
                                        self.rule_alttab = false;
                                    }
                                    ui.add_enabled(
                                        !self.rule_surround,
                                        egui::Checkbox::new(
                                            &mut self.rule_alttab,
                                            i18n::text(language, "restore when I alt-tab away"),
                                        ),
                                    )
                                    .on_hover_text(i18n::text(
                                        language,
                                        "Restore the previous layout after focus leaves this game.",
                                    ));
                                });
                                ui.horizontal(|ui| {
                                    egui::ComboBox::from_label(i18n::text(language, "window"))
                                        .selected_text(i18n::text(
                                            language,
                                            [
                                                "no window rule",
                                                "span all monitors",
                                                "custom rect",
                                            ][self.win_mode],
                                        ))
                                        .show_ui(ui, |ui| {
                                            ui.selectable_value(
                                                &mut self.win_mode,
                                                0,
                                                i18n::text(language, "no window rule"),
                                            );
                                            ui.selectable_value(
                                                &mut self.win_mode,
                                                1,
                                                i18n::text(language, "span all monitors"),
                                            );
                                            ui.selectable_value(
                                                &mut self.win_mode,
                                                2,
                                                i18n::text(language, "custom rect"),
                                            );
                                        });
                                    if self.win_mode > 0 {
                                        ui.checkbox(
                                            &mut self.borderless,
                                            i18n::text(language, "borderless"),
                                        )
                                        .on_hover_text(i18n::text(
                                            language,
                                            "Remove the title bar and window borders before applying the size and position.",
                                        ));
                                        ui.label(i18n::text(language, "delay"))
                                            .on_hover_text(i18n::text(
                                                language,
                                                "Wait after detecting the game before resizing. Keep at 0 for immediate resizing; increase only if the game creates its window late.",
                                            ));
                                        ui.add(
                                            egui::DragValue::new(&mut self.delay_ms)
                                                .suffix(" ms")
                                                .range(0..=60000),
                                        )
                                        .on_hover_text(i18n::text(
                                            language,
                                            "New rules default to 0 ms. A longer delay can help games whose window is not ready immediately.",
                                        ));
                                    }
                                });
                                if self.win_mode == 2 {
                                    ui.horizontal(|ui| {
                                        for (index, (value, label)) in self
                                            .rect
                                            .iter_mut()
                                            .zip(["x", "y", "Width", "Height"])
                                            .enumerate()
                                        {
                                            ui.label(i18n::text(language, label));
                                            let drag = egui::DragValue::new(value).speed(1);
                                            let response = if index >= 2 {
                                                ui.add(drag.range(1..=65535))
                                            } else {
                                                ui.add(drag)
                                            };
                                            response.on_hover_text(i18n::text(
                                                language,
                                                "Coordinates use Windows desktop pixels; negative positions are valid for monitors left of or above the primary display.",
                                            ));
                                        }
                                    });
                                    ui.horizontal(|ui| {
                                        if ui
                                            .button(i18n::text(
                                                language,
                                                "Capture from running window",
                                            ))
                                            .on_hover_text(i18n::text(
                                                language,
                                                "Read the running game window's current position and size.",
                                            ))
                                            .clicked()
                                        {
                                            if let Some(exe) = process_name(&self.rule_exe) {
                                                match ipc_call(
                                                    &ipc,
                                                    &IpcRequest::CaptureWindowRect(exe.clone()),
                                                ) {
                                                    Some(IpcResponse::WindowRect(Ok(Some(
                                                        captured,
                                                    )))) => {
                                                        self.rect = captured;
                                                        self.rule_error = None;
                                                    }
                                                    Some(IpcResponse::WindowRect(Ok(None))) => {
                                                        self.rule_error = Some(
                                                            if language == Language::Hungarian {
                                                                format!(
                                                                    "Nem található látható ablak ehhez: {exe}."
                                                                )
                                                            } else {
                                                                format!(
                                                                    "No visible window found for {exe}."
                                                                )
                                                            },
                                                        );
                                                    }
                                                    Some(IpcResponse::WindowRect(Err(e))) => {
                                                        self.rule_error = Some(e);
                                                    }
                                                    _ => {
                                                        self.rule_error = Some(
                                                            i18n::text(
                                                                language,
                                                                "Could not reach background engine.",
                                                            )
                                                            .to_string(),
                                                        );
                                                    }
                                                }
                                            } else {
                                                self.rule_error =
                                                    Some(if language == Language::Hungarian {
                                                        "Előbb add meg a játék .exe nevét.".into()
                                                    } else {
                                                        "Enter the game's .exe name first.".into()
                                                    });
                                            }
                                        }
                                        egui::ComboBox::from_id_salt("snap-to-monitor")
                                            .selected_text(i18n::text(language, "Snap to monitor"))
                                            .show_ui(ui, |ui| {
                                                if !self.monitors.is_empty()
                                                    && ui
                                                        .selectable_label(
                                                            false,
                                                            i18n::text(language, "All monitors"),
                                                        )
                                                        .clicked()
                                                {
                                                    self.rect = default_window_rect(&self.monitors);
                                                }
                                                for (idx, m) in self.monitors.iter().enumerate() {
                                                    let label = format!(
                                                        "{} {}: {} ({}x{} @ {},{})",
                                                        i18n::text(language, "Display"),
                                                        idx + 1,
                                                        m.name,
                                                        m.width,
                                                        m.height,
                                                        m.x,
                                                        m.y
                                                    );
                                                    if ui.selectable_label(false, label).clicked() {
                                                        self.rect = [
                                                            m.x,
                                                            m.y,
                                                            m.width.min(i32::MAX as u32) as i32,
                                                            m.height.min(i32::MAX as u32) as i32,
                                                        ];
                                                    }
                                                }
                                            });
                                    });
                                }
                                egui::CollapsingHeader::new(i18n::text(
                                    language,
                                    "Advanced rule options",
                                ))
                                .default_open(false)
                                .show(ui, |ui| {
                                    if let Some(picked) = &self.rule_picked_path {
                                        ui.checkbox(
                                            &mut self.rule_match_exact_path,
                                            format!(
                                                "{} ({picked})",
                                                i18n::text(
                                                    language,
                                                    "Match exact executable path",
                                                )
                                            ),
                                        );
                                    }
                                    ui.horizontal(|ui| {
                                        ui.label(i18n::text(
                                            language,
                                            "Window title contains (optional)",
                                        ));
                                        ui.text_edit_singleline(&mut self.rule_window_title);
                                    });
                                    ui.horizontal(|ui| {
                                        ui.label(i18n::text(
                                            language,
                                            "Launch arguments (optional)",
                                        ));
                                        ui.text_edit_singleline(&mut self.rule_launch_args);
                                    });
                                    ui.horizontal(|ui| {
                                        ui.label(i18n::text(
                                            language,
                                            "Pre-launch command (optional)",
                                        ));
                                        ui.text_edit_singleline(&mut self.rule_pre_launch);
                                    });
                                    ui.horizontal(|ui| {
                                        ui.label(i18n::text(
                                            language,
                                            "Post-exit command (optional)",
                                        ));
                                        ui.text_edit_singleline(&mut self.rule_post_exit);
                                    });
                                    if self.win_mode > 0 {
                                        ui.horizontal(|ui| {
                                            ui.label(i18n::text(
                                                language,
                                                "Enforce window placement for",
                                            ));
                                            ui.add(
                                                egui::DragValue::new(&mut self.enforce_for_s)
                                                    .suffix(" s")
                                                    .range(0..=300),
                                            );
                                        });
                                    }
                                    egui::ComboBox::from_label(i18n::text(language, "HDR override"))
                                        .selected_text(i18n::text(
                                            language,
                                            match self.rule_hdr {
                                                None => "Unchanged",
                                                Some(true) => "Force On",
                                                Some(false) => "Force Off",
                                            },
                                        ))
                                        .show_ui(ui, |ui| {
                                            ui.selectable_value(
                                                &mut self.rule_hdr,
                                                None,
                                                i18n::text(language, "Unchanged"),
                                            );
                                            ui.selectable_value(
                                                &mut self.rule_hdr,
                                                Some(true),
                                                i18n::text(language, "Force On"),
                                            );
                                            ui.selectable_value(
                                                &mut self.rule_hdr,
                                                Some(false),
                                                i18n::text(language, "Force Off"),
                                            );
                                        });
                                });
                                if let Some(error) = &self.rule_error {
                                    ui.colored_label(egui::Color32::LIGHT_RED, error);
                                }
                                ui.horizontal(|ui| {
                                    if ui
                                        .button(i18n::text(
                                            language,
                                            if self.edit_rule_index.is_some() {
                                                "Save rule"
                                            } else {
                                                "Add rule"
                                            },
                                        ))
                                        .on_hover_text(i18n::text(
                                            language,
                                            "Save this game's display automation and optional window-resize profile.",
                                        ))
                                        .clicked()
                                    {
                                        let Some(exe) = process_name(&self.rule_exe) else {
                                            self.rule_error =
                                                Some(if language == Language::Hungarian {
                                                    "Válassz ki egy érvényes .exe fájlt ehhez a játékhoz."
                                                        .into()
                                                } else {
                                                    "Select a valid .exe file for this game.".into()
                                                });
                                            return;
                                        };
                                        let candidate_title =
                                            Some(self.rule_window_title.trim().to_string())
                                                .filter(|s| !s.is_empty());
                                        let candidate_path = if self.rule_match_exact_path {
                                            self.rule_picked_path
                                                .as_deref()
                                                .map(str::trim)
                                                .filter(|s| !s.is_empty())
                                                .map(str::to_string)
                                        } else {
                                            None
                                        };
                                        let norm_opt = |opt: Option<&str>| {
                                            opt.map(|s| s.trim().to_lowercase())
                                        };
                                        let duplicate = self
                                            .cached_cfg
                                            .rules
                                            .iter()
                                            .enumerate()
                                            .any(|(index, rule)| {
                                                Some(index) != self.edit_rule_index
                                                    && rule.exe.eq_ignore_ascii_case(&exe)
                                                    && norm_opt(rule.exe_path.as_deref())
                                                        == norm_opt(candidate_path.as_deref())
                                                    && norm_opt(rule.window_title.as_deref())
                                                        == norm_opt(candidate_title.as_deref())
                                            });
                                        if duplicate {
                                            self.rule_error =
                                                Some(if language == Language::Hungarian {
                                                    format!("Már létezik szabály ehhez: {exe}.")
                                                } else {
                                                    format!("A rule for {exe} already exists.")
                                                });
                                            return;
                                        }
                                        if self.win_mode == 2 && !valid_window_rect(self.rect) {
                                            self.rule_error = Some(
                                                i18n::text(
                                                    language,
                                                    "Window width and height must be positive, and the position plus size must fit the supported coordinate range.",
                                                )
                                                .to_string(),
                                            );
                                            return;
                                        }
                                        let window = match self.win_mode {
                                            0 => None,
                                            1 => Some(WindowRule {
                                                borderless: self.borderless,
                                                rect: None,
                                                delay_ms: self.delay_ms,
                                                enforce_for_s: self.enforce_for_s,
                                            }),
                                            _ => Some(WindowRule {
                                                borderless: self.borderless,
                                                rect: Some(self.rect),
                                                delay_ms: self.delay_ms,
                                                enforce_for_s: self.enforce_for_s,
                                            }),
                                        };
                                        let launch = Some(self.rule_launch.trim().to_string())
                                            .filter(|s| !s.is_empty());
                                        let launch_args =
                                            Some(self.rule_launch_args.trim().to_string())
                                                .filter(|s| !s.is_empty());
                                        let pre_launch =
                                            Some(self.rule_pre_launch.trim().to_string())
                                                .filter(|s| !s.is_empty());
                                        let post_exit =
                                            Some(self.rule_post_exit.trim().to_string())
                                                .filter(|s| !s.is_empty());
                                        let window_title =
                                            Some(self.rule_window_title.trim().to_string())
                                                .filter(|s| !s.is_empty());
                                        let exe_path = if self.rule_match_exact_path {
                                            self.rule_picked_path
                                                .as_deref()
                                                .map(str::trim)
                                                .filter(|s| !s.is_empty())
                                                .map(str::to_string)
                                        } else {
                                            None
                                        };
                                        let surround = if self.rule_surround {
                                            Some(SurroundRule {
                                                enabled: true,
                                                monitors: Vec::new(),
                                                width: self.rule_surround_w,
                                                height: self.rule_surround_h,
                                                refresh: self.rule_surround_hz,
                                                bezel_px: self.rule_surround_bezel,
                                            })
                                        } else {
                                            None
                                        };
                                        let rule = Rule {
                                            id: self.rule_id.clone(),
                                            exe,
                                            exe_path,
                                            window_title,
                                            profile: if self.rule_surround {
                                                String::new()
                                            } else {
                                                self.rule_profile.clone()
                                            },
                                            revert_on_exit: self.rule_revert
                                                || self.rule_isolate
                                                || self.rule_alttab
                                                || self.rule_surround,
                                            enabled: true,
                                            window: if self.rule_surround {
                                                None
                                            } else {
                                                window
                                            },
                                            launch,
                                            launch_args,
                                            pre_launch,
                                            post_exit,
                                            hdr: self.rule_hdr,
                                            isolate: !self.rule_surround && self.rule_isolate,
                                            keep_monitor: if !self.rule_surround
                                                && self.rule_isolate
                                            {
                                                self.rule_keep.clone()
                                            } else {
                                                None
                                            },
                                            restore_on_alt_tab: !self.rule_surround
                                                && self.rule_alttab,
                                            surround,
                                        };
                                        self.rule_error = None;
                                        let edit_rule_index = self.edit_rule_index;
                                        modify(&ipc, move |c| {
                                            if let Some(index) = edit_rule_index {
                                                if let Some(existing) = c.rules.get_mut(index) {
                                                    let enabled = existing.enabled;
                                                    let prev_monitors = existing
                                                        .surround
                                                        .as_mut()
                                                        .map(|sr| std::mem::take(&mut sr.monitors))
                                                        .unwrap_or_default();
                                                    let mut next = Rule { enabled, ..rule };
                                                    if let Some(new_sr) = next.surround.as_mut() {
                                                        new_sr.monitors = prev_monitors;
                                                    }
                                                    *existing = next;
                                                }
                                            } else {
                                                c.rules.push(rule);
                                            }
                                        });
                                        self.reset_rule_form();
                                    }
                                    if self.edit_rule_index.is_some()
                                        && ui.button(i18n::text(language, "Cancel edit")).clicked()
                                    {
                                        self.reset_rule_form();
                                    }
                                });
                            });
        ui.separator();
    }
}
