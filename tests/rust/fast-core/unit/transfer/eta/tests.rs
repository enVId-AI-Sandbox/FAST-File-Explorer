use super::*;

// Simulated device: 4 ms per file plus 100 MB/s.
const A: f64 = 0.004;
const B: f64 = 0.01;
fn cost(bytes: u64) -> f64 {
    A + B * bytes as f64 / MB
}

fn feed_mixed(m: &mut EtaModel) {
    for i in 0..400u64 {
        let size = match i % 10 {
            0 => 50 * MB as u64,
            1 | 2 => 2 * MB as u64,
            _ => 4096 + i * 13,
        };
        m.observe_file(size, cost(size));
    }
}

#[test]
fn recovers_both_parameters_from_mixed_sizes() {
    let mut m = EtaModel::new(None);
    feed_mixed(&mut m);
    let p = m.params().unwrap();
    assert!((p.per_file_secs - A).abs() / A < 0.02, "a = {}", p.per_file_secs);
    assert!((p.per_mb_secs - B).abs() / B < 0.02, "b = {}", p.per_mb_secs);
}

#[test]
fn small_file_job_is_predicted_far_better_than_mb_per_sec() {
    // Phase 1 copied a few big files, phase 2 is 100k tiny files.
    let mut m = EtaModel::new(None);
    feed_mixed(&mut m);
    let files_left = 100_000u64;
    let bytes_left = files_left * 2048;
    let truth = files_left as f64 * cost(2048);

    let est = m.estimate(files_left, bytes_left, 1).unwrap();
    assert!((est.seconds - truth).abs() / truth < 0.05, "est {} truth {}", est.seconds, truth);
    assert_eq!(est.display, DisplayMode::Files);

    // What a throughput-only estimate (Explorer style) would say.
    let naive = bytes_left as f64 / MB * B;
    assert!(truth / naive > 100.0, "MB/s-only is off by {}x", truth / naive);
}

#[test]
fn large_file_job_shows_bytes_mode() {
    let mut m = EtaModel::new(None);
    feed_mixed(&mut m);
    let est = m.estimate(3, 3 * 4096 * MB as u64, 1).unwrap();
    assert_eq!(est.display, DisplayMode::Bytes);
    assert!((est.seconds - 3.0 * cost(4096 * MB as u64)).abs() < 1.0);
}

#[test]
fn uniform_sizes_fall_back_sensibly() {
    // All tiny, no throughput evidence: everything is overhead.
    let mut m = EtaModel::new(None);
    for _ in 0..50 {
        m.observe_file(1000, 0.005);
    }
    let p = m.params().unwrap();
    assert!((p.per_file_secs - 0.005).abs() < 1e-9);
    assert_eq!(p.per_mb_secs, 0.0);

    // All large and equal: everything is throughput.
    let mut m = EtaModel::new(None);
    for _ in 0..50 {
        m.observe_file(100 * MB as u64, 1.0);
    }
    let p = m.params().unwrap();
    assert_eq!(p.per_file_secs, 0.0);
    assert!((p.per_mb_secs - 0.01).abs() < 1e-9);
}

#[test]
fn prior_and_chunks_give_an_estimate_before_any_file_finishes() {
    let mut none = EtaModel::new(None);
    assert!(none.estimate(10, 1000, 1).is_none());

    let prior = EtaParams { per_file_secs: 0.002, per_mb_secs: 0.02 };
    let mut m = EtaModel::new(Some(prior));
    assert_eq!(m.params(), Some(prior));

    // First big file is mid-flight at 200 MB/s.
    m.observe_chunk(8 * MB as u64, 0.04);
    let p = m.params().unwrap();
    assert!((p.per_mb_secs - 0.005).abs() < 1e-9);
    assert_eq!(p.per_file_secs, 0.002);
}

#[test]
fn workers_divide_the_estimate() {
    let mut a = EtaModel::new(Some(EtaParams { per_file_secs: 0.01, per_mb_secs: 0.0 }));
    let mut b = a.clone();
    let one = a.estimate(1000, 0, 1).unwrap().seconds;
    let four = b.estimate(1000, 0, 4).unwrap().seconds;
    assert!((one / four - 4.0).abs() < 1e-9);
}

#[test]
fn adapts_when_the_device_slows_down() {
    let mut m = EtaModel::new(None);
    feed_mixed(&mut m);
    // Device becomes 5x slower per file (e.g. antivirus kicks in).
    for i in 0..1500u64 {
        let size = if i % 10 == 0 { 20 * MB as u64 } else { 4096 + i };
        m.observe_file(size, 5.0 * A + B * size as f64 / MB);
    }
    let p = m.params().unwrap();
    assert!((p.per_file_secs - 5.0 * A).abs() / (5.0 * A) < 0.1, "a = {}", p.per_file_secs);
}
