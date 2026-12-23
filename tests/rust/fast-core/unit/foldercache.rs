use super::*;

fn mk_entry(name: &str, size: u64) -> FileEntry {
    FileEntry {
        name: name.into(),
        is_dir: false,
        is_symlink: false,
        is_hidden: false,
        size,
        modified: Some(1234),
        created: None,
    }
}

#[test]
fn ram_lru_and_ttl_behave_cleanly() {
    let mut fc = FolderCache::new(2, 60, None, false, 0);
    let e1 = Arc::new(vec![mk_entry("a.txt", 10)]);
    let e2 = Arc::new(vec![mk_entry("b.txt", 20)]);
    let e3 = Arc::new(vec![mk_entry("c.txt", 30)]);

    fc.put_with("/d/1", e1, false, SourceKind::Local, 100, false);
    fc.put_with("/d/2", e2, false, SourceKind::Local, 100, false);
    // Touch /d/1 so /d/2 becomes LRU.
    let (got, fresh) = fc.get_ram(Path::new("/d/1"), false, 120).unwrap();
    assert!(fresh);
    assert_eq!(got[0].name, "a.txt");

    // Adding /d/3 evicts /d/2.
    fc.put_with("/d/3", e3, false, SourceKind::Local, 120, false);
    assert!(fc.get_ram(Path::new("/d/2"), false, 120).is_none());

    // After TTL passes, entry is still returned for instant render, marked stale (`fresh == false`).
    let (got_stale, fresh_late) = fc.get_ram(Path::new("/d/1"), false, 200).unwrap();
    assert!(!fresh_late);
    assert_eq!(got_stale[0].name, "a.txt");
}

#[test]
fn tier2_disk_persists_across_restarts_and_survives_clear_ram() {
    let dir = tempfile::tempdir().unwrap();
    let disk_dir = dir.path().join("listings");
    let entries = Arc::new(vec![mk_entry("photo.jpg", 42)]);
    {
        let mut fc = FolderCache::new(16, 300, Some(disk_dir.clone()), true, 64);
        fc.put_with("sftp://user@host/pics", entries, false, SourceKind::Server, 1000, true);
        let dirty = fc.take_dirty(10);
        assert_eq!(dirty.len(), 1);
        flush_items_to_disk(&disk_dir, &dirty, 64 * 1024 * 1024).unwrap();
        fc.clear_ram();
        assert_eq!(fc.len(), 0);
    }
    // Reload from disk in a fresh cache instance.
    let (loaded, source, saved_at, fresh) = read_disk_entry(&disk_dir, "sftp://user@host/pics/", false, 300, 1100).unwrap();
    assert!(fresh);
    assert_eq!(source, SourceKind::Server);
    assert_eq!(saved_at, 1000);
    assert_eq!(loaded[0].name, "photo.jpg");
}

#[test]
fn classifies_source_kinds_and_removes_under() {
    let drives = vec![Drive {
        name: "NAS".into(),
        mount: "Z:\\".into(),
        total: 1,
        available: 1,
        fs: "SMB".into(),
        media: Media::Network,
        online: true,
        read_only: false,
        remote: Some("\\\\nas\\share".into()),
        removable: false,
    }];
    assert_eq!(source_kind("mtp://Phone/DCIM", &drives), SourceKind::Mobile);
    assert_eq!(source_kind("sftp://h/a", &drives), SourceKind::Server);
    assert_eq!(source_kind("\\\\nas\\share", &drives), SourceKind::Network);
    assert_eq!(source_kind("Z:\\", &drives), SourceKind::Network);
    assert_eq!(source_kind("Z:\\movies", &drives), SourceKind::Network);
    assert_eq!(source_kind("C:\\Users", &drives), SourceKind::Local);

    let dir = tempfile::tempdir().unwrap();
    let disk_dir = dir.path().join("listings");
    let mut fc = FolderCache::new(8, 300, Some(disk_dir.clone()), true, 64);
    let e = Arc::new(vec![mk_entry("x", 1)]);
    fc.put_with("Z:\\", e.clone(), false, SourceKind::Network, 10, true);
    fc.put_with("/keep/a", e.clone(), false, SourceKind::Local, 10, true);
    fc.put_with("/drop/sub", e, false, SourceKind::Local, 10, true);
    let dirty = fc.take_dirty(10);
    flush_items_to_disk(&disk_dir, &dirty, 64 * 1024 * 1024).unwrap();
    let (net_disk, net_src, _, net_fresh) = read_disk_entry(&disk_dir, "Z:\\", false, 300, 10).unwrap();
    assert_eq!(net_src, SourceKind::Network);
    assert!(net_fresh);
    assert_eq!(net_disk.len(), 1);
    let gone = fc.remove_under(Path::new("/drop"));
    assert_eq!(gone, 1);
    assert!(read_disk_entry(&disk_dir, "/drop/sub", false, 300, 10).is_none());
    assert!(read_disk_entry(&disk_dir, "/keep/a", false, 300, 10).is_some());
}

#[test]
fn smart_trim_keeps_high_priority_predicted_folders_over_one_off_visits() {
    let mut fc = FolderCache::new(10, 300, None, false, 0);
    let e = Arc::new(vec![mk_entry("a.txt", 1)]);
    // Old, frequently accessed folder vs two newer one-off folders.
    fc.put_with_priority("/frequent/work", e.clone(), false, SourceKind::Local, 10, false, 20.0);
    fc.put_with_priority("/oneoff/recent1", e.clone(), false, SourceKind::Local, 20, false, 0.0);
    fc.put_with_priority("/oneoff/recent2", e, false, SourceKind::Local, 30, false, 0.0);

    fc.trim_ram_with_scores(2, |p| if p == "/frequent/work" { 20.0 } else { 0.0 });
    assert_eq!(fc.len(), 2);
    assert!(fc.contains(Path::new("/frequent/work")));
    assert!(fc.contains(Path::new("/oneoff/recent2")));
    assert!(!fc.contains(Path::new("/oneoff/recent1")));
}

#[test]
fn ram_byte_budget_caps_memory_and_rejects_oversized_single_folder() {
    let mut fc = FolderCache::new(64, 300, None, false, 0);
    let small: Arc<Vec<FileEntry>> = Arc::new((0..5).map(|i| mk_entry(&format!("f{i}.txt"), 10)).collect());
    let big: Arc<Vec<FileEntry>> = Arc::new((0..400).map(|i| mk_entry(&format!("huge_{i}.bin"), 10)).collect());
    let small_sz = estimate_entry_bytes(&small);
    // Budget fits ~3 small folders, not 10 and not a single `big` folder.
    fc.set_ram_budget_bytes(small_sz * 3 + 128);
    for i in 0..8 {
        fc.put_with(&format!("/small/{i}"), small.clone(), false, SourceKind::Local, 10 + i, false);
    }
    assert!(fc.memory_bytes() <= small_sz * 3 + 128);
    assert!(fc.len() <= 3);

    // Oversized folder should be skipped from RAM rather than blowing the byte cap or wiping the frontier.
    let len_before = fc.len();
    fc.put_with("/huge", big, false, SourceKind::Local, 50, false);
    assert!(!fc.contains(Path::new("/huge")));
    assert_eq!(fc.len(), len_before);
    assert!(fc.memory_bytes() <= small_sz * 3 + 128);
}

#[test]
fn frontier_depth_retains_n_layers_and_evicts_deeper_to_disk() {
    let dir = tempfile::tempdir().unwrap();
    let disk_dir = dir.path().join("listings");
    let mut fc = FolderCache::new(10, 300, Some(disk_dir.clone()), true, 64);
    let e = Arc::new(vec![mk_entry("a.txt", 1)]);
    fc.put_with("/root", e.clone(), false, SourceKind::Local, 100, true);
    fc.put_with("/root/sub1", e.clone(), false, SourceKind::Local, 100, true);
    fc.put_with("/root/sub1/deep2", e.clone(), false, SourceKind::Local, 200, true);
    fc.put_with("/root/sub1/deep2/deep3", e, false, SourceKind::Local, 300, true);

    let dirty = fc.take_all_dirty();
    flush_items_to_disk(&disk_dir, &dirty, 64 * 1024 * 1024).unwrap();

    // Depth = 1 around /root keeps /root (depth 0) and /root/sub1 (depth 1), evicting deeper layers from RAM.
    fc.trim_ram_with_frontier(2, &["/root".into()], 1, |_| 0.0);
    assert_eq!(fc.len(), 2);
    assert!(fc.contains(Path::new("/root")));
    assert!(fc.contains(Path::new("/root/sub1")));
    assert!(!fc.contains(Path::new("/root/sub1/deep2")));
    assert!(!fc.contains(Path::new("/root/sub1/deep2/deep3")));

    // Deeper layers remain cached on Tier 2 disk!
    assert!(read_disk_entry(&disk_dir, "/root/sub1/deep2", false, 300, 150).is_some());
    assert!(read_disk_entry(&disk_dir, "/root/sub1/deep2/deep3", false, 300, 150).is_some());
}

#[test]
fn outside_memory_window_skips_ram_and_queues_disk_directly() {
    let dir = tempfile::tempdir().unwrap();
    let disk_dir = dir.path().join("listings");
    let mut fc = FolderCache::new(10, 300, Some(disk_dir.clone()), true, 64);
    let e = Arc::new(vec![mk_entry("file.txt", 42)]);

    assert!(within_memory_window(Some("/root/a"), "/root/a/sub", 1));
    assert!(!within_memory_window(Some("/root/a"), "/root/a/sub/deep", 1));
    assert!(!within_memory_window(Some("/root/a"), "/other/branch", 1));

    fc.put_with_policy("/root/a/sub/deep", e, false, SourceKind::Local, 100, true, 1.0, false);
    assert!(!fc.contains(Path::new("/root/a/sub/deep")), "must skip RAM when outside memoryDepth window");
    let dirty = fc.take_all_dirty();
    assert_eq!(dirty.len(), 1);
    flush_items_to_disk(&disk_dir, &dirty, 64 * 1024 * 1024).unwrap();
    assert!(read_disk_entry(&disk_dir, "/root/a/sub/deep", false, 300, 120).is_some());
}

#[test]
fn corrupt_disk_entries_never_panic_disk_trim_enforces_cap_and_2k_ram_ops_meet_budget() {
    let dir = tempfile::tempdir().unwrap();
    let disk_dir = dir.path().join("corrupt-cache");
    std::fs::create_dir_all(&disk_dir).unwrap();

    // Write corrupt bincode bytes to the exact hash file expected for /damaged.
    let k = norm_key("/damaged");
    let target = disk_file(&disk_dir, &k, false);
    std::fs::write(&target, b"\x01\x00\x00\x00\x09\xffgarbage").unwrap();
    assert!(crate::test_strict::strict_no_panic("foldercache.corrupt_disk", || {
        read_disk_entry(&disk_dir, "/damaged", false, 300, 100)
    })
    .is_none());

    // Verify disk trim deletes excess .bin files once cumulative size exceeds budget.
    for i in 0..8 {
        std::fs::write(disk_dir.join(format!("old_{i}.bin")), vec![7u8; 1024]).unwrap();
    }
    trim_disk_dir(&disk_dir, 3 * 1024);
    let remaining_bins = std::fs::read_dir(&disk_dir)
        .unwrap()
        .flatten()
        .filter(|e| e.path().extension().is_some_and(|x| x == "bin"))
        .count();
    assert!(remaining_bins <= 3, "expected <= 3 .bin files after 3 KiB cap trim, got {remaining_bins}");

    // Edge cases in norm_key & depth_from_any_norm_root across OS paths & remotes.
    assert_eq!(norm_key(""), "/");
    assert_eq!(norm_key("\\"), "/");
    assert_eq!(norm_key("sftp://u@h/path/"), "sftp://u@h/path");
    assert_eq!(depth_from_any_norm_root("/a/b", &["/a".into()]), Some(1));
    assert_eq!(depth_from_any_norm_root("/", &["/a".into()]), Some(1));

    // 2,000 RAM puts + lookups must complete cleanly inside 150ms.
    let mut fc = FolderCache::new(512, 300, None, false, 0);
    let batch = Arc::new(vec![mk_entry("item.txt", 128)]);
    crate::test_strict::strict_budget_ms("foldercache.2k_ram_ops", 150, || {
        for i in 0..2_000u64 {
            let p = format!("/perf/dir_{i}");
            fc.put_with(&p, batch.clone(), false, SourceKind::Local, i, false);
            if i >= 512 {
                assert!(fc.get_ram(Path::new(&p), false, i).is_some());
            }
        }
        assert!(fc.len() <= 512);
    });
}

#[test]
fn remove_under_ram_and_prune_disk_under_prune_subtrees_outside_lock() {
    let dir = tempfile::tempdir().unwrap();
    let disk_dir = dir.path().join("split-prune");
    let mut fc = FolderCache::new(32, 300, Some(disk_dir.clone()), true, 64);
    let batch = Arc::new(vec![mk_entry("a.txt", 10)]);
    fc.put_with("/work/proj/sub", batch.clone(), false, SourceKind::Local, 10, true);
    fc.put_with("/work/keep/sub", batch, false, SourceKind::Local, 10, true);
    let dirty = fc.take_all_dirty();
    flush_items_to_disk(&disk_dir, &dirty, 64 * 1024 * 1024).unwrap();

    let (removed, disk_job) = fc.remove_under_ram(Path::new("/work/proj"));
    assert_eq!(removed, 1);
    assert!(fc.get_ram(Path::new("/work/proj/sub"), false, 15).is_none());
    assert!(fc.get_ram(Path::new("/work/keep/sub"), false, 15).is_some());
    let (d_dir, rule) = disk_job.expect("disk dir");
    prune_disk_under(&d_dir, &[rule]);
    assert!(read_disk_entry(&disk_dir, "/work/proj/sub", false, 300, 15).is_none());
    assert!(read_disk_entry(&disk_dir, "/work/keep/sub", false, 300, 15).is_some());
}
