use std::env;
use truerate::{
    domain::{
        diff::{FrameSample, Threshold},
        media::MediaInfo,
        plan::{ExportPlan, PlanError, SourceTimeline, VfrMode, parse_rate},
        stats,
        time::{Rate, Stamp, TimeBase},
    },
    media::{
        encode::{
            self, Container, EncodeArguments, EncodeError, EncodeInput, EncodeOptions, Encoder,
        },
        filters, probe,
        tools::{EncoderCapability, ToolCapabilities},
    },
};

fn grid(a: i64, b: i64) -> TimeBase {
    TimeBase::new(a, b).unwrap()
}

fn samples(pts: impl IntoIterator<Item = i64>, base: TimeBase) -> Vec<FrameSample> {
    pts.into_iter()
        .enumerate()
        .map(|(i, p)| FrameSample {
            pts: Stamp::new(p, base),
            difference: (i > 0).then_some(if i % 2 == 0 { 255 } else { 0 }),
        })
        .collect()
}

fn verified(samples: &[FrameSample], end: i64) -> SourceTimeline<'_> {
    SourceTimeline::new(
        samples,
        true,
        Some(Stamp::new(end, samples[0].pts.time_base())),
    )
    .unwrap()
}

#[test]
fn pairs_use_the_analysis_selection_and_write_exact_packet_expressions() {
    let base = grid(1, 15360);
    let source = samples((0..120).map(|p| p * 256), base);
    let end = Stamp::new(30720, base);
    let analysis = stats::analyze(&source, 1, Threshold::STANDARD, Some(end)).unwrap();
    let selected: Vec<_> = analysis.selected().iter().map(|&i| source[i].pts).collect();
    let timeline = verified(&source, end.pts());
    let vfr = timeline.vfr(&selected, VfrMode::Strict).unwrap();
    assert_eq!(vfr.hold_frames(), 0);
    assert_eq!(vfr.tail().parts(), (1, 30));
    let map = filters::keep_map(&vfr);
    let expected: String = (0..60)
        .map(|i| format!("{0} {0} 1/15360\n", i * 512))
        .collect();
    assert_eq!(map, expected);
    assert!(map.ends_with("30208 30208 1/15360\n"));
    let args = filters::arguments(&ExportPlan::Vfr(vfr));
    assert_eq!(args.video, "settb=expr=1/15360,fsync=file=keep.map");
    assert_eq!(
        args.bitstream,
        r"setts=pts=PTS:dts=DTS:duration=if(eq(N\,59)\,(1/30)/TB\,NEXT_PTS-PTS)"
    );
    let cfr = timeline.cfr(parse_rate("30").unwrap()).unwrap();
    assert_eq!(
        (cfr.frames(), cfr.timescale(), cfr.step_ticks()),
        (60, 15360, 512)
    );
}

#[test]
fn standstill_holds_only_real_pts_with_a_half_second_bound() {
    let base = grid(1, 60);
    let source = samples(0..600, base);
    let timeline = verified(&source, 600);
    let strict = timeline.vfr(&[], VfrMode::Strict).unwrap();
    assert_eq!(strict.kept_pts(), [0]);
    assert_eq!(strict.tail().parts(), (10, 1));
    let player = timeline.vfr(&[], VfrMode::PlayerCompatible).unwrap();
    assert_eq!(
        player.kept_pts(),
        &(0..20).map(|i| i * 30).collect::<Vec<_>>()
    );
    assert_eq!(player.hold_frames(), 19);
    assert_eq!(player.tail().parts(), (1, 2));

    let sparse = samples([0, 29, 48, 71], base);
    let timeline = verified(&sparse, 95);
    let plan = timeline
        .vfr(&[sparse[3].pts], VfrMode::PlayerCompatible)
        .unwrap();
    assert_eq!(plan.kept_pts(), [0, 29, 48, 71]);
    assert_eq!(plan.hold_frames(), 2);
    assert_eq!(
        verified(&sparse, 102).vfr(&[], VfrMode::PlayerCompatible),
        Err(PlanError::NativeGap(sparse[3].pts))
    );
    assert_eq!(
        timeline.vfr(&[Stamp::new(30, base)], VfrMode::Strict),
        Err(PlanError::InvalidSelection)
    );
}

#[test]
fn ntsc_offsets_and_single_frame_preserve_the_grid() {
    assert_eq!(parse_rate("29,97").unwrap().parts(), (2997, 100));
    assert_eq!(parse_rate("60000/2002").unwrap().parts(), (30000, 1001));
    assert!(parse_rate("0").is_err());
    let base = grid(1001, 60000);
    let source = samples(-2..118, base);
    let timeline = verified(&source, 118);
    let rate = parse_rate("30000/1001").unwrap();
    let plan = timeline.cfr(rate).unwrap();
    assert_eq!(
        (
            plan.timescale(),
            plan.frames(),
            plan.start_tick(),
            plan.step_ticks()
        ),
        (60000, 60, -2002, 2002)
    );
    let args = filters::arguments(&ExportPlan::Cfr(plan));
    assert!(args.video.ends_with("settb=expr=1/60000,setpts=PTS-2002"));
    assert_eq!(
        args.bitstream,
        "setts=pts=PTS:dts=DTS:duration=(1001/30000)/TB"
    );
    let vfr = timeline.vfr(&[], VfrMode::Strict).unwrap();
    assert_eq!(filters::keep_map(&vfr), "-2 -2002 1/60000\n");
    let cfr = verified(&samples([10], base), 12).cfr(rate).unwrap();
    assert_eq!(cfr.frames(), 1);
    assert_eq!(
        filters::arguments(&ExportPlan::Cfr(cfr)).video,
        "trim=end_frame=1,settb=expr=1/60000,setpts=10010"
    );
}

#[test]
fn duration_limit_is_strict_for_regular_and_variable_input() {
    let base = grid(1, 60);
    let rate = Rate::new(30, 1).unwrap();
    let source = samples(0..61, base);
    let limit = Rate::new(1, 60).unwrap();
    assert_eq!(
        verified(&source, 61).cfr(rate),
        Err(PlanError::DurationError {
            error: limit,
            limit
        })
    );
    let base = grid(1, 1000);
    let source = samples([0, 18, 38], base);
    assert!(verified(&source, 40).cfr(Rate::new(24, 1).unwrap()).is_ok());
    let limit = Rate::new(1, 1000).unwrap();
    assert_eq!(
        verified(&source, 39).cfr(Rate::new(25, 1).unwrap()),
        Err(PlanError::DurationError {
            error: limit,
            limit
        })
    );
}

#[test]
fn long_maps_are_ascii_lines_and_the_command_stays_short() {
    let source = samples(0..100_001, grid(2, 125));
    let picked: Vec<_> = source.iter().map(|s| s.pts).collect();
    let plan = verified(&source, 100_001)
        .vfr(&picked, VfrMode::Strict)
        .unwrap();
    let map = filters::keep_map(&plan);
    assert!(map.is_ascii() && !map.contains('\r'));
    assert_eq!(map.lines().count(), 100_001);
    assert!(map.ends_with("100000 200000 1/125\n"));
    assert!(filters::arguments(&ExportPlan::Vfr(plan)).video.len() < 60);
}

fn test_tools() -> ToolCapabilities {
    ToolCapabilities {
        ffmpeg_version: "ffmpeg version 9.0.2".into(),
        ffprobe_version: String::new(),
        fsync: true,
        fps: true,
        setts: true,
        stats_enc_pre: true,
        fps_mode: true,
        enc_time_base: true,
        hwaccels: vec![],
        encoders: [
            Encoder::X264,
            Encoder::X265,
            Encoder::H264Nvenc,
            Encoder::HevcNvenc,
        ]
        .map(|encoder| EncoderCapability {
            name: encoder.name().into(),
            listed: true,
            test: Ok(()),
            help: Ok("    Supported pixel formats: yuv420p p010le yuv444p\n".into()),
        })
        .into(),
    }
}

fn test_media(base: TimeBase) -> MediaInfo {
    let mut media = probe::parse(include_bytes!("fixtures/probe.json")).unwrap();
    let video = &mut media.video_streams[1];
    video.info.time_base = Some(base);
    video.rotation = None;
    video.info.side_data.clear();
    media
}

fn build(
    plan: &ExportPlan,
    media: &MediaInfo,
    options: EncodeOptions,
    tools: &ToolCapabilities,
    stable: bool,
) -> Result<EncodeArguments, EncodeError> {
    let dir = env::current_dir().unwrap();
    let suffix = if options.container == Container::Mp4 {
        "mp4"
    } else {
        "mkv"
    };
    encode::arguments(
        plan,
        EncodeInput {
            source: &dir.join("farbiges Original.mp4"),
            temporary: &dir.join(format!("tmp.part.{suffix}")),
            media,
            video_index: 3,
            stable_video_format: stable,
        },
        options,
        tools,
    )
}

#[test]
fn profiles_keep_original_video_color_and_audio_mapping() {
    let base = grid(1, 15360);
    let source = samples([0, 256, 512], base);
    let plan = ExportPlan::Vfr(verified(&source, 768).vfr(&[], VfrMode::Strict).unwrap());
    let media = test_media(base);
    let tools = test_tools();
    for encoder in [
        Encoder::X264,
        Encoder::X265,
        Encoder::H264Nvenc,
        Encoder::HevcNvenc,
    ] {
        let options = EncodeOptions {
            encoder,
            ..EncodeOptions::default()
        };
        let args = build(&plan, &media, options, &tools, true).unwrap().args;
        let has = |needle: &[&str]| args.windows(needle.len()).any(|part| part == needle);
        let profile: &[&str] = if matches!(encoder, Encoder::X264 | Encoder::X265) {
            &["-c:v", encoder.name(), "-preset", "medium", "-crf", "18"]
        } else {
            &[
                "-c:v",
                encoder.name(),
                "-preset",
                "p6",
                "-rc",
                "vbr",
                "-cq",
                "18",
                "-b:v",
                "0",
            ]
        };
        assert!(has(profile));
        assert!(has(&["-map", "0:3", "-map", "0:a?"]));
        assert!(has(&["-pix_fmt", "yuv420p"]));
        for (flag, tag) in [
            ("-colorspace", "bt709"),
            ("-color_primaries", "bt709"),
            ("-color_trc", "bt709"),
            ("-color_range", "tv"),
            ("-chroma_sample_location", "left"),
        ] {
            assert!(has(&[flag, tag]));
        }
        assert!(has(&["-c:a", "copy", "-avoid_negative_ts", "disabled"]));
        assert!(has(&[
            "-video_track_timescale",
            "15360",
            "-movie_timescale",
            "384000"
        ]));
        assert!(
            !args
                .iter()
                .any(|arg| matches!(arg.to_str(), Some("-r" | "-shortest" | "-frames:v")))
        );
    }
}

#[test]
fn rejects_missing_tools_and_unsafe_color_without_fallback() {
    let base = grid(1, 1000);
    let plan = ExportPlan::Vfr(
        verified(&samples([0, 40], base), 80)
            .vfr(&[], VfrMode::Strict)
            .unwrap(),
    );
    let mut media = test_media(base);
    media.audio_streams.clear();
    let mut tools = test_tools();
    let mut options = EncodeOptions {
        encoder: Encoder::HevcNvenc,
        quality: 0,
        container: Container::Matroska,
    };
    assert_eq!(
        build(&plan, &media, options, &tools, true),
        Err(EncodeError::InvalidQuality)
    );
    options.quality = 51;
    let video = &mut media.video_streams[1];
    video.pix_fmt = Some("yuv420p10le".into());
    video.bit_depth = Some(10);
    video.color_space = None;
    let args = build(&plan, &media, options, &tools, true).unwrap().args;
    assert!(args.windows(2).any(|pair| pair == ["-pix_fmt", "p010le"]));
    assert!(args.windows(2).any(|pair| pair == ["-f", "matroska"]));
    assert!(!args.iter().any(|arg| arg == "-colorspace"));
    assert!(matches!(
        build(&plan, &media, options, &tools, false),
        Err(EncodeError::Color(_))
    ));
    media.video_streams[1].color_transfer = Some("smpte2084".into());
    assert!(matches!(
        build(&plan, &media, options, &tools, true),
        Err(EncodeError::Color(_))
    ));
    tools.fsync = false;
    assert_eq!(
        build(&plan, &media, options, &tools, true),
        Err(EncodeError::MissingFeature("fsync"))
    );
}
