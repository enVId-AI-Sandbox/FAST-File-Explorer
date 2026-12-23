use super::*;

fn sys(cpus: usize, ram_gb: u64, on_battery: bool, pct: Option<f32>) -> SystemSnapshot {
    SystemSnapshot {
        cpus,
        total_ram_mb: ram_gb * 1024,
        available_ram_mb: ram_gb * 1024 / 2,
        on_battery,
        battery_percent: pct,
    }
}

#[test]
fn desktop_on_mains_gets_full_budget() {
    let b = compute(&Performance::default(), &sys(16, 32, false, None));
    assert_eq!(b.tier, Tier::Full);
    assert_eq!(b.io_threads, 16);
    assert_eq!(b.cache_mb, 256); // capped by the user's maxCacheMb
    assert!(b.background_indexing && b.prefetch);
}

#[test]
fn laptop_on_battery_is_reduced_and_low_battery_is_minimal() {
    let b = compute(&Performance::default(), &sys(8, 16, true, Some(70.0)));
    assert_eq!(b.tier, Tier::Balanced);
    assert!(b.io_threads <= 2);
    assert!(!b.background_indexing);

    let b = compute(&Performance::default(), &sys(8, 16, true, Some(10.0)));
    assert_eq!(b.tier, Tier::Saver);
    assert!(!b.prefetch && !b.background_indexing);
    assert!(b.cache_mb <= 32);

    // The user can opt out of battery throttling.
    let perf = Performance { reduce_on_battery: false, ..Default::default() };
    assert_eq!(compute(&perf, &sys(8, 16, true, Some(10.0))).tier, Tier::Full);
}

#[test]
fn manual_mode_and_user_caps_are_respected() {
    // Explicit reduce_on_battery=false preserves manual caps even at 5% battery;
    // with reduce_on_battery=true (default), battery throttling still protects battery life.
    let perf = Performance {
        priority: "manual".into(),
        max_threads: 3,
        max_cache_mb: 1024,
        reduce_on_battery: false,
        ..Default::default()
    };
    let b = compute(&perf, &sys(2, 4, true, Some(5.0)));
    assert_eq!(b.tier, Tier::Manual);
    assert_eq!(b.io_threads, 3);
    assert_eq!(b.cache_mb, 1024);

    let perf = Performance { max_threads: 2, metadata_caching: false, ..Default::default() };
    let b = compute(&perf, &sys(16, 32, false, None));
    assert_eq!(b.io_threads, 2);
    assert_eq!(b.listing_cache_dirs, 0);
    assert!(!b.prefetch);
}

#[test]
fn cpu_and_memory_shares_cap_threads_and_caches() {
    let manual = |cpu, mem, cache| Performance { priority: "manual".into(), max_cpu_percent: cpu, max_memory_percent: mem, max_cache_mb: cache, ..Default::default() };
    // 25% of 16 CPUs is 4 threads; 10% of 32 GB is about 3.2 GB.
    let b = compute(&manual(25, 10, 100_000), &sys(16, 32, false, None));
    assert_eq!((b.io_threads, b.index_threads), (4, 4));
    assert_eq!(b.cache_mb, 32 * 1024 / 10);
    // The lower of the share and the explicit limit wins.
    assert_eq!(compute(&manual(0, 10, 512), &sys(16, 32, false, None)).cache_mb, 512);
    // Never fewer than one thread, however small the share.
    assert_eq!(compute(&manual(1, 0, 256), &sys(16, 32, false, None)).io_threads, 1);
    // It also holds in automatic mode.
    let auto = Performance { max_cpu_percent: 50, ..Default::default() };
    assert!(compute(&auto, &sys(16, 32, false, None)).io_threads <= 8);
}

#[test]
fn no_caps_means_no_limits() {
    let perf = Performance { priority: "manual".into(), max_threads: 0, max_cache_mb: 0, ..Default::default() };
    let b = compute(&perf, &sys(32, 64, false, None));
    assert_eq!(b.io_threads, 32);
    assert_eq!(b.thumb_threads, 32);
    assert_eq!(b.slow_thumb_threads, 32);
    assert_eq!(b.index_max_entries, 0, "the index has no entry limit");
    assert_eq!(b.prewarm_limit, 0, "prewarm has no item cap");
    assert_eq!(b.folder_fill_limit, 0, "folder fill has no batch cap");
    assert_eq!(b.cache_mb, 32 * 1024);
    assert_eq!(b.intensity, 100);
    assert_eq!(b.progress_ms, 16);
    assert!(b.prewarm_images);
}

#[test]
fn spare_power_needs_cores_memory_and_mains() {
    let full = |sys: &SystemSnapshot| has_spare_power(&compute(&Performance::default(), sys), sys);
    assert!(full(&sys(16, 32, false, None)));
    assert!(!full(&sys(4, 32, false, None)), "too few cores");
    assert!(!full(&sys(16, 4, false, None)), "too little memory");
    assert!(!full(&sys(16, 32, true, Some(90.0))), "on battery");
    assert!(!has_spare_power(&Budget::minimal(), &sys(16, 32, false, None)), "the minimal budget is not spare");
}

#[test]
fn snapshot_reads_something_plausible() {
    let s = snapshot();
    assert!(s.cpus >= 1);
    assert!(s.total_ram_mb > 0);
}

#[test]
fn background_modes() {
    let b = compute(&Performance::default(), &sys(16, 32, false, None));
    assert_eq!(dimmed(&b, "off", Attention::Away), b);
    assert_eq!(dimmed(&b, "aggressive", Attention::Active), b);
    assert_eq!(dimmed(&b, "gentle", Attention::Behind), b, "gentle waits until minimized");
    let g = dimmed(&b, "gentle", Attention::Away);
    assert!(g.background && g.io_threads == b.io_threads / 2 && !g.prefetch && g.thumbnails);
    let a = dimmed(&b, "aggressive", Attention::Behind);
    assert!(a.background && a.io_threads == 1 && a.thumbnails && !a.background_indexing && a.cache_mb <= 32 && a.progress_ms >= 1000);
    assert!(a.index_max_entries <= b.index_max_entries);
    assert_eq!(dimmed(&b, "aggressive", Attention::Away).progress_ms, 2000);
    assert!(!dimmed(&b, "aggressive", Attention::Away).thumbnails, "out of sight: no thumbnails");
}

#[test]
fn barebones_mode_uses_minimum_footprint_even_on_high_spec_machine() {
    let bare = Performance {
        priority: "manual".into(),
        max_threads: 1,
        max_cache_mb: 8,
        max_cpu_percent: 5,
        max_memory_percent: 1,
        background_indexing: false,
        index_drives: false,
        metadata_caching: false,
        predictive_prefetch: false,
        thumbnails: false,
        ..Default::default()
    };
    let b = compute(&bare, &sys(32, 64, false, None));
    assert_eq!(b.io_threads, 1);
    assert_eq!(b.index_threads, 1);
    assert_eq!(b.cache_mb, 8);
    assert_eq!(b.listing_cache_dirs, 0);
    assert_eq!(b.listing_cache_ram_mb, 0);
    assert!(!b.background_indexing);
    assert!(!b.prefetch);
    assert!(!b.thumbnails);
    assert!(b.intensity <= 10);
    assert_eq!(b.folder_fill_limit, 12);
}

#[test]
fn startup_ramp_starts_feathery_and_eases_in_over_time() {
    let perf = Performance { priority: "manual".into(), max_threads: 0, max_cache_mb: 0, ..Default::default() };
    let full = compute(&perf, &sys(32, 64, false, None));
    let t0 = startup_ramp(&full, 0);
    assert!(t0.io_threads <= 2);
    assert!(t0.cache_mb <= 32);
    assert!(!t0.background_indexing);
    assert!(!t0.prefetch);
    assert!(t0.index_max_entries > 0 && t0.index_max_entries <= 100_000);

    let t20 = startup_ramp(&full, 20);
    assert!(t20.cache_mb <= 128);
    assert!(t20.index_max_entries <= 350_000);

    let t65 = startup_ramp(&full, 65);
    assert_eq!(t65, full);
}

#[test]
fn background_throttled_reduces_away_work_unless_full_power_override_is_enabled() {
    let full = compute(&Performance::default(), &sys(16, 32, false, None));
    let away = background_throttled(&full, "gentle", Attention::Away, false);
    assert!(away.background);
    assert_eq!(away.io_threads, 1);
    assert_eq!(away.intensity, 5);
    assert!(!away.thumbnails);
    assert!(!away.background_indexing);
    assert!(!away.prefetch);
    assert!(away.listing_cache_ram_mb <= 1);

    let override_on = background_throttled(&full, "aggressive", Attention::Away, true);
    assert_eq!(override_on, full);
}

#[test]
fn manual_and_dynamic_tiers_throttle_aggressively_on_battery_and_at_30_percent() {
    let manual = Performance {
        priority: "manual".into(),
        max_threads: 16,
        max_cache_mb: 1024,
        background_indexing: true,
        predictive_prefetch: true,
        metadata_caching: true,
        reduce_on_battery: true,
        ..Default::default()
    };
    let plugged = compute(&manual, &sys(16, 32, false, Some(90.0)));
    assert_eq!(plugged.tier, Tier::Manual);
    assert_eq!(plugged.io_threads, 16);
    assert!(plugged.background_indexing);

    let on_bat = compute(&manual, &sys(16, 32, true, Some(60.0)));
    assert_eq!(on_bat.tier, Tier::Balanced);
    assert!(on_bat.io_threads <= 4);
    assert!(!on_bat.background_indexing);
    assert!(!on_bat.prefetch);
    assert!(on_bat.cache_mb <= 128);
    assert!(on_bat.progress_ms >= 250);

    let low_bat = compute(&manual, &sys(16, 32, true, Some(28.0)));
    assert_eq!(low_bat.tier, Tier::Saver);
    assert_eq!(low_bat.io_threads, 1);
    assert!(low_bat.cache_mb <= 32);
    assert!(low_bat.progress_ms >= 500);

    let auto_low = compute(&Performance::default(), &sys(16, 32, true, Some(28.0)));
    assert_eq!(auto_low.tier, Tier::Saver);
    assert_eq!(auto_low.io_threads, 1);
}

#[test]
fn zero_core_zero_ram_degenerate_hardware_clamps_safely_within_budget() {
    let extreme = sys(0, 0, true, Some(0.0));
    let budget = crate::test_strict::strict_no_panic("resources.zero_hw", || {
        compute(&Performance::default(), &extreme)
    });
    assert!(budget.io_threads >= 1);
    assert!(budget.index_threads >= 1);
    assert_eq!(budget.tier, Tier::Saver);

    crate::test_strict::strict_budget_ms("resources.5k_compute", 60, || {
        let perf = Performance::default();
        let hw = sys(16, 32, false, Some(100.0));
        for _ in 0..5_000 {
            let b = compute(&perf, &hw);
            assert!(b.io_threads >= 1);
        }
    });
}
