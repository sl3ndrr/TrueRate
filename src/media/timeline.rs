//! Verknüpft Differenzsummen mit den Präsentationszeitpunkten des Decoders.

use std::{
    io::{self, BufRead},
    sync::atomic::AtomicBool,
};

use crate::domain::{
    diff::FrameSample,
    media::StreamInfo,
    time::{Stamp, TimeBase},
};

use super::raw::check_cancelled;

/// Beleg für die Übereinstimmung der Analyse-PTS mit den Quell-PTS.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum OriginalPts {
    /// Jede Zeile wurde durch den zugehörigen Eingangs-PTS bestätigt.
    Verified,
    /// Mindestens ein Eingangs-PTS fehlt. Paketdaten können ihn bestätigen.
    Missing,
    /// Mindestens ein vorhandener Eingangs-PTS widerspricht der Analyse.
    Conflict,
}

/// Gepaarte Messwerte und der Befund zu ihren Eingangs-PTS.
#[derive(Debug)]
pub struct Timeline {
    /// Messwerte in Präsentationsreihenfolge und in der Eingangszeitbasis.
    pub samples: Vec<FrameSample>,
    /// Beleg aus den Eingangs-PTS der Timing-Datei.
    pub original_pts: OriginalPts,
}

/// Liest genau eine lückenlose Timing-Zeile je Messwert ab Index 0.
/// Meldet Formatfehler, nicht exakt umrechenbare oder nicht steigende PTS,
/// eine abweichende Zeilenzahl und Abbruch als Fehler.
pub fn read_timing(
    mut input: impl BufRead,
    sums: &[Option<u32>],
    base: TimeBase,
    cancelled: &AtomicBool,
) -> io::Result<Timeline> {
    if sums.is_empty() {
        return Err(invalid("Keine Messwerte für die Timing-Datei."));
    }
    let mut samples: Vec<FrameSample> = Vec::with_capacity(sums.len());
    let mut original_pts = OriginalPts::Verified;
    let mut line = String::new();
    for (index, &sum) in sums.iter().enumerate() {
        check_cancelled(cancelled)?;
        line.clear();
        input.read_line(&mut line)?;
        let mut words = line.split_whitespace();
        let [Some(n), Some(pts), Some(tb), Some(ptsi), Some(tbi), None] =
            std::array::from_fn(|_| words.next())
        else {
            return Err(invalid(format!(
                "Ungültige oder fehlende Timing-Zeile für Frame {index}."
            )));
        };
        if n.parse::<usize>().ok() != Some(index) {
            return Err(invalid(format!(
                "Unerwarteter Timing-Index für Frame {index}."
            )));
        }
        let stamp = timestamp(pts, tb, base).ok_or_else(|| {
            invalid(format!(
                "Ungültiger oder nicht exakt darstellbarer PTS für Frame {index}."
            ))
        })?;
        if samples
            .last()
            .is_some_and(|last| last.pts.pts() >= stamp.pts())
        {
            return Err(invalid(format!(
                "PTS steigt bei Frame {index} nicht strikt."
            )));
        }
        let missing = tbi == "0/1" && matches!(ptsi.parse::<i64>(), Ok(i64::MAX | i64::MIN));
        if missing {
            if original_pts == OriginalPts::Verified {
                original_pts = OriginalPts::Missing;
            }
        } else if timestamp(ptsi, tbi, base) != Some(stamp) {
            original_pts = OriginalPts::Conflict;
        }
        samples.push(FrameSample {
            pts: stamp,
            difference: sum.map(u64::from),
        });
    }
    line.clear();
    if input.read_line(&mut line)? != 0 {
        return Err(invalid(
            "Die Timing-Datei enthält mehr Zeilen als Videoframes.",
        ));
    }
    Ok(Timeline {
        samples,
        original_pts,
    })
}

pub(crate) fn valid_pts(value: i64) -> bool {
    !matches!(value, i64::MIN | i64::MAX)
}

fn timestamp(pts: &str, tb: &str, base: TimeBase) -> Option<Stamp> {
    let (a, b) = tb.split_once('/')?;
    let time_base = TimeBase::new(a.parse().ok()?, b.parse().ok()?).ok()?;
    let pts = pts.parse().ok().filter(|&value| valid_pts(value))?;
    let stamp = Stamp::new(pts, time_base).rescale_exact(base).ok()?;
    valid_pts(stamp.pts()).then_some(stamp)
}

pub(crate) fn stream_end(stream: &StreamInfo, first: Stamp, last: Stamp) -> Option<Stamp> {
    let start = stream.start_pts.filter(|&value| value == first.pts())?;
    let duration = stream.duration_ts.filter(|&duration| duration > 0)?;
    let end = start
        .checked_add(duration)
        .filter(|&end| valid_pts(end) && end > last.pts())?;
    Some(Stamp::new(end, last.time_base()))
}

pub(crate) fn preview_end(samples: &[FrameSample]) -> Option<Stamp> {
    let last = samples.last()?.pts;
    let mut deltas: Vec<_> = samples[samples.len().saturating_sub(33)..]
        .windows(2)
        .filter_map(|pair| pair[1].pts.pts().checked_sub(pair[0].pts.pts()))
        .filter(|&delta| delta > 0)
        .collect();
    deltas.sort_unstable();
    let upper = *deltas.get(deltas.len() / 2)?;
    let median = if deltas.len().is_multiple_of(2) {
        let lower = deltas[deltas.len() / 2 - 1];
        lower + (upper - lower) / 2
    } else {
        upper
    };
    last.pts()
        .checked_add(median)
        .filter(|&end| valid_pts(end))
        .map(|end| Stamp::new(end, last.time_base()))
}

fn invalid(message: impl Into<String>) -> io::Error {
    io::Error::new(io::ErrorKind::InvalidData, message.into())
}

#[cfg(test)]
mod tests {
    use super::*;

    const STAMPS: &str = "0 10 1/100 20 1/200\n1 12 1/100 24 1/200\n2 14 1/100 28 1/200\n";

    fn timing(text: &str) -> io::Result<Timeline> {
        read_timing(
            text.as_bytes(),
            &[None, Some(0), Some(2)],
            TimeBase::new(1, 100).unwrap(),
            &AtomicBool::new(false),
        )
    }

    #[test]
    fn timing_requires_a_complete_strictly_increasing_exact_sequence() {
        assert_eq!(timing(STAMPS).unwrap().original_pts, OriginalPts::Verified);
        for invalid in [
            STAMPS.lines().take(2).collect::<Vec<_>>().join("\n"),
            STAMPS.replace("2 14", "3 14"),
            STAMPS.replace("2 14", "2 11"),
            STAMPS.replace("2 14", "2 12"),
            STAMPS.replace("14 1/100", "14 1/101"),
            STAMPS.replace("14 1/100", "-9223372036854775808 1/100"),
            format!("{STAMPS}\n"),
        ] {
            assert_eq!(
                timing(&invalid).unwrap_err().kind(),
                io::ErrorKind::InvalidData
            );
        }
        assert_eq!(
            timing(&STAMPS.replace("28 1/200", "9223372036854775807 0/1"))
                .unwrap()
                .original_pts,
            OriginalPts::Missing
        );
        assert_eq!(
            timing(&STAMPS.replace("28 1/200", "30 1/200"))
                .unwrap()
                .original_pts,
            OriginalPts::Conflict
        );
    }
}
