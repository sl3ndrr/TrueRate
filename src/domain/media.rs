//! Neutrale Metadaten von Medien und ihren Spuren.

use std::collections::BTreeMap;

use super::time::{Rate, TimeBase};

/// Metadaten eines Mediencontainers.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct MediaInfo {
    /// Dauer des Containers in Mikrosekunden.
    pub format_duration_us: Option<u64>,
    /// Videospuren in Quellreihenfolge, ohne eingebettete Coverbilder.
    pub video_streams: Vec<VideoStream>,
    /// Alle Audiospuren in Quellreihenfolge.
    pub audio_streams: Vec<AudioStream>,
    /// Globale Indizes sonstiger Spuren, einschließlich Coverbildern.
    pub other_streams: Vec<u32>,
}

impl MediaInfo {
    /// Liefert die erste Default-Videospur oder die erste Videospur.
    pub fn primary_video(&self) -> Option<&VideoStream> {
        self.video_streams
            .iter()
            .find(|stream| stream.info.default)
            .or_else(|| self.video_streams.first())
    }
}

/// Gemeinsame Eigenschaften einer Spur.
#[derive(Clone, Debug, PartialEq)]
pub struct StreamInfo {
    /// Globaler Spurindex im Container.
    pub index: u32,
    /// Die Spur ist als Standard markiert.
    pub default: bool,
    /// Die Spur ist ein eingebettetes Bild.
    pub attached_pic: bool,
    /// Kurzname des Codecs.
    pub codec: Option<String>,
    /// Container-Codeckennung, beispielsweise `avc1`.
    pub codec_tag: Option<String>,
    /// Numerische Container-Codeckennung als Quelltext.
    pub codec_tag_value: Option<String>,
    /// Sekunden pro Tick für die ganzzahligen Zeitwerte.
    pub time_base: Option<TimeBase>,
    /// Unveränderter Start-PTS in Ticks.
    pub start_pts: Option<i64>,
    /// Unveränderte Dauer in Ticks.
    pub duration_ts: Option<i64>,
    /// Startzeit in Mikrosekunden.
    pub start_time_us: Option<i64>,
    /// Dauer in Mikrosekunden.
    pub duration_us: Option<u64>,
    /// Anzahl der Frames laut Quelle.
    pub nb_frames: Option<u64>,
    /// Zusatzdaten in Quellreihenfolge.
    pub side_data: Vec<SideData>,
}

/// Eigenschaften einer Videospur.
#[derive(Clone, Debug, PartialEq)]
pub struct VideoStream {
    /// Spuridentität, Disposition und Zeitwerte.
    pub info: StreamInfo,
    /// Bildbreite in Pixeln.
    pub width: Option<u32>,
    /// Bildhöhe in Pixeln.
    pub height: Option<u32>,
    /// Breite zu Höhe eines einzelnen Pixels.
    pub sample_aspect_ratio: Option<Rate>,
    /// Name des Pixelformats.
    pub pix_fmt: Option<String>,
    /// Gemeldete Bittiefe je Sample.
    pub bit_depth: Option<u32>,
    /// Reihenfolge der Halbbilder laut Quelle.
    pub field_order: Option<String>,
    /// Drehwinkel in Grad mit Vorzeichen laut Quelle.
    pub rotation: Option<f64>,
    /// Farbmatrix.
    pub color_space: Option<String>,
    /// Transferfunktion.
    pub color_transfer: Option<String>,
    /// Farbprimärwerte.
    pub color_primaries: Option<String>,
    /// Farbbereich.
    pub color_range: Option<String>,
    /// Lage der Chromasamples.
    pub chroma_location: Option<String>,
    /// Durchschnittliche Bildrate in Frames pro Sekunde.
    pub avg_frame_rate: Option<Rate>,
    /// Von der Quelle gemeldete Basisbildrate in Frames pro Sekunde.
    pub r_frame_rate: Option<Rate>,
}

/// Eigenschaften einer Audiospur.
#[derive(Clone, Debug, PartialEq)]
pub struct AudioStream {
    /// Spuridentität, Disposition und Zeitwerte.
    pub info: StreamInfo,
    /// Sprachkennung aus den Container-Tags.
    pub language: Option<String>,
    /// Zahl der Kanäle.
    pub channels: Option<u32>,
    /// Anordnung der Kanäle laut Quelle.
    pub channel_layout: Option<String>,
    /// Abtastrate in Hertz.
    pub sample_rate: Option<u32>,
}

/// Zusatzdaten einer Spur, beispielsweise eine Anzeigematrix.
#[derive(Clone, Debug, PartialEq)]
pub struct SideData {
    /// Typbezeichnung aus der Quelle.
    pub kind: Option<String>,
    /// Typspezifische Werte unter ihren ursprünglichen Feldnamen.
    pub fields: BTreeMap<String, MetadataValue>,
}

/// Typspezifischer Wert aus den Zusatzdaten einer Spur.
#[derive(Clone, Debug, PartialEq)]
pub enum MetadataValue {
    /// Fehlender Wert.
    Null,
    /// Wahrheitswert.
    Bool(bool),
    /// Numerischer Wert als Text, auch für große Ganzzahlen.
    Number(String),
    /// Zeichenkette.
    Text(String),
    /// Geordnete Werte.
    List(Vec<Self>),
    /// Benannte Werte.
    Object(BTreeMap<String, Self>),
}
