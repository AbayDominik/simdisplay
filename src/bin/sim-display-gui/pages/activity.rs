use crate::*;

impl App {
    pub(crate) fn activity_page(&mut self, ui: &mut egui::Ui) {
        let language = self.cached_cfg.language;
        ui.heading(i18n::text(language, "Log"));
        if self.cached_logs.is_empty() {
            ui.label(i18n::text(language, "No events have been recorded yet."));
        }
        egui::ScrollArea::vertical()
            .id_salt("log")
            .max_height(600.0)
            .stick_to_bottom(true)
            .show(ui, |ui| {
                for l in &self.cached_logs {
                    egui::Frame::group(ui.style()).show(ui, |ui| {
                        ui.monospace(i18n::log_line(language, l).as_ref());
                    });
                }
            });
    }
}
