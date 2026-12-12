//! Führt einen eingefrorenen Export über Prüfung und Freigabe aus.

mod audio;
mod profile;
mod verification;

use std::{
    ffi::OsString,
    fs,
    io::{self, BufRead, BufReader, Write},
    path::Path,
    sync::{Arc, atomic::AtomicBool},
};

use crate::{
    domain::{
        plan::{ExportPlan, PlanError, SourceTimeline},
        time::Stamp,
        verify::invalid,
    },
    media::{
        encode::{self, EncodeInput, EncodeOptions},
        filters::KEEP_MAP_FILE,
        probe, process,
        raw::check_cancelled,
        tools::ToolCapabilities,
    },
};

use super::{
    Event, ExportMode, ExportRequest, Outcome, ReadyAnalysis, SourceKey, Status,
    analyze::verify_source,
    publish,
    worker::{Cancellation, Shared},
    workspace::{Cache, ExportDir},
};

pub(super) use profile::Profile;
use verification::{Input, MediaProcesses};

#[derive(Clone)]
pub(super) struct Assessment {
    source: SourceKey,
    selected: Arc<[Stamp]>,
}

impl Assessment {
    pub fn from_ready(ready: &ReadyAnalysis) -> Option<Self> {
        let metrics = ready.metrics.as_ref().filter(|_| ready.export_allowed())?;
        Some(Self {
            source: ready.source.clone(),
            selected: metrics.selected.clone().into(),
        })
    }
}

pub(super) fn run(
    request: &ExportRequest,
    assessment: &Assessment,
    cache: Option<&Cache>,
    shared: &Shared,
    stop: &Cancellation,
    status: impl Fn(Status),
    progress: impl Fn(usize, Option<u16>) + Sync,
) -> Outcome {
    status(Status::CheckingSource);
    let result = execute(request, assessment, cache, shared, stop, &status, &progress);
    match result {
        Ok(path) => Outcome::Exported { path },
        Err(_) if stop.is_cancelled() => Outcome::Cancelled,
        Err(error) => Outcome::Failed(error.to_string()),
    }
}

fn execute(
    request: &ExportRequest,
    assessment: &Assessment,
    cache: Option<&Cache>,
    shared: &Shared,
    stop: &Cancellation,
    status: impl Fn(Status),
    progress: impl Fn(usize, Option<u16>) + Sync,
) -> io::Result<std::path::PathBuf> {
    let source = cache
        .filter(|cache| cache.source.key == assessment.source)
        .ok_or_else(|| invalid("Die geprüfte Messreihe gehört zu einer anderen Quelle."))?;
    verify_source(&source.source).map_err(invalid)?;
    let cancelled = stop.signal();
    let samples = source.load(cancelled)?;
    let end = source
        .source
        .verified_end
        .ok_or_else(|| invalid("Gesichertes Videoende fehlt."))?;
    let timeline =
        SourceTimeline::new(&samples, source.source.pts_verified, Some(end)).map_err(|error| {
            invalid(format!(
                "Quellzeitachse ist für den Export gesperrt: {error:?}"
            ))
        })?;
    let plan = match request.mode {
        ExportMode::Vfr(mode) => timeline
            .vfr(&assessment.selected, mode)
            .map(ExportPlan::Vfr),
        ExportMode::Cfr(rate) => timeline.cfr(rate).map(ExportPlan::Cfr),
    }
    .map_err(plan_error)?;
    let media = MediaProcesses {
        tools: &shared.tools,
        timeout: shared.timeout,
        cancelled,
    };
    let current = probe::probe(
        &media.tools.ffprobe,
        &assessment.source.path,
        media.timeout,
        cancelled,
    )
    .map_err(io::Error::other)?;
    if current != *source.source.media {
        return Err(invalid(
            "Die Spurmetadaten wurden geändert. Eine neue Analyse ist erforderlich.",
        ));
    }
    let video = current
        .video_streams
        .iter()
        .find(|stream| stream.info.index == assessment.source.stream)
        .ok_or_else(|| invalid("Die analysierte Videospur fehlt."))?;
    let input = Input {
        path: &assessment.source.path,
        media: &current,
        video,
        samples: &samples,
        end,
    };
    let options = request.options;
    let build = Profile::read(media.tools, options, matches!(plan, ExportPlan::Vfr(_)))?;
    let cached = shared
        .tested
        .lock()
        .map_err(|_| io::Error::other("Exportprofil-Cache ist nicht verfügbar."))?
        .get(&build)
        .cloned();
    let capabilities = match &cached {
        Some(capabilities) => Arc::clone(capabilities),
        None => Arc::new(profile::inspect_profile(&media, options, &plan)?),
    };

    let mut workspace = ExportDir::create(&request.target_directory)?;
    let result = (|| {
        let ext = options.container.extension();
        let temporary = workspace.tool_output(&format!("result.part.{ext}"))?;
        let evidence = media.prepare(&input, &plan, &mut workspace)?;
        if cached.is_none() {
            let mut test_dir = ExportDir::create(workspace.path())?;
            let result = build.test(&media, options, &capabilities, &mut test_dir);
            warn_cleanup(test_dir, shared, request);
            result.map_err(|error| {
                invalid(format!(
                    "Exportprofil hat den Kurzclip-Test nicht bestanden. {error}"
                ))
            })?;
            build.check_tools(media.tools)?;
            shared
                .tested
                .lock()
                .map_err(|_| io::Error::other("Exportprofil-Cache ist nicht verfügbar."))?
                .insert(build.clone(), Arc::clone(&capabilities));
        }
        check_cancelled(cancelled)?;
        verify_source(&source.source).map_err(invalid)?;
        status(Status::Encoding);
        encode(
            &media,
            &mut workspace,
            &input,
            (&plan, options),
            &capabilities,
            &temporary,
            progress,
        )?;
        let encoded = temporary_state(&temporary)?;
        status(Status::VerifyingOutput);
        media.verify(&temporary, &input, &plan, options.encoder, &evidence)?;
        build.check_tools(media.tools)?;
        if temporary_state(&temporary)? != encoded {
            return Err(invalid(
                "Temporäre Ausgabedatei wurde während der Prüfung verändert.",
            ));
        }
        verify_source(&source.source).map_err(invalid)?;
        let stem = source
            .source
            .original_path
            .file_stem()
            .ok_or_else(|| invalid("Dateiname der Quelle fehlt."))?;
        let target = workspace.path().parent().expect("Jobordner unter dem Ziel");
        publish::verified(&temporary, target, stem, ext, stop, || {
            status(Status::Publishing)
        })
    })();
    warn_cleanup(workspace, shared, request);
    result
}

fn plan_error(error: PlanError) -> io::Error {
    match error {
        PlanError::DurationError { error, limit } => {
            let (n, d) = error.parts();
            let (u, v) = limit.parts();
            invalid(format!(
                "Die CFR-Ausgabe weicht um {n}/{d} s ab. Erlaubt sind weniger als {u}/{v} s. Wähle VFR oder eine andere Bildrate."
            ))
        }
        PlanError::NativeGap(pts) => invalid(format!(
            "Ab Quell-PTS {} fehlt ein Haltebild im Abstand von höchstens 500 ms.",
            pts.pts()
        )),
        _ => invalid(format!("Exportplan ist nicht darstellbar: {error:?}")),
    }
}

fn temporary_state(path: &Path) -> io::Result<(u64, std::time::SystemTime)> {
    let meta = fs::symlink_metadata(path)?;
    if !meta.is_file() || meta.len() == 0 {
        return Err(invalid(
            "Temporäre Ausgabe ist keine reguläre, nichtleere Datei.",
        ));
    }
    Ok((meta.len(), meta.modified()?))
}

fn warn_cleanup(workspace: ExportDir, shared: &Shared, request: &ExportRequest) {
    let path = workspace.path().to_path_buf();
    if let Err(error) = workspace.close() {
        let _ = shared.events.send(Event::Warning {
            run: request.run,
            message: format!(
                "Jobordner {} konnte nicht vollständig bereinigt werden. {error}",
                path.display()
            ),
        });
    }
}

fn encode(
    media: &MediaProcesses<'_>,
    workspace: &mut ExportDir,
    input: &Input<'_>,
    profile: (&ExportPlan, EncodeOptions),
    capabilities: &ToolCapabilities,
    temporary: &Path,
    progress: impl Fn(usize, Option<u16>) + Sync,
) -> io::Result<()> {
    let (plan, options) = profile;
    let args = encode::arguments(
        plan,
        EncodeInput {
            source: input.path,
            temporary,
            media: input.media,
            video_index: input.video.info.index,
            stable_video_format: true,
        },
        options,
        capabilities,
    )
    .map_err(io::Error::other)?;
    if let Some(map) = args.keep_map {
        let (_, mut file) = workspace.create_file(KEEP_MAP_FILE)?;
        for bytes in map.as_bytes().chunks(64 * 1024) {
            check_cancelled(media.cancelled)?;
            file.write_all(bytes)?;
        }
    }
    let args: Vec<_> = args.args.iter().map(OsString::as_os_str).collect();
    process::run_reader(
        &media.tools.ffmpeg,
        &args,
        Some(workspace.path()),
        media.timeout,
        media.cancelled,
        |pipe| read_progress(BufReader::new(pipe), plan, media.cancelled, &progress),
    )
    .map_err(io::Error::other)?;
    Ok(())
}

fn read_progress(
    input: impl BufRead,
    plan: &ExportPlan,
    cancelled: &AtomicBool,
    progress: impl Fn(usize, Option<u16>),
) -> io::Result<()> {
    let (start, end, frame_count) = match plan {
        ExportPlan::Vfr(vfr) => {
            let a = vfr.source_base().seconds_per_tick().parts().0;
            (vfr.kept_pts()[0] * a, vfr.end_tick(), vfr.kept_pts().len())
        }
        ExportPlan::Cfr(cfr) => (
            cfr.start_tick(),
            cfr.start_tick() + cfr.step_ticks() * cfr.frames(),
            cfr.frames() as usize,
        ),
    };
    let scale = i128::from(plan.timescale());
    let mut frame = None::<usize>;
    let mut out_time = None::<i64>;
    let mut last = 0;
    for line in input.lines() {
        check_cancelled(cancelled)?;
        let line = line?;
        let Some((key, value)) = line.split_once('=') else {
            return Err(invalid("Ungültige FFmpeg-Fortschrittszeile."));
        };
        match key {
            "frame" => frame = value.trim().parse().ok(),
            "out_time_us" => out_time = value.trim().parse().ok(),
            "progress" => {
                let elapsed =
                    out_time.map(|us| i128::from(us) * scale - i128::from(start) * 1_000_000);
                let fraction = elapsed
                    .filter(|&value| value >= 0)
                    .map(|value| (value / (i128::from(end - start) * 1_000)).min(999) as u16)
                    .or_else(|| {
                        frame.map(|value| {
                            (value as u128 * 1_000 / frame_count as u128).min(999) as u16
                        })
                    });
                if let Some(value) = fraction {
                    last = last.max(value);
                }
                progress(frame.unwrap_or(0), fraction.map(|_| last));
                frame = None;
                out_time = None;
            }
            _ => {}
        }
    }
    Ok(())
}
