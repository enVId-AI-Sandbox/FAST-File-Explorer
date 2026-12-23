#[cfg(windows)]
#[test]
fn windows_case_and_slash_normalization_hits_cache() {
    let mut c = SizeCache::default();
    c.put(Path::new("C:/Users/Test/Docs/"), 4096, 12, 999);
    let hit = c.get(Path::new("c:\\users\\test\\docs"));
    assert_eq!(hit, Some(SizeEntry { bytes: 4096, files: 12, at: 999 }));
}

#[test]
fn forgets_one_location_only() {
    let mut c = super::SizeCache::default();
    for p in ["/d/a", "/d/a/b", "/d/ab", "/e/x"] {
        c.put(std::path::Path::new(p), 1, 1, 1);
    }
    assert_eq!(c.remove_under(std::path::Path::new("/d/a")), 2);
    assert!(c.get(std::path::Path::new("/d/ab")).is_some(), "a sibling stays");
    assert!(c.get(std::path::Path::new("/e/x")).is_some());
    assert_eq!(c.len(), 2);
}

use super::*;

fn tmp(name: &str) -> std::path::PathBuf {
    let d = std::env::temp_dir().join(format!("fast-sizecache-{}-{name}", std::process::id()));
    let _ = std::fs::remove_dir_all(&d);
    std::fs::create_dir_all(&d).unwrap();
    d
}

#[test]
fn survives_a_restart() {
    let dir = tmp("restart");
    let file = dir.join("sizes.json");
    let mut c = SizeCache::load(&file);
    c.put(Path::new("/a/b"), 10, 2, 100);
    c.save(&file).unwrap();
    let again = SizeCache::load(&file);
    assert_eq!(again.get(Path::new("/a/b")), Some(SizeEntry { bytes: 10, files: 2, at: 100 }));
    assert_eq!(again.get(Path::new("/a/c")), None);
}

#[test]
fn saving_without_changes_writes_nothing() {
    let dir = tmp("clean");
    let file = dir.join("sizes.json");
    let mut c = SizeCache::load(&file);
    c.save(&file).unwrap();
    assert!(!file.exists());
    c.put(Path::new("/x"), 1, 1, 1);
    c.save(&file).unwrap();
    assert!(file.exists());
    let before = std::fs::metadata(&file).unwrap().modified().unwrap();
    c.put(Path::new("/x"), 1, 1, 1); // same value
    c.save(&file).unwrap();
    assert_eq!(std::fs::metadata(&file).unwrap().modified().unwrap(), before);
}

#[test]
fn clearing_removes_the_file() {
    let dir = tmp("clear");
    let file = dir.join("sizes.json");
    let mut c = SizeCache::load(&file);
    c.put(Path::new("/x"), 1, 1, 1);
    c.save(&file).unwrap();
    c.clear();
    c.save(&file).unwrap();
    assert!(!file.exists());
    assert!(c.is_empty());
}

#[test]
fn trim_keeps_the_newest() {
    let mut c = SizeCache::default();
    for i in 0..10u64 {
        c.put(Path::new(&format!("/f{i}")), i, 1, i);
    }
    c.trim(3);
    assert_eq!(c.len(), 3);
    assert!(c.get(Path::new("/f9")).is_some() && c.get(Path::new("/f7")).is_some());
    assert!(c.get(Path::new("/f0")).is_none());
}

#[test]
fn damaged_file_is_an_empty_cache() {
    let dir = tmp("bad");
    let file = dir.join("sizes.json");
    std::fs::write(&file, b"{not json").unwrap();
    assert!(SizeCache::load(&file).is_empty());
}

#[test]
fn a_cache_still_loading_writes_nothing_and_keeps_newer_sizes() {
    let dir = tempfile::tempdir().unwrap();
    let file = dir.path().join("sizes.json");
    let mut old = super::SizeCache::default();
    old.put(std::path::Path::new("/a"), 1, 1, 1);
    old.put(std::path::Path::new("/b"), 2, 2, 2);
    old.save(&file).unwrap();

    let mut c = super::SizeCache::loading();
    c.put(std::path::Path::new("/a"), 99, 9, 50);
    c.save(&file).unwrap();
    assert!(super::SizeCache::load(&file).get(std::path::Path::new("/b")).is_some(), "the saved file was not overwritten while loading");
    c.finish_loading(super::SizeCache::load(&file));
    assert_eq!(c.get(std::path::Path::new("/a")).unwrap().bytes, 99);
    assert_eq!(c.get(std::path::Path::new("/b")).unwrap().bytes, 2);
    c.save(&file).unwrap();
    assert_eq!(super::SizeCache::load(&file).get(std::path::Path::new("/a")).unwrap().bytes, 99);
}

#[test]
fn rejects_unknown_version_handles_invalidate_and_hits_5k_perf_target() {
    let dir = tempfile::tempdir().unwrap();
    let file = dir.path().join("badver.json");
    std::fs::write(&file, br#"{"version":99,"entries":[["/a",{"bytes":1,"files":1,"at":1}]]}"#).unwrap();
    assert!(SizeCache::load(&file).is_empty(), "unknown on-disk version must be ignored");

    let mut c = SizeCache::default();
    c.put(Path::new("/work/docs/"), 42, 3, 100);
    c.invalidate(Path::new("/work/docs"));
    assert!(c.get(Path::new("/work/docs/")).is_none());
    assert_eq!(c.memory_bytes(), 0);

    crate::test_strict::strict_budget_ms("sizecache.5k_ops", 250, || {
        for i in 0..5_000u64 {
            c.put(Path::new(&format!("/bulk/dir_{i}")), i * 1024, i % 100, i);
        }
        let (dir_items, _, total_items, _) = c.stats_under(Path::new("/bulk"));
        assert_eq!(dir_items, 5_000);
        assert_eq!(total_items, 5_000);
        c.trim(128);
        assert_eq!(c.len(), 128);
        c.trim(0);
        assert!(c.is_empty());
    });
}

#[test]
fn fastsz2_binary_roundtrip_and_legacy_v1_migration() {
    let dir = tmp("fastsz2");
    let bin_file = dir.join("sizes.bin");
    let mut c = SizeCache::default();
    c.put_full(Path::new("/big"), 12 * 1024 * 1024 * 1024, 50_000, 1200, 1_700_000_123_000, true, 500);
    c.put_full(Path::new("/small"), 1024, 2, 0, 1_700_000_100_000, true, 500);
    c.save(&bin_file).unwrap();

    let raw = std::fs::read(&bin_file).unwrap();
    assert!(raw.starts_with(b"FASTSZ2\0"), "saved file must use FASTSZ2 binary header");

    let loaded = SizeCache::load(&bin_file);
    assert_eq!(loaded.get_bucket(Path::new("/big")), SizeBucket::Massive);
    assert_eq!(loaded.get_bucket(Path::new("/small")), SizeBucket::Tiny);
    assert_eq!(
        loaded.get_meta(Path::new("/big")),
        Some(SizeMeta { folders: 1200, dir_mtime_ms: 1_700_000_123_000, complete: true })
    );

    let legacy_file = dir.join("legacy.json");
    std::fs::write(
        &legacy_file,
        br#"{"version":1,"entries":[["/legacy/sub",{"bytes":5242880,"files":19,"at":42}]]}"#,
    )
    .unwrap();
    let migrated = SizeCache::load(&legacy_file);
    assert_eq!(migrated.get(Path::new("/legacy/sub")), Some(SizeEntry { bytes: 5_242_880, files: 19, at: 42 }));
    assert_eq!(migrated.get_bucket(Path::new("/legacy/sub")), SizeBucket::Small);
}

#[test]
fn app_subdir_updates_and_deletions_roll_up_to_ancestors_without_wiping_siblings() {
    let mut c = SizeCache::default();
    c.put_full(Path::new("/root"), 1_000, 10, 4, 100, true, 10);
    c.put_full(Path::new("/root/a"), 600, 6, 2, 100, true, 10);
    c.put_full(Path::new("/root/a/leaf"), 250, 2, 0, 100, true, 10);
    c.put_full(Path::new("/root/b"), 400, 4, 0, 100, true, 10);

    // In-app update of `/root/a` (+300 bytes, +2 files, +1 nested folder) rolls up to `/root` cleanly.
    let touched = c.apply_app_subdir_update(Path::new("/root/a"), 900, 8, 3, 200, true, false, 20);
    assert_eq!(touched.len(), 1);
    assert_eq!(c.get(Path::new("/root")), Some(SizeEntry { bytes: 1_300, files: 12, at: 20 }));
    assert_eq!(c.get_meta(Path::new("/root")).unwrap().folders, 5);
    assert_eq!(c.get(Path::new("/root/b")), Some(SizeEntry { bytes: 400, files: 4, at: 10 }));

    // Deleting `/root/a` inside the app removes `/root/a` & `/root/a/leaf` and subtracts from `/root`.
    let removed_anc = c.remove_subdir_with_rollup(Path::new("/root/a"), 30);
    assert_eq!(removed_anc.len(), 1);
    assert!(c.get(Path::new("/root/a")).is_none());
    assert!(c.get(Path::new("/root/a/leaf")).is_none());
    assert_eq!(c.get(Path::new("/root")), Some(SizeEntry { bytes: 400, files: 4, at: 30 }));
    assert_eq!(c.get_meta(Path::new("/root")).unwrap().folders, 1);
    assert_eq!(c.get(Path::new("/root/b")), Some(SizeEntry { bytes: 400, files: 4, at: 10 }));

    // Moving `/root/b` to `/other/b` updates source (`/root`) and dest (`/other`) ancestors cleanly.
    c.put_full(Path::new("/other"), 50, 1, 0, 100, true, 10);
    assert_eq!(c.relocate_subtree(Path::new("/root/b"), Path::new("/other/b"), 40), 1);
    assert_eq!(c.get(Path::new("/root")).unwrap().bytes, 0);
    assert_eq!(c.get(Path::new("/other")).unwrap().bytes, 450);
    assert_eq!(c.get(Path::new("/other/b")).unwrap().bytes, 400);
}

#[test]
fn external_size_buckets_prioritize_largest_folders_first_and_detect_mtime_drift() {
    let mut c = SizeCache::default();
    c.put_full(Path::new("/root/tiny"), 128, 1, 0, 1000, true, 50);
    c.put_full(Path::new("/root/med"), 25 * 1024 * 1024, 20, 2, 1000, true, 50);
    c.put_full(Path::new("/root/huge"), 4 * 1024 * 1024 * 1024, 800, 12, 1000, true, 50);
    c.put_full(Path::new("/root/massive"), 15 * 1024 * 1024 * 1024, 3000, 40, 2000, true, 50);

    let input = vec![
        PathBuf::from("/root/tiny"),
        PathBuf::from("/root/unknown"),
        PathBuf::from("/root/med"),
        PathBuf::from("/root/massive"),
        PathBuf::from("/root/huge"),
    ];
    let plan = c.partition_by_size_bucket(&input);
    let order: Vec<&str> = plan.iter().map(|p| p.path.to_str().unwrap()).collect();
    assert_eq!(
        order,
        vec!["/root/massive", "/root/huge", "/root/med", "/root/tiny", "/root/unknown"]
    );
    assert_eq!(plan[0].bucket, SizeBucket::Massive);
    assert_eq!(plan[1].bucket, SizeBucket::Huge);
    assert_eq!(plan[4].bucket, SizeBucket::Unknown);

    assert!(!c.is_externally_stale(Path::new("/root/massive"), Some(2000)));
    assert!(c.is_externally_stale(Path::new("/root/massive"), Some(2500)));
    assert!(c.is_externally_stale(Path::new("/root/unknown"), Some(100)));
}

#[test]
fn fastsz2_50k_serialize_and_reload_hits_strict_perf_budget() {
    let dir = tmp("perf50k");
    let file = dir.join("sizes50k.bin");
    let mut c = SizeCache::default();
    for i in 0..50_000u64 {
        c.put_full(
            Path::new(&format!("/bulk/grp_{:02}/dir_{i:05}", i % 50)),
            (i % 200) * 1024 * 1024,
            i % 500,
            i % 20,
            1_700_000_000_000 + i as i64,
            true,
            100 + i,
        );
    }
    crate::test_strict::strict_budget_ms("sizecache.50k_fastsz2_save_and_load", 600, || {
        c.save(&file).unwrap();
        let loaded = SizeCache::load(&file);
        assert_eq!(loaded.len(), 50_000);
    });
}

#[test]
fn incremental_partition_reuses_unchanged_children_and_isolates_modified_subdir() {
    let mut c = SizeCache::default();
    let big_unchanged = PathBuf::from("/root/big_archive");
    let touched_sub = PathBuf::from("/root/active_sub");
    let brand_new = PathBuf::from("/root/new_dir");

    c.put_full(&big_unchanged, 90 * 1024 * 1024 * 1024, 12_000, 300, 1_700_000_000_000, true, 500);
    c.put_full(&touched_sub, 10 * 1024 * 1024 * 1024, 2_000, 40, 1_700_000_000_000, true, 500);

    let (reused, dirty) = c.partition_incremental_children(
        &[
            (big_unchanged.clone(), Some(1_700_000_000_000)),
            (touched_sub.clone(), Some(1_700_000_999_000)),
            (brand_new.clone(), Some(1_700_001_000_000)),
        ],
        560,
        900,
    );
    assert_eq!(reused.len(), 1);
    assert_eq!(reused[0].0, big_unchanged);
    assert_eq!(reused[0].1.bytes, 90 * 1024 * 1024 * 1024);
    assert_eq!(dirty, vec![touched_sub, brand_new]);
}

#[test]
fn entries_under_and_prune_missing_under_remove_only_deleted_descendants() {
    let mut c = SizeCache::default();
    let root = Path::new("/pool");
    let keep_a = Path::new("/pool/alpha");
    let keep_b = Path::new("/pool/alpha/sub");
    let ghost = Path::new("/pool/deleted_dir");
    let outside = Path::new("/other/kept");
    for (p, sz) in [(root, 500), (keep_a, 300), (keep_b, 100), (ghost, 200), (outside, 999)] {
        c.put_full(p, sz, 2, 1, 1000, true, 50);
    }
    let under = c.entries_under(root);
    assert_eq!(under.len(), 4);

    let mut live = std::collections::HashSet::new();
    live.insert(crate::foldercache::norm_key(&keep_a.to_string_lossy()));
    live.insert(crate::foldercache::norm_key(&keep_b.to_string_lossy()));

    let removed = c.prune_missing_under(root, &live);
    assert_eq!(removed.len(), 1);
    assert_eq!(crate::foldercache::norm_key(&removed[0].to_string_lossy()), crate::foldercache::norm_key("/pool/deleted_dir"));
    assert!(c.get(root).is_some());
    assert!(c.get(keep_a).is_some());
    assert!(c.get(keep_b).is_some());
    assert!(c.get(ghost).is_none());
    assert!(c.get(outside).is_some());
}
