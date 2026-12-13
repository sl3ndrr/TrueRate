//! Reine Erzeugung der FFmpeg-Argumente für die temporäre Ausgabe.

use std::{ffi::OsString, fmt, path::Path};

use crate::domain::{
    media::MediaInfo,
    plan::ExportPlan,
    time::{Rate, TimeError},
};

use super::{filters, tools::ToolCapabilities};

/// Videoencoder und zugehöriger Qualitätsmodus.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Encoder {
    /// H.264 in Software mit CRF.
    X264,
    /// HEVC in Software mit CRF.
    X265,
    /// H.264 mit NVENC und CQ.
    H264Nvenc,
    /// HEVC mit NVENC und CQ.
    HevcNvenc,
}

impl Encoder {
    /// Name des FFmpeg-Encoders für die Fähigkeitsabfrage.
    pub fn name(self) -> &'static str {
        match self {
            Self::X264 => "libx264",
            Self::X265 => "libx265",
            Self::H264Nvenc => "h264_nvenc",
            Self::HevcNvenc => "hevc_nvenc",
        }
    }

    fn is_nvenc(self) -> bool {
        matches!(self, Self::H264Nvenc | Self::HevcNvenc)
    }
}

/// Zielcontainer für die temporäre Ausgabe.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Container {
    /// MP4 mit exakten Video- und Filmzeitskalen.
    Mp4,
    /// Matroska mit FFmpegs Millisekundenraster.
    Matroska,
}

impl Container {
    pub(crate) fn extension(self) -> &'static str {
        match self {
            Self::Mp4 => "mp4",
            Self::Matroska => "mkv",
        }
    }
}

/// Eingefrorene Ausgabeeinstellungen.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct EncodeOptions {
    /// Ausgewähltes Videoprofil.
    pub encoder: Encoder,
    /// CRF 0–51 oder NVENC-CQ 1–51.
    pub quality: u8,
    /// Ausgewählter Container.
    pub container: Container,
}

impl Default for EncodeOptions {
    fn default() -> Self {
        Self {
            encoder: Encoder::X264,
            quality: 18,
            container: Container::Mp4,
        }
    }
}

/// Originalquelle und temporärer Ausgabepfad für den späteren Job.
pub struct EncodeInput<'a> {
    /// Absoluter Pfad zur Originalquelle.
    pub source: &'a Path,
    /// Absoluter temporärer Pfad mit echtem Format-Suffix.
    pub temporary: &'a Path,
    /// Unveränderte Quellmetadaten.
    pub media: &'a MediaInfo,
    /// Globaler Index der analysierten Videospur.
    pub video_index: u32,
    /// Die Originalframes bestätigen konstante Farbdaten und progressive Bilder.
    pub stable_video_format: bool,
}

/// Argumente für std::process::Command und gegebenenfalls Inhalt der VFR-Map.
#[derive(Debug, Eq, PartialEq)]
pub struct EncodeArguments {
    /// Argumente in Aufrufreihenfolge. Jedes Element ist genau ein Argument.
    pub args: Vec<OsString>,
    /// ASCII-Inhalt von keep.map im Arbeitsordner des späteren Prozesses.
    pub keep_map: Option<String>,
}

/// Fehler beim Prüfen der Exportvoraussetzungen.
#[derive(Clone, Debug, Eq, PartialEq)]
pub enum EncodeError {
    /// Absolute, verschiedene Pfade und ein passendes temporäres Suffix sind erforderlich.
    InvalidPaths,
    /// Die Videospur oder ihre Zeitbasis passt nicht zur Analyse.
    SourceMismatch,
    /// Benötigte FFmpeg-Funktion fehlt.
    MissingFeature(&'static str),
    /// Der Encoder fehlt, seine Hilfe fehlt oder sein Funktionstest schlug fehl.
    EncoderUnavailable(Encoder),
    /// CRF oder CQ liegt außerhalb des zulässigen Bereichs.
    InvalidQuality,
    /// Der Encoder kann das Quellpixelformat und seine Farbdaten nicht erhalten.
    Color(&'static str),
    /// Audio-Codec ist für diesen Container nicht freigegeben.
    AudioCodec(u32, String),
    /// Der Audiostart oder das für den Container benötigte Raster ist nicht gesichert.
    AudioTiming(u32),
    /// Das Videoraster oder eine Paketdauer ist im Container nicht exakt darstellbar.
    ContainerTiming,
    /// Zeitwerte überschreiten eine arithmetische oder FFmpeg-Grenze.
    Time(TimeError),
}

impl From<TimeError> for EncodeError {
    fn from(error: TimeError) -> Self {
        Self::Time(error)
    }
}

impl fmt::Display for EncodeError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::InvalidPaths => f.write_str("Quell- und temporärer Pfad sind ungültig."),
            Self::SourceMismatch => {
                f.write_str("Die Videospur passt nicht zur geprüften Zeitachse.")
            }
            Self::MissingFeature(name) => write!(f, "Der FFmpeg-Build unterstützt {name} nicht."),
            Self::EncoderUnavailable(encoder) => {
                write!(f, "Encoder {} ist nicht verfügbar.", encoder.name())
            }
            Self::InvalidQuality => {
                f.write_str("Die Qualität liegt außerhalb des Encoderbereichs.")
            }
            Self::Color(detail) => write!(
                f,
                "Das Videoformat kann nicht sicher erhalten werden ({detail})."
            ),
            Self::AudioCodec(index, codec) => write!(
                f,
                "Audiospur {index} mit Codec {codec:?} ist für den Container nicht freigegeben."
            ),
            Self::AudioTiming(index) => write!(
                f,
                "Das Zeitraster von Audiospur {index} ist für den Container nicht gesichert."
            ),
            Self::ContainerTiming => f.write_str(
                "Der Container kann das geplante Videozeitraster nicht exakt darstellen.",
            ),
            Self::Time(error) => {
                write!(f, "Die Exportzeitwerte sind nicht darstellbar ({error:?}).")
            }
        }
    }
}

impl std::error::Error for EncodeError {}

/// Prüft Quelle, Werkzeuge, Farbprofil und Container und erzeugt getrennte Argumente.
/// Beim VFR-Lauf muss der Aufrufer die Map im Arbeitsordner des Prozesses bereitstellen.
pub fn arguments(
    plan: &ExportPlan,
    input: EncodeInput<'_>,
    options: EncodeOptions,
    tools: &ToolCapabilities,
) -> Result<EncodeArguments, EncodeError> {
    if !input.source.is_absolute()
        || !input.temporary.is_absolute()
        || input.source == input.temporary
        || !input
            .temporary
            .extension()
            .is_some_and(|ext| ext.eq_ignore_ascii_case(options.container.extension()))
    {
        return Err(EncodeError::InvalidPaths);
    }
    let video = input
        .media
        .video_streams
        .iter()
        .find(|video| video.info.index == input.video_index && !video.info.attached_pic)
        .filter(|video| video.info.time_base == Some(plan.source_base()))
        .ok_or(EncodeError::SourceMismatch)?;

    for (available, name) in [
        (tools.fps_mode, "-fps_mode"),
        (filter_time_base_supported(tools), "-enc_time_base filter"),
        (tools.setts, "setts"),
        (!matches!(plan, ExportPlan::Vfr(_)) || tools.fsync, "fsync"),
        (
            !matches!(plan, ExportPlan::Cfr(cfr) if cfr.frames() > 1) || tools.fps,
            "fps",
        ),
    ] {
        if !available {
            return Err(EncodeError::MissingFeature(name));
        }
    }
    let encoder = options.encoder;
    let nvenc = encoder.is_nvenc();
    if options.quality > 51 || nvenc && options.quality == 0 {
        return Err(EncodeError::InvalidQuality);
    }
    let help = tools
        .encoders
        .iter()
        .find(|entry| entry.name == encoder.name() && entry.listed && entry.test.is_ok())
        .and_then(|entry| entry.help.as_deref().ok())
        .ok_or(EncodeError::EncoderUnavailable(encoder))?;
    let ratio = match plan {
        ExportPlan::Vfr(vfr) => Some(vfr.source_base().seconds_per_tick()),
        ExportPlan::Cfr(cfr) if cfr.frames() > 1 => Some(cfr.rate()),
        ExportPlan::Cfr(_) => None,
    };
    if ratio.is_some_and(|ratio| !exact_filter_ratio(ratio)) {
        return Err(TimeError::InexactConversion.into());
    }
    let color = filters::color_arguments(video, input.stable_video_format, help, nvenc)?;
    let mux = filters::mux_arguments(plan, &input.media.audio_streams, options.container)?;

    let filters = filters::arguments(plan);
    let mut args = Vec::<OsString>::new();
    args.extend(
        [
            "-hide_banner",
            "-nostdin",
            "-nostats",
            "-v",
            "error",
            "-xerror",
            "-n",
            "-copyts",
            "-noautorotate",
            "-i",
        ]
        .map(OsString::from),
    );
    args.push(input.source.as_os_str().into());
    args.extend(
        [
            "-map",
            &format!("0:{}", input.video_index),
            "-map",
            "0:a?",
            "-map_metadata",
            "0",
            "-map_chapters",
            "-1",
            "-vf",
            &filters.video,
            "-fps_mode:v",
            "passthrough",
            "-enc_time_base:v",
            "filter",
            "-c:v",
            encoder.name(),
            "-preset",
        ]
        .map(OsString::from),
    );
    let quality = options.quality.to_string();
    if nvenc {
        args.extend(["p6", "-rc", "vbr", "-cq", &quality, "-b:v", "0"].map(OsString::from));
    } else {
        args.extend(["medium", "-crf", &quality].map(OsString::from));
    }
    args.extend(["-bf:v", "0", "-bsf:v", &filters.bitstream].map(OsString::from));
    args.extend(color.into_iter().map(OsString::from));
    args.extend(["-c:a", "copy", "-avoid_negative_ts", "disabled"].map(OsString::from));
    args.extend(mux.into_iter().map(OsString::from));
    args.extend(["-progress", "pipe:1"].map(OsString::from));
    args.push(input.temporary.as_os_str().into());
    let keep_map = match plan {
        ExportPlan::Vfr(vfr) => Some(filters::keep_map(vfr)),
        ExportPlan::Cfr(_) => None,
    };
    Ok(EncodeArguments { args, keep_map })
}
pub(crate) fn filter_time_base_supported(tools: &ToolCapabilities) -> bool {
    if !tools.enc_time_base {
        return false;
    }
    // Der Optionsname existiert auch in Releases vor dem Filter-Zeitbasismodus.
    let version = tools
        .ffmpeg_version
        .strip_prefix("ffmpeg version ")
        .unwrap_or_default();
    let mut parts = version.trim_start_matches('n').split(['.', '-', ' ']);
    let major = parts.next().and_then(|part| part.parse::<u32>().ok());
    let minor = parts.next().and_then(|part| part.parse::<u32>().ok());
    !matches!((major, minor), (Some(0..=5), _) | (Some(6), Some(0)))
}

fn exact_filter_ratio(ratio: Rate) -> bool {
    let (a, b) = ratio.parts();
    // Prüft den Double-Zwischenwert von fps und settb. Die Zeitplanung selbst bleibt rational.
    // Zwei verschiedene gekürzte Brüche mit Nennern b und höchstens i32::MAX
    // liegen mindestens 1/(b*i32::MAX) Sekunden bzw. Bilder/s auseinander.
    let value = a as f64 / b as f64;
    let exponent = (((value.to_bits() >> 52) & 0x7ff) as u32).saturating_sub(1023);
    let den = 1_i128 << (62 - exponent);
    let num = (value * den as f64 + 0.5).floor() as i128;
    let distance = (num * i128::from(b) - den * i128::from(a)).abs();
    distance * 2 * i128::from(i32::MAX) < den
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn checks_ratios_before_ffmpeg_can_round_them() {
        for (a, b) in [(1, i32::MAX.into()), (30_000, 1_001), (1_001, 60_000)] {
            assert!(exact_filter_ratio(Rate::new(a, b).unwrap()));
        }
        let max = i64::from(i32::MAX);
        assert!(!exact_filter_ratio(Rate::new(max - 1, max).unwrap()));
    }
}
