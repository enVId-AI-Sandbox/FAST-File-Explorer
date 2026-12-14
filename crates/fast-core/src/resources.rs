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
mod tests {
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
}
