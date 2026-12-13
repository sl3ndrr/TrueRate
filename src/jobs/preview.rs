use std::{io, num::NonZeroUsize, path::PathBuf, sync::Arc};

use crate::{
    domain::{
        diff::{FrameSample, Threshold},
        plan::{PlanError, SourceTimeline},
        time::Stamp,
        verify::invalid,
    },
    media::{encode::Container, raw::FRAME_BYTES},
};

use super::{ExportMode, ReadyAnalysis};

/// Messpunkt zur Darstellung der unveränderten Analyse.
#[derive(Clone, Copy, Debug)]
pub struct FramePoint {
    /// Zeit ab dem ersten Frame in Sekunden.
    pub seconds: f64,
    /// Originalzeitstempel in Quellticks.
    pub pts: Stamp,
    /// Mittlere absolute Differenz in Graustufen pro Pixel.
    pub mad: Option<f64>,
}

/// Messreihe für Detailansicht und Exportvorschau.
#[derive(Debug, Default)]
pub struct Measurements {
    samples: Arc<[FrameSample]>,
    /// Alle Messpunkte in Präsentationsreihenfolge.
    pub points: Vec<FramePoint>,
    extrema: Vec<Vec<(usize, usize)>>,
}

impl Measurements {
    pub(super) fn new(samples: Vec<FrameSample>) -> Self {
        let start = samples[0].pts;
        let (num, den) = start.time_base().seconds_per_tick().parts();
        let points: Vec<_> = samples
            .iter()
            .map(|sample| FramePoint {
                seconds: (i128::from(sample.pts.pts()) - i128::from(start.pts())) as f64
                    * num as f64
                    / den as f64,
                pts: sample.pts,
                mad: sample.difference.map(|sum| sum as f64 / FRAME_BYTES as f64),
            })
            .collect();
        let mut level: Vec<_> = (0..points.len())
            .step_by(32)
            .map(|from| extrema(&points, from..(from + 32).min(points.len())))
            .collect();
        let mut levels = Vec::new();
        loop {
            let next: Vec<_> = level
                .chunks(2)
                .map(|pair| merge(&points, pair[0], *pair.last().unwrap()))
                .collect();
            let done = level.len() == 1;
            levels.push(level);
            if done {
                break;
            }
            level = next;
        }
        Self {
            samples: samples.into(),
            points,
            extrema: levels,
        }
    }

    /// Klassifiziert einen Originalframe mit der inklusiven Schwelle; der erste Frame bleibt erhalten.
    /// Liefert bei ungültigem Index keinen Wert.
    pub fn keeps(&self, index: usize, threshold: Threshold) -> Option<bool> {
        let pixels = NonZeroUsize::new(FRAME_BYTES).expect("Positive Analysefläche");
        Some(
            self.samples
                .get(index)?
                .difference
                .is_none_or(|sum| !threshold.is_duplicate(sum, pixels)),
        )
    }

    /// Indizes von MAD-Minimum und -Maximum im nichtleeren Indexbereich.
    /// Gibt bei einem leeren oder ungültigen Bereich keinen Wert zurück.
    pub fn mad_extrema(&self, range: std::ops::Range<usize>) -> Option<(usize, usize)> {
        if range.is_empty() || range.end > self.points.len() {
            return None;
        }
        let mut index = range.start;
        let mut result = (index, index);
        while index < range.end {
            let blocks = (range.end - index) / 32;
            let (pair, count) = if index.is_multiple_of(32) && blocks > 0 {
                let shift = (blocks.ilog2()).min((index / 32).trailing_zeros()) as usize;
                (self.extrema[shift][(index / 32) >> shift], 32 << shift)
            } else {
                let next = (index + (32 - index % 32)).min(range.end);
                (extrema(&self.points, index..next), next - index)
            };
            result = merge(&self.points, result, pair);
            index += count;
        }
        Some(result)
    }
}

fn extrema(points: &[FramePoint], range: std::ops::Range<usize>) -> (usize, usize) {
    range
        .clone()
        .fold((range.start, range.start), |pair, index| {
            merge(points, pair, (index, index))
        })
}

fn merge(points: &[FramePoint], a: (usize, usize), b: (usize, usize)) -> (usize, usize) {
    let pick = |i: usize, j: usize, maximum| match (points[i].mad, points[j].mad) {
        (None, _) => j,
        (Some(left), Some(right)) if (maximum && right > left) || (!maximum && right < left) => j,
        _ => i,
    };
    (pick(a.0, b.0, false), pick(a.1, b.1, true))
}

/// Ergebnis der Exportplanung ohne Kodierung.
#[derive(Clone, Copy, Debug)]
pub struct ExportPreview {
    /// Zusätzliche echte Haltebilder bei VFR.
    pub hold_frames: usize,
    /// Geplante Änderung der Videolaufzeit in Sekunden.
    pub duration_delta: f64,
}

impl ReadyAnalysis {
    /// Plant mit den bestätigten Quell-PTS. Liefert den Grund, falls der Zeitplan
    /// scheitert. Laufzeit linear in der Anzahl der Frames.
    pub fn preview(&self, mode: ExportMode) -> io::Result<ExportPreview> {
        let metrics = self
            .metrics
            .as_ref()
            .ok_or_else(|| io::Error::other("Es fehlen Analysekennzahlen."))?;
        let timeline = SourceTimeline::new(
            &self.measurements.samples,
            self.pts_verified,
            self.verified_end,
        )
        .map_err(plan_error)?;
        match mode {
            ExportMode::Vfr(mode) => Ok(ExportPreview {
                hold_frames: timeline
                    .vfr(&metrics.selected, mode)
                    .map_err(plan_error)?
                    .hold_frames(),
                duration_delta: 0.0,
            }),
            ExportMode::Cfr(rate) => {
                let plan = timeline.cfr(rate).map_err(plan_error)?;
                Ok(ExportPreview {
                    hold_frames: 0,
                    duration_delta: plan.frames() as f64 * plan.step_ticks() as f64
                        / plan.timescale() as f64
                        - metrics.duration_seconds,
                })
            }
        }
    }

    /// Liefert die globalen Indizes der Spuren, die der Export auslassen würde.
    pub fn omitted_tracks(&self) -> impl Iterator<Item = u32> + '_ {
        self.media
            .video_streams
            .iter()
            .map(|stream| stream.info.index)
            .filter(|&index| index != self.source.stream)
            .chain(self.media.other_streams.iter().copied())
    }
}

/// Zeigt den bevorzugten Dateinamen vor der kollisionssicheren Freigabe.
pub fn preferred_target(
    source: &std::path::Path,
    folder: &std::path::Path,
    container: Container,
) -> Option<PathBuf> {
    let mut name = source.file_stem()?.to_os_string();
    name.push(format!("_fixed.{}", container.extension()));
    Some(folder.join(name))
}

pub(super) fn plan_error(error: PlanError) -> io::Error {
    match error {
        PlanError::DurationError { error, limit } => {
            let (n, d) = error.parts();
            let (u, v) = limit.parts();
            invalid(format!(
                "Die CFR-Ausgabe weicht um {n}/{d} s ab. Erlaubt sind weniger als {u}/{v} s. Wähle VFR oder eine andere Bildrate."
            ))
        }
        PlanError::NativeGap(pts) => invalid(format!(
            "Ab Quell-PTS {} fehlt ein Haltebild im Abstand von höchstens 500 ms.",
            pts.pts()
        )),
        _ => invalid(format!("Exportplan ist nicht darstellbar: {error:?}")),
    }
}
