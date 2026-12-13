use std::{
    path::{Path, PathBuf},
    sync::{
        Arc,
        atomic::AtomicBool,
        mpsc::{self, Receiver, TryRecvError},
    },
    thread,
    time::Duration,
};

use eframe::egui::{self, Ui};

use crate::{
    jobs::{JobQueue, Progress},
    media::{
        encode::Encoder,
        tools::{self, ToolCapabilities, ToolPaths},
    },
};

use super::theme;

pub(super) const VIDEO_EXTENSIONS: &[&str] = &[
    "mp4", "mkv", "mov", "webm", "avi", "m4v", "ts", "mts", "m2ts", "mpg", "mpeg", "wmv", "flv",
];

pub(super) enum Poll<T> {
    Pending,
    Done(T),
    Lost,
}

pub(super) struct Background<T>(Receiver<T>);

impl<T: Send + 'static> Background<T> {
    pub fn spawn(work: impl FnOnce() -> T + Send + 'static) -> Self {
        let (send, receive) = mpsc::channel();
        let _ = thread::Builder::new()
            .name("truerate-desktop".into())
            .spawn(move || {
                let _ = send.send(work());
            });
        Self(receive)
    }

    pub fn poll(&self) -> Poll<T> {
        match self.0.try_recv() {
            Ok(value) => Poll::Done(value),
            Err(TryRecvError::Empty) => Poll::Pending,
            Err(TryRecvError::Disconnected) => Poll::Lost,
        }
    }
}

pub(super) type ToolResult = Result<(JobQueue, ToolCapabilities), String>;
pub(super) type ImportList = Vec<Result<PathBuf, String>>;

pub(super) fn inspect(
    folder: Option<PathBuf>,
    cancelled: Arc<AtomicBool>,
) -> Background<ToolResult> {
    Background::spawn(move || {
        let paths = ToolPaths::discover(folder.as_deref()).map_err(|error| error.to_string())?;
        let names = [
            Encoder::X264,
            Encoder::X265,
            Encoder::H264Nvenc,
            Encoder::HevcNvenc,
        ]
        .map(Encoder::name);
        let caps = tools::inspect(&paths, &names, Duration::from_secs(8), &cancelled)
            .map_err(|error| error.to_string())?;
        let queue = JobQueue::start(paths, std::env::temp_dir(), Duration::from_secs(3600))
            .map_err(|error| format!("Warteschlange konnte nicht starten. {error}"))?;
        Ok((queue, caps))
    })
}

pub(super) fn encoder_error(caps: Option<&ToolCapabilities>, encoder: Encoder) -> Option<String> {
    let capability = caps?
        .encoders
        .iter()
        .find(|entry| entry.name == encoder.name());
    match capability {
        Some(entry) if entry.listed && entry.help.is_ok() && entry.test.is_ok() => None,
        Some(entry) => Some(match &entry.test {
            Err(error) => format!("{} · {error}", entry.name),
            Ok(()) => format!("{} konnte nicht geprüft werden.", entry.name),
        }),
        None => Some(format!("{} fehlt.", encoder.name())),
    }
}

pub(super) fn cuda_available(caps: Option<&ToolCapabilities>) -> bool {
    caps.is_some_and(|caps| caps.hwaccels.iter().any(|name| name == "cuda"))
}

pub(super) fn import(
    paths: impl FnOnce() -> Vec<PathBuf> + Send + 'static,
) -> Background<ImportList> {
    Background::spawn(move || {
        paths()
            .into_iter()
            .map(|path| {
                let usable = path
                    .extension()
                    .and_then(|ext| ext.to_str())
                    .is_some_and(|ext| {
                        VIDEO_EXTENSIONS
                            .iter()
                            .any(|allowed| ext.eq_ignore_ascii_case(allowed))
                    });
                if !usable {
                    return Err(format!(
                        "{} · Dateiformat nicht unterstützt",
                        path.display()
                    ));
                }
                let resolved = path
                    .canonicalize()
                    .map_err(|error| format!("{} · {error}", path.display()))?;
                if !resolved.is_file() {
                    return Err(format!("{} · Keine reguläre Datei", path.display()));
                }
                Ok(resolved)
            })
            .collect()
    })
}

pub(super) fn folder(dialog: rfd::FileDialog, title: &'static str) -> Background<Option<PathBuf>> {
    Background::spawn(move || dialog.set_title(title).pick_folder())
}

pub(super) fn open_folder(path: &Path) {
    let path = path.to_owned();
    let _ = thread::Builder::new().spawn(move || {
        let _ = std::process::Command::new("explorer.exe")
            .arg(path)
            .status();
    });
}

pub(super) fn progress(ui: &mut Ui, progress: Progress) {
    if let Some(fraction) = progress.fraction() {
        ui.add(
            egui::ProgressBar::new(fraction as f32)
                .fill(theme::ACCENT)
                .text(format!("{} %", theme::decimal(fraction * 100.0, 0))),
        );
    } else {
        ui.label(format!("{} Bilder verarbeitet", progress.frames));
    }
}

pub(super) fn tool_details(
    ui: &mut Ui,
    caps: Option<&ToolCapabilities>,
    error: Option<&str>,
    checking: bool,
) {
    if checking {
        theme::status(ui, "Prüft Medienwerkzeuge", theme::REF);
    } else if let Some(error) = error {
        theme::status(
            ui,
            "Medienwerkzeuge fehlen oder sind fehlerhaft",
            theme::ERROR,
        );
        ui.label("Wähle den Ordner mit ffmpeg.exe und ffprobe.exe.");
        ui.label(error);
        if ui.button("Details kopieren").clicked() {
            ui.ctx().copy_text(error.to_owned());
        }
    } else if let Some(caps) = caps {
        theme::status(ui, "FFmpeg und FFprobe bereit", theme::ACCENT);
        let detail = format!(
            "{}\n{}",
            caps.ffmpeg_version.lines().next().unwrap_or("FFmpeg"),
            caps.ffprobe_version.lines().next().unwrap_or("FFprobe")
        );
        ui.label(&detail);
        if ui.button("Details kopieren").clicked() {
            let mut details = detail;
            for encoder in [
                Encoder::X264,
                Encoder::X265,
                Encoder::H264Nvenc,
                Encoder::HevcNvenc,
            ] {
                if let Some(error) = encoder_error(Some(caps), encoder) {
                    details.push('\n');
                    details.push_str(&error);
                }
            }
            ui.ctx().copy_text(details);
        }
    }
}

impl super::TrueRateApp {
    pub(super) fn tools(&mut self) {
        if self.tool_check.is_some()
            || self.closing
            || self
                .rows
                .iter()
                .any(|row| row.running.is_some() || row.pending.is_some())
        {
            return;
        }
        // Der bisherige Jobcache gehört zum alten Werkzeugpaar.
        self.jobs = None;
        self.caps = None;
        for row in &mut self.rows {
            row.ready = None;
            row.valid = false;
            row.preview = None;
            row.confirmed = None;
            row.edited = None;
        }
        self.tool_check = Some(inspect(self.tool_folder.clone(), Arc::clone(&self.stop)));
        self.tool_error = None;
    }

    pub(super) fn imports(&mut self, paths: Option<Vec<std::path::PathBuf>>) {
        if let Some(paths) = paths {
            self.drop_backlog.extend(paths);
        } else if self.file_picker.is_none() && self.folder_picker.is_none() {
            let dialog = self.dialog.clone().unwrap_or_default();
            self.file_picker = Some(import(move || {
                dialog
                    .set_title("Videos auswählen")
                    .add_filter("Videodateien", VIDEO_EXTENSIONS)
                    .pick_files()
                    .unwrap_or_default()
            }));
        }
    }
}
