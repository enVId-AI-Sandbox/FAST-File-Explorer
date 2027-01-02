use super::*;
use crate::transfer::engine::{TransferError, Progress};
use crate::transfer::eta::DisplayMode;
use crate::transfer::strategy::Plan;

fn route(src: &str, dst: &str, sm: Media, dm: Media) -> Route {
    Route { src: src.into(), dst: dst.into(), src_media: sm, dst_media: dm, src_name: src.into(), dst_name: dst.into() }
}

fn done(route: Route, files: u64, bytes: u64, secs: f64, a: f64, b: f64) -> Progress {
    Progress {
        id: 1,
        op: Op::Copy,
        phase: Phase::Done,
        strategy: Some(Strategy::SmallParallel),
        dest_dir: String::new(),
        files_total: files,
        files_done: files,
        bytes_total: bytes,
        bytes_done: bytes,
        skipped: 0,
        bytes_per_sec: 0.0,
        files_per_sec: 0.0,
        eta_secs: None,
        eta_confidence: 0.0,
        display: DisplayMode::Files,
        overhead_share: 0.5,
        current: String::new(),
        errors: Vec::<TransferError>::new(),
        error_count: 0,
        elapsed_secs: secs,
        learned: Some(EtaParams { per_file_secs: a, per_mb_secs: b }),
        fraction: 1.0,
        avg_bytes_per_sec: bytes as f64 / secs,
        avg_files_per_sec: files as f64 / secs,
        peak_bytes_per_sec: bytes as f64 / secs * 1.5,
        peak_files_per_sec: files as f64 / secs * 1.5,
        route: Some(route),
        plan: Some(Plan {
            strategy: Strategy::SmallParallel,
            small_workers: 8,
            large_workers: 1,
            buffer_bytes: 1 << 20,
            large_threshold: 32 << 20,
            try_clone: false,
        }),
        prediction: None,
        conflict: None,
        priority: 1,
        limit_bps: 0,
        max_secs: 0,
        timed_out: false,
        queued_ahead: 0,
        queued_disk: None,
        active_files: Vec::new(),
        counting: false,
        reading_stalled: false,
        data_secs: 0.0,
        meta_secs: 0.0,
        meta_breakdown: crate::transfer::engine::MetaBreakdown::default(),
        time_split_measured: false,
        method: Some(Method::Native),
    }
}

const NOW: i64 = 1_700_000_000;

#[test]
fn records_only_transfers_that_teach_something() {
    let mut h = History::default();
    let r = route("C:\\", "U:\\", Media::Ssd, Media::Network);
    assert!(h.record(&done(r.clone(), 100, 10_000_000, 3.0, 0.01, 0.01), NOW, 50));
    let mut cancelled = done(r.clone(), 100, 10_000_000, 3.0, 0.01, 0.01);
    cancelled.phase = Phase::Cancelled;
    cancelled.elapsed_secs = 1.0;
    assert!(!h.record(&cancelled, NOW, 50), "stopped too early to tell anything");
    let mut failed = done(r.clone(), 100, 10_000_000, 3.0, 0.01, 0.01);
    failed.phase = Phase::Failed;
    assert!(!h.record(&failed, NOW, 50));
    let mut instant = done(r.clone(), 100, 0, 3.0, 0.01, 0.01);
    instant.plan.as_mut().unwrap().strategy = Strategy::Rename;
    instant.elapsed_secs = 0.004;
    assert!(h.record(&instant, NOW, 50), "an instant move is remembered however short it was");
    assert!(!h.record(&done(r.clone(), 100, 10_000_000, 0.05, 0.01, 0.01), NOW, 50), "too short to time");
    assert!(!h.record(&done(r.clone(), 100, 10_000_000, 3.0, 0.01, 0.01), NOW, 0), "limit 0 stores nothing");
    // A stopped job that ran for a while is kept.
    let mut stopped = done(r.clone(), 100, 10_000_000, 6.0, 0.01, 0.01);
    stopped.phase = Phase::Cancelled;
    assert!(h.record(&stopped, NOW, 50));
    assert_eq!(h.len(), 3);
}

#[test]
fn counts_how_each_method_has_done() {
    let mut h = History::default();
    let r = route("C:\\", "D:\\", Media::Ssd, Media::Hdd);
    for _ in 0..3 {
        let mut p = done(r.clone(), 10, 10_000_000, 2.0, 0.01, 0.01);
        p.method = Some(Method::Robocopy);
        assert!(h.record(&p, NOW, 50));
    }
    let mut native = done(r.clone(), 10, 10_000_000, 1.0, 0.01, 0.01);
    native.method = Some(Method::Native);
    assert!(h.record(&native, NOW, 50));
    let jobs = crate::meter::route_for("delete", Path::new("C:\\x"), &[]);
    assert!(h.record_job(&jobs, true, 100, 0, 5.0, 0, NOW, 50));
    let jobs = h.job_stats();
    assert_eq!(jobs.len(), 1);
    assert_eq!((jobs[0].kind.as_str(), jobs[0].uses), ("delete", 1));
    assert!((jobs[0].avg_items_per_sec - 20.0).abs() < 0.01);
    assert_eq!(h.instant_moves(), 0);
    let stats = h.method_stats();
    let robo = stats.iter().find(|s| s.method == Method::Robocopy).unwrap();
    assert_eq!(robo.uses, 3);
    assert!((robo.avg_bytes_per_sec - 5_000_000.0).abs() < 1.0);
    assert_eq!(stats.iter().find(|s| s.method == Method::Native).unwrap().uses, 1, "a delete is not a copy method");
}

#[test]
fn instant_moves_never_shape_an_estimate() {
    let mut h = History::default();
    let r = route("C:\\", "C:\\", Media::Ssd, Media::Ssd);
    let mut instant = done(r.clone(), 100, 0, 3.0, 0.004, 0.01);
    instant.plan.as_mut().unwrap().strategy = Strategy::Rename;
    assert!(h.record(&instant, NOW, 50));
    let q = Query { route: r, files: 100, bytes: 0, is_move: true };
    assert!(h.predict(&q, NOW).is_none());
}

#[test]
fn limit_drops_oldest_first() {
    let mut h = History::default();
    let r = route("C:\\", "D:\\", Media::Ssd, Media::Ssd);
    for i in 0..10 {
        h.record(&done(r.clone(), 10 + i, 1_000_000, 1.0, 0.01, 0.01), NOW + i as i64, 4);
    }
    assert_eq!(h.len(), 4);
    assert_eq!(h.records.front().unwrap().files, 16);
    h.trim(2);
    assert_eq!(h.len(), 2);
}

#[test]
fn predicts_from_similar_transfers_not_dissimilar_ones() {
    let mut h = History::default();
    let nas = route("C:\\", "U:\\", Media::Ssd, Media::Network);
    // Many small files to the NAS: 5 ms of overhead each, slow data.
    for i in 0..4 {
        h.record(&done(nas.clone(), 2000 + i * 100, 40_000_000, 12.0, 0.005, 0.03), NOW, 100);
    }
    // Huge files to the NAS: negligible overhead, fast data.
    for _ in 0..4 {
        h.record(&done(nas.clone(), 2, 8_000_000_000, 70.0, 0.05, 0.008), NOW, 100);
    }
    let small_job = Query { route: nas.clone(), files: 3000, bytes: 60_000_000, is_move: false };
    let p = h.predict(&small_job, NOW).unwrap();
    assert!(p.same_route);
    assert!(p.params.per_file_secs > 0.004 && p.params.per_mb_secs > 0.02, "learned the small-file profile: {p:?}");
    // 3000 files at ~6 ms each over ~8 workers... close to the recorded 12 s scaled by 1.5.
    assert!((p.typical_secs - 18.0).abs() < 4.0, "typical {}", p.typical_secs);

    let big_job = Query { route: nas.clone(), files: 2, bytes: 4_000_000_000, is_move: false };
    let p = h.predict(&big_job, NOW).unwrap();
    assert!(p.params.per_mb_secs < 0.012, "big-file profile: {p:?}");
    assert!((p.typical_secs - 35.0).abs() < 8.0, "typical {}", p.typical_secs);
}

#[test]
fn falls_back_to_same_media_and_refuses_unrelated_routes() {
    let mut h = History::default();
    h.record(&done(route("C:\\", "U:\\", Media::Ssd, Media::Network), 500, 50_000_000, 5.0, 0.01, 0.02), NOW, 100);
    // A different NAS drive letter, same kind of devices: usable, but not "same route".
    let other = Query { route: route("C:\\", "V:\\", Media::Ssd, Media::Network), files: 500, bytes: 50_000_000, is_move: false };
    let p = h.predict(&other, NOW).unwrap();
    assert!(!p.same_route);
    // SSD to HDD says nothing about SSD to network.
    let unrelated = Query { route: route("C:\\", "E:\\", Media::Ssd, Media::Hdd), files: 500, bytes: 50_000_000, is_move: false };
    assert!(h.predict(&unrelated, NOW).is_none());
    // The very same route still says something about a job of a completely different shape, but not much of it
    // was measured on files like these, and that shows.
    let huge = Query { route: route("C:\\", "U:\\", Media::Ssd, Media::Network), files: 2, bytes: 50_000_000_000, is_move: false };
    let p = h.predict(&huge, NOW).unwrap();
    assert!(p.same_route && p.shape_match < 0.2, "{p:?}");
    // Another route of the same kind of devices is only used when the shape is alike.
    let huge_elsewhere = Query { route: route("C:\\", "V:\\", Media::Ssd, Media::Network), files: 2, bytes: 50_000_000_000, is_move: false };
    assert!(h.predict(&huge_elsewhere, NOW).is_none());
    assert!(History::default().predict(&other, NOW).is_none());
}

#[test]
fn one_transfer_is_enough_to_estimate_a_job_of_another_shape() {
    let nas = route("S:\\", "A:\\", Media::Network, Media::Ssd);
    // One earlier transfer: 20 big files at about 40 MB/s, no fitted costs, half of it per-file overhead.
    let mut h = History::default();
    let mut p = done(nas.clone(), 20, 8_000_000_000, 200.0, 0.0, 0.0);
    p.learned = None;
    p.overhead_share = 0.05;
    assert!(h.record(&p, NOW, 100));
    // A job of 143,000 small files (10.8 GB) on the same route now has an estimate, and it is not the
    // naive "bytes over bandwidth" one: every file costs at least the route's default per-file time.
    let q = Query { route: nas.clone(), files: 143_000, bytes: 10_800_000_000, is_move: false };
    let pr = h.predict(&q, NOW).expect("one transfer on the route is enough");
    assert!(pr.same_route && pr.samples == 1);
    assert!(pr.params.per_file_secs >= 0.010, "{pr:?}");
    let naive = 10_800_000_000f64 / (8_000_000_000f64 / 200.0);
    assert!(pr.typical_secs > naive, "{} vs {}", pr.typical_secs, naive);
    // And the other way round: one small-file run, then a few big files.
    let mut h = History::default();
    let mut p = done(nas.clone(), 30_000, 2_000_000_000, 120.0, 0.0, 0.0);
    p.learned = None;
    p.overhead_share = 0.8;
    assert!(h.record(&p, NOW, 100));
    let q = Query { route: nas, files: 3, bytes: 6_000_000_000, is_move: false };
    let pr = h.predict(&q, NOW).unwrap();
    assert!(pr.typical_secs > 1.0 && pr.typical_secs.is_finite(), "{pr:?}");
    assert!(pr.shape_match < 0.2);
}

#[test]
fn records_of_a_like_shape_count_most() {
    let nas = route("S:\\", "A:\\", Media::Network, Media::Ssd);
    let mut h = History::default();
    // Big files go at 100 MB/s; small files crawl at 5 ms each.
    h.record(&done(nas.clone(), 10, 10_000_000_000, 100.0, 0.05, 0.01), NOW, 100);
    h.record(&done(nas.clone(), 20_000, 400_000_000, 100.0, 0.005, 0.02), NOW, 100);
    let small = h.predict(&Query { route: nas.clone(), files: 15_000, bytes: 300_000_000, is_move: false }, NOW).unwrap();
    let big = h.predict(&Query { route: nas, files: 8, bytes: 8_000_000_000, is_move: false }, NOW).unwrap();
    assert!(small.params.per_mb_secs > big.params.per_mb_secs, "small {small:?} big {big:?}");
    assert!(big.params.per_file_secs > small.params.per_file_secs);
}

#[test]
fn recent_transfers_outweigh_old_ones() {
    let mut h = History::default();
    let r = route("C:\\", "D:\\", Media::Ssd, Media::Ssd);
    let old = NOW - 400 * 86_400;
    h.record(&done(r.clone(), 1000, 100_000_000, 10.0, 0.02, 0.01), old, 100);
    h.record(&done(r.clone(), 1000, 100_000_000, 2.0, 0.004, 0.002), NOW, 100);
    let q = Query { route: r, files: 1000, bytes: 100_000_000, is_move: false };
    let p = h.predict(&q, NOW).unwrap();
    assert!(p.typical_secs < 2.5, "recent run dominates: {}", p.typical_secs);
}

#[test]
fn saves_compactly_and_round_trips() {
    let d = tempfile::tempdir().unwrap();
    let file = d.path().join("history.bin");
    let mut h = History::default();
    let nas = route("C:\\", "U:\\", Media::Ssd, Media::Network);
    let usb = route("C:\\", "F:\\", Media::Ssd, Media::Removable);
    for i in 0..200 {
        let r = if i % 2 == 0 { nas.clone() } else { usb.clone() };
        h.record(&done(r, 50 + i, 5_000_000, 2.0, 0.01, 0.01), NOW + i as i64, 500);
    }
    h.save(&file).unwrap();
    let size = std::fs::metadata(&file).unwrap().len();
    assert!(size < 200 * 90, "200 records take {size} bytes");
    let again = History::load(&file);
    assert_eq!(again.len(), 200);
    let q = Query { route: nas, files: 100, bytes: 5_000_000, is_move: false };
    assert_eq!(h.predict(&q, NOW + 300), again.predict(&q, NOW + 300));
    let info = again.info(&file);
    assert_eq!((info.records, info.routes), (200, 2));
    assert_eq!(info.bytes, size);
}

#[test]
fn trimming_then_saving_drops_unused_drive_names() {
    let d = tempfile::tempdir().unwrap();
    let file = d.path().join("history.bin");
    let mut h = History::default();
    h.record(&done(route("C:\\", "U:\\", Media::Ssd, Media::Network), 50, 5_000_000, 2.0, 0.01, 0.01), NOW, 10);
    h.record(&done(route("C:\\", "D:\\", Media::Ssd, Media::Ssd), 50, 5_000_000, 2.0, 0.01, 0.01), NOW + 1, 10);
    h.trim(1);
    h.save(&file).unwrap();
    let again = History::load(&file);
    assert_eq!(again.names, vec!["C:\\".to_string(), "D:\\".to_string()]);
    let q = Query { route: route("C:\\", "D:\\", Media::Ssd, Media::Ssd), files: 50, bytes: 5_000_000, is_move: false };
    assert!(again.predict(&q, NOW + 2).unwrap().same_route);
}

#[test]
fn damaged_or_foreign_files_load_as_empty() {
    let d = tempfile::tempdir().unwrap();
    let file = d.path().join("history.bin");
    assert!(History::load(&file).is_empty());
    std::fs::write(&file, b"garbage that is not bincode").unwrap();
    assert!(History::load(&file).is_empty());
}

fn with_method(mut p: Progress, m: Method) -> Progress {
    p.method = Some(m);
    p
}

#[test]
fn chooses_the_method_that_was_faster_on_similar_jobs() {
    let r = route("C:\\", "Z:\\", Media::Ssd, Media::Network);
    let q = Query { route: r.clone(), files: 100, bytes: 4 << 30, is_move: false };
    let both = [Method::Native, Method::Robocopy];
    let mut h = History::default();
    // No history: built-in.
    assert_eq!(h.choose_method(&q, &both, false, NOW), Method::Native);
    // Two built-in runs at 100 MB/s.
    for _ in 0..2 {
        h.record(&with_method(done(r.clone(), 100, 4 << 30, 40.0, 0.0, 0.0), Method::Native), NOW, 100);
    }
    // Without exploring, nothing else is tried.
    assert_eq!(h.choose_method(&q, &both, false, NOW), Method::Native);
    // With exploring, a big job tries the unmeasured one.
    assert_eq!(h.choose_method(&q, &both, true, NOW), Method::Robocopy);
    // A small job never gambles.
    let small = Query { bytes: 10 << 20, ..q.clone() };
    assert_eq!(h.choose_method(&small, &both, true, NOW), Method::Native);
    // Robocopy measured twice and clearly faster: it wins.
    for _ in 0..2 {
        h.record(&with_method(done(r.clone(), 100, 4 << 30, 25.0, 0.0, 0.0), Method::Robocopy), NOW, 100);
    }
    assert_eq!(h.choose_method(&q, &both, true, NOW), Method::Robocopy);
    // Robocopy only 5% faster than built-in is within noise: stay put.
    let mut h2 = History::default();
    for _ in 0..2 {
        h2.record(&with_method(done(r.clone(), 100, 4 << 30, 40.0, 0.0, 0.0), Method::Native), NOW, 100);
        h2.record(&with_method(done(r.clone(), 100, 4 << 30, 38.5, 0.0, 0.0), Method::Robocopy), NOW, 100);
    }
    assert_eq!(h2.choose_method(&q, &both, true, NOW), Method::Native);
    // A different route says nothing about this one.
    let other = Query { route: route("C:\\", "E:\\", Media::Ssd, Media::Hdd), ..q };
    assert_eq!(h.choose_method(&other, &both, true, NOW), Method::Native);
}

#[test]
fn runs_of_automated_tasks_teach_the_estimates() {
    let mut h = History::default();
    let r = route("C:\\", "D:\\", Media::Ssd, Media::Hdd);
    assert!(!h.record_external(&r, 0, 100, 5.0, 0, 1, 10), "nothing moved, nothing learned");
    assert!(!h.record_external(&r, 5, 100, 0.05, 0, 1, 10), "too quick to time");
    assert!(h.record_external(&r, 50, 500_000_000, 10.0, 0, 1_000, 10));
    assert!(h.record_external(&r, 50, 500_000_000, 10.0, 0, 2_000, 10));
    let q = Query { route: r, files: 50, bytes: 500_000_000, is_move: false };
    let p = h.predict(&q, 3_000).expect("a prediction from task runs");
    assert!(p.same_route && p.samples >= 2);
    assert!((p.typical_secs - 10.0).abs() < 2.0, "{}", p.typical_secs);
}

#[test]
fn compact_names_drops_unreferenced_route_strings_and_remaps_records() {
    let mut h = History::default();
    let r1 = route("A:\\", "B:\\", Media::Ssd, Media::Hdd);
    let r2 = route("C:\\", "D:\\", Media::Ssd, Media::Hdd);
    assert!(h.record_external(&r1, 10, 100_000_000, 2.0, 0, 1_000, 10));
    assert!(h.record_external(&r2, 20, 200_000_000, 4.0, 0, 2_000, 10));
    assert_eq!(h.names.len(), 4);
    h.trim(1);
    assert_eq!(h.names.len(), 4);
    h.compact_names();
    assert_eq!(h.names.len(), 2);
    assert_eq!(h.records.len(), 1);
    assert_eq!(h.names[h.records[0].src as usize], "C:\\");
    assert_eq!(h.names[h.records[0].dst as usize], "D:\\");
}
