use super::*;

/// root/ photos/{a.jpg 9000, b.jpg 4000, raw/c.raw 20000}  docs/{d.txt 100}  n.txt 10
fn sample() -> tempfile::TempDir {
    let d = tempfile::tempdir().unwrap();
    let p = d.path();
    fs::create_dir_all(p.join("photos/raw")).unwrap();
    fs::create_dir_all(p.join("docs")).unwrap();
    fs::create_dir_all(p.join("empty")).unwrap();
    for (f, n) in [("photos/a.jpg", 9000), ("photos/b.jpg", 4000), ("photos/raw/c.raw", 20000), ("docs/d.txt", 100), ("n.txt", 10)] {
        fs::write(p.join(f), vec![7u8; n]).unwrap();
    }
    d
}

fn full() -> UsageOptions<'static> {
    UsageOptions { tree: TreeOptions { min_fraction: 0.0, ..TreeOptions::default() }, skip: vec![], ..Default::default() }
}

#[test]
fn measures_folders_and_files() {
    let d = sample();
    let a = scan(d.path(), &full()).unwrap();
    assert_eq!(a.total_bytes, 33110);
    assert_eq!(a.file_count, 5);
    assert_eq!(a.tree.size, 33110);
    let names: Vec<&str> = a.tree.children.iter().map(|c| c.name.as_str()).collect();
    assert_eq!(names, vec!["photos", "docs", "n.txt"]);
    assert_eq!(a.tree.children[0].size, 33000);
    assert_eq!(a.largest[0].name, "c.raw");
    assert_eq!(a.largest.len(), 5);
    assert!(a.largest.windows(2).all(|w| w[0].size >= w[1].size));
    assert!(a.tree.children[0].path.ends_with("photos"));
}

#[test]
fn every_folder_equals_the_sum_of_its_children() {
    let d = sample();
    let a = scan(d.path(), &full()).unwrap();
    fn check(n: &SizeNode) {
        if !n.children.is_empty() {
            assert_eq!(n.size, n.children.iter().map(|c| c.size).sum::<u64>(), "{}", n.name);
            n.children.iter().for_each(check);
        }
    }
    check(&a.tree);
}

#[test]
fn small_files_and_excess_children_fold_into_other() {
    let d = tempfile::tempdir().unwrap();
    for i in 0..5 {
        fs::write(d.path().join(format!("f{i}")), vec![0u8; 100 * (i + 1)]).unwrap();
    }
    let opts = UsageOptions {
        tree: TreeOptions { max_children: 2, min_fraction: 0.0, max_depth: 3, largest_files: 3 },
        skip: vec![],
        ..Default::default()
    };
    let a = scan(d.path(), &opts).unwrap();
    assert_eq!(a.tree.children.len(), 3);
    assert_eq!(a.tree.children[2].name, "(other)");
    assert_eq!(a.tree.children[2].size, 1500 - 500 - 400);
    assert_eq!(a.tree.children[2].path, "");
    assert_eq!(a.largest.len(), 3);
    assert_eq!(a.total_bytes, 1500);
}

#[test]
fn many_files_in_one_folder_are_still_totalled() {
    let d = tempfile::tempdir().unwrap();
    for i in 0..200u32 {
        fs::write(d.path().join(format!("f{i:03}")), vec![0u8; 10 + i as usize]).unwrap();
    }
    let a = scan(d.path(), &full()).unwrap();
    assert_eq!(a.file_count, 200);
    assert_eq!(a.total_bytes, (0..200u64).map(|i| 10 + i).sum::<u64>());
    // Only BIG_PER_DIR files are kept as tiles; the rest is one bucket.
    assert_eq!(a.tree.children.len(), BIG_PER_DIR + 1);
    assert_eq!(a.tree.children.iter().map(|c| c.size).sum::<u64>(), a.total_bytes);
    assert_eq!(a.largest[0].size, 10 + 199);
}

#[test]
fn counts_progress_and_honours_cancel() {
    let d = sample();
    let progress = ScanProgress::default();
    let a = scan(d.path(), &UsageOptions { progress: Some(&progress), ..full() }).unwrap();
    assert_eq!(progress.bytes.load(Ordering::Relaxed), a.total_bytes);
    // 5 files + 4 folders (photos, raw, docs, empty).
    assert_eq!(progress.entries.load(Ordering::Relaxed), 9);

    let cancel = AtomicBool::new(true);
    assert!(scan(d.path(), &UsageOptions { cancel: Some(&cancel), ..full() }).is_none());
    assert!(scan(&d.path().join("missing"), &full()).is_none());
}

#[test]
fn skipped_folders_are_left_out() {
    let d = sample();
    let skip = vec![d.path().join("photos")];
    let a = scan(d.path(), &UsageOptions { skip, ..full() }).unwrap();
    assert_eq!(a.total_bytes, 110);
}

#[cfg(unix)]
#[test]
fn symlinks_are_not_followed_or_counted() {
    let d = sample();
    std::os::unix::fs::symlink(d.path().join("photos"), d.path().join("loop")).unwrap();
    std::os::unix::fs::symlink(d.path(), d.path().join("photos/up")).unwrap();
    let a = scan(d.path(), &full()).unwrap();
    assert_eq!(a.total_bytes, 33110);
}

#[test]
fn snapshot_round_trips_and_is_small() {
    let d = sample();
    let store = tempfile::tempdir().unwrap();
    let a = scan(d.path(), &full()).unwrap();
    save_snapshot(store.path(), d.path(), &a, 1_700_000_000).unwrap();
    let (b, at) = load_snapshot(store.path(), d.path()).unwrap();
    assert_eq!(at, 1_700_000_000);
    assert_eq!(b.total_bytes, a.total_bytes);
    assert_eq!(b.file_count, a.file_count);
    fn flatten(n: &SizeNode, out: &mut Vec<(String, String, u64, bool)>) {
        out.push((n.name.clone(), n.path.clone(), n.size, n.is_dir));
        n.children.iter().for_each(|c| flatten(c, out));
    }
    let (mut x, mut y) = (vec![], vec![]);
    flatten(&a.tree, &mut x);
    flatten(&b.tree, &mut y);
    assert_eq!(x, y, "paths, sizes and kinds survive the round trip");
    let paths = |l: &[LargeFile]| l.iter().map(|f| (f.path.clone(), f.size, f.modified)).collect::<Vec<_>>();
    assert_eq!(paths(&a.largest), paths(&b.largest));
    let len = fs::metadata(snapshot_file(store.path(), d.path())).unwrap().len();
    assert!(len < 2048, "snapshot of a tiny tree is {len} bytes");
}

#[test]
fn file_types_are_counted_per_folder_and_overall() {
    let d = tempfile::tempdir().unwrap();
    fs::create_dir(d.path().join("sub")).unwrap();
    fs::write(d.path().join("a.TXT"), vec![0u8; 100]).unwrap();
    fs::write(d.path().join("b.txt"), vec![0u8; 50]).unwrap();
    fs::write(d.path().join("noext"), vec![0u8; 10]).unwrap();
    fs::write(d.path().join("sub/c.png"), vec![0u8; 400]).unwrap();
    let a = scan(d.path(), &full()).unwrap();
    let name = |id: u16| a.ext_names[id as usize].clone();
    let overall: Vec<(String, u64, u64)> = a.types.iter().map(|t| (name(t.ext), t.bytes, t.files)).collect();
    assert_eq!(overall[0], ("png".to_string(), 400, 1));
    assert!(overall.contains(&("txt".to_string(), 150, 2)), "{overall:?}");
    assert!(overall.contains(&("(no extension)".to_string(), 10, 1)));
    let sub = a.tree.children.iter().find(|c| c.name == "sub").unwrap();
    assert_eq!(sub.types.iter().map(|t| (name(t.0), t.1)).collect::<Vec<_>>(), vec![("png".to_string(), 400)]);
}

#[test]
fn partial_checkpoints_keep_their_flag() {
    let d = sample();
    let store = tempfile::tempdir().unwrap();
    let mut a = scan(d.path(), &full()).unwrap();
    assert!(a.complete);
    a.complete = false;
    save_snapshot(store.path(), d.path(), &a, 5).unwrap();
    let (b, _) = load_snapshot(store.path(), d.path()).unwrap();
    assert!(!b.complete, "a checkpoint must not pass for a finished scan");
}

#[test]
fn a_live_tree_can_be_read_mid_scan() {
    let live = std::sync::Arc::new(LiveDir::new(PathBuf::from("root"), "root".into()));
    live.files_bytes.store(100, Ordering::Relaxed);
    live.file_count.store(2, Ordering::Relaxed);
    let child = std::sync::Arc::new(LiveDir::new(PathBuf::from("root/sub"), "sub".into()));
    child.files_bytes.store(50, Ordering::Relaxed);
    child.file_count.store(1, Ordering::Relaxed);
    live.dirs.lock().push(child);
    // A folder that is registered but not read yet counts as empty, not as an error.
    live.dirs.lock().push(std::sync::Arc::new(LiveDir::new(PathBuf::from("root/pending"), "pending".into())));
    let (bytes, files) = totals(&live.freeze());
    assert_eq!((bytes, files), (150, 3));
}

#[test]
fn bad_or_foreign_snapshots_are_ignored() {
    let d = sample();
    let store = tempfile::tempdir().unwrap();
    assert!(load_snapshot(store.path(), d.path()).is_none());
    fs::write(snapshot_file(store.path(), d.path()), b"not a snapshot").unwrap();
    assert!(load_snapshot(store.path(), d.path()).is_none());
    let a = scan(d.path(), &full()).unwrap();
    save_snapshot(store.path(), d.path(), &a, 1).unwrap();
    // Same file name, different root recorded inside: rejected.
    let other = d.path().join("photos");
    fs::copy(snapshot_file(store.path(), d.path()), snapshot_file(store.path(), &other)).unwrap();
    assert!(load_snapshot(store.path(), &other).is_none());
}

#[test]
fn snapshots_of_one_place_can_be_removed() {
    let (a, b) = (sample(), sample());
    let store = tempfile::tempdir().unwrap();
    for d in [&a, &b] {
        let an = scan(d.path(), &full()).unwrap();
        save_snapshot(store.path(), d.path(), &an, 1).unwrap();
    }
    assert_eq!(snapshot_root(&snapshot_file(store.path(), a.path())).as_deref(), Some(a.path().to_str().unwrap()));
    let (files, bytes) = remove_snapshots_under(store.path(), a.path());
    assert_eq!((files, bytes > 0), (1, true));
    assert!(load_snapshot(store.path(), a.path()).is_none());
    assert!(load_snapshot(store.path(), b.path()).is_some());
    assert_eq!(remove_snapshots_under(store.path(), Path::new("/nowhere")).0, 0);
}

#[test]
fn old_snapshots_are_pruned() {
    let store = tempfile::tempdir().unwrap();
    for i in 0..5 {
        fs::write(store.path().join(format!("{i}.bin")), vec![0u8; 100]).unwrap();
        std::thread::sleep(std::time::Duration::from_millis(15));
    }
    prune_snapshots(store.path(), 3, u64::MAX);
    assert_eq!(fs::read_dir(store.path()).unwrap().count(), 3);
    assert!(store.path().join("4.bin").exists(), "newest are kept");
    prune_snapshots(store.path(), 10, 150);
    assert_eq!(fs::read_dir(store.path()).unwrap().count(), 1);
}

#[test]
fn analysis_from_index_matches_totals_types_and_largest() {
    let d = sample();
    let idx = crate::index::Index::scan(&[d.path().to_path_buf()], &crate::index::ScanOptions { threads: 1, ..Default::default() });
    let a = analysis_from_index(&idx, 0, &TreeOptions { min_fraction: 0.0, ..Default::default() });
    assert_eq!(a.total_bytes, 33110);
    assert_eq!(a.file_count, 5);
    assert!(!a.ext_names.is_empty());
    assert!(!a.types.is_empty());
    assert_eq!(a.largest[0].name, "c.raw");
    assert!(a.complete);
}

#[test]
fn remaining_estimate_prefers_index_then_snapshot_then_inodes_then_bytes_ratio() {
    let progress = ScanProgress::default();
    let d = sample();
    let a = scan(d.path(), &UsageOptions { progress: Some(&progress), ..full() }).unwrap();
    assert_eq!(progress.files.load(Ordering::Relaxed), a.file_count);
    assert_eq!(progress.files.load(Ordering::Relaxed), 5);

    assert_eq!(
        estimate_remaining(100, 120, 10_000, Some(500), Some(400), Some(300), Some(90_000)),
        Some((500, 380, EstimateSource::Index))
    );
    assert_eq!(
        estimate_remaining(100, 120, 10_000, None, Some(400), Some(300), Some(90_000)),
        Some((400, 300, EstimateSource::Snapshot))
    );
    // Monotonic clamping when folder grew past prior snapshot:
    assert_eq!(
        estimate_remaining(450, 500, 50_000, None, Some(400), None, None),
        Some((450, 0, EstimateSource::Snapshot))
    );
    assert_eq!(
        estimate_remaining(100, 120, 10_000, None, None, Some(1000), Some(90_000)),
        Some((1000, 880, EstimateSource::Inodes))
    );
    // Bytes ratio requires a fair sample of >= 256 files first:
    assert_eq!(estimate_remaining(100, 120, 10_000, None, None, None, Some(90_000)), None);
    assert_eq!(
        estimate_remaining(300, 340, 30_000, None, None, None, Some(90_000)),
        Some((900, 600, EstimateSource::BytesRatio))
    );
}

#[test]
fn concurrent_live_dir_freeze_zero_bytes_edge_and_600_file_scan_budget() {
    // Zero-byte ratio edge cases must never divide by zero or panic.
    assert_eq!(estimate_remaining(500, 600, 0, None, None, None, Some(100_000)), None);
    assert_eq!(estimate_remaining(500, 600, 10_000, None, None, None, Some(0)), None);

    // Concurrent LiveDir mutations + freeze() readers across 6 threads.
    let root = std::sync::Arc::new(LiveDir::new(PathBuf::from("root"), "root".into()));
    let r2 = root.clone();
    crate::test_strict::strict_concurrent("usage.livedir_race", 6, move |tid| {
        let sub = std::sync::Arc::new(LiveDir::new(PathBuf::from(format!("root/w_{tid}")), format!("w_{tid}")));
        sub.file_count.store(10, Ordering::Relaxed);
        sub.files_bytes.store(1024, Ordering::Relaxed);
        r2.dirs.lock().push(sub);
        let _ = totals(&r2.freeze());
    });
    let (b, f) = totals(&root.freeze());
    assert_eq!((b, f), (6 * 1024, 6 * 10));

    // 600-file disk usage scan + snapshot save completes fast.
    let d = tempfile::tempdir().unwrap();
    for folder in 0..12 {
        let sub = d.path().join(format!("pkg_{folder:02}"));
        fs::create_dir_all(&sub).unwrap();
        for item in 0..50 {
            fs::write(sub.join(format!("f_{item:02}.dat")), b"abcd").unwrap();
        }
    }
    let analyzed = crate::test_strict::strict_budget_ms("usage.scan_600", 500, || {
        scan(d.path(), &full()).unwrap_or_else(|| {
            crate::test_strict::log_error("usage.scan_600_res", "scan returned None unexpectedly");
            panic!("scan returned None")
        })
    });
    assert_eq!(analyzed.file_count, 600);
    assert_eq!(analyzed.total_bytes, 2_400);
}

#[test]
fn scan_with_cache_reuses_unchanged_leaf_hits_and_captures_listings_and_stats() {
    let d = sample();
    let photos_raw = d.path().join("photos/raw");
    let docs = d.path().join("docs");
    let photos_raw_mt = crate::sizecache::read_dir_mtime_ms(&photos_raw).unwrap_or(1000).max(1);

    let lookup = |p: &Path, live_mt: Option<i64>| -> Option<CachedSubtreeHit> {
        if p == photos_raw && live_mt.is_none_or(|m| m == photos_raw_mt) {
            Some(CachedSubtreeHit {
                bytes: 20_000,
                files: 1,
                folders: 0,
                dir_mtime_ms: photos_raw_mt,
                empty_folders: 0,
                max_depth: 0,
                by_type: vec![("raw".into(), 1, 20_000)],
                largest: vec![(20_000, photos_raw.join("c.raw").to_string_lossy().into_owned(), 1)],
                newest: None,
                oldest: None,
            })
        } else {
            None
        }
    };

    let opts = UsageOptions {
        cache_lookup: Some(&lookup),
        collect_cache: true,
        tree: TreeOptions { min_fraction: 0.0, ..Default::default() },
        skip: vec![],
        ..Default::default()
    };
    let (analysis, sync) = scan_with_cache(d.path(), &opts).unwrap();
    assert_eq!(analysis.total_bytes, 33_110);
    assert_eq!(analysis.file_count, 5);
    assert_eq!(analysis.largest[0].name, "c.raw");
    assert_eq!(sync.cache_hits, 1, "unchanged cached leaf photos/raw must hit cache");
    assert_eq!(sync.scanned_dirs, 4, "only root, photos, docs, empty scanned on disk");
    assert_eq!(sync.live_dirs.len(), 4, "reused cache node does not duplicate live write-back");

    let docs_rec = sync.live_dirs.iter().find(|r| r.path == docs).unwrap();
    assert_eq!(docs_rec.bytes, 100);
    assert_eq!(docs_rec.files, 1);
    assert!(docs_rec.direct_entries.as_ref().is_some_and(|e| e.len() == 1 && e[0].name == "d.txt"));

    let root_parent = sync.visited_parents.iter().find(|(p, _)| p == d.path()).unwrap();
    assert_eq!(root_parent.1.len(), 3);
}

#[test]
fn analysis_from_cached_entries_avoids_double_counting_and_synthesizes_1k_folders_fast() {
    let root = Path::new("/vol");
    let a = Path::new("/vol/a");
    let b = Path::new("/vol/b");
    let nodes = vec![
        CachedFolderNode {
            path: root.to_path_buf(),
            stats: crate::details::FolderStats {
                files: 15,
                folders: 2,
                total_bytes: 1_500,
                max_depth: 1,
                largest: vec![crate::details::PathStat { path: "/vol/a/big.bin".into(), value: 900 }],
                by_type: vec![crate::details::TypeUsage { extension: "bin".into(), count: 15, bytes: 1_500 }],
                newest: None,
                oldest: None,
                empty_folders: 0,
                complete: true,
            },
        },
        CachedFolderNode {
            path: a.to_path_buf(),
            stats: crate::details::FolderStats {
                files: 10,
                folders: 0,
                total_bytes: 1_000,
                max_depth: 0,
                largest: vec![crate::details::PathStat { path: "/vol/a/big.bin".into(), value: 900 }],
                by_type: vec![crate::details::TypeUsage { extension: "bin".into(), count: 10, bytes: 1_000 }],
                newest: None,
                oldest: None,
                empty_folders: 0,
                complete: true,
            },
        },
        CachedFolderNode {
            path: b.to_path_buf(),
            stats: crate::details::FolderStats {
                files: 2,
                folders: 0,
                total_bytes: 200,
                max_depth: 0,
                largest: vec![],
                by_type: vec![crate::details::TypeUsage { extension: "bin".into(), count: 2, bytes: 200 }],
                newest: None,
                oldest: None,
                empty_folders: 0,
                complete: true,
            },
        },
    ];
    let synthesized = analysis_from_cached_entries(root, &nodes, &TreeOptions { min_fraction: 0.0, ..Default::default() }).unwrap();
    assert_eq!(synthesized.total_bytes, 1_500, "parent total must equal root total with zero double-counting");
    assert_eq!(synthesized.file_count, 15);
    assert!(synthesized.complete);
    assert_eq!(synthesized.tree.children[0].name, "a");
    assert_eq!(synthesized.tree.children[0].size, 1_000);

    let mut bulk = Vec::with_capacity(1_000);
    for i in 0..1_000u64 {
        bulk.push(CachedFolderNode {
            path: PathBuf::from(format!("/vol/sub_{:04}", i)),
            stats: crate::details::FolderStats {
                files: 10,
                folders: 0,
                total_bytes: 4096 + i,
                max_depth: 0,
                largest: vec![],
                by_type: vec![crate::details::TypeUsage { extension: "dat".into(), count: 10, bytes: 4096 + i }],
                newest: None,
                oldest: None,
                empty_folders: 0,
                complete: true,
            },
        });
    }
    let bulk_res = crate::test_strict::strict_budget_ms("usage.synth_1k_cached", 80, || {
        analysis_from_cached_entries(root, &bulk, &TreeOptions::default()).unwrap()
    });
    assert_eq!(bulk_res.file_count, 10_000);
}

#[test]
fn scan_with_cache_concurrent_incremental_reuse_hits_perf_budget() {
    let d = tempfile::tempdir().unwrap();
    let mut leaves = Vec::with_capacity(20);
    for i in 0..20 {
        let sub = d.path().join(format!("mod_{i:02}"));
        fs::create_dir_all(&sub).unwrap();
        for j in 0..20 {
            fs::write(sub.join(format!("item_{j:02}.dat")), vec![5u8; 128]).unwrap();
        }
        leaves.push(sub);
    }
    let first_opts = UsageOptions {
        threads: 4,
        collect_cache: true,
        tree: TreeOptions { min_fraction: 0.0, ..Default::default() },
        skip: vec![],
        ..Default::default()
    };
    let (first_analysis, first_sync) = scan_with_cache(d.path(), &first_opts).unwrap();
    assert_eq!(first_analysis.file_count, 400);
    assert_eq!(first_analysis.total_bytes, 400 * 128);

    // Cache all 20 leaf records keyed by path.
    let mut cached_leaves: HashMap<PathBuf, (ScannedDirRecord, i64)> = HashMap::new();
    for rec in first_sync.live_dirs {
        if rec.folders == 0 && rec.path != d.path() {
            let mt = rec.dir_mtime_ms.max(1);
            cached_leaves.insert(rec.path.clone(), (rec, mt));
        }
    }
    assert_eq!(cached_leaves.len(), 20);

    // Modify leaf #7 externally (force mtime drift so filesystem timestamp granularity never interferes).
    let dirty_leaf = leaves[7].clone();
    fs::write(dirty_leaf.join("added.dat"), vec![9u8; 256]).unwrap();
    if let Some((_, mt)) = cached_leaves.get_mut(&dirty_leaf) {
        *mt = mt.saturating_sub(10_000);
    }

    let lookup = |p: &Path, live_mt: Option<i64>| -> Option<CachedSubtreeHit> {
        let (rec, cached_mt) = cached_leaves.get(p)?;
        if live_mt.is_none_or(|m| m != *cached_mt) {
            return None;
        }
        Some(CachedSubtreeHit {
            bytes: rec.bytes,
            files: rec.files,
            folders: 0,
            dir_mtime_ms: *cached_mt,
            empty_folders: rec.empty_folders,
            max_depth: rec.max_depth,
            by_type: rec.by_type.iter().map(|t| (t.extension.clone(), t.count, t.bytes)).collect(),
            largest: rec.largest.iter().map(|l| (l.value.max(0) as u64, l.path.clone(), 0)).collect(),
            newest: None,
            oldest: None,
        })
    };

    let (second_analysis, second_sync) = crate::test_strict::strict_budget_ms("usage.incremental_cache_rescan", 250, || {
        scan_with_cache(
            d.path(),
            &UsageOptions {
                threads: 4,
                cache_lookup: Some(&lookup),
                collect_cache: true,
                tree: TreeOptions { min_fraction: 0.0, ..Default::default() },
                skip: vec![],
                ..Default::default()
            },
        )
        .unwrap()
    });
    assert_eq!(second_analysis.file_count, 401);
    assert_eq!(second_analysis.total_bytes, 400 * 128 + 256);
    assert_eq!(second_sync.cache_hits, 19, "19 unchanged leaves must skip file reads via shared cache");
    assert_eq!(second_sync.scanned_dirs, 2, "only root and modified leaf #7 scan on disk");
}
