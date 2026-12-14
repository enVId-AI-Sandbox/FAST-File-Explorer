//! Shared application state. Everything here is safe to touch from any
//! thread; commands never hold a lock across slow work.

use fast_core::drives::Drive;
use fast_core::indexset::IndexSet;
use fast_core::predict::Predictor;
use fast_core::resources::Budget;
use fast_core::session::Session;
use fast_core::settings::Settings;
use fast_core::history::History;
use fast_core::transfer::TransferHandle;
use parking_lot::{Mutex, RwLock};
use serde::Serialize;
use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicU64};
use std::sync::Arc;

/// Where a running job waits for the person's answer to "this file already exists".
#[derive(Default)]
pub struct JobAsk {
    /// Set by the `transfer_resolve` command; taken by the job.
    pub answer: Mutex<Option<(fast_core::transfer::Resolution, bool)>>,
}

pub struct Paths {
    pub settings: PathBuf,
    pub session: PathBuf,
    pub predictor: PathBuf,
    /// The program chosen with "Always" for each kind of file (Windows does not let an app set its own default).
    pub open_defaults: PathBuf,
    pub history: PathBuf,
    /// Remembered folder sizes.
    pub sizes: PathBuf,
    /// The last hardware report, so About opens instantly.
    pub hardware: PathBuf,
    /// Hashed passcodes for locked folders and drives.
    pub locks: PathBuf,
    /// Disk-usage snapshots (one small file per scanned folder).
    pub usage: PathBuf,
    /// Working files for administrator helpers; private to the app.
    pub scratch: PathBuf,
    pub index: PathBuf,
    pub thumbs: PathBuf,
    /// Persistent long-term Tier 2 folder metadata/stats cache (`cache/folder-stats/`).
    pub folder_stats_cache: PathBuf,
    /// Persistent Tier 2 folder listing cache.
    pub folder_cache: PathBuf,
    /// Fingerprints of SFTP servers the person trusted.
    pub known_hosts: PathBuf,
    /// Saved server addresses (never passwords).
    pub servers: PathBuf,
    /// Opt-in SSH key locations, usernames and consented passphrases saved between sessions.
    pub ssh_logins: PathBuf,
    /// Files fetched from a server to open them.
    pub remote_tmp: PathBuf,
    /// Automated tasks, what they have done, and where the scheduler had got to.
    pub tasks: PathBuf,
    pub task_history: PathBuf,
    pub task_state: PathBuf,
    /// Downloaded builds waiting to be installed, and what was already announced.
    pub update_dir: PathBuf,
    pub update_state: PathBuf,
    /// The terminal host's address file, and what each terminal printed before the app closed.
    #[cfg_attr(not(desktop), allow(dead_code))]
    pub terminal: PathBuf,
    /// Crash reports (plain text) and the running trail.
    pub crash: PathBuf,
    /// The activity log (Settings > Logs): every action, kept in a file too.
    pub activity: PathBuf,
    /// Icon collections the person installed (one small file each); downloaded again on request.
    pub icon_packs: PathBuf,
}

impl Paths {
    pub fn new(config: &Path, cache: &Path) -> Paths {
        Paths {
            settings: config.join("settings.json"),
            session: config.join("session.json"),
            predictor: config.join("predictor.json"),
            open_defaults: config.join("open-with.json"),
            history: config.join("transfer-history.bin"),
            sizes: cache.join("folder-sizes.json"),
            hardware: cache.join("hardware-report.json"),
            locks: config.join("locks.json"),
            usage: cache.join("usage"),
            scratch: cache.join("elevated"),
            index: cache.join("index"),
            thumbs: cache.join("thumbnails"),
            folder_stats_cache: cache.join("folder-stats"),
            folder_cache: cache.join("listings"),
            known_hosts: config.join("known_hosts"),
            servers: config.join("servers.json"),
            ssh_logins: config.join("ssh-logins.json"),
            remote_tmp: cache.join("remote"),
            tasks: config.join("tasks.json"),
            task_history: config.join("task-history.jsonl"),
            task_state: config.join("task-state.json"),
            update_dir: cache.join("updates"),
            update_state: config.join("update-state.json"),
            terminal: config.join("terminal"),
            crash: config.join("crash-logs"),
            activity: config.join("logs"),
            icon_packs: cache.join("icon-packs"),
        }
    }
}

#[derive(Serialize, Clone, Debug, Default)]
#[serde(rename_all = "camelCase")]
pub struct IndexStatus {
    /// "idle", "loading", "scanning" or "ready"
    pub state: String,
    pub entries: usize,
    pub memory_bytes: usize,
    pub built_at: i64,
    pub truncated: bool,
    pub roots: Vec<String>,
    /// Drives whose index is ready, of the drives being indexed.
    pub drives_ready: usize,
    pub drives_total: usize,
}

pub struct AppState {
    pub paths: Paths,
    pub settings: RwLock<Settings>,
    pub session: Mutex<Session>,
    pub budget: RwLock<Budget>,
    pub pools: fast_core::pools::WorkerPools,
    /// 0 in use, 1 visible behind other windows, 2 minimized or hidden (see `resources::Attention`).
    pub attention: std::sync::atomic::AtomicU8,
    /// One index per drive, each swapped in as soon as it is ready.
    pub index: RwLock<Arc<IndexSet>>,
    pub index_status: Mutex<IndexStatus>,
    pub index_busy: AtomicBool,
    /// Folders whose search-index children are temporarily stale after a local mutation until re-listed.
    pub stale_index_dirs: Mutex<std::collections::HashSet<String>>,
    /// Folders that changed and whose index entries need re-reading, and when the last change came.
    pub index_pending: Mutex<(std::collections::HashSet<PathBuf>, Option<std::time::Instant>)>,
    pub index_wake: parking_lot::Condvar,
    pub search_cancel: Mutex<Arc<AtomicBool>>,
    /// Stops the running folder-size job when another folder is opened.
    pub size_cancel: Mutex<Arc<AtomicBool>>,
    /// Stops any superseded live folder-stats walk when Details switches targets or closes.
    pub stats_cancel: Mutex<Arc<AtomicBool>>,
    /// Stops superseded multi-selection stat walks when marquee/keyboard selection changes rapidly.
    pub multi_stats_cancel: Mutex<Arc<AtomicBool>>,
    /// Deduplicates queued background folder scan/refresh keys.
    pub bg_folder_queued: Mutex<std::collections::HashSet<String>>,
    /// Folder sizes measured recently: path to (bytes, files, when).
    pub folder_sizes: Mutex<fast_core::sizecache::SizeCache>,
    /// Bounded RAM cache of full `FolderStats` so Details pane re-selections return immediately.
    pub folder_stats_cache: Mutex<fast_core::details::FolderStatsCache>,
    /// Bounded LRU RAM cache of decoded thumbnail buffers so re-opened folders stay instant without disk reads.
    pub thumb_cache: Mutex<fast_core::thumbs::ThumbMemoryCache>,
    pub locks: RwLock<fast_core::locks::Locks>,
    /// Kept between calls so CPU use can be measured as a difference.
    pub monitor: Mutex<sysinfo::System>,
    pub transfers: Mutex<HashMap<u64, TransferHandle>>,
    pub next_id: AtomicU64,
    pub listings: Mutex<fast_core::foldercache::FolderCache>,
    pub predictor: Mutex<Predictor>,
    pub visits_since_save: AtomicU64,
    /// How past transfers went, for predicting future ones.
    pub history: Mutex<History>,
    /// Running deletes, by id; setting the flag cancels.
    pub deletes: Mutex<HashMap<u64, Arc<AtomicBool>>>,
    /// Jobs (other than transfers) that may stop to ask about a file that already exists, by id.
    pub job_asks: Mutex<HashMap<u64, Arc<JobAsk>>>,
    /// Running administrator helpers, by id: the file whose existence asks
    /// the helper to stop (the app cannot signal a process with more rights).
    pub elevated: Mutex<HashMap<u64, PathBuf>>,
    /// Running disk-usage scans, by scanned path.
    pub analyses: Mutex<HashMap<String, Arc<AtomicBool>>>,
    pub drives: RwLock<Vec<Drive>>,
    /// Phones, cameras and other connected devices that are not drives.
    pub devices: RwLock<Vec<fast_core::devices::Device>>,
    /// Servers the person logged in to this run, with open connections ready for reuse.
    pub remotes: Mutex<HashMap<String, crate::remote::Remote>>,
    /// Temporary download links that are currently being served.
    pub shares: fast_core::share::Shares,
    /// Tells the app when an open folder changed on disk.
    pub watcher: fast_core::watch::Watcher,
    /// The folders each window has open, by window label.
    pub watch_sets: Mutex<HashMap<String, Vec<PathBuf>>>,
    /// Which window started each job: only that window is asked "replace this file?".
    pub job_owners: Mutex<HashMap<u64, String>>,
    pub thumb_permits: RwLock<Arc<tokio::sync::Semaphore>>,
    /// Videos and documents render slowly, so they have their own lane and never hold up the pictures.
    pub slow_thumb_permits: RwLock<Arc<tokio::sync::Semaphore>>,
    /// Dedicated permits for background thumbnail prewarming so viewport tiles are never starved.
    pub prewarm_permits: RwLock<Arc<tokio::sync::Semaphore>>,
    /// Per-window thumbnail generation bumped on folder navigation so stale queued requests skip decoding.
    pub thumb_gens: Mutex<HashMap<String, u64>>,
    /// Bumped each time a folder asks for its videos to be prepared; older runs stop.
    pub prewarm_generation: std::sync::atomic::AtomicU64,
    /// Wake signal for the low-priority background thumbnail scraper.
    pub thumb_bg_wake: Arc<tokio::sync::Notify>,
    pub thumb_bg_gen: std::sync::atomic::AtomicU64,
    pub started: std::time::Instant,
    /// Lock-free timestamps of recent writes per cache bucket so Storage live monitoring only scans active caches.
    pub cache_activity: CacheActivity,
    /// Set during clean shutdown so long-lived background threads exit promptly.
    pub shutdown: AtomicBool,
    /// Set while the main window is hidden in the system tray so all background daemons sleep (~0 idle usage).
    pub in_tray: AtomicBool,
    /// Set when the user explicitly clicks Quit from the tray menu (overrides keep_running_in_background).
    #[cfg(desktop)]
    pub explicit_quit: AtomicBool,
    #[cfg(desktop)]
    pub terminal: crate::terminal::Bridge,
}

pub type Shared = Arc<AppState>;

#[derive(Default)]
struct BucketActivity {
    last_ms: AtomicU64,
    writes: AtomicU64,
}

/// Lock-free active-write timestamps (ms since `AppState::started` + 1), monotonic write counts,
/// and live progress counters so Settings > Storage can show live write rates and frequency per section.
#[derive(Default)]
pub struct CacheActivity {
    buckets: [BucketActivity; 11],
    pub index_scan_progress: std::sync::atomic::AtomicUsize,
    pub index_scan_bytes: AtomicU64,
    pub sizes_busy: std::sync::atomic::AtomicUsize,
}

impl CacheActivity {
    fn slot_index(id: &str) -> Option<usize> {
        Some(match id {
            "thumbnails" => 0,
            "index" => 1,
            "listings" => 2,
            "iconpacks" => 3,
            "crashlogs" => 4,
            "sizes" => 5,
            "usage" => 6,
            "history" => 7,
            "predictions" => 8,
            "hardware" => 9,
            "scratch" => 10,
            _ => return None,
        })
    }

    pub fn mark(&self, id: &str, now_ms: u64) {
        if let Some(i) = Self::slot_index(id) {
            self.buckets[i].last_ms.store(now_ms.max(1), std::sync::atomic::Ordering::Relaxed);
            self.buckets[i].writes.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        }
    }

    pub fn is_recent(&self, id: &str, now_ms: u64, window_ms: u64) -> bool {
        let Some(i) = Self::slot_index(id) else { return false };
        let last = self.buckets[i].last_ms.load(std::sync::atomic::Ordering::Relaxed);
        last > 0 && now_ms.saturating_sub(last) <= window_ms
    }

    pub fn write_count(&self, id: &str) -> u64 {
        let Some(i) = Self::slot_index(id) else { return 0 };
        self.buckets[i].writes.load(std::sync::atomic::Ordering::Relaxed)
    }
}

impl AppState {
    /// Record that cache bucket `id` was just modified.
    pub fn mark_cache_write(&self, id: &str) {
        self.cache_activity.mark(id, self.started.elapsed().as_millis() as u64 + 1);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::HashSet;

    #[test]
    fn paths_layout_has_distinct_locations_and_cache_activity_handles_races_and_clock_rewind() {
        let p = Paths::new(Path::new("/cfg"), Path::new("/cache"));
        let all = vec![
            &p.settings, &p.session, &p.predictor, &p.open_defaults, &p.history,
            &p.sizes, &p.hardware, &p.locks, &p.usage, &p.scratch, &p.index,
            &p.thumbs, &p.folder_stats_cache, &p.folder_cache, &p.known_hosts, &p.servers, &p.ssh_logins,
            &p.remote_tmp, &p.tasks, &p.task_history, &p.task_state, &p.update_dir,
            &p.update_state, &p.terminal, &p.crash, &p.activity, &p.icon_packs,
        ];
        let unique: HashSet<_> = all.iter().collect();
        assert_eq!(unique.len(), all.len(), "Paths fields must never alias one another");

        let act = Arc::new(CacheActivity::default());
        // Unknown slots must never record or panic.
        act.mark("nonexistent-bucket", 500);
        assert!(!act.is_recent("nonexistent-bucket", 500, 1000));
        assert_eq!(act.write_count("nonexistent-bucket"), 0);

        // Concurrent marks across 6 threads never lose counts or panic.
        let handles: Vec<_> = (0..6)
            .map(|t| {
                let a = act.clone();
                std::thread::spawn(move || {
                    for step in 1..=50u64 {
                        a.mark("index", t * 100 + step);
                    }
                })
            })
            .collect();
        for h in handles {
            h.join().expect("cache activity worker must not panic");
        }
        assert_eq!(act.write_count("index"), 300);

        // Clock rewind (`now_ms < last_ms`) saturates cleanly without panicking.
        act.mark("sizes", 10_000);
        assert!(act.is_recent("sizes", 5_000, 100));
    }
}
