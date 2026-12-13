use eframe::egui::{self, Color32, RichText, Stroke, Ui};

pub(super) const BG: Color32 = Color32::from_rgb(11, 16, 24);
pub(super) const SIDE: Color32 = Color32::from_rgb(16, 23, 34);
pub(super) const CARD: Color32 = Color32::from_rgb(21, 31, 45);
pub(super) const RAISED: Color32 = Color32::from_rgb(27, 41, 59);
pub(super) const BORDER: Color32 = Color32::from_rgb(43, 60, 81);
pub(super) const TEXT: Color32 = Color32::from_rgb(242, 246, 252);
pub(super) const MUTED: Color32 = Color32::from_rgb(167, 184, 206);
pub(super) const ACCENT: Color32 = Color32::from_rgb(87, 227, 192);
pub(super) const INK: Color32 = Color32::from_rgb(8, 25, 35);
pub(super) const REF: Color32 = Color32::from_rgb(143, 180, 255);
pub(super) const WARN: Color32 = Color32::from_rgb(255, 208, 128);
pub(super) const ERROR: Color32 = Color32::from_rgb(255, 135, 150);

pub(super) fn configure(ctx: &egui::Context, font: Option<Vec<u8>>) {
    if let Some(font) = font {
        let mut fonts = egui::FontDefinitions::default();
        fonts
            .font_data
            .insert("Segoe UI".into(), egui::FontData::from_owned(font).into());
        if let Some(family) = fonts.families.get_mut(&egui::FontFamily::Proportional) {
            family.insert(0, "Segoe UI".into());
        }
        ctx.set_fonts(fonts);
    }
    let mut style = egui::Style::default();
    for (text, size) in [
        (egui::TextStyle::Small, 12.0),
        (egui::TextStyle::Body, 14.0),
        (egui::TextStyle::Button, 14.0),
        (egui::TextStyle::Heading, 16.0),
    ] {
        style
            .text_styles
            .insert(text, egui::FontId::proportional(size));
    }
    style
        .text_styles
        .insert(egui::TextStyle::Monospace, egui::FontId::monospace(13.0));
    style.spacing.item_spacing = egui::vec2(8.0, 8.0);
    style.spacing.interact_size.y = 36.0;
    style.spacing.button_padding = egui::vec2(8.0, 6.0);
    style.visuals = egui::Visuals::dark();
    let v = &mut style.visuals;
    v.override_text_color = Some(TEXT);
    v.panel_fill = BG;
    v.window_fill = CARD;
    v.extreme_bg_color = SIDE;
    v.faint_bg_color = RAISED;
    v.window_corner_radius = egui::CornerRadius::same(12);
    v.selection.bg_fill = RAISED;
    v.selection.stroke = Stroke::new(1.0, REF);
    for (widget, fill) in [
        (&mut v.widgets.inactive, RAISED),
        (&mut v.widgets.hovered, BORDER),
        (&mut v.widgets.active, BORDER),
        (&mut v.widgets.open, RAISED),
        (&mut v.widgets.noninteractive, CARD),
    ] {
        widget.bg_fill = fill;
        widget.weak_bg_fill = fill;
        widget.bg_stroke = Stroke::new(1.0, BORDER);
        widget.fg_stroke = Stroke::new(1.0, TEXT);
        widget.corner_radius = egui::CornerRadius::same(8);
    }
    v.widgets.active.bg_stroke = Stroke::new(2.0, ACCENT);
    ctx.set_theme(egui::Theme::Dark);
    ctx.set_style_of(egui::Theme::Dark, style);
}

pub(super) fn card() -> egui::Frame {
    egui::Frame::new()
        .fill(CARD)
        .stroke(Stroke::new(1.0, BORDER))
        .inner_margin(16)
        .corner_radius(12)
}

pub(super) fn section(ui: &mut Ui, content: impl FnOnce(&mut Ui)) {
    card().show(ui, |ui| {
        ui.set_min_width(ui.available_width());
        content(ui);
    });
}

pub(super) fn button(ui: &mut Ui, label: &str, primary: bool) -> egui::Response {
    let fill = if primary { ACCENT } else { RAISED };
    let text = if primary { INK } else { TEXT };
    let stroke = if primary { ACCENT } else { BORDER };
    let button = egui::Button::new(RichText::new(label).color(text))
        .fill(fill)
        .stroke(Stroke::new(1.0, stroke))
        .wrap();
    let response = ui.add_sized(
        [ui.available_width(), if primary { 44.0 } else { 36.0 }],
        button,
    );
    if response.has_focus() {
        ui.painter().rect_stroke(
            response.rect.expand(2.0),
            9,
            Stroke::new(2.0, ACCENT),
            egui::StrokeKind::Outside,
        );
    }
    response
}

pub(super) fn status(ui: &mut Ui, label: &str, color: Color32) {
    ui.horizontal(|ui| {
        let (rect, _) = ui.allocate_exact_size(egui::vec2(14.0, 14.0), egui::Sense::hover());
        let center = rect.center();
        let stroke = Stroke::new(1.5, color);
        if color == ACCENT {
            ui.painter().line(
                vec![
                    center + egui::vec2(-4.0, 0.0),
                    center + egui::vec2(-1.0, 3.0),
                    center + egui::vec2(5.0, -4.0),
                ],
                stroke,
            );
        } else if color == WARN || color == ERROR {
            ui.painter().circle_stroke(center, 5.5, stroke);
            ui.painter()
                .line_segment([center - egui::vec2(0.0, 3.0), center], stroke);
            ui.painter()
                .circle_filled(center + egui::vec2(0.0, 2.5), 1.0, color);
        } else {
            ui.painter().circle_stroke(center, 4.0, stroke);
        }
        ui.label(RichText::new(label).color(color).size(13.0));
    });
}

pub(super) fn wordmark(ui: &mut Ui) {
    let (rect, _) = ui.allocate_exact_size(egui::vec2(33.0, 30.0), egui::Sense::hover());
    for (index, color) in [BORDER, REF, ACCENT].into_iter().enumerate() {
        let position =
            rect.min + egui::vec2(index as f32 * 4.0 + 1.0, (2 - index) as f32 * 4.0 + 4.0);
        ui.painter().rect_stroke(
            egui::Rect::from_min_size(position, egui::vec2(22.0, 15.0)),
            3,
            Stroke::new(1.5, color),
            egui::StrokeKind::Inside,
        );
    }
    ui.label(RichText::new("TrueRate").size(24.0).strong());
}

pub(super) fn decimal(value: f64, places: usize) -> String {
    format!("{value:.places$}").replace('.', ",")
}
