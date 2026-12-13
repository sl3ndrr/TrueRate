use eframe::egui::{self, RichText, Ui};

use crate::{
    domain::cadence::{ContentRhythm, Recommendation, StreamTiming},
    jobs::{AnalysisProfile, Status},
};

use super::{plots, queue::Entry, status, theme};

pub(super) enum Action {
    Import,
    Analyze,
    Cancel,
}

pub(super) fn empty(ui: &mut Ui) -> Option<Action> {
    let mut action = None;
    theme::section(ui, |ui| {
        ui.vertical_centered(|ui| {
            ui.add_space(40.0);
            let (rect, _) = ui.allocate_exact_size(egui::vec2(60.0, 60.0), egui::Sense::hover());
            let center = rect.center();
            let stroke = egui::Stroke::new(1.75, theme::ACCENT);
            ui.painter()
                .rect_stroke(rect.shrink(5.0), 12, stroke, egui::StrokeKind::Inside);
            ui.painter().line_segment(
                [
                    center - egui::vec2(0.0, 11.0),
                    center + egui::vec2(0.0, 10.0),
                ],
                stroke,
            );
            ui.painter().line(
                vec![
                    center + egui::vec2(-7.0, 3.0),
                    center + egui::vec2(0.0, 10.0),
                    center + egui::vec2(7.0, 3.0),
                ],
                stroke,
            );
            ui.add_space(8.0);
            ui.label(RichText::new("Videos hier ablegen").size(24.0).strong());
            ui.label(
                RichText::new("MP4, MKV, MOV, WebM und weitere Videoformate").color(theme::MUTED),
            );
            if ui
                .button("Dateien auswählen")
                .on_hover_text("Strg+O")
                .clicked()
            {
                action = Some(Action::Import);
            }
            ui.add_space(40.0);
        });
    });
    action
}

pub(super) fn view(ui: &mut Ui, row: &mut Entry, tools: bool, cuda: bool) -> Option<Action> {
    let mut action = None;
    ui.label(RichText::new(row.name()).size(24.0).strong())
        .on_hover_text(row.path.to_string_lossy());
    if let Some((_, ready)) = &row.ready {
        let ready = std::sync::Arc::clone(ready);
        let video = ready
            .media
            .video_streams
            .iter()
            .find(|video| video.info.index == ready.source.stream);
        let mut details = Vec::new();
        if let Some(video) = video {
            if let Some(codec) = &video.info.codec {
                details.push(codec.to_uppercase());
            }
            if let (Some(w), Some(h)) = (video.width, video.height) {
                details.push(format!("{w} × {h}"));
            }
            if let Some(color) = &video.color_space {
                details.push(color.to_uppercase());
            }
        }
        for audio in &ready.media.audio_streams {
            if let Some(codec) = &audio.info.codec {
                details.push(codec.to_uppercase());
            }
        }
        if !details.is_empty() {
            ui.label(RichText::new(details.join(" · ")).color(theme::MUTED));
        }
        let mut state = format!(
            "Angewendete Schwelle · {}",
            theme::decimal(row.applied_threshold() as f64 / 100.0, 2)
        );
        if row.current().is_none() {
            state.push_str(" · Neubewertung ausstehend");
            theme::status(ui, &state, theme::WARN);
        } else {
            ui.small(state);
        }
        let rate = video.and_then(|video| video.avg_frame_rate);
        if let Some(metrics) = &ready.metrics {
            cards(
                ui,
                [
                    (
                        "Effektiv Ø geschätzt",
                        theme::decimal(metrics.effective_fps, 2),
                        "fps",
                        theme::ACCENT,
                    ),
                    (
                        "Stream Ø",
                        rate.map_or("—".into(), |rate| {
                            theme::decimal(plots::rate_value(rate), 2)
                        }),
                        if rate.is_some() { "fps" } else { "" },
                        theme::REF,
                    ),
                    (
                        "Duplikatanteil",
                        theme::decimal(metrics.duplicate_percent, 1),
                        "%",
                        theme::TEXT,
                    ),
                ],
                rate,
            );
            ui.horizontal_wrapped(|ui| {
                theme::status(
                    ui,
                    match metrics.cadence.stream_timing {
                        StreamTiming::Regular => "Stream konstant",
                        StreamTiming::Irregular => "Stream-Zeitabstände variieren",
                        StreamTiming::Unknown => "Stream-Timing unbestimmt",
                    },
                    theme::REF,
                );
                theme::status(
                    ui,
                    match metrics.cadence.content_rhythm {
                        ContentRhythm::Stable => "Bildwechsel gleichmäßig",
                        ContentRhythm::Variable => "Bildwechsel schwanken",
                        ContentRhythm::Ambiguous => "Bildwechsel mit mehreren typischen Raten",
                        ContentRhythm::Unknown => "Inhaltsrhythmus unbestimmt",
                    },
                    theme::REF,
                );
            });
            if metrics.cadence.recommendation == Recommendation::InsufficientActivity {
                theme::status(ui, "Zu wenig Bewegung für eine Empfehlung", theme::WARN);
            }
            theme::section(ui, |ui| plots::charts(ui, row, &ready, rate));
        } else {
            theme::status(
                ui,
                "Für dieses Video fehlt eine auswertbare Zeitspanne",
                theme::WARN,
            );
        }
    }
    theme::section(ui, |ui| threshold(ui, row));
    let running = row.running.is_some() || row.pending.is_some();
    let mut cuda_requested = row.profile == AnalysisProfile::TryCuda;
    if ui
        .add_enabled(
            cuda,
            egui::Checkbox::new(&mut cuda_requested, "CUDA für die Analyse versuchen"),
        )
        .on_disabled_hover_text("FFmpeg führt CUDA nicht als Decode-Methode auf.")
        .changed()
    {
        row.profile = if cuda_requested {
            AnalysisProfile::TryCuda
        } else {
            AnalysisProfile::Cpu
        };
    }
    if !running {
        let retry = row.problem.is_some() || row.cancelled || row.ready.is_some();
        if ui
            .add_enabled_ui(tools, |ui| {
                theme::button(
                    ui,
                    if retry {
                        "Analyse wiederholen"
                    } else {
                        "Analysieren"
                    },
                    true,
                )
            })
            .inner
            .clicked()
        {
            action = Some(Action::Analyze);
        }
    } else {
        let (label, color) = row.state();
        theme::status(ui, label, color);
        if let Some(progress) = row.progress {
            status::progress(ui, progress);
        }
        if ui
            .add_enabled(
                !row.cancelling && row.status != Some(Status::Publishing),
                egui::Button::new("Abbrechen"),
            )
            .clicked()
        {
            action = Some(Action::Cancel);
        }
    }
    if let Some(error) = &row.problem {
        theme::status(
            ui,
            if row.exporting {
                "Export fehlgeschlagen"
            } else {
                "Analyse fehlgeschlagen"
            },
            theme::ERROR,
        );
        ui.label(error);
        if ui.button("Details kopieren").clicked() {
            ui.ctx().copy_text(error.clone());
        }
    }
    if let Some(warning) = &row.warning {
        theme::status(ui, warning, theme::WARN);
    }
    if let Some(path) = &row.output
        && ui.button("Ergebnisordner öffnen").clicked()
        && let Some(folder) = path.parent()
    {
        status::open_folder(folder);
    }
    action
}

fn cards(
    ui: &mut Ui,
    metrics: [(&str, String, &str, egui::Color32); 3],
    rate: Option<crate::domain::time::Rate>,
) {
    let card = |ui: &mut Ui, index, (label, value, unit, color): (_, String, &str, _)| {
        theme::section(ui, |ui| {
            ui.set_min_height(60.0);
            ui.label(RichText::new(label).color(theme::MUTED).size(12.0));
            let mut display = egui::text::LayoutJob::default();
            display.append(
                &value,
                0.0,
                egui::TextFormat {
                    font_id: egui::FontId::monospace(if index == 0 { 32.0 } else { 24.0 }),
                    color,
                    ..Default::default()
                },
            );
            display.append(
                unit,
                6.0,
                egui::TextFormat {
                    font_id: egui::FontId::monospace(14.0),
                    color,
                    ..Default::default()
                },
            );
            let value = ui.add(egui::Label::new(display).truncate());
            if index == 1
                && let Some(rate) = rate
            {
                let (n, d) = rate.parts();
                value.on_hover_text(format!("{n}/{d} fps"));
            }
        });
    };
    if ui.available_width() >= 560.0 {
        ui.scope(|ui| {
            ui.spacing_mut().item_spacing.x = 16.0;
            ui.columns(3, |columns| {
                for (index, (column, metric)) in columns.iter_mut().zip(metrics).enumerate() {
                    card(column, index, metric);
                }
            });
        });
    } else {
        for (index, metric) in metrics.into_iter().enumerate() {
            card(ui, index, metric);
        }
    }
}

fn threshold(ui: &mut Ui, row: &mut Entry) {
    ui.heading("Duplikatschwelle");
    let mut current = row.threshold;
    ui.horizontal_wrapped(|ui| {
        egui::ComboBox::from_id_salt("preset")
            .selected_text(match current {
                25 => "Fein",
                75 => "Standard",
                150 => "Aggressiv",
                _ => "Individuell",
            })
            .show_ui(ui, |ui| {
                ui.selectable_value(&mut current, 25, "Fein · 0,25");
                ui.selectable_value(&mut current, 75, "Standard · 0,75");
                ui.selectable_value(&mut current, 150, "Aggressiv · 1,50");
            });
        let mut value = current as f64 / 100.0;
        ui.add(
            egui::Slider::new(&mut value, 0.0..=5.0)
                .clamping(egui::SliderClamping::Edits)
                .step_by(0.01)
                .show_value(false)
                .trailing_fill(true),
        );
        ui.add(
            egui::DragValue::new(&mut value)
                .range(0.0..=255.0)
                .speed(0.01)
                .fixed_decimals(2)
                .custom_formatter(|value, _| theme::decimal(value, 2))
                .custom_parser(|s| s.replace(',', ".").parse().ok()),
        );
        current = (value * 100.0).round() as u32;
    });
    row.set_threshold(current, std::time::Instant::now());
    ui.small("Bei einer höheren Schwelle können kleine Bewegungen als Duplikate gelten.");
}
