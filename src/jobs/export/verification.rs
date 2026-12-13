use std::{io, path::Path, sync::atomic::AtomicBool, time::Duration};

use crate::{
    domain::{
        diff::FrameSample,
        media::{MediaInfo, VideoStream},
        plan::ExportPlan,
        time::{Stamp, TimeBase},
        verify::{VideoCheck, check_format_duration, invalid, video_properties},
    },
    jobs::workspace::ExportDir,
    media::{
        encode::Encoder,
        packets::{FrameFormat, Probe},
        probe,
        raw::check_cancelled,
        tools::ToolPaths,
    },
};

use super::audio::SourceAudio;

pub(super) struct MediaProcesses<'a> {
    pub tools: &'a ToolPaths,
    pub timeout: Duration,
    pub cancelled: &'a AtomicBool,
}

pub(super) struct Input<'a> {
    pub path: &'a Path,
    pub media: &'a MediaInfo,
    pub video: &'a VideoStream,
    pub samples: &'a [FrameSample],
    pub end: Stamp,
}

pub(super) struct Verification {
    format: FrameFormat,
    audio: SourceAudio,
}

impl MediaProcesses<'_> {
    fn packets<'a>(&'a self, path: &'a Path, stream: u32) -> Probe<'a> {
        Probe {
            program: &self.tools.ffprobe,
            source: path,
            stream,
            timeout: self.timeout,
            cancelled: self.cancelled,
        }
    }

    pub fn prepare(
        &self,
        input: &Input<'_>,
        plan: &ExportPlan,
        workspace: &mut ExportDir,
    ) -> io::Result<Verification> {
        let grid =
            TimeBase::new(1, plan.timescale()).expect("Positive Zeitbasis aus dem Exportplan");
        let check = VideoCheck::new(plan, input.samples, input.end, grid, || {
            check_cancelled(self.cancelled)
        })?;
        let probe = self.packets(input.path, input.video.info.index);
        let packets = probe.packets(input.samples).map_err(io::Error::other)?;
        if !packets.all_pts_matched
            || packets.ambiguous
            || packets.conflicting_bounds
            || packets.last_end != Some(input.end)
        {
            return Err(invalid(
                "Videopakete der Quelle bestätigen die Original-PTS oder das sichtbare Ende nicht.",
            ));
        }
        let format = probe
            .frame_format(input.video, input.samples.len(), |index, pts| {
                if pts != input.samples[index].pts.pts() {
                    return Err(invalid(format!(
                        "Original-PTS von Frame {} hat sich geändert.",
                        index + 1
                    )));
                }
                Ok(())
            })
            .map_err(io::Error::other)?;
        let audio = SourceAudio::read(&probe, &input.media.audio_streams, workspace)?;
        audio.check_planned_span(&check)?;
        Ok(Verification { format, audio })
    }

    pub fn verify(
        &self,
        output: &Path,
        input: &Input<'_>,
        plan: &ExportPlan,
        encoder: Encoder,
        evidence: &Verification,
    ) -> io::Result<f64> {
        let target =
            probe::export_output(&self.tools.ffprobe, output, self.timeout, self.cancelled)
                .map_err(io::Error::other)?;
        let [video] = target.video_streams.as_slice() else {
            return Err(invalid("Die Ausgabe muss genau eine Videospur enthalten."));
        };
        let codec = match encoder {
            Encoder::X264 | Encoder::H264Nvenc => "h264",
            Encoder::X265 | Encoder::HevcNvenc => "hevc",
        };
        video_properties(input.video, video, codec)?;
        let base = video
            .info
            .time_base
            .ok_or_else(|| invalid("Zeitbasis der ausgegebenen Videospur fehlt."))?;
        let check = VideoCheck::new(plan, input.samples, input.end, base, || {
            check_cancelled(self.cancelled)
        })?;
        let probe = self.packets(output, video.info.index);
        let packets = probe
            .output_packets(|index, pts, duration| check.packet(index, pts, duration))
            .map_err(io::Error::other)?;
        let video_bounds = check.summary(video, packets.count, packets.first, packets.end)?;
        let format = probe
            .frame_format(video, check.count(), |index, pts| {
                check.check_point(index, pts).map(drop)
            })
            .map_err(io::Error::other)?;
        evidence.format.preserves(&format)?;
        let span = evidence.audio.compare(
            &probe,
            &input.media.audio_streams,
            &target.audio_streams,
            &check,
            video_bounds,
        )?;
        check_format_duration(&target, span)?;
        Ok(video_bounds
            .duration()?
            .sub(check.source.duration()?)?
            .seconds())
    }
}
