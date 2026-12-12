use std::{
    env, fs,
    process::Command,
    sync::atomic::{AtomicU32, Ordering},
};

use truerate::media::{
    encode::{Container, Encoder},
    tools::ToolPaths,
};

use super::*;

struct RealFixture(PathBuf);

impl RealFixture {
    fn new() -> Self {
        static NEXT: AtomicU32 = AtomicU32::new(0);
        let path = env::temp_dir().join(format!(
            "TrueRate FFmpeg-Test {}-{}",
            std::process::id(),
            NEXT.fetch_add(1, Ordering::Relaxed)
        ));
        fs::create_dir(&path).unwrap();
        Self(path)
    }
}

impl Drop for RealFixture {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

#[test]
#[ignore = "Optionaler Test mit TRUERATE_FFMPEG_DIR und lokalem FFmpeg"]
fn real_export_profiles() {
    let path = env::var_os("TRUERATE_FFMPEG_DIR").expect("FFmpeg-Binärordner fehlt");
    let tools = ToolPaths::discover(Some(Path::new(&path))).unwrap();
    let fixture = RealFixture::new();
    let mut encodings = Vec::new();
    for has_audio in [true, false] {
        let directory = fixture.0.join(if has_audio { "Audio" } else { "Stumm" });
        fs::create_dir(&directory).unwrap();
        let source = directory.join("Quellclip.mp4");
        let mut command = Command::new(&tools.ffmpeg);
        command.args([
            "-hide_banner",
            "-nostdin",
            "-v",
            "error",
            "-n",
            "-f",
            "lavfi",
            "-i",
            "testsrc2=size=320x180:rate=30:duration=2",
        ]);
        if has_audio {
            command.args([
                "-f",
                "lavfi",
                "-i",
                "sine=frequency=440:sample_rate=48000:duration=2",
                "-f",
                "lavfi",
                "-i",
                "sine=frequency=880:sample_rate=48000:duration=2",
                "-map",
                "0:v",
                "-map",
                "1:a",
                "-map",
                "2:a",
                "-c:a",
                "aac",
            ]);
        }
        let output = command
            .args([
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
            ])
            .arg(&source)
            .output()
            .unwrap();
        assert!(
            output.status.success(),
            "{}",
            String::from_utf8_lossy(&output.stderr)
        );

        let bytes = fs::read(&source).unwrap();
        let queue = JobQueue::start(tools.clone(), directory.join("Cache"), WAIT).unwrap();
        queue
            .try_send(Request::Analyze(vec![AnalysisRequest {
                run: run(0),
                input: source.clone(),
                stream: None,
                profile: AnalysisProfile::Cpu,
                threshold: Threshold::STANDARD,
            }]))
            .unwrap();
        let outcome = finished(&queue, 0);
        assert!(
            matches!(&outcome, Outcome::Ready(result) if result.export_allowed()),
            "{outcome:?}"
        );
        let mut profiles = if has_audio {
            vec![
                (vfr(), Container::Mp4, Encoder::X264),
                (vfr(), Container::Mp4, Encoder::X265),
                (
                    ExportMode::Cfr(Rate::new(2997, 100).unwrap()),
                    Container::Mp4,
                    Encoder::X264,
                ),
                (
                    ExportMode::Cfr(Rate::new(30, 1).unwrap()),
                    Container::Mp4,
                    Encoder::X265,
                ),
            ]
        } else {
            vec![(
                ExportMode::Cfr(Rate::new(20, 1).unwrap()),
                Container::Matroska,
                Encoder::X264,
            )]
        };
        if has_audio && env::var_os("TRUERATE_TEST_NVENC").is_some() {
            for encoder in [Encoder::H264Nvenc, Encoder::HevcNvenc] {
                profiles.push((vfr(), Container::Mp4, encoder));
                profiles.push((
                    ExportMode::Cfr(Rate::new(30, 1).unwrap()),
                    Container::Mp4,
                    encoder,
                ));
            }
        }
        for (i, (mode, container, encoder)) in profiles.into_iter().enumerate() {
            let generation = (i + 1) as u64;
            queue
                .try_send(Request::Export(ExportRequest {
                    run: run(generation),
                    analysis: run(0),
                    target_directory: directory.clone(),
                    mode,
                    options: EncodeOptions {
                        container,
                        encoder,
                        ..EncodeOptions::default()
                    },
                }))
                .unwrap();
            let outcome = finished(&queue, generation);
            if let Outcome::Exported { path } = &outcome {
                assert!(path.is_file());
            }
            encodings.push((mode, container, encoder, outcome));
        }
        assert_eq!(fs::read(&source).unwrap(), bytes);
        shutdown(&queue);
    }
    let errors: Vec<_> = encodings
        .iter()
        .filter(|(_, _, _, outcome)| !matches!(outcome, Outcome::Exported { .. }))
        .collect();
    assert!(errors.is_empty(), "{errors:#?}");
}
