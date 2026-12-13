//! Analyseablauf und Neubewertung mit unveränderten Messwerten.

use std::{
    fs::{self, File},
    io::{self, BufReader},
    path::Path,
    sync::{Arc, atomic::AtomicBool},
    time::{Duration, SystemTime},
};

use crate::{
    domain::{
        cadence,
        diff::{FrameSample, Threshold},
        media::VideoStream,
        stats,
        time::Stamp,
    },
    media::{
        packets, probe,
        raw::{self, FRAME_BYTES, check_cancelled},
        timeline::{self, OriginalPts, Timeline},
        tools::ToolPaths,
    },
};

use super::{
    AnalysisProfile, AnalysisRequest, Metrics, ReadyAnalysis, SourceKey, Status,
    workspace::{Cache, Source, WorkDir},
};

pub(super) type JobResult<T> = Result<T, String>;

pub(super) struct Analyzer<'a> {
    pub tools: &'a ToolPaths,
    pub root: &'a Path,
    pub timeout: Duration,
    pub cancelled: &'a AtomicBool,
}

impl Analyzer<'_> {
    pub fn analyze(
        &self,
        request: AnalysisRequest,
        status: impl Fn(Status),
        progress: impl Fn(usize, Option<u64>, bool) + Sync,
    ) -> JobResult<(ReadyAnalysis, Cache)> {
        status(Status::CheckingSource);
        let path = request.input.canonicalize().map_err(source_error)?;
        let (size, modified) = file_state(&path).map_err(source_error)?;
        let media = probe::probe(&self.tools.ffprobe, &path, self.timeout, self.cancelled)
            .map_err(|error| error.to_string())?;
        let video = match request.stream {
            Some(index) => media
                .video_streams
                .iter()
                .find(|stream| stream.info.index == index),
            None => media.primary_video(),
        }
        .ok_or("Die gewählte Videospur fehlt.")?;
        let time_base = video
            .info
            .time_base
            .ok_or("Die Zeitbasis der Videospur fehlt.")?;
        let key = SourceKey {
            path,
            size,
            modified,
            stream: video.info.index,
            profile: request.profile,
        };
        let dir = WorkDir::create(self.root, "analyse").map_err(work_error)?;
        let decode = raw::Decode {
            program: &self.tools.ffmpeg,
            source: &key.path,
            workspace: dir.path(),
            stream: key.stream,
            time_base,
            timeout: self.timeout,
            cancelled: self.cancelled,
        };
        let total = video.info.nb_frames.filter(|&frames| frames > 0);
        let cuda = request.profile == AnalysisProfile::TryCuda;
        status(Status::Analyzing);
        let sums = match decode.run(cuda, |frames| progress(frames, total, cuda)) {
            Err(error) if cuda && raw::is_hardware_failure(&error) => {
                self.check_stop()?;
                remove_timing(dir.path())?;
                status(Status::RestartingOnCpu);
                decode.run(false, |frames| progress(frames, total, false))
            }
            result => result,
        }
        .map_err(|error| error.to_string())?;
        let timing = File::open(dir.path().join(raw::TIMING_FILE)).map_err(timing_error)?;
        let timeline =
            timeline::read_timing(BufReader::new(timing), &sums, time_base, self.cancelled)
                .map_err(timing_error)?;
        dir.close().map_err(work_error)?;
        drop(sums);
        let (pts_verified, verified_end) = self.verify_timeline(&key, video, &timeline)?;
        let source = Source {
            key,
            original_path: request.input,
            time_base,
            rate: video.avg_frame_rate.or(video.r_frame_rate),
            media: Arc::new(media),
            pts_verified,
            verified_end,
            preview_end: verified_end.or_else(|| timeline::preview_end(&timeline.samples)),
        };
        let cache = Cache::store(self.root, source, &timeline.samples, self.cancelled)
            .map_err(work_error)?;
        let ready = self.evaluate(&cache.source, timeline.samples, request.threshold)?;
        verify_source(&cache.source)?;
        Ok((ready, cache))
    }

    pub fn recompute(&self, cache: &Cache, threshold: Threshold) -> JobResult<ReadyAnalysis> {
        verify_source(&cache.source)?;
        let samples = cache.load(self.cancelled).map_err(work_error)?;
        let ready = self.evaluate(&cache.source, samples, threshold)?;
        verify_source(&cache.source)?;
        Ok(ready)
    }

    fn verify_timeline(
        &self,
        key: &SourceKey,
        video: &VideoStream,
        timing: &Timeline,
    ) -> JobResult<(bool, Option<Stamp>)> {
        let samples = &timing.samples;
        let first = samples.first().ok_or("Keine Videoframes.")?.pts;
        let last = samples.last().ok_or("Keine Videoframes.")?.pts;
        let declared_end = timeline::stream_end(&video.info, first, last);
        let input_verified = timing.original_pts == OriginalPts::Verified;
        if input_verified && declared_end.is_some() {
            return Ok((true, declared_end));
        }
        let probe = packets::Probe {
            program: &self.tools.ffprobe,
            source: &key.path,
            stream: key.stream,
            timeout: self.timeout,
            cancelled: self.cancelled,
        };
        let packets = probe.packets(samples).map_err(|error| error.to_string())?;
        let frames = if packets.ambiguous {
            Some(probe.frames(samples).map_err(|error| error.to_string())?)
        } else {
            None
        };
        let frames_matched = frames.as_ref().is_some_and(|frames| frames.matched);
        let assigned = !packets.conflicting_bounds && (!packets.ambiguous || frames_matched);
        let pts_verified = input_verified
            || (timing.original_pts == OriginalPts::Missing && assigned && packets.all_pts_matched);
        let consistent_end = match (
            declared_end,
            packets.last_end,
            frames.and_then(|frames| frames.last_end),
        ) {
            (Some(declared), Some(packet), _) if declared != packet => None,
            (_, Some(packet), Some(frame)) if frames_matched && packet != frame => None,
            (declared, packet, _) if assigned => declared.or(packet),
            _ => None,
        };
        Ok((pts_verified, consistent_end))
    }

    fn evaluate(
        &self,
        source: &Source,
        samples: Vec<FrameSample>,
        threshold: Threshold,
    ) -> JobResult<ReadyAnalysis> {
        self.check_stop()?;
        let metrics = source
            .preview_end
            .map(|end| {
                let analysis = stats::analyze(&samples, FRAME_BYTES, threshold, Some(end))
                    .map_err(|error| {
                        format!("Analyse konnte nicht ausgewertet werden: {error:?}")
                    })?;
                self.check_stop()?;
                let cadence = cadence::assess(&analysis, source.rate).map_err(|error| {
                    format!("Fehler bei der Auswertung des Zeitrasters: {error:?}")
                })?;
                let selected = analysis
                    .selected()
                    .iter()
                    .map(|&index| {
                        self.check_stop()?;
                        Ok(samples[index].pts)
                    })
                    .collect::<JobResult<Vec<_>>>()?;
                Ok::<_, String>(Metrics {
                    span: analysis.span,
                    duration_seconds: analysis.duration_seconds,
                    selected,
                    effective_fps: analysis.effective_fps,
                    duplicate_percent: analysis.duplicate_percent,
                    windows: analysis.windows().to_vec(),
                    min_fps: analysis.min_fps,
                    max_fps: analysis.max_fps,
                    dominant: analysis.dominant().clone(),
                    cadence,
                })
            })
            .transpose()?;
        self.check_stop()?;
        Ok(ReadyAnalysis {
            source: source.key.clone(),
            media: Arc::clone(&source.media),
            threshold,
            frames: samples.len(),
            measurements: super::Measurements::new(samples),
            pts_verified: source.pts_verified,
            verified_end: source.verified_end,
            metrics,
        })
    }

    fn check_stop(&self) -> JobResult<()> {
        check_cancelled(self.cancelled).map_err(|error| error.to_string())
    }
}

fn file_state(path: &Path) -> io::Result<(u64, SystemTime)> {
    let metadata = fs::metadata(path)?;
    if !metadata.is_file() {
        return Err(io::Error::other("Der Quellpfad verweist auf keine Datei."));
    }
    Ok((metadata.len(), metadata.modified()?))
}

pub(super) fn verify_source(source: &Source) -> JobResult<()> {
    let current = source.original_path.canonicalize().map_err(source_error)?;
    let key = &source.key;
    if current != key.path
        || file_state(&current).map_err(source_error)? != (key.size, key.modified)
    {
        return Err("Die Quelldatei wurde geändert. Eine neue Analyse ist erforderlich.".into());
    }
    Ok(())
}

fn remove_timing(path: &Path) -> JobResult<()> {
    match fs::remove_file(path.join(raw::TIMING_FILE)) {
        Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(()),
        result => result.map_err(work_error),
    }
}

fn source_error(error: io::Error) -> String {
    format!("Quelldatei konnte nicht geprüft werden: {error}")
}

fn work_error(error: io::Error) -> String {
    format!("Fehler im Arbeitsverzeichnis der Analyse: {error}")
}

fn timing_error(error: io::Error) -> String {
    format!("Timing-Datei konnte nicht ausgewertet werden: {error}")
}
