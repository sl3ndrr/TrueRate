use std::{
    env, fs,
    path::{Path, PathBuf},
    process::Command,
    sync::atomic::{AtomicU32, Ordering},
    thread,
    time::{Duration, Instant},
};

use truerate::{
    domain::diff::Threshold,
    jobs::{
        AnalysisProfile, AnalysisRequest, Event, JobId, JobQueue, JobRun, Outcome, ReadyAnalysis,
        Request,
    },
    media::tools::ToolPaths,
};

const WAIT: Duration = Duration::from_secs(8);

#[test]
fn fifo_recovers_from_a_process_error_and_recomputes_cached_sums() {
    let case = Fixture::new();
    let failed = run(1, 0);
    let good = run(2, 0);
    let new = run(2, 1);
    let queue = case.queue();
    queue
        .try_send(Request::Analyze(vec![
            case.request(failed, "fail"),
            case.request(good, "ok"),
        ]))
        .unwrap();
    queue
        .try_send(Request::Recompute {
            run: new,
            threshold: Threshold::AGGRESSIVE,
        })
        .unwrap();
    queue.try_send(Request::Cancel(good)).unwrap();
    assert!(
        matches!(finished(&queue, failed), Outcome::Failed(message) if message.contains("Testfehler"))
    );
    let analysis = ready(finished(&queue, good));
    assert!(analysis.export_allowed());
    assert_eq!(analysis.source.stream, 3);
    assert_eq!(analysis.verified_end.unwrap().pts(), 17);
    let metrics = analysis.metrics.unwrap();
    assert_eq!(metrics.span.start().pts(), 10);
    assert_eq!(metrics.selected.len(), 3);
    assert_eq!(metrics.span.end().pts(), 17);
    assert_eq!(case.dirs(), ["summen"]);

    let recomputed = ready(finished(&queue, new));
    assert_eq!(recomputed.source, analysis.source);
    assert_eq!(recomputed.metrics.unwrap().selected.len(), 1);
    assert_eq!(fs::read(case.root.join("ok.count")).unwrap(), b"D");

    fs::write(case.root.join("ok"), "changed source").unwrap();
    let changed = run(2, 2);
    queue
        .try_send(Request::Recompute {
            run: changed,
            threshold: Threshold::STANDARD,
        })
        .unwrap();
    assert!(
        matches!(finished(&queue, changed), Outcome::Failed(message) if message.contains("geändert"))
    );
    shutdown(&queue);
    assert!(case.dirs().is_empty());
}

#[test]
fn fallback_and_unverified_timing_are_handled() {
    let case = Fixture::new();
    let queue = case.queue();
    let [hw, missing, uncertain, verified, ambiguous] = [3, 4, 5, 6, 7].map(|id| run(id, 0));
    let mut hardware = case.request(hw, "cuda");
    hardware.profile = AnalysisProfile::TryCuda;
    queue
        .try_send(Request::Analyze(vec![
            hardware,
            case.request(missing, "missing"),
            case.request(uncertain, "uncertain"),
            case.request(verified, "metadata"),
            case.request(ambiguous, "ambiguous"),
        ]))
        .unwrap();
    assert!(ready(finished(&queue, hw)).export_allowed());
    assert_eq!(fs::read(case.root.join("cuda.count")).unwrap(), b"CD");
    assert!(ready(finished(&queue, missing)).export_allowed());
    let preview = ready(finished(&queue, uncertain));
    assert!(!preview.export_allowed());
    assert_eq!(preview.metrics.unwrap().span.end().pts(), 16);
    assert_eq!(
        ready(finished(&queue, verified))
            .verified_end
            .unwrap()
            .pts(),
        17
    );
    let ambiguous = ready(finished(&queue, ambiguous));
    assert!(!ambiguous.export_allowed());
    assert!(ambiguous.metrics.is_some());
    shutdown(&queue);
    assert!(case.dirs().is_empty());
}

#[test]
fn cancel_cancel_all_and_shutdown_unblock_stdout_and_reap_the_child() {
    let case = Fixture::new();
    let queue = case.queue();
    for generation in 0..3 {
        let active = run(8, generation);
        let mode = format!("block{generation}");
        queue
            .try_send(Request::Analyze(vec![case.request(active, &mode)]))
            .unwrap();
        let marker = case.root.join(&mode).with_extension("started");
        let start = Instant::now();
        while !marker.is_file() {
            assert!(
                start.elapsed() < WAIT,
                "Testkind hat seine Pipe nicht geöffnet"
            );
            thread::sleep(Duration::from_millis(10));
        }
        let queued = run(9, generation);
        let stop = match generation {
            0 => Request::Cancel(active),
            1 => {
                queue
                    .try_send(Request::Analyze(vec![case.request(queued, "unused")]))
                    .unwrap();
                Request::CancelAll
            }
            _ => Request::Shutdown,
        };
        queue.try_send(stop).unwrap();
        if generation == 1 {
            assert!(matches!(finished(&queue, queued), Outcome::Cancelled));
            assert!(!case.root.join("unused.count").exists());
        }
        assert!(matches!(finished(&queue, active), Outcome::Cancelled));
        fs::File::open(case.root.join(&mode).with_extension("lock"))
            .unwrap()
            .try_lock()
            .unwrap();
        assert!(case.dirs().is_empty());
    }
    await_shutdown(&queue);
}

fn run(id: u64, generation: u64) -> JobRun {
    JobRun {
        id: JobId(id),
        generation,
    }
}

fn finished(queue: &JobQueue, expected: JobRun) -> Outcome {
    let start = Instant::now();
    loop {
        if let Event::Finished { run, outcome } = queue
            .events()
            .recv_timeout(WAIT.saturating_sub(start.elapsed()))
            .unwrap()
        {
            assert_eq!(expected, run, "Unerwartetes oder doppeltes Endereignis");
            return outcome;
        }
    }
}

fn ready(outcome: Outcome) -> Box<ReadyAnalysis> {
    match outcome {
        Outcome::Ready(analysis) => analysis,
        other => panic!("Analyse wurde nicht bereit: {other:?}"),
    }
}

fn shutdown(queue: &JobQueue) {
    queue.try_send(Request::Shutdown).unwrap();
    await_shutdown(queue);
}

fn await_shutdown(queue: &JobQueue) {
    assert!(matches!(
        queue.events().recv_timeout(WAIT).unwrap(),
        Event::ShutdownComplete
    ));
}

struct Fixture {
    root: PathBuf,
    tool: PathBuf,
}

impl Fixture {
    fn new() -> Self {
        static NEXT: AtomicU32 = AtomicU32::new(0);
        let root = env::temp_dir().join(format!(
            "TrueRate Tests {}-{}",
            std::process::id(),
            NEXT.fetch_add(1, Ordering::Relaxed)
        ));
        fs::create_dir(&root).unwrap();
        let fixture = Self {
            tool: root.join("Medienwerkzeug.exe"),
            root,
        };
        let code = fixture.root.join("tool.rs");
        fs::write(&code, TOOL).unwrap();
        let output = Command::new(env::var_os("RUSTC").unwrap_or_else(|| "rustc".into()))
            .args([
                Path::new("--edition=2024"),
                &code,
                Path::new("-o"),
                &fixture.tool,
            ])
            .output()
            .unwrap();
        assert!(
            output.status.success(),
            "{}",
            String::from_utf8_lossy(&output.stderr)
        );
        fixture
    }

    fn queue(&self) -> JobQueue {
        let tools = ToolPaths {
            ffmpeg: self.tool.clone(),
            ffprobe: self.tool.clone(),
        };
        JobQueue::start(tools, self.root.join("Läufe"), Duration::from_secs(20)).unwrap()
    }

    fn request(&self, run: JobRun, mode: &str) -> AnalysisRequest {
        let input = self.root.join(mode);
        fs::write(&input, mode).unwrap();
        AnalysisRequest {
            run,
            input,
            stream: Some(3),
            profile: AnalysisProfile::Cpu,
            threshold: Threshold::STANDARD,
        }
    }

    fn dirs(&self) -> Vec<String> {
        fs::read_dir(self.root.join("Läufe"))
            .unwrap()
            .map(|entry| {
                entry
                    .unwrap()
                    .file_name()
                    .to_str()
                    .unwrap()
                    .split('-')
                    .next()
                    .unwrap()
                    .to_owned()
            })
            .collect()
    }
}

impl Drop for Fixture {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.root);
    }
}

const TOOL: &str = r###"
use std::{env, fs, io::{self, Write}, path::PathBuf, thread, time::Duration};
fn main() {
    let args: Vec<_> = env::args_os().skip(1).collect();
    let value = |key| { let n = args.iter().position(|v| v == key).unwrap(); &args[n + 1] };
    let path = PathBuf::from(value("-i"));
    let mode = fs::read_to_string(&path).unwrap();
    let has = |key| args.iter().any(|arg| arg == key);
    if has("-show_streams") {
        let duration = if mode == "metadata" { ",\"duration_ts\":7" } else { "" };
        println!(r#"{{"streams":[{{"index":3,"codec_type":"video","start_pts":10,"time_base":"1/100","nb_frames":"3"{duration}}}]}}"#);
    } else if has("-show_packets") {
        assert_eq!(value("-select_streams"), "3");
        let end = if mode == "uncertain" { "N/A" } else { "3" };
        let pts = if mode == "ambiguous" { "N/A" } else { "14" };
        println!("pts=10|dts=8|duration=2|flags=K__\nflags=___|duration={end}|pts={pts}|dts=10\npts=12|dts=12|duration=2|flags=___");
    } else if has("-show_frames") {
        println!("pts=10|duration=2\npts=12|duration=2\npts=N/A|best_effort_timestamp=14|duration=3");
    } else {
        assert_eq!(value("-map"), "0:3");
        assert_eq!(value("-vf"), "settb=expr=1/100,scale=320:180:flags=area,format=gray");
        assert_eq!(value("-stats_enc_pre:v:0"), "timing.txt");
        let cuda = has("-hwaccel");
        fs::OpenOptions::new().create(true).append(true).open(path.with_extension("count")).unwrap()
            .write_all(if cuda { b"C" } else { b"D" }).unwrap();
        if cuda {
            fs::write("timing.txt", "veraltete Daten").unwrap();
            eprintln!("Cannot load nvcuda.dll");
            std::process::exit(1);
        }
        assert!(!std::path::Path::new("timing.txt").exists());
        if mode == "fail" { eprintln!("Testfehler"); std::process::exit(23); }
        if mode.starts_with("block") {
            let lock = fs::File::create(path.with_extension("lock")).unwrap();
            lock.lock().unwrap();
            fs::write("timing.txt", b"partial").unwrap();
            io::stdout().write_all(b"partial").unwrap();
            io::stdout().flush().unwrap();
            fs::write(path.with_extension("started"), []).unwrap();
            thread::sleep(Duration::from_secs(60));
            drop(lock);
            return;
        }
        let last = if mode == "missing" || mode == "ambiguous" { "9223372036854775807 0/1" } else { "14 1/100" };
        fs::write("timing.txt", format!("0 10 1/100 10 1/100\n1 12 1/100 12 1/100\n2 14 1/100 {last}\n")).unwrap();
        for grey in 0..3 { io::stdout().write_all(&vec![grey; 57_600]).unwrap(); }
    }
}
"###;
