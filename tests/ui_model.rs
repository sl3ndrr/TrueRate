use std::{
    path::PathBuf,
    sync::Arc,
    time::{Instant, SystemTime},
};

use truerate::{
    domain::{
        cadence::{CadenceAssessment, ContentRhythm, Recommendation, RepeatCadence, StreamTiming},
        diff::Threshold,
        media::MediaInfo,
        stats::Dominant,
        time::{Stamp, TimeBase, VideoSpan},
    },
    jobs::{
        AnalysisProfile, Event, JobId, JobRun, Metrics, Outcome, ReadyAnalysis, SourceKey, Status,
    },
    ui::queue::{Entry, batch_selection},
};

fn entry(id: u64) -> Entry {
    Entry::new(JobId(id), PathBuf::from(format!("{id}.mp4")))
}

fn evaluated(run: JobRun, threshold: Threshold, verified: bool) -> Event {
    let base = TimeBase::new(1, 25).unwrap();
    let start = Stamp::new(0, base);
    let end = Stamp::new(25, base);
    Event::Finished {
        run,
        outcome: Outcome::Ready(Box::new(ReadyAnalysis {
            source: SourceKey {
                path: "video.mp4".into(),
                size: 1024,
                modified: SystemTime::UNIX_EPOCH,
                stream: 0,
                profile: AnalysisProfile::Cpu,
            },
            media: Arc::new(MediaInfo::default()),
            threshold,
            frames: 25,
            measurements: Default::default(),
            pts_verified: verified,
            verified_end: verified.then_some(end),
            metrics: Some(Metrics {
                span: VideoSpan::new(start, end).unwrap(),
                duration_seconds: 1.0,
                selected: vec![start],
                effective_fps: 1.0,
                duplicate_percent: 96.0,
                windows: vec![],
                min_fps: Some(1),
                max_fps: Some(1),
                dominant: Dominant::None,
                cadence: CadenceAssessment {
                    stream_timing: StreamTiming::Regular,
                    repeat_cadence: RepeatCadence::Unproven,
                    content_rhythm: ContentRhythm::Unknown,
                    recommendation: Recommendation::InsufficientActivity,
                },
            }),
        })),
    }
}

#[test]
fn export_requires_tools_idle_current_metrics_and_verified_pts() {
    let mut row = entry(1);
    assert!(row.export_block(false).unwrap().contains("FFprobe"));
    assert!(row.export_block(true).unwrap().contains("analysieren"));
    let run = row.next_run();
    row.started(run, false);
    assert!(row.export_block(true).unwrap().contains("Auftrag"));
    row.event(evaluated(run, Threshold::STANDARD, false));
    assert!(row.export_block(true).unwrap().contains("Quell-PTS"));

    let run = row.next_run();
    row.started(run, false);
    row.event(evaluated(run, Threshold::STANDARD, true));
    assert_eq!(row.export_block(true), None);
    row.set_threshold(150, Instant::now());
    assert!(row.export_block(true).unwrap().contains("Schwelle"));
}

#[test]
fn an_old_generation_cannot_end_or_reenable_the_current_job() {
    let mut row = entry(1);
    let old = row.next_run();
    row.started(old, false);
    row.set_threshold(150, Instant::now());
    let latest = row.next_run();
    row.started(latest, false);
    row.event(evaluated(old, Threshold::STANDARD, true));
    assert!(row.export_block(true).unwrap().contains("Auftrag"));
    row.event(evaluated(latest, Threshold::AGGRESSIVE, true));
    row.event(Event::Status {
        run: old,
        status: Status::Analyzing,
    });
    row.event(Event::Finished {
        run: old,
        outcome: Outcome::Failed("Veraltet".into()),
    });
    assert_eq!(row.export_block(true), None);
    assert_eq!(row.failure(), None);
}

#[test]
fn batch_selection_keeps_queue_order_and_can_be_changed() {
    let mut rows = vec![entry(9), entry(3), entry(7)];
    assert!(batch_selection(&rows).is_empty());
    rows[2].set_marked(true);
    rows[0].set_marked(true);
    assert_eq!(batch_selection(&rows), [JobId(9), JobId(7)]);
    rows[0].set_marked(false);
    assert_eq!(batch_selection(&rows), [JobId(7)]);
}

#[test]
fn retry_clears_errors_and_a_failed_export_keeps_the_current_analysis() {
    let mut row = entry(1);
    let failed = row.next_run();
    row.started(failed, false);
    row.event(Event::Finished {
        run: failed,
        outcome: Outcome::Failed("ffprobe fehlgeschlagen".into()),
    });
    assert_eq!(row.failure(), Some("ffprobe fehlgeschlagen"));
    assert!(row.export_block(true).is_some());
    let retry = row.next_run();
    row.started(retry, false);
    assert_eq!(row.failure(), None);
    row.event(evaluated(retry, Threshold::STANDARD, true));

    let export = row.next_run();
    row.started(export, true);
    row.event(Event::Finished {
        run: export,
        outcome: Outcome::Failed("Zielordner nicht beschreibbar".into()),
    });
    assert_eq!(row.failure(), Some("Zielordner nicht beschreibbar"));
    assert_eq!(row.export_block(true), None);
}
