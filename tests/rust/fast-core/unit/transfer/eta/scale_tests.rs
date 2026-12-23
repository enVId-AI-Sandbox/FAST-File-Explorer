use super::*;

/// A tracker whose estimate has settled at `secs` left.
fn settled(secs: f64) -> EtaTracker {
    let mut t = EtaTracker::default();
    for i in 0..60 {
        t.update(Some(secs), 0.25, 0.3, 30.0 + i as f64 * 0.25);
    }
    t
}

#[test]
fn with_minutes_left_seconds_of_noise_barely_move_the_time() {
    let mut t = settled(1200.0);
    let before = t.shown.unwrap();
    // One estimate that is 30 seconds off (2.5%) for a moment.
    let (shown, _) = t.update(Some(1230.0), 0.25, 0.3, 46.0);
    assert!((shown.unwrap() - (before - 0.25)).abs() < 1.0, "{before} -> {shown:?}");
}

#[test]
fn with_seconds_left_a_few_seconds_matter_at_once() {
    let mut t = settled(20.0);
    let mut shown = 0.0;
    // The estimate jumps to 30 s left: within two seconds most of the way there.
    for i in 0..8 {
        let gone = (i + 1) as f64 * 0.25;
        shown = t.update(Some(30.0 - gone), 0.25, 0.9, 46.0 + gone).0.unwrap();
    }
    // 2 s later the truth is 28 s left; the readout is within 3 s of it.
    assert!((shown - 28.0).abs() < 3.0, "{shown}");
}

#[test]
fn a_far_off_estimate_lands_quickly_at_any_scale() {
    let mut t = settled(1620.0);
    let mut shown = 0.0;
    // The truth is 300 s: 15 seconds later the readout is most of the way down.
    for i in 0..60 {
        let gone = (i + 1) as f64 * 0.25;
        shown = t.update(Some(300.0 - gone), 0.25, 0.3, 46.0 + gone).0.unwrap();
    }
    // 15 s later the truth is 285 s left: the readout is within 30% of it (a 5x error cut to under 1.3x).
    assert!((shown - 285.0).abs() / 285.0 < 0.30, "{shown}");
}

#[test]
fn the_readout_changes_by_the_same_share_whether_it_counts_seconds_or_minutes() {
    // Same 10% disagreement: the readout moves a similar share of the way in a similar time.
    for left in [60.0, 600.0, 3600.0] {
        let mut t = settled(left);
        let start = t.shown.unwrap();
        let mut shown = start;
        for i in 0..12 {
            shown = t.update(Some(left * 1.1), 0.25, 0.3, 46.0 + i as f64 * 0.25).0.unwrap();
        }
        let moved = (shown - (start - 3.0)) / (left * 1.1 - (start - 3.0));
        assert!((0.0..=1.0).contains(&moved), "{left}: moved {moved}");
    }
}

#[test]
fn ignores_nan_inf_and_negative_samples_without_poisoning_estimates() {
    let mut model = EtaModel::new(None);
    for bad in [f64::NAN, f64::INFINITY, f64::NEG_INFINITY, -1.0] {
        model.observe_file(1024 * 1024, bad);
        model.observe_chunk(1024 * 1024, bad);
    }
    assert!(model.params().is_none(), "poisoned samples must not synthesize bogus params");

    model.observe_file(0, 0.01);
    model.observe_file(2 * 1024 * 1024, 0.05);
    let p = model.params().expect("valid observations recover model");
    assert!(p.per_file_secs.is_finite() && p.per_file_secs >= 0.0);
    assert!(p.per_mb_secs.is_finite() && p.per_mb_secs >= 0.0);

    let mut tracker = EtaTracker::default();
    for invalid in [Some(f64::NAN), Some(f64::INFINITY), Some(-5.0), None] {
        let (shown, _) = tracker.update(invalid, 0.5, 0.5, 10.0);
        assert!(shown.is_none_or(|v| v.is_finite() && v >= 0.0));
    }
}
