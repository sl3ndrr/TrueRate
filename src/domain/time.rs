//! Exakte Zeitrechnung für ganzzahlige Präsentationszeitstempel.

use std::cmp::Ordering;

/// Fehler bei der Übernahme oder Verarbeitung von Zeitdaten.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum TimeError {
    /// Zähler und Nenner müssen beide positiv sein.
    NonPositiveRatio,
    /// Das Ergebnis liegt außerhalb des darstellbaren Bereichs.
    Overflow,
    /// Der Zeitpunkt liegt zwischen zwei Ticks der Zielbasis.
    InexactConversion,
    /// Das exklusive Ende liegt am oder vor dem Start.
    InvalidSpan,
}

/// Positiver, vollständig gekürzter Bruch.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct Rate {
    numerator: i64,
    denominator: i64,
}

impl Rate {
    /// Prüft und kürzt einen Bruch aus externen Daten.
    pub fn new(numerator: i64, denominator: i64) -> Result<Self, TimeError> {
        if numerator <= 0 || denominator <= 0 {
            return Err(TimeError::NonPositiveRatio);
        }
        let divisor = gcd(i128::from(numerator), i128::from(denominator));
        Ok(Self {
            numerator: as_i64(i128::from(numerator) / divisor)?,
            denominator: as_i64(i128::from(denominator) / divisor)?,
        })
    }

    /// Gibt den gekürzten Zähler und Nenner zurück.
    pub fn parts(self) -> (i64, i64) {
        (self.numerator, self.denominator)
    }
}

/// Sekunden pro Tick als gekürzter Bruch.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct TimeBase(Rate);

impl TimeBase {
    /// Erstellt die Zeitbasis aus dem Bruch Sekunden pro Tick.
    pub fn new(numerator: i64, denominator: i64) -> Result<Self, TimeError> {
        Rate::new(numerator, denominator).map(Self)
    }

    /// Gibt die Sekunden pro Tick als gekürzten Bruch zurück.
    pub fn seconds_per_tick(self) -> Rate {
        self.0
    }
}

/// Ganzzahliger Präsentationszeitstempel mit Zeitbasis.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct Stamp {
    pts: i64,
    time_base: TimeBase,
}

impl Stamp {
    /// Erstellt einen Zeitstempel. Jeder `i64`-PTS ist zulässig.
    pub fn new(pts: i64, time_base: TimeBase) -> Self {
        Self { pts, time_base }
    }

    /// Gibt den unveränderten PTS in Ticks zurück.
    pub fn pts(self) -> i64 {
        self.pts
    }

    /// Gibt die Zeitbasis des PTS zurück.
    pub fn time_base(self) -> TimeBase {
        self.time_base
    }

    /// Rechnet den Zeitpunkt exakt in ganzzahlige Ticks der Zielbasis um.
    pub fn rescale_exact(self, target: TimeBase) -> Result<Self, TimeError> {
        let (source_num, source_den) = self.time_base.0.parts();
        let (target_num, target_den) = target.0.parts();
        let mut divisor = multiply(i128::from(source_den), i128::from(target_num))?;
        let mut factors = [
            i128::from(self.pts),
            i128::from(source_num),
            i128::from(target_den),
        ];
        for factor in &mut factors {
            // Die Faktoren stammen aus i64 und ihr Betrag passt in i128.
            let common = gcd(factor.abs(), divisor);
            *factor /= common;
            divisor /= common;
        }
        if divisor != 1 {
            return Err(TimeError::InexactConversion);
        }
        let pts = factors.into_iter().try_fold(1, multiply)?;
        Ok(Self::new(as_i64(pts)?, target))
    }

    /// Vergleicht Zeitpunkte exakt, auch bei verschiedenen Zeitbasen.
    pub fn compare_time(self, other: Self) -> Result<Ordering, TimeError> {
        let (left_num, left_den) = self.time_base.0.parts();
        let (right_num, right_den) = other.time_base.0.parts();
        let left = multiply(i128::from(self.pts), i128::from(left_num))?;
        let right = multiply(i128::from(other.pts), i128::from(right_num))?;
        let left_den = i128::from(left_den);
        let right_den = i128::from(right_den);

        // Ganze Sekunden zuerst vergleichen, damit nur die Reste
        // mit dem jeweils anderen Nenner multipliziert werden.
        let whole = left.div_euclid(left_den).cmp(&right.div_euclid(right_den));
        if whole != Ordering::Equal {
            return Ok(whole);
        }
        let left_rest = multiply(left.rem_euclid(left_den), right_den)?;
        let right_rest = multiply(right.rem_euclid(right_den), left_den)?;
        Ok(left_rest.cmp(&right_rest))
    }
}

/// Nichtleeres Videozeitintervall mit inklusivem Start und exklusivem Ende.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct VideoSpan {
    start: Stamp,
    end: Stamp,
}

impl VideoSpan {
    /// Erstellt eine Spanne, wenn das Ende zeitlich nach dem Start liegt.
    pub fn new(start: Stamp, end: Stamp) -> Result<Self, TimeError> {
        if start.compare_time(end)? != Ordering::Less {
            return Err(TimeError::InvalidSpan);
        }
        Ok(Self { start, end })
    }

    /// Gibt den inklusiven Start zurück.
    pub fn start(self) -> Stamp {
        self.start
    }

    /// Gibt das exklusive Ende zurück.
    pub fn end(self) -> Stamp {
        self.end
    }
}

fn gcd(mut left: i128, mut right: i128) -> i128 {
    while right != 0 {
        (left, right) = (right, left % right);
    }
    left
}

fn multiply(left: i128, right: i128) -> Result<i128, TimeError> {
    left.checked_mul(right).ok_or(TimeError::Overflow)
}

fn as_i64(value: i128) -> Result<i64, TimeError> {
    i64::try_from(value).map_err(|_| TimeError::Overflow)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn preserves_60000_over_1001_and_reduces_multiples() {
        let rate = Rate::new(60_000, 1_001).unwrap();
        assert_eq!(rate.parts(), (60_000, 1_001));
        assert_eq!(Rate::new(120_000, 2_002), Ok(rate));
        assert_eq!(TimeBase::new(2_002, 120_000), TimeBase::new(1_001, 60_000));
    }

    #[test]
    fn rejects_nonpositive_ratios() {
        for (num, den) in [(0, 0), (0, 1), (1, 0), (-1, 1), (1, -1), (-1, -1)] {
            assert_eq!(Rate::new(num, den), Err(TimeError::NonPositiveRatio));
            assert_eq!(TimeBase::new(num, den), Err(TimeError::NonPositiveRatio));
        }
    }

    #[test]
    fn rescales_exactly_without_rounding_negative_pts() {
        let source = TimeBase::new(1_001, 60_000).unwrap();
        let target = TimeBase::new(1, 90_000).unwrap();
        let stamp = Stamp::new(-2, source);
        let converted = stamp.rescale_exact(target).unwrap();
        assert_eq!(converted.pts(), -3_003);
        assert_eq!(converted.time_base(), target);
        assert_eq!(converted.rescale_exact(source), Ok(stamp));
        assert_eq!(
            Stamp::new(-1, source).rescale_exact(target),
            Err(TimeError::InexactConversion)
        );
    }

    #[test]
    fn checks_intermediate_and_output_overflow() {
        let max = i64::MAX;
        let second = TimeBase::new(1, 1).unwrap();
        let coarse = TimeBase::new(max, 1).unwrap();
        let fine = TimeBase::new(1, max).unwrap();
        let stamp = Stamp::new(max, coarse);
        assert_eq!(stamp.rescale_exact(second), Err(TimeError::Overflow));
        assert_eq!(stamp.rescale_exact(fine), Err(TimeError::Overflow));
        assert_eq!(
            Stamp::new(0, coarse).rescale_exact(fine),
            Ok(Stamp::new(0, fine))
        );
        let extreme = Stamp::new(i64::MIN, TimeBase::new(max, max - 1).unwrap());
        assert_eq!(extreme.rescale_exact(extreme.time_base()), Ok(extreme));
        assert_eq!(
            extreme.compare_time(Stamp::new(i64::MIN, coarse)),
            Ok(Ordering::Greater)
        );
    }

    #[test]
    fn validates_spans_with_mixed_bases_and_negative_start() {
        let halves = TimeBase::new(1, 2).unwrap();
        let quarters = TimeBase::new(1, 4).unwrap();
        let start = Stamp::new(-1, halves);
        let end = Stamp::new(-1, quarters);
        let span = VideoSpan::new(start, end).unwrap();
        assert_eq!(span.start(), start);
        assert_eq!(span.end(), end);
        assert_eq!(VideoSpan::new(end, start), Err(TimeError::InvalidSpan));
        assert_eq!(VideoSpan::new(start, start), Err(TimeError::InvalidSpan));
        assert_eq!(
            VideoSpan::new(start, Stamp::new(-2, quarters)),
            Err(TimeError::InvalidSpan)
        );
    }
}
