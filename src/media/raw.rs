//! Dekodiert einen Videostream zu Differenzsummen und einer separaten Timing-Datei.

use std::{
    ffi::{OsStr, OsString},
    io::{self, BufReader, Read},
    path::Path,
    sync::atomic::{AtomicBool, Ordering},
    time::Duration,
};

use crate::domain::{diff::sum_abs_diff, time::TimeBase};

use super::process::{self, ProcessError};

/// Pixel und Bytes pro Gray8-Frame mit 320 × 180 Pixeln.
pub const FRAME_BYTES: usize = 320 * 180;
pub(crate) const TIMING_FILE: &str = "timing.txt";
const PIPE_BUFFER: usize = 1_048_576;

/// Liest ein Gray8-Rohsignal und meldet die Anzahl vollständiger Frames.
/// Der erste Frame hat keine Differenzsumme. Ein Teilblock, leere Ausgabe
/// und gesetzter Abbruch liefern einen Fehler.
pub fn read_sums(
    input: impl Read,
    cancelled: &AtomicBool,
    progress: impl FnMut(usize),
) -> io::Result<Vec<Option<u32>>> {
    let sums = read_blocks(input, cancelled, progress)?;
    if sums.is_empty() {
        return Err(io::Error::new(
            io::ErrorKind::UnexpectedEof,
            "Keine Videoframes.",
        ));
    }
    Ok(sums)
}

fn read_blocks(
    input: impl Read,
    cancelled: &AtomicBool,
    mut progress: impl FnMut(usize),
) -> io::Result<Vec<Option<u32>>> {
    let mut input = BufReader::with_capacity(PIPE_BUFFER, input);
    let mut previous = vec![0; FRAME_BYTES];
    let mut current = vec![0; FRAME_BYTES];
    let mut sums = Vec::new();
    while read_block(&mut input, &mut current, cancelled)? {
        let sum = if sums.is_empty() {
            None
        } else {
            // Bei 57.600 Pixeln passt auch die maximale Summe in u32.
            let sum = sum_abs_diff(&previous, &current)
                .map_err(|error| io::Error::other(format!("Ungültiger Frame: {error:?}")))?;
            Some(sum as u32)
        };
        sums.push(sum);
        progress(sums.len());
        std::mem::swap(&mut previous, &mut current);
    }
    Ok(sums)
}

fn read_block(input: &mut impl Read, block: &mut [u8], cancelled: &AtomicBool) -> io::Result<bool> {
    let mut filled = 0;
    while filled < block.len() {
        check_cancelled(cancelled)?;
        match input.read(&mut block[filled..]) {
            Ok(0) if filled == 0 => return Ok(false),
            Ok(0) => {
                return Err(io::Error::new(
                    io::ErrorKind::UnexpectedEof,
                    "Unvollständiger Gray8-Frame.",
                ));
            }
            Ok(count) => filled += count,
            Err(error) if error.kind() == io::ErrorKind::Interrupted => continue,
            Err(error) => return Err(error),
        }
    }
    Ok(true)
}

pub(crate) fn check_cancelled(cancelled: &AtomicBool) -> io::Result<()> {
    if cancelled.load(Ordering::Relaxed) {
        return Err(io::Error::other("Der Lauf wurde abgebrochen."));
    }
    Ok(())
}

pub(crate) struct Decode<'a> {
    pub program: &'a Path,
    pub source: &'a Path,
    pub workspace: &'a Path,
    pub stream: u32,
    pub time_base: TimeBase,
    pub timeout: Duration,
    pub cancelled: &'a AtomicBool,
}

impl Decode<'_> {
    pub fn run(
        &self,
        cuda: bool,
        progress: impl FnMut(usize) + Send,
    ) -> Result<Vec<Option<u32>>, ProcessError> {
        let args = arguments(self.source, self.stream, self.time_base, cuda);
        let args: Vec<_> = args.iter().map(OsString::as_os_str).collect();
        let (sums, _) = process::run_reader(
            self.program,
            &args,
            Some(self.workspace),
            self.timeout,
            self.cancelled,
            |pipe| read_blocks(pipe, self.cancelled, progress),
        )?;
        if sums.is_empty() {
            return Err(ProcessError::Reader {
                stream: "stdout",
                source: io::Error::new(io::ErrorKind::UnexpectedEof, "Keine Videoframes."),
            });
        }
        Ok(sums)
    }
}

fn arguments(source: &Path, stream: u32, base: TimeBase, cuda: bool) -> Vec<OsString> {
    let (a, b) = base.seconds_per_tick().parts();
    let mut args = [
        "-hide_banner",
        "-nostdin",
        "-nostats",
        "-v",
        "error",
        "-xerror",
        "-copyts",
        "-noautorotate",
    ]
    .map(OsString::from)
    .to_vec();
    if cuda {
        args.extend(["-hwaccel", "cuda"].map(OsString::from));
    }
    args.extend([OsStr::new("-i"), source.as_os_str()].map(OsStr::to_owned));
    args.extend(
        [
            "-map",
            &format!("0:{stream}"),
            "-an",
            "-sn",
            "-dn",
            "-vf",
            &format!("settb=expr={a}/{b},scale=320:180:flags=area,format=gray"),
            "-fps_mode:v",
            "passthrough",
            "-enc_time_base:v",
            "filter",
            "-stats_enc_pre:v:0",
            TIMING_FILE,
            "-stats_enc_pre_fmt:v:0",
            "{n} {pts} {tb} {ptsi} {tbi}",
            "-c:v",
            "rawvideo",
            "-pix_fmt",
            "gray",
            "-f",
            "rawvideo",
            "pipe:1",
        ]
        .map(OsString::from),
    );
    args
}

pub(crate) fn is_hardware_failure(error: &ProcessError) -> bool {
    let ProcessError::Exit { stderr, .. } = error else {
        return false;
    };
    let diagnostic = String::from_utf8_lossy(stderr).to_ascii_lowercase();
    [
        "cannot load nvcuda",
        "cannot load libcuda",
        "cannot load nvcuvid",
        "no device available for decoder",
        "no cuda capable device",
        "could not dynamically load cuda",
        "failed setup for format cuda",
        "hardware device setup failed for decoder",
        "failed to initialise nvdec",
        "failed to initialize nvdec",
        "hardware is lacking required capabilities",
    ]
    .iter()
    .any(|message| diagnostic.contains(message))
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Cursor;

    #[test]
    fn raw_read_accepts_short_reads_and_interrupted() {
        struct SmallReads {
            input: Cursor<Vec<u8>>,
            interrupt: bool,
        }

        impl Read for SmallReads {
            fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
                self.interrupt = !self.interrupt;
                if self.interrupt {
                    return Err(io::ErrorKind::Interrupted.into());
                }
                let length = buf.len().min(7);
                self.input.read(&mut buf[..length])
            }
        }

        let mut bytes = vec![0; FRAME_BYTES * 3];
        bytes[FRAME_BYTES..].fill(1);
        let input = SmallReads {
            input: Cursor::new(bytes),
            interrupt: false,
        };
        let mut progress = Vec::new();
        let sums = read_sums(input, &AtomicBool::new(false), |count| progress.push(count)).unwrap();
        assert_eq!(sums, [None, Some(FRAME_BYTES as u32), Some(0)]);
        assert_eq!(progress, [1, 2, 3]);
    }

    #[test]
    fn raw_read_rejects_empty_data_and_a_partial_last_block() {
        for size in [0, FRAME_BYTES + 5] {
            let input = Cursor::new(vec![0; size]);
            let error = read_sums(input, &AtomicBool::new(false), |_| {}).unwrap_err();
            assert_eq!(error.kind(), io::ErrorKind::UnexpectedEof);
        }
    }
}
