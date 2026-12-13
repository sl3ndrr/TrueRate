//! Befehle und Ereignisse an der Grenze zwischen Oberfläche und Jobsteuerung.

use std::{path::PathBuf, sync::Arc, time::SystemTime};

use crate::domain::{
    cadence::CadenceAssessment,
    diff::Threshold,
    media::MediaInfo,
    plan::VfrMode,
    stats::{Dominant, SecondWindow},
    time::{Rate, Stamp, VideoSpan},
};

/// Stabile Kennung eines Listeneintrags.
#[derive(Clone, Copy, Debug, Eq, Hash, PartialEq)]
pub struct JobId(pub u64);

/// Lauf eines Eintrags. Die Generation steigt bei jedem angenommenen neuen Lauf.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct JobRun {
    /// Kennung des Eintrags.
    pub id: JobId,
    /// Monoton steigende Generation innerhalb dieses Eintrags.
    pub generation: u64,
}

/// Profil für die Gray8-Analyse mit 320 × 180 Pixeln und Area-Skalierung.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub enum AnalysisProfile {
    /// CPU-Decode als Referenz.
    #[default]
    Cpu,
    /// CUDA ausprobieren und nur bei einem Hardwarefehler auf CPU wechseln.
    TryCuda,
}

/// Identität einer Messreihe, unabhängig vom gewählten Schwellwert.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct SourceKey {
    /// Kanonischer, absoluter Quellpfad.
    pub path: PathBuf,
    /// Dateigröße in Bytes.
    pub size: u64,
    /// Letzte Dateimodifikation laut Dateisystem.
    pub modified: SystemTime,
    /// Globaler Videoindex.
    pub stream: u32,
    /// Profil des angeforderten Analyselaufs.
    pub profile: AnalysisProfile,
}

/// Konfiguration eines einzelnen Analyselaufs.
#[derive(Debug)]
pub struct AnalysisRequest {
    /// Eintrag und Generation.
    pub run: JobRun,
    /// Pfad zur Quelldatei.
    pub input: PathBuf,
    /// Globaler Videoindex. Bei fehlender Auswahl wird die primäre Spur verwendet.
    pub stream: Option<u32>,
    /// Decode-Profil.
    pub profile: AnalysisProfile,
    /// Inklusive Schwelle zur Duplikaterkennung.
    pub threshold: Threshold,
}

use crate::media::encode::EncodeOptions;

/// Modus für einen Export der zuletzt bestätigten Analyse.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum ExportMode {
    /// Hält die bestätigten Inhaltsbilder an ihren Original-PTS.
    Vfr(VfrMode),
    /// Sampelt alle Quellbilder auf der exakten Rate in Bildern pro Sekunde.
    Cfr(Rate),
}

/// Eingefrorene Ausgabeeinstellungen und Generation für einen Export.
#[derive(Debug)]
pub struct ExportRequest {
    /// Neuer Lauf mit derselben Eintragskennung und höherer Generation.
    pub run: JobRun,
    /// Abgeschlossene Analyse oder Neubewertung, die den Export belegt.
    pub analysis: JobRun,
    /// Bereits existierender Zielordner für Arbeitsverzeichnis und Freigabe.
    pub target_directory: PathBuf,
    /// Zeitprofil der Ausgabe.
    pub mode: ExportMode,
    /// Encoder, Qualität und Container.
    pub options: EncodeOptions,
}

/// Nicht blockierend an die FIFO-Steuerung übermittelte Befehle.
#[derive(Debug)]
pub enum Request {
    /// Hängt einen Stapel unabhängiger Analyseläufe in Eingabereihenfolge an.
    Analyze(Vec<AnalysisRequest>),
    /// Bewertet die Messreihe desselben Eintrags in einer neuen Generation.
    /// Ein zuvor eingereihter Decode liefert die Messreihe, sobald er fertig ist.
    Recompute {
        /// Eintrag und neue Generation.
        run: JobRun,
        /// Neue inklusive Schwelle zur Duplikaterkennung.
        threshold: Threshold,
    },
    /// Reiht den Export einer aktuellen, abgeschlossenen Bewertung ein.
    Export(ExportRequest),
    /// Bricht genau den angegebenen Lauf ab, falls er noch abbrechbar ist.
    Cancel(JobRun),
    /// Bricht alle wartenden und den aktiven abbrechbaren Lauf ab.
    CancelAll,
    /// Bricht laufende Arbeit ab, räumt den Arbeitsbestand auf und beendet die Steuerung.
    Shutdown,
}

/// Zwischenzustand eines Joblaufs.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Status {
    /// Wartet in der FIFO.
    Waiting,
    /// Prüft Quelle und Metadaten.
    CheckingSource,
    /// Dekodiert und misst die Videoframes.
    Analyzing,
    /// Der Hardwarepfad ist beendet. Die CPU-Analyse beginnt neu.
    RestartingOnCpu,
    /// Bewertet bereits vorhandene Messwerte.
    Recomputing,
    /// Kodiert die temporäre Ausgabe.
    Encoding,
    /// Prüft Ausgabe, Bild- und Audiozeitachse.
    VerifyingOutput,
    /// Legt den endgültigen Dateinamen an. Der Lauf ist nicht mehr abbrechbar.
    Publishing,
}

impl Status {
    /// Deutsche Kurzbezeichnung des Zustands.
    pub fn label(self) -> &'static str {
        match self {
            Self::Waiting => "Wartet",
            Self::CheckingSource => "Prüft Quelle",
            Self::Analyzing => "Analysiert",
            Self::RestartingOnCpu => "Analysiert erneut auf der CPU",
            Self::Recomputing => "Bewertet neu",
            Self::Encoding => "Kodiert",
            Self::VerifyingOutput => "Prüft Ausgabe",
            Self::Publishing => "Freigabe",
        }
    }
}

/// Verlustbehafteter Zwischenstand der Dekodierung oder Kodierung.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Progress {
    /// Lauf, zu dem der Zähler gehört.
    pub run: JobRun,
    /// Anzahl vollständiger analysierter Frames im gegenwärtigen Decode-Versuch.
    pub frames: usize,
    /// Verwendbare Frameanzahl laut Quelle, solange sie zum Zwischenstand passt.
    pub total_frames: Option<u64>,
    /// Der Zähler gehört zum CUDA-Versuch.
    pub from_cuda: bool,
    /// FFmpeg-Fortschritt in Tausendsteln beim Export. 999 ist der höchste Zwischenstand.
    pub encode_permille: Option<u16>,
}

impl Progress {
    /// Liefert einen Fortschrittsanteil unter 1,0 oder einen unbestimmten Stand.
    /// Die Freigabe des Ergebnisses wird durch das Endereignis signalisiert.
    pub fn fraction(self) -> Option<f64> {
        if let Some(value) = self.encode_permille {
            return Some(f64::from(value.min(999)) / 1000.0);
        }
        self.total_frames
            .filter(|&total| total > 0 && (self.frames as u128) < u128::from(total))
            .map(|total| (self.frames as f64 / total as f64).min(0.999))
    }
}

/// Ausgewertete Analyse mit den Belegen für einen möglichen späteren Export.
#[derive(Debug)]
pub struct ReadyAnalysis {
    /// Identität der Messreihe.
    pub source: SourceKey,
    /// Originale Spurmetadaten einschließlich der Audiozeitwerte.
    pub media: Arc<MediaInfo>,
    /// Ausgewertete inklusive Duplikatschwelle.
    pub threshold: Threshold,
    /// Zahl aller dekodierten Frames.
    pub frames: usize,
    /// Unveränderte Quellmesswerte und vorbereitete Diagrammdaten.
    pub measurements: super::Measurements,
    /// Die Quell-PTS sind durch Eingangs- oder Paket-PTS bestätigt.
    pub pts_verified: bool,
    /// Gesichertes exklusives Ende in Quellticks.
    pub verified_end: Option<Stamp>,
    /// Vorschaukennzahlen. Die Spanne kann ein geschätztes Ende enthalten.
    pub metrics: Option<Metrics>,
}

impl ReadyAnalysis {
    /// Gibt an, ob Quell-PTS und sichtbares Ende einen präzisen Export erlauben.
    pub fn export_allowed(&self) -> bool {
        self.pts_verified && self.verified_end.is_some()
    }
}

/// Zeitbasierte Kennzahlen und ausgewählte Quellzeitpunkte für die Vorschau.
#[derive(Debug)]
pub struct Metrics {
    /// Sichtbare Spanne mit inklusivem Start und exklusivem Ende.
    pub span: VideoSpan,
    /// Sichtbare Dauer in Sekunden.
    pub duration_seconds: f64,
    /// Unveränderte PTS der ausgewählten Frames in Quellticks.
    pub selected: Vec<Stamp>,
    /// Effektive Bildrate in Frames pro Sekunde.
    pub effective_fps: f64,
    /// Duplikatanteil in Prozent.
    pub duplicate_percent: f64,
    /// Fenster in Sekunden ab dem Frame-Start.
    pub windows: Vec<SecondWindow>,
    /// Kleinste Zahl ausgewählter Frames in einem vollen Sekundenfenster.
    pub min_fps: Option<usize>,
    /// Größte Zahl ausgewählter Frames in einem vollen Sekundenfenster.
    pub max_fps: Option<usize>,
    /// Modus der aktiven vollen Sekundenfenster.
    pub dominant: Dominant,
    /// Beurteilung des Zeitrasters, Inhaltsrhythmus und CFR-Vorschlag.
    pub cadence: CadenceAssessment,
}

/// Genau ein Endzustand pro angenommenem Lauf.
#[derive(Debug)]
pub enum Outcome {
    /// Analyse abgeschlossen. Die Zeitbelege bestimmen die Exportfreigabe.
    Ready(Box<ReadyAnalysis>),
    /// Geprüfte Ausgabe wurde freigegeben. Das signalisiert 100 % Exportfortschritt.
    Exported {
        /// Endgültiger Pfad auf dem gewählten Zielvolume.
        path: PathBuf,
    },
    /// Abbruch abgeschlossen.
    Cancelled,
    /// Lauf fehlgeschlagen. Enthält eine Meldung für die Oberfläche.
    Failed(String),
}

/// Prüfbericht einer freigegebenen Ausgabe. Die PTS- und Tonprüfung ist bestanden.
#[derive(Clone, Copy, Debug)]
pub struct ExportReport {
    /// Anzahl unverändert kopierter und geprüfter Audiospuren.
    pub audio_tracks: usize,
    /// Abweichung der gemessenen Videolaufzeit in Sekunden.
    pub duration_delta: f64,
    /// Größe der freigegebenen Ausgabe in Bytes.
    pub bytes: u64,
}

/// Zuverlässig übermittelte Zustandsereignisse.
/// Empfänger können Ereignisse früherer Generationen anhand von `run` verwerfen.
#[derive(Debug)]
pub enum Event {
    /// Zwischenzustand eines Laufs.
    Status {
        /// Eintrag und Generation.
        run: JobRun,
        /// Gegenwärtiger Zustand.
        status: Status,
    },
    /// Prüfbericht unmittelbar vor dem erfolgreichen Export-Endereignis.
    Report {
        /// Exportlauf.
        run: JobRun,
        /// Gemessene Werte der geprüften Ausgabe.
        report: ExportReport,
    },
    /// Warnung zur Bereinigung eines Jobordners.
    Warning {
        /// Eintrag und Generation.
        run: JobRun,
        /// Konkretes Problem bei der Bereinigung.
        message: String,
    },
    /// Endzustand nach Prozessende, Reader-Joins und Aufräumen.
    Finished {
        /// Eintrag und Generation.
        run: JobRun,
        /// Endzustand des Laufs.
        outcome: Outcome,
    },
    /// Alle Jobthreads und Prozesse sind beendet und der Analysecache ist geschlossen.
    ShutdownComplete,
}
