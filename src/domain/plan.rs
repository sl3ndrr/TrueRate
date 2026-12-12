//! Exakte Bildauswahl und Zeitraster für den Export.

use super::{
    diff::FrameSample,
    time::{Rate, Stamp, TimeBase, TimeError},
};

/// Fehler beim Erstellen eines exakten Videozeitplans.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum PlanError {
    /// Original-PTS oder exklusives Videoende sind nicht belegt.
    UnverifiedTiming,
    /// Die Quelltimeline ist leer, uneinheitlich oder nicht streng aufsteigend.
    InvalidTimeline,
    /// Die Inhaltsauswahl ist keine aufsteigende Teilfolge der Original-PTS.
    InvalidSelection,
    /// Quelllücke ab diesem PTS ohne verfügbares Haltebild innerhalb von 500 ms.
    NativeGap(Stamp),
    /// Der absolute Dauerfehler erreicht die zulässige Vergleichsperiode, in Sekunden.
    DurationError {
        /// Absoluter Fehler in Sekunden.
        error: Rate,
        /// Strikte Obergrenze in Sekunden.
        limit: Rate,
    },
    /// Zeitwerte überschreiten eine arithmetische oder FFmpeg-Grenze.
    Time(TimeError),
}

impl From<TimeError> for PlanError {
    fn from(error: TimeError) -> Self {
        Self::Time(error)
    }
}

/// Auswahl für lange Standzeiten im VFR-Export.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum VfrMode {
    /// Das erste und alle als neu klassifizierten Bilder halten.
    Strict,
    /// Zusätzlich echte Quellbilder für höchstens 500 ms zwischen Ausgabebildern halten.
    PlayerCompatible,
}

/// Geprüfte Präsentationsreihenfolge und sichtbare Quellspanne.
pub struct SourceTimeline<'a> {
    samples: &'a [FrameSample],
    base: TimeBase,
    end: i64,
    min_step: i64,
}

impl<'a> SourceTimeline<'a> {
    /// Übernimmt die Originalmesswerte mit dem PTS- und Endbeleg aus der Analyse.
    /// Meldet fehlende Belege, ungültige PTS oder nicht darstellbare Zeitwerte.
    pub fn new(
        samples: &'a [FrameSample],
        pts_verified: bool,
        verified_end: Option<Stamp>,
    ) -> Result<Self, PlanError> {
        let end = verified_end
            .filter(|_| pts_verified)
            .ok_or(PlanError::UnverifiedTiming)?;
        let first = samples.first().ok_or(PlanError::InvalidTimeline)?.pts;
        let base = first.time_base();
        let (a, b) = base.seconds_per_tick().parts();
        i32::try_from(a).map_err(|_| TimeError::Overflow)?;
        i32::try_from(b).map_err(|_| TimeError::Overflow)?;
        let end = filter_integer(end.rescale_exact(TimeBase::new(1, b)?)?.pts())?;

        let start = checked_filter_product(first.pts(), a)?;
        let mut previous = start;
        let mut min_step = i64::MAX;
        let mut max_step = 0;
        for sample in &samples[1..] {
            if sample.pts.time_base() != base {
                return Err(PlanError::InvalidTimeline);
            }
            let current = checked_filter_product(sample.pts.pts(), a)?;
            let step = current - previous;
            if step <= 0 {
                return Err(PlanError::InvalidTimeline);
            }
            min_step = min_step.min(step);
            max_step = max_step.max(step);
            previous = current;
        }
        let tail = end - previous;
        if tail <= 0 {
            return Err(PlanError::InvalidTimeline);
        }
        filter_integer(end - start)?;
        if min_step != max_step {
            min_step = min_step.min(tail);
        }
        Ok(Self {
            samples,
            base,
            end,
            min_step,
        })
    }

    /// Plant VFR aus den ausgewählten Original-PTS der Analyse. Der erste PTS
    /// wird immer gehalten. Meldet fehlende PTS und native Quelllücken.
    pub fn vfr(&self, selected: &[Stamp], mode: VfrMode) -> Result<VfrPlan, PlanError> {
        let (a, b) = self.base.seconds_per_tick().parts();
        let first = self.samples[0].pts;
        let selected = selected.strip_prefix(&[first]).unwrap_or(selected);
        let mut kept = vec![first.pts()];
        let mut current = first.pts() * a;
        let mut previous_index = 0;
        for next in selected.iter().copied().map(Some).chain([None]) {
            let (index, boundary) = if let Some(pts) = next {
                let from = previous_index + 1;
                let relative = self.samples[from..]
                    .iter()
                    .position(|sample| sample.pts == pts)
                    .ok_or(PlanError::InvalidSelection)?;
                (from + relative, pts.pts() * a)
            } else {
                (self.samples.len(), self.end)
            };
            if mode == VfrMode::PlayerCompatible {
                let mut candidates = self.samples[previous_index + 1..index].iter().peekable();
                while boundary - current > b / 2 {
                    let mut candidate = None;
                    while let Some(sample) =
                        candidates.next_if(|s| s.pts.pts() * a - current <= b / 2)
                    {
                        candidate = Some(sample.pts.pts());
                    }
                    let pts = candidate
                        .ok_or_else(|| PlanError::NativeGap(Stamp::new(current / a, self.base)))?;
                    kept.push(pts);
                    current = pts * a;
                }
            }
            if let Some(pts) = next {
                kept.push(pts.pts());
                current = boundary;
                previous_index = index;
            }
        }
        let hold_frames = kept.len() - (selected.len() + 1);
        let last = i64::try_from(kept.len() - 1).map_err(|_| TimeError::Overflow)?;
        filter_integer(last)?;
        let tail = Rate::new(self.end - current, b)?;
        Ok(VfrPlan {
            base: self.base,
            kept,
            hold_frames,
            tail,
            end: self.end,
        })
    }

    /// Plant alle Originalbilder auf einer exakten empfohlenen oder manuellen Rate.
    /// Meldet Zeitüberläufe und Abweichungen ab der kürzeren Frameperiode.
    pub fn cfr(&self, rate: Rate) -> Result<CfrPlan, PlanError> {
        let (p, q) = rate.parts();
        i32::try_from(p).map_err(|_| TimeError::Overflow)?;
        i32::try_from(q).map_err(|_| TimeError::Overflow)?;
        let scale = timescale_lcm(self.base.seconds_per_tick().parts().1, p)?;
        let grid = TimeBase::new(1, scale)?;
        let (a, b) = self.base.seconds_per_tick().parts();
        let start = filter_integer(self.samples[0].pts.rescale_exact(grid)?.pts())?;
        let source_grid_factor = scale / b;
        let input_ticks = self.end - self.samples[0].pts.pts() * a;
        let input_ticks = checked_filter_product(input_ticks, source_grid_factor)?;
        let target_step = checked_filter_product(q, scale / p)?;

        // Quotient und Rest halten die Rundung exakt, auch bei einem halben Schritt.
        let remainder = input_ticks % target_step;
        let frames = (input_ticks / target_step + i64::from(remainder * 2 >= target_step)).max(1);
        let duration = checked_filter_product(frames, target_step)?;
        let error = (duration - input_ticks).abs();
        let limit = (i128::from(self.min_step) * i128::from(source_grid_factor))
            .min(i128::from(target_step)) as i64;
        if error >= limit {
            return Err(PlanError::DurationError {
                error: Rate::new(error, scale)?,
                limit: Rate::new(limit, scale)?,
            });
        }
        filter_integer(start + duration)?;
        // Der FPS-Filter materialisiert bei M > 1 den Schluss-Pad auf seinem Raster.
        if frames > 1 {
            checked_filter_product(frames + 1, target_step)?;
        }
        Ok(CfrPlan {
            base: self.base,
            rate,
            scale,
            start,
            frames,
            step: target_step,
        })
    }
}

/// Liest positive Ganzzahlen, Brüche oder endliche Dezimalraten in Bildern/s.
/// Meldet ungültige Formate und Überläufe. 29,97 ergibt exakt 2997/100.
pub fn parse_rate(value: &str) -> Result<Rate, TimeError> {
    let parse = |text: &str| {
        text.parse::<i64>().map_err(|error| {
            use std::num::IntErrorKind;
            match error.kind() {
                IntErrorKind::PosOverflow | IntErrorKind::NegOverflow => TimeError::Overflow,
                _ => TimeError::NonPositiveRatio,
            }
        })
    };
    let value = value.trim();
    if let Some((num, den)) = value.split_once('/') {
        return Rate::new(parse(num)?, parse(den)?);
    }
    if let Some((whole, fraction)) = value.split_once([',', '.']) {
        if fraction.is_empty() || !fraction.bytes().all(|byte| byte.is_ascii_digit()) {
            return Err(TimeError::NonPositiveRatio);
        }
        let whole = parse(whole)?;
        if whole < 0 || value.starts_with('-') {
            return Err(TimeError::NonPositiveRatio);
        }
        let den = 10_i64
            .checked_pow(u32::try_from(fraction.len()).map_err(|_| TimeError::Overflow)?)
            .ok_or(TimeError::Overflow)?;
        let num = whole
            .checked_mul(den)
            .and_then(|n| n.checked_add(parse(fraction).ok()?))
            .ok_or(TimeError::Overflow)?;
        return Rate::new(num, den);
    }
    Rate::new(parse(value)?, 1)
}

/// Geprüfter VFR-Zeitplan in Präsentationsreihenfolge.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct VfrPlan {
    base: TimeBase,
    kept: Vec<i64>,
    hold_frames: usize,
    tail: Rate,
    end: i64,
}

impl VfrPlan {
    /// Eingangsbasis A/B in Sekunden pro Quelltick.
    pub fn source_base(&self) -> TimeBase {
        self.base
    }
    /// Gehaltene Original-PTS in Quellticks, einschließlich Haltebildern.
    pub fn kept_pts(&self) -> &[i64] {
        &self.kept
    }
    /// Anzahl zusätzlich gehaltener Bilder zur Lückenbegrenzung.
    pub fn hold_frames(&self) -> usize {
        self.hold_frames
    }
    /// Exakte Dauer des Schlussbildes in Sekunden.
    pub fn tail(&self) -> Rate {
        self.tail
    }
    /// Exklusiver Ausgabeendpunkt in Ticks der Basis 1/B.
    pub fn end_tick(&self) -> i64 {
        self.end
    }
}

/// Geprüfter CFR-Zeitplan mit gleichmäßigen Bildabständen.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct CfrPlan {
    base: TimeBase,
    rate: Rate,
    scale: i64,
    start: i64,
    frames: i64,
    step: i64,
}

impl CfrPlan {
    /// Zielrate P/Q in Bildern pro Sekunde.
    pub fn rate(&self) -> Rate {
        self.rate
    }
    /// Videoticks pro Sekunde L.
    pub fn timescale(&self) -> i64 {
        self.scale
    }
    /// Erster Ausgabe-PTS S in Ticks der Basis 1/L.
    pub fn start_tick(&self) -> i64 {
        self.start
    }
    /// Sollanzahl der Ausgabebilder M.
    pub fn frames(&self) -> i64 {
        self.frames
    }
    /// Konstante Paketdauer in Ticks der Basis 1/L.
    pub fn step_ticks(&self) -> i64 {
        self.step
    }
}

/// Gewählter Ausgabezeitplan.
#[derive(Clone, Debug, Eq, PartialEq)]
pub enum ExportPlan {
    /// Halten ausgewählter Originalzeitpunkte.
    Vfr(VfrPlan),
    /// Gleichmäßiges Ausgangsraster über alle Originalbilder.
    Cfr(CfrPlan),
}

impl ExportPlan {
    /// Eingangsbasis A/B in Sekunden pro Quelltick.
    pub fn source_base(&self) -> TimeBase {
        match self {
            Self::Vfr(plan) => plan.source_base(),
            Self::Cfr(plan) => plan.base,
        }
    }

    /// Videoticks pro Sekunde L.
    pub fn timescale(&self) -> i64 {
        match self {
            Self::Vfr(plan) => plan.source_base().seconds_per_tick().parts().1,
            Self::Cfr(plan) => plan.timescale(),
        }
    }
}

pub(crate) fn timescale_lcm(left: i64, right: i64) -> Result<i64, TimeError> {
    let (factor, _) = Rate::new(left, right)?.parts();
    let result = factor.checked_mul(right).ok_or(TimeError::Overflow)?;
    i32::try_from(result)
        .map(i64::from)
        .map_err(|_| TimeError::Overflow)
}

fn checked_filter_product(left: i64, right: i64) -> Result<i64, TimeError> {
    filter_integer(left.checked_mul(right).ok_or(TimeError::Overflow)?)
}

fn filter_integer(value: i64) -> Result<i64, TimeError> {
    // AVExpr verwendet Double. Auch benachbarte ganze Ticks müssen unterscheidbar bleiben.
    if value.unsigned_abs() >= (1 << 53) {
        return Err(TimeError::Overflow);
    }
    Ok(value)
}
