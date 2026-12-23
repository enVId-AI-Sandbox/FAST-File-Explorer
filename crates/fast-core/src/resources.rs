//! Resource governor: turns "what machine is this and what state is it in"
//! into concrete limits for threads, caches and background work.
//!
//! In dynamic mode a desktop on mains power gets everything, a laptop on
//! battery gets less, and a phone or a nearly flat battery gets the minimum.
//! In manual mode the user's numbers are used as given.

use crate::settings::Performance;
use serde::Serialize;

#[derive(Serialize, Clone, Debug, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct SystemSnapshot {
    pub cpus: usize,
    pub total_ram_mb: u64,
    pub available_ram_mb: u64,
    pub on_battery: bool,
    pub battery_percent: Option<f32>,
}

#[derive(Serialize, Clone, Copy, Debug, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub enum Tier {
    Full,
    Balanced,
    Saver,
    Manual,
}

#[derive(Serialize, Clone, Debug, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct Budget {
    pub tier: Tier,
    pub io_threads: usize,
    pub index_threads: usize,
    pub thumb_threads: usize,
    pub slow_thumb_threads: usize,
    pub cache_mb: usize,
    /// Cap on indexed entries, derived from the cache budget.
    pub index_max_entries: usize,
    /// Number of directory listings kept in memory.
    pub listing_cache_dirs: usize,
    /// Soft+hard RAM ceiling in MB for cached folder listings in memory.
    pub listing_cache_ram_mb: usize,
    pub background_indexing: bool,
    pub prefetch: bool,
    pub thumbnails: bool,
    /// How often a running transfer reports progress, in milliseconds. Slower
    /// on weak machines and laptops, where redrawing costs real battery and CPU.
    pub progress_ms: u64,
    /// Max background thumbnail prewarm items (0 = unlimited).
    pub prewarm_limit: usize,
    /// Also prewarm picture thumbnails ahead of scroll on high tiers.
    pub prewarm_images: bool,
    /// Max folders prefetched speculatively in one batch.
    pub prefetch_limit: usize,
    /// Max folders inspected for emptiness per batch (0 = unlimited).
    pub folder_fill_limit: usize,
    /// Largest directory streaming batch before emitting IPC progress.
    pub dir_batch_max: usize,
    /// Normalized active resource level (0 = Barebones/Saver .. 100 = God-like/uncapped).
    pub intensity: u8,
    /// The app is minimized or behind other windows and is running on a reduced budget.
    pub background: bool,
}

/// Rough bytes per index entry: 40-byte node plus two copies of an average name.
const BYTES_PER_ENTRY: usize = 96;

impl Budget {
    /// The smallest sensible budget; also a convenient base for tests.
    pub fn minimal() -> Budget {
        Budget {
            tier: Tier::Saver,
            io_threads: 2,
            index_threads: 1,
            thumb_threads: 1,
            slow_thumb_threads: 1,
            cache_mb: 32,
            index_max_entries: 32 * 1024 * 1024 * 3 / 4 / BYTES_PER_ENTRY,
            listing_cache_dirs: 12,
            listing_cache_ram_mb: 2,
            background_indexing: false,
            prefetch: false,
            thumbnails: true,
            progress_ms: 500,
            prewarm_limit: 64,
            prewarm_images: false,
            prefetch_limit: 1,
            folder_fill_limit: 24,
            dir_batch_max: 512,
            intensity: 10,
            background: false,
        }
    }
}

/// How far from the person's attention the window is.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub enum Attention {
    /// In front, or at least in use.
    Active,
    /// Visible but another window has the focus.
    Behind,
    /// Minimized or hidden.
    Away,
}

/// The budget while the window is out of the way. "gentle" acts only when the window is minimized or
/// hidden and halves the work; "aggressive" also acts when it is merely behind other windows and drops
/// to the minimum: one thread each, no thumbnails, indexing or preloading, a small cache, slow progress.
/// Running transfers are never slowed, only how often they report.
pub fn dimmed(b: &Budget, mode: &str, attention: Attention) -> Budget {
    let mut d = b.clone();
    match (mode, attention) {
        (_, Attention::Active) | ("off", _) => return d,
        ("gentle", Attention::Behind) => return d,
        ("gentle", Attention::Away) => {
            d.io_threads = (d.io_threads / 2).max(1);
            d.index_threads = (d.index_threads / 2).max(1);
            d.thumb_threads = 1;
            d.slow_thumb_threads = 1;
            d.cache_mb = (d.cache_mb / 2).max(8);
            d.listing_cache_dirs = d.listing_cache_dirs.min(16);
            d.listing_cache_ram_mb = d.listing_cache_ram_mb.min(4);
            d.prefetch = false;
            d.prefetch_limit = 0;
            d.prewarm_images = false;
            d.prewarm_limit = d.prewarm_limit.min(32);
            d.progress_ms = d.progress_ms.max(1000);
            d.intensity = (d.intensity / 2).max(10);
        }
        _ => {
            d.io_threads = 1;
            d.index_threads = 1;
            d.thumb_threads = 1;
            d.slow_thumb_threads = 1;
            d.cache_mb = d.cache_mb.min(32);
            d.listing_cache_dirs = d.listing_cache_dirs.min(if attention == Attention::Away { 4 } else { 8 });
            d.listing_cache_ram_mb = d.listing_cache_ram_mb.min(if attention == Attention::Away { 1 } else { 2 });
            d.background_indexing = false;
            d.prefetch = false;
            d.prefetch_limit = 0;
            // Only out of sight are thumbnails given up. Behind another window the picture is still on screen (and a
            // system permission dialog counts as "another window"): turning them off there left whole folders without
            // them, and they were not asked for again.
            d.thumbnails = d.thumbnails && attention != Attention::Away;
            d.prewarm_images = false;
            d.prewarm_limit = 0;
            d.folder_fill_limit = 16;
            d.progress_ms = d.progress_ms.max(if attention == Attention::Away { 2000 } else { 1000 });
            d.intensity = 5;
        }
    }
    if d.index_max_entries != 0 {
        d.index_max_entries = d.index_max_entries.min(d.cache_mb * 1024 * 1024 * 3 / 4 / BYTES_PER_ENTRY);
    }
    d.background = true;
    d
}

/// Apply background throttling when minimized or hidden unless the user explicitly opted into
/// `full_power_bg` ("Not recommended" full power for thumbnails and directories in background).
/// Drops CPU, memory, and disk-write intensity by ~85-90% while minimized/away.
pub fn background_throttled(b: &Budget, mode: &str, attention: Attention, full_power_bg: bool) -> Budget {
    if full_power_bg || attention == Attention::Active || mode == "off" {
        return b.clone();
    }
    if attention == Attention::Away {
        let mut d = b.clone();
        d.io_threads = 1;
        d.index_threads = 1;
        d.thumb_threads = 1;
        d.slow_thumb_threads = 1;
        d.cache_mb = d.cache_mb.min(24);
        d.listing_cache_dirs = d.listing_cache_dirs.min(4);
        d.listing_cache_ram_mb = d.listing_cache_ram_mb.min(1);
        d.background_indexing = false;
        d.prefetch = false;
        d.prefetch_limit = 0;
        d.thumbnails = false;
        d.prewarm_images = false;
        d.prewarm_limit = 0;
        d.folder_fill_limit = 8;
        d.progress_ms = d.progress_ms.max(2500);
        d.intensity = 5;
        if d.index_max_entries != 0 {
            d.index_max_entries = d.index_max_entries.min(d.cache_mb * 1024 * 1024 * 3 / 4 / BYTES_PER_ENTRY);
        }
        d.background = true;
        return d;
    }
    dimmed(b, mode, attention)
}

/// Feathery startup budget ramp: prevents multi-gigabyte startup memory spikes regardless of
/// performance tier by keeping initial threads, caches, and indexing light and easing in over 60s.
pub fn startup_ramp(b: &Budget, elapsed_secs: u64) -> Budget {
    let mut r = b.clone();
    if elapsed_secs < 10 {
        r.io_threads = r.io_threads.clamp(1, 2);
        r.index_threads = 1;
        r.thumb_threads = r.thumb_threads.clamp(1, 2);
        r.slow_thumb_threads = 1;
        r.cache_mb = r.cache_mb.min(32);
        r.listing_cache_dirs = r.listing_cache_dirs.min(12);
        r.listing_cache_ram_mb = r.listing_cache_ram_mb.min(4);
        r.background_indexing = false;
        r.prefetch = false;
        r.prefetch_limit = 0;
        r.prewarm_images = false;
        r.prewarm_limit = r.prewarm_limit.min(24);
        r.index_max_entries = if r.index_max_entries == 0 { 100_000 } else { r.index_max_entries.min(100_000) };
        r.intensity = r.intensity.min(35);
    } else if elapsed_secs < 30 {
        r.io_threads = (r.io_threads / 2).max(1);
        r.index_threads = (r.index_threads / 2).max(1);
        r.thumb_threads = (r.thumb_threads / 2).max(1);
        r.slow_thumb_threads = (r.slow_thumb_threads / 2).max(1);
        r.cache_mb = r.cache_mb.min(128);
        r.listing_cache_dirs = r.listing_cache_dirs.min(32);
        r.listing_cache_ram_mb = r.listing_cache_ram_mb.min(12);
        r.prefetch_limit = r.prefetch_limit.min(8);
        r.prewarm_limit = r.prewarm_limit.min(128);
        r.index_max_entries = if r.index_max_entries == 0 { 350_000 } else { r.index_max_entries.min(350_000) };
        r.intensity = r.intensity.min(65);
    } else if elapsed_secs < 60 {
        r.cache_mb = r.cache_mb.min(512);
        r.index_max_entries = if r.index_max_entries == 0 { 750_000 } else { r.index_max_entries.min(750_000) };
    }
    r
}

pub fn compute(perf: &Performance, sys: &SystemSnapshot) -> Budget {
    let cpus = sys.cpus.max(1);
    // The CPU share caps the number of worker threads; the thread limit caps it further.
    let cpu_cap = match perf.max_cpu_percent {
        0 => usize::MAX,
        p => (cpus * (p.min(100) as usize)).div_ceil(100).max(1),
    };
    let user_threads = (if perf.max_threads == 0 { cpus } else { perf.max_threads }).min(cpu_cap);
    // The memory share and the cache limit both bound the caches; 0 means none.
    let mem_cap = match perf.max_memory_percent {
        0 => usize::MAX,
        p => ((sys.total_ram_mb as usize) * (p.min(100) as usize) / 100).max(8),
    };
    let cache_cap = if perf.max_cache_mb == 0 { usize::MAX } else { perf.max_cache_mb }.min(mem_cap);
    let uncapped = cache_cap == usize::MAX && perf.priority == "manual";
    let full_cpu_uncapped = uncapped && perf.max_threads == 0 && perf.max_cpu_percent == 0;
    let low_battery = sys.on_battery && sys.battery_percent.map(|p| p < 30.0).unwrap_or(false);
    let constrained = sys.on_battery && perf.reduce_on_battery;

    let (tier, io, index, thumbs_raw, cache_mb, bg, prefetch, base_intensity) = if perf.priority == "manual" {
        // Estimate tier intensity cleanly from manual thread/cache targets so higher tiers
        // actively scale worker pools, batching, prewarm, and GPU flags up to God-like (100).
        let intensity = if full_cpu_uncapped {
            100
        } else {
            let thread_score = ((user_threads * 50) / cpus).min(50);
            let cache_score = if cache_cap == usize::MAX {
                50
            } else {
                match cache_cap {
                    0..=16 => 2,
                    17..=32 => 5,
                    33..=128 => 15,
                    129..=512 => 28,
                    513..=1024 => 36,
                    1025..=2048 => 42,
                    2049..=3072 => 45,
                    _ => 48,
                }
            };
            (thread_score + cache_score).clamp(3, 99) as u8
        };
        let thumb_target = if !perf.thumbnails {
            1
        } else if full_cpu_uncapped || intensity >= 90 {
            user_threads
        } else if intensity >= 70 {
            (user_threads * 3 / 4).max(2)
        } else {
            (user_threads / 2).max(1)
        };
        let raw_cache_mb = if uncapped { (sys.total_ram_mb as usize / 2).max(512) } else { cache_cap };
        if constrained {
            if low_battery {
                (Tier::Saver, 1, 1, 1, raw_cache_mb.min(32), false, false, intensity.min(18))
            } else {
                (
                    Tier::Balanced,
                    (user_threads / 2).clamp(1, 4),
                    1,
                    thumb_target.clamp(1, 2),
                    raw_cache_mb.min(128),
                    false,
                    false,
                    intensity.min(35),
                )
            }
        } else {
            (
                Tier::Manual,
                user_threads,
                user_threads,
                thumb_target,
                // With no cap the caches may take half of installed memory, and the index has no entry limit.
                raw_cache_mb,
                perf.background_indexing,
                perf.predictive_prefetch && perf.metadata_caching,
                intensity,
            )
        }
    } else {
        let tier = if (low_battery && perf.reduce_on_battery) || sys.available_ram_mb < 1024 || cpus <= 2 {
            Tier::Saver
        } else if constrained || sys.total_ram_mb < 8 * 1024 || cpus <= 4 {
            Tier::Balanced
        } else {
            Tier::Full
        };
        let pct = |p: u64| (sys.total_ram_mb * p / 100) as usize;
        match tier {
            // Keep automatic tiers genuinely lightweight even on high-RAM machines: bounded tightly by defaults/caps.
            Tier::Full => (tier, cpus.min(16), (cpus / 2).clamp(1, 4), (cpus / 2).clamp(2, 8), pct(2).clamp(128, 384), true, true, 80),
            Tier::Balanced if constrained => (tier, (cpus / 4).clamp(1, 2), 1, 1, pct(1).clamp(32, 96), false, false, 30),
            Tier::Balanced => (tier, (cpus / 2).max(2), (cpus / 4).clamp(1, 2), 2, pct(1).clamp(64, 160), true, true, 45),
            _ if constrained => (tier, 1, 1, 1, 24, false, false, 10),
            _ => (tier, 2, 1, 1, 32, false, false, 15),
        }
    };

    // The user's limits are always an upper bound.
    let io = io.min(user_threads).max(1);
    let index = index.min(user_threads).max(1);
    let thumbs = thumbs_raw.min(user_threads).max(1);
    let slow_thumbs = if base_intensity >= 95 {
        thumbs
    } else if base_intensity >= 70 {
        thumbs.clamp(2, 16)
    } else if base_intensity >= 40 {
        thumbs.clamp(2, 6)
    } else {
        1
    };
    let cache_mb = cache_mb.min(cache_cap).max(8);
    let prefetch_on = prefetch && perf.predictive_prefetch && perf.metadata_caching;

    Budget {
        tier,
        io_threads: io,
        index_threads: index,
        thumb_threads: thumbs,
        slow_thumb_threads: slow_thumbs,
        cache_mb,
        // 0 = no limit on how many entries the index holds.
        index_max_entries: if uncapped { 0 } else { cache_mb * 1024 * 1024 * 3 / 4 / BYTES_PER_ENTRY },
        listing_cache_dirs: if !perf.metadata_caching {
            0
        } else if base_intensity >= 95 {
            192
        } else if base_intensity >= 75 {
            96
        } else if base_intensity >= 45 {
            48
        } else if base_intensity <= 15 {
            8
        } else {
            16
        },
        listing_cache_ram_mb: if !perf.metadata_caching {
            0
        } else if uncapped {
            24.min(cache_mb.max(1))
        } else if base_intensity >= 95 {
            20.min(cache_mb.max(1))
        } else if base_intensity >= 75 {
            12.min(cache_mb.max(1))
        } else if base_intensity >= 45 {
            6.min(cache_mb.max(1))
        } else {
            2.min(cache_mb.max(1))
        },
        background_indexing: bg && perf.background_indexing,
        prefetch: prefetch_on,
        thumbnails: perf.thumbnails,
        progress_ms: {
            let base_ms = if base_intensity >= 95 {
                16
            } else if base_intensity >= 75 {
                33
            } else {
                match tier {
                    Tier::Full | Tier::Manual => 100,
                    Tier::Balanced => 250,
                    Tier::Saver => 500,
                }
            };
            if constrained {
                base_ms.max(if low_battery { 500 } else { 250 })
            } else {
                base_ms
            }
        },
        prewarm_limit: if base_intensity >= 95 {
            0 // unlimited: prewarm the full folder
        } else if base_intensity >= 75 {
            1500
        } else if base_intensity >= 45 {
            300
        } else if base_intensity <= 15 {
            16
        } else {
            64
        },
        prewarm_images: perf.thumbnails && base_intensity >= 75 && !constrained,
        prefetch_limit: if !prefetch_on {
            0
        } else if base_intensity >= 95 {
            24
        } else if base_intensity >= 75 {
            12
        } else if base_intensity >= 45 {
            6
        } else {
            2
        },
        folder_fill_limit: {
            let lim = if base_intensity >= 95 {
                0 // unlimited
            } else if base_intensity >= 75 {
                512
            } else if base_intensity >= 45 {
                192
            } else if base_intensity <= 15 {
                12
            } else {
                48
            };
            if constrained {
                let cap = if low_battery { 16 } else { 64 };
                if lim == 0 { cap } else { lim.min(cap) }
            } else {
                lim
            }
        },
        dir_batch_max: if base_intensity >= 95 {
            32_768
        } else if base_intensity >= 75 {
            16_384
        } else if base_intensity >= 45 {
            4_096
        } else if base_intensity <= 15 {
            256
        } else {
            1_024
        },
        intensity: base_intensity,
        background: false,
    }
}

/// Does this machine have power to spare for extras that only look nice: live
/// graphs and the like? Plenty of cores and memory, on the Full or Manual
/// budget, and not running on battery.
pub fn has_spare_power(budget: &Budget, sys: &SystemSnapshot) -> bool {
    matches!(budget.tier, Tier::Full | Tier::Manual) && sys.cpus >= 8 && sys.total_ram_mb >= 8 * 1024 && !sys.on_battery
}

/// Read the current machine state (cached briefly so bursts of UI events never stall on hardware probes).
#[cfg(not(any(target_os = "android", target_os = "ios")))]
pub fn snapshot() -> SystemSnapshot {
    static CACHE: std::sync::LazyLock<parking_lot::Mutex<Option<(std::time::Instant, SystemSnapshot)>>> =
        std::sync::LazyLock::new(Default::default);
    {
        let guard = CACHE.lock();
        if let Some((at, snap)) = &*guard {
            if at.elapsed() < std::time::Duration::from_secs(2) {
                return snap.clone();
            }
        }
    }
    let mut sys = sysinfo::System::new();
    sys.refresh_memory();
    let (on_battery, battery_percent) = battery_state();
    let snap = SystemSnapshot {
        cpus: std::thread::available_parallelism().map(|n| n.get()).unwrap_or(2),
        total_ram_mb: sys.total_memory() / (1024 * 1024),
        available_ram_mb: sys.available_memory() / (1024 * 1024),
        on_battery,
        battery_percent,
    };
    *CACHE.lock() = Some((std::time::Instant::now(), snap.clone()));
    snap
}

#[cfg(not(any(target_os = "android", target_os = "ios")))]
fn battery_state() -> (bool, Option<f32>) {
    use starship_battery::{Manager, State};
    let Ok(manager) = Manager::new() else { return (false, None) };
    let Ok(mut batteries) = manager.batteries() else { return (false, None) };
    match batteries.next() {
        Some(Ok(b)) => {
            let pct = b.state_of_charge().value * 100.0;
            (matches!(b.state(), State::Discharging), Some(pct))
        }
        _ => (false, None),
    }
}

/// Phones and tablets: memory from the system, and the battery when the system shows it
/// to apps. When it does not, the device counts as running on battery, the careful guess.
#[cfg(any(target_os = "android", target_os = "ios"))]
pub fn snapshot() -> SystemSnapshot {
    let (total_ram_mb, available_ram_mb) = crate::phone::memory_mb().unwrap_or((4096, 1024));
    let (on_battery, battery_percent) = crate::phone::battery_in(std::path::Path::new("/sys/class/power_supply"));
    SystemSnapshot {
        cpus: std::thread::available_parallelism().map(|n| n.get()).unwrap_or(2),
        total_ram_mb,
        available_ram_mb,
        on_battery,
        battery_percent,
    }
}

#[cfg(test)]
#[path = "../../../tests/rust/fast-core/unit/resources.rs"]
mod tests;
