use crate::*;

impl App {
    pub(crate) fn activity_page(&mut self, ui: &mut egui::Ui) {
        let language = self.cached_cfg.language;
        ui.heading(i18n::text(language, "Log"));
        if self.cached_logs.is_empty() {
            ui.label(i18n::text(language, "No events have been recorded yet."));
            return;
        }
        let row_height =
            ui.text_style_height(&egui::TextStyle::Monospace) + ui.spacing().item_spacing.y + 14.0;
        let total = self.cached_logs.len();
        egui::ScrollArea::vertical()
            .id_salt("log")
            .max_height(600.0)
            .stick_to_bottom(true)
            .show_rows(ui, row_height, total, |ui, row_range| {
                for l in &self.cached_logs[row_range] {
                    egui::Frame::group(ui.style()).show(ui, |ui| {
                        ui.add(
                            egui::Label::new(
                                egui::RichText::new(i18n::log_line(language, l).as_ref())
                                    .monospace(),
                            )
                            .truncate(),
                        );
                    });
                }
            });
    }
}
