use super::{Entry, Ui, status, theme};

pub(super) fn show(ui: &mut Ui, row: &Entry) {
    if let Some(path) = &row.output {
        ui.separator();
        theme::status(ui, "Geprüft und freigegeben", theme::ACCENT);
        ui.label(path.display().to_string());
        if let Some(report) = row.report {
            ui.label("Video-PTS und Bilddauer geprüft");
            if report.audio_tracks == 0 {
                ui.label("Quelle ohne Audiospur");
            } else {
                ui.label(format!(
                    "Tonprüfung bestanden · {} Spuren",
                    report.audio_tracks
                ));
            }
            ui.label(format!(
                "Laufzeitänderung · {} ms",
                theme::decimal(report.duration_delta * 1000.0, 3)
            ));
            ui.label(format!(
                "Dateigröße · {} MiB",
                theme::decimal(report.bytes as f64 / 1048576.0, 2)
            ));
        }
        if ui.button("Ergebnisordner öffnen").clicked()
            && let Some(folder) = path.parent()
        {
            status::open_folder(folder);
        }
    }
}
