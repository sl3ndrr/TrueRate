use std::{
    ffi::OsStr,
    fs, io,
    path::{Path, PathBuf},
    time::SystemTime,
};

use crate::{
    domain::{
        diff::FrameSample,
        plan::{ExportPlan, SourceTimeline, VfrMode},
        time::{Rate, Stamp, TimeBase},
        verify::invalid,
    },
    media::{
        encode::{Container, EncodeOptions},
        probe, process,
        tools::{self, ToolCapabilities, ToolPaths},
    },
};

use super::{MediaProcesses, encode, verification::Input};
use crate::jobs::workspace::ExportDir;

#[derive(Clone, Debug, Eq, Hash, PartialEq)]
pub(in crate::jobs) struct Profile {
    ffmpeg: ToolFile,
    ffprobe: ToolFile,
    encoder: &'static str,
    container: &'static str,
    quality: u8,
    vfr: bool,
}

#[derive(Clone, Debug, Eq, Hash, PartialEq)]
struct ToolFile {
    path: PathBuf,
    bytes: u64,
    modified: SystemTime,
}

impl ToolFile {
    fn read(path: &Path) -> io::Result<Self> {
        let path = path.canonicalize()?;
        let meta = fs::metadata(&path)?;
        if !meta.is_file() {
            return Err(io::Error::other("Medienwerkzeug ist keine Datei."));
        }
        Ok(Self {
            path,
            bytes: meta.len(),
            modified: meta.modified()?,
        })
    }
}

impl Profile {
    pub fn read(tools: &ToolPaths, options: EncodeOptions, vfr: bool) -> io::Result<Self> {
        Ok(Self {
            ffmpeg: ToolFile::read(&tools.ffmpeg)?,
            ffprobe: ToolFile::read(&tools.ffprobe)?,
            encoder: options.encoder.name(),
            container: options.container.extension(),
            quality: options.quality,
            vfr,
        })
    }

    pub fn check_tools(&self, tools: &ToolPaths) -> io::Result<()> {
        if self.ffmpeg != ToolFile::read(&tools.ffmpeg)?
            || self.ffprobe != ToolFile::read(&tools.ffprobe)?
        {
            return Err(io::Error::other(
                "Ein Medienwerkzeug wurde während des Exports ausgetauscht.",
            ));
        }
        Ok(())
    }

    pub(super) fn test(
        &self,
        media: &MediaProcesses<'_>,
        options: EncodeOptions,
        capabilities: &ToolCapabilities,
        workspace: &mut ExportDir,
    ) -> io::Result<()> {
        let source = workspace.tool_output("testsrc2.mp4")?;
        let mut args = [
            "-hide_banner",
            "-nostdin",
            "-v",
            "error",
            "-xerror",
            "-n",
            "-f",
            "lavfi",
            "-i",
            "testsrc2=size=320x180:rate=30:duration=2",
            "-vf",
            "fps=60",
            "-c:v",
            "libx264",
            "-crf",
            "0",
            "-video_track_timescale",
            "15360",
            "-threads:v",
            "2",
        ]
        .map(OsStr::new)
        .to_vec();
        // Ohne fps bleibt der identische 60-Hz-Zeitplan auch direkt aus lavfi prüfbar.
        if !capabilities.fps {
            args[9] = OsStr::new("testsrc2=size=320x180:rate=60:duration=2");
            args.drain(10..12);
        }
        args.push(source.as_os_str());
        process::run(&media.tools.ffmpeg, &args, media.timeout, media.cancelled)
            .map_err(io::Error::other)?;
        let input_media = probe::probe(
            &media.tools.ffprobe,
            &source,
            media.timeout,
            media.cancelled,
        )
        .map_err(io::Error::other)?;
        let video = input_media
            .primary_video()
            .ok_or_else(|| io::Error::other("Kurzclip hat keine Videospur."))?;
        let base = TimeBase::new(1, 15360).expect("Zeitbasis des Kurzclips");
        let samples: Vec<_> = (0..120)
            .map(|i| FrameSample {
                pts: Stamp::new(i * 256, base),
                difference: None,
            })
            .collect();
        let end = Stamp::new(30720, base);
        let timeline = SourceTimeline::new(&samples, true, Some(end))
            .map_err(|error| io::Error::other(format!("Zeitachse des Kurzclips: {error:?}")))?;
        // 30 fps passen in MP4 exakt. Für MKV ist das 50-ms-Raster des selben Clips exakt.
        let stride = if options.container == Container::Mp4 {
            2
        } else {
            3
        };
        let plan = if self.vfr {
            let selected: Vec<_> = samples
                .iter()
                .step_by(stride)
                .map(|frame| frame.pts)
                .collect();
            timeline
                .vfr(&selected, VfrMode::Strict)
                .map(ExportPlan::Vfr)
        } else {
            let rate = Rate::new(60 / stride as i64, 1).expect("Bildrate des Kurzclips");
            timeline.cfr(rate).map(ExportPlan::Cfr)
        }
        .map_err(|error| io::Error::other(format!("Exportplan des Kurzclips: {error:?}")))?;
        let input = Input {
            path: &source,
            media: &input_media,
            video,
            samples: &samples,
            end,
        };
        let evidence = media.prepare(&input, &plan, workspace)?;
        let output = workspace.tool_output(&format!("result.part.{}", self.container))?;
        encode(
            media,
            workspace,
            &input,
            (&plan, options),
            capabilities,
            &output,
            |_, _| {},
        )?;
        media
            .verify(&output, &input, &plan, options.encoder, &evidence)
            .map(drop)
    }
}

pub(super) fn inspect_profile(
    media: &MediaProcesses<'_>,
    options: EncodeOptions,
    plan: &ExportPlan,
) -> io::Result<ToolCapabilities> {
    let capabilities = tools::inspect(
        media.tools,
        &[options.encoder.name()],
        media.timeout,
        media.cancelled,
    )
    .map_err(io::Error::other)?;
    for (available, name) in [
        (capabilities.setts, "setts"),
        (
            capabilities.fsync || matches!(plan, ExportPlan::Cfr(_)),
            "fsync",
        ),
        (
            capabilities.fps || matches!(plan, ExportPlan::Vfr(_)),
            "fps",
        ),
    ] {
        if !available {
            return Err(invalid(format!(
                "Der FFmpeg-Build unterstützt {name} nicht."
            )));
        }
    }
    Ok(capabilities)
}
