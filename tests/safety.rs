use std::{
    env, fs,
    path::{Path, PathBuf},
    process::Command,
    sync::atomic::{AtomicU32, Ordering},
    thread,
    time::{Duration, Instant},
};

use truerate::{
    domain::{diff::Threshold, plan::VfrMode, time::Rate},
    jobs::{
        AnalysisProfile, AnalysisRequest, Event, ExportMode, ExportRequest, JobId, JobQueue,
        JobRun, Outcome, Request, Status,
    },
    media::{encode::EncodeOptions, tools::ToolPaths},
};

const WAIT: Duration = Duration::from_secs(30);

#[test]
fn existing_target_and_concurrent_claims_keep_all_files() {
    let case = Fixture::new("two_tracks");
    let existing = case.root.join("Quelle_fixed.mp4");
    fs::write(&existing, b"Vorhanden").unwrap();

    let a = case.queue("A");
    let b = case.queue("B");
    case.analyze(&a);
    case.analyze(&b);
    case.export(&a, 1, 0, vfr());
    case.export(&b, 1, 0, vfr());

    let mut names = [
        exported(finished(&a, 1)).file_name().unwrap().to_owned(),
        exported(finished(&b, 1)).file_name().unwrap().to_owned(),
    ];
    names.sort();
    assert_eq!(names, ["Quelle_fixed_2.mp4", "Quelle_fixed_3.mp4"]);
    assert_eq!(fs::read(&existing).unwrap(), b"Vorhanden");
    for name in names {
        assert_eq!(fs::read(case.root.join(name)).unwrap(), b"two_tracks");
    }
    case.check_source("two_tracks");
    shutdown(&a);
    shutdown(&b);
    case.no_temporary_dirs();
}

#[test]
fn audio_free_export_succeeds_and_profile_is_reused_per_build() {
    let case = Fixture::new("silent");
    let q = case.queue("Cache");
    case.analyze(&q);
    let cfr = ExportMode::Cfr(Rate::new(25, 1).unwrap());
    case.export(&q, 1, 0, cfr);
    wait_status(&q, 1, Status::VerifyingOutput);
    let first = exported(finished(&q, 1));
    assert_eq!(fs::read(&first).unwrap(), b"silent");
    case.export(&q, 2, 0, cfr);
    assert_ne!(exported(finished(&q, 2)), first);
    assert_eq!(fs::read(case.root.join("profile-count")).unwrap(), b"1");
    case.check_source("silent");
    shutdown(&q);
    case.no_temporary_dirs();
}

#[test]
fn rejects_failed_encoding_bad_tail_middle_audio_drift_missing_track_and_color() {
    for (mode, reason) in [
        ("exit", "Exitfehler"),
        ("tail", "Videopaket 3"),
        ("drift", "Paketzeit"),
        ("lost_audio", "Audiospuren"),
        ("color", "Farbprimärwerte"),
    ] {
        let case = Fixture::new(mode);
        let q = case.queue("Cache");
        case.analyze(&q);
        case.export(&q, 1, 0, vfr());
        expect_failure(finished(&q, 1), reason);
        case.nothing_published();
        case.check_source(mode);
        shutdown(&q);
        case.no_temporary_dirs();
    }
}

#[test]
fn source_changes_during_verification_prevent_release() {
    let case = Fixture::new("gate");
    let q = case.queue("Cache");
    case.analyze(&q);
    case.export(&q, 1, 0, vfr());
    wait_marker(&case.root.join("verifying"));
    fs::write(&case.source, b"extern ausgetauschte Quelle").unwrap();
    fs::write(case.root.join("verifying.resume"), []).unwrap();
    expect_failure(finished(&q, 1), "geändert");
    case.nothing_published();
    case.check_source("extern ausgetauschte Quelle");
    shutdown(&q);
    case.no_temporary_dirs();
}

#[test]
fn pending_assessment_and_stale_generation_cannot_supply_an_export() {
    let case = Fixture::new("silent");
    let q = case.queue("Cache");
    case.analyze(&q);
    q.try_send(Request::Recompute {
        run: run(1),
        threshold: Threshold::AGGRESSIVE,
    })
    .unwrap();
    case.export(&q, 2, 0, vfr());
    expect_failure(finished(&q, 2), "Bewertung");
    case.nothing_published();
    case.check_source("silent");
    shutdown(&q);
    case.no_temporary_dirs();
}

#[test]
fn cancellation_before_publication_removes_only_the_temporary_output() {
    let case = Fixture::new("gate");
    let existing = case.root.join("Quelle_fixed.mp4");
    fs::write(&existing, b"Vorhanden").unwrap();
    let q = case.queue("Cache");
    case.analyze(&q);
    case.export(&q, 1, 0, vfr());
    wait_marker(&case.root.join("verifying"));
    q.try_send(Request::Cancel(run(1))).unwrap();
    assert!(matches!(finished(&q, 1), Outcome::Cancelled));
    assert_eq!(fs::read(&existing).unwrap(), b"Vorhanden");
    assert!(!case.root.join("Quelle_fixed_2.mp4").exists());
    case.check_source("gate");
    shutdown(&q);
    case.no_temporary_dirs();
}

#[test]
fn late_cancellation_keeps_the_published_file() {
    let case = Fixture::new("two_tracks");
    let q = case.queue("Cache");
    case.analyze(&q);
    case.export(&q, 1, 0, vfr());
    wait_status(&q, 1, Status::Publishing);
    q.try_send(Request::Cancel(run(1))).unwrap();
    let path = exported(finished(&q, 1));
    assert_eq!(fs::read(path).unwrap(), b"two_tracks");
    case.check_source("two_tracks");
    shutdown(&q);
    case.no_temporary_dirs();
}

fn vfr() -> ExportMode {
    ExportMode::Vfr(VfrMode::Strict)
}

fn run(generation: u64) -> JobRun {
    JobRun {
        id: JobId(1),
        generation,
    }
}

fn exported(outcome: Outcome) -> PathBuf {
    match outcome {
        Outcome::Exported { path } => path,
        other => panic!("Export erwartet, erhalten {other:?}"),
    }
}

fn expect_failure(outcome: Outcome, reason: &str) {
    assert!(
        matches!(&outcome, Outcome::Failed(message) if message.contains(reason)),
        "Fehler mit {reason:?} erwartet, erhalten {outcome:?}"
    );
}

fn finished(queue: &JobQueue, generation: u64) -> Outcome {
    loop {
        if let Event::Finished { run: job, outcome } = queue.events().recv_timeout(WAIT).unwrap()
            && job == run(generation)
        {
            return outcome;
        }
    }
}

fn wait_status(queue: &JobQueue, generation: u64, wanted: Status) {
    loop {
        match queue.events().recv_timeout(WAIT).unwrap() {
            Event::Status { run: job, status } if job == run(generation) && status == wanted => {
                return;
            }
            Event::Finished { run: job, outcome } if job == run(generation) => {
                panic!("{wanted:?} erwartet, erhalten {outcome:?}");
            }
            _ => {}
        }
    }
}

fn wait_marker(marker: &Path) {
    let start = Instant::now();
    while !marker.is_file() {
        assert!(
            start.elapsed() < WAIT,
            "Kein Prüfprozess bis zum Zeitlimit."
        );
        thread::sleep(Duration::from_millis(10));
    }
}

fn shutdown(queue: &JobQueue) {
    queue.try_send(Request::Shutdown).unwrap();
    while !matches!(
        queue.events().recv_timeout(WAIT).unwrap(),
        Event::ShutdownComplete
    ) {}
}

struct Fixture {
    root: PathBuf,
    source: PathBuf,
    tool: PathBuf,
}

impl Fixture {
    fn new(mode: &str) -> Self {
        static NEXT: AtomicU32 = AtomicU32::new(0);
        let root = env::temp_dir().join(format!(
            "TrueRate Exporttests {}-{}",
            std::process::id(),
            NEXT.fetch_add(1, Ordering::Relaxed)
        ));
        fs::create_dir(&root).unwrap();
        let source = root.join("Quelle.mp4");
        fs::write(&source, mode).unwrap();
        let tool = root.join("Medienwerkzeug.exe");
        let code = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/export_tool.rs");
        let result = Command::new(env::var_os("RUSTC").unwrap_or_else(|| "rustc".into()))
            .args([Path::new("--edition=2024"), &code, Path::new("-o"), &tool])
            .output()
            .unwrap();
        assert!(
            result.status.success(),
            "{}",
            String::from_utf8_lossy(&result.stderr)
        );
        Self { root, source, tool }
    }

    fn queue(&self, cache: &str) -> JobQueue {
        JobQueue::start(
            ToolPaths {
                ffmpeg: self.tool.clone(),
                ffprobe: self.tool.clone(),
            },
            self.root.join(cache),
            WAIT,
        )
        .unwrap()
    }

    fn analyze(&self, queue: &JobQueue) {
        queue
            .try_send(Request::Analyze(vec![AnalysisRequest {
                run: run(0),
                input: self.source.clone(),
                stream: Some(3),
                profile: AnalysisProfile::Cpu,
                threshold: Threshold::STANDARD,
            }]))
            .unwrap();
        let outcome = finished(queue, 0);
        assert!(
            matches!(&outcome, Outcome::Ready(result) if result.export_allowed()),
            "{outcome:?}"
        );
    }

    fn export(&self, queue: &JobQueue, generation: u64, analysis: u64, mode: ExportMode) {
        queue
            .try_send(Request::Export(ExportRequest {
                run: run(generation),
                analysis: run(analysis),
                target_directory: self.root.clone(),
                mode,
                options: EncodeOptions::default(),
            }))
            .unwrap();
    }

    fn check_source(&self, expected: &str) {
        assert_eq!(fs::read(&self.source).unwrap(), expected.as_bytes());
    }

    fn nothing_published(&self) {
        assert!(!fs::read_dir(&self.root).unwrap().any(|item| {
            item.unwrap()
                .file_name()
                .to_string_lossy()
                .starts_with("Quelle_fixed")
        }));
    }

    fn no_temporary_dirs(&self) {
        assert!(!fs::read_dir(&self.root).unwrap().any(|item| {
            item.unwrap()
                .file_name()
                .to_string_lossy()
                .starts_with("truerate-export-")
        }));
    }
}

impl Drop for Fixture {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.root);
    }
}

#[path = "safety/real.rs"]
mod real;

#[path = "safety/features.rs"]
mod features;
