use crate::*;

impl App {
    pub(crate) fn instant_replay_page(&mut self, ui: &mut egui::Ui) {
        let language = self.cached_cfg.language;
        let ipc = self.ipc.clone();
        let ir = self.cached_cfg.instant_replay.clone();

        if !self.ir_auto_checked && !self.ir_busy {
            self.ir_auto_checked = true;
            self.spawn_ir_op(IrOp::Check);
        }

        egui::Frame::group(ui.style()).show(ui, |ui| {
            ui.set_min_width(ui.available_width());
            let mut enabled = ir.enabled;
            if ui
                .checkbox(
                    &mut enabled,
                    i18n::text(language, "Enable NVIDIA Instant Replay automation"),
                )
                .changed()
            {
                modify(&ipc, move |c| c.instant_replay.enabled = enabled);
            }
            ui.small(i18n::text(
                language,
                "Requires NVIDIA App v11.0.9.565+ with \"Allow AI agents to control the NVIDIA App\" enabled.",
            ));
            ui.add_space(8.0);

            ui.horizontal(|ui| {
                ui.label(i18n::text(language, "NVIDIA App status"));
                if ui
                    .add_enabled(!self.ir_busy, egui::Button::new(i18n::text(language, "Check status")))
                    .clicked()
                {
                    self.spawn_ir_op(IrOp::Check);
                }
                if ui
                    .add_enabled(!self.ir_busy, egui::Button::new(i18n::text(language, "Turn ON now")))
                    .clicked()
                {
                    self.spawn_ir_op(IrOp::Set(true));
                }
                if ui
                    .add_enabled(!self.ir_busy, egui::Button::new(i18n::text(language, "Turn OFF now")))
                    .clicked()
                {
                    self.spawn_ir_op(IrOp::Set(false));
                }
            });
            if self.ir_busy {
                ui.small(i18n::text(language, "Checking NVIDIA App..."));
            } else {
                match &self.ir_live_state {
                    Some(Ok(true)) => {
                        ui.colored_label(
                            egui::Color32::from_rgb(116, 190, 145),
                            i18n::text(language, "Instant Replay: ON"),
                        );
                    }
                    Some(Ok(false)) => {
                        ui.small(i18n::text(language, "Instant Replay: OFF"));
                    }
                    Some(Err(err)) => {
                        ui.colored_label(egui::Color32::from_rgb(230, 120, 110), err);
                    }
                    None => {
                        ui.small(i18n::text(language, "Instant Replay not checked yet."));
                    }
                }
            }
        });

        ui.add_space(12.0);
        egui::Frame::group(ui.style()).show(ui, |ui| {
            ui.set_min_width(ui.available_width());
            ui.label(i18n::text(language, "When a listed game launches"));
            ui.horizontal(|ui| {
                if ui
                    .selectable_label(
                        ir.mode == InstantReplayMode::EnableForListed,
                        i18n::text(language, "Turn ON for listed games"),
                    )
                    .clicked()
                {
                    modify(&ipc, |c| {
                        c.instant_replay.mode = InstantReplayMode::EnableForListed;
                    });
                }
                if ui
                    .selectable_label(
                        ir.mode == InstantReplayMode::DisableForListed,
                        i18n::text(language, "Turn OFF for listed games"),
                    )
                    .clicked()
                {
                    modify(&ipc, |c| {
                        c.instant_replay.mode = InstantReplayMode::DisableForListed;
                    });
                }
            });

            ui.add_space(8.0);
            ui.label(i18n::text(language, "When the game exits"));
            ui.horizontal(|ui| {
                for (action, label) in [
                    (InstantReplayExitAction::TurnOn, "Turn ON"),
                    (InstantReplayExitAction::TurnOff, "Turn OFF"),
                    (InstantReplayExitAction::DoNothing, "Do nothing"),
                ] {
                    if ui
                        .selectable_label(ir.on_exit == action, i18n::text(language, label))
                        .clicked()
                    {
                        modify(&ipc, move |c| c.instant_replay.on_exit = action);
                    }
                }
            });

            ui.add_space(10.0);
            ui.horizontal(|ui| {
                ui.label(i18n::text(language, "Listed games"));
                if ui.button(i18n::text(language, "Add executable…")).clicked() {
                    if let Some(path) = pick_executable(language) {
                        if let Some(name) = process_name(&path.to_string_lossy()) {
                            if !ir
                                .apps
                                .iter()
                                .any(|entry| entry.eq_ignore_ascii_case(&name))
                            {
                                modify(&ipc, move |c| c.instant_replay.apps.push(name));
                            }
                        }
                    }
                }
            });
            if ir.apps.is_empty() {
                ui.small(i18n::text(
                    language,
                    "No games added yet. Choose an executable to match.",
                ));
            }
            for (index, exe) in ir.apps.iter().enumerate() {
                ui.horizontal(|ui| {
                    ui.monospace(exe);
                    if ui.button(i18n::text(language, "Remove")).clicked() {
                        modify(&ipc, move |c| {
                            if index < c.instant_replay.apps.len() {
                                c.instant_replay.apps.remove(index);
                            }
                        });
                    }
                });
            }
        });
    }
}
