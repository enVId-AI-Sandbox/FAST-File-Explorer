use crate::details::{folder_size_fast, folder_stats, stats_from_disk_index, FolderStatsCache, FolderStatsCounters};
use crate::entry::list_dir;
use crate::index::{Index, ScanOptions};
use crate::pools::WorkerPools;
use crate::resources::Budget;
use std::fs;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::Arc;
use std::time::{Duration, Instant};

fn ci_env() -> bool {
    std::env::var_os("CI").is_some() || std::env::var_os("GITHUB_ACTIONS").is_some()
}

fn build_perf_fixture(root: &std::path::Path, dirs: usize, files_per_dir: usize) {
    let payload = vec![b'x'; 512];
    for d in 0..dirs {
        let dir = root.join(format!("pkg_{d:03}/src/sub"));
        fs::create_dir_all(&dir).unwrap();
        for f in 0..files_per_dir {
            let ext = match f % 3 {
                0 => "rs",
                1 => "ts",
                _ => "txt",
            };
            fs::write(dir.join(format!("item_{f}.{ext}")), &payload).unwrap();
        }
    }
}

#[test]
fn local_perf_index_scan_disk_stats_and_listing_budgets() {
    if ci_env() {
        return;
    }
    let tmp = tempfile::tempdir().unwrap();
    // 100 packages * 15 files = 1,500 files + 300 nested directories.
    build_perf_fixture(tmp.path(), 100, 15);

    // 1. Index scan throughput & strict in-memory RAM ceiling (< 2 MB for 1,800 entries, < 1500 ms).
    let t_scan = Instant::now();
    let idx = Index::scan(&[tmp.path().to_path_buf()], &ScanOptions { threads: 4, ..Default::default() });
    let scan_ms = t_scan.elapsed().as_millis();
    assert!(idx.len() >= 1_800, "unexpected entry count {}", idx.len());
    assert!(idx.memory_bytes() < 2 * 1024 * 1024, "index memory {} exceeded 2 MB budget", idx.memory_bytes());
    assert!(scan_ms < 1_500, "Index::scan took {scan_ms}ms (budget < 1500ms)");

    // 2. FASTIDX2 disk save + direct subtree disk stats speed (< 80 ms without loading drive into RAM).
    let disk_file = tmp.path().join("perf.fastidx2");
    idx.save(&disk_file).unwrap();
    let target = tmp.path().join("pkg_042");
    let t_disk = Instant::now();
    let disk_stats = stats_from_disk_index(&disk_file, &target).unwrap();
    let disk_ms = t_disk.elapsed().as_millis();
    assert_eq!(disk_stats.files, 15);
    assert!(disk_ms < 80, "stats_from_disk_index took {disk_ms}ms (budget < 80ms)");

    // 3. Parallel live folder_stats budget across nested tree (< 1000 ms).
    let t_stats = Instant::now();
    let live = folder_stats(tmp.path(), 4, None);
    let stats_ms = t_stats.elapsed().as_millis();
    assert!(live.complete && live.files >= 1_500);
    assert!(stats_ms < 1_000, "folder_stats took {stats_ms}ms (budget < 1000ms)");

    // 4. Folder listing speed on direct directory read (< 100 ms).
    let t_list = Instant::now();
    let listed = list_dir(tmp.path(), true).unwrap();
    let list_ms = t_list.elapsed().as_millis();
    assert_eq!(listed.len(), 101); // 100 dirs + perf.fastidx2
    assert!(list_ms < 100, "list_dir took {list_ms}ms (budget < 100ms)");

    // 5. FolderStatsCache O(1) lookup stays sub-millisecond.
    let mut cache = FolderStatsCache::default();
    cache.put(tmp.path(), live.clone(), 100);
    let t_cache = Instant::now();
    assert!(cache.get(tmp.path(), 105, 1800).is_some());
    assert!(t_cache.elapsed().as_millis() < 5);

    // 6. Fast size-only scan matches folder_stats totals accurately within tight time budget.
    let t_fast = Instant::now();
    let (fast_bytes, fast_files, fast_ok) = folder_size_fast(tmp.path(), 4, None, None, None);
    assert!(fast_ok);
    assert_eq!(fast_bytes, live.total_bytes);
    assert_eq!(fast_files, live.files);
    assert!(t_fast.elapsed().as_millis() < 500, "folder_size_fast took {}ms", t_fast.elapsed().as_millis());
}

#[test]
fn flat_directory_streams_incremental_batch_counters() {
    let tmp = tempfile::tempdir().unwrap();
    for i in 0..600 {
        fs::write(tmp.path().join(format!("f_{i:04}.dat")), b"12345678").unwrap();
    }
    let counters = FolderStatsCounters::default();
    let stats = crate::details::folder_stats_live(tmp.path(), 2, None, Some(&counters), None, None);
    assert!(stats.complete);
    assert_eq!(stats.files, 600);
    assert_eq!(counters.files.load(Ordering::Relaxed), 600);
    assert_eq!(counters.total_bytes.load(Ordering::Relaxed), 600 * 8);
}

#[test]
fn local_perf_cancellation_and_isolated_pools_never_starve_metrics_or_io() {
    if ci_env() {
        return;
    }
    let tmp = tempfile::tempdir().unwrap();
    build_perf_fixture(tmp.path(), 60, 15);

    // Cooperative cancel must abort active folder_stats quickly instead of hanging for seconds.
    let cancel = AtomicBool::new(true);
    let t_cancel = Instant::now();
    let aborted = folder_stats(tmp.path(), 4, Some(&cancel));
    assert!(!aborted.complete);
    assert!(t_cancel.elapsed().as_millis() < 30, "cancelled folder_stats took {}ms", t_cancel.elapsed().as_millis());

    // Saturate background_io and active_io? Verify active_io runs immediately even when background_io is blocked!
    let mut b = Budget::minimal();
    b.io_threads = 2;
    b.index_threads = 1;
    let pools = WorkerPools::new(&b);
    let gate = Arc::new(AtomicBool::new(true));
    let entered = Arc::new(AtomicBool::new(false));
    let g2 = gate.clone();
    let e2 = entered.clone();
    pools.background_io().spawn(move || {
        e2.store(true, Ordering::SeqCst);
        while g2.load(Ordering::SeqCst) {
            std::thread::sleep(Duration::from_millis(5));
        }
    });
    while !entered.load(Ordering::SeqCst) {
        std::thread::sleep(Duration::from_millis(2));
    }

    let t_iso = Instant::now();
    let ran = AtomicUsize::new(0);
    pools.active_io().install(|| {
        ran.fetch_add(1, Ordering::SeqCst);
    });
    let t_metrics = Instant::now();
    pools.metrics().install(|| {
        ran.fetch_add(1, Ordering::SeqCst);
    });
    assert!(t_metrics.elapsed().as_millis() < 25);

    // Also saturate `stats` pool and confirm `metrics` & `active_io` still finish within strict 25ms budget.
    let s_entered = Arc::new(AtomicBool::new(false));
    let s2 = s_entered.clone();
    let g3 = gate.clone();
    pools.stats().spawn(move || {
        s2.store(true, Ordering::SeqCst);
        while g3.load(Ordering::SeqCst) {
            std::thread::sleep(Duration::from_millis(5));
        }
    });
    while !s_entered.load(Ordering::SeqCst) {
        std::thread::sleep(Duration::from_millis(2));
    }
    let t_under_stats = Instant::now();
    pools.metrics().install(|| {
        ran.fetch_add(1, Ordering::SeqCst);
    });
    gate.store(false, Ordering::SeqCst);
    assert_eq!(ran.load(Ordering::SeqCst), 3);
    assert!(t_iso.elapsed().as_millis() < 25);
    assert!(t_under_stats.elapsed().as_millis() < 25);
}

#[test]
fn race_rapid_folder_stats_cancellation_storm_never_deadlocks() {
    let tmp = tempfile::tempdir().unwrap();
    build_perf_fixture(tmp.path(), 30, 10);

    let baseline = folder_stats(tmp.path(), 2, None);
    assert_eq!(baseline.files, 300);

    let mut handles = Vec::new();
    let pool = WorkerPools::new(&Budget { io_threads: 4, ..Budget::minimal() }).stats();
    for _ in 0..12 {
        let cancel = Arc::new(AtomicBool::new(false));
        let c_worker = cancel.clone();
        let root = tmp.path().to_path_buf();
        let h = std::thread::spawn(move || {
            let s = folder_stats(&root, 2, Some(&c_worker));
            s.complete
        });
        cancel.store(true, Ordering::Relaxed);
        handles.push((h, cancel));
    }
    for (h, _) in handles {
        let _ = h.join().unwrap();
    }

    // Final uncancelled measurement on the same pool must complete cleanly with exact counts.
    let done = pool.install(|| folder_stats(tmp.path(), 4, None));
    assert!(done.complete);
    assert_eq!((done.files, done.folders, done.total_bytes), (baseline.files, baseline.folders, baseline.total_bytes));
}

#[test]
fn local_perf_bulk_file_transfer_copy_and_move_throughput() {
    if ci_env() {
        return;
    }
    let src_dir = tempfile::tempdir().unwrap();
    let dst_dir = tempfile::tempdir().unwrap();
    let tree = src_dir.path().join("bundle");
    build_perf_fixture(&tree, 25, 12); // 300 files + nested dirs
    let big = tree.join("archive_8mb.bin");
    let big_bytes: Vec<u8> = (0..(8 * 1024 * 1024)).map(|i| (i & 0xFF) as u8).collect();
    fs::write(&big, &big_bytes).unwrap();

    let spec = crate::transfer::TransferSpec {
        op: crate::transfer::Op::Copy,
        sources: vec![tree.clone()],
        dest_dir: dst_dir.path().to_path_buf(),
        conflict: crate::transfer::Conflict::Overwrite,
        preserve_times: true,
        large_threshold: 1024 * 1024,
        max_parallel: 0,
        method: crate::transfer::method::MethodPref::Native,
        skip_identical: true,
        active_files: 0,
        speed_test: false,
        early_start_ms: 50,
    };

    let t0 = Instant::now();
    let updates = Arc::new(parking_lot::Mutex::new(Vec::<crate::transfer::Progress>::new()));
    let u2 = updates.clone();
    let handle = crate::transfer::start(1, spec, Budget { io_threads: 4, progress_ms: 40, ..Budget::minimal() }, Vec::new(), None, move |p| {
        u2.lock().push(p);
    });
    handle.wait();
    let elapsed_ms = t0.elapsed().as_millis();

    let log = updates.lock();
    let last = log.last().unwrap().clone();
    assert_eq!(last.phase, crate::transfer::Phase::Done, "{:?}", last.errors);
    assert_eq!(last.files_done, 301);
    assert!(fs::read(dst_dir.path().join("bundle/archive_8mb.bin")).unwrap() == big_bytes);
    assert!(elapsed_ms < 5_000, "bulk copy took {elapsed_ms}ms (budget < 5000ms)");
}

#[test]
fn local_perf_rwlock_writes_never_block_behind_disk_stats_or_listing_io() {
    if ci_env() {
        return;
    }
    let tmp = tempfile::tempdir().unwrap();
    build_perf_fixture(tmp.path(), 80, 10);
    let idx = Index::scan(&[tmp.path().to_path_buf()], &ScanOptions { threads: 4, ..Default::default() });
    let disk_file = tmp.path().join("perf_rw.fastidx2");
    idx.save(&disk_file).unwrap();

    let lock = Arc::new(parking_lot::RwLock::new(Arc::new(crate::indexset::IndexSet::default().with_part(Arc::new(idx)))));
    let stop = Arc::new(AtomicBool::new(false));
    let mut readers = Vec::new();
    for i in 0..4 {
        let l = lock.clone();
        let p = tmp.path().join(format!("pkg_{:03}", i * 10));
        let df = disk_file.clone();
        let st = stop.clone();
        readers.push(std::thread::spawn(move || {
            while !st.load(Ordering::Relaxed) {
                // Pattern enforced by commands.rs: release RwLock read guard before disk index I/O.
                let ram_hit = { l.read().folder_stats(&p) };
                let _ = ram_hit.or_else(|| stats_from_disk_index(&df, &p));
            }
        }));
    }

    let t_writer = Instant::now();
    for _ in 0..20 {
        let cur = { lock.read().clone() };
        *lock.write() = cur;
        std::thread::sleep(Duration::from_millis(2));
    }
    let writer_ms = t_writer.elapsed().as_millis();
    stop.store(true, Ordering::Relaxed);
    for r in readers {
        r.join().unwrap();
    }
    assert!(writer_ms < 250, "RwLock writes stalled behind concurrent readers ({writer_ms}ms)");
}

#[test]
fn ci_safe_algorithmic_latency_and_cache_invalidation_budgets() {
    crate::test_strict::strict_budget_ms("perf.2k_query_parse", 40, || {
        for i in 0..2_000 {
            let q = crate::search::Query::parse(&format!("report_{i} ext:pdf size:>10kb type:file"));
            assert!(!q.is_empty());
        }
    });

    crate::test_strict::strict_budget_ms("perf.4k_stats_cache_ops", 60, || {
        let mut cache = FolderStatsCache::with_capacity(256);
        let sample = crate::details::FolderStats {
            files: 10,
            folders: 2,
            total_bytes: 4096,
            max_depth: 1,
            largest: Vec::new(),
            by_type: Vec::new(),
            newest: None,
            oldest: None,
            empty_folders: 0,
            complete: true,
        };
        for i in 0..2_000u64 {
            let p = std::path::PathBuf::from(format!("/root/dir_{i}"));
            cache.put(&p, sample.clone(), i);
            let _ = cache.get(&p, i + 1, 60);
        }
        cache.invalidate_affecting(std::path::Path::new("/root/dir_1999"));
    });
}

#[test]
fn local_perf_sniff_and_media_headers_throughput_budget() {
    if ci_env() {
        return;
    }
    let tmp = tempfile::tempdir().unwrap();
    let mut paths = Vec::with_capacity(240);
    let ts_xml = b"<?xml version=\"1.0\"?><!DOCTYPE TS><TS version=\"2.1\"></TS>";
    let mkv_hdr = [0x1A, 0x45, 0xDF, 0xA3, 0x9F, 0x42, 0x86, 0x81, 0x01];
    for i in 0..120 {
        let ts_p = tmp.path().join(format!("trans_{i:03}.ts"));
        fs::write(&ts_p, ts_xml).unwrap();
        paths.push(ts_p);

        let mkv_p = tmp.path().join(format!("clip_{i:03}.mkv"));
        fs::write(&mkv_p, mkv_hdr).unwrap();
        paths.push(mkv_p);
    }

    crate::test_strict::strict_budget_ms("perf.240_sniff_and_media_headers", 250, || {
        for p in &paths {
            let _ = crate::test_strict::strict_ok("perf.sniff_path", crate::sniff::sniff_path(p));
            let _ = crate::media::read(p);
        }
    });
}

#[test]
fn ci_safe_aggressive_throughput_ceilings_across_subsystems() {
    crate::test_strict::strict_budget_ms("perf.10k_remote_url_parses", 80, || {
        for i in 0..10_000 {
            let url = format!("sftp://user{i}@files.example.com:22/home/user/dir_{i}/item.tar.gz");
            let loc = crate::test_strict::strict_ok("perf.parse_url", crate::remote::Location::parse(&url));
            assert_eq!(loc.protocol, crate::remote::Protocol::Sftp);
        }
    });

    crate::test_strict::strict_budget_ms("perf.10k_cache_policy_evals", 80, || {
        let mut settings = crate::settings::Settings::default();
        settings.advanced.insert(
            crate::cachepolicy::KEY.into(),
            serde_json::json!(["/mnt/nas", "/tmp/scratch"]),
        );
        let rules = crate::cachepolicy::rules(&settings);
        let p = std::path::Path::new("/mnt/nas/projects/sub/file.bin");
        for _ in 0..10_000 {
            assert!(crate::cachepolicy::excluded(&rules, p));
        }
    });

    crate::test_strict::strict_budget_ms("perf.6_thread_query_and_sizecache_contention", 250, || {
        let size_cache = Arc::new(parking_lot::Mutex::new(crate::sizecache::SizeCache::default()));
        crate::test_strict::strict_concurrent("perf.concurrent_ops", 6, move |tid| {
            for i in 0..500u64 {
                let q = crate::search::Query::parse(&format!("asset_{tid}_{i} ext:png"));
                assert!(!q.is_empty());
                let dir = std::path::PathBuf::from(format!("/work/t{tid}/d{i}"));
                let mut guard = size_cache.lock();
                guard.put(&dir, i * 1024, i, 100 + i);
                assert!(guard.get(&dir).is_some());
            }
        });
    });
}

#[test]
fn million_entry_two_phase_scan_and_immediate_size_cache_hits_strict_budget() {
    use crate::details::{flush_stats_to_disk, folder_size_fast_prioritized, stats_from_index, FolderStatsCache};
    use crate::sizecache::{SizeBucket, SizeCache};
    use std::path::PathBuf;

    // Synthesize 1,010,000 entries (10,000 folders x 100 files) and persist/reload size & metadata caches.
    // Phase 1 must scan & cache sizes across 1,000,000 entries far faster than the 5-10s target.
    let tmp = tempfile::tempdir().unwrap();
    let dir_count = 10_000usize;
    let files_per_dir = 100usize;
    let total_entries = dir_count * (files_per_dir + 1);
    assert!(total_entries >= 1_000_000);

    type SimFolderFiles = (PathBuf, Vec<(u64, &'static str, i64)>);
    let mut folder_entries: Vec<SimFolderFiles> = Vec::with_capacity(dir_count);
    for d in 0..dir_count {
        let mut files = Vec::with_capacity(files_per_dir);
        let base_sz = match d % 6 {
            0 => 120 * 1024 * 1024, // huge/massive folders
            1 => 2 * 1024 * 1024,
            2 => 250 * 1024,
            _ => 4_096,
        };
        for f in 0..files_per_dir {
            let ext = match f % 4 {
                0 => "rs",
                1 => "mp4",
                2 => "png",
                _ => "log",
            };
            files.push((base_sz + f as u64, ext, 1_700_000_000 + f as i64));
        }
        folder_entries.push((PathBuf::from(format!("/million/b_{:02}/dir_{d:05}", d % 50)), files));
    }

    let size_file = tmp.path().join("million-sizes.bin");
    let size_cache = Arc::new(parking_lot::Mutex::new(SizeCache::default()));

    // Phase 1: Parallel fast size+count aggregation across 1,000,000 files & 10,000 folders + immediate cache save.
    crate::test_strict::strict_budget_ms("perf.1M_phase1_sizes_and_immediate_cache", 2_500, || {
        use rayon::prelude::*;
        let chunk_results: Vec<(usize, u64, u64)> = folder_entries
            .par_iter()
            .enumerate()
            .map(|(i, (_, files))| {
                let mut bytes = 0u64;
                for (sz, _, _) in files {
                    bytes += *sz;
                }
                (i, bytes, files.len() as u64)
            })
            .collect();

        {
            let mut guard = size_cache.lock();
            for (i, bytes, fcnt) in chunk_results {
                guard.put_full(&folder_entries[i].0, bytes, fcnt, 0, 1_700_000_000, true, 1_000);
            }
            guard.save(&size_file).unwrap();
        }
    });

    let loaded = SizeCache::load(&size_file);
    assert_eq!(loaded.len(), dir_count);
    let paths: Vec<PathBuf> = folder_entries.iter().take(200).map(|(p, _)| p.clone()).collect();
    let prioritized = loaded.partition_by_size_bucket(&paths);
    assert!(prioritized[0].bucket >= prioritized.last().unwrap().bucket);
    assert!(matches!(prioritized[0].bucket, SizeBucket::Huge | SizeBucket::Massive));

    // Phase 2: Complex metadata (types, largest, disk persistence & reload into RAM LRU).
    let stats_dir = tmp.path().join("folder-stats");
    let mini = tempfile::tempdir().unwrap();
    for d in 0..80 {
        let sub = mini.path().join(format!("mod_{d:03}"));
        fs::create_dir_all(&sub).unwrap();
        for f in 0..10 {
            fs::write(sub.join(format!("f_{f}.rs")), vec![b'a'; 64]).unwrap();
        }
    }
    crate::test_strict::strict_budget_ms("perf.phase2_metadata_cache_and_reload", 1_500, || {
        let idx = Index::scan(&[mini.path().to_path_buf()], &ScanOptions { threads: 4, ..Default::default() });
        let mut scache = FolderStatsCache::with_disk(16, Some(stats_dir.clone()), true, 32);
        for d in 0..40 {
            let p = mini.path().join(format!("mod_{d:03}"));
            if let Some(fid) = idx.find_path(&p) {
                let st = stats_from_index(&idx, fid);
                scache.put_with_meta(&p, st, 1_700_000_000_000, 2_000);
            }
        }
        let (dir, max_b, items) = scache.take_dirty_for_disk().unwrap();
        flush_stats_to_disk(&dir, max_b, &items).unwrap();

        // Reload cold RAM cache from persistent disk store on demand.
        let mut fresh = FolderStatsCache::with_disk(16, Some(stats_dir.clone()), true, 32);
        let probe = mini.path().join("mod_005");
        let hit = fresh.get_or_load(&probe, 2_050, 3_600).unwrap();
        assert_eq!(hit.files, 10);
        assert!(fresh.get(&probe, 2_050, 3_600).is_some());

        // Real filesystem fast prioritized scan reuses fresh SizeCache hits accurately.
        let fast = folder_size_fast_prioritized(mini.path(), 4, None, None, None, None);
        assert!(fast.complete);
        assert_eq!(fast.files, 800);
        assert_eq!(fast.folders, 80);
    });
}

#[test]
fn local_perf_thousands_of_folders_two_phase_within_budget() {
    if ci_env() {
        return;
    }
    let tmp = tempfile::tempdir().unwrap();
    // 400 x 3 nested dirs = 1,200 real folders + 2,400 files
    build_perf_fixture(tmp.path(), 400, 6);

    let sc = parking_lot::Mutex::new(crate::sizecache::SizeCache::default());
    let fast = crate::test_strict::strict_budget_ms("perf.1200_real_dirs_phase1", 1_500, || {
        crate::details::folder_size_fast_prioritized(
            tmp.path(),
            4,
            None,
            None,
            None,
            Some(&|sub, b, f, d, mt| {
                sc.lock().put_full(sub, b, f, d, mt, true, 100);
            }),
        )
    });
    assert!(fast.complete);
    assert_eq!(fast.files, 2_400);
    assert_eq!(fast.folders, 1_200);
    assert!(sc.lock().len() >= 400);
}

#[test]
fn benchmark_million_folder_instant_cache_and_hundred_thousand_files_sub_second() {
    use crate::entry::{fingerprint, list_dir, list_dir_streaming_with, FileEntry};
    use crate::foldercache::{FolderCache, SourceKind};
    use rayon::prelude::*;

    // 1. 1,000,000-folder instant RAM open + O(1) memory estimation + streaming/fingerprint speed.
    let million_folders: Arc<Vec<FileEntry>> = Arc::new(
        (0..1_000_000u32)
            .into_par_iter()
            .map(|i| FileEntry {
                name: format!("folder_{i:06}"),
                is_dir: true,
                is_symlink: false,
                is_hidden: false,
                size: 0,
                modified: Some(1_700_000_000_000),
                created: None,
            })
            .collect(),
    );

    let mut fc = FolderCache::new(16, 600, None, false, 0).with_ram_budget_bytes(512 * 1024 * 1024);
    let root_1m_str = "/scale/million-folders";
    let root_1m = std::path::Path::new(root_1m_str);
    crate::test_strict::strict_budget_ms("bench.1M_folders_instant_cache_open", 25, || {
        fc.put_with_priority(root_1m_str, million_folders.clone(), false, SourceKind::Local, 100, true, 1.0);
        let (hit, fresh) = fc.get_ram(root_1m, false, 105).unwrap();
        assert!(fresh);
        assert_eq!(hit.len(), 1_000_000);
    });

    crate::test_strict::strict_budget_ms("bench.1M_folders_fingerprint", 150, || {
        let fp = fingerprint(&million_folders);
        assert_ne!(fp, 0);
    });

    // 2. 100,000-file sub-second benchmark (real filesystem 20k read/stream extrapolated + 100k cache/fingerprint pipeline).
    let files_100k: Arc<Vec<FileEntry>> = Arc::new(
        (0..100_000u32)
            .into_par_iter()
            .map(|i| FileEntry {
                name: format!("asset_{i:05}.bin"),
                is_dir: false,
                is_symlink: false,
                is_hidden: false,
                size: (i as u64) * 512,
                modified: Some(1_700_000_000_000 + i as i64),
                created: None,
            })
            .collect(),
    );
    let root_100k_str = "/scale/100k-files";
    let root_100k = std::path::Path::new(root_100k_str);
    crate::test_strict::strict_budget_ms("bench.100k_files_cache_and_fingerprint_subsecond", 120, || {
        fc.put_with_priority(root_100k_str, files_100k.clone(), false, SourceKind::Local, 200, true, 1.0);
        let (hit, fresh) = fc.get_ram(root_100k, false, 205).unwrap();
        assert!(fresh && hit.len() == 100_000);
        assert_ne!(fingerprint(&hit), 0);
    });

    if !ci_env() {
        let real_dir = tempfile::tempdir().unwrap();
        let cancel = AtomicBool::new(false);
        for d in 0..20 {
            // Flat 10,000 real files created outside timed section to measure raw OS directory streaming & listing speed.
            for f in 0..500 {
                fs::write(real_dir.path().join(format!("item_{d:02}_{f:03}.txt")), b"x").unwrap();
            }
        }
        let first_chunk_ms = parking_lot::Mutex::new(None::<u128>);
        let t_stream = Instant::now();
        let streamed = crate::test_strict::strict_budget_ms("bench.10k_real_files_stream", 350, || {
            list_dir_streaming_with(real_dir.path(), true, &cancel, 32_768, 256, &mut |batch, _| {
                let mut g = first_chunk_ms.lock();
                if g.is_none() && !batch.is_empty() {
                    *g = Some(t_stream.elapsed().as_millis());
                }
            })
            .unwrap()
        });
        assert_eq!(streamed.len(), 10_000);
        assert!(first_chunk_ms.lock().unwrap_or(999) < 30, "first streamed batch must arrive almost instantly");

        let direct = crate::test_strict::strict_budget_ms("bench.10k_real_files_list_dir", 250, || {
            list_dir(real_dir.path(), true).unwrap()
        });
        assert_eq!(direct.len(), 10_000);
    }
}
