use std::{
    env, fs,
    path::{Path, PathBuf},
    process::{Command, Output},
    sync::atomic::{AtomicUsize, Ordering},
    thread,
    time::{Duration, Instant},
};

use serde_json::Value;
use truerate::{
    domain::{diff::Threshold, time::Rate},
    jobs::{
        AnalysisProfile, AnalysisRequest, Event, ExportMode, ExportRequest, JobId, JobQueue,
        JobRun, Outcome, ReadyAnalysis, Request,
    },
    media::{encode::EncodeOptions, tools::ToolPaths},
};

const WAIT: Duration = Duration::from_secs(90);
pub const COLOR: &[&str] = &[
    "-pix_fmt",
    "yuv420p",
    "-colorspace",
    "bt709",
    "-color_trc",
    "bt709",
    "-color_primaries",
    "bt709",
    "-color_range",
    "tv",
];
pub const X264: &[&str] = &["-c:v", "libx264", "-crf", "0", "-threads:v", "2"];

pub fn cfr(n: i64, d: i64) -> ExportMode {
    ExportMode::Cfr(Rate::new(n, d).unwrap())
}

pub struct Fixture {
    pub queue: JobQueue,
    pub root: PathBuf,
    pub target: PathBuf,
    tools: ToolPaths,
}

impl Fixture {
    pub fn new() -> Self {
        static NEXT: AtomicUsize = AtomicUsize::new(0);
        let bin =
            PathBuf::from(env::var_os("TRUERATE_FFMPEG_DIR").expect("TRUERATE_FFMPEG_DIR fehlt"));
        let tool = |name| {
            bin.join(name)
                .canonicalize()
                .unwrap_or_else(|e| panic!("{name} in {bin:?}: {e}"))
        };
        let tools = ToolPaths {
            ffmpeg: tool("ffmpeg.exe"),
            ffprobe: tool("ffprobe.exe"),
        };
        let temporary = env::var_os("TRUERATE_TEST_TEMP").map_or_else(env::temp_dir, PathBuf::from);
        let root = temporary.join(format!(
            "TrueRate E2E {}-{}",
            std::process::id(),
            NEXT.fetch_add(1, Ordering::Relaxed)
        ));
        fs::create_dir(&root).unwrap();
        let target = root.join("Ausgabe");
        fs::create_dir(&target).unwrap();
        let queue = JobQueue::start(tools.clone(), root.join("Cache"), WAIT).unwrap();
        Self {
            queue,
            root,
            target,
            tools,
        }
    }

    pub fn clip(&self, name: &str, graph: &str, options: &[&str]) -> PathBuf {
        let path = self.root.join(name);
        checked(
            self.ffmpeg()
                .args(["-n", "-f", "lavfi", "-i", graph])
                .args(options)
                .arg(&path),
        );
        path
    }

    pub fn with_aac(&self, name: &str, inputs_and_maps: &str) -> PathBuf {
        let path = self.root.join(name);
        checked(
            self.ffmpeg()
                .arg("-n")
                .args(inputs_and_maps.split_ascii_whitespace())
                .args(X264)
                .args(COLOR)
                .args(["-c:a", "aac"])
                .arg(&path),
        );
        path
    }

    pub fn colored_x264(&self, name: &str, graph: &str, extra: &str) -> PathBuf {
        let options: Vec<_> = COLOR
            .iter()
            .copied()
            .chain(["-c:v", "libx264", "-preset", "ultrafast", "-crf", "18"])
            .chain(extra.split_ascii_whitespace())
            .collect();
        self.clip(name, graph, &options)
    }

    fn ffmpeg(&self) -> Command {
        let mut command = Command::new(&self.tools.ffmpeg);
        command.args(["-nostdin", "-v", "error", "-xerror", "-filter_threads", "2"]);
        command
    }

    fn probe(&self, path: &Path, select: &str, args: &[&str]) -> Value {
        let mut command = Command::new(&self.tools.ffprobe);
        command.args(["-v", "error", "-of", "json", "-select_streams", select]);
        serde_json::from_slice(&checked(command.args(args).arg(path)).stdout).unwrap()
    }

    pub fn video(&self, path: &Path) -> Value {
        let fields = "stream=time_base,codec_name:frame=pts:packet=pts,duration";
        self.probe(
            path,
            "v:0",
            &[
                "-show_streams",
                "-show_frames",
                "-show_packets",
                "-show_entries",
                fields,
            ],
        )
    }

    pub fn luma(&self, path: &Path) -> Vec<u8> {
        let output = checked(self.ffmpeg().arg("-i").arg(path).args([
            "-map",
            "0:v:0",
            "-vf",
            "scale=8:8:flags=area,format=yuv420p,extractplanes=y",
            "-fps_mode",
            "passthrough",
            "-f",
            "rawvideo",
            "-threads:v",
            "1",
            "-",
        ]));
        let (frames, partial) = output.stdout.as_chunks::<64>();
        assert!(partial.is_empty());
        frames.iter().map(|pixels| pixels[27]).collect()
    }

    pub fn audio(&self, path: &Path) -> Value {
        self.probe(path, "a", &[
            "-show_streams", "-show_packets", "-show_data_hash", "sha256", "-show_entries",
            "stream=index,codec_name,channels,sample_rate,time_base,start_pts,duration_ts:packet=stream_index,pts,dts,duration,data_hash:packet_side_data:stream_tags=:stream_disposition=",
        ])
    }

    pub fn analyze(&self, path: &Path, id: u64, profile: AnalysisProfile) -> Box<ReadyAnalysis> {
        let run = self.start_analysis(path, id, profile);
        match self.finished(run) {
            Outcome::Ready(ready) => ready,
            other => panic!("Analyse {}: {other:?}", path.display()),
        }
    }

    pub fn start_analysis(&self, path: &Path, id: u64, profile: AnalysisProfile) -> JobRun {
        let run = JobRun {
            id: JobId(id),
            generation: 0,
        };
        self.queue
            .try_send(Request::Analyze(vec![AnalysisRequest {
                run,
                input: path.to_owned(),
                stream: None,
                profile,
                threshold: Threshold::from_hundredths(0),
            }]))
            .unwrap();
        run
    }

    pub fn export(
        &self,
        id: u64,
        generation: u64,
        mode: ExportMode,
        options: EncodeOptions,
    ) -> PathBuf {
        let analysis = JobRun {
            id: JobId(id),
            generation: 0,
        };
        let run = JobRun {
            generation,
            ..analysis
        };
        self.queue
            .try_send(Request::Export(ExportRequest {
                run,
                analysis,
                target_directory: self.target.clone(),
                mode,
                options,
            }))
            .unwrap();
        match self.finished(run) {
            Outcome::Exported { path } => path,
            other => panic!("Export {mode:?} {options:?}: {other:?}"),
        }
    }

    pub fn finished(&self, expected: JobRun) -> Outcome {
        let deadline = Instant::now() + WAIT;
        loop {
            match self.event(deadline) {
                Event::Finished { run, outcome } => {
                    assert_eq!(run, expected);
                    return outcome;
                }
                Event::Status {
                    status: truerate::jobs::Status::RestartingOnCpu,
                    ..
                } => {
                    panic!("CUDA-Decode wechselte auf die CPU");
                }
                Event::Warning { message, .. } => panic!("{message}"),
                Event::Status { .. } | Event::Report { .. } => (),
                Event::ShutdownComplete => panic!("Unerwartetes Ende der Queue"),
            }
        }
    }

    pub fn await_decode(&self, run: JobRun, cuda: bool) {
        let deadline = Instant::now() + WAIT;
        loop {
            for progress in self.queue.progress().try_iter() {
                if progress.run == run && progress.frames > 0 {
                    assert_eq!(progress.from_cuda, cuda);
                    return;
                }
            }
            // Das Endereignis bleibt für finished() erhalten.
            assert!(
                Instant::now() < deadline,
                "Kein Decode-Fortschritt für {run:?}"
            );
            thread::sleep(Duration::from_millis(2));
        }
    }

    fn event(&self, deadline: Instant) -> Event {
        self.queue
            .events()
            .recv_timeout(deadline.saturating_duration_since(Instant::now()))
            .unwrap()
    }
}

impl Drop for Fixture {
    fn drop(&mut self) {
        if self.queue.try_send(Request::Shutdown).is_ok() {
            let deadline = Instant::now() + WAIT;
            while let Ok(event) = self
                .queue
                .events()
                .recv_timeout(deadline.saturating_duration_since(Instant::now()))
            {
                if matches!(event, Event::ShutdownComplete) {
                    break;
                }
            }
        }
        let cleanup = fs::remove_dir_all(&self.root);
        if !thread::panicking() {
            cleanup.unwrap();
        }
    }
}

fn checked(command: &mut Command) -> Output {
    let output = command
        .output()
        .unwrap_or_else(|e| panic!("{command:?}: {e}"));
    assert!(
        output.status.success() && output.stderr.is_empty(),
        "{command:?}: {}\n{}",
        output.status,
        String::from_utf8_lossy(&output.stderr)
    );
    output
}

pub fn records<'a>(probe: &'a Value, key: &str) -> &'a [Value] {
    probe[key].as_array().map_or(&[], Vec::as_slice)
}

pub fn integer(value: &Value) -> i64 {
    value
        .as_i64()
        .unwrap_or_else(|| value.as_str().unwrap().parse().unwrap())
}

pub fn check_video(probe: &Value, pts: &[i64], end: i64, ticks_per_second: i64) {
    let stream = &records(probe, "streams")[0];
    let base = stream["time_base"].as_str().unwrap();
    let (a, b) = base.split_once('/').unwrap();
    let (a, b) = (a.parse::<i64>().unwrap(), b.parse::<i64>().unwrap());
    let scale = |tick| i128::from(tick) * i128::from(a) * i128::from(ticks_per_second);
    let expected = |tick| i128::from(tick) * i128::from(b);
    let entries = records(probe, "packets_and_frames");
    let frames: Vec<_> = entries.iter().filter(|v| v["type"] == "frame").collect();
    let mut packets: Vec<_> = entries.iter().filter(|v| v["type"] == "packet").collect();
    packets.sort_by_key(|packet| integer(&packet["pts"]));
    assert_eq!(frames.len(), pts.len(), "Dekodierte Bilder");
    assert_eq!(packets.len(), pts.len(), "Videopakete");
    for (i, &tick) in pts.iter().enumerate() {
        let frame = frames[i];
        let packet = packets[i];
        assert_eq!(
            scale(integer(&frame["pts"])),
            expected(tick),
            "Bild-PTS {i}"
        );
        let packet_pts = integer(&packet["pts"]);
        assert_eq!(scale(packet_pts), expected(tick), "Paket-PTS {i}");
        let duration = integer(&packet["duration"]);
        let next = pts.get(i + 1).copied().unwrap_or(end);
        assert_eq!(
            scale(packet_pts + duration),
            expected(next),
            "Paketende {i}"
        );
    }
}

pub fn check_luma(actual: &[u8], expected: &[u8]) {
    assert_eq!(actual.len(), expected.len());
    for (i, (&a, &b)) in actual.iter().zip(expected).enumerate() {
        assert!(a.abs_diff(b) <= 3, "Bild {i}: Luma {a}, erwartet {b}");
    }
}
