use super::*;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::time::Duration;

#[test]
fn separate_pools_run_concurrently_without_starving_active_io() {
    let mut b = Budget::minimal();
    b.io_threads = 2;
    b.index_threads = 1;
    let pools = WorkerPools::new(&b);

    let bg_entered = Arc::new(AtomicBool::new(false));
    let bg_release = Arc::new(AtomicBool::new(false));
    let bg_entered2 = bg_entered.clone();
    let bg_release2 = bg_release.clone();

    pools.background_io().spawn(move || {
        bg_entered2.store(true, Ordering::SeqCst);
        while !bg_release2.load(Ordering::SeqCst) {
            std::thread::sleep(Duration::from_millis(5));
        }
    });

    while !bg_entered.load(Ordering::SeqCst) {
        std::thread::sleep(Duration::from_millis(2));
    }

    // Active I/O must finish immediately even while background_io's sole thread is busy.
    let active_ran = AtomicUsize::new(0);
    pools.active_io().install(|| {
        active_ran.fetch_add(1, Ordering::SeqCst);
    });
    assert_eq!(active_ran.load(Ordering::SeqCst), 1);

    bg_release.store(true, Ordering::SeqCst);
}

#[test]
fn metrics_pool_stays_responsive_when_stats_and_io_pools_are_saturated() {
    let mut b = Budget::minimal();
    b.io_threads = 2;
    b.index_threads = 1;
    let pools = WorkerPools::new(&b);
    let (_, stats_n, metrics_n, _, _, _) = pools.all_counts();
    assert!(stats_n >= 1);
    assert_eq!(metrics_n, 2);

    let release = Arc::new(AtomicBool::new(false));
    let entered = Arc::new(AtomicUsize::new(0));
    // Saturate both active_io (2 threads) and stats (2 threads).
    for _ in 0..4 {
        let r = release.clone();
        let e = entered.clone();
        pools.stats().spawn(move || {
            e.fetch_add(1, Ordering::SeqCst);
            while !r.load(Ordering::SeqCst) {
                std::thread::sleep(Duration::from_millis(2));
            }
        });
    }
    for _ in 0..2 {
        let r = release.clone();
        let e = entered.clone();
        pools.active_io().spawn(move || {
            e.fetch_add(1, Ordering::SeqCst);
            while !r.load(Ordering::SeqCst) {
                std::thread::sleep(Duration::from_millis(2));
            }
        });
    }
    while entered.load(Ordering::SeqCst) < 4 {
        std::thread::sleep(Duration::from_millis(2));
    }

    let metrics_ran = AtomicUsize::new(0);
    pools.metrics().install(|| {
        metrics_ran.fetch_add(1, Ordering::SeqCst);
    });
    assert_eq!(metrics_ran.load(Ordering::SeqCst), 1);

    release.store(true, Ordering::SeqCst);
}

#[test]
fn resize_updates_thread_counts_and_drops_thumb_pools_when_disabled() {
    let mut b = Budget::minimal();
    b.io_threads = 2;
    b.index_threads = 1;
    b.thumb_threads = 2;
    b.slow_thumb_threads = 1;
    let pools = WorkerPools::new(&b);
    assert_eq!(pools.counts(), (2, 1, 2, 1));

    b.io_threads = 6;
    b.index_threads = 4;
    b.thumb_threads = 4;
    b.slow_thumb_threads = 2;
    pools.resize(&b);
    assert_eq!(pools.counts(), (6, 4, 4, 2));

    // Disabling thumbnails (Barebones / Feather) drops dedicated thumbnail OS thread pools cleanly.
    b.thumbnails = false;
    b.background = true;
    pools.resize(&b);
    assert_eq!(pools.counts(), (1, 4, 0, 0));
}

#[test]
fn concurrent_resize_and_dispatch_under_contention_never_panics() {
    let mut b = Budget::minimal();
    b.io_threads = 2;
    let pools = Arc::new(WorkerPools::new(&b));
    let completed = Arc::new(AtomicUsize::new(0));
    let done_ctr = completed.clone();
    let pools_ref = pools.clone();

    crate::test_strict::strict_concurrent("worker_pools.resize_dispatch", 6, move |tid| {
        let mut local_b = Budget::minimal();
        local_b.io_threads = (tid % 4) + 1;
        local_b.thumbnails = tid % 2 == 0;
        pools_ref.resize(&local_b);
        let counter = done_ctr.clone();
        pools_ref.metrics().install(move || {
            counter.fetch_add(1, Ordering::Relaxed);
        });
        let counter2 = done_ctr.clone();
        pools_ref.stats().install(move || {
            counter2.fetch_add(1, Ordering::Relaxed);
        });
    });
    assert_eq!(completed.load(Ordering::Relaxed), 12);
}

#[test]
fn saturated_ui_readers_never_blocks_active_navigation_io() {
    let mut b = Budget::minimal();
    b.io_threads = 2;
    let pools = WorkerPools::new(&b);
    let ui_n = pools.ui_readers_count();
    assert!(ui_n >= 2);

    let release = Arc::new(AtomicBool::new(false));
    let entered = Arc::new(AtomicUsize::new(0));
    for _ in 0..ui_n {
        let r = release.clone();
        let e = entered.clone();
        pools.ui_readers().spawn(move || {
            e.fetch_add(1, Ordering::SeqCst);
            while !r.load(Ordering::SeqCst) {
                std::thread::sleep(Duration::from_millis(2));
            }
        });
    }
    while entered.load(Ordering::SeqCst) < ui_n {
        std::thread::sleep(Duration::from_millis(2));
    }

    let nav_ran = AtomicUsize::new(0);
    let t0 = std::time::Instant::now();
    pools.active_io().install(|| {
        nav_ran.fetch_add(1, Ordering::SeqCst);
    });
    assert_eq!(nav_ran.load(Ordering::SeqCst), 1);
    assert!(t0.elapsed() < Duration::from_millis(50));

    release.store(true, Ordering::SeqCst);
}

#[test]
fn background_pools_run_at_lower_os_priority_than_active_ui() {
    let mut b = Budget::minimal();
    b.io_threads = 2;
    b.index_threads = 1;
    b.thumbnails = true;
    b.thumb_threads = 1;
    b.slow_thumb_threads = 1;
    let pools = WorkerPools::new(&b);

    #[cfg(windows)]
    let current_prio = || unsafe {
        use windows_sys::Win32::System::Threading::{GetCurrentThread, GetThreadPriority};
        GetThreadPriority(GetCurrentThread())
    };

    #[cfg(windows)]
    {
        use windows_sys::Win32::System::Threading::{THREAD_PRIORITY_BELOW_NORMAL, THREAD_PRIORITY_NORMAL};
        let bg = pools.background_io().install(current_prio);
        let st = pools.stats().install(current_prio);
        let tb = pools.thumb_bg().install(current_prio);
        let ac = pools.active_io().install(current_prio);
        let ui = pools.ui_readers().install(current_prio);
        let mt = pools.metrics().install(current_prio);
        let tf = pools.thumb_fast().install(current_prio);
        assert_eq!(bg, THREAD_PRIORITY_BELOW_NORMAL);
        assert_eq!(st, THREAD_PRIORITY_BELOW_NORMAL);
        assert_eq!(tb, THREAD_PRIORITY_BELOW_NORMAL);
        assert_eq!(ac, THREAD_PRIORITY_NORMAL);
        assert_eq!(ui, THREAD_PRIORITY_NORMAL);
        assert_eq!(mt, THREAD_PRIORITY_NORMAL);
        assert_eq!(tf, THREAD_PRIORITY_NORMAL);
    }

    #[cfg(not(windows))]
    {
        assert_eq!(pools.background_io().install(|| 1), 1);
        assert_eq!(pools.stats().install(|| 2), 2);
        assert_eq!(pools.thumb_bg().install(|| 3), 3);
    }
}

#[test]
fn caps_actual_os_threads_and_reuses_pool_when_effective_size_is_unchanged() {
    let mut b = Budget::minimal();
    b.io_threads = 32;
    b.index_threads = 32;
    b.thumb_threads = 32;
    b.slow_thumb_threads = 32;
    b.thumbnails = true;
    let pools = WorkerPools::new(&b);
    assert_eq!(pools.counts(), (32, 32, 32, 32));
    assert_eq!(pools.active_io().current_num_threads(), 16);
    assert_eq!(pools.background_io().current_num_threads(), 4);
    assert_eq!(pools.thumb_fast().current_num_threads(), 8);
    assert_eq!(pools.thumb_bg().current_num_threads(), 4);

    let active_before = pools.active_io();
    let bg_before = pools.background_io();
    let tf_before = pools.thumb_fast();
    let tb_before = pools.thumb_bg();

    // Shrinking logical budget from 32 -> 24 stays at the same capped OS counts: no pool churn.
    b.io_threads = 24;
    b.index_threads = 16;
    b.thumb_threads = 16;
    b.slow_thumb_threads = 12;
    pools.resize(&b);
    assert_eq!(pools.counts(), (24, 16, 16, 12));
    assert!(Arc::ptr_eq(&active_before, &pools.active_io()));
    assert!(Arc::ptr_eq(&bg_before, &pools.background_io()));
    assert!(Arc::ptr_eq(&tf_before, &pools.thumb_fast()));
    assert!(Arc::ptr_eq(&tb_before, &pools.thumb_bg()));
}
