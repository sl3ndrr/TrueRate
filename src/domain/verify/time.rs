use std::cmp::Ordering;

use crate::domain::time::{Rate, Stamp};

use super::{Check, invalid};

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) struct Time(i128, i128);

impl Time {
    pub fn seconds(self) -> f64 {
        self.0 as f64 / self.1 as f64
    }

    pub fn from_stamp(stamp: Stamp) -> Self {
        let (num, den) = stamp.time_base().seconds_per_tick().parts();
        Self::reduce(i128::from(stamp.pts()) * i128::from(num), i128::from(den))
    }

    pub fn fraction(num: i64, den: i64) -> Self {
        Self::reduce(num.into(), den.into())
    }

    pub fn rate(value: Rate) -> Self {
        let (num, den) = value.parts();
        Self::fraction(num, den)
    }

    fn reduce(num: i128, den: i128) -> Self {
        let divisor = gcd(num.rem_euclid(den), den);
        Self(num / divisor, den / divisor)
    }

    pub fn add(self, other: Self) -> Check<Self> {
        self.combine(other, i128::checked_add)
    }

    pub fn sub(self, other: Self) -> Check<Self> {
        self.combine(other, i128::checked_sub)
    }

    fn combine(self, other: Self, op: fn(i128, i128) -> Option<i128>) -> Check<Self> {
        let divisor = gcd(self.1, other.1);
        let left = checked(self.0.checked_mul(other.1 / divisor))?;
        let right = checked(other.0.checked_mul(self.1 / divisor))?;
        let num = checked(op(left, right))?;
        let den = checked(self.1.checked_mul(other.1 / divisor))?;
        Ok(Self::reduce(num, den))
    }

    pub fn half(self) -> Check<Self> {
        Ok(Self::reduce(self.0, checked(self.1.checked_mul(2))?))
    }

    pub fn distance(self, other: Self) -> Check<Self> {
        let delta = self.sub(other)?;
        Ok(Self(checked(delta.0.checked_abs())?, delta.1))
    }

    pub fn compare(self, other: Self) -> Check<Ordering> {
        let whole = self.0.div_euclid(self.1).cmp(&other.0.div_euclid(other.1));
        if whole != Ordering::Equal {
            return Ok(whole);
        }
        let divisor = gcd(self.1, other.1);
        let left = checked(self.0.rem_euclid(self.1).checked_mul(other.1 / divisor))?;
        let right = checked(other.0.rem_euclid(other.1).checked_mul(self.1 / divisor))?;
        Ok(left.cmp(&right))
    }
}

fn checked(value: Option<i128>) -> Check<i128> {
    value.ok_or_else(|| invalid("Zeitwert außerhalb des prüfbaren Bereichs."))
}

fn gcd(mut left: i128, mut right: i128) -> i128 {
    while right != 0 {
        (left, right) = (right, left % right);
    }
    left
}
