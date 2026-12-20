//! Dedicated bounded worker pools so background scans never starve active UI requests,
//! while dropping dedicated thumbnail pools when thumbnails are disabled (e.g. Barebones/Feather).

use crate::resources::Budget;
use parking_lot::RwLock;
use rayon::{ThreadPool, ThreadPoolBuilder};
use std::sync::Arc;

struct Slot {
    threads: usize,
    pool: Option<Arc<ThreadPool>>,
}

/// Separate thread pools for interactive I/O, secondary UI element readers, folder measurement,
/// live telemetry metrics, background indexing/usage/cache flushes, visible viewport thumbnails, and slow thumbnails.
pub struct WorkerPools {
    active_io: RwLock<Slot>,
    ui_readers: RwLock<Slot>,
    stats: RwLock<Slot>,
    metrics: RwLock<Slot>,
    background_io: RwLock<Slot>,
    thumb_fast: RwLock<Slot>,
    thumb_bg: RwLock<Slot>,
}

fn target_counts(budget: &Budget) -> (usize, usize, usize, usize, usize, usize) {
    let active = if budget.background { 1 } else { budget.io_threads.max(1) };
    let ui_readers = if budget.background { 1 } else { (budget.io_threads / 2).clamp(2, 4) };
    let stats = if budget.background { 1 } else { budget.io_threads.clamp(3, 8) };
    let bg = budget.index_threads.max(1);
    let tf = if budget.thumbnails { budget.thumb_threads.max(1) } else { 0 };
    let tb = if budget.thumbnails { budget.slow_thumb_threads.max(1) } else { 0 };
    (active, ui_readers, stats, bg, tf, tb)
}

fn build_pool(prefix: &'static str, threads: usize, low_priority: bool) -> Arc<ThreadPool> {
    let count = threads.max(1);
    let mut builder = ThreadPoolBuilder::new()
        .num_threads(count)
        .thread_name(move |idx| format!("{prefix}-{idx}"));
    if low_priority {
        builder = builder.start_handler(|_| crate::proc::lower_thread_priority());
    }
    let pool = builder.build().unwrap_or_else(|_| {
        let mut fb = ThreadPoolBuilder::new().num_threads(1);
        if low_priority {
            fb = fb.start_handler(|_| crate::proc::lower_thread_priority());
        }
        fb.build().expect("single-thread fallback pool")
    });
    Arc::new(pool)
}

fn update_slot(slot: &RwLock<Slot>, prefix: &'static str, desired: usize, low_priority: bool) {
    if slot.read().threads == desired {
        return;
    }
    let mut w = slot.write();
    if w.threads == desired {
        return;
    }
    w.threads = desired;
    w.pool = if desired == 0 { None } else { Some(build_pool(prefix, desired, low_priority)) };
}

impl WorkerPools {
    pub fn new(budget: &Budget) -> Self {
        let (active, ui_readers, stats, bg, tf, tb) = target_counts(budget);
        Self {
            active_io: RwLock::new(Slot { threads: active, pool: Some(build_pool("fast-active-io", active, false)) }),
            ui_readers: RwLock::new(Slot { threads: ui_readers, pool: Some(build_pool("fast-ui-read", ui_readers, false)) }),
            stats: RwLock::new(Slot { threads: stats, pool: Some(build_pool("fast-stats", stats, true)) }),
            metrics: RwLock::new(Slot { threads: 2, pool: Some(build_pool("fast-metrics", 2, false)) }),
            background_io: RwLock::new(Slot { threads: bg, pool: Some(build_pool("fast-bg-io", bg, true)) }),
            thumb_fast: RwLock::new(Slot { threads: tf, pool: (tf > 0).then(|| build_pool("fast-thumb-fast", tf, false)) }),
            thumb_bg: RwLock::new(Slot { threads: tb, pool: (tb > 0).then(|| build_pool("fast-thumb-bg", tb, true)) }),
        }
    }

    /// Update pool sizes when the resource budget changes. Pools whose size
    /// did not change are left untouched.
    pub fn resize(&self, budget: &Budget) {
        let (active, ui_readers, stats, bg, tf, tb) = target_counts(budget);
        update_slot(&self.active_io, "fast-active-io", active, false);
        update_slot(&self.ui_readers, "fast-ui-read", ui_readers, false);
        update_slot(&self.stats, "fast-stats", stats, true);
        update_slot(&self.background_io, "fast-bg-io", bg, true);
        update_slot(&self.thumb_fast, "fast-thumb-fast", tf, false);
        update_slot(&self.thumb_bg, "fast-thumb-bg", tb, true);
    }

    /// Active folder navigation, interactive selection details, and direct user actions.
    pub fn active_io(&self) -> Arc<ThreadPool> {
        self.active_io.read().pool.as_ref().expect("active_io pool").clone()
    }

    /// Isolated pool for UI-element readers (columns, folder fill, shell context menu, device probes,
    /// folder size enrichment) so refreshing UI elements never blocks folder navigation or file actions.
    pub fn ui_readers(&self) -> Arc<ThreadPool> {
        self.ui_readers.read().pool.as_ref().expect("ui_readers pool").clone()
    }

    pub fn ui_readers_count(&self) -> usize {
        self.ui_readers.read().threads
    }

    /// Isolated pool for interactive folder measurements & multi-selection stats so scans
    /// never starve directory navigation or live performance telemetry.
    pub fn stats(&self) -> Arc<ThreadPool> {
        self.stats.read().pool.as_ref().expect("stats pool").clone()
    }

    /// Always-available telemetry/metrics pool so app resource usage and activity monitors
    /// never wait behind filesystem scans or background I/O.
    pub fn metrics(&self) -> Arc<ThreadPool> {
        self.metrics.read().pool.as_ref().expect("metrics pool").clone()
    }

    /// Background indexing, folder size sweeps, disk usage scans, and cache persistence.
    pub fn background_io(&self) -> Arc<ThreadPool> {
        self.background_io.read().pool.as_ref().expect("background_io pool").clone()
    }

    /// Viewport-visible fast thumbnail decoding (falls back to `active_io` if thumbnails are disabled).
    pub fn thumb_fast(&self) -> Arc<ThreadPool> {
        self.thumb_fast.read().pool.clone().unwrap_or_else(|| self.active_io())
    }

    /// Off-screen prewarm and slow video/remote thumbnail decoding (falls back to `background_io` if thumbnails are disabled).
    pub fn thumb_bg(&self) -> Arc<ThreadPool> {
        self.thumb_bg.read().pool.clone().unwrap_or_else(|| self.background_io())
    }

    pub fn counts(&self) -> (usize, usize, usize, usize) {
        (
            self.active_io.read().threads,
            self.background_io.read().threads,
            self.thumb_fast.read().threads,
            self.thumb_bg.read().threads,
        )
    }

    pub fn all_counts(&self) -> (usize, usize, usize, usize, usize, usize) {
        (
            self.active_io.read().threads,
            self.stats.read().threads,
            self.metrics.read().threads,
            self.background_io.read().threads,
            self.thumb_fast.read().threads,
            self.thumb_bg.read().threads,
        )
    }
}

#[cfg(test)]
mod tests {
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
}
