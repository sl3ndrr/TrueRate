use crate::domain::media::VideoStream;

use super::{Check, invalid};

pub(crate) fn video_properties(
    source: &VideoStream,
    target: &VideoStream,
    codec: &str,
) -> Check<()> {
    let source_format = source.pix_fmt.as_deref().and_then(pixel_format);
    let target_format = target.pix_fmt.as_deref().and_then(pixel_format);
    let sar = |video: &VideoStream| {
        video
            .sample_aspect_ratio
            .map(|r| r.parts())
            .unwrap_or((1, 1))
    };
    if target.info.codec.as_deref() != Some(codec) {
        return Err(invalid("Unerwarteter Videocodec in der Ausgabe."));
    }
    if target
        .info
        .side_data
        .iter()
        .any(|entry| entry.kind.as_deref().is_some_and(sensitive_side_data))
        || matches!(
            target.color_transfer.as_deref(),
            Some("smpte2084" | "arib-std-b67" | "smpte428")
        )
    {
        return Err(invalid(
            "Unerwartete Anzeigematrix oder HDR-Daten in der Ausgabe.",
        ));
    }
    for (matches, name) in [
        (
            source.width.is_some()
                && source.width == target.width
                && source.height.is_some()
                && source.height == target.height,
            "Auflösung",
        ),
        (sar(source) == sar(target), "Sample-Seitenverhältnis"),
        (
            source.rotation.unwrap_or(0.0) == target.rotation.unwrap_or(0.0),
            "Drehung",
        ),
        (
            source_format.is_some() && source_format == target_format,
            "Bittiefe oder Chroma-Unterabtastung",
        ),
        (
            source_format.is_some_and(|(bits, _)| {
                source.bit_depth.is_none_or(|depth| depth == bits)
                    && target.bit_depth.is_none_or(|depth| depth == bits)
            }),
            "Bittiefe laut Metadaten",
        ),
        (
            known_matches(&source.color_space, &target.color_space),
            "Farbmatrix",
        ),
        (
            known_matches(&source.color_primaries, &target.color_primaries),
            "Farbprimärwerte",
        ),
        (
            known_matches(&source.color_transfer, &target.color_transfer),
            "Transferfunktion",
        ),
        (
            known_matches(&source.color_range, &target.color_range),
            "Farbbereich",
        ),
        (
            known_matches(&source.chroma_location, &target.chroma_location),
            "Chroma-Position",
        ),
    ] {
        if !matches {
            return Err(invalid(format!(
                "{name} wurde in der Ausgabe verändert oder fehlt."
            )));
        }
    }
    Ok(())
}

pub(crate) fn known_matches(source: &Option<String>, target: &Option<String>) -> bool {
    known(source).is_none_or(|value| known(target) == Some(value))
}

pub(crate) fn known(value: &Option<String>) -> Option<&str> {
    value
        .as_deref()
        .filter(|value| !matches!(*value, "" | "unknown" | "unspecified" | "reserved" | "N/A"))
}

pub(crate) fn pixel_format(name: &str) -> Option<(u32, &'static str)> {
    let (bits, chroma) = match name {
        "yuv420p" | "yuvj420p" | "nv12" => (8, "420"),
        "yuv422p" | "yuvj422p" | "nv16" => (8, "422"),
        "yuv444p" | "yuvj444p" | "nv24" => (8, "444"),
        "yuv420p10le" | "p010le" => (10, "420"),
        "yuv422p10le" | "p210le" => (10, "422"),
        "yuv444p10le" | "p410le" | "yuv444p10msble" => (10, "444"),
        "yuv420p12le" => (12, "420"),
        "yuv422p12le" => (12, "422"),
        "yuv444p12le" => (12, "444"),
        "gray" => (8, "400"),
        "gray10le" => (10, "400"),
        "gray12le" => (12, "400"),
        _ => return None,
    };
    Some((bits, chroma))
}

pub(crate) fn sensitive_side_data(name: &str) -> bool {
    let name = name.to_ascii_lowercase();
    [
        "mastering",
        "content light",
        "hdr",
        "dovi",
        "dolby vision",
        "ambient viewing",
        "display matrix",
    ]
    .iter()
    .any(|term| name.contains(term))
}
