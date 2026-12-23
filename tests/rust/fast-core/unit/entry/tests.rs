use super::*;

#[test]
fn lists_and_filters_hidden() {
    let d = tempfile::tempdir().unwrap();
    fs::write(d.path().join("a.txt"), b"hello").unwrap();
    fs::create_dir(d.path().join("sub")).unwrap();
    fs::write(d.path().join(".secret"), b"x").unwrap();
    let all = list_dir(d.path(), true).unwrap();
    assert_eq!(all.len(), 3);
    let a = all.iter().find(|e| e.name == "a.txt").unwrap();
    assert_eq!(a.size, 5);
    assert!(!a.is_dir);
    assert!(all.iter().find(|e| e.name == "sub").unwrap().is_dir);
    #[cfg(not(windows))]
    assert_eq!(list_dir(d.path(), false).unwrap().len(), 2);
}

#[test]
fn renaming_by_copy_keeps_the_bytes_and_removes_the_original() {
    let d = tempfile::tempdir().unwrap();
    let a = d.path().join("a.bin");
    let data: Vec<u8> = (0..(9 << 20)).map(|i| (i % 251) as u8).collect();
    fs::write(&a, &data).unwrap();
    let mut last = 0;
    let got = rename_by_copy(&a, "b.bin", &std::sync::atomic::AtomicBool::new(false), &mut |done, total| {
        assert!(done >= last && done <= total);
        last = done;
    })
    .unwrap()
    .unwrap();
    assert_eq!(fs::read(&got).unwrap(), data);
    assert!(!a.exists());
    assert_eq!(last, data.len() as u64);
    assert!(rename_by_copy(&got, "x/y", &std::sync::atomic::AtomicBool::new(false), &mut |_, _| {}).is_err());
}

#[test]
fn renaming_by_copy_can_be_cancelled_and_leaves_the_original() {
    let d = tempfile::tempdir().unwrap();
    let a = d.path().join("a.bin");
    fs::write(&a, vec![1u8; 1 << 20]).unwrap();
    let r = rename_by_copy(&a, "b.bin", &std::sync::atomic::AtomicBool::new(true), &mut |_, _| {}).unwrap();
    assert!(r.is_none());
    assert!(a.exists() && !d.path().join("b.bin").exists());
}

#[test]
fn only_a_refused_rename_of_a_readable_file_is_worth_copying() {
    let d = tempfile::tempdir().unwrap();
    let a = d.path().join("a.txt");
    fs::write(&a, b"x").unwrap();
    assert!(rename_could_copy(&a, &CoreError::NotFound(a.clone())));
    assert!(!rename_could_copy(&a, &CoreError::PermissionDenied(a.clone())));
    assert!(!rename_could_copy(&d.path().join("gone.txt"), &CoreError::NotFound(d.path().join("gone.txt"))));
    assert!(!rename_could_copy(d.path(), &CoreError::NotFound(d.path().to_path_buf())), "folders are not copied");
}

#[test]
fn rename_rejects_separators_and_collisions() {
    let d = tempfile::tempdir().unwrap();
    let a = d.path().join("a");
    fs::write(&a, b"").unwrap();
    fs::write(d.path().join("b"), b"").unwrap();
    assert!(rename(&a, "x/y").is_err());
    assert!(rename(&a, "b").is_err());
    assert!(rename(&a, "c").unwrap().ends_with("c"));
}

#[test]
fn fingerprint_is_order_independent() {
    let e = |n: &str| FileEntry {
        name: n.into(), is_dir: false, is_symlink: false, is_hidden: false,
        size: 1, modified: Some(1), created: None,
    };
    assert_eq!(fingerprint(&[e("a"), e("b")]), fingerprint(&[e("b"), e("a")]));
    assert_ne!(fingerprint(&[e("a")]), fingerprint(&[e("b")]));
}

#[test]
fn streaming_cancels_after_first_batch() {
    let d = tempfile::tempdir().unwrap();
    for i in 0..150 {
        fs::write(d.path().join(format!("f{i:03}.txt")), b"x").unwrap();
    }
    let cancel = std::sync::atomic::AtomicBool::new(false);
    let mut seen_batches = 0usize;
    let res = list_dir_streaming(d.path(), true, &cancel, &mut |batch, _| {
        seen_batches += 1;
        assert!(!batch.is_empty());
        cancel.store(true, std::sync::atomic::Ordering::Relaxed);
    });
    assert!(res.is_err());
    assert_eq!(seen_batches, 1);
}

#[cfg(windows)]
#[test]
fn reparse_classification_skips_only_name_surrogate_links() {
    const REPARSE: u32 = 0x0400;
    const SYMLINK_TAG: u32 = 0xA000_000C;
    const MOUNT_TAG: u32 = 0xA000_0003;
    const CLOUD_TAG: u32 = 0x9000_001A;
    const ONEDRIVE_TAG: u32 = 0x8000_0021;
    assert!(!is_symlink_reparse(0x10, 0));
    assert!(is_symlink_reparse(REPARSE, SYMLINK_TAG));
    assert!(is_symlink_reparse(REPARSE, MOUNT_TAG));
    assert!(!is_symlink_reparse(REPARSE, CLOUD_TAG));
    assert!(!is_symlink_reparse(REPARSE, ONEDRIVE_TAG));
}

#[cfg(unix)]
#[test]
fn broken_symlink_lists_without_error() {
    let d = tempfile::tempdir().unwrap();
    std::os::unix::fs::symlink(d.path().join("missing-target"), d.path().join("dangling")).unwrap();
    let list = list_dir(d.path(), true).unwrap();
    let sym = list.iter().find(|e| e.name == "dangling").unwrap();
    assert!(sym.is_symlink);
}

#[test]
fn unicode_empty_missing_and_count_dir_parity_within_latency_budget() {
    let d = tempfile::tempdir().unwrap();
    let empty = d.path().join("empty");
    fs::create_dir(&empty).unwrap();
    assert!(crate::test_strict::strict_ok("entry.empty", list_dir(&empty, true)).is_empty());
    assert_eq!(crate::test_strict::strict_ok("entry.empty_count", count_dir(&empty)), 0);

    let missing = d.path().join("does-not-exist");
    let err = crate::test_strict::strict_err("entry.missing", list_dir(&missing, true));
    assert!(matches!(err, CoreError::NotFound(_)), "expected NotFound, got {err:?}");

    // Unicode / emoji / RTL names must survive roundtrip without truncation or panic.
    let uni = d.path().join("unicode");
    fs::create_dir(&uni).unwrap();
    let names = ["日本語_テスト.txt", "résumé_é\u{0301}.md", "🚀_rocket.bin"];
    for n in &names {
        fs::write(uni.join(n), b"data").unwrap();
    }
    let listed = crate::test_strict::strict_ok("entry.unicode", list_dir(&uni, true));
    assert_eq!(listed.len(), names.len());
    assert_eq!(count_dir(&uni).unwrap(), names.len() as u64);

    // Parallel threshold (>512 files) listing speed + count_dir parity.
    let perf = d.path().join("fast-2k");
    fs::create_dir(&perf).unwrap();
    for i in 0..1_200 {
        fs::write(perf.join(format!("item_{i:04}.dat")), b"12").unwrap();
    }
    let counted = crate::test_strict::strict_budget_ms("entry.count_1200", 250, || {
        crate::test_strict::strict_ok("entry.count_1200_res", count_dir(&perf))
    });
    assert_eq!(counted, 1_200);
    let listed_perf = crate::test_strict::strict_budget_ms("entry.list_1200", 500, || {
        crate::test_strict::strict_ok("entry.list_1200_res", list_dir(&perf, true))
    });
    assert_eq!(listed_perf.len(), 1_200);

    fs::create_dir(perf.join("nested_日本語")).unwrap();
    let mut raw_bytes = 0u64;
    let mut raw_files = 0u64;
    let mut raw_subdirs = Vec::new();
    crate::test_strict::strict_budget_ms("entry.scan_dir_sizes_raw_1200", 200, || {
        scan_dir_sizes_raw(
            &perf,
            None,
            &mut |name| raw_subdirs.push(name),
            &mut |sz| {
                raw_files += 1;
                raw_bytes += sz;
            },
        )
        .unwrap();
    });
    assert_eq!(raw_files, 1_200);
    assert_eq!(raw_bytes, 2_400);
    assert_eq!(raw_subdirs.len(), 1);
}
