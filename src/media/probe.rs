//! Erfasst Container- und Spurmetadaten über FFprobe.

use std::{
    borrow::Cow, ffi::OsStr, fmt, path::Path, str::FromStr, sync::atomic::AtomicBool,
    time::Duration,
};

use serde::Deserialize;
use serde_json::{Map, Value};

use super::process::{self, ProcessError};
use crate::domain::{
    media::{AudioStream, MediaInfo, MetadataValue, SideData, StreamInfo, VideoStream},
    time::{Rate, TimeBase},
};

/// Fehler beim Ermitteln der Medienmetadaten.
#[derive(Debug)]
pub enum ProbeError {
    /// Start, Überwachung oder Exit von FFprobe ist fehlgeschlagen.
    Process(ProcessError),
    /// Die Antwort ist kein gültiges FFprobe-JSON.
    Json(serde_json::Error),
    /// Ein Metadatenfeld hat ein ungültiges Format oder liegt außerhalb des Wertebereichs.
    InvalidField(&'static str),
}

impl fmt::Display for ProbeError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Process(error) => write!(f, "FFprobe fehlgeschlagen: {error}"),
            Self::Json(error) => write!(f, "Ungültige JSON-Antwort von FFprobe: {error}"),
            Self::InvalidField(name) => write!(f, "Ungültiger FFprobe-Wert in {name}."),
        }
    }
}

impl std::error::Error for ProbeError {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        match self {
            Self::Process(error) => Some(error),
            Self::Json(error) => Some(error),
            Self::InvalidField(_) => None,
        }
    }
}

/// Liest Medienmetadaten mit dem absoluten FFprobe-Pfad.
///
/// Prozessfehler, Abbruch, Zeitlimit und ungültige Antworten werden zurückgegeben.
pub fn probe(
    ffprobe: &Path,
    input: &Path,
    timeout: Duration,
    cancelled: &AtomicBool,
) -> Result<MediaInfo, ProbeError> {
    read_probe(ffprobe, input, timeout, cancelled, false)
}

pub(crate) fn export_output(
    ffprobe: &Path,
    input: &Path,
    timeout: Duration,
    cancelled: &AtomicBool,
) -> Result<MediaInfo, ProbeError> {
    read_probe(ffprobe, input, timeout, cancelled, true)
}

fn read_probe(
    ffprobe: &Path,
    input: &Path,
    timeout: Duration,
    cancelled: &AtomicBool,
    strict: bool,
) -> Result<MediaInfo, ProbeError> {
    let mut args = [
        "-v",
        "error",
        "-print_format",
        "json",
        "-show_format",
        "-show_streams",
        "-i",
    ]
    .map(OsStr::new)
    .to_vec();
    args.push(input.as_os_str());
    let output = process::run(ffprobe, &args, timeout, cancelled).map_err(ProbeError::Process)?;
    if strict && !String::from_utf8_lossy(&output.stderr).trim().is_empty() {
        return Err(ProbeError::Process(ProcessError::Reader {
            stream: "stderr",
            source: std::io::Error::other(String::from_utf8_lossy(&output.stderr).into_owned()),
        }));
    }
    parse_media(&output.stdout, strict)
}

type Fields = Map<String, Value>;

/// Übersetzt FFprobe-JSON in Container- und Spurmetadaten.
///
/// Fehlende Werte bleiben optional. Defektes JSON und ungültige Feldwerte liefern Fehler.
pub fn parse(json: &[u8]) -> Result<MediaInfo, ProbeError> {
    parse_media(json, false)
}

fn parse_media(json: &[u8], strict: bool) -> Result<MediaInfo, ProbeError> {
    let document: Document = serde_json::from_slice(json).map_err(ProbeError::Json)?;
    let mut info = MediaInfo {
        format_duration_us: duration(&document.format)?,
        ..MediaInfo::default()
    };
    for stream in document.streams {
        match stream.codec_type.as_deref() {
            Some("video") if stream.disposition.attached_pic == 0 => {
                info.video_streams.push(stream.video()?);
            }
            Some("audio") => info.audio_streams.push(stream.audio()?),
            _ if strict => return Err(ProbeError::InvalidField("zusätzliche Ausgabespur")),
            _ => info.other_streams.push(stream.index),
        }
    }
    Ok(info)
}

#[derive(Deserialize)]
struct Document {
    streams: Vec<Stream>,
    #[serde(default)]
    format: Fields,
}

#[derive(Deserialize)]
struct Stream {
    index: u32,
    codec_type: Option<String>,
    #[serde(default)]
    disposition: Disposition,
    #[serde(default)]
    tags: Fields,
    #[serde(default)]
    side_data_list: Vec<Fields>,
    #[serde(flatten)]
    fields: Fields,
}

#[derive(Default, Deserialize)]
#[serde(default)]
struct Disposition {
    default: u8,
    attached_pic: u8,
}

impl Stream {
    fn info(&mut self) -> Result<StreamInfo, ProbeError> {
        let f = &self.fields;
        let time_base = ratio(f, "time_base", '/', TimeBase::new)?;
        let side_data = std::mem::take(&mut self.side_data_list)
            .into_iter()
            .map(|mut fields| {
                let kind = field(&fields, "side_data_type")?;
                fields.remove("side_data_type");
                Ok(SideData {
                    kind,
                    fields: fields
                        .into_iter()
                        .map(|(key, value)| (key, metadata(value)))
                        .collect(),
                })
            })
            .collect::<Result<_, ProbeError>>()?;
        Ok(StreamInfo {
            index: self.index,
            default: self.disposition.default != 0,
            attached_pic: self.disposition.attached_pic != 0,
            codec: field(f, "codec_name")?,
            codec_tag: field(f, "codec_tag_string")?,
            codec_tag_value: field(f, "codec_tag")?,
            time_base,
            start_pts: field(f, "start_pts")?,
            duration_ts: field(f, "duration_ts")?,
            start_time_us: micros(f, "start_time")?
                .map(i64::try_from)
                .transpose()
                .map_err(|_| ProbeError::InvalidField("start_time"))?,
            duration_us: duration(f)?,
            nb_frames: field(f, "nb_frames")?,
            side_data,
        })
    }

    fn video(mut self) -> Result<VideoStream, ProbeError> {
        let rotation = rotation(&self.side_data_list, &self.tags)?;
        let info = self.info()?;
        let f = &self.fields;
        let raw_depth = field(f, "bits_per_raw_sample")?.filter(|depth: &u32| *depth != 0);
        let sample_depth = field(f, "bits_per_sample")?.filter(|depth: &u32| *depth != 0);
        Ok(VideoStream {
            info,
            width: field(f, "width")?,
            height: field(f, "height")?,
            sample_aspect_ratio: ratio(f, "sample_aspect_ratio", ':', Rate::new)?,
            pix_fmt: field(f, "pix_fmt")?,
            bit_depth: raw_depth.or(sample_depth),
            field_order: field(f, "field_order")?,
            rotation,
            color_space: field(f, "color_space")?,
            color_transfer: field(f, "color_transfer")?,
            color_primaries: field(f, "color_primaries")?,
            color_range: field(f, "color_range")?,
            chroma_location: field(f, "chroma_location")?,
            avg_frame_rate: ratio(f, "avg_frame_rate", '/', Rate::new)?,
            r_frame_rate: ratio(f, "r_frame_rate", '/', Rate::new)?,
        })
    }

    fn audio(mut self) -> Result<AudioStream, ProbeError> {
        Ok(AudioStream {
            info: self.info()?,
            language: field(&self.tags, "language")?,
            channels: field(&self.fields, "channels")?,
            channel_layout: field(&self.fields, "channel_layout")?,
            sample_rate: field(&self.fields, "sample_rate")?,
        })
    }
}

fn scalar<'a>(fields: &'a Fields, name: &'static str) -> Result<Option<Cow<'a, str>>, ProbeError> {
    match fields.get(name) {
        None | Some(Value::Null) => Ok(None),
        Some(Value::String(value)) if matches!(value.as_str(), "" | "N/A") => Ok(None),
        Some(Value::String(value)) => Ok(Some(Cow::Borrowed(value))),
        Some(Value::Number(value)) => Ok(Some(Cow::Owned(value.to_string()))),
        _ => Err(ProbeError::InvalidField(name)),
    }
}

fn field<T: FromStr>(fields: &Fields, name: &'static str) -> Result<Option<T>, ProbeError> {
    scalar(fields, name)?
        .map(|text| text.parse().map_err(|_| ProbeError::InvalidField(name)))
        .transpose()
}

fn ratio<T>(
    fields: &Fields,
    name: &'static str,
    separator: char,
    make: impl FnOnce(i64, i64) -> Result<T, crate::domain::time::TimeError>,
) -> Result<Option<T>, ProbeError> {
    let Some(text) = scalar(fields, name)? else {
        return Ok(None);
    };
    let invalid = || ProbeError::InvalidField(name);
    let (num, den) = text.split_once(separator).ok_or_else(invalid)?;
    let num = num.parse().map_err(|_| invalid())?;
    let den = den.parse().map_err(|_| invalid())?;
    if num == 0 && den >= 0 {
        return Ok(None);
    }
    make(num, den).map(Some).map_err(|_| invalid())
}

fn duration(fields: &Fields) -> Result<Option<u64>, ProbeError> {
    micros(fields, "duration")?
        .map(u64::try_from)
        .transpose()
        .map_err(|_| ProbeError::InvalidField("duration"))
}

fn micros(fields: &Fields, name: &'static str) -> Result<Option<i128>, ProbeError> {
    scalar(fields, name)?
        .map(|text| decimal_micros(&text).ok_or(ProbeError::InvalidField(name)))
        .transpose()
}

fn decimal_micros(text: &str) -> Option<i128> {
    let (negative, unsigned) = text.strip_prefix('-').map_or((false, text), |s| (true, s));
    let (whole, fraction) = unsigned.split_once('.').unwrap_or((unsigned, ""));
    let fraction = fraction.trim_end_matches('0');
    if !(whole
        .bytes()
        .chain(fraction.bytes())
        .all(|byte| byte.is_ascii_digit())
        && fraction.len() <= 6)
    {
        return None;
    }
    let whole = whole.parse::<i128>().ok()?;
    let fraction = if fraction.is_empty() {
        0
    } else {
        fraction.parse::<i128>().ok()? * 10_i128.pow(6 - fraction.len() as u32)
    };
    let micros = whole.checked_mul(1_000_000)?.checked_add(fraction)?;
    Some(if negative { -micros } else { micros })
}

fn rotation(side_data: &[Fields], tags: &Fields) -> Result<Option<f64>, ProbeError> {
    for entry in side_data {
        if let Some(value) = angle(entry, "rotation")? {
            return Ok(Some(value));
        }
    }
    angle(tags, "rotate")
}

fn angle(fields: &Fields, name: &'static str) -> Result<Option<f64>, ProbeError> {
    let number = field::<f64>(fields, name)?;
    if number.is_some_and(|value| !value.is_finite()) {
        return Err(ProbeError::InvalidField(name));
    }
    Ok(number)
}

fn metadata(value: Value) -> MetadataValue {
    match value {
        Value::Null => MetadataValue::Null,
        Value::Bool(value) => MetadataValue::Bool(value),
        Value::Number(value) => MetadataValue::Number(value.to_string()),
        Value::String(value) => MetadataValue::Text(value),
        Value::Array(values) => MetadataValue::List(values.into_iter().map(metadata).collect()),
        Value::Object(fields) => MetadataValue::Object(
            fields
                .into_iter()
                .map(|(key, value)| (key, metadata(value)))
                .collect(),
        ),
    }
}
