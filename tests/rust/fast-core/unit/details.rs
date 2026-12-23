use super::*;
use crate::index::tests::sample_tree;
use crate::index::ScanOptions;

#[test]
fn file_and_folder_details() {
    let d = sample_tree();
    let f = details(&d.path().join("docs/reports/q2-report.pdf"), &[]).unwrap();
    assert_eq!(f.kind, "file");
    assert_eq!(f.size, 5000);
    assert_eq!(f.extension.as_deref(), Some("pdf"));
    assert_eq!(f.mime.as_deref(), Some("application/pdf"));
    assert!(f.modified.is_some());
    #[cfg(unix)]
    assert_eq!(f.unix.as_ref().unwrap().mode.len(), 9);

    let dir = details(&d.path().join("docs"), &[]).unwrap();
    assert_eq!(dir.kind, "folder");
    assert_eq!(dir.item_count, Some(2));
    assert!(details(&d.path().join("nope"), &[]).is_err());
}

#[test]
fn folder_statistics() {
    let d = sample_tree();
    fs::create_dir(d.path().join("hollow")).unwrap();
    let s = folder_stats(d.path(), 2, None);
    assert_eq!((s.files, s.folders, s.total_bytes), (5, 4, 28110));
    assert_eq!(s.max_depth, 3);
    assert_eq!(s.empty_folders, 1);
    assert!(s.largest[0].path.ends_with("Beach.JPG"));
    assert_eq!(s.largest[0].value, 20000);
    assert_eq!(s.by_type[0].extension, "jpg");
    let pdf = s.by_type.iter().find(|t| t.extension == "pdf").unwrap();
    assert_eq!((pdf.count, pdf.bytes), (2, 8000));
    assert!(s.complete);
}

#[test]
fn hashes_files() {
    let d = tempfile::tempdir().unwrap();
    let f = d.path().join("x");
    fs::write(&f, b"abc").unwrap();
    assert_eq!(
        sha256(&f, None).unwrap().unwrap(),
        "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad"
    );
}

#[test]
fn multi_selection_aggregates_files_and_indexed_folders() {
    let d = sample_tree();
    fs::write(d.path().join("empty.txt"), b"").unwrap();
    let idx = std::sync::Arc::new(Index::scan(&[d.path().to_path_buf()], &ScanOptions { threads: 1, ..Default::default() }));
    let set = crate::indexset::IndexSet::default().with_part(idx);
    let pool = rayon::ThreadPoolBuilder::new().num_threads(2).build().unwrap();
    let paths = vec![
        d.path().join("notes.txt"),
        d.path().join("empty.txt"),
        d.path().join("docs"),
        d.path().join("photos"),
    ];
    let stats = multi_selection_stats(&paths, &set, &HashMap::new(), &HashMap::new(), false, false, &pool, None);
    assert_eq!(stats.total_items, 4);
    assert_eq!(stats.file_count, 2);
    assert_eq!(stats.folder_count, 2);
    assert_eq!(stats.zero_byte_count, 1);
    assert_eq!(stats.folders_measured, 2);
    assert_eq!(stats.folders_from_cache, 2);
    assert_eq!(stats.direct_file_bytes, 10);
    assert_eq!(stats.folder_bytes, 28100);
    assert_eq!(stats.total_bytes, 28110);
    assert_eq!(stats.min_size, Some(0));
    assert_eq!(stats.max_size, Some(10));
    assert_eq!(stats.median_size, Some(5));
    assert!(!stats.categories.is_empty());
    assert!(!stats.by_type.is_empty());
    assert!(stats.largest[0].path.ends_with("Beach.JPG"));
    assert_eq!(stats.common_parent.as_deref(), Some(d.path().to_string_lossy().as_ref()));
}

#[test]
fn folder_stats_cache_bounds_and_invalidates_ancestors() {
    let d = sample_tree();
    let sub = d.path().join("docs");
    let stats_root = folder_stats(d.path(), 1, None);
    let stats_sub = folder_stats(&sub, 1, None);
    let mut cache = FolderStatsCache::with_capacity(2);
    cache.put(d.path(), stats_root.clone(), 100);
    cache.put(&sub, stats_sub.clone(), 100);
    assert!(cache.get(d.path(), 110, 60).is_some());
    assert!(cache.get(&sub, 110, 60).is_some());
    // Adding a 3rd evicts oldest (root).
    cache.put(&d.path().join("photos"), stats_sub.clone(), 100);
    assert!(cache.get(d.path(), 110, 60).is_none());
    // Re-insert root and invalidate a child dir: root (ancestor) and child must both drop.
    cache.put(d.path(), stats_root, 100);
    cache.invalidate_affecting(&d.path().join("photos/sub"));
    assert!(cache.get(d.path(), 110, 60).is_none());
    assert!(cache.get(&d.path().join("photos"), 110, 60).is_none());
}

#[test]
fn disk_index_stats_match_live_walk_exact() {
    let d = sample_tree();
    fs::create_dir(d.path().join("hollow")).unwrap();
    let live = folder_stats(d.path(), 2, None);
    let idx = Index::scan(&[d.path().to_path_buf()], &ScanOptions { threads: 1, ..Default::default() });
    let idx_file = d.path().join("test.fastidx2");
    idx.save(&idx_file).unwrap();
    // Exclude `test.fastidx2` from live already measured before save!
    let disk = stats_from_disk_index(&idx_file, d.path()).unwrap();
    assert_eq!((disk.files, disk.folders, disk.total_bytes), (live.files, live.folders, live.total_bytes));
    assert_eq!((disk.max_depth, disk.empty_folders, disk.complete), (live.max_depth, live.empty_folders, live.complete));
    assert_eq!(disk.by_type.len(), live.by_type.len());
    assert_eq!(disk.largest[0].value, live.largest[0].value);

    // Cancelled disk index lookup must abort immediately with None, while progress beats fire when active.
    let cancelled = AtomicBool::new(true);
    assert!(stats_from_disk_index_with(&idx_file, d.path(), Some(&cancelled), None).is_none());
    let beats = AtomicU64::new(0);
    let active = stats_from_disk_index_with(&idx_file, d.path(), None, Some(&|| {
        beats.fetch_add(1, Ordering::Relaxed);
    }));
    assert!(active.is_some());
    assert!(beats.load(Ordering::Relaxed) >= 1);
}

#[test]
fn live_stats_reuse_cached_child_subtrees_and_emit_children() {
    let d = sample_tree();
    fs::create_dir(d.path().join("hollow")).unwrap();
    let docs_path = d.path().join("docs");
    let cached_docs = folder_stats(&docs_path, 1, None);
    let seen_children = parking_lot::Mutex::new(Vec::<std::path::PathBuf>::new());
    let counters = FolderStatsCounters::default();
    let combined = folder_stats_live(
        d.path(),
        2,
        None,
        Some(&counters),
        Some(&|p| (p == docs_path).then(|| cached_docs.clone())),
        Some(&|p, _| seen_children.lock().push(p.to_path_buf())),
    );
    let baseline = folder_stats(d.path(), 2, None);
    assert_eq!((combined.files, combined.folders, combined.total_bytes), (baseline.files, baseline.folders, baseline.total_bytes));
    assert_eq!((combined.max_depth, combined.empty_folders), (baseline.max_depth, baseline.empty_folders));
    // Cached `docs` was reused instead of walked, while uncached children (`photos`, `hollow`) triggered callbacks.
    let walked = seen_children.lock();
    assert!(!walked.contains(&docs_path));
    assert!(walked.contains(&d.path().join("photos")));

    // Partial snapshots produced from live counters contain accumulated file/folder/type/largest stats
    // marked `complete == false` while a live folder measurement is still reading.
    let partial = counters.snapshot_partial();
    assert!(!partial.complete);
    assert_eq!((partial.files, partial.folders, partial.total_bytes), (baseline.files, baseline.folders, baseline.total_bytes));
    assert!(!partial.by_type.is_empty());
    assert!(!partial.largest.is_empty());
}

#[test]
fn multi_selection_honors_cancellation_and_cached_folder_stats() {
    let d = sample_tree();
    let cached = folder_stats(&d.path().join("docs"), 1, None);
    let mut cached_map = HashMap::new();
    cached_map.insert(d.path().join("docs"), cached);
    let pool = rayon::ThreadPoolBuilder::new().num_threads(2).build().unwrap();
    let set = crate::indexset::IndexSet::default();

    let paths = vec![d.path().join("notes.txt"), d.path().join("docs")];
    let stats = multi_selection_stats(&paths, &set, &HashMap::new(), &cached_map, false, false, &pool, None);
    assert_eq!(stats.folders_from_cache, 1);
    assert_eq!(stats.folders_measured, 1);
    assert_eq!(stats.folder_bytes, 8100);

    let cancel = AtomicBool::new(true);
    let aborted = multi_selection_stats(&paths, &set, &HashMap::new(), &HashMap::new(), true, true, &pool, Some(&cancel));
    assert_eq!(aborted.total_items, 0);
}

#[test]
fn child_sizes_from_disk_index_resolves_direct_subfolders_in_one_pass() {
    let d = sample_tree();
    fs::create_dir_all(d.path().join("hollow")).unwrap();
    let disk = d.path().join("idx.fastidx2");
    let idx = Index::scan(&[d.path().to_path_buf()], &ScanOptions { threads: 1, ..Default::default() });
    idx.save(&disk).unwrap();
    let sizes = child_sizes_from_disk_index(&disk, d.path(), None, None);
    assert_eq!(sizes.get("docs").copied(), Some((8100, 3)));
    assert_eq!(sizes.get("photos").copied(), Some((20000, 1)));
    assert_eq!(sizes.get("hollow").copied(), Some((0, 0)));
}

#[test]
fn persistent_folder_stats_disk_cache_reloads_into_ram_and_updates_ancestors() {
    let d = sample_tree();
    let disk_dir = d.path().join("_stats_disk_cache");
    let docs = d.path().join("docs");
    let photos = d.path().join("photos");
    let stats_root = folder_stats(d.path(), 2, None);
    let stats_docs = folder_stats(&docs, 1, None);
    let stats_photos = folder_stats(&photos, 1, None);

    {
        let mut cache = FolderStatsCache::with_disk(2, Some(disk_dir.clone()), true, 64);
        cache.put_with_meta(d.path(), stats_root.clone(), 12345, 1_000);
        cache.put_with_meta(&docs, stats_docs.clone(), 12345, 1_000);
        cache.put_with_meta(&photos, stats_photos.clone(), 12345, 1_000);
        // Evicted root from RAM LRU (cap 2), so only disk holds root!
        assert!(cache.get(d.path(), 1_001, 3_600).is_none());
        let (dir, max_b, items) = cache.take_dirty_for_disk().unwrap();
        flush_stats_to_disk(&dir, max_b, &items).unwrap();
    }

    // Fresh process / empty RAM cache loads persisted stats back into RAM on demand!
    let mut reloaded = FolderStatsCache::with_disk(16, Some(disk_dir.clone()), true, 64);
    assert!(reloaded.is_empty());
    let root_hit = reloaded.get_or_load(d.path(), 1_100, 3_600).unwrap();
    assert_eq!(root_hit.total_bytes, stats_root.total_bytes);
    assert_eq!(root_hit.files, stats_root.files);
    assert!(reloaded.get(d.path(), 1_100, 3_600).is_some(), "disk hit must promote back into RAM");

    // Subdir in-app delta rolls up to cached ancestor without wiping siblings.
    let docs_hit = reloaded.get_or_load(&docs, 1_100, 3_600).unwrap();
    let photos_hit = reloaded.get_or_load(&photos, 1_100, 3_600).unwrap();
    let updated_anc = reloaded.update_ancestors_after_subdir_delta(
        &docs,
        docs_hit.total_bytes,
        docs_hit.total_bytes + 4096,
        docs_hit.files,
        docs_hit.files + 2,
        docs_hit.folders,
        docs_hit.folders + 1,
        1_200,
    );
    assert_eq!(updated_anc, 1);
    let root_after = reloaded.get(d.path(), 1_200, 3_600).unwrap();
    assert_eq!(root_after.total_bytes, stats_root.total_bytes + 4096);
    assert_eq!(root_after.files, stats_root.files + 2);
    assert_eq!(root_after.folders, stats_root.folders + 1);
    assert_eq!(reloaded.get(&photos, 1_200, 3_600).unwrap().total_bytes, photos_hit.total_bytes);

    let (under_cnt, under_bytes, _, _) = disk_stats_under(&disk_dir, d.path());
    assert_eq!(under_cnt, 3);
    assert!(under_bytes > 0);
    reloaded.remove_under(&docs);
    let (after_cnt, _, _, _) = disk_stats_under(&disk_dir, d.path());
    assert_eq!(after_cnt, 2);
    reloaded.clear();
    assert_eq!(disk_stats_under(&disk_dir, d.path()).0, 0);
}

#[test]
fn two_phase_scanner_prioritizes_largest_folders_first_and_caches_phase1_immediately() {
    let d = tempfile::tempdir().unwrap();
    let sub_small = d.path().join("aaa_small");
    let sub_big = d.path().join("zzz_big");
    let sub_unk = d.path().join("mmm_unknown");
    fs::create_dir_all(&sub_small).unwrap();
    fs::create_dir_all(&sub_big).unwrap();
    fs::create_dir_all(&sub_unk).unwrap();
    fs::write(sub_small.join("s.txt"), vec![1u8; 64]).unwrap();
    fs::write(sub_big.join("b.bin"), vec![2u8; 16 * 1024]).unwrap();
    fs::write(sub_unk.join("u.log"), vec![3u8; 512]).unwrap();

    let p1_order = parking_lot::Mutex::new(Vec::<std::path::PathBuf>::new());
    let phase1_root = parking_lot::Mutex::new(None::<FastFolderSize>);
    let phase2_children = parking_lot::Mutex::new(Vec::<std::path::PathBuf>::new());

    let hints = |p: &Path| -> Option<ChildSizeHint> {
        if p == sub_small {
            Some((64, 1, 0, false))
        } else if p == sub_big {
            Some((2 * 1024 * 1024 * 1024, 1, 0, false))
        } else {
            None
        }
    };

    let res = scan_folder_two_phase(
        d.path(),
        1, // single-threaded here to observe exact deterministic scheduling order
        None,
        None,
        Some(&hints),
        Some(&|sub, b, f, _, _| {
            if sub.parent() == Some(d.path()) {
                p1_order.lock().push(sub.to_path_buf());
                assert!(f >= 1 && b > 0);
            }
        }),
        Some(&|fast| {
            *phase1_root.lock() = Some(*fast);
        }),
        None,
        Some(&|sub, _| {
            if sub.parent() == Some(d.path()) {
                phase2_children.lock().push(sub.to_path_buf());
            }
        }),
    );

    let expected_total = 64 + 16 * 1024 + 512;
    assert!(res.fast.complete && res.stats.complete);
    assert_eq!(res.fast.bytes, expected_total);
    assert_eq!(res.stats.total_bytes, expected_total);
    assert_eq!(res.fast.files, 3);
    assert!(phase1_root.lock().is_some());
    assert_eq!(p1_order.lock()[0], sub_big, "largest folder must execute FIRST in Phase 1");
    assert_eq!(phase2_children.lock()[0], sub_big, "largest folder must execute FIRST in Phase 2");
    assert_eq!(p1_order.lock().last().unwrap(), &sub_unk, "unknown size runs after known tiers");
}

#[test]
fn remote_folder_stats_and_multi_item_aggregation_compute_sizes_and_distribution() {
    use crate::remote::Entry;
    let tree = |rp: &str| -> crate::Result<Vec<Entry>> {
        match rp {
            "/root" => Ok(vec![
                Entry { name: "photos".into(), is_dir: true, size: 0, modified: None },
                Entry { name: "empty".into(), is_dir: true, size: 0, modified: None },
                Entry { name: "readme.md".into(), is_dir: false, size: 400, modified: Some(1_700_000_010) },
            ]),
            "/root/photos" => Ok(vec![
                Entry { name: "a.jpg".into(), is_dir: false, size: 1200, modified: Some(1_700_000_020) },
                Entry { name: "b.jpg".into(), is_dir: false, size: 800, modified: Some(1_700_000_005) },
            ]),
            "/root/empty" => Ok(vec![]),
            _ => Ok(vec![]),
        }
    };

    let progress_seen = std::sync::atomic::AtomicUsize::new(0);
    let stats = folder_stats_remote_with(
        "sftp://host/root",
        "/root",
        tree,
        None,
        Some(&|_| {
            progress_seen.fetch_add(1, Ordering::Relaxed);
        }),
    )
    .unwrap();
    assert!(stats.complete);
    assert_eq!(stats.files, 3);
    assert_eq!(stats.folders, 2);
    assert_eq!(stats.empty_folders, 1);
    assert_eq!(stats.total_bytes, 2400);
    assert_eq!(stats.max_depth, 2);
    assert_eq!(stats.by_type[0].extension, "jpg");
    assert_eq!(stats.by_type[0].bytes, 2000);
    assert!(progress_seen.load(Ordering::Relaxed) >= 1);

    let multi = summarize_multi_items(vec![
        MultiItem::Dir {
            path: "mtp://Pixel/DCIM".into(),
            parent: Some("mtp://Pixel".into()),
            modified: None,
            created: None,
            hidden: false,
            readonly: false,
            symlink: false,
            attrs: vec![],
            stats: Some(stats),
            from_cache: false,
        },
        MultiItem::File {
            path: "mtp://Pixel/notes.txt".into(),
            parent: Some("mtp://Pixel".into()),
            ext: "txt".into(),
            size: 600,
            on_disk: 600,
            modified: Some(1_700_000_030_000),
            created: None,
            hidden: false,
            readonly: false,
            symlink: false,
            attrs: vec![],
        },
    ]);
    assert_eq!(multi.total_bytes, 3000);
    assert_eq!(multi.nested_files, 3);
    assert_eq!(multi.folders_measured, 1);
    assert_eq!(multi.unique_extensions, 3);
    assert!(!multi.categories.is_empty());

    let cancel = AtomicBool::new(true);
    let cancelled = folder_stats_remote_with("sftp://host/root", "/root", tree, Some(&cancel), None).unwrap();
    assert!(!cancelled.complete);
}

#[test]
fn incremental_scan_seeds_progress_from_cached_children_and_applies_ancestor_delta() {
    let d = sample_tree();
    let docs = d.path().join("docs");
    let photos = d.path().join("photos");
    let docs_stats = folder_stats(&docs, 1, None);
    let photos_stats = folder_stats(&photos, 1, None);

    // 1) Phase 1 progress must include cached fresh siblings up front instead of reporting from 0.
    let p1_seen = parking_lot::Mutex::new(Vec::<u64>::new());
    let hint = |sub: &Path| -> Option<ChildSizeHint> {
        (sub == docs).then_some((docs_stats.total_bytes, docs_stats.files, docs_stats.folders, true))
    };
    let fast = folder_size_fast_prioritized(
        d.path(),
        1,
        None,
        Some(&hint),
        Some(&|bytes, _| p1_seen.lock().push(bytes)),
        None,
    );
    assert!(fast.complete);
    let observed = p1_seen.lock();
    assert!(!observed.is_empty(), "Phase 1 must emit progress once fresh cached children are accumulated");
    assert!(observed[0] >= docs_stats.total_bytes, "first progress {} must already include cached child {}", observed[0], docs_stats.total_bytes);
    assert!(observed.windows(2).all(|w| w[1] >= w[0]), "Phase 1 progress must remain non-decreasing");

    // 2) Phase 2 must record all cached children into counters BEFORE any uncached child finishes.
    let counters = FolderStatsCounters::default();
    let seen_during_uncached = parking_lot::Mutex::new(Vec::<u64>::new());
    let combined = folder_stats_live_prioritized(
        d.path(),
        1,
        None,
        Some(&counters),
        Some(&|p| (p == docs).then(|| docs_stats.clone())),
        None,
        Some(&|_sub, _| {
            seen_during_uncached.lock().push(counters.total_bytes.load(Ordering::Relaxed));
        }),
    );
    assert!(combined.complete);
    let during = seen_during_uncached.lock();
    assert_eq!(during.len(), 1);
    assert!(
        during[0] >= docs_stats.total_bytes + photos_stats.total_bytes,
        "counters during uncached child walk ({}) must already include cached docs ({})",
        during[0],
        docs_stats.total_bytes
    );

    // 3) Quiet mtime drift detection + incremental parent stats update without invalidating siblings.
    let mut cache = FolderStatsCache::with_capacity(16);
    let root_mtime = crate::sizecache::read_dir_mtime_ms(d.path()).unwrap_or(1000).max(1);
    let docs_mtime = crate::sizecache::read_dir_mtime_ms(&docs).unwrap_or(1000).max(1);
    let photos_mtime = crate::sizecache::read_dir_mtime_ms(&photos).unwrap_or(1000).max(1);
    cache.put_with_meta(d.path(), combined.clone(), root_mtime, 100);
    cache.put_with_meta(&docs, docs_stats.clone(), docs_mtime, 100);
    cache.put_with_meta(&photos, photos_stats.clone(), photos_mtime, 100);

    let dirty_none = cache.stale_cached_subdirs(
        &[(docs.clone(), docs_mtime), (photos.clone(), photos_mtime)],
        110,
        3600,
    );
    assert!(dirty_none.is_empty(), "unchanged child mtimes must trigger zero re-walks");

    let dirty_one = cache.stale_cached_subdirs(
        &[(docs.clone(), docs_mtime + 5_000), (photos.clone(), photos_mtime)],
        110,
        3600,
    );
    assert_eq!(dirty_one, vec![docs.clone()]);

    let mut updated_docs = docs_stats.clone();
    updated_docs.total_bytes += 4096;
    updated_docs.files += 1;
    let ancestors = cache.apply_incremental_subdir_update(&docs, None, &updated_docs, docs_mtime + 5_000, 120);
    assert_eq!(ancestors.len(), 1);
    assert_eq!(ancestors[0].0, d.path());
    assert_eq!(ancestors[0].1.total_bytes, combined.total_bytes + 4096);
    assert_eq!(cache.get(d.path(), 120, 3600).unwrap().total_bytes, combined.total_bytes + 4096);
    assert_eq!(cache.get(&photos, 120, 3600).unwrap().total_bytes, photos_stats.total_bytes);

    let mut live = std::collections::HashSet::new();
    live.insert(crate::foldercache::norm_key(&docs.to_string_lossy()));
    let dropped = cache.prune_missing_under(d.path(), &live);
    assert_eq!(dropped, 1);
    assert!(cache.get(&photos, 120, 3600).is_none());
    assert!(cache.get(&docs, 120, 3600).is_some());
    assert!(cache.get(d.path(), 120, 3600).is_some());
}
