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
#[path = "../../../tests/rust/fast-core/unit/pools.rs"]
mod tests;
