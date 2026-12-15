use eframe::egui;
use sim_display::config::Language;
use sim_display::display::MonitorState;
use sim_display::i18n;

pub fn monitor_map(
    ui: &mut egui::Ui,
    monitors: &[MonitorState],
    height: f32,
    id_salt: &str,
    language: Language,
) {
    let width = ui.available_width().max(160.0);
    let (canvas, _) = ui.allocate_exact_size(egui::vec2(width, height), egui::Sense::hover());
    let painter = ui.painter_at(canvas);
    painter.rect_filled(canvas, 8.0, egui::Color32::from_rgb(23, 28, 35));

    let connected: Vec<_> = monitors
        .iter()
        .filter(|m| m.width > 0 && m.height > 0)
        .collect();
    if connected.is_empty() {
        painter.text(
            canvas.center(),
            egui::Align2::CENTER_CENTER,
            i18n::text(language, "No monitor layout available"),
            egui::FontId::proportional(14.0),
            egui::Color32::from_rgb(155, 165, 178),
        );
        return;
    }
    let min_x = connected.iter().map(|m| i64::from(m.x)).min().unwrap_or(0);
    let min_y = connected.iter().map(|m| i64::from(m.y)).min().unwrap_or(0);
    let max_x = connected
        .iter()
        .map(|m| i64::from(m.x) + i64::from(m.width))
        .max()
        .unwrap_or(min_x + 1);
    let max_y = connected
        .iter()
        .map(|m| i64::from(m.y) + i64::from(m.height))
        .max()
        .unwrap_or(min_y + 1);
    let span_w = (max_x - min_x).max(1) as f32;
    let span_h = (max_y - min_y).max(1) as f32;
    let inner = canvas.shrink(16.0);
    let scale = (inner.width() / span_w).min(inner.height() / span_h);
    let map_size = egui::vec2(span_w * scale, span_h * scale);
    let origin = inner.center() - map_size * 0.5;
    let colors = [
        egui::Color32::from_rgb(56, 117, 184),
        egui::Color32::from_rgb(46, 151, 139),
        egui::Color32::from_rgb(145, 105, 190),
        egui::Color32::from_rgb(190, 125, 65),
    ];

    for (index, monitor) in connected.iter().enumerate() {
        let rect = egui::Rect::from_min_size(
            origin
                + egui::vec2(
                    (i64::from(monitor.x) - min_x) as f32 * scale,
                    (i64::from(monitor.y) - min_y) as f32 * scale,
                ),
            egui::vec2(monitor.width as f32 * scale, monitor.height as f32 * scale),
        );
        let primary = monitor.x == 0 && monitor.y == 0;
        let fill = colors[index % colors.len()];
        painter.rect_filled(rect, 5.0, fill.gamma_multiply(0.58));
        painter.rect_stroke(
            rect,
            5.0,
            egui::Stroke::new(
                if primary { 2.0_f32 } else { 1.0_f32 },
                if primary {
                    egui::Color32::from_rgb(245, 190, 90)
                } else {
                    fill
                },
            ),
            egui::StrokeKind::Inside,
        );
        if rect.width() >= 72.0 && rect.height() >= 42.0 {
            painter.text(
                rect.center() - egui::vec2(0.0, 7.0),
                egui::Align2::CENTER_CENTER,
                format!("{} {}", i18n::text(language, "Display"), index + 1),
                egui::FontId::proportional(13.0),
                egui::Color32::WHITE,
            );
            painter.text(
                rect.center() + egui::vec2(0.0, 10.0),
                egui::Align2::CENTER_CENTER,
                format!("{} x {}", monitor.width, monitor.height),
                egui::FontId::proportional(10.0),
                egui::Color32::from_rgb(215, 224, 233),
            );
        } else {
            painter.text(
                rect.center(),
                egui::Align2::CENTER_CENTER,
                format!("{}", index + 1),
                egui::FontId::proportional(13.0),
                egui::Color32::WHITE,
            );
        }
        let hit = ui.interact(
            rect,
            ui.make_persistent_id(("monitor-map", id_salt, index)),
            egui::Sense::hover(),
        );
        let name = monitor.name.clone();
        let (w, h, hz, mx, my, scale) = (
            monitor.width,
            monitor.height,
            monitor.refresh,
            monitor.x,
            monitor.y,
            monitor.scale,
        );
        hit.on_hover_ui(move |ui| {
            ui.label(format!(
                "{name}\n{w} x {h} @ {hz} Hz\n{}: {mx}, {my}\n{}: {scale}%{}",
                i18n::text(language, "Position"),
                i18n::text(language, "Scale"),
                if primary {
                    if language == Language::Hungarian {
                        "\nElsődleges kijelző"
                    } else {
                        "\nPrimary display"
                    }
                } else {
                    ""
                }
            ));
        });
    }
}
