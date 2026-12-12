use super::*;

#[test]
fn profiles_are_gated_by_the_filter_they_require() {
    for (feature, vfr_allowed, cfr_allowed) in [
        ("fsync", false, true),
        ("fps", true, false),
        ("setts", false, false),
    ] {
        let case = Fixture::new("silent");
        fs::write(case.root.join(format!("ohne-{feature}")), []).unwrap();
        let q = case.queue("Cache");
        case.analyze(&q);
        for (generation, mode, allowed) in [
            (1, vfr(), vfr_allowed),
            (2, ExportMode::Cfr(Rate::new(25, 1).unwrap()), cfr_allowed),
        ] {
            case.export(&q, generation, 0, mode);
            let outcome = finished(&q, generation);
            if allowed {
                assert!(exported(outcome).is_file());
            } else {
                expect_failure(outcome, feature);
            }
        }
        case.check_source("silent");
        shutdown(&q);
        case.no_temporary_dirs();
    }
}
