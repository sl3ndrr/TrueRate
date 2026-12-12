use std::{
    env,
    ffi::{OsStr, OsString},
    fs::{self, OpenOptions},
    io::{self, Write},
    path::{Path, PathBuf},
    sync::atomic::{AtomicBool, AtomicU32, Ordering},
    thread,
    time::{Duration, Instant},
};

use truerate::{
    domain::media::MetadataValue,
    media::{
        probe::{self, ProbeError},
        process::{self, ProcessError},
        tools,
    },
};

const FIXTURE: &[u8] = include_bytes!("fixtures/probe.json");
const WAIT: Duration = Duration::from_secs(8);

#[test]
fn maps_default_video_and_all_audio_tracks_by_global_index() {
    let media = probe::parse(FIXTURE).unwrap();
    assert_eq!(media.format_duration_us, Some(2_019_683));
    assert_eq!(
        media
            .video_streams
            .iter()
            .map(|s| s.info.index)
            .collect::<Vec<_>>(),
        [1, 3]
    );

    let video = media.primary_video().unwrap();
    assert_eq!(video.info.index, 3);
    assert!(video.info.default && !video.info.attached_pic);
    assert_eq!(video.info.codec.as_deref(), Some("h264"));
    assert_eq!(video.info.codec_tag.as_deref(), Some("avc1"));
    assert_eq!(video.info.codec_tag_value.as_deref(), Some("0x31637661"));
    assert_eq!((video.width, video.height), (Some(1920), Some(1080)));
    assert_eq!(video.sample_aspect_ratio.unwrap().parts(), (1, 1));
    assert_eq!(video.pix_fmt.as_deref(), Some("yuv420p"));
    assert_eq!(video.bit_depth, Some(8));
    assert_eq!(video.field_order.as_deref(), Some("progressive"));
    assert_eq!(video.rotation, Some(-90.0));
    assert_eq!(
        video.info.side_data[0].kind.as_deref(),
        Some("Display Matrix")
    );
    assert_eq!(
        video.info.side_data[1].fields["max_content"],
        MetadataValue::Number("1000".into())
    );
    assert_eq!(video.color_space.as_deref(), Some("bt709"));
    assert_eq!(video.color_transfer.as_deref(), Some("bt709"));
    assert_eq!(video.color_primaries.as_deref(), Some("bt709"));
    assert_eq!(video.color_range.as_deref(), Some("tv"));
    assert_eq!(video.chroma_location.as_deref(), Some("left"));
    assert_eq!(video.avg_frame_rate.unwrap().parts(), (60_000, 1_001));
    assert_eq!(video.r_frame_rate.unwrap().parts(), (60_000, 1_001));
    assert_eq!(
        video.info.time_base.unwrap().seconds_per_tick().parts(),
        (1, 60_000)
    );
    assert_eq!(video.info.start_pts, Some(1_001));
    assert_eq!(video.info.duration_ts, Some(120_120));
    assert_eq!(video.info.nb_frames, Some(120));

    let [first, second] = media.audio_streams.as_slice() else {
        panic!("Zwei Audiospuren erwartet")
    };
    assert_eq!((first.info.index, second.info.index), (2, 5));
    assert!(first.info.default && !second.info.default);
    assert_eq!(first.info.start_pts, Some(-1_024));
    assert_eq!(first.info.start_time_us, Some(-21_333));
    assert_eq!(first.info.duration_ts, Some(96_160));
    assert_eq!(first.info.duration_us, Some(2_003_333));
    assert_eq!(
        first.info.time_base.unwrap().seconds_per_tick().parts(),
        (1, 48_000)
    );
    assert_eq!(first.language.as_deref(), Some("deu"));
    assert_eq!(first.channel_layout.as_deref(), Some("stereo"));
    assert_eq!(second.language.as_deref(), Some("eng"));
    assert_eq!(second.channel_layout.as_deref(), Some("5.1(side)"));
    assert_eq!(second.channels, Some(6));
    assert_eq!(second.sample_rate, Some(48_000));
    assert_eq!(second.info.start_pts, Some(0));
    assert_eq!(second.info.duration_ts, None);
    assert_eq!(second.info.nb_frames, None);
}

#[test]
fn handles_silent_video_and_unknown_times() {
    let mut json: serde_json::Value = serde_json::from_slice(FIXTURE).unwrap();
    json["streams"].as_array_mut().unwrap().truncate(2);
    json["format"]["duration"] = "N/A".into();
    let media = probe::parse(&serde_json::to_vec(&json).unwrap()).unwrap();
    assert!(media.audio_streams.is_empty());
    assert_eq!(media.format_duration_us, None);
    let video = media.primary_video().unwrap();
    assert_eq!(video.info.index, 1);
    assert_eq!(video.rotation, Some(180.0));
    assert_eq!(video.avg_frame_rate, None);
    assert_eq!(video.r_frame_rate, None);
    assert_eq!(video.sample_aspect_ratio, None);
    assert_eq!(video.info.time_base, None);
    assert_eq!(video.info.start_pts, None);
    assert_eq!(video.info.duration_ts, None);
    assert_eq!(video.info.nb_frames, None);

    json["streams"].as_array_mut().unwrap().truncate(1);
    let cover_only = probe::parse(&serde_json::to_vec(&json).unwrap()).unwrap();
    assert!(cover_only.primary_video().is_none());
}

#[test]
fn reports_invalid_json_and_invalid_time_values() {
    assert!(matches!(
        probe::parse(b"{\"streams\":["),
        Err(ProbeError::Json(_))
    ));
    assert!(matches!(
        probe::parse(br#"{"streams":[{"index":1,"codec_type":"video","time_base":"1/0"}]}"#),
        Err(ProbeError::InvalidField("time_base"))
    ));
}

#[test]
fn streams_binary_output_and_bounds_stderr_with_unicode_paths() {
    let case = TestDir::new();
    let program = case.0.join("Helfer für Probe.exe");
    fs::copy(env::current_exe().unwrap(), &program).unwrap();
    let input = case.0.join("Quelle mit Umlaut ä.dat");
    fs::write(&input, [0, 0x80, 0xff]).unwrap();
    let (stdout, stderr) = child(&program, "copy", &input, |args| {
        process::run_to(&program, args, WAIT, &AtomicBool::new(false), Vec::new())
    })
    .unwrap();
    assert!(stdout.windows(3).any(|bytes| bytes == [0, 0x80, 0xff]));
    assert!(stdout.len() >= 512 * 1024);
    assert_eq!(stderr.len(), 64 * 1024);
    assert!(stderr.ends_with(b"stderr-end"));
}

#[test]
fn reports_a_failed_exit_with_stderr() {
    let program = env::current_exe().unwrap();
    let result = child(&program, "fail", Path::new("unused"), |args| {
        process::run(&program, args, WAIT, &AtomicBool::new(false))
    })
    .unwrap_err();
    let ProcessError::Exit { status, stderr } = result else {
        panic!("{result:?}")
    };
    assert_eq!(status.code(), Some(23));
    assert_eq!(stderr, b"Testfehler");
}

#[test]
fn cancellation_kills_and_reaps_the_running_child() {
    let case = TestDir::new();
    let ready = case.0.join("ready");
    let program = env::current_exe().unwrap();
    let cancelled = AtomicBool::new(false);
    let start = Instant::now();
    let result = thread::scope(|scope| {
        scope.spawn(|| {
            while !ready.exists() && start.elapsed() < WAIT {
                thread::sleep(Duration::from_millis(10));
            }
            cancelled.store(true, Ordering::Relaxed);
        });
        child(&program, "wait", &ready, |args| {
            process::run(&program, args, WAIT, &cancelled)
        })
    });
    assert!(matches!(result, Err(ProcessError::Cancelled)));
    assert!(start.elapsed() < WAIT);
    assert!(ready.is_file());
    let lock = OpenOptions::new()
        .read(true)
        .write(true)
        .open(ready.with_extension("lock"))
        .unwrap();
    lock.try_lock().unwrap();
}

#[test]
fn timeout_and_reader_failure_terminate_the_child() {
    let program = env::current_exe().unwrap();
    let case = TestDir::new();
    let ready = case.0.join("ready");
    let cancelled = AtomicBool::new(false);
    let result = child(&program, "wait", &ready, |args| {
        process::run(&program, args, Duration::from_millis(250), &cancelled)
    });
    assert!(matches!(result, Err(ProcessError::TimedOut)));

    struct BrokenWriter;
    impl Write for BrokenWriter {
        fn write(&mut self, _: &[u8]) -> io::Result<usize> {
            Err(io::Error::other("Test-Writer"))
        }
        fn flush(&mut self) -> io::Result<()> {
            Ok(())
        }
    }

    let start = Instant::now();
    let result = child(&program, "wait", &case.0.join("other"), |args| {
        process::run_to(&program, args, WAIT, &cancelled, BrokenWriter)
    });
    assert!(matches!(
        result,
        Err(ProcessError::Reader {
            stream: "stdout",
            ..
        })
    ));
    assert!(start.elapsed() < WAIT);
}

fn child<T>(program: &Path, mode: &str, path: &Path, run: impl FnOnce(&[&OsStr]) -> T) -> T {
    assert!(program.is_absolute());
    let mut args = ["--ignored", "--exact", "--nocapture", "process_child", mode]
        .map(OsStr::new)
        .to_vec();
    args.push(path.as_os_str());
    run(&args)
}

#[test]
#[ignore = "Kindprozess für die Prozess-Supervisor-Tests"]
fn process_child() {
    let args: Vec<OsString> = env::args_os().collect();
    let path = Path::new(args.last().unwrap());
    match args[args.len() - 2].to_str().unwrap() {
        "copy" => {
            io::stdout().write_all(&fs::read(path).unwrap()).unwrap();
            for _ in 0..64 {
                io::stderr().write_all(&[b'x'; 8192]).unwrap();
                io::stdout().write_all(&[0x80; 8192]).unwrap();
            }
            io::stderr().write_all(b"stderr-end").unwrap();
        }
        "fail" => {
            io::stderr().write_all(b"Testfehler").unwrap();
            std::process::exit(23);
        }
        "wait" => {
            let lock = fs::File::create(path.with_extension("lock")).unwrap();
            lock.lock().unwrap();
            fs::write(path, []).unwrap();
            io::stdout().write_all(b"ready\n").unwrap();
            io::stdout().flush().unwrap();
            thread::sleep(Duration::from_secs(20));
            drop(lock);
        }
        _ => panic!("Unbekannter Testmodus"),
    }
}

struct TestDir(PathBuf);

impl TestDir {
    fn new() -> Self {
        static NEXT: AtomicU32 = AtomicU32::new(0);
        let path = env::temp_dir().join(format!(
            "TrueRate Prüfdaten {}-{}",
            std::process::id(),
            NEXT.fetch_add(1, Ordering::Relaxed)
        ));
        fs::create_dir(&path).unwrap();
        Self(path)
    }
}

impl Drop for TestDir {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

#[test]
#[ignore = "Optionaler Test mit TRUERATE_FFMPEG_DIR und lokalem FFmpeg"]
fn installed_tools() {
    let dir = env::var_os("TRUERATE_FFMPEG_DIR").expect("FFmpeg-Ordner setzen");
    let paths = tools::ToolPaths::discover(Some(Path::new(&dir))).unwrap();
    let cancelled = AtomicBool::new(false);
    let caps = tools::inspect(
        &paths,
        &["libx264", "h264_nvenc", "truerate_missing_encoder"],
        WAIT,
        &cancelled,
    )
    .unwrap();
    assert!(caps.fsync && caps.fps && caps.setts && caps.stats_enc_pre);
    assert!(caps.fps_mode && caps.enc_time_base);
    assert!(caps.encoders[0].listed && caps.encoders[0].test.is_ok());
    assert!(!caps.encoders[2].listed && caps.encoders[2].test.is_err());
    if let Err(error) = &caps.encoders[1].test {
        eprintln!("NVENC: {error}");
    } else {
        eprintln!("NVENC: Test erfolgreich");
    }

    let case = TestDir::new();
    let input = case.0.join("Übung mit Leerzeichen.mp4");
    let mut args = [
        "-v",
        "error",
        "-f",
        "lavfi",
        "-i",
        "color=c=black:s=256x256:r=60000/1001",
        "-frames:v",
        "3",
        "-c:v",
        "libx264",
    ]
    .map(OsStr::new)
    .to_vec();
    args.push(input.as_os_str());
    process::run(&paths.ffmpeg, &args, WAIT, &cancelled).unwrap();
    let media = probe::probe(&paths.ffprobe, &input, WAIT, &cancelled).unwrap();
    assert_eq!(
        media
            .primary_video()
            .unwrap()
            .avg_frame_rate
            .unwrap()
            .parts(),
        (60_000, 1_001)
    );
    assert!(media.audio_streams.is_empty());
}
