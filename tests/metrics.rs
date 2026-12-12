use truerate::domain::{
    cadence::{ContentRhythm, Recommendation, RepeatCadence, StreamTiming, assess},
    diff::{DiffError, FrameSample, Threshold, sum_abs_diff},
    stats::{AnalysisError, Dominant, analyze},
    time::{Rate, Stamp, TimeBase},
};

fn rate(num: i64, den: i64) -> Rate {
    Rate::new(num, den).unwrap()
}

fn timeline(
    count: usize,
    origin: i64,
    step: i64,
    base: TimeBase,
    changes: impl Fn(usize) -> bool,
) -> Vec<FrameSample> {
    (0..count)
        .map(|index| FrameSample {
            pts: Stamp::new(origin + index as i64 * step, base),
            difference: (index != 0).then(|| if changes(index) { 2 } else { 0 }),
        })
        .collect()
}

#[test]
fn paired_frames_have_half_the_effective_rate() {
    let base = TimeBase::new(1, 60).unwrap();
    let frames = timeline(120, -60, 1, base, |i| i % 2 == 0);
    let analysis = analyze(&frames, 1, Threshold::STANDARD, Some(Stamp::new(60, base))).unwrap();

    assert_eq!((analysis.n, analysis.k), (120, 60));
    assert_eq!(
        (
            analysis.duration_seconds,
            analysis.effective_fps,
            analysis.duplicate_percent
        ),
        (2.0, 30.0, 50.0)
    );
    assert_eq!(analysis.selected(), (0..120).step_by(2).collect::<Vec<_>>());
    assert_eq!(analysis.dominant(), &Dominant::Unique(30));
    let result = assess(&analysis, Some(rate(60, 1))).unwrap();
    assert_eq!(result.stream_timing, StreamTiming::Regular);
    assert_eq!(result.content_rhythm, ContentRhythm::Stable);
    assert_eq!(result.repeat_cadence, RepeatCadence::TwoToOne);
    assert_eq!(result.recommendation, Recommendation::InsufficientActivity);
}

#[test]
fn changing_content_can_have_regular_stream_timing() {
    let base = TimeBase::new(1, 60).unwrap();
    let frames = timeline(480, 0, 1, base, |i| {
        if i < 240 {
            i % 2 == 0
        } else {
            matches!(i % 5, 0 | 2)
        }
    });
    let analysis = analyze(&frames, 1, Threshold::STANDARD, Some(Stamp::new(480, base))).unwrap();

    assert_eq!((analysis.n, analysis.k), (480, 216));
    assert_eq!(
        (analysis.effective_fps, analysis.duplicate_percent),
        (27.0, 55.0)
    );
    assert_eq!((analysis.min_fps, analysis.max_fps), (Some(24), Some(30)));
    assert_eq!(analysis.dominant(), &Dominant::Tie(vec![24, 30]));
    let result = assess(&analysis, Some(rate(60, 1))).unwrap();
    assert_eq!(result.stream_timing, StreamTiming::Regular);
    assert_eq!(result.content_rhythm, ContentRhythm::Variable);
    assert_eq!(result.repeat_cadence, RepeatCadence::Unproven);
    assert_eq!(result.recommendation, Recommendation::Vfr);
}

#[test]
fn alternating_two_three_has_stable_content_and_two_cfr_options() {
    let base = TimeBase::new(1, 60).unwrap();
    let frames = timeline(180, 0, 1, base, |i| matches!(i % 5, 0 | 2));
    let analysis = analyze(&frames, 1, Threshold::STANDARD, Some(Stamp::new(180, base))).unwrap();

    assert_eq!((analysis.k, analysis.effective_fps), (72, 24.0));
    let result = assess(&analysis, Some(rate(60, 1))).unwrap();
    assert_eq!(result.content_rhythm, ContentRhythm::Stable);
    assert_eq!(result.repeat_cadence, RepeatCadence::TwoThree);
    assert_eq!(
        result.recommendation,
        Recommendation::Alternatives(vec![rate(24_000, 1_001), rate(24, 1)])
    );
}

#[test]
fn proven_pairs_halve_the_exact_ntsc_source_fraction() {
    let base = TimeBase::new(1, 90_000).unwrap();
    let frames: Vec<_> = (0..240)
        .map(|i| FrameSample {
            pts: Stamp::new(-900 + i * 3003 / 2, base),
            difference: (i != 0).then_some(if i % 2 == 0 { 2 } else { 0 }),
        })
        .collect();
    let end = Stamp::new(-900 + 240 * 3003 / 2, base);
    let analysis = analyze(&frames, 1, Threshold::STANDARD, Some(end)).unwrap();

    assert_eq!(analysis.k, 120);
    assert!((analysis.effective_fps - 30_000.0 / 1_001.0).abs() < 1e-12);
    let result = assess(&analysis, Some(rate(60_000, 1_001))).unwrap();
    assert_eq!(result.stream_timing, StreamTiming::Regular);
    assert_eq!(result.repeat_cadence, RepeatCadence::TwoToOne);
    let Recommendation::Cfr(target) = result.recommendation else {
        panic!("CFR erwartet")
    };
    assert_eq!(target.parts(), (30_000, 1_001));

    let missing_rate = assess(&analysis, None).unwrap();
    assert_eq!(missing_rate.stream_timing, StreamTiming::Unknown);
    assert_eq!(
        missing_rate.recommendation,
        Recommendation::Alternatives(vec![rate(30_000, 1_001), rate(30, 1)])
    );
}

#[test]
fn stream_timing_checks_even_duplicate_pts_against_the_exact_grid() {
    let base = TimeBase::new(1, 1200).unwrap();
    let mut frames = timeline(180, -10, 20, base, |i| i % 2 == 0);
    let end = Some(Stamp::new(3590, base));
    frames[31].pts = Stamp::new(frames[31].pts.pts() + 1, base);
    let analysis = analyze(&frames, 1, Threshold::STANDARD, end).unwrap();
    assert_eq!(
        assess(&analysis, Some(rate(60, 1))).unwrap().stream_timing,
        StreamTiming::Regular
    );

    frames[31].pts = Stamp::new(frames[31].pts.pts() + 1, base);
    let analysis = analyze(&frames, 1, Threshold::STANDARD, end).unwrap();
    let result = assess(&analysis, Some(rate(60, 1))).unwrap();
    assert_eq!(result.stream_timing, StreamTiming::Irregular);
    assert_eq!(result.content_rhythm, ContentRhythm::Stable);
    assert_eq!(
        result.recommendation,
        Recommendation::Alternatives(vec![rate(30_000, 1_001), rate(30, 1)])
    );

    let base = TimeBase::new(1, 1000).unwrap();
    let frames = timeline(4, 0, 41, base, |_| true);
    let analysis = analyze(&frames, 1, Threshold::STANDARD, Some(Stamp::new(167, base))).unwrap();
    // Jede Differenz zum vorigen PTS beträgt 41 ms. Am dritten PTS fehlen bereits 1 1/3 ms.
    assert_eq!(
        assess(&analysis, Some(rate(24, 1))).unwrap().stream_timing,
        StreamTiming::Irregular
    );
}

#[test]
fn still_image_keeps_only_the_first_frame() {
    let base = TimeBase::new(1, 60).unwrap();
    let frames = timeline(240, 0, 1, base, |_| false);
    let analysis = analyze(&frames, 1, Threshold::STANDARD, Some(Stamp::new(240, base))).unwrap();
    assert_eq!(analysis.selected(), &[0]);
    assert_eq!(analysis.effective_fps, 0.25);
    assert_eq!((analysis.min_fps, analysis.max_fps), (Some(0), Some(1)));
    assert_eq!(analysis.dominant(), &Dominant::None);
    let result = assess(&analysis, Some(rate(60, 1))).unwrap();
    assert_eq!(result.content_rhythm, ContentRhythm::Unknown);
    assert_eq!(result.recommendation, Recommendation::InsufficientActivity);
}

#[test]
fn gray_measurements_handle_noise_and_can_be_reclassified() {
    let images = [
        [80, 80, 80, 80],
        [81, 80, 80, 80],
        [81, 80, 81, 81],
        [83, 82, 82, 82],
    ];
    let base = TimeBase::new(1, 4).unwrap();
    let mut frames = timeline(4, 0, 1, base, |_| false);
    for (sample, pair) in frames[1..].iter_mut().zip(images.windows(2)) {
        sample.difference = Some(sum_abs_diff(&pair[0], &pair[1]).unwrap());
    }
    assert_eq!(
        frames
            .iter()
            .map(|sample| sample.difference)
            .collect::<Vec<_>>(),
        [None, Some(1), Some(2), Some(6)]
    );
    let end = Some(Stamp::new(4, base));
    let cases: [(Threshold, &[usize]); 4] = [
        (Threshold::FINE, &[0, 2, 3]),
        (Threshold::STANDARD, &[0, 3]),
        (Threshold::AGGRESSIVE, &[0]),
        (Threshold::from_hundredths(0), &[0, 1, 2, 3]),
    ];
    for (threshold, selected) in cases {
        let analysis = analyze(&frames, 4, threshold, end).unwrap();
        assert_eq!(analysis.selected(), selected);
        assert_eq!(analysis.samples(), frames);
    }
    assert_eq!(sum_abs_diff(&[0, 255, 4], &[255, 0, 1]), Ok(513));
    assert_eq!(sum_abs_diff(&[], &[]), Err(DiffError::InvalidPixelCount));
    assert_eq!(
        sum_abs_diff(&[1], &[1, 2]),
        Err(DiffError::InvalidPixelCount)
    );
}

#[test]
fn windows_are_half_open_and_use_only_visible_duration() {
    let base = TimeBase::new(1, 1000).unwrap();
    let frames: Vec<_> = [-250, 749, 750, 1749, 2997, 2998, 2999]
        .into_iter()
        .map(|pts| FrameSample {
            pts: Stamp::new(pts, base),
            difference: Some(2),
        })
        .collect();
    let end = Some(Stamp::new(3, TimeBase::new(1, 1).unwrap()));
    let analysis = analyze(&frames, 1, Threshold::STANDARD, end).unwrap();
    assert_eq!(analysis.duration_seconds, 3.25);
    assert_eq!(analysis.effective_fps, 7.0 / 3.25);
    let windows: Vec<_> = analysis
        .windows()
        .iter()
        .map(|w| (w.changes, w.duration_seconds, w.fps))
        .collect();
    assert_eq!(
        windows,
        [(2, 1.0, 2.0), (2, 1.0, 2.0), (0, 1.0, 0.0), (3, 0.25, 12.0)]
    );
    assert_eq!((analysis.min_fps, analysis.max_fps), (Some(0), Some(2)));
    assert_eq!(analysis.dominant(), &Dominant::None);

    let end = Some(Stamp::new(1, TimeBase::new(1, 8).unwrap()));
    let short = analyze(&frames[..1], 1, Threshold::STANDARD, end).unwrap();
    assert_eq!(short.windows()[0].duration_seconds, 0.375);
    assert_eq!(short.windows()[0].fps, 1.0 / 0.375);
    assert_eq!((short.min_fps, short.max_fps), (None, None));
    assert_eq!(
        assess(&short, Some(rate(60, 1))).unwrap().stream_timing,
        StreamTiming::Unknown
    );
}

#[test]
fn reports_missing_and_inconsistent_measurements() {
    let base = TimeBase::new(1, 60).unwrap();
    let mut frames = timeline(2, 0, 1, base, |_| true);
    let end = Some(Stamp::new(2, base));
    let threshold = Threshold::STANDARD;
    assert_eq!(
        analyze(&[], 1, threshold, end),
        Err(AnalysisError::NoSamples)
    );
    assert_eq!(
        analyze(&frames, 0, threshold, end),
        Err(AnalysisError::NoPixels)
    );
    assert_eq!(
        analyze(&frames, 1, threshold, None),
        Err(AnalysisError::MissingEnd)
    );
    assert_eq!(
        analyze(&frames, 1, threshold, Some(frames[1].pts)),
        Err(AnalysisError::FrameOutsideSpan)
    );
    frames[1].difference = None;
    assert_eq!(
        analyze(&frames, 1, threshold, end),
        Err(AnalysisError::MissingDifference(1))
    );
    frames[1].difference = Some(256);
    assert_eq!(
        analyze(&frames, 1, threshold, end),
        Err(AnalysisError::InvalidDifference(1))
    );
    frames[1].pts = Stamp::new(-1, base);
    assert_eq!(
        analyze(&frames, 1, threshold, end),
        Err(AnalysisError::UnorderedPts)
    );
    frames[1].pts = Stamp::new(1, TimeBase::new(1, 120).unwrap());
    assert_eq!(
        analyze(&frames, 1, threshold, end),
        Err(AnalysisError::MixedTimeBases)
    );
}

#[test]
fn quantization_can_put_two_frames_on_the_same_tick() {
    let base = TimeBase::new(1, 30).unwrap();
    let frames = timeline(2, 0, 0, base, |_| true);
    let analysis = analyze(&frames, 1, Threshold::STANDARD, Some(Stamp::new(1, base))).unwrap();
    assert_eq!(analysis.selected(), &[0, 1]);
    assert_eq!(
        assess(&analysis, Some(rate(60, 1))).unwrap().stream_timing,
        StreamTiming::Regular
    );
}

#[test]
fn content_stability_uses_the_inclusive_ninety_percent_rule() {
    let base = TimeBase::new(1, 60).unwrap();
    let end = Some(Stamp::new(600, base));
    for (rates, rhythm, recommendation) in [
        (
            [25, 25, 25, 25, 25, 25, 24, 24, 26, 30],
            ContentRhythm::Stable,
            Recommendation::Cfr(rate(25, 1)),
        ),
        (
            [25, 25, 25, 25, 25, 25, 24, 30, 26, 30],
            ContentRhythm::Variable,
            Recommendation::Vfr,
        ),
        (
            [25, 25, 25, 25, 25, 24, 24, 24, 24, 24],
            ContentRhythm::Ambiguous,
            Recommendation::Alternatives(vec![rate(24_000, 1_001), rate(24, 1), rate(25, 1)]),
        ),
        (
            [27; 10],
            ContentRhythm::Stable,
            Recommendation::NoMatchingRate,
        ),
    ] {
        let frames = timeline(600, 0, 1, base, |i| i % 60 < rates[i / 60]);
        let analysis = analyze(&frames, 1, Threshold::STANDARD, end).unwrap();
        let result = assess(&analysis, Some(rate(60, 1))).unwrap();
        assert_eq!(result.content_rhythm, rhythm);
        assert_eq!(result.recommendation, recommendation);
    }
}
