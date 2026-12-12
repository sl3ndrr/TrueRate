//! FFmpeg-Filter, Paketdauern und Zeitraster der Container.

use std::fmt::Write as _;

use crate::domain::{
    media::{AudioStream, VideoStream},
    plan::{CfrPlan, ExportPlan, VfrPlan, timescale_lcm},
    time::{Rate, Stamp, TimeBase},
};

use super::encode::{Container, EncodeError};

/// Fester relativer Name der ASCII-Zuordnung für den fsync-Filter.
pub const KEEP_MAP_FILE: &str = "keep.map";

/// Die Video- und Bitstream-Filter eines Zeitplans als getrennte FFmpeg-Argumentwerte.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct Filters {
    /// Wert für -vf.
    pub video: String,
    /// Wert für -bsf:v einschließlich der FFmpeg-Backslashes.
    pub bitstream: String,
}

/// Erzeugt die Filterargumente aus einem bereits geprüften Videozeitplan.
pub fn arguments(plan: &ExportPlan) -> Filters {
    match plan {
        ExportPlan::Vfr(plan) => {
            let (a, b) = plan.source_base().seconds_per_tick().parts();
            let last = plan.kept_pts().len() - 1;
            let (u, w) = plan.tail().parts();
            Filters {
                video: format!("settb=expr={a}/{b},fsync=file={KEEP_MAP_FILE}"),
                bitstream: format!(
                    r"setts=pts=PTS:dts=DTS:duration=if(eq(N\,{last})\,({u}/{w})/TB\,NEXT_PTS-PTS)"
                ),
            }
        }
        ExportPlan::Cfr(plan) => cfr_filters(plan),
    }
}

fn cfr_filters(plan: &CfrPlan) -> Filters {
    let (p, q) = plan.rate().parts();
    let (m, l, s) = (plan.frames(), plan.timescale(), plan.start_tick());
    let video = if m == 1 {
        format!("trim=end_frame=1,settb=expr=1/{l},setpts={s}")
    } else {
        let shifted = if s < 0 {
            format!("PTS{s}")
        } else {
            format!("PTS+({s})")
        };
        format!(
            "setpts=PTS-STARTPTS,fps=fps={p}/{q}:round=near:eof_action=round,\
             tpad=stop_mode=clone:stop=1,trim=end_frame={m},settb=expr=1/{l},setpts={shifted}"
        )
    };
    Filters {
        video,
        bitstream: format!("setts=pts=PTS:dts=DTS:duration=({q}/{p})/TB"),
    }
}

/// Erzeugt eine ASCII-Map mit LF nach jeder Zeile aus den gehaltenen Original-PTS.
/// Der Aufrufer kann die Bytes in seinem isolierten Arbeitsverzeichnis ablegen.
pub fn keep_map(plan: &VfrPlan) -> String {
    let mut map = String::new();
    let (a, b) = plan.source_base().seconds_per_tick().parts();
    for &p in plan.kept_pts() {
        writeln!(&mut map, "{p} {} 1/{b}", p * a).expect("String-Formatierung ist unfehlbar");
    }
    map
}

pub(super) fn mux_arguments(
    plan: &ExportPlan,
    audio: &[AudioStream],
    container: Container,
) -> Result<Vec<String>, EncodeError> {
    let scale = plan.timescale();
    let tick_grid = TimeBase::new(1, scale)?;
    match container {
        Container::Mp4 => check_mp4_video(plan)?,
        Container::Matroska => check_matroska_video(plan, tick_grid)?,
    }
    let mut movie_scale = scale;
    for stream in audio {
        let codec = stream.info.codec.as_deref().unwrap_or_default();
        let supported = match container {
            Container::Mp4 => matches!(
                codec,
                "aac" | "alac" | "ac3" | "eac3" | "mp3" | "opus" | "flac"
            ),
            Container::Matroska => matches!(
                codec,
                "aac"
                    | "alac"
                    | "ac3"
                    | "eac3"
                    | "mp2"
                    | "mp3"
                    | "opus"
                    | "flac"
                    | "dts"
                    | "truehd"
                    | "vorbis"
                    | "wavpack"
                    | "pcm_s16le"
                    | "pcm_s24le"
                    | "pcm_s32le"
                    | "pcm_f32le"
                    | "pcm_f64le"
            ),
        };
        let index = stream.info.index;
        if !supported {
            return Err(EncodeError::AudioCodec(index, codec.to_owned()));
        }
        let (Some(base), Some(start)) = (stream.info.time_base, stream.info.start_pts) else {
            return Err(EncodeError::AudioTiming(index));
        };
        let start = Stamp::new(start, base);
        let grid = match container {
            Container::Mp4 => {
                let (a, b) = base.seconds_per_tick().parts();
                let rest = (i128::from(start.pts()) * i128::from(a)).rem_euclid(i128::from(b));
                if rest != 0 {
                    let (_, denominator) = Rate::new(rest as i64, b)?.parts();
                    movie_scale = timescale_lcm(movie_scale, denominator)?;
                }
                // FFmpeg uses this track grid for copied MP4 audio.
                let hz = stream
                    .sample_rate
                    .filter(|&hz| hz > 0 && i32::try_from(hz).is_ok())
                    .ok_or(EncodeError::AudioTiming(index))?;
                TimeBase::new(1, i64::from(hz))?
            }
            Container::Matroska => {
                let ms = TimeBase::new(1, 1000)?;
                Stamp::new(1, base)
                    .rescale_exact(ms)
                    .map_err(|_| EncodeError::AudioTiming(index))?;
                ms
            }
        };
        start
            .rescale_exact(grid)
            .map_err(|_| EncodeError::AudioTiming(index))?;
        if let Some(duration) = stream.info.duration_ts {
            Stamp::new(duration, base)
                .rescale_exact(grid)
                .map_err(|_| EncodeError::AudioTiming(index))?;
        }
    }

    if container == Container::Mp4 {
        let movie_grid = TimeBase::new(1, movie_scale)?;
        let (start, end) = match plan {
            ExportPlan::Vfr(vfr) => {
                let a = vfr.source_base().seconds_per_tick().parts().0;
                (vfr.kept_pts()[0] * a, vfr.end_tick())
            }
            ExportPlan::Cfr(cfr) => (
                cfr.start_tick(),
                cfr.start_tick() + cfr.step_ticks() * cfr.frames(),
            ),
        };
        for pts in [start, end, end - start] {
            Stamp::new(pts, tick_grid).rescale_exact(movie_grid)?;
        }
        for stream in audio {
            if let (Some(pts), Some(base)) = (stream.info.start_pts, stream.info.time_base) {
                Stamp::new(pts, base).rescale_exact(movie_grid)?;
            }
        }
    }

    Ok(match container {
        Container::Mp4 => vec![
            "-video_track_timescale".into(),
            scale.to_string(),
            "-movie_timescale".into(),
            movie_scale.to_string(),
            "-movflags".into(),
            "+faststart".into(),
            "-f".into(),
            "mp4".into(),
        ],
        Container::Matroska => vec!["-f".into(), "matroska".into()],
    })
}

fn check_mp4_video(plan: &ExportPlan) -> Result<(), EncodeError> {
    // movenc kann zu große DTS-Abstände auf einen Tick umschreiben.
    let max = i64::from(i32::MAX) - 1;
    let fits = match plan {
        ExportPlan::Vfr(plan) => {
            let a = plan.source_base().seconds_per_tick().parts().0;
            let pts = plan.kept_pts();
            pts.windows(2).all(|pair| (pair[1] - pair[0]) * a <= max)
                && plan.end_tick() - pts[pts.len() - 1] * a <= max
        }
        ExportPlan::Cfr(plan) => plan.step_ticks() <= max,
    };
    fits.then_some(()).ok_or(EncodeError::ContainerTiming)
}

fn check_matroska_video(plan: &ExportPlan, base: TimeBase) -> Result<(), EncodeError> {
    let ms = TimeBase::new(1, 1000)?;
    let fits = |tick| Stamp::new(tick, base).rescale_exact(ms).is_ok();
    let representable = match plan {
        ExportPlan::Vfr(plan) => {
            let a = plan.source_base().seconds_per_tick().parts().0;
            plan.kept_pts()
                .iter()
                .map(|p| p * a)
                .chain([plan.end_tick()])
                .all(fits)
        }
        ExportPlan::Cfr(plan) => [plan.start_tick(), plan.step_ticks()].into_iter().all(fits),
    };
    if representable {
        Ok(())
    } else {
        Err(EncodeError::ContainerTiming)
    }
}

pub(super) fn color_arguments<'a>(
    video: &'a VideoStream,
    stable: bool,
    encoder_help: &str,
    nvenc: bool,
) -> Result<Vec<&'a str>, EncodeError> {
    if !stable
        || !matches!(
            video.field_order.as_deref(),
            None | Some("progressive" | "unknown")
        )
        || video.rotation.is_some_and(|degrees| degrees != 0.0)
        || video.info.side_data.iter().any(|entry| {
            entry.kind.as_deref().is_some_and(|kind| {
                let kind = kind.to_ascii_lowercase();
                [
                    "display matrix",
                    "mastering",
                    "content light",
                    "hdr",
                    "dovi",
                    "dolby vision",
                    "ambient viewing",
                ]
                .iter()
                .any(|token| kind.contains(token))
            })
        })
        || matches!(
            video.color_transfer.as_deref(),
            Some("smpte2084" | "arib-std-b67" | "smpte428")
        )
    {
        return Err(EncodeError::Color(
            "variable Parameter, Halbbilder, HDR oder Anzeigematrix",
        ));
    }
    let source = video
        .pix_fmt
        .as_deref()
        .ok_or(EncodeError::Color("fehlendes Pixelformat"))?;
    // Die Encoderhilfe listet Eingabeformate, auch wenn intern Kanäle oder Bits entfallen.
    let depth = match source {
        "yuv420p" | "yuv422p" | "yuv444p" | "yuvj420p" | "yuvj422p" | "yuvj444p" | "nv12"
        | "nv16" | "nv24" | "gray" => 8,
        "yuv420p10le" | "yuv422p10le" | "yuv444p10le" | "p010le" | "p210le" | "p410le"
        | "yuv444p10msble" | "gray10le" => 10,
        "yuv420p12le" | "yuv422p12le" | "yuv444p12le" | "gray12le" if !nvenc => 12,
        _ => {
            return Err(EncodeError::Color(
                "ungesicherte Bittiefe oder Chroma-Unterabtastung",
            ));
        }
    };
    if video.bit_depth.is_some_and(|bits| bits != depth) {
        return Err(EncodeError::Color("widersprüchliche Bittiefe"));
    }
    if source.starts_with("yuvj") && video.color_range.as_deref() == Some("tv") {
        return Err(EncodeError::Color("widersprüchlicher Farbbereich"));
    }
    let supported = encoder_help
        .lines()
        .find_map(|line| line.trim().strip_prefix("Supported pixel formats:"))
        .ok_or(EncodeError::Color("fehlende Pixelformatliste des Encoders"))?;
    let accepts = |format| supported.split_whitespace().any(|entry| entry == format);
    // Diese Paare unterscheiden sich nur in der Anordnung der Samples im Speicher.
    let equivalent = match source {
        "yuv420p" => "nv12",
        "nv12" => "yuv420p",
        "yuv420p10le" => "p010le",
        "p010le" => "yuv420p10le",
        _ => "",
    };
    let pixel_format = if accepts(source) {
        source
    } else if accepts(equivalent) {
        equivalent
    } else {
        return Err(EncodeError::Color("inkompatibles Pixelformat"));
    };
    let mut args = vec!["-pix_fmt", pixel_format];
    // ffprobe nennt die RGB-Matrix gbr, der Encoder-AVOption-Wert lautet rgb.
    let matrix = video
        .color_space
        .as_deref()
        .map(|value| if value == "gbr" { "rgb" } else { value });
    let tags = [
        (
            "-colorspace",
            matrix,
            "rgb bt709 fcc bt470bg smpte170m smpte240m ycgco bt2020nc bt2020c smpte2085 chroma-derived-nc chroma-derived-c ictcp ipt-c2",
        ),
        (
            "-color_primaries",
            video.color_primaries.as_deref(),
            "bt709 bt470m bt470bg smpte170m smpte240m film bt2020 smpte428 smpte431 smpte432 jedec-p22 ebu3213",
        ),
        (
            "-color_trc",
            video.color_transfer.as_deref(),
            "bt709 gamma22 gamma28 smpte170m smpte240m linear log log_sqrt iec61966-2-4 bt1361e iec61966-2-1 bt2020-10 bt2020-12",
        ),
        ("-color_range", video.color_range.as_deref(), "tv pc"),
        (
            "-chroma_sample_location",
            video.chroma_location.as_deref(),
            "left center topleft top bottomleft bottom",
        ),
    ];
    for (option, value, allowed) in tags {
        match value {
            None | Some("unknown" | "unspecified" | "reserved" | "N/A") => {}
            Some(value) if allowed.split_whitespace().any(|tag| tag == value) => {
                args.extend([option, value])
            }
            Some(_) => return Err(EncodeError::Color(option)),
        }
    }
    Ok(args)
}
