use std::io;

use serde::Deserialize;

use crate::domain::{
    media::VideoStream,
    time::Rate,
    verify::{invalid, known, pixel_format, sensitive_side_data},
};

use super::{Probe, ProcessError, valid_pts};

#[derive(Deserialize)]
struct Frame {
    pts: Option<i64>,
    width: u32,
    height: u32,
    pix_fmt: String,
    sample_aspect_ratio: Option<String>,
    interlaced_frame: u8,
    color_range: Option<String>,
    color_space: Option<String>,
    color_primaries: Option<String>,
    color_transfer: Option<String>,
    chroma_location: Option<String>,
    #[serde(default)]
    side_data_list: Vec<SideData>,
}

#[derive(Deserialize)]
struct SideData {
    side_data_type: String,
}

#[derive(PartialEq, Eq)]
pub(crate) struct FrameFormat {
    width: u32,
    height: u32,
    pixel: (u32, &'static str),
    sar: (i64, i64),
    colors: [Option<String>; 5],
}

impl FrameFormat {
    pub fn preserves(&self, output: &Self) -> io::Result<()> {
        if self.width != output.width
            || self.height != output.height
            || self.pixel != output.pixel
            || self.sar != output.sar
        {
            return Err(invalid(
                "Geometrie oder Pixelformat der dekodierten Ausgabe weicht ab.",
            ));
        }
        for (index, color) in self.colors.iter().enumerate() {
            if color.is_some() && color != &output.colors[index] {
                return Err(invalid("Ein Farbwert der dekodierten Ausgabe weicht ab."));
            }
        }
        Ok(())
    }

    fn from_frame(frame: Frame, stream: &VideoStream) -> io::Result<Self> {
        if frame.interlaced_frame != 0
            || frame
                .side_data_list
                .iter()
                .any(|side| sensitive_side_data(&side.side_data_type))
        {
            return Err(invalid(
                "Frame enthält Halbbilder, HDR-Daten oder eine Anzeigematrix.",
            ));
        }
        let pixel = pixel_format(&frame.pix_fmt)
            .ok_or_else(|| invalid("Bittiefe oder Unterabtastung eines Frames ist ungesichert."))?;
        let sar = match frame.sample_aspect_ratio.as_deref() {
            None | Some("N/A" | "0:1") => (1, 1),
            Some(text) => {
                let (a, b) = text
                    .split_once(':')
                    .and_then(|(a, b)| Some((a.parse().ok()?, b.parse().ok()?)))
                    .ok_or_else(|| invalid("Ungültiges Sample-Seitenverhältnis eines Frames."))?;
                Rate::new(a, b)
                    .map_err(|_| invalid("Ungültiges Sample-Seitenverhältnis eines Frames."))?
                    .parts()
            }
        };
        if stream.width != Some(frame.width)
            || stream.height != Some(frame.height)
            || stream
                .sample_aspect_ratio
                .map(Rate::parts)
                .unwrap_or((1, 1))
                != sar
            || stream.pix_fmt.as_deref().and_then(pixel_format) != Some(pixel)
        {
            return Err(invalid(
                "Auflösung, Sample-Seitenverhältnis oder Pixelformat eines Frames widerspricht der Spur.",
            ));
        }
        let mut colors = [
            frame.color_range,
            frame.color_space,
            frame.color_primaries,
            frame.color_transfer,
            frame.chroma_location,
        ];
        for (observed, declared) in colors.iter_mut().zip([
            &stream.color_range,
            &stream.color_space,
            &stream.color_primaries,
            &stream.color_transfer,
            &stream.chroma_location,
        ]) {
            match (known(observed), known(declared)) {
                (Some(a), Some(b)) if a != b => {
                    return Err(invalid(
                        "Farbwert eines Frames widerspricht dem Farbwert der Spur.",
                    ));
                }
                (None, value) => *observed = value.map(str::to_owned),
                _ => {}
            }
        }
        if frame.pix_fmt.starts_with("yuvj") {
            if colors[0].as_deref().is_some_and(|range| range != "pc") {
                return Err(invalid(
                    "Pixelformat und Farbbereich eines Frames widersprechen sich.",
                ));
            }
            colors[0] = Some("pc".into());
        }
        if matches!(
            colors[3].as_deref(),
            Some("smpte2084" | "arib-std-b67" | "smpte428")
        ) {
            return Err(invalid(
                "HDR-Transferfunktion eines Frames ist für den Export gesperrt.",
            ));
        }
        Ok(Self {
            width: frame.width,
            height: frame.height,
            pixel,
            sar,
            colors,
        })
    }
}

impl Probe<'_> {
    pub fn frame_format(
        &self,
        stream: &VideoStream,
        count: usize,
        expected_pts: impl Fn(usize, i64) -> io::Result<()> + Sync,
    ) -> Result<FrameFormat, ProcessError> {
        let index = self.stream.to_string();
        let mut reference = None;
        let mut seen = 0;
        self.records(
            &[
                "-select_streams", &index, "-show_frames", "-show_entries",
                concat!(
                    "frame=pts,width,height,pix_fmt,sample_aspect_ratio,interlaced_frame,color_range,",
                    "color_space,color_primaries,color_transfer,chroma_location:frame_side_data=side_data_type"
                ),
            ],
            "frames",
            |frame: Frame| {
                let pts = frame.pts.filter(|&pts| valid_pts(pts))
                    .ok_or_else(|| invalid("PTS eines dekodierten Frames fehlt."))?;
                if seen >= count {
                    return Err(invalid("Zusätzliche dekodierte Frames."));
                }
                expected_pts(seen, pts)?;
                let format = FrameFormat::from_frame(frame, stream)?;
                match &reference {
                    Some(first) if first != &format => {
                        return Err(invalid("Farbwerte oder Videogeometrie wechseln im Clip."));
                    }
                    None => reference = Some(format),
                    _ => {}
                }
                seen += 1;
                Ok(())
            },
        )?;
        reference
            .filter(|_| seen == count)
            .ok_or_else(|| ProcessError::Reader {
                stream: "stdout",
                source: invalid(format!(
                    "{seen} dekodierte Frames. Erwartet wurden {count}."
                )),
            })
    }
}
