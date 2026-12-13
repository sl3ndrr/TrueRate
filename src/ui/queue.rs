mod view;
pub(super) use view::{Action, view};

use std::{
    path::PathBuf,
    sync::Arc,
    time::{Duration, Instant},
};

use eframe::egui;

use crate::{
    domain::diff::Threshold,
    jobs::{
        AnalysisProfile, Event, ExportReport, ExportRequest, JobId, JobRun, Outcome, Progress,
        ReadyAnalysis, Status,
    },
};

use super::{export::Settings, theme};

pub(super) enum Pending {
    Analyze,
    Export(ExportRequest),
}

/// Sichtzustand eines importierten Videos und Schutz seiner Generationsgrenze.
pub struct Entry {
    pub(super) path: PathBuf,
    pub(super) id: JobId,
    pub(super) generation: u64,
    pub(super) ready: Option<(JobRun, Arc<ReadyAnalysis>)>,
    pub(super) valid: bool,
    pub(super) running: Option<JobRun>,
    pub(super) pending: Option<Pending>,
    pub(super) status: Option<Status>,
    pub(super) progress: Option<Progress>,
    pub(super) threshold: u32,
    pub(super) edited: Option<Instant>,
    pub(super) profile: AnalysisProfile,
    pub(super) settings: Settings,
    pub(super) preview: Option<super::export::PreviewResult>,
    pub(super) confirmed: Option<JobRun>,
    pub(super) problem: Option<String>,
    pub(super) warning: Option<String>,
    pub(super) output: Option<PathBuf>,
    pub(super) report: Option<ExportReport>,
    pub(super) cancelled: bool,
    pub(super) cancelling: bool,
    pub(super) exporting: bool,
    pub(super) marked: bool,
}

impl Entry {
    /// Erstellt einen wartenden Eintrag mit der Standardschwelle von 0,75.
    pub fn new(id: JobId, path: PathBuf) -> Self {
        Self {
            path,
            id,
            generation: 0,
            ready: None,
            valid: false,
            running: None,
            pending: None,
            status: None,
            progress: None,
            threshold: 75,
            edited: None,
            profile: AnalysisProfile::Cpu,
            settings: Settings::default(),
            preview: None,
            confirmed: None,
            problem: None,
            warning: None,
            output: None,
            report: None,
            cancelled: false,
            cancelling: false,
            exporting: false,
            marked: false,
        }
    }

    /// Liefert den letzten Jobfehler, bis der nächste Lauf startet.
    pub fn failure(&self) -> Option<&str> {
        self.problem.as_deref()
    }

    /// Die stabile Eintragskennung.
    pub fn id(&self) -> JobId {
        self.id
    }

    /// Markiert den Eintrag für das Übertragen von Exporteinstellungen.
    pub fn set_marked(&mut self, marked: bool) {
        self.marked = marked;
    }

    /// Nächste noch nicht verwendete Jobgeneration.
    pub fn next_run(&self) -> JobRun {
        JobRun {
            id: self.id,
            generation: self.generation + 1,
        }
    }

    /// Merkt einen erfolgreich übergebenen Lauf vor.
    pub fn started(&mut self, run: JobRun, exporting: bool) {
        self.generation = run.generation;
        self.running = Some(run);
        self.status = Some(Status::Waiting);
        self.progress = None;
        self.problem = None;
        self.warning = None;
        self.output = None;
        self.report = None;
        self.cancelled = false;
        self.cancelling = false;
        self.exporting = exporting;
        if !exporting {
            self.valid = false;
        }
    }

    /// Übernimmt nur Ereignisse für den aktiven Lauf dieses Eintrags.
    pub fn event(&mut self, event: Event) {
        let run = match &event {
            Event::Status { run, .. }
            | Event::Finished { run, .. }
            | Event::Warning { run, .. }
            | Event::Report { run, .. } => *run,
            Event::ShutdownComplete => return,
        };
        if self.running != Some(run) {
            return;
        }
        match event {
            Event::Status { status, .. } => {
                self.status = Some(status);
                if status == Status::RestartingOnCpu {
                    self.progress = None;
                }
            }
            Event::Report { report, .. } => self.report = Some(report),
            Event::Warning { message, .. } => self.warning = Some(message),
            Event::Finished { outcome, .. } => {
                self.running = None;
                self.status = None;
                self.progress = None;
                self.cancelling = false;
                match outcome {
                    Outcome::Ready(ready) => {
                        self.ready = Some((run, Arc::from(ready)));
                        self.valid = true;
                    }
                    Outcome::Exported { path } => self.output = Some(path),
                    Outcome::Cancelled => self.cancelled = true,
                    Outcome::Failed(message) => self.problem = Some(message),
                }
            }
            Event::ShutdownComplete => (),
        }
    }

    /// Aktualisiert die inklusive Schwelle in Hundertsteln einer Graustufe.
    /// Der Zeitstempel dient der Entprellung.
    pub fn set_threshold(&mut self, value: u32, now: Instant) {
        if self.threshold != value {
            self.threshold = value;
            self.edited = Some(now);
        }
    }

    pub(super) fn debounce_elapsed(&self, now: Instant) -> bool {
        self.edited.is_some_and(|edited| {
            now.saturating_duration_since(edited) >= Duration::from_millis(150)
        })
    }

    pub(super) fn current(&self) -> Option<(JobRun, &Arc<ReadyAnalysis>)> {
        self.ready
            .as_ref()
            .filter(|(_, ready)| {
                self.valid
                    && ready.threshold == Threshold::from_hundredths(self.threshold)
                    && ready.source.profile == self.profile
            })
            .map(|(run, ready)| (*run, ready))
    }

    /// Gibt den ersten allgemeinen Sperrgrund für einen Export zurück.
    pub fn export_block(&self, tools_ready: bool) -> Option<&'static str> {
        if !tools_ready {
            return Some("FFmpeg und FFprobe müssen bereit sein.");
        }
        if self.running.is_some() || self.pending.is_some() {
            return Some("Ein Auftrag läuft oder wartet.");
        }
        if let Some((_, ready)) = self.current() {
            if ready.metrics.is_none() || !ready.export_allowed() {
                return Some("Quell-PTS oder sichtbares Ende sind nicht ausreichend belegt.");
            }
        } else if self.ready.is_some() {
            return Some("Die aktuelle Schwelle oder das Decode-Profil muss ausgewertet werden.");
        } else {
            return Some("Zuerst das Video analysieren.");
        }
        None
    }

    pub(super) fn applied_threshold(&self) -> u32 {
        self.ready
            .as_ref()
            .map_or(self.threshold, |(_, ready)| ready.threshold.hundredths())
    }

    pub(super) fn name(&self) -> String {
        self.path
            .file_name()
            .unwrap_or(self.path.as_os_str())
            .to_string_lossy()
            .into_owned()
    }

    pub(super) fn state(&self) -> (&'static str, egui::Color32) {
        if self.cancelling {
            ("Bricht ab", theme::WARN)
        } else if let Some(status) = self.status {
            (status.label(), theme::REF)
        } else if self.pending.is_some() {
            ("Eingereiht", theme::REF)
        } else if self.problem.is_some() {
            ("Fehler", theme::ERROR)
        } else if self.cancelled {
            ("Abgebrochen", theme::WARN)
        } else if self.output.is_some() {
            ("Exportiert", theme::ACCENT)
        } else if self.current().is_some() {
            ("Analysiert", theme::ACCENT)
        } else if self.ready.is_some() {
            ("Bewertung ausstehend", theme::WARN)
        } else {
            ("Wartet", theme::MUTED)
        }
    }

    fn movable(&self) -> bool {
        self.running.is_none()
            && self.ready.is_none()
            && !matches!(self.pending, Some(Pending::Export(_)))
    }
}

/// Liefert die markierten Einträge in ihrer Warteschlangenreihenfolge.
pub fn batch_selection(rows: &[Entry]) -> Vec<JobId> {
    rows.iter()
        .filter(|row| row.marked)
        .map(Entry::id)
        .collect()
}

pub(super) fn reorder(rows: &mut [Entry], id: JobId, target: JobId) {
    let source = rows.iter().position(|row| row.id == id && row.movable());
    let target = rows
        .iter()
        .position(|row| row.id == target && row.movable());
    if let (Some(source), Some(target)) = (source, target) {
        // Laufende und ausgewertete Einträge behalten ihren Listenplatz.
        let indices: Vec<_> = (source.min(target)..=source.max(target))
            .filter(|&index| rows[index].movable())
            .collect();
        if source < target {
            for pair in indices.windows(2) {
                rows.swap(pair[0], pair[1]);
            }
        } else {
            for pair in indices.windows(2).rev() {
                rows.swap(pair[0], pair[1]);
            }
        }
    }
}
