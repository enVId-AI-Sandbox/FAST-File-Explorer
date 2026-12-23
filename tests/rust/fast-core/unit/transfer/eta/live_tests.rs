use super::*;

/// Runs a job whose speed (share per second) is given by `speed(t)`; returns (t, estimated total secs) each second.
fn run(total: f64, speed: impl Fn(f64) -> f64, model: Option<f64>) -> Vec<(f64, f64)> {
    let (mut lr, mut share, mut t) = (LiveRate::default(), 0.0f64, 0.0f64);
    let mut out = Vec::new();
    while share < 1.0 && t < total * 5.0 {
        t += 0.25;
        share = (share + speed(t) * 0.25).min(1.0);
        let live = lr.update(t, share).and_then(|_| lr.remaining(share));
        if let Some(left) = blend_estimates(model, live, t, share) {
            out.push((t, t + left));
        }
    }
    out
}

fn at(v: &[(f64, f64)], t: f64) -> f64 {
    v.iter().find(|p| p.0 >= t).unwrap().1
}

#[test]
fn a_steady_job_is_estimated_closely_within_seconds() {
    // 200 seconds in all.
    let v = run(200.0, |_| 1.0 / 200.0, None);
    for t in [5.0, 20.0, 100.0] {
        let est = at(&v, t);
        assert!((est - 200.0).abs() / 200.0 < 0.05, "at {t}s the job was said to take {est}s");
    }
}

#[test]
fn a_model_that_is_ten_times_off_is_overruled_quickly() {
    // The model says 27 minutes (1620s ahead); the job takes 270s.
    let v = run(270.0, |_| 1.0 / 270.0, Some(1620.0));
    let est = at(&v, 10.0);
    assert!((est - 270.0).abs() / 270.0 < 0.15, "after 10s: {est}");
    let est = at(&v, 30.0);
    assert!((est - 270.0).abs() / 270.0 < 0.05, "after 30s: {est}");
}

#[test]
fn a_burst_at_the_start_does_not_ruin_the_estimate() {
    // A cache soaks up the first two seconds at 20x speed, then the real speed (270 s job).
    let v = run(270.0, |t| if t < 2.0 { 20.0 / 270.0 } else { 1.0 / 270.0 }, None);
    // The burst did 15% of the job in 2 s: the job takes 2 + 0.85 * 270 s in all.
    let truth = 2.0 + 0.85 * 270.0;
    let est = at(&v, 30.0);
    assert!((est - truth).abs() / truth < 0.08, "after 30s: {est} vs {truth}");
}

#[test]
fn a_real_change_of_speed_lands_within_seconds() {
    // 100 s at one speed, then twice as fast: the job (done 40% in the first 100s) ends at 100 + 60%/(2/250).
    let speed = |t: f64| if t < 100.0 { 0.4 / 100.0 } else { 2.0 * 0.4 / 100.0 };
    let v = run(250.0, speed, None);
    let truth = 100.0 + 0.6 / (0.8 / 100.0);
    let est = at(&v, 112.0);
    assert!((est - truth).abs() / truth < 0.12, "12s after the change: {est} vs {truth}");
    let est = at(&v, 130.0);
    assert!((est - truth).abs() / truth < 0.05, "30s after: {est} vs {truth}");
}

#[test]
fn jitter_does_not_make_the_number_jump() {
    // Speed wobbles +-40% every second; the estimate stays within 10% of the truth.
    let v = run(300.0, |t| (1.0 + 0.4 * (t * std::f64::consts::TAU).sin()) / 300.0, None);
    for (t, est) in v.iter().filter(|p| p.0 > 15.0 && p.0 < 250.0) {
        assert!((est - 300.0).abs() / 300.0 < 0.10, "at {t}s: {est}");
    }
}

#[test]
fn a_stall_stretches_the_estimate_instead_of_dividing_by_zero() {
    let mut lr = LiveRate::default();
    let mut share = 0.0;
    for i in 1..=40 {
        let t = i as f64 * 0.5;
        share += 0.002;
        lr.update(t, share);
    }
    let before = lr.remaining(share).unwrap();
    for i in 41..=100 {
        lr.update(i as f64 * 0.5, share);
    }
    let after = lr.remaining(share).filter(|r| r.is_finite());
    assert!(after.is_none_or(|a| a > before * 2.0), "{before} then {after:?}");
}

#[test]
fn the_screenshot_case() {
    // 12% done after 46 s (37 MB/s, 570 files/s, 128k files and 9.7 GB left): about 5.5 minutes, not 27.
    let mut lr = LiveRate::default();
    for i in 1..=46 {
        lr.update(i as f64, 0.12 * i as f64 / 46.0);
    }
    let left = blend_estimates(Some(27.0 * 60.0), lr.remaining(0.12), 46.0, 0.12).unwrap();
    assert!((left - 337.0).abs() < 40.0, "{left}");
}
