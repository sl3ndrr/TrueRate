//! Messung und Bewertung der Grauwertdifferenz benachbarter Frames.

use std::num::NonZeroUsize;

use super::time::Stamp;

/// Fehler beim Vergleich zweier Gray8-Frames.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum DiffError {
    /// Die Pixelarrays sind leer oder unterschiedlich lang.
    InvalidPixelCount,
    /// Die Summe passt nicht in `u64`.
    Overflow,
}

/// Summiert die absoluten Grauwertdifferenzen zweier gleich großer, nichtleerer
/// Gray8-Arrays. Meldet eine ungültige Länge oder einen Summenüberlauf.
pub fn sum_abs_diff(previous: &[u8], current: &[u8]) -> Result<u64, DiffError> {
    if previous.is_empty() || previous.len() != current.len() {
        return Err(DiffError::InvalidPixelCount);
    }

    previous
        .iter()
        .zip(current)
        .try_fold(0_u64, |sum, (&a, &b)| {
            sum.checked_add(u64::from(a.abs_diff(b)))
                .ok_or(DiffError::Overflow)
        })
}

/// Gespeicherter Messwert eines Frames für die erneute Schwellwertauswertung.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct FrameSample {
    /// Unveränderter Präsentationszeitstempel in der Quellzeitbasis.
    pub pts: Stamp,
    /// Summe der absoluten Grauwertdifferenzen zum unmittelbaren Vorgänger.
    /// Beim ersten Frame kann die Summe fehlen.
    pub difference: Option<u64>,
}

/// Inklusive Duplikatschwelle in Hundertsteln einer Graustufe pro Pixel.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct Threshold(u32);

impl Threshold {
    /// Fein / Gaming (0,25 Graustufen pro Pixel).
    pub const FINE: Self = Self(25);
    /// Standard (0,75 Graustufen pro Pixel).
    pub const STANDARD: Self = Self(75);
    /// Aggressiv / Bildschirmaufnahme (1,50 Graustufen pro Pixel).
    pub const AGGRESSIVE: Self = Self(150);

    /// Erstellt eine Schwelle in Hundertsteln einer Graustufe pro Pixel.
    pub const fn from_hundredths(value: u32) -> Self {
        Self(value)
    }

    /// Liefert die Schwelle in Hundertsteln einer Graustufe pro Pixel.
    pub const fn hundredths(self) -> u32 {
        self.0
    }

    /// Prüft eine Differenzsumme für die gemeinsame, positive Pixelzahl.
    pub fn is_duplicate(self, sum: u64, pixel_count: NonZeroUsize) -> bool {
        u128::from(sum) * 100 <= u128::from(self.0) * pixel_count.get() as u128
    }
}
