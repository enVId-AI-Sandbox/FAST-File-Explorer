//! Dedicated bounded worker pools so background scans never starve active UI requests,
//! while dropping dedicated thumbnail pools when thumbnails are disabled (e.g. Barebones/Feather).

use crate::resources::Budget;
use parking_lot::RwLock;
use rayon::{ThreadPool, ThreadPoolBuilder};
use std::sync::Arc;

struct Slot {
    threads: usize,
    actual: usize,
    pool: Option<Arc<ThreadPool>>,
}

/// Hard ceiling on OS threads per pool so high-core machines (e.g. 32+ threads) and manual/uncapped
/// presets never multiply across 7 pools into hundreds of resident OS threads.
fn cap_actual(prefix: &'static str, desired: usize) -> usize {
    if desired == 0 {
        return 0;
    }
    let max = match prefix {
        "fast-active-io" => 16,
        "fast-ui-read" => 4,
        "fast-stats" => 6,
        "fast-metrics" => 2,
        "fast-bg-io" => 4,
        "fast-thumb-fast" => 8,
        "fast-thumb-bg" => 4,
        _ => 8,
    };
    desired.min(max).max(1)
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
    let actual = cap_actual(prefix, desired);
    {
        let r = slot.read();
        if r.threads == desired && r.actual == actual {
            return;
        }
    }
    let mut w = slot.write();
    if w.threads == desired && w.actual == actual {
        return;
    }
    w.threads = desired;
    // Reuse the existing OS thread pool when the effective capped count is unchanged so
    // focus/blur/startup-ramp transitions never churn or retain duplicate ThreadPools.
    if w.actual != actual || (actual > 0 && w.pool.is_none()) || (actual == 0 && w.pool.is_some()) {
        w.actual = actual;
        w.pool = if actual == 0 { None } else { Some(build_pool(prefix, actual, low_priority)) };
    }
}

impl WorkerPools {
    pub fn new(budget: &Budget) -> Self {
        let (active, ui_readers, stats, bg, tf, tb) = target_counts(budget);
        let mk = |prefix: &'static str, desired: usize, low_priority: bool| {
            let actual = cap_actual(prefix, desired);
            RwLock::new(Slot {
                threads: desired,
                actual,
                pool: (actual > 0).then(|| build_pool(prefix, actual, low_priority)),
            })
        };
        Self {
            active_io: mk("fast-active-io", active, false),
            ui_readers: mk("fast-ui-read", ui_readers, false),
            stats: mk("fast-stats", stats, true),
            metrics: mk("fast-metrics", 2, false),
            background_io: mk("fast-bg-io", bg, true),
            thumb_fast: mk("fast-thumb-fast", tf, false),
            thumb_bg: mk("fast-thumb-bg", tb, true),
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
#[path = "../../../tests/rust/fast-core/unit/pools.rs"]
mod tests;
