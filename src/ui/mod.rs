//! Deutsche Desktop-Oberfläche für lokale Analyse und geprüften Export.

mod analysis;
mod export;
mod layout;
mod plots;
/// Warteschlangenmodell und Generationsprüfung für die Desktop-Oberfläche.
pub mod queue;
mod runtime;
mod status;
mod theme;

use std::{
    collections::HashSet,
    path::PathBuf,
    sync::{Arc, atomic::AtomicBool},
};

use eframe::egui::{self, RichText, Ui};

use crate::{
    jobs::{JobId, JobQueue},
    media::tools::ToolCapabilities,
};

use self::{
    queue::{Entry, Pending},
    status::{Background, ImportList, ToolResult},
};

/// Hauptfenster mit lokaler Warteschlange und nicht blockierender Jobanbindung.
#[derive(Default)]
pub struct TrueRateApp {
    rows: Vec<Entry>,
    seen: HashSet<PathBuf>,
    notices: Vec<String>,
    selected: Option<JobId>,
    jobs: Option<JobQueue>,
    caps: Option<ToolCapabilities>,
    tool_check: Option<Background<ToolResult>>,
    tool_error: Option<String>,
    tool_folder: Option<PathBuf>,
    dialog: Option<rfd::FileDialog>,
    file_picker: Option<Background<ImportList>>,
    drop_import: Option<Background<ImportList>>,
    drop_backlog: Vec<PathBuf>,
    folder_picker: Option<(Option<JobId>, Background<Option<PathBuf>>)>,
    preview_task: Option<(JobId, Background<export::PreviewResult>)>,
    batch: Option<export::Batch>,
    queue_view: bool,
    export_drawer: bool,
    show_settings: bool,
    closing: bool,
    close_ready: bool,
    shutdown_sent: bool,
    stop: Arc<AtomicBool>,
}

impl TrueRateApp {
    /// Konfiguriert das Fenster und startet die asynchrone Medienwerkzeugprüfung.
    /// Bei fehlender Schrift werden die mitgelieferten Schriften verwendet.
    pub fn new(ctx: &egui::Context, font: Option<Vec<u8>>) -> Self {
        theme::configure(ctx, font);
        let mut app = Self::default();
        app.tools();
        app
    }

    fn queue(&mut self, ui: &mut Ui, full: bool) {
        match queue::view(
            ui,
            &mut self.rows,
            &mut self.selected,
            self.caps.is_some(),
            &self.notices,
            full,
        ) {
            Some(queue::Action::Import) => self.imports(None),
            Some(queue::Action::AnalyzeAll) => {
                for row in &mut self.rows {
                    if row.running.is_none() && row.pending.is_none() && row.ready.is_none() {
                        row.pending = Some(Pending::Analyze);
                    }
                }
            }
            Some(queue::Action::Batch) => {
                self.batch = Some(export::Batch::new(&self.rows, self.caps.as_ref()))
            }
            Some(queue::Action::Selected) if full => self.queue_view = false,
            _ => (),
        }
    }

    fn analysis(&mut self, ui: &mut Ui) {
        let index = self
            .selected
            .and_then(|id| self.rows.iter().position(|row| row.id == id));
        let action = if let Some(index) = index {
            let ready = self.caps.is_some();
            let cuda = status::cuda_available(self.caps.as_ref());
            analysis::view(ui, &mut self.rows[index], ready, cuda)
        } else {
            analysis::empty(ui)
        };
        match (action, index) {
            (Some(analysis::Action::Import), _) => self.imports(None),
            (Some(analysis::Action::Analyze), Some(index)) => {
                self.rows[index].pending = Some(Pending::Analyze)
            }
            (Some(analysis::Action::Cancel), Some(index)) => self.cancel(self.rows[index].id),
            _ => (),
        }
    }

    fn export(&mut self, ui: &mut Ui) {
        let Some(index) = self
            .selected
            .and_then(|id| self.rows.iter().position(|row| row.id == id))
        else {
            ui.heading("Export");
            ui.label("Die Exporteinstellungen erscheinen nach der Dateiauswahl.");
            return;
        };
        let row = &mut self.rows[index];
        match export::view(ui, row, self.caps.as_ref()) {
            Some(export::Action::Start) => {
                if let Ok(request) = export::request(row, self.caps.as_ref(), true) {
                    row.pending = Some(Pending::Export(request));
                }
            }
            Some(export::Action::Folder)
                if self.folder_picker.is_none() && self.file_picker.is_none() =>
            {
                let dialog = self.dialog.clone().unwrap_or_default();
                self.folder_picker =
                    Some((Some(row.id), status::folder(dialog, "Zielordner auswählen")));
            }
            Some(export::Action::Apply) => {
                let settings = row.settings.clone();
                let ids = queue::batch_selection(&self.rows);
                for row in &mut self.rows {
                    if ids.contains(&row.id) {
                        row.settings = settings.clone();
                    }
                }
            }
            _ => (),
        }
    }

    fn tool_controls(&mut self, ui: &mut Ui) {
        status::tool_details(
            ui,
            self.caps.as_ref(),
            self.tool_error.as_deref(),
            self.tool_check.is_some(),
        );
        let enabled = self.tool_check.is_none()
            && !self
                .rows
                .iter()
                .any(|row| row.running.is_some() || row.pending.is_some());
        ui.horizontal_wrapped(|ui| {
            if ui
                .add_enabled(
                    enabled && self.folder_picker.is_none() && self.file_picker.is_none(),
                    egui::Button::new("Ordner wählen"),
                )
                .clicked()
            {
                self.folder_picker = Some((
                    None,
                    status::folder(
                        self.dialog.clone().unwrap_or_default(),
                        "Ordner mit ffmpeg.exe und ffprobe.exe",
                    ),
                ));
            }
            if ui
                .add_enabled(enabled, egui::Button::new("Erneut prüfen"))
                .clicked()
            {
                self.tools();
            }
        });
        if let Some(folder) = &self.tool_folder {
            ui.small(folder.display().to_string());
        }
        if !enabled && self.tool_check.is_none() {
            ui.small("Werkzeugwechsel ist nach den laufenden Aufträgen möglich.");
        }
    }

    fn overlays(&mut self, ctx: &egui::Context, use_drawer: bool, width: f32, height: f32) {
        if self.show_settings {
            let mut open = true;
            egui::Window::new("Medienwerkzeuge")
                .open(&mut open)
                .max_width((width - 48.0).min(560.0))
                .show(ctx, |ui| self.tool_controls(ui));
            self.show_settings = open;
        }
        if use_drawer && self.export_drawer && self.selected.is_some() {
            let mut open = true;
            let drawer_height = (height - 110.0).max(120.0);
            egui::Window::new("Exporteinstellungen")
                .id(egui::Id::unique("exports"))
                .anchor(egui::Align2::RIGHT_TOP, [-8.0, 64.0])
                .default_width(316.0)
                .max_width((width - 32.0).min(372.0))
                .default_height(drawer_height)
                .max_height(drawer_height)
                .collapsible(false)
                .resizable(false)
                .vscroll(true)
                .open(&mut open)
                .show(ctx, |ui| self.export(ui));
            self.export_drawer = open;
        }
        if let Some(batch) = &mut self.batch {
            let result = egui::Modal::new(egui::Id::unique("stapelexport")).show(ctx, |ui| {
                ui.set_max_width((width - 48.0).min(620.0));
                ui.heading("Stapelexport prüfen");
                batch.view(ui)
            });
            if result.inner == Some(true) {
                if let Some(batch) = self.batch.take() {
                    batch.enqueue(&mut self.rows);
                }
            } else if result.inner == Some(false) || result.should_close() {
                self.batch = None;
            }
        }
        if ctx.input(|input| !input.raw.hovered_files.is_empty()) {
            let rect = ctx.content_rect().shrink(4.0);
            let painter = ctx.layer_painter(egui::LayerId::new(
                egui::Order::Foreground,
                egui::Id::unique("dateiablage"),
            ));
            painter.rect_stroke(
                rect,
                12,
                egui::Stroke::new(3.0, theme::ACCENT),
                egui::StrokeKind::Inside,
            );
        }
    }
}

impl eframe::App for TrueRateApp {
    fn logic(&mut self, ctx: &egui::Context, frame: &mut eframe::Frame) {
        self.dialog
            .get_or_insert_with(|| rfd::FileDialog::new().set_parent(frame));
        self.tick(ctx);
    }

    fn ui(&mut self, ui: &mut Ui, _: &mut eframe::Frame) {
        let ctx = ui.ctx().clone();
        let size = ui.available_size();
        let use_drawer = size.x < 1180.0;
        let separate_queue = size.x < 900.0;
        if self.closing {
            egui::CentralPanel::no_frame().show(ui, |ui| {
                ui.centered_and_justified(|ui| {
                    theme::status(ui, "Aufträge werden beendet …", theme::REF)
                });
            });
            return;
        }
        self.header(ui, separate_queue, use_drawer);
        self.footer(ui);
        let side = egui::Frame::new()
            .fill(theme::SIDE)
            .inner_margin(egui::Margin::symmetric(24, 16));
        if !separate_queue {
            egui::Panel::left("warteschlange")
                .exact_size(272.0)
                .resizable(false)
                .frame(side)
                .show(ui, |ui| self.queue(ui, false));
        }
        if !use_drawer {
            egui::Panel::right("export")
                .exact_size(316.0)
                .resizable(false)
                .frame(
                    egui::Frame::new()
                        .fill(theme::SIDE)
                        .inner_margin(egui::Margin::symmetric(16, 16)),
                )
                .show(ui, |ui| {
                    egui::ScrollArea::vertical()
                        .auto_shrink([false, false])
                        .show(ui, |ui| self.export(ui));
                });
        }
        egui::CentralPanel::default()
            .frame(
                egui::Frame::new()
                    .fill(theme::BG)
                    .inner_margin(egui::Margin::symmetric(24, 16)),
            )
            .show(ui, |ui| {
                if separate_queue && self.queue_view {
                    self.queue(ui, true);
                } else {
                    egui::ScrollArea::vertical()
                        .id_salt("analyse")
                        .auto_shrink([false, false])
                        .show(ui, |ui| {
                            if self.tool_error.is_some() {
                                theme::section(ui, |ui| self.tool_controls(ui));
                                ui.add_space(16.0);
                            }
                            if separate_queue && !self.notices.is_empty() {
                                ui.label(
                                    RichText::new(self.notices.last().unwrap()).color(theme::WARN),
                                );
                            }
                            self.analysis(ui);
                        });
                }
            });
        self.overlays(&ctx, use_drawer, size.x, size.y);
    }
}
