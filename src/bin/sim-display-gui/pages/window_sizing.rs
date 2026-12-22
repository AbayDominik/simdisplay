use crate::*;

impl App {
    pub(crate) fn window_sizing_page(&mut self, ui: &mut egui::Ui) {
        let ipc = self.ipc.clone();
        let language = self.cached_cfg.language;
        ui.heading(i18n::text(language, "Window sizing profiles"));
        ui.small(i18n::text(
                            language,
                            "Set a game's window size and position, apply it automatically at game start, or resize a running game with one click.",
                        ));
        ui.add_space(8.0);
        if self.cached_cfg.rules.is_empty() {
            ui.label(i18n::text(
                language,
                "No game rules yet. Add a window sizing profile to get started.",
            ));
        }
        let ws_rule_count = self.cached_cfg.rules.len();
        for index in 0..ws_rule_count {
            egui::Frame::group(ui.style()).show(ui, |ui| {
                ui.set_min_width(ui.available_width());
                let rule = &self.cached_cfg.rules[index];
                                ui.horizontal(|ui| {
                                    ui.strong(&rule.exe);
                                    ui.label(if rule.enabled {
                                        i18n::text(language, "Enabled")
                                    } else {
                                        i18n::text(language, "Disabled")
                                    });
                                });
                                if let Some(window) = &rule.window {
                                    let description = match window.rect {
                                        None => {
                                            i18n::text(language, "Window spans all monitors")
                                                .to_string()
                                        }
                                        Some([x, y, width, height]) => format!(
                                            "{}: {x}, {y}, {width} x {height}",
                                            i18n::text(language, "Custom window position and size")
                                        ),
                                    };
                                    ui.label(format!(
                                        "{} · {} · {} ms",
                                        description,
                                        if window.borderless {
                                            i18n::text(language, "Borderless")
                                        } else {
                                            i18n::text(language, "Windowed")
                                        },
                                        window.delay_ms,
                                    ));
                                    ui.horizontal(|ui| {
                                        if ui
                                            .button(i18n::text(language, "Resize window now"))
                                            .on_hover_text(i18n::text(
                                                language,
                                                "Apply this game's saved size, position, and borderless settings immediately.",
                                            ))
                                            .clicked()
                                        {
                                            let key = if self.cached_cfg.rules[index].id.is_empty()
                                            {
                                                self.cached_cfg.rules[index].exe.clone()
                                            } else {
                                                self.cached_cfg.rules[index].id.clone()
                                            };
                                            send_cmd(&ipc, IpcCmd::ApplyWindow(key));
                                        }
                                        if ui
                                            .button(i18n::text(language, "Edit window settings"))
                                            .clicked()
                                        {
                                            let rule_copy = self.cached_cfg.rules[index].clone();
                                            self.load_rule_for_edit(index, &rule_copy);
                                            self.page = Page::Games;
                                        }
                                    });
                                } else {
                                    ui.small(i18n::text(language, "No window sizing saved"));
                                    if ui
                                        .button(i18n::text(language, "Set up window sizing"))
                                        .clicked()
                                    {
                                        let rule_copy = self.cached_cfg.rules[index].clone();
                                        self.load_rule_for_edit(index, &rule_copy);
                                        self.page = Page::Games;
                                    }
                                }
                            });
        }
        ui.add_space(8.0);
        if ui
            .button(i18n::text(language, "Add a window sizing profile"))
            .clicked()
        {
            self.reset_rule_form();
            self.page = Page::Games;
        }
    }
}
