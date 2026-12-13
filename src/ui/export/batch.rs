use super::{Entry, ExportRequest, ToolCapabilities, Ui, egui, request, theme};
use crate::ui::queue::Pending;

pub(in crate::ui) struct Batch {
    requests: Vec<(String, ExportRequest)>,
    exceptions: Vec<(String, String)>,
    omitted: Vec<String>,
    confirmed: bool,
}

impl Batch {
    pub fn new(rows: &[Entry], caps: Option<&ToolCapabilities>) -> Self {
        let mut batch = Self {
            requests: Vec::new(),
            exceptions: Vec::new(),
            omitted: Vec::new(),
            confirmed: false,
        };
        for row in rows {
            match request(row, caps, false) {
                Ok(request) => {
                    let (_, ready) = row.current().expect("Bewertung geprüft");
                    let tracks: Vec<_> = ready
                        .omitted_tracks()
                        .map(|index| index.to_string())
                        .collect();
                    if !tracks.is_empty() {
                        batch.omitted.push(format!(
                            "{} · Spuren {}",
                            row.name(),
                            tracks.join(", ")
                        ));
                    }
                    batch.requests.push((row.name(), request));
                }
                Err(reason) => batch.exceptions.push((row.name(), reason)),
            }
        }
        batch
    }

    pub fn view(&mut self, ui: &mut Ui) -> Option<bool> {
        ui.label(format!("{} Dateien zum Export bereit", self.requests.len()));
        egui::ScrollArea::vertical()
            .max_height(280.0)
            .show(ui, |ui| {
                for (name, request) in &self.requests {
                    ui.label(format!("{} → {}", name, request.target_directory.display()));
                }
                for (name, reason) in &self.exceptions {
                    ui.label(format!("{name} · {reason}"));
                }
                for warning in &self.omitted {
                    theme::status(ui, warning, theme::WARN);
                }
            });
        if !self.omitted.is_empty() {
            ui.checkbox(&mut self.confirmed, "Diese Spuren auslassen");
        }
        let enabled = !self.requests.is_empty() && (self.omitted.is_empty() || self.confirmed);
        if ui
            .add_enabled_ui(enabled, |ui| theme::button(ui, "Stapel einreihen", true))
            .inner
            .clicked()
        {
            Some(true)
        } else {
            ui.button("Schließen").clicked().then_some(false)
        }
    }

    pub fn enqueue(self, rows: &mut [Entry]) {
        for (_, request) in self.requests {
            if let Some(row) = rows.iter_mut().find(|row| row.id == request.run.id)
                && row.next_run() == request.run
                && row
                    .current()
                    .is_some_and(|(run, _)| run == request.analysis)
                && row.running.is_none()
                && row.pending.is_none()
            {
                row.pending = Some(Pending::Export(request));
            }
        }
    }
}
