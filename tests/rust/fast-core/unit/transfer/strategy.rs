use super::*;

fn budget() -> Budget {
    Budget { io_threads: 16, ..Budget::minimal() }
}
fn profile(files: u64, total: u64, large: u64, large_count: u64) -> JobProfile {
    JobProfile {
        file_count: files, total_bytes: total, large_bytes: large, large_count,
        same_volume: false, is_move: false, src: Media::Ssd, dst: Media::Ssd,
    }
}
const GB: u64 = 1 << 30;

#[test]
fn picks_by_job_shape() {
    let t = DEFAULT_LARGE_THRESHOLD;
    let one_big = choose(&profile(2, 20 * GB, 20 * GB, 2), &budget(), t, 0);
    assert_eq!(one_big.strategy, Strategy::LargeSequential);
    assert_eq!(one_big.large_workers, 2);

    let many_small = choose(&profile(50_000, GB, 0, 0), &budget(), t, 0);
    assert_eq!(many_small.strategy, Strategy::SmallParallel);
    assert!(many_small.small_workers >= 8);

    let mixed = choose(&profile(5_000, 30 * GB, 20 * GB, 20), &budget(), t, 0);
    assert_eq!(mixed.strategy, Strategy::Mixed);
    assert!(mixed.small_workers > mixed.large_workers);
}

#[test]
fn respects_devices_and_limits() {
    let t = DEFAULT_LARGE_THRESHOLD;
    let mut p = profile(50_000, GB, 0, 0);
    p.dst = Media::Hdd;
    assert_eq!(choose(&p, &budget(), t, 0).small_workers, 2);

    p.dst = Media::Network;
    let net = choose(&p, &budget(), t, 0);
    assert_eq!(net.small_workers, 24);
    assert_eq!(net.buffer_bytes, 4 << 20);
    assert_eq!(DEFAULT_LARGE_THRESHOLD, 8 * 1024 * 1024);

    p.dst = Media::Ssd;
    assert_eq!(choose(&p, &budget(), t, 1).small_workers, 2);

    p.same_volume = true;
    assert!(choose(&p, &budget(), t, 0).try_clone);
    p.is_move = true;
    assert_eq!(choose(&p, &budget(), t, 0).strategy, Strategy::Rename);
}

#[test]
fn zero_byte_and_extreme_parallelism_bounds_remain_valid() {
    let b_min = Budget::minimal();
    let p_empty = profile(0, 0, 0, 0);
    let plan_empty = choose(&p_empty, &b_min, DEFAULT_LARGE_THRESHOLD, 0);
    assert_eq!(plan_empty.strategy, Strategy::LargeSequential);
    assert_eq!(plan_empty.small_workers, 1);
    assert_eq!(plan_empty.large_workers, 1);

    let p_zero_files = profile(10_000, 0, 0, 0);
    let plan_zero = choose(&p_zero_files, &budget(), DEFAULT_LARGE_THRESHOLD, 128);
    assert_eq!(plan_zero.strategy, Strategy::SmallParallel);
    assert!(plan_zero.small_workers >= 1);
    assert!(plan_zero.buffer_bytes > 0);
}

#[test]
fn strategy_choose_latency_budget_for_50k_plans() {
    let b = budget();
    let net_mixed = JobProfile {
        file_count: 10_000,
        total_bytes: 2 * GB,
        large_bytes: GB,
        large_count: 10,
        same_volume: false,
        is_move: false,
        src: Media::Ssd,
        dst: Media::Network,
    };
    crate::test_strict::strict_budget_ms("strategy.choose_50k", 50, || {
        for i in 0..50_000u64 {
            let mut p = net_mixed.clone();
            p.file_count = 1 + (i % 10_000);
            let pl = choose(&p, &b, DEFAULT_LARGE_THRESHOLD, (i % 8) as usize);
            assert!(pl.small_workers >= 1 && pl.large_workers >= 1);
        }
    });
}
