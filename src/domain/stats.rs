//! Auswahl neuer Frames und zeitbasierte Kennzahlen.

use std::{cmp::Ordering, collections::BTreeMap, num::NonZeroUsize};

use super::{
    diff::{FrameSample, Threshold},
    time::{Stamp, TimeError, VideoSpan},
};

/// Fehler bei der Auswertung gespeicherter Messwerte.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum AnalysisError {
    /// Es wurden keine Frames übergeben.
    NoSamples,
    /// Die gemeinsame Pixelzahl ist null.
    NoPixels,
    /// Das exklusive sichtbare Videoende fehlt.
    MissingEnd,
    /// Eine Differenzsumme nach dem ersten Frame fehlt.
    MissingDifference(usize),
    /// Die Differenzsumme ist für die Pixelzahl zu groß.
    InvalidDifference(usize),
    /// Die PTS der Frames verwenden verschiedene Zeitbasen.
    MixedTimeBases,
    /// Ein PTS liegt vor dem PTS des Vorgängers.
    UnorderedPts,
    /// Ein Frame liegt am oder hinter dem exklusiven Videoende.
    FrameOutsideSpan,
    /// Ein Zeitintervall ist ungültig oder rechnerisch nicht darstellbar.
    Time(TimeError),
    /// Die Zahl der Sekundenfenster ist zu groß für den verfügbaren Speicher.
    TooManyWindows,
}

/// Fenster ab dem ersten PTS. Der Vektorindex ist der Startoffset in Sekunden.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct SecondWindow {
    /// Zahl ausgewählter Frames im halboffenen Fenster.
    pub changes: usize,
    /// Sichtbare Fensterdauer in Sekunden.
    pub duration_seconds: f64,
    /// Änderungen pro Sekunde, bezogen auf die sichtbare Fensterdauer.
    pub fps: f64,
}

/// Häufigster ganzzahliger FPS-Wert unter aktiven Vollfenstern.
#[derive(Clone, Debug, Eq, PartialEq)]
pub enum Dominant {
    /// Es gibt kein Vollfenster mit mindestens drei Änderungen.
    None,
    /// Eindeutiger Modus in Änderungen pro Sekunde.
    Unique(usize),
    /// Gleich häufige Modi in aufsteigender Reihenfolge.
    Tie(Vec<usize>),
}

/// Auswertung einer Schwellwertwahl mit Bezug auf die unveränderten Messwerte.
#[derive(Clone, Debug, PartialEq)]
pub struct Analysis<'a> {
    samples: &'a [FrameSample],
    selected: Vec<usize>,
    windows: Vec<SecondWindow>,
    full_seconds: usize,
    dominant: Dominant,
    /// Sichtbare Videospanne ab dem ersten Frame bis zum exklusiven Ende.
    pub span: VideoSpan,
    /// Sichtbare Dauer D in Sekunden.
    pub duration_seconds: f64,
    /// Anzahl aller Frames N.
    pub n: usize,
    /// Anzahl ausgewählter Frames K.
    pub k: usize,
    /// Effektive Bildrate K/D in Frames pro Sekunde.
    pub effective_fps: f64,
    /// Duplikatanteil 100 × (N − K) / N in Prozent.
    pub duplicate_percent: f64,
    /// Kleinster Wert voller Sekunden in Änderungen pro Sekunde.
    pub min_fps: Option<usize>,
    /// Größter Wert voller Sekunden in Änderungen pro Sekunde.
    pub max_fps: Option<usize>,
}

impl<'a> Analysis<'a> {
    /// Liefert die gespeicherten Messwerte in Präsentationsreihenfolge.
    pub fn samples(&self) -> &'a [FrameSample] {
        self.samples
    }

    /// Liefert die nullbasierten Indizes der ausgewählten Frames.
    pub fn selected(&self) -> &[usize] {
        &self.selected
    }

    /// Liefert alle Fenster in Zeitreihenfolge, einschließlich Teilfenster am Ende.
    pub fn windows(&self) -> &[SecondWindow] {
        &self.windows
    }

    /// Liefert den Modus oder Gleichstand der aktiven Vollfenster.
    pub fn dominant(&self) -> &Dominant {
        &self.dominant
    }

    pub(super) fn active_rates(&self) -> impl Iterator<Item = usize> + '_ {
        active_rates(&self.windows[..self.full_seconds])
    }
}

/// Bewertet Messwerte ab dem ersten PTS bis zum exklusiven Videoende.
/// Die Frames teilen eine Zeitbasis und liegen in Präsentationsreihenfolge.
/// Meldet fehlende oder ungültige Messwerte, Zeitdaten oder Fenstergrößen.
pub fn analyze(
    samples: &[FrameSample],
    pixel_count: usize,
    threshold: Threshold,
    end: Option<Stamp>,
) -> Result<Analysis<'_>, AnalysisError> {
    let first = samples.first().ok_or(AnalysisError::NoSamples)?.pts;
    let pixel_count = NonZeroUsize::new(pixel_count).ok_or(AnalysisError::NoPixels)?;
    let end = end.ok_or(AnalysisError::MissingEnd)?;
    let span = VideoSpan::new(first, end).map_err(AnalysisError::Time)?;
    let (time_num, time_den) = first.time_base().seconds_per_tick().parts();
    let (time_num, time_den) = (i128::from(time_num), i128::from(time_den));

    let mut selected = vec![0];
    let mut previous = first;
    for (index, sample) in samples.iter().enumerate().skip(1) {
        if sample.pts.time_base() != first.time_base() {
            return Err(AnalysisError::MixedTimeBases);
        }
        if sample.pts.pts() < previous.pts() {
            return Err(AnalysisError::UnorderedPts);
        }
        previous = sample.pts;
        let sum = sample
            .difference
            .ok_or(AnalysisError::MissingDifference(index))?;
        if u128::from(sum) > 255 * pixel_count.get() as u128 {
            return Err(AnalysisError::InvalidDifference(index));
        }
        if !threshold.is_duplicate(sum, pixel_count) {
            selected.push(index);
        }
    }
    if previous.compare_time(end).map_err(AnalysisError::Time)? != Ordering::Less {
        return Err(AnalysisError::FrameOutsideSpan);
    }

    let (full_seconds, partial_seconds) = visible_seconds(span)?;
    let window_count = full_seconds
        .checked_add(usize::from(partial_seconds.is_some()))
        .ok_or(AnalysisError::TooManyWindows)?;
    let mut windows = Vec::new();
    windows
        .try_reserve_exact(window_count)
        .map_err(|_| AnalysisError::TooManyWindows)?;
    windows.resize(
        full_seconds,
        SecondWindow {
            changes: 0,
            duration_seconds: 1.0,
            fps: 0.0,
        },
    );
    if let Some(duration_seconds) = partial_seconds {
        windows.push(SecondWindow {
            changes: 0,
            duration_seconds,
            fps: 0.0,
        });
    }
    for &index in &selected {
        let ticks = i128::from(samples[index].pts.pts()) - i128::from(first.pts());
        // PTS und Ende wurden geprüft. Der Offset liegt in einem vorhandenen Fenster.
        let second = (ticks * time_num / time_den) as usize;
        windows[second].changes += 1;
    }
    for window in &mut windows {
        window.fps = window.changes as f64 / window.duration_seconds;
    }

    let full_windows = &windows[..full_seconds];
    let min_fps = full_windows.iter().map(|window| window.changes).min();
    let max_fps = full_windows.iter().map(|window| window.changes).max();
    let dominant = mode(active_rates(full_windows));
    let duration_seconds = full_seconds as f64 + partial_seconds.unwrap_or(0.0);
    let n = samples.len();
    let k = selected.len();
    Ok(Analysis {
        samples,
        n,
        k,
        selected,
        windows,
        full_seconds,
        dominant,
        span,
        duration_seconds,
        effective_fps: k as f64 / duration_seconds,
        duplicate_percent: 100.0 * (n - k) as f64 / n as f64,
        min_fps,
        max_fps,
    })
}

fn visible_seconds(span: VideoSpan) -> Result<(usize, Option<f64>), AnalysisError> {
    let scaled = |stamp: Stamp| {
        let (num, den) = stamp.time_base().seconds_per_tick().parts();
        (i128::from(stamp.pts()) * i128::from(num), i128::from(den))
    };
    let (start, start_den) = scaled(span.start());
    let (end, end_den) = scaled(span.end());
    // Ganze Sekunden getrennt halten. Die Produkte der i64-Faktoren passen in i128.
    let whole = end.div_euclid(end_den) - start.div_euclid(start_den);
    let denominator = start_den * end_den;
    let fraction = end.rem_euclid(end_den) * start_den - start.rem_euclid(start_den) * end_den;
    let full = usize::try_from(whole + fraction.div_euclid(denominator))
        .map_err(|_| AnalysisError::TooManyWindows)?;
    let remainder = fraction.rem_euclid(denominator);
    let partial = (remainder != 0).then(|| remainder as f64 / denominator as f64);
    Ok((full, partial))
}

fn active_rates(windows: &[SecondWindow]) -> impl Iterator<Item = usize> + '_ {
    windows
        .iter()
        .map(|window| window.changes)
        .filter(|&changes| changes >= 3)
}

fn mode(rates: impl Iterator<Item = usize>) -> Dominant {
    let mut counts = BTreeMap::<_, usize>::new();
    for rate in rates {
        *counts.entry(rate).or_default() += 1;
    }
    let Some(max_count) = counts.values().copied().max() else {
        return Dominant::None;
    };
    let modes: Vec<_> = counts
        .into_iter()
        .filter_map(|(rate, count)| (count == max_count).then_some(rate))
        .collect();
    match modes.as_slice() {
        [rate] => Dominant::Unique(*rate),
        _ => Dominant::Tie(modes),
    }
}
