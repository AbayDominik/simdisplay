use crate::*;

impl App {
    pub(crate) fn automation_page(&mut self, ui: &mut egui::Ui) {
        let ipc = self.ipc.clone();
        let language = self.cached_cfg.language;
        egui::CollapsingHeader::new(i18n::text(
                            language,
                            "Automatic: fullscreen game -> other monitors off",
                        ))
                        .default_open(true)
                        .show(ui, |ui| {
                            let fs = self.cached_cfg.fullscreen.clone();
                            let mut en = fs.enabled;
                            if ui
                                .checkbox(
                                    &mut en,
                                    i18n::text(
                                        language,
                                        "Switch the other monitors off when a fullscreen game is detected",
                                    ),
                                )
                                .on_hover_text(i18n::text(
                                    language,
                                    "Automatically disable other monitors while a fullscreen app is active.",
                                ))
                                .changed()
                            {
                                modify(&ipc, |c| c.fullscreen.enabled = en);
                            }
                            ui.horizontal(|ui| {
                                let current_d = fs.delay_s;
                                let mut d = self.draft_fs_delay_s.unwrap_or(current_d);
                                ui.label(i18n::text(language, "must be fullscreen for"))
                                    .on_hover_text(i18n::text(
                                        language,
                                        "Require a fullscreen window to remain detected before switching monitors.",
                                    ));
                                let resp = ui
                                    .add(egui::DragValue::new(&mut d).range(1..=60).suffix(" s"))
                                    .on_hover_text(i18n::text(
                                        language,
                                        "A longer wait avoids reacting to brief fullscreen menus or videos.",
                                    ));
                                handle_drag_draft(
                                    &resp, d, current_d, &mut self.draft_fs_delay_s,
                                    |next| modify(&ipc, move |c| c.fullscreen.delay_s = next),
                                );
                            });
                            ui.label(i18n::text(language, "When the game loses focus"));
                            let mut restore_on_alt_tab = fs.restore_on_alt_tab;
                            ui.radio_value(
                                &mut restore_on_alt_tab,
                                true,
                                i18n::text(language, "Restore monitors when I Alt-Tab away"),
                            )
                            .on_hover_text(i18n::text(
                                language,
                                "Temporarily restore the previous display layout while the game is in the background.",
                            ));
                            ui.radio_value(
                                &mut restore_on_alt_tab,
                                false,
                                i18n::text(language, "Keep monitors off until the game exits"),
                            )
                            .on_hover_text(i18n::text(
                                language,
                                "Alt-Tab will not restore displays. The previous layout is still restored automatically when the game exits.",
                            ));
                            if restore_on_alt_tab != fs.restore_on_alt_tab {
                                modify(&ipc, |c| {
                                    c.fullscreen.restore_on_alt_tab = restore_on_alt_tab
                                });
                            }
                            ui.label(i18n::text(
                                language,
                                "What should trigger fullscreen automation?",
                            ));
                            let mut only_selected = fs.only_selected;
                            ui.radio_value(
                                &mut only_selected,
                                false,
                                i18n::text(language, "Every fullscreen app"),
                            )
                            .on_hover_text(i18n::text(
                                language,
                                "Any fullscreen app can trigger monitor isolation unless it is listed under Exceptions.",
                            ));
                            ui.radio_value(
                                &mut only_selected,
                                true,
                                i18n::text(language, "Only games with rules I add"),
                            )
                            .on_hover_text(i18n::text(
                                language,
                                "Only enabled games in the list below can trigger isolation. Entries under Exceptions are still ignored.",
                            ));
                            if only_selected != fs.only_selected {
                                modify(&ipc, |c| c.fullscreen.only_selected = only_selected);
                            }
                            if fs.only_selected {
                                ui.horizontal(|ui| {
                                    ui.heading(i18n::text(language, "Fullscreen game rules"));
                                    if ui
                                        .button(i18n::text(language, "Add game rule…"))
                                        .on_hover_text(i18n::text(
                                            language,
                                            "Choose a game's executable and add it to the fullscreen detection rules.",
                                        ))
                                        .clicked()
                                    {
                                        if let Some(path) = pick_executable(language) {
                                            if let Some(name) =
                                                process_name(&path.to_string_lossy())
                                            {
                                                let already_added = fs
                                                    .rules
                                                    .iter()
                                                    .any(|rule| rule.exe.eq_ignore_ascii_case(&name));
                                                if !already_added {
                                                    modify(&ipc, move |c| {
                                                        c.fullscreen.include.retain(|entry| {
                                                            !entry.eq_ignore_ascii_case(&name)
                                                        });
                                                        c.fullscreen.rules.push(FullscreenRule {
                                                    id: String::new(),
                                                    exe_path: None,
                                                    window_title: None,
                                                            exe: name,
                                                            enabled: true,
                                                        });
                                                    });
                                                }
                                            }
                                        }
                                    }
                                });
                                ui.small(i18n::text(
                                    language,
                                    "Only checked games can trigger fullscreen monitor switching. You can turn rules off without deleting them.",
                                ));
                                if fs.rules.is_empty() && fs.include.is_empty() {
                                    ui.label(i18n::text(
                                        language,
                                        "No fullscreen game rules yet. Add a game rule to get started.",
                                    ));
                                    if !self.cached_cfg.rules.is_empty() {
                                        ui.small(i18n::text(
                                            language,
                                            "Note: rules on the Game rules page are separate from fullscreen game rules.",
                                        ));
                                    }
                                } else if fs.include.is_empty()
                                    && !fs.rules.iter().any(|rule| rule.enabled)
                                {
                                    ui.colored_label(
                                        egui::Color32::LIGHT_RED,
                                        i18n::text(language, "All fullscreen game rules are disabled."),
                                    );
                                }
                                for (index, rule) in fs.rules.iter().enumerate() {
                                    ui.horizontal(|ui| {
                                        let mut enabled = rule.enabled;
                                        if ui
                                            .checkbox(&mut enabled, "")
                                            .on_hover_text(i18n::text(
                                                language,
                                                "Enable or disable this game's fullscreen detection rule.",
                                            ))
                                            .changed()
                                        {
                                            modify(&ipc, move |c| {
                                                if let Some(rule) = c.fullscreen.rules.get_mut(index)
                                                {
                                                    rule.enabled = enabled;
                                                }
                                            });
                                        }
                                        ui.strong(&rule.exe);
                                        if ui
                                            .button(i18n::text(language, "Remove rule"))
                                            .on_hover_text(i18n::text(
                                                language,
                                                "Remove this game's fullscreen detection rule.",
                                            ))
                                            .clicked()
                                        {
                                            modify(&ipc, move |c| {
                                                if index < c.fullscreen.rules.len() {
                                                    c.fullscreen.rules.remove(index);
                                                }
                                            });
                                        }
                                    });
                                }
                            }
                            egui::ComboBox::from_label(i18n::text(language, "monitor to keep"))
                                .selected_text(monitor_label(
                                    &self.monitors,
                                    &fs.keep,
                                    i18n::text(language, "the monitor the game is on"),
                                    language,
                                ))
                                .show_ui(ui, |ui| {
                                    if ui
                                        .selectable_label(
                                            fs.keep.is_none(),
                                            i18n::text(language, "the monitor the game is on"),
                                        )
                                        .clicked()
                                    {
                                        modify(&ipc, |c| c.fullscreen.keep = None);
                                    }
                                    for m in &self.monitors {
                                        if ui
                                            .selectable_label(
                                                fs.keep.as_deref() == Some(m.device_path.as_str()),
                                                &m.name,
                                            )
                                            .clicked()
                                        {
                                            let p = m.device_path.clone();
                                            modify(&ipc, move |c| c.fullscreen.keep = Some(p));
                                        }
                                    }
                                });
                            ui.horizontal(|ui| {
                                ui.label(i18n::text(language, "Exceptions"));
                                if ui
                                    .button(i18n::text(language, "Add executable…"))
                                    .on_hover_text(i18n::text(
                                        language,
                                        "Choose an app that should never trigger fullscreen automation.",
                                    ))
                                    .clicked()
                                {
                                    if let Some(path) = pick_executable(language) {
                                        if let Some(name) = process_name(&path.to_string_lossy()) {
                                            if !fs
                                                .exclude
                                                .iter()
                                                .any(|entry| entry.eq_ignore_ascii_case(&name))
                                            {
                                                modify(&ipc, move |c| {
                                                    c.fullscreen.exclude.push(name)
                                                });
                                            }
                                        }
                                    }
                                }
                            });
                            if fs.exclude.is_empty() {
                                ui.small(i18n::text(
                                    language,
                                    "No exceptions. Choose an executable to exclude fullscreen apps such as browsers or video players.",
                                ));
                            }
                            for (index, exe) in fs.exclude.iter().enumerate() {
                                ui.horizontal(|ui| {
                                    ui.monospace(exe);
                                    if ui.button(i18n::text(language, "Remove")).clicked() {
                                        modify(&ipc, move |c| {
                                            if index < c.fullscreen.exclude.len() {
                                                c.fullscreen.exclude.remove(index);
                                            }
                                        });
                                    }
                                });
                            }
                        });
    }
}
