//! Belege aus FFprobe-Paket- und Frameausgaben.

mod audio;
mod format;
mod records;

pub(crate) use format::FrameFormat;

use std::{
    ffi::OsStr,
    io::{self, BufRead, BufReader},
    path::Path,
    sync::atomic::AtomicBool,
    time::Duration,
};

use crate::domain::{diff::FrameSample, time::Stamp};

use super::{
    process::{self, ProcessError},
    raw::check_cancelled,
    timeline::valid_pts,
};

/// Abgleich sichtbarer Paket-PTS mit der dekodierten Präsentationsfolge.
#[derive(Debug, Default, PartialEq, Eq)]
pub struct PacketEvidence {
    /// Jeder dekodierte PTS kommt genau einmal in einem sichtbaren Paket vor.
    pub all_pts_matched: bool,
    /// Die Paketdaten lassen keine eindeutige Zuordnung zu den Frames zu.
    pub ambiguous: bool,
    /// Exklusives Ende aus der Dauer des letzten sichtbaren PTS.
    /// Bei mehrdeutiger Zuordnung muss ein Frameabgleich folgen.
    pub last_end: Option<Stamp>,
    /// Widersprüchliche sichtbare Grenzen oder doppelte PTS des Endpakets.
    pub conflicting_bounds: bool,
}

/// Ordnet kompakte FFprobe-Zeilen anhand der Schlüssel und Paket-PTS zu.
/// Die Messwerte müssen nichtleer und nach eindeutigem, aufsteigendem PTS sortiert sein.
/// Meldet I/O-Fehler, Abbruch und ungültige numerische Paketfelder.
pub fn read_packets(
    input: impl BufRead,
    samples: &[FrameSample],
    cancelled: &AtomicBool,
) -> io::Result<PacketEvidence> {
    let (Some(first), Some(last)) = (samples.first(), samples.last()) else {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            "Keine PTS für den Paketabgleich.",
        ));
    };
    let last = last.pts;
    let mut hits = vec![0_u8; samples.len()];
    let mut evidence = PacketEvidence::default();
    for line in input.lines() {
        check_cancelled(cancelled)?;
        let line = line?;
        let fields = parse_line(&line)?;
        if !fields.present || fields.discard {
            continue;
        }
        let Some(pts) = fields.pts else {
            evidence.ambiguous = true;
            continue;
        };
        match samples.binary_search_by_key(&pts, |sample| sample.pts.pts()) {
            Ok(index) => {
                hits[index] = hits[index].saturating_add(1);
                if pts == last.pts() {
                    evidence.last_end = end(last, fields.duration);
                    evidence.conflicting_bounds |= hits[index] > 1;
                }
            }
            Err(_) => {
                evidence.ambiguous = true;
                evidence.conflicting_bounds |= pts < first.pts.pts() || pts > last.pts();
            }
        }
    }
    evidence.all_pts_matched = true;
    for hit in hits {
        check_cancelled(cancelled)?;
        evidence.all_pts_matched &= hit == 1;
    }
    evidence.ambiguous |= !evidence.all_pts_matched;
    if evidence.conflicting_bounds {
        evidence.last_end = None;
    }
    Ok(evidence)
}

#[derive(Default)]
pub(crate) struct FrameEvidence {
    pub matched: bool,
    pub last_end: Option<Stamp>,
}

fn read_frames(
    input: impl BufRead,
    samples: &[FrameSample],
    cancelled: &AtomicBool,
) -> io::Result<FrameEvidence> {
    let mut index = 0;
    let mut matched = true;
    let mut last_end = None;
    for line in input.lines() {
        check_cancelled(cancelled)?;
        let fields = parse_line(&line?)?;
        if !fields.present {
            continue;
        }
        // best_effort_timestamp enthält möglicherweise geschätzte Zeitpunkte.
        match samples.get(index) {
            Some(sample) if fields.pts == Some(sample.pts.pts()) => {
                last_end = end(sample.pts, fields.duration);
            }
            _ => matched = false,
        }
        index += 1;
    }
    if matched && index == samples.len() && index != 0 {
        return Ok(FrameEvidence { matched, last_end });
    }
    Ok(FrameEvidence::default())
}

fn end(pts: Stamp, duration: Option<i64>) -> Option<Stamp> {
    let ticks = duration.filter(|&value| value > 0)?;
    let end = pts
        .pts()
        .checked_add(ticks)
        .filter(|&value| valid_pts(value))?;
    Some(Stamp::new(end, pts.time_base()))
}

#[derive(Default)]
struct Fields {
    pts: Option<i64>,
    duration: Option<i64>,
    present: bool,
    discard: bool,
    corrupt: bool,
    flags: bool,
}

fn parse_line(line: &str) -> io::Result<Fields> {
    let mut fields = Fields::default();
    for field in line.split('|') {
        let Some((key, value)) = field.split_once('=') else {
            continue;
        };
        match key {
            "pts" => fields.pts = number(key, value)?.filter(|&value| valid_pts(value)),
            "duration" => fields.duration = number(key, value)?,
            "flags" => {
                fields.flags = !value.is_empty() && value != "N/A";
                fields.discard = value.contains('D');
                fields.corrupt = value.contains('C');
            }
            "dts" | "best_effort_timestamp" => (),
            _ => continue,
        }
        fields.present = true;
    }
    Ok(fields)
}

fn number(key: &str, value: &str) -> io::Result<Option<i64>> {
    match value {
        "N/A" => Ok(None),
        _ => value.parse().map(Some).map_err(|_| {
            io::Error::new(
                io::ErrorKind::InvalidData,
                format!("Ungültiges FFprobe-Feld {key}."),
            )
        }),
    }
}

pub(crate) struct Probe<'a> {
    pub program: &'a Path,
    pub source: &'a Path,
    pub stream: u32,
    pub timeout: Duration,
    pub cancelled: &'a AtomicBool,
}

impl Probe<'_> {
    pub fn packets(&self, samples: &[FrameSample]) -> Result<PacketEvidence, ProcessError> {
        self.run("-show_packets", "packet=pts,dts,duration,flags", |input| {
            read_packets(input, samples, self.cancelled)
        })
    }

    pub fn frames(&self, samples: &[FrameSample]) -> Result<FrameEvidence, ProcessError> {
        self.run(
            "-show_frames",
            "frame=pts,best_effort_timestamp,duration",
            |input| read_frames(input, samples, self.cancelled),
        )
    }

    pub fn output_packets(
        &self,
        check: impl Fn(usize, i64, i64) -> io::Result<()> + Sync,
    ) -> Result<VideoPackets, ProcessError> {
        self.run("-show_packets", "packet=pts,dts,duration,flags", |input| {
            let mut found = VideoPackets::default();
            for line in input.lines() {
                check_cancelled(self.cancelled)?;
                let fields = parse_line(&line?)?;
                let (Some(pts), Some(duration)) = (fields.pts, fields.duration) else {
                    return Err(io::Error::other("PTS oder Dauer eines Videopakets fehlt."));
                };
                if !fields.flags
                    || fields.discard
                    || fields.corrupt
                    || found.count != 0 && found.end != pts
                {
                    return Err(io::Error::other(
                        "Ungültige oder nicht zusammenhängende Videopakete.",
                    ));
                }
                check(found.count, pts, duration)?;
                if found.count == 0 {
                    found.first = pts;
                }
                found.end = pts
                    .checked_add(duration)
                    .ok_or_else(|| io::Error::other("Überlauf der Videopaketdauer."))?;
                found.count += 1;
            }
            if found.count == 0 {
                return Err(io::Error::other("Keine Videopakete in der Ausgabe."));
            }
            Ok(found)
        })
    }

    fn run<T: Send>(
        &self,
        show: &str,
        entries: &str,
        read: impl FnOnce(BufReader<std::process::ChildStdout>) -> io::Result<T> + Send,
    ) -> Result<T, ProcessError> {
        let stream = self.stream.to_string();
        let mut args = [
            "-v",
            "error",
            "-select_streams",
            &stream,
            show,
            "-show_entries",
            entries,
            "-of",
            "compact=p=0:nk=0",
            "-i",
        ]
        .map(OsStr::new)
        .to_vec();
        args.push(self.source.as_os_str());
        let (value, stderr) = process::run_reader(
            self.program,
            &args,
            None,
            self.timeout,
            self.cancelled,
            |pipe| read(BufReader::new(pipe)),
        )?;
        no_diagnostics(stderr)?;
        Ok(value)
    }
}

#[derive(Default)]
pub(crate) struct VideoPackets {
    pub count: usize,
    pub first: i64,
    pub end: i64,
}

fn no_diagnostics(stderr: Vec<u8>) -> Result<(), ProcessError> {
    let stderr = String::from_utf8_lossy(&stderr);
    if !stderr.trim().is_empty() {
        return Err(ProcessError::Reader {
            stream: "stderr",
            source: io::Error::other(stderr.trim().to_owned()),
        });
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::domain::time::TimeBase;

    #[test]
    fn packets_use_presentation_order_and_discard_flags() {
        let timeline = super::super::timeline::read_timing(
            b"0 10 1/100 10 1/100\n1 12 1/100 12 1/100\n2 14 1/100 14 1/100\n".as_slice(),
            &[None, Some(0), Some(2)],
            TimeBase::new(1, 100).unwrap(),
            &AtomicBool::new(false),
        )
        .unwrap();
        let rows = "flags=KD_|duration=27|pts=0|dts=0\n\
                dts=8|pts=10|flags=K__|duration=2\n\
                duration=3|dts=10|flags=___|pts=14\n\
                flags=___|pts=12|duration=2|dts=12\n";
        let scan = |text: &str| {
            read_packets(text.as_bytes(), &timeline.samples, &AtomicBool::new(false)).unwrap()
        };
        let evidence = scan(rows);
        assert!(evidence.all_pts_matched && !evidence.ambiguous);
        assert_eq!(evidence.last_end.unwrap().pts(), 17);
        let no_pts = scan(&rows.replace("pts=14", "pts=N/A"));
        assert!(no_pts.ambiguous && no_pts.last_end.is_none());
        let conflicting = scan(&format!("{rows}pts=14|dts=14|duration=4|flags=___\n"));
        assert!(conflicting.conflicting_bounds && conflicting.last_end.is_none());
    }
}
