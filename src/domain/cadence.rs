//! Stream-Zeitraster, Inhaltsrhythmus und Vorschläge für die Ausgabe.

use super::{
    diff::FrameSample,
    stats::{Analysis, Dominant},
    time::{Rate, TimeError},
};

const CFR_RATES: [(i64, i64); 9] = [
    (24_000, 1_001),
    (24, 1),
    (25, 1),
    (30_000, 1_001),
    (30, 1),
    (48, 1),
    (50, 1),
    (60_000, 1_001),
    (60, 1),
];

/// Übereinstimmung der Quell-PTS mit dem Raster der angegebenen Quellrate.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum StreamTiming {
    /// Die Quellrate fehlt oder nur ein Zeitstempel liegt vor.
    Unknown,
    /// Alle PTS liegen höchstens einen Quelltick vom Sollzeitpunkt entfernt.
    Regular,
    /// Mindestens ein PTS weicht um mehr als einen Quelltick ab.
    Irregular,
}

/// Folge der Wiederholungslängen im ausgewählten Inhalt.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum RepeatCadence {
    /// Die vollständigen Framegruppen belegen keines der bekannten Muster.
    Unproven,
    /// Jede vollständige Gruppe umfasst zwei Quellframes.
    TwoToOne,
    /// Vollständige Gruppen umfassen abwechselnd zwei und drei Quellframes.
    TwoThree,
}

/// Inhaltsrhythmus der aktiven Vollfenster mit mindestens drei Änderungen.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum ContentRhythm {
    /// Es gibt keine aktiven Vollfenster.
    Unknown,
    /// Mindestens 90 % liegen höchstens 1 fps vom eindeutigen Modus entfernt.
    Stable,
    /// Nahe beieinanderliegende Werte teilen sich den Modus.
    Ambiguous,
    /// Die aktiven Werte verteilen sich über wechselnde Raten.
    Variable,
}

/// Empfehlung für die Ausgabe auf Basis des beobachteten Inhalts.
#[derive(Clone, Debug, Eq, PartialEq)]
pub enum Recommendation {
    /// Weniger als drei aktive volle Sekunden.
    InsufficientActivity,
    /// Schwankender Inhalt. Zeitpunkte per VFR erhalten.
    Vfr,
    /// Eindeutige CFR-Rate als exakter Bruch in Frames pro Sekunde.
    Cfr(Rate),
    /// CFR-Raten im Toleranzbereich bei unsicherer Entscheidung.
    Alternatives(Vec<Rate>),
    /// Keine der CFR-Raten liegt im Toleranzbereich.
    NoMatchingRate,
}

/// Getrennte Beurteilung von Stream-Timing, Wiederholungen und Inhaltsrhythmus.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct CadenceAssessment {
    /// Zeitraster der Quellframes.
    pub stream_timing: StreamTiming,
    /// Wiederholungsmuster der Schwellwertauswahl.
    pub repeat_cadence: RepeatCadence,
    /// Stabilität der gemessenen Änderungen pro Sekunde.
    pub content_rhythm: ContentRhythm,
    /// Ausgabeempfehlung oder Alternativen.
    pub recommendation: Recommendation,
}

/// Beurteilt die Auswahl anhand der optionalen Quellrate in Frames pro Sekunde.
/// Meldet einen Überlauf beim exakten Rastervergleich oder beim Halbieren der Rate.
pub fn assess(
    analysis: &Analysis<'_>,
    source_rate: Option<Rate>,
) -> Result<CadenceAssessment, TimeError> {
    let stream_timing = stream_timing(analysis.samples(), source_rate)?;
    let repeat_cadence = repeat_cadence(analysis.selected(), analysis.samples().len());
    let active_count = analysis.active_rates().count();
    let within_one = |mode: usize| {
        let close = analysis
            .active_rates()
            .filter(|&fps| fps.abs_diff(mode) <= 1)
            .count();
        close as u128 * 10 >= active_count as u128 * 9
    };
    let modes = match analysis.dominant() {
        Dominant::None => &[],
        Dominant::Unique(mode) => std::slice::from_ref(mode),
        Dominant::Tie(modes) => modes.as_slice(),
    };
    let content_rhythm = match modes {
        [] => ContentRhythm::Unknown,
        [mode] if within_one(*mode) => ContentRhythm::Stable,
        [_, _, ..] if modes.iter().copied().any(within_one) => ContentRhythm::Ambiguous,
        _ => ContentRhythm::Variable,
    };

    let recommendation = if active_count < 3 {
        Recommendation::InsufficientActivity
    } else if content_rhythm == ContentRhythm::Variable {
        Recommendation::Vfr
    } else if content_rhythm == ContentRhythm::Stable
        && stream_timing == StreamTiming::Regular
        && repeat_cadence == RepeatCadence::TwoToOne
        && let Some(rate) = source_rate
    {
        Recommendation::Cfr(half(rate)?)
    } else {
        let candidates = candidate_rates(modes)?;
        match candidates.as_slice() {
            [] => Recommendation::NoMatchingRate,
            [rate] if content_rhythm == ContentRhythm::Stable => Recommendation::Cfr(*rate),
            _ => Recommendation::Alternatives(candidates),
        }
    };
    Ok(CadenceAssessment {
        stream_timing,
        repeat_cadence,
        content_rhythm,
        recommendation,
    })
}

fn stream_timing(samples: &[FrameSample], rate: Option<Rate>) -> Result<StreamTiming, TimeError> {
    let (Some(rate), [first, _, ..]) = (rate, samples) else {
        return Ok(StreamTiming::Unknown);
    };
    let (rate_num, rate_den) = rate.parts();
    let (time_num, time_den) = first.pts.time_base().seconds_per_tick().parts();
    let period_num = i128::from(rate_den) * i128::from(time_den);
    let period_den = i128::from(rate_num) * i128::from(time_num);
    for (index, sample) in samples.iter().enumerate().skip(1) {
        let expected = (index as i128)
            .checked_mul(period_num)
            .ok_or(TimeError::Overflow)?;
        let actual = i128::from(sample.pts.pts()) - i128::from(first.pts.pts());
        // Bei einem nicht ganzzahligen Soll-PTS sind Boden und Decke zulässig.
        // Genau ein Tick Abstand passt nur bei einem ganzzahligen Soll-PTS.
        let distance = actual - expected / period_den;
        if !(0..=1).contains(&distance) && (distance != -1 || expected % period_den != 0) {
            return Ok(StreamTiming::Irregular);
        }
    }
    Ok(StreamTiming::Regular)
}

fn repeat_cadence(selected: &[usize], sample_count: usize) -> RepeatCadence {
    if selected.len() < 4 {
        return RepeatCadence::Unproven;
    }
    // Erste und letzte Gruppe können an den sichtbaren Grenzen abgeschnitten sein.
    let first = selected[1];
    let last = sample_count - selected[selected.len() - 1];
    let inner = selected[1..].windows(2).map(|pair| pair[1] - pair[0]);
    if first <= 2 && last <= 2 && inner.clone().all(|length| length == 2) {
        return RepeatCadence::TwoToOne;
    }

    let mut expected = selected[2] - selected[1];
    if !matches!(expected, 2 | 3) || first > 5 - expected {
        return RepeatCadence::Unproven;
    }
    for length in inner {
        if length != expected {
            return RepeatCadence::Unproven;
        }
        expected = 5 - expected;
    }
    if last <= expected {
        RepeatCadence::TwoThree
    } else {
        RepeatCadence::Unproven
    }
}

fn half(rate: Rate) -> Result<Rate, TimeError> {
    let (num, den) = rate.parts();
    if num % 2 == 0 {
        Rate::new(num / 2, den)
    } else {
        Rate::new(num, den.checked_mul(2).ok_or(TimeError::Overflow)?)
    }
}

fn candidate_rates(modes: &[usize]) -> Result<Vec<Rate>, TimeError> {
    CFR_RATES
        .iter()
        .copied()
        .filter(|&(num, den)| {
            modes.iter().any(|&mode| {
                (i128::from(num) - mode as i128 * i128::from(den)).abs() * 2 <= i128::from(den)
            })
        })
        .map(|(num, den)| Rate::new(num, den))
        .collect()
}
