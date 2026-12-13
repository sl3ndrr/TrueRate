mod batch;
mod report;
pub(super) use batch::Batch;

use std::path::PathBuf;

use eframe::egui::{self, RichText, Ui};

use crate::{
    domain::{
        cadence::Recommendation,
        plan::{VfrMode, parse_rate},
    },
    jobs::{ExportMode, ExportPreview, ExportRequest, JobRun, preferred_target},
    media::{
        encode::{Container, EncodeOptions, Encoder},
        tools::ToolCapabilities,
    },
};

use super::{queue::Entry, status, theme};

#[derive(Clone)]
pub(super) struct Settings {
    cfr: bool,
    compatible: bool,
    manual: bool,
    rate: String,
    options: EncodeOptions,
    pub target: Option<PathBuf>,
}

impl Default for Settings {
    fn default() -> Self {
        Self {
            cfr: false,
            compatible: true,
            manual: false,
            rate: "30".into(),
            options: EncodeOptions::default(),
            target: None,
        }
    }
}

impl Settings {
    fn mode(&self, ready: &crate::jobs::ReadyAnalysis) -> Result<ExportMode, &'static str> {
        if !self.cfr {
            return Ok(ExportMode::Vfr(if self.compatible {
                VfrMode::PlayerCompatible
            } else {
                VfrMode::Strict
            }));
        }
        let rate = if self.manual {
            parse_rate(&self.rate)
                .map_err(|_| "Gib eine positive Rate ein, etwa 29,97 oder 30000/1001.")?
        } else {
            match ready
                .metrics
                .as_ref()
                .map(|metrics| &metrics.cadence.recommendation)
            {
                Some(Recommendation::Cfr(rate)) => *rate,
                _ => {
                    return Err(
                        "Es gibt keinen eindeutigen Vorschlag. Wähle eine manuelle Rate oder VFR.",
                    );
                }
            }
        };
        Ok(ExportMode::Cfr(rate))
    }
}

pub(super) type PreviewKey = (JobRun, ExportMode);
pub(super) type PreviewResult = (PreviewKey, Result<ExportPreview, String>);

pub(super) fn preview_key(row: &Entry) -> Option<PreviewKey> {
    let (run, ready) = row.current()?;
    if !ready.export_allowed() {
        return None;
    }
    Some((run, row.settings.mode(ready).ok()?))
}

pub(super) fn preview(row: &Entry, key: PreviewKey) -> Option<&Result<ExportPreview, String>> {
    row.preview
        .as_ref()
        .filter(|(result_key, _)| *result_key == key)
        .map(|(_, result)| result)
}

fn requirements(caps: &ToolCapabilities, mode: ExportMode) -> Result<(), String> {
    for (available, name) in [
        (caps.setts, "setts"),
        (caps.fps_mode, "-fps_mode"),
        (
            crate::media::encode::filter_time_base_supported(caps),
            "-enc_time_base filter",
        ),
        (caps.fps || matches!(mode, ExportMode::Vfr(_)), "fps"),
        (caps.fsync || matches!(mode, ExportMode::Cfr(_)), "fsync"),
    ] {
        if !available {
            return Err(format!("Dem FFmpeg-Build fehlt {name}."));
        }
    }
    Ok(())
}

pub(super) fn request(
    row: &Entry,
    caps: Option<&ToolCapabilities>,
    confirm: bool,
) -> Result<ExportRequest, String> {
    if let Some(reason) = row.export_block(caps.is_some()) {
        return Err(reason.into());
    }
    let caps = caps.expect("Werkzeuge geprüft");
    let (analysis, ready) = row.current().expect("Bewertung geprüft");
    let mode = row.settings.mode(ready)?;
    requirements(caps, mode)?;
    if let Some(error) = status::encoder_error(Some(caps), row.settings.options.encoder) {
        return Err(error);
    }
    match preview(row, (analysis, mode)) {
        Some(Ok(_)) => (),
        Some(Err(error)) => return Err(error.clone()),
        None => return Err("Zeitplan wird im Hintergrund geprüft.".into()),
    }
    if confirm && row.confirmed != Some(analysis) && ready.omitted_tracks().next().is_some() {
        return Err("Bestätige die Spuren, die beim Export entfallen.".into());
    }
    let target_directory = row
        .settings
        .target
        .clone()
        .or_else(|| row.path.parent().map(std::path::Path::to_path_buf))
        .ok_or("Bitte wähle einen Zielordner.")?;
    Ok(ExportRequest {
        run: row.next_run(),
        analysis,
        target_directory,
        mode,
        options: row.settings.options,
    })
}

pub(super) enum Action {
    Start,
    Folder,
    Apply,
}

pub(super) fn view(
    ui: &mut Ui,
    row: &mut Entry,
    caps: Option<&ToolCapabilities>,
) -> Option<Action> {
    let mut action = None;
    ui.heading("Export");
    ui.horizontal_wrapped(|ui| {
        ui.selectable_value(&mut row.settings.cfr, false, "VFR · Duplikate entfernen");
        ui.selectable_value(&mut row.settings.cfr, true, "CFR · Feste FPS");
    });
    let settings = &mut row.settings;
    if settings.cfr {
        ui.horizontal(|ui| {
            ui.selectable_value(&mut settings.manual, false, "Automatisch");
            ui.selectable_value(&mut settings.manual, true, "Manuell");
        });
        if settings.manual {
            ui.add(
                egui::TextEdit::singleline(&mut settings.rate)
                    .hint_text("Bilder/s")
                    .desired_width(112.0),
            );
            ui.small("Dezimalzahl oder Bruch in Bildern/s");
        }
    } else {
        ui.horizontal_wrapped(|ui| {
            ui.selectable_value(&mut settings.compatible, false, "Strikt");
            ui.selectable_value(&mut settings.compatible, true, "Player-kompatibel");
        });
    }
    if let Some((_, ready)) = row.current() {
        if let Some(crate::domain::cadence::Recommendation::Alternatives(rates)) = ready
            .metrics
            .as_ref()
            .map(|metrics| &metrics.cadence.recommendation)
            && row.settings.cfr
        {
            ui.label(format!(
                "Mögliche Raten · {}",
                rates
                    .iter()
                    .map(|rate| {
                        let (n, d) = rate.parts();
                        format!("{n}/{d}")
                    })
                    .collect::<Vec<_>>()
                    .join(", ")
            ));
        }
        if let Some(key) = preview_key(row) {
            if let ExportMode::Cfr(rate) = key.1 {
                let (n, d) = rate.parts();
                ui.label(format!(
                    "Zielrate · {} fps",
                    theme::decimal(n as f64 / d as f64, 3)
                ))
                .on_hover_text(format!("{n}/{d} fps"));
            }
            if let Some(Ok(plan)) = preview(row, key) {
                if row.settings.cfr {
                    ui.label(format!(
                        "Prognose Laufzeit · {} ms",
                        theme::decimal(plan.duration_delta * 1000.0, 3)
                    ));
                } else {
                    ui.label(format!("Zusätzliche Haltebilder · {}", plan.hold_frames));
                }
            }
        }
    }
    ui.separator();
    ui.horizontal(|ui| {
        ui.selectable_value(&mut row.settings.options.container, Container::Mp4, "MP4");
        ui.selectable_value(
            &mut row.settings.options.container,
            Container::Matroska,
            "MKV",
        );
    });
    let options = &mut row.settings.options;
    let selected = match options.encoder {
        Encoder::X264 => "CPU · H.264",
        Encoder::X265 => "CPU · HEVC",
        Encoder::H264Nvenc => "NVIDIA · H.264",
        Encoder::HevcNvenc => "NVIDIA · HEVC",
    };
    egui::ComboBox::from_id_salt("encoder")
        .selected_text(selected)
        .show_ui(ui, |ui| {
            for (encoder, label) in [
                (Encoder::X264, "CPU · H.264"),
                (Encoder::X265, "CPU · HEVC"),
                (Encoder::H264Nvenc, "NVIDIA · H.264"),
                (Encoder::HevcNvenc, "NVIDIA · HEVC"),
            ] {
                let error = status::encoder_error(caps, encoder);
                let widget = egui::Button::selectable(options.encoder == encoder, label);
                let response = ui.add_enabled(caps.is_some() && error.is_none(), widget);
                if response.clicked() {
                    options.encoder = encoder;
                }
                if let Some(error) = error {
                    response.on_disabled_hover_text(error);
                }
            }
        });
    let nvenc = matches!(options.encoder, Encoder::H264Nvenc | Encoder::HevcNvenc);
    let minimum = u8::from(nvenc);
    options.quality = options.quality.max(minimum);
    ui.horizontal(|ui| {
        ui.label(if nvenc { "CQ" } else { "CRF" });
        ui.add(egui::DragValue::new(&mut options.quality).range(minimum..=51));
    });
    ui.label(RichText::new("Audio · unverändert (Stream-Copy)").color(theme::MUTED));
    if let Some(folder) = row.settings.target.as_deref().or_else(|| row.path.parent())
        && let Some(path) = preferred_target(&row.path, folder, options.container)
    {
        ui.label(RichText::new("Zielvorschau").strong());
        ui.label(path.file_name().unwrap_or_default().to_string_lossy())
            .on_hover_text(path.display().to_string());
        ui.small("Bei Namenskonflikten wird eine Nummer ergänzt.");
        ui.small(folder.display().to_string());
    }
    if ui.button("Zielordner wählen").clicked() {
        action = Some(Action::Folder);
    }
    if let Some((run, ready)) = row.current() {
        let omitted: Vec<_> = ready
            .omitted_tracks()
            .map(|index| index.to_string())
            .collect();
        if !omitted.is_empty() {
            let mut checked = row.confirmed == Some(run);
            theme::status(
                ui,
                &format!("Entfallende Spuren · {}", omitted.join(", ")),
                theme::WARN,
            );
            if ui
                .checkbox(&mut checked, "Ohne diese Spuren exportieren")
                .changed()
            {
                row.confirmed = checked.then_some(run);
            }
        }
    }
    let request = request(row, caps, true);
    if let Err(reason) = &request {
        ui.label(RichText::new(reason).color(theme::WARN));
    }
    if ui
        .add_enabled_ui(request.is_ok(), |ui| theme::button(ui, "Exportieren", true))
        .inner
        .clicked()
    {
        action = Some(Action::Start);
    }
    if ui
        .button("Auf Auswahl anwenden")
        .on_hover_text("Überträgt die Einstellungen auf markierte Dateien.")
        .clicked()
    {
        action = Some(Action::Apply);
    }
    if row.exporting
        && let Some(error) = &row.problem
    {
        ui.separator();
        theme::status(ui, "Export fehlgeschlagen", theme::ERROR);
        ui.label(error);
        if ui.button("Fehlerdetails kopieren").clicked() {
            ui.ctx().copy_text(error.clone());
        }
    }
    report::show(ui, row);
    action
}
