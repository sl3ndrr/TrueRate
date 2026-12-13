use super::{Entry, JobId, reorder, theme};
use crate::ui::status;
use eframe::egui::{self, RichText, Ui};

pub(in crate::ui) enum Action {
    Selected,
    Import,
    AnalyzeAll,
    Batch,
}

pub(in crate::ui) fn view(
    ui: &mut Ui,
    rows: &mut [Entry],
    selected: &mut Option<JobId>,
    tools_ready: bool,
    imports: &[String],
    full: bool,
) -> Option<Action> {
    let mut action = None;
    ui.heading(format!("Warteschlange · {}", rows.len()));
    ui.add_space(8.0);
    if theme::button(ui, "+ Dateien hinzufügen", false).clicked() {
        action = Some(Action::Import);
    }
    ui.add_space(16.0);
    let list_height = (ui.available_height() - 112.0).max(64.0);
    egui::ScrollArea::vertical()
        .id_salt(if full { "queue-full" } else { "queue-side" })
        .max_height(list_height)
        .auto_shrink([false, false])
        .show(ui, |ui| {
            let mut movement = None;
            let movable: Vec<_> = rows
                .iter()
                .filter(|row| row.movable())
                .map(Entry::id)
                .collect();
            for row in rows.iter_mut() {
                ui.push_id(row.id.0, |ui| {
                    let active = *selected == Some(row.id);
                    let mut frame = theme::card();
                    if active {
                        frame.fill = theme::RAISED;
                        frame.stroke = egui::Stroke::new(1.0, theme::REF);
                    }
                    frame.inner_margin = egui::Margin::same(8);
                    let drop = ui.dnd_drop_zone::<JobId, _>(frame, |ui| {
                        ui.horizontal(|ui| {
                            ui.checkbox(&mut row.marked, "")
                                .on_hover_text("Für Einstellungen markieren");
                            let mut label = egui::Button::selectable(active, row.name())
                                .wrap_mode(egui::TextWrapMode::Truncate);
                            if row.movable() {
                                label = label.sense(egui::Sense::click_and_drag());
                            }
                            let response = ui
                                .add_sized([ui.available_width(), 36.0], label)
                                .on_hover_text(row.path.to_string_lossy());
                            if response.clicked() {
                                response.request_focus();
                                *selected = Some(row.id);
                                action = Some(Action::Selected);
                            }
                            if row.movable() {
                                response.dnd_set_drag_payload(row.id);
                                if response.has_focus() {
                                    let delta = ui.input_mut(|input| {
                                        if input
                                            .consume_key(egui::Modifiers::ALT, egui::Key::ArrowUp)
                                        {
                                            -1
                                        } else if input
                                            .consume_key(egui::Modifiers::ALT, egui::Key::ArrowDown)
                                        {
                                            1
                                        } else {
                                            0
                                        }
                                    });
                                    if delta != 0
                                        && let Some(index) =
                                            movable.iter().position(|id| *id == row.id)
                                        && let Some(target) =
                                            movable.get((index as isize + delta) as usize)
                                    {
                                        movement = Some((row.id, *target));
                                    }
                                }
                            }
                        });
                        let (label, color) = row.state();
                        theme::status(ui, label, color);
                        if let Some(progress) = row.progress {
                            status::progress(ui, progress);
                        }
                        if let Some(message) = &row.problem {
                            ui.label(RichText::new(message).size(12.0).color(theme::ERROR));
                        }
                    });
                    if let Some(source) = drop.1 {
                        movement = Some((*source, row.id));
                    }
                    ui.add_space(8.0);
                });
            }
            if let Some((source, target)) = movement {
                reorder(rows, source, target);
            }
            for message in imports {
                ui.label(RichText::new(message).color(theme::WARN));
            }
            if rows.is_empty() && imports.is_empty() {
                ui.label(RichText::new("Noch keine Dateien").color(theme::MUTED));
            }
        });
    let enabled = tools_ready
        && rows
            .iter()
            .any(|row| row.ready.is_none() && row.running.is_none() && row.pending.is_none());
    if ui
        .add_enabled_ui(enabled, |ui| theme::button(ui, "Alle analysieren", true))
        .inner
        .clicked()
    {
        action = Some(Action::AnalyzeAll);
    }
    if ui
        .add_enabled_ui(!rows.is_empty(), |ui| {
            theme::button(ui, "Alle bereiten exportieren", false)
        })
        .inner
        .clicked()
    {
        action = Some(Action::Batch);
    }
    action
}
