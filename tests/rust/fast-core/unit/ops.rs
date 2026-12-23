use super::*;

fn tree() -> tempfile::TempDir {
    let d = tempfile::tempdir().unwrap();
    for dir in ["a/b/c", "a/d", "e"] {
        std::fs::create_dir_all(d.path().join(dir)).unwrap();
    }
    for f in ["a/1.txt", "a/b/2.txt", "a/b/c/3.txt", "a/d/4.txt", "e/5.txt", "6.txt"] {
        std::fs::write(d.path().join(f), b"data").unwrap();
    }
    d
}

#[test]
fn permanent_delete_removes_everything_and_reports_progress() {
    let d = tree();
    let targets = vec![d.path().join("a"), d.path().join("6.txt")];
    let reports = Mutex::new(Vec::new());
    let end = delete_with_progress(7, &targets, true, 2, Arc::new(AtomicBool::new(false)), |p| {
        reports.lock().push(p)
    });
    assert_eq!(end, DeletePhase::Done);
    assert!(!d.path().join("a").exists());
    assert!(!d.path().join("6.txt").exists());
    assert!(d.path().join("e/5.txt").exists(), "unselected items are untouched");
    let reports = reports.into_inner();
    let last = reports.last().unwrap();
    assert_eq!(last.id, 7);
    assert_eq!(last.phase, DeletePhase::Done);
    // a, a/b, a/b/c, a/d, 4 files under a, plus 6.txt = 9 items.
    assert_eq!(last.items_total, 9);
    assert_eq!(last.items_done, last.items_total);
    assert_eq!(last.error_count, 0);
    assert_eq!(last.first_name, "a");
}

#[test]
fn a_delete_reports_speed_and_asks_for_a_first_guess_once() {
    let d = tree();
    let asked = std::sync::atomic::AtomicU32::new(0);
    let guess = |files: u64, bytes: u64| {
        asked.fetch_add(1, Ordering::Relaxed);
        assert_eq!((files, bytes), (9, 4 * 5), "asked with what was counted");
        None
    };
    let reports = Mutex::new(Vec::new());
    let targets = vec![d.path().join("a"), d.path().join("6.txt")];
    delete_with_meter(1, &targets, true, 2, Arc::new(AtomicBool::new(false)), Some(&guess), |p| reports.lock().push(p));
    let reports = reports.into_inner();
    assert_eq!(asked.load(Ordering::Relaxed), 1);
    assert!(reports.iter().filter(|p| p.phase == DeletePhase::Scanning).all(|p| p.stats.is_none()), "nothing to measure while counting");
    let last = reports.last().unwrap();
    assert_eq!((last.bytes_done, last.bytes_total), (4 * 5, 4 * 5));
    let s = last.stats.as_ref().expect("a finished delete has its numbers");
    assert_eq!((s.fraction, s.eta_secs), (1.0, Some(0.0)));
}

#[test]
fn cancelled_delete_stops_early() {
    let d = tree();
    let cancel = Arc::new(AtomicBool::new(true));
    let end = delete_with_progress(1, &[d.path().join("a")], true, 1, cancel, |_| {});
    assert_eq!(end, DeletePhase::Cancelled);
    assert!(d.path().join("a").exists());
}

#[test]
fn deletes_read_only_files() {
    let d = tempfile::tempdir().unwrap();
    let f = d.path().join("locked.txt");
    std::fs::write(&f, b"x").unwrap();
    let mut perms = std::fs::metadata(&f).unwrap().permissions();
    perms.set_readonly(true);
    std::fs::set_permissions(&f, perms).unwrap();
    let end = delete_with_progress(1, std::slice::from_ref(&f), true, 1, Arc::new(AtomicBool::new(false)), |_| {});
    assert_eq!(end, DeletePhase::Done);
    assert!(!f.exists());
}

#[test]
fn missing_item_is_not_an_error() {
    let d = tempfile::tempdir().unwrap();
    let end = delete_with_progress(1, &[d.path().join("gone")], true, 1, Arc::new(AtomicBool::new(false)), |_| {});
    assert_eq!(end, DeletePhase::Done);
}

#[test]
fn writable_folder_needs_no_elevation() {
    let d = tempfile::tempdir().unwrap();
    assert!(!write_denied(d.path()));
    let job = Job::Create { dir: d.path().to_path_buf(), name: "x".into(), folder: true };
    assert_eq!(check_access(&job), AccessCheck::default());
    // No probe file is left behind.
    assert_eq!(std::fs::read_dir(d.path()).unwrap().count(), 0);
}

#[cfg(unix)]
#[test]
fn protected_folder_is_detected_for_non_root() {
    use std::os::unix::fs::PermissionsExt;
    // Root ignores permission bits, so this only means something for other users.
    if unsafe { libc_geteuid() } == 0 {
        return;
    }
    let d = tempfile::tempdir().unwrap();
    let locked = d.path().join("locked");
    std::fs::create_dir(&locked).unwrap();
    std::fs::set_permissions(&locked, std::fs::Permissions::from_mode(0o555)).unwrap();
    assert!(write_denied(&locked));
    let job = Job::Delete { paths: vec![locked.join("x")], permanent: false };
    let check = check_access(&job);
    assert!(check.needs_elevation && check.becomes_permanent);
    std::fs::set_permissions(&locked, std::fs::Permissions::from_mode(0o755)).unwrap();
}

#[cfg(unix)]
unsafe fn libc_geteuid() -> u32 {
    extern "C" {
        fn geteuid() -> u32;
    }
    geteuid()
}

#[test]
fn helper_runs_each_job_kind_and_reports() {
    let d = tempfile::tempdir().unwrap();
    let progress = d.path().join("run.progress.json");
    let b64 = |j: &Job| base64::engine::general_purpose::URL_SAFE_NO_PAD.encode(serde_json::to_vec(j).unwrap());
    let args = |j: &Job| -> Vec<String> {
        vec!["--job-b64".into(), b64(j), "--progress".into(), progress.to_string_lossy().into_owned()]
    };

    let made = d.path().join("made");
    let code = helper_main(&args(&Job::Create { dir: d.path().to_path_buf(), name: "made".into(), folder: true }));
    assert_eq!(code, 0);
    assert!(made.is_dir());
    let report: HelperReport = serde_json::from_slice(&std::fs::read(&progress).unwrap()).unwrap();
    assert!(matches!(report, HelperReport::Simple { ok: true, .. }));

    let code = helper_main(&args(&Job::Rename { path: made.clone(), new_name: "renamed".into() }));
    assert_eq!(code, 0);
    assert!(d.path().join("renamed").is_dir());

    let code = helper_main(&args(&Job::Delete { paths: vec![d.path().join("renamed")], permanent: true }));
    assert_eq!(code, 0);
    assert!(!d.path().join("renamed").exists());
    let report: HelperReport = serde_json::from_slice(&std::fs::read(&progress).unwrap()).unwrap();
    assert!(matches!(report, HelperReport::Delete { .. }));

    // A garbled job is refused rather than guessed at.
    assert_eq!(helper_main(&["--job-b64".into(), "!!!".into(), "--progress".into(), "x".into()]), 2);
}

#[test]
fn helper_transfer_copies_files() {
    let d = tree();
    let dest = tempfile::tempdir().unwrap();
    let progress = dest.path().join("t.progress.json");
    let spec = TransferSpec {
        sources: vec![d.path().join("a")],
        dest_dir: dest.path().to_path_buf(),
        op: transfer::Op::Copy,
        conflict: transfer::Conflict::KeepBoth,
        preserve_times: true,
        large_threshold: 0,
        max_parallel: 0,
        method: Default::default(),
        skip_identical: true,
        active_files: 0, speed_test: false, early_start_ms: 0,
    };
    let job = Job::Transfer { spec };
    let b64 = base64::engine::general_purpose::URL_SAFE_NO_PAD.encode(serde_json::to_vec(&job).unwrap());
    let code = helper_main(&["--job-b64".into(), b64, "--progress".into(), progress.to_string_lossy().into_owned()]);
    assert_eq!(code, 0);
    assert!(dest.path().join("a/b/c/3.txt").exists());
    let report: HelperReport = serde_json::from_slice(&std::fs::read(&progress).unwrap()).unwrap();
    assert!(matches!(report, HelperReport::Transfer { progress } if progress.phase == Phase::Done));
}

#[test]
fn touched_dirs_cover_sources_and_destination() {
    let job = Job::Transfer {
        spec: TransferSpec {
            sources: vec![PathBuf::from("/x/a"), PathBuf::from("/x/b"), PathBuf::from("/y/c")],
            dest_dir: PathBuf::from("/z"),
            op: transfer::Op::Move,
            conflict: transfer::Conflict::Skip,
            preserve_times: true,
            large_threshold: 0,
            max_parallel: 0,
            method: Default::default(),
            skip_identical: true,
        active_files: 0, speed_test: false, early_start_ms: 0,
        },
    };
    assert_eq!(job.touched_dirs(), vec![PathBuf::from("/x"), PathBuf::from("/y"), PathBuf::from("/z")]);
}

#[test]
fn helper_rejects_malformed_args_and_bulk_delete_meets_budget() {
    // Missing flags, unknown job kind, and truncated UTF-8 base64 must return exit code 2 without panicking.
    assert_eq!(helper_main(&[]), 2);
    let bad_json_b64 = base64::engine::general_purpose::URL_SAFE_NO_PAD.encode(b"{\"kind\":\"unknown\"}");
    let code = crate::test_strict::strict_no_panic("ops.helper_bad_kind", || {
        helper_main(&["--job-b64".into(), bad_json_b64, "--progress".into(), "ignored".into()])
    });
    assert_eq!(code, 2);

    // Bulk delete of 250 files across 10 subfolders completes fast with zero errors.
    let d = tempfile::tempdir().unwrap();
    let bulk = d.path().join("bulk-del");
    for b in 0..10 {
        let sub = bulk.join(format!("s_{b}"));
        std::fs::create_dir_all(&sub).unwrap();
        for i in 0..25 {
            std::fs::write(sub.join(format!("f_{i}.tmp")), b"data").unwrap();
        }
    }
    let reports = Mutex::new(Vec::new());
    let phase = crate::test_strict::strict_budget_ms("ops.delete_250", 600, || {
        delete_with_progress(42, std::slice::from_ref(&bulk), true, 4, Arc::new(AtomicBool::new(false)), |p| {
            reports.lock().push(p);
        })
    });
    assert_eq!(phase, DeletePhase::Done);
    assert!(!bulk.exists());
    let last = reports.into_inner().pop().unwrap();
    assert_eq!(last.error_count, 0);
    assert!(last.items_done >= 260);
}
