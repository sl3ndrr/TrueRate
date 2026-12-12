//! Rationale Vergleiche der gemessenen Ausgabe mit dem Exportplan.

mod audio;
mod format;
mod time;

use std::{cmp::Ordering, io};

use crate::domain::{
    diff::FrameSample,
    media::{MediaInfo, VideoStream},
    plan::ExportPlan,
    time::{Stamp, TimeBase},
};

pub(crate) use audio::{AudioPacket, AudioTrack, compare_audio};
pub(crate) use format::{known, pixel_format, sensitive_side_data, video_properties};
pub(crate) use time::Time;

pub(crate) type Check<T> = io::Result<T>;

pub(crate) fn invalid(message: impl Into<String>) -> io::Error {
    io::Error::new(io::ErrorKind::InvalidData, message.into())
}

#[derive(Clone, Copy)]
pub(crate) struct Bounds {
    pub start: Time,
    pub end: Time,
}

impl Bounds {
    pub fn duration(self) -> Check<Time> {
        self.end.sub(self.start)
    }

    pub fn include(&mut self, other: Self) -> Check<()> {
        if other.start.compare(self.start)? == Ordering::Less {
            self.start = other.start;
        }
        if other.end.compare(self.end)? == Ordering::Greater {
            self.end = other.end;
        }
        Ok(())
    }
}

pub(crate) fn near(actual: Time, expected: Time, tolerance: Time) -> Check<bool> {
    Ok(actual.distance(expected)?.compare(tolerance)? != Ordering::Greater)
}

pub(crate) struct VideoCheck<'a> {
    plan: &'a ExportPlan,
    output_base: TimeBase,
    pub source: Bounds,
    pub limit: Time,
}

impl<'a> VideoCheck<'a> {
    pub fn new(
        plan: &'a ExportPlan,
        samples: &[FrameSample],
        end: Stamp,
        output_base: TimeBase,
        check_stop: impl Fn() -> Check<()>,
    ) -> Check<Self> {
        let (Some(first), Some(last)) = (samples.first(), samples.last()) else {
            return Err(invalid("Die geprüften Quellbilder fehlen."));
        };
        let source = Bounds {
            start: Time::from_stamp(first.pts),
            end: Time::from_stamp(end),
        };
        let tail = source.end.sub(Time::from_stamp(last.pts))?;
        let mut min = None::<Time>;
        let mut variable = false;
        for pair in samples.windows(2) {
            check_stop()?;
            let step = Time::from_stamp(pair[1].pts).sub(Time::from_stamp(pair[0].pts))?;
            if let Some(old) = min {
                let order = step.compare(old)?;
                variable |= order != Ordering::Equal;
                if order == Ordering::Less {
                    min = Some(step);
                }
            } else {
                min = Some(step);
            }
        }
        let mut limit = min.unwrap_or(tail);
        if variable && tail.compare(limit)? == Ordering::Less {
            limit = tail;
        }
        if let ExportPlan::Cfr(plan) = plan {
            let (p, q) = plan.rate().parts();
            let step = Time::fraction(q, p);
            if step.compare(limit)? == Ordering::Less {
                limit = step;
            }
        }
        let check = Self {
            plan,
            output_base,
            source,
            limit,
        };
        check.check_span(source, check.expected()?, "geplante Videospanne")?;
        Ok(check)
    }

    pub fn count(&self) -> usize {
        match self.plan {
            ExportPlan::Vfr(vfr) => vfr.kept_pts().len(),
            ExportPlan::Cfr(cfr) => cfr.frames() as usize,
        }
    }

    fn point(&self, index: usize) -> Check<Time> {
        match self.plan {
            ExportPlan::Vfr(vfr) => {
                let stamp = if index == self.count() {
                    let b = vfr.source_base().seconds_per_tick().parts().1;
                    Stamp::new(
                        vfr.end_tick(),
                        TimeBase::new(1, b).expect("positive Zeitbasis"),
                    )
                } else {
                    Stamp::new(vfr.kept_pts()[index], vfr.source_base())
                };
                Ok(Time::from_stamp(stamp))
            }
            ExportPlan::Cfr(cfr) => {
                let ticks = cfr
                    .step_ticks()
                    .checked_mul(index as i64)
                    .and_then(|offset| cfr.start_tick().checked_add(offset))
                    .ok_or_else(|| invalid("CFR-Zeitraster außerhalb des prüfbaren Bereichs."))?;
                Ok(Time::fraction(ticks, cfr.timescale()))
            }
        }
    }

    pub fn expected(&self) -> Check<Bounds> {
        Ok(Bounds {
            start: self.point(0)?,
            end: self.point(self.count())?,
        })
    }

    pub fn half_tick(&self) -> Check<Time> {
        Time::rate(self.output_base.seconds_per_tick()).half()
    }

    pub fn check_point(&self, index: usize, pts: i64) -> Check<Time> {
        let actual = Time::from_stamp(Stamp::new(pts, self.output_base));
        let expected = self.point(index)?;
        let matches = match self.plan {
            ExportPlan::Vfr(_) => actual == expected,
            ExportPlan::Cfr(_) => near(actual, expected, self.half_tick()?)?,
        };
        if !matches {
            return Err(invalid(format!(
                "Videozeitpunkt {} weicht vom Zeitplan ab.",
                index + 1
            )));
        }
        Ok(actual)
    }

    pub fn packet(&self, index: usize, pts: i64, duration: i64) -> Check<()> {
        if index >= self.count() {
            return Err(invalid("Die Ausgabe enthält zusätzliche Videopakete."));
        }
        self.check_point(index, pts)?;
        let end = pts
            .checked_add(duration)
            .filter(|_| duration > 0)
            .ok_or_else(|| invalid("Ungültige Dauer eines sichtbaren Videopakets."))?;
        self.check_point(index + 1, end).map_err(|error| {
            invalid(format!(
                "Dauer von Videopaket {} weicht ab. {error}",
                index + 1
            ))
        })?;
        Ok(())
    }

    pub fn check_span(&self, source: Bounds, target: Bounds, name: &str) -> Check<()> {
        if target
            .duration()?
            .distance(source.duration()?)?
            .compare(self.limit)?
            != Ordering::Less
        {
            return Err(invalid(format!(
                "Die Abweichung für {name} erreicht eine Frameperiode."
            )));
        }
        Ok(())
    }

    pub fn summary(
        &self,
        video: &VideoStream,
        count: usize,
        first: i64,
        end: i64,
    ) -> Check<Bounds> {
        if count != self.count()
            || video
                .info
                .nb_frames
                .is_some_and(|frames| frames != count as u64)
        {
            return Err(invalid(format!(
                "Die Ausgabe enthält {count} Videopakete. Erwartet wurden {}.",
                self.count()
            )));
        }
        let output = Bounds {
            start: self.check_point(0, first)?,
            end: self.check_point(count, end)?,
        };
        if video.info.start_pts.is_some_and(|pts| pts != first)
            || video
                .info
                .duration_ts
                .is_some_and(|duration| end.checked_sub(first) != Some(duration))
        {
            return Err(invalid(
                "Video-Metadaten widersprechen der sichtbaren Paketspanne.",
            ));
        }
        self.check_span(self.source, output, "die Videospanne")?;
        Ok(output)
    }
}

pub(crate) fn check_format_duration(media: &MediaInfo, span: Bounds) -> Check<()> {
    if let Some(us) = media.format_duration_us {
        let value = Time::fraction(
            i64::try_from(us).map_err(|_| invalid("Ungültige Containerdauer."))?,
            1_000_000,
        );
        let precision = Time::fraction(1, 1_000_000);
        // Manche Formate zählen einen positiven Start ab Containerzeit null.
        let positive_start = span.start.compare(Time::fraction(0, 1))? == Ordering::Greater;
        if !near(value, span.duration()?, precision)?
            && !(positive_start && near(value, span.end, precision)?)
        {
            return Err(invalid(
                "Containerdauer widerspricht der geprüften Präsentationsspanne.",
            ));
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use crate::domain::{plan::SourceTimeline, time::Rate};

    use super::*;

    #[test]
    fn cfr_rounds_each_boundary_independently_on_the_output_grid() {
        let source_grid = TimeBase::new(1, 30).unwrap();
        let output_grid = TimeBase::new(1, 1000).unwrap();
        let samples: Vec<_> = (0..6)
            .map(|pts| FrameSample {
                pts: Stamp::new(pts, source_grid),
                difference: None,
            })
            .collect();
        let end = Stamp::new(6, source_grid);
        let source = SourceTimeline::new(&samples, true, Some(end)).unwrap();
        let plan = ExportPlan::Cfr(source.cfr(Rate::new(30, 1).unwrap()).unwrap());
        let check = VideoCheck::new(&plan, &samples, end, output_grid, || Ok(())).unwrap();
        for (index, pair) in [0, 33, 67, 100, 133, 167, 200].windows(2).enumerate() {
            check.packet(index, pair[0], pair[1] - pair[0]).unwrap();
        }
        assert!(check.packet(2, 66, 34).is_err());
        assert!(check.packet(5, 167, 32).is_err());
        assert!(check.packet(0, 1, 33).is_err());
    }
}
