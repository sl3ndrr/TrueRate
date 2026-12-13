use super::{TrueRateApp, status, theme};
use crate::media::encode::Encoder;
use eframe::egui::{self, Ui};

impl TrueRateApp {
    pub(super) fn header(&mut self, ui: &mut Ui, separate_queue: bool, use_drawer: bool) {
        egui::Panel::top("kopf")
            .exact_size(60.0)
            .resizable(false)
            .frame(
                egui::Frame::new()
                    .fill(theme::SIDE)
                    .inner_margin(egui::Margin::symmetric(24, 0)),
            )
            .show(ui, |ui| {
                ui.horizontal_centered(|ui| {
                    theme::wordmark(ui);
                    if separate_queue
                        && ui
                            .selectable_label(
                                self.queue_view,
                                if self.queue_view {
                                    "Zur Analyse"
                                } else {
                                    "Warteschlange"
                                },
                            )
                            .clicked()
                    {
                        self.queue_view = !self.queue_view;
                    }
                    if use_drawer
                        && self.selected.is_some()
                        && ui.selectable_label(self.export_drawer, "Export").clicked()
                    {
                        self.export_drawer = !self.export_drawer;
                        self.queue_view = false;
                    }
                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                        if ui.button("Einstellungen").clicked() {
                            self.show_settings = !self.show_settings;
                        }
                        if ui.available_width() > 265.0 {
                            let (text, color) = if self.caps.is_some() {
                                ("FFmpeg bereit", theme::ACCENT)
                            } else if self.tool_check.is_some() {
                                ("Prüft Werkzeuge", theme::REF)
                            } else {
                                ("FFmpeg prüfen", theme::ERROR)
                            };
                            theme::status(ui, text, color);
                            if ui.available_width() > 204.0
                                && let Some(caps) = &self.caps
                            {
                                let nvenc = [Encoder::H264Nvenc, Encoder::HevcNvenc]
                                    .into_iter()
                                    .any(|encoder| {
                                        status::encoder_error(Some(caps), encoder).is_none()
                                    });
                                theme::status(
                                    ui,
                                    if nvenc {
                                        "NVENC verfügbar"
                                    } else {
                                        "NVENC nicht verfügbar"
                                    },
                                    if nvenc { theme::ACCENT } else { theme::MUTED },
                                );
                            }
                        }
                    });
                });
            });
    }

    pub(super) fn footer(&self, ui: &mut Ui) {
        egui::Panel::bottom("status")
            .exact_size(38.0)
            .resizable(false)
            .frame(
                egui::Frame::new()
                    .fill(theme::SIDE)
                    .inner_margin(egui::Margin::symmetric(24, 0)),
            )
            .show(ui, |ui| {
                ui.horizontal_centered(|ui| {
                    let ready = self
                        .rows
                        .iter()
                        .filter(|row| row.current().is_some())
                        .count();
                    ui.label(format!("{ready} von {} analysiert", self.rows.len()));
                    if let Some(row) = self.rows.iter().find(|row| row.running.is_some()) {
                        let (label, color) = row.state();
                        theme::status(ui, label, color);
                        if let Some(progress) = row.progress {
                            status::progress(ui, progress);
                        }
                    } else if self.tool_error.is_some() {
                        theme::status(ui, "Werkzeuge prüfen", theme::WARN);
                    }
                });
            });
    }
}
