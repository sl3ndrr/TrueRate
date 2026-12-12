use std::cmp::Ordering;

use crate::domain::{
    media::AudioStream,
    time::{Stamp, TimeBase},
};

use super::{Bounds, Check, Time, invalid, near};

#[derive(Debug, Eq, PartialEq, serde::Serialize, serde::Deserialize)]
pub(crate) struct AudioPacket {
    pub pts: i64,
    pub duration: i64,
    pub hash: String,
    pub skip: u32,
    pub padding: u32,
}

pub(crate) struct AudioTrack {
    pub index: u32,
    base: TimeBase,
    hz: i64,
    pub count: usize,
    audible: Option<Bounds>,
    packets: Option<Bounds>,
    previous_pts: Option<i64>,
}

impl AudioTrack {
    pub fn new(stream: &AudioStream) -> Check<Self> {
        let index = stream.info.index;
        let base = stream
            .info
            .time_base
            .ok_or_else(|| invalid(format!("Zeitbasis von Audiospur {index} fehlt.")))?;
        let hz = stream
            .sample_rate
            .filter(|&hz| hz > 0)
            .ok_or_else(|| invalid(format!("Abtastrate von Audiospur {index} fehlt.")))?;
        if stream.info.codec.as_deref().is_none_or(str::is_empty)
            || stream.channels.is_none_or(|n| n == 0)
        {
            return Err(invalid(format!(
                "Codec oder Kanalzahl von Audiospur {index} fehlt."
            )));
        }
        Ok(Self {
            index,
            base,
            hz: hz.into(),
            count: 0,
            audible: None,
            packets: None,
            previous_pts: None,
        })
    }

    pub fn half_tick(&self) -> Check<Time> {
        Time::rate(self.base.seconds_per_tick()).half()
    }

    fn bounds(&self, packet: &AudioPacket) -> Check<Bounds> {
        let end = packet
            .pts
            .checked_add(packet.duration)
            .filter(|_| packet.duration > 0)
            .ok_or_else(|| invalid(format!("Ungültige Paketdauer in Audiospur {}.", self.index)))?;
        Ok(Bounds {
            start: Time::from_stamp(Stamp::new(packet.pts, self.base)),
            end: Time::from_stamp(Stamp::new(end, self.base)),
        })
    }

    pub fn push(&mut self, packet: &AudioPacket) -> Check<()> {
        let bounds = self.bounds(packet)?;
        if self.previous_pts.is_some_and(|pts| packet.pts < pts) {
            return Err(invalid(format!(
                "Ungeordnete Zeitstempel in Audiospur {}.",
                self.index
            )));
        }
        self.previous_pts = Some(packet.pts);
        if let Some(previous) = &mut self.packets {
            previous.include(bounds)?;
        } else {
            self.packets = Some(bounds);
        }
        let start = bounds
            .start
            .add(Time::fraction(i64::from(packet.skip), self.hz))?;
        let end = bounds
            .end
            .sub(Time::fraction(i64::from(packet.padding), self.hz))?;
        match start.compare(end)? {
            Ordering::Greater => {
                return Err(invalid(format!(
                    "Priming oder Padding überschreitet die Paketdauer in Audiospur {}.",
                    self.index
                )));
            }
            Ordering::Less => {
                let current = Bounds { start, end };
                if let Some(audible) = &mut self.audible {
                    audible.include(current)?;
                } else {
                    self.audible = Some(current);
                }
            }
            Ordering::Equal => {}
        }
        self.count += 1;
        Ok(())
    }

    pub fn audible(&self, stream: &AudioStream) -> Check<Bounds> {
        let audible = self.audible.ok_or_else(|| {
            invalid(format!(
                "Hörbarer Beginn oder hörbares Ende von Audiospur {} ist nicht belegt.",
                self.index
            ))
        })?;
        let half_tick = self.half_tick()?;
        if let Some(pts) = stream.info.start_pts {
            let start = Time::from_stamp(Stamp::new(pts, self.base));
            let packets = self.packets.expect("Hörbare Spur enthält Pakete.");
            // Container können den Paketbeginn einschließlich Priming deklarieren.
            if !near(start, audible.start, half_tick)? && !near(start, packets.start, half_tick)? {
                return Err(invalid(format!(
                    "Startmetadaten widersprechen Audiospur {}.",
                    self.index
                )));
            }
            if let Some(duration) = stream.info.duration_ts {
                let end = start.add(Time::from_stamp(Stamp::new(duration, self.base)))?;
                if duration <= 0
                    || !near(end, audible.end, half_tick)? && !near(end, packets.end, half_tick)?
                {
                    return Err(invalid(format!(
                        "Endmetadaten widersprechen Audiospur {}.",
                        self.index
                    )));
                }
            }
        }
        Ok(audible)
    }

    pub fn compare_packet(
        &self,
        output: &Self,
        source_packet: &AudioPacket,
        output_packet: &AudioPacket,
        source_video: Bounds,
        output_video: Bounds,
        video_tick: Time,
    ) -> Check<()> {
        let at = |field| {
            invalid(format!(
                "Audiospur {}, Paket {}: {field}.",
                self.index,
                output.count + 1
            ))
        };
        if source_packet.hash != output_packet.hash {
            return Err(at("SHA-256 oder Paketreihenfolge weicht ab"));
        }
        if (source_packet.skip, source_packet.padding)
            != (output_packet.skip, output_packet.padding)
        {
            return Err(at("Priming oder Padding weicht ab"));
        }
        let source = self.bounds(source_packet)?;
        let target = output.bounds(output_packet)?;
        let audio_tick = output.half_tick()?;
        let tolerance = audio_tick.add(video_tick)?;
        if !near(target.duration()?, source.duration()?, audio_tick)? {
            return Err(at("Paketdauer weicht ab"));
        }
        for (original, copied) in [(source.start, target.start), (source.end, target.end)] {
            if !near(copied, original, audio_tick)?
                || !near(
                    copied.sub(output_video.start)?,
                    original.sub(source_video.start)?,
                    tolerance,
                )?
            {
                return Err(at("Paketzeit weicht vom Videozeitbezug ab"));
            }
        }
        Ok(())
    }
}

pub(crate) fn compare_audio(source: &AudioStream, output: &AudioStream) -> Check<()> {
    for (matches, name) in [
        (source.info.codec == output.info.codec, "Codec"),
        (source.sample_rate == output.sample_rate, "Abtastrate"),
        (source.channels == output.channels, "Kanalzahl"),
        (
            super::format::known_matches(&source.channel_layout, &output.channel_layout),
            "Kanalanordnung",
        ),
    ] {
        if !matches {
            return Err(invalid(format!(
                "Audiospur {}: {name} weicht ab.",
                source.info.index
            )));
        }
    }
    Ok(())
}
