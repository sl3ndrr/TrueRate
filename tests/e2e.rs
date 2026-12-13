#![forbid(unsafe_code)]

mod support;

use std::{env, fs, time::Instant};

use support::*;
use truerate::{
    domain::plan::VfrMode,
    jobs::{AnalysisProfile, ExportMode, Outcome, Request},
    media::encode::{Container, EncodeOptions, Encoder},
};

const CPU: AnalysisProfile = AnalysisProfile::Cpu;
const STRICT: ExportMode = ExportMode::Vfr(VfrMode::Strict);
const COMPAT: ExportMode = ExportMode::Vfr(VfrMode::PlayerCompatible);

#[test]
#[ignore = "Benötigt lokales FFmpeg/FFprobe und ein Hardlink-fähiges Zielvolume"]
fn pairs_with_aac_in_all_modes() {
    let f = Fixture::new();
    let input = f.with_aac(
        "Paare.mp4",
        "-f lavfi -i testsrc2=size=320x180:rate=30:duration=4 \
         -f lavfi -i sine=frequency=997:sample_rate=44100:duration=4 \
         -map 0:v:0 -map 1:a:0 -vf fps=60 -ac 2",
    );

    let ready = f.analyze(&input, 0, CPU);
    let metrics = ready.metrics.unwrap();
    assert_eq!(ready.frames, 240);
    assert_eq!(metrics.selected.len(), 120);
    assert_eq!(metrics.duplicate_percent, 50.0);
    check_video(&f.video(&input), &(0..240).collect::<Vec<_>>(), 240, 60);
    let original = fs::read(&input).unwrap();
    let occupied = f.target.join("Paare_fixed.mp4");
    fs::write(&occupied, b"Vorhandenes Ziel").unwrap();

    for (i, mode) in [STRICT, COMPAT, cfr(30, 1)].into_iter().enumerate() {
        let path = f.export(0, i as u64 + 1, mode, EncodeOptions::default());
        assert_eq!(
            path.file_name().unwrap(),
            format!("Paare_fixed_{}.mp4", i + 2).as_str()
        );
        check_video(&f.video(&path), &(0..120).collect::<Vec<_>>(), 120, 30);
        assert_audio(&f.audio(&input), &f.audio(&path), 1);
    }
    assert_eq!(fs::read(&occupied).unwrap(), b"Vorhandenes Ziel");
    assert_eq!(fs::read(&input).unwrap(), original);
    assert_eq!(f.target.read_dir().unwrap().count(), 4);
}

#[test]
#[ignore = "Benötigt lokales FFmpeg/FFprobe und ein Hardlink-fähiges Zielvolume"]
fn fsync_content_variable_pts_and_long_final_hold() {
    let f = Fixture::new();
    // Luma 30, 70, 110, 150 je zweimal; danach bleibt das letzte Bild stehen.
    // select entfernt den Quellframe bei 150 ms, ohne die restlichen PTS zu ändern.
    let pattern = "nullsrc=s=320x180:r=20:d=2,geq=lum='30+40*min(floor(N/2),3)':cb=128:cr=128,select='not(eq(n,3))'";
    let input = f.clip(
        "Index.mp4",
        pattern,
        &[
            X264,
            COLOR,
            &["-fps_mode", "passthrough", "-video_track_timescale", "1000"],
        ]
        .concat(),
    );
    let source_ticks: Vec<_> = (0..40).filter(|&i| i != 3).map(|i| i * 50).collect();
    check_video(&f.video(&input), &source_ticks, 2000, 1000);
    let input_luma: Vec<_> = (0..40)
        .filter(|&i| i != 3)
        .map(|i| 30 + 40 * (i / 2).min(3))
        .collect();
    check_luma(&f.luma(&input), &input_luma);
    let ready = f.analyze(&input, 0, CPU);
    assert_eq!(ready.frames, 39);
    assert_eq!(ready.metrics.unwrap().selected.len(), 4);

    for (generation, mode, pts) in [
        (1, STRICT, vec![0, 100, 200, 300]),
        (2, COMPAT, vec![0, 100, 200, 300, 800, 1300, 1800]),
    ] {
        let path = f.export(0, generation, mode, EncodeOptions::default());
        check_video(&f.video(&path), &pts, 2000, 1000);
        let mut expected = vec![30, 70, 110, 150];
        expected.resize(pts.len(), 150);
        check_luma(&f.luma(&path), &expected);
        assert_audio(&f.audio(&input), &f.audio(&path), 0);
    }
}

#[test]
#[ignore = "Benötigt lokales FFmpeg/FFprobe und ein Hardlink-fähiges Zielvolume"]
fn cadences_and_exact_fractional_cfr() {
    let f = Fixture::new();
    let motion = "testsrc2=size=320x180";
    let mixed = format!(
        "{motion}:rate=24:duration=2[a];{motion}:rate=30:duration=2[b];[a][b]concat=n=2:v=1:a=0"
    );
    for (id, graph, rate, count, selected) in [
        (0, format!("{motion}:rate=24:duration=2"), "60", 120, 48),
        (1, mixed, "60", 240, 108),
        (
            2,
            format!("{motion}:rate=30000/1001:duration=2.002"),
            "60000/1001",
            120,
            60,
        ),
    ] {
        let filter = format!("fps={rate}");
        let input = f.clip(
            &format!("Rhythmus-{id}.mp4"),
            &graph,
            &[
                X264,
                COLOR,
                &["-vf", &filter, "-video_track_timescale", "60000"],
            ]
            .concat(),
        );
        let stride = if id == 2 { 1001 } else { 1000 };
        let pts: Vec<_> = (0..count).map(|i| i * stride).collect();
        check_video(&f.video(&input), &pts, count * stride, 60000);
        let ready = f.analyze(&input, id, CPU);
        assert_eq!(ready.frames, count as usize, "{input:?}");
        assert_eq!(ready.metrics.unwrap().selected.len(), selected, "{input:?}");
        if id == 2 {
            let path = f.export(
                id,
                1,
                cfr(30000, 1001),
                EncodeOptions {
                    encoder: Encoder::X265,
                    ..EncodeOptions::default()
                },
            );
            let expected: Vec<_> = pts.iter().step_by(2).copied().collect();
            check_video(&f.video(&path), &expected, count * stride, 60000);
            assert_eq!(records(&f.video(&path), "streams")[0]["codec_name"], "hevc");
        }
    }
}

#[test]
#[ignore = "Benötigt lokales FFmpeg/FFprobe und ein Hardlink-fähiges Zielvolume"]
fn one_frame_and_two_aac_tracks_with_offset() {
    let f = Fixture::new();
    let input = f.with_aac(
        "Einzelbild.mov",
        "-f lavfi -i color=c=gray:s=320x180:r=2:d=0.5 \
         -f lavfi -i sine=frequency=440:sample_rate=48000:duration=0.5 \
         -itsoffset 0.15 -f lavfi -i sine=frequency=880:sample_rate=48000:duration=0.5 \
         -map 0:v:0 -map 1:a:0 -map 2:a:0",
    );
    check_video(&f.video(&input), &[0], 1, 2);
    assert_eq!(f.analyze(&input, 0, CPU).frames, 1);

    let source_audio = f.audio(&input);
    assert_eq!(
        integer(&records(&source_audio, "streams")[1]["start_pts"]),
        6176
    );
    let path = f.export(0, 1, cfr(2, 1), EncodeOptions::default());
    check_video(&f.video(&path), &[0], 1, 2);
    assert_audio(&source_audio, &f.audio(&path), 2);
}

#[test]
#[ignore = "Benötigt lokales FFmpeg/FFprobe und ein Hardlink-fähiges Zielvolume"]
fn container_and_codec_matrix() {
    let f = Fixture::new();
    let cases = [
        ("Probe.mp4", "h264", "-f mp4 -c:v libx264 -preset ultrafast"),
        ("Probe.mov", "hevc", "-f mov -c:v libx265 -preset ultrafast"),
        (
            "Probe.mkv",
            "av1",
            "-f matroska -c:v libaom-av1 -cpu-used 8",
        ),
        (
            "Probe.avi",
            "h264",
            "-f avi -c:v libx264 -preset ultrafast -tune zerolatency",
        ),
        (
            "Probe.webm",
            "vp9",
            "-f webm -c:v libvpx-vp9 -deadline realtime -cpu-used 6",
        ),
    ];
    for (id, (name, codec, options)) in cases.into_iter().enumerate() {
        let options: Vec<_> = COLOR
            .iter()
            .copied()
            .chain(["-an", "-threads:v", "2"])
            .chain(options.split_ascii_whitespace())
            .collect();
        let input = f.clip(name, "testsrc2=size=320x180:rate=20:duration=1", &options);
        let id = id as u64;
        let ready = f.analyze(&input, id, CPU);
        assert_eq!(ready.frames, 20, "{name}");
        assert_eq!(
            ready.media.primary_video().unwrap().info.codec.as_deref(),
            Some(codec),
            "{name}"
        );
        if codec == "av1" {
            let path = f.export(
                id,
                1,
                cfr(20, 1),
                EncodeOptions {
                    container: Container::Matroska,
                    ..EncodeOptions::default()
                },
            );
            assert_eq!(path.extension().unwrap(), "mkv");
            check_video(&f.video(&path), &(0..20).collect::<Vec<_>>(), 20, 20);
            assert_audio(&f.audio(&input), &f.audio(&path), 0);
        }
    }
}

#[test]
#[ignore = "Benötigt lokales FFmpeg/FFprobe"]
fn damaged_source_and_active_cancellation() {
    let f = Fixture::new();
    let broken = f.clip(
        "Defekt.mp4",
        "testsrc2=size=320x180:rate=60:duration=1",
        X264,
    );
    fs::OpenOptions::new()
        .write(true)
        .open(&broken)
        .unwrap()
        .set_len(64)
        .unwrap();
    let damaged_bytes = fs::read(&broken).unwrap();
    let run = f.start_analysis(&broken, 0, CPU);
    assert!(matches!(f.finished(run), Outcome::Failed(message) if !message.is_empty()));
    assert_eq!(fs::read(&broken).unwrap(), damaged_bytes);

    let input = f.colored_x264(
        "Abbruch.mp4",
        "testsrc2=size=1920x1080:rate=60:duration=6",
        "-threads:v 4",
    );
    let start = Instant::now();
    let ready = f.analyze(&input, 1, CPU);
    let elapsed = start.elapsed();
    assert_eq!(ready.frames, 360);
    println!(
        "1080p60 CPU: {:.3} s, {:.1} Bilder/s",
        elapsed.as_secs_f64(),
        ready.frames as f64 / elapsed.as_secs_f64()
    );

    let run = f.start_analysis(&input, 2, CPU);
    f.await_decode(run, false);
    let start = Instant::now();
    f.queue.try_send(Request::Cancel(run)).unwrap();
    assert!(matches!(f.finished(run), Outcome::Cancelled));
    println!("Abbruch während CPU-Decode: {:.2?}", start.elapsed());
    assert_eq!(f.target.read_dir().unwrap().count(), 0);
    assert_eq!(f.root.join("Cache").read_dir().unwrap().count(), 1);
}

#[test]
#[ignore = "Optional mit TRUERATE_TEST_GPU=1 und funktionsfähiger NVIDIA-Hardware"]
fn gpu_when_requested() {
    if env::var_os("TRUERATE_TEST_GPU").as_deref() != Some("1".as_ref()) {
        println!("GPU-Fall nicht angefordert. Für Hardware-Abnahme TRUERATE_TEST_GPU=1 setzen.");
        return;
    }
    let f = Fixture::new();
    let input = f.colored_x264(
        "Hardware.mp4",
        "testsrc2=size=320x180:rate=30:duration=2",
        "-vf fps=60",
    );
    let cpu = f.analyze(&input, 0, CPU);
    let run = f.start_analysis(&input, 1, AnalysisProfile::TryCuda);
    f.await_decode(run, true);
    let Outcome::Ready(cuda) = f.finished(run) else {
        panic!("CUDA-Analyse fehlgeschlagen")
    };
    assert_eq!(cuda.frames, cpu.frames);
    assert_eq!(
        cuda.metrics.unwrap().selected,
        cpu.metrics.unwrap().selected
    );
    for (id, encoder, codec) in [
        (2, Encoder::H264Nvenc, "h264"),
        (3, Encoder::HevcNvenc, "hevc"),
    ] {
        let path = f.export(
            1,
            id,
            cfr(30, 1),
            EncodeOptions {
                encoder,
                ..EncodeOptions::default()
            },
        );
        let probe = f.video(&path);
        check_video(&probe, &(0..60).collect::<Vec<_>>(), 60, 30);
        assert_eq!(records(&probe, "streams")[0]["codec_name"], codec);
    }
}

fn assert_audio(source: &serde_json::Value, output: &serde_json::Value, count: usize) {
    for probe in [source, output] {
        assert_eq!(records(probe, "streams").len(), count);
    }
    assert_eq!(records(source, "streams"), records(output, "streams"));
    for stream in records(source, "streams") {
        assert_eq!(stream["codec_name"], "aac");
        let packets = |probe| {
            records(probe, "packets")
                .iter()
                .filter(|packet| packet["stream_index"] == stream["index"])
                .collect::<Vec<_>>()
        };
        let source_packets = packets(source);
        assert!(!source_packets.is_empty());
        assert!(
            source_packets
                .iter()
                .all(|p| p["data_hash"].as_str().is_some())
        );
        assert_eq!(source_packets, packets(output));
    }
}
