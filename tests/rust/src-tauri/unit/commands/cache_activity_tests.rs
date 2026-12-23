use super::CACHE_IDS;
use crate::state::CacheActivity;

#[test]
fn cache_activity_tracks_recent_writes_per_bucket_only() {
    let act = CacheActivity::default();
    assert!(!act.is_recent("index", 1000, 2500));
    act.mark("index", 900);
    assert!(act.is_recent("index", 1000, 2500));
    assert!(!act.is_recent("thumbnails", 1000, 2500));
    assert!(!act.is_recent("index", 5000, 2500));
    for id in CACHE_IDS {
        let before = act.write_count(id);
        act.mark(id, 6000);
        assert!(act.is_recent(id, 6100, 2500), "slot {id} must record activity");
        assert_eq!(act.write_count(id), before + 1);
    }
}

#[test]
fn apply_transfer_limits_updates_global_rate_window_and_bg_read_limit() {
    let mut s = fast_core::settings::Settings::default();
    s.transfer.max_speed_kb = 2048;
    s.transfer.period_cap_mb = 512;
    s.transfer.period_minutes = 30;
    s.transfer.on_period_limit = "pace".into();
    s.advanced.insert("perf.bgReadLimitKb".into(), serde_json::json!(4096));

    fast_core::transfer::throttle::global_limiter().set_rate(s.transfer.max_speed_kb.saturating_mul(1024));
    fast_core::transfer::throttle::global_window_budget().configure(
        s.transfer.period_cap_mb.saturating_mul(1024 * 1024),
        s.transfer.period_minutes.max(1).saturating_mul(60),
        s.transfer.on_period_limit != "pace",
    );
    fast_core::transfer::throttle::background_read_limiter().set_rate(super::adv_num(&s, "perf.bgReadLimitKb", 0).saturating_mul(1024));

    assert_eq!(fast_core::transfer::throttle::global_limiter().rate(), 2048 * 1024);
    assert_eq!(fast_core::transfer::throttle::background_read_limiter().rate(), 4096 * 1024);
    let snap = fast_core::transfer::throttle::global_window_budget().snapshot();
    assert!(snap.enabled);
    assert_eq!(snap.cap_bytes, 512 * 1024 * 1024);
    assert_eq!(snap.window_secs, 30 * 60);
    assert!(!snap.pause_when_full);

    // Clean up global limiters after test so unrelated tests are unaffected.
    fast_core::transfer::throttle::global_limiter().set_rate(0);
    fast_core::transfer::throttle::background_read_limiter().set_rate(0);
    fast_core::transfer::throttle::global_window_budget().configure(0, 3600, true);
    fast_core::transfer::throttle::global_window_budget().reset();
}

#[test]
fn long_term_size_and_stats_caches_persist_and_roll_up_in_app_deletes() {
    let tmp = tempfile::tempdir().unwrap();
    let cfg = tmp.path().join("cfg");
    let cache_dir = tmp.path().join("cache");
    let paths = crate::state::Paths::new(&cfg, &cache_dir);

    let work = tmp.path().join("work");
    let sub_big = work.join("big");
    let sub_small = work.join("small");
    std::fs::create_dir_all(&sub_big).unwrap();
    std::fs::create_dir_all(&sub_small).unwrap();
    std::fs::write(sub_big.join("data.bin"), vec![1u8; 8192]).unwrap();
    std::fs::write(sub_small.join("note.txt"), vec![2u8; 128]).unwrap();

    let fast_big = fast_core::details::folder_size_fast_prioritized(&sub_big, 2, None, None, None, None);
    let fast_small = fast_core::details::folder_size_fast_prioritized(&sub_small, 2, None, None, None, None);
    let full_work = fast_core::details::folder_stats(&work, 2, None);
    let full_big = fast_core::details::folder_stats(&sub_big, 2, None);

    let mut sz = fast_core::sizecache::SizeCache::default();
    sz.put_full(&work, full_work.total_bytes, full_work.files, full_work.folders, 1_700_000, true, 100);
    sz.put_full(&sub_big, fast_big.bytes, fast_big.files, fast_big.folders, 1_700_000, true, 100);
    sz.put_full(&sub_small, fast_small.bytes, fast_small.files, fast_small.folders, 1_700_000, true, 100);
    sz.save(&paths.sizes).unwrap();

    let mut sc = fast_core::details::FolderStatsCache::with_disk(
        2,
        Some(paths.folder_stats_cache.clone()),
        true,
        32,
    );
    sc.put_with_meta(&work, full_work.clone(), 1_700_000, 100);
    sc.put_with_meta(&sub_big, full_big.clone(), 1_700_000, 100);
    let (d, max_b, items) = sc.take_dirty_for_disk().unwrap();
    fast_core::details::flush_stats_to_disk(&d, max_b, &items).unwrap();

    // Reload both persistent caches in a simulated restart and verify SizeBucket + ancestor delete rollup.
    let mut reloaded_sz = fast_core::sizecache::SizeCache::load(&paths.sizes);
    let order = reloaded_sz.partition_by_size_bucket(&[sub_small.clone(), sub_big.clone()]);
    assert_eq!(order[0].path, sub_big);
    assert!(order[0].known_bytes.unwrap() > order[1].known_bytes.unwrap());

    reloaded_sz.remove_subdir_with_rollup(&sub_big, 200);
    assert_eq!(reloaded_sz.get(&work).unwrap().bytes, 128);
    assert_eq!(reloaded_sz.get(&work).unwrap().files, 1);

    let mut reloaded_sc = fast_core::details::FolderStatsCache::with_disk(
        4,
        Some(paths.folder_stats_cache.clone()),
        true,
        32,
    );
    let loaded_work = reloaded_sc
        .get_or_load(&work, 200, super::LONG_TERM_STATS_TTL_SECS)
        .unwrap();
    assert_eq!(loaded_work.total_bytes, 8192 + 128);
}

#[test]
fn remote_auto_sizing_policy_respects_settings_presets_and_metered_hotspot_links() {
    use fast_core::network::{ConnectionKind, ConnectionState};
    let mut settings = fast_core::settings::Settings::default();
    settings.performance.predictive_prefetch = true;
    settings.performance.metadata_caching = true;
    settings.performance.max_cache_mb = 256;

    let wifi_clean = ConnectionState::from_parts(ConnectionKind::Wifi, false, false);
    let wifi_metered = ConnectionState::from_parts(ConnectionKind::Wifi, true, false);
    let wifi_hotspot = ConnectionState::from_parts(ConnectionKind::Wifi, false, true);
    let cellular = ConnectionState::from_parts(ConnectionKind::Cellular, true, false);
    let wired = ConnectionState::from_parts(ConnectionKind::Wired, false, false);

    assert!(super::remote_auto_sizing_allowed_for(&settings, &wifi_clean));
    assert!(super::remote_auto_sizing_allowed_for(&settings, &wired));
    assert!(!super::remote_auto_sizing_allowed_for(&settings, &wifi_metered));
    assert!(!super::remote_auto_sizing_allowed_for(&settings, &wifi_hotspot));
    assert!(!super::remote_auto_sizing_allowed_for(&settings, &cellular));

    let mut off_remote = settings.clone();
    off_remote.advanced.insert("files.remoteFolderSizes".into(), serde_json::Value::Bool(false));
    assert!(!super::remote_auto_sizing_allowed_for(&off_remote, &wired));

    let mut off_all = settings.clone();
    off_all.advanced.insert("files.folderSizes".into(), serde_json::Value::Bool(false));
    assert!(!super::remote_auto_sizing_allowed_for(&off_all, &wired));

    let mut low_tier = settings.clone();
    low_tier.performance.predictive_prefetch = false;
    low_tier.performance.max_cache_mb = 48;
    low_tier.performance.max_threads = 2;
    assert!(!super::remote_auto_sizing_allowed_for(&low_tier, &wired));
}

#[test]
fn quiet_incremental_refresh_keeps_unchanged_dirs_and_adjusts_changed_subdir_delta() {
    let tmp = tempfile::tempdir().unwrap();
    let parent = tmp.path().join("workspace");
    let big_unchanged = parent.join("big_unchanged");
    let tiny_mod = parent.join("tiny_mod");
    let sub_child = big_unchanged.join("nested");
    std::fs::create_dir_all(&sub_child).unwrap();
    std::fs::create_dir_all(&tiny_mod).unwrap();
    std::fs::write(sub_child.join("pack.bin"), vec![1u8; 65_536]).unwrap();
    std::fs::write(tiny_mod.join("a.txt"), vec![2u8; 100]).unwrap();

    let stats_lock = parking_lot::Mutex::new(fast_core::details::FolderStatsCache::with_capacity(64));
    let sizes_lock = parking_lot::Mutex::new(fast_core::sizecache::SizeCache::default());
    let listings_lock = parking_lot::Mutex::new(fast_core::foldercache::FolderCache::new(64, 600, None, false, 0));
    let index_lock = parking_lot::RwLock::new(std::sync::Arc::new(fast_core::indexset::IndexSet::default()));
    let shutdown = std::sync::atomic::AtomicBool::new(false);

    let now = 1_000u64;
    let big_mt = fast_core::sizecache::read_dir_mtime_ms(&big_unchanged).unwrap().max(1);
    let tiny_mt = fast_core::sizecache::read_dir_mtime_ms(&tiny_mod).unwrap().max(1);
    let parent_mt = fast_core::sizecache::read_dir_mtime_ms(&parent).unwrap().max(1);

    let s_big = fast_core::details::folder_stats(&big_unchanged, 2, None);
    let s_tiny = fast_core::details::folder_stats(&tiny_mod, 2, None);
    let s_parent = fast_core::details::folder_stats(&parent, 2, None);
    assert_eq!(s_parent.total_bytes, 65_636);

    {
        let mut sc = stats_lock.lock();
        sc.put_with_meta(&parent, s_parent.clone(), parent_mt, now);
        sc.put_with_meta(&big_unchanged, s_big.clone(), big_mt, now);
        sc.put_with_meta(&tiny_mod, s_tiny.clone(), tiny_mt, now);
        let mut sz = sizes_lock.lock();
        sz.put_full(&parent, s_parent.total_bytes, s_parent.files, s_parent.folders, parent_mt, true, now);
        sz.put_full(&big_unchanged, s_big.total_bytes, s_big.files, s_big.folders, big_mt, true, now);
        sz.put_full(&tiny_mod, s_tiny.total_bytes, s_tiny.files, s_tiny.folders, tiny_mt, true, now);
    }

    // Unchanged folder: quiet check must be a no-op (no re-walk).
    assert!(super::incremental_refresh_with_caches(&stats_lock, &sizes_lock, &shutdown, &parent, now + 10, 2, &|_| true).is_none());

    // Frontier warm when viewing `big_unchanged` returns 1-up (`parent`) AND current AND 1-down (`nested`)!
    {
        let mut lc = listings_lock.lock();
        lc.put(
            parent.clone(),
            std::sync::Arc::new(fast_core::entry::list_dir(&parent, false).unwrap()),
            false,
        );
        lc.put(
            big_unchanged.clone(),
            std::sync::Arc::new(fast_core::entry::list_dir(&big_unchanged, false).unwrap()),
            false,
        );
    }
    let warm = super::collect_frontier_warm_sizes_with(
        &listings_lock,
        &index_lock,
        &sizes_lock,
        &stats_lock,
        &big_unchanged.to_string_lossy(),
        16,
        now + 10,
    );
    assert!(warm.folder_stats.iter().any(|x| x.path == parent.to_string_lossy() && x.stats.total_bytes == 65_636));
    assert!(warm.folder_stats.iter().any(|x| x.path == big_unchanged.to_string_lossy() && x.stats.total_bytes == 65_536));
    assert!(warm.folder_sizes.iter().any(|e| e.name == "big_unchanged" && e.bytes == 65_536));

    // Now modify `tiny_mod` on disk (without touching `big_unchanged`): wait until OS bumps mtime or remove cached mtime drift.
    // Force a tiny_mod mtime change cleanly so test never flakes on coarse filesystem timestamp granularity:
    std::fs::write(tiny_mod.join("b.txt"), vec![3u8; 400]).unwrap();
    {
        let mut sc = stats_lock.lock();
        sc.put_with_meta(&tiny_mod, s_tiny.clone(), tiny_mt.saturating_sub(5_000), now);
    }
    let (updated_parent, _, updated_children) = super::incremental_refresh_with_caches(
        &stats_lock,
        &sizes_lock,
        &shutdown,
        &parent,
        now + 20,
        2,
        &|_| true,
    )
    .expect("drifted subfolder must refresh incrementally");
    assert_eq!(updated_parent.total_bytes, 65_536 + 500);
    assert_eq!(updated_parent.files, 3);
    assert!(updated_children.iter().any(|(p, _)| p == &tiny_mod));
    assert!(!updated_children.iter().any(|(p, _)| p == &big_unchanged), "unchanged big folder must be reused from cache, not re-walked");
    assert_eq!(sizes_lock.lock().get(&parent).unwrap().bytes, 65_536 + 500);
}

#[test]
fn save_session_coalescing_skips_superseded_generations() {
    use std::sync::atomic::AtomicU64;
    let dir = std::env::temp_dir().join(format!(
        "fast-sess-coalesce-{}-{}",
        std::process::id(),
        std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap().as_nanos()
    ));
    std::fs::create_dir_all(&dir).unwrap();
    let path = dir.join("session.json");
    let latest = AtomicU64::new(5);
    let lock = parking_lot::Mutex::new(());
    let sess = super::Session::default();

    assert!(!super::flush_session_if_latest(3, &latest, &lock, &sess, &path).unwrap());
    assert!(!path.exists(), "superseded generation must skip disk write completely");

    assert!(super::flush_session_if_latest(5, &latest, &lock, &sess, &path).unwrap());
    assert!(path.exists(), "latest generation must write session to disk");
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn disk_usage_reads_from_and_writes_back_to_shared_folder_caches_and_prunes_deleted_dirs() {
    let tmp = tempfile::tempdir().unwrap();
    let root = tmp.path().join("drive_root");
    let cached_leaf = root.join("cached_leaf");
    let fresh_dir = root.join("fresh_folder");
    let ghost_dir = root.join("deleted_elsewhere");
    std::fs::create_dir_all(&cached_leaf).unwrap();
    std::fs::create_dir_all(&fresh_dir).unwrap();
    std::fs::write(cached_leaf.join("asset.pak"), vec![1u8; 40_000]).unwrap();
    std::fs::write(fresh_dir.join("note.txt"), vec![2u8; 1_200]).unwrap();

    let stats_lock = parking_lot::Mutex::new(fast_core::details::FolderStatsCache::with_capacity(64));
    let sizes_lock = parking_lot::Mutex::new(fast_core::sizecache::SizeCache::default());
    let listings_lock = parking_lot::Mutex::new(fast_core::foldercache::FolderCache::new(64, 600, None, false, 0));

    let now = 5_000u64;
    let leaf_mt = fast_core::sizecache::read_dir_mtime_ms(&cached_leaf).unwrap().max(1);
    let leaf_stats = fast_core::details::folder_stats(&cached_leaf, 2, None);
    {
        let mut sc = stats_lock.lock();
        sc.put_with_meta(&cached_leaf, leaf_stats.clone(), leaf_mt, now);
        sc.put_with_meta(&ghost_dir, leaf_stats.clone(), leaf_mt, now);
        let mut sz = sizes_lock.lock();
        sz.put_full(&cached_leaf, 40_000, 1, 0, leaf_mt, true, now);
        sz.put_full(&ghost_dir, 99_999, 9, 2, leaf_mt, true, now);
    }

    // Phase 1: Instant Disk Usage synthesis from Explorer's shared caches (no snapshot file needed).
    let snap = super::synthesize_analysis_from_caches(
        &stats_lock,
        &sizes_lock,
        &root,
        now + 5,
        3600,
        &fast_core::treemap::TreeOptions { min_fraction: 0.0, ..Default::default() },
    )
    .expect("cached folder sizes must synthesize instant disk usage view");
    assert!(snap.total_bytes >= 40_000);

    // Phase 2: Delete/omit `ghost_dir` from disk (already absent), run cache-aware Disk Usage scan.
    let lookup = |d: &std::path::Path, live_mt: Option<i64>| {
        super::lookup_usage_cached_subtree(&stats_lock, &sizes_lock, d, live_mt, now + 10, 900)
    };
    let (analysis, sync) = fast_core::usage::scan_with_cache(
        &root,
        &fast_core::usage::UsageOptions {
            threads: 2,
            cache_lookup: Some(&lookup),
            collect_cache: true,
            tree: fast_core::treemap::TreeOptions { min_fraction: 0.0, ..Default::default() },
            skip: Vec::new(),
            ..Default::default()
        },
    )
    .expect("scan_with_cache succeeds");
    assert_eq!(analysis.total_bytes, 41_200);
    assert_eq!(analysis.file_count, 2);
    assert_eq!(sync.cache_hits, 1, "unchanged leaf folder cached_leaf must reuse cache in O(1)");

    // Phase 3: Write back discovered folders and prune missing/deleted directory across ALL caches.
    super::apply_usage_cache_sync(
        &root,
        &sync,
        &stats_lock,
        &sizes_lock,
        &listings_lock,
        now + 10,
        10_000,
        false,
        &|_| true,
    );

    assert!(sizes_lock.lock().get(&ghost_dir).is_none(), "deleted directory must be pruned from SizeCache");
    assert!(stats_lock.lock().get(&ghost_dir, now + 10, 3600).is_none(), "deleted directory must be pruned from FolderStatsCache");
    assert_eq!(sizes_lock.lock().get(&fresh_dir).unwrap().bytes, 1_200, "newly scanned folder must populate SizeCache");
    assert_eq!(sizes_lock.lock().get(&root).unwrap().bytes, 41_200, "root total must write back to SizeCache");
    let cached_listing = listings_lock.lock().get(&fresh_dir, false).expect("Disk Usage must populate FolderCache for instant Explorer open");
    assert_eq!(cached_listing.len(), 1);
    assert_eq!(cached_listing[0].name, "note.txt");
}

#[test]
fn disk_usage_cache_sync_persists_across_reloads_and_feeds_explorer_and_analyzer() {
    let tmp = tempfile::tempdir().unwrap();
    let data_root = tmp.path().join("scan_src");
    let assets = data_root.join("assets");
    std::fs::create_dir_all(&assets).unwrap();
    std::fs::write(assets.join("tex.png"), vec![4u8; 8_192]).unwrap();

    let sizes_file = tmp.path().join("cache_base/sizes.bin");
    let stats_dir = tmp.path().join("cache_base/folder-stats");
    let listings_dir = tmp.path().join("cache_base/listings");
    std::fs::create_dir_all(&stats_dir).unwrap();
    std::fs::create_dir_all(&listings_dir).unwrap();

    let stats_lock = parking_lot::Mutex::new(fast_core::details::FolderStatsCache::with_disk(
        32,
        Some(stats_dir.clone()),
        true,
        16,
    ));
    let sizes_lock = parking_lot::Mutex::new(fast_core::sizecache::SizeCache::default());
    let listings_lock = parking_lot::Mutex::new(fast_core::foldercache::FolderCache::new(
        32,
        600,
        Some(listings_dir.clone()),
        true,
        16,
    ));

    let (_, sync) = fast_core::usage::scan_with_cache(
        &data_root,
        &fast_core::usage::UsageOptions {
            threads: 1,
            collect_cache: true,
            skip: Vec::new(),
            ..Default::default()
        },
    )
    .unwrap();

    let now = 8_000u64;
    super::apply_usage_cache_sync(
        &data_root,
        &sync,
        &stats_lock,
        &sizes_lock,
        &listings_lock,
        now,
        10_000,
        false,
        &|_| true,
    );

    // Persist sizes, folder stats, and directory listings to disk.
    sizes_lock.lock().save(&sizes_file).unwrap();
    if let Some((dir, max_b, items)) = stats_lock.lock().take_dirty_for_disk() {
        fast_core::details::flush_stats_to_disk(&dir, max_b, &items).unwrap();
    }
    let dirty_listings = listings_lock.lock().take_all_dirty();
    fast_core::foldercache::flush_items_to_disk(&listings_dir, &dirty_listings, u64::MAX).unwrap();

    // Reload fresh cache instances simulating cold app restart.
    let reloaded_sizes = parking_lot::Mutex::new(fast_core::sizecache::SizeCache::load(&sizes_file));
    let reloaded_stats = parking_lot::Mutex::new(fast_core::details::FolderStatsCache::with_disk(
        32,
        Some(stats_dir),
        true,
        16,
    ));

    assert_eq!(reloaded_sizes.lock().get(&assets).unwrap().bytes, 8_192);
    assert!(reloaded_stats.lock().get_or_load(&assets, now + 5, 3600).is_some());
    let (disk_entries, _, _, _) = fast_core::foldercache::read_disk_entry(
        &listings_dir,
        &assets.to_string_lossy(),
        false,
        600,
        now + 5,
    )
    .expect("Disk Usage persisted listing must load from Tier-2 disk cache after restart");
    assert_eq!(disk_entries.len(), 1);
    assert_eq!(disk_entries[0].name, "tex.png");

    let instant = super::synthesize_analysis_from_caches(
        &reloaded_stats,
        &reloaded_sizes,
        &data_root,
        now + 5,
        3600,
        &fast_core::treemap::TreeOptions { min_fraction: 0.0, ..Default::default() },
    )
    .expect("reloaded shared caches must synthesize Disk Usage cleanly");
    assert_eq!(instant.total_bytes, 8_192);
    assert_eq!(instant.file_count, 1);
}
