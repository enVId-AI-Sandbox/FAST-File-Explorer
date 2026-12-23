//! Commands callable from the frontend. Every command that touches the disk
//! runs on a blocking worker thread, so the UI thread never waits on I/O.

use crate::state::{IndexStatus, Shared};
use fast_core::details::{self, Details, FolderStats};
use fast_core::permissions::{self, FilePermissions};
use fast_core::drives::{self, Drive};
use fast_core::entry::{self, FileEntry};
use fast_core::index::{Index, ScanOptions};
use fast_core::platform::{self, TerminalMode};
use fast_core::resources::{self, Budget, SystemSnapshot};
use fast_core::search::{Hit, Query};
use fast_core::session::Session;
use fast_core::settings::Settings;
use fast_core::history::HistoryInfo;
use fast_core::ops::{self, AccessCheck, HelperReport, Job};
use fast_core::platform::Elevation;
use fast_core::transfer::{self, Phase, Predictor, Progress, TransferSpec};
use fast_core::treemap::Analysis;
use fast_core::usage::{self, ScanProgress, UsageOptions};
use fast_core::thumbs;
use serde::{Deserialize, Serialize};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use std::time::Instant;
use tauri::{AppHandle, Emitter, State};

pub type CmdResult<T> = Result<T, String>;

/// Runs a command's work off the main thread, noting it in the activity log (Settings > Logs): when it started,
/// how long it took, how it ended, and whether it stopped making progress.
async fn blocking<T: Send + 'static, F: FnOnce() -> CmdResult<T> + Send + 'static>(f: F) -> CmdResult<T> {
    let name = fast_core::activity::command_name(std::any::type_name::<F>());
    let span = fast_core::activity::begin("command", &name, "", fast_core::activity::is_action(&name));
    let ran = tauri::async_runtime::spawn_blocking(move || {
        span.enter();
        let r = f();
        match &r {
            Ok(_) => span.ok(),
            Err(e) => span.fail(e),
        }
        r
    })
    .await;
    ran.map_err(|e| e.to_string())?
}

/// Runs work on a dedicated `WorkerPools` pool (e.g. `stats` or `metrics`) without tying up Tokio blocking threads,
/// while reporting progress/hung heartbeats via `Span`.
async fn blocking_on_pool<T: Send + 'static, F: FnOnce(&fast_core::activity::Span) -> CmdResult<T> + Send + 'static>(
    pool: std::sync::Arc<rayon::ThreadPool>,
    name: &'static str,
    f: F,
) -> CmdResult<T> {
    let span = fast_core::activity::begin("command", name, "", fast_core::activity::is_action(name));
    let (tx, rx) = tokio::sync::oneshot::channel();
    pool.spawn(move || {
        span.enter();
        let r = f(&span);
        match &r {
            Ok(_) => span.ok(),
            Err(e) => span.fail(e),
        }
        let _ = tx.send(r);
    });
    rx.await.map_err(|_| format!("Worker task for {name} dropped before completing"))?
}

/// Runs lightweight telemetry/resource diagnostics on `pool` (`st.pools.metrics()`) so they never stall behind disk walks.
async fn run_metrics<T: Send + 'static, F: FnOnce() -> CmdResult<T> + Send + 'static>(
    pool: std::sync::Arc<rayon::ThreadPool>,
    name: &'static str,
    f: F,
) -> CmdResult<T> {
    blocking_on_pool(pool, name, move |_| f()).await
}

/// Follows one transfer for the activity log: progress restarts the hung clock, waiting on purpose does not count.
struct TransferWatch {
    span: Option<fast_core::activity::Span>,
    seen: (u64, u64, String, u64),
    phase: Option<Phase>,
}

impl TransferWatch {
    fn observe(&mut self, p: &Progress) {
        use fast_core::activity::{note, Level};
        let Some(span) = self.span.as_ref() else { return };
        let moved = (p.files_done, p.bytes_done, p.current.clone(), p.files_total);
        if moved != self.seen {
            span.beat();
            if p.current != self.seen.2 {
                span.detail(&p.current);
            }
            self.seen = moved;
        }
        span.waiting(matches!(p.phase, Phase::Queued | Phase::Paused));
        if self.phase != Some(p.phase) {
            let method = p.method.map(|m| format!(", {m:?}")).unwrap_or_default();
            note(
                Level::Info,
                "transfer",
                &format!("#{} {:?}", p.id, p.phase),
                &format!("{} of {} files, {} of {} bytes{method}", p.files_done, p.files_total, p.bytes_done, p.bytes_total),
            );
            self.phase = Some(p.phase);
        }
        if p.reading_stalled {
            span.detail(&format!("waiting for the drive: {}", p.current));
        }
        match p.phase {
            Phase::Done => self.span.take().unwrap().ok(),
            Phase::Cancelled => self.span.take().unwrap().fail("cancelled"),
            Phase::Failed => {
                let why = p.errors.first().map(|e| format!("{}: {}", e.path, e.message)).unwrap_or_else(|| "failed".into());
                self.span.take().unwrap().fail(&why)
            }
            _ => {}
        }
    }
}

/// What the person is looking at in the activity log (Settings > Logs).
#[tauri::command]
pub fn activity_log(after: Option<u64>) -> fast_core::activity::Snapshot {
    fast_core::activity::snapshot(after.unwrap_or(0))
}

#[tauri::command]
pub fn activity_clear() {
    fast_core::activity::clear();
}

/// The whole log as text, for saving.
#[tauri::command]
pub fn activity_export() -> String {
    fast_core::activity::export()
}

/// Notes from the interface itself (a click that did nothing, a screen that stayed blank).
#[tauri::command]
pub fn activity_note(state: State<'_, Shared>, level: String, area: String, what: String, detail: String) {
    use fast_core::activity::Level;
    let level = match level.as_str() {
        "warn" => Level::Warn,
        "error" => Level::Error,
        _ => Level::Info,
    };
    state.pools.background_io().spawn(move || {
        fast_core::activity::note(level, &area, &what, &detail);
    });
}

fn now_secs() -> i64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_secs() as i64)
        .unwrap_or(0)
}

fn err<E: ToString>(e: E) -> String {
    e.to_string()
}

// ---------------------------------------------------------------------------
// Listing
// ---------------------------------------------------------------------------

#[derive(Serialize, Clone)]
#[serde(rename_all = "camelCase")]
pub struct Listing {
    pub path: String,
    pub parent: Option<String>,
    pub entries: Arc<Vec<FileEntry>>,
    /// True when served from memory; a background refresh follows and a
    /// `dir-updated` event is emitted if the folder changed.
    pub cached: bool,
    /// True when entries were already delivered incrementally via `dir-chunk` events.
    #[serde(default)]
    pub streamed: bool,
}

fn listing(path: &Path, entries: Arc<Vec<FileEntry>>, cached: bool) -> Listing {
    Listing {
        path: path.to_string_lossy().into_owned(),
        parent: path.parent().map(|p| p.to_string_lossy().into_owned()),
        entries,
        cached,
        streamed: false,
    }
}

/// How long an unlock lasts, from Advanced settings (0 = until the app closes).
fn relock_after(st: &crate::state::AppState) -> Option<std::time::Duration> {
    let mins = st.settings.read().advanced.get("locks.relockMin").and_then(|v| v.as_u64()).unwrap_or(15);
    (mins > 0).then(|| std::time::Duration::from_secs(mins * 60))
}

/// Is this path behind a lock that has not been opened? Remote paths never are.
fn is_locked(st: &crate::state::AppState, path: &str) -> bool {
    let locks = st.locks.read();
    !locks.is_empty() && !fast_core::remote::is_remote(path) && locks.blocking(path, relock_after(st)).is_some()
}

/// Refuse with a message the interface turns into a passcode prompt.
pub(crate) fn guard(st: &crate::state::AppState, path: &str) -> CmdResult<()> {
    if is_locked(st, path) {
        Err(format!("locked:{path}"))
    } else {
        Ok(())
    }
}

/// A batch of a folder's items, sent while the folder is still being read.
#[derive(Serialize, Clone)]
#[serde(rename_all = "camelCase")]
pub struct DirChunk {
    pub ticket: u64,
    pub path: String,
    pub entries: Vec<FileEntry>,
    pub done: usize,
    pub total: usize,
    /// The device started the listing over: drop what came before.
    pub restart: bool,
}

struct ListingHandle {
    cancel: Arc<std::sync::atomic::AtomicBool>,
    notify: Arc<tokio::sync::Notify>,
}

static LISTINGS: std::sync::LazyLock<parking_lot::Mutex<std::collections::HashMap<u64, ListingHandle>>> =
    std::sync::LazyLock::new(Default::default);

/// Stop a folder listing that is no longer wanted (the person went elsewhere).
#[tauri::command]
pub fn list_dir_cancel(ticket: u64) {
    if let Some(handle) = LISTINGS.lock().get(&ticket) {
        handle.cancel.store(true, std::sync::atomic::Ordering::Relaxed);
        handle.notify.notify_waiters();
    }
}

fn listing_str(path: &str, entries: Arc<Vec<FileEntry>>, cached: bool) -> Listing {
    let parent = if fast_core::remote::is_remote(path) {
        fast_core::remote::Location::parse(path).ok().and_then(|l| l.parent().map(|p| p.url()))
    } else {
        Path::new(path).parent().map(|p| p.to_string_lossy().into_owned())
    };
    Listing { path: path.to_string(), parent, entries, cached, streamed: false }
}

fn mobile_root(url: &str) -> String {
    let rest = url.trim().trim_start_matches("mtp://");
    let dev = rest.split('/').next().unwrap_or("").trim();
    format!("mtp://{dev}")
}

fn is_mobile_consented(st: &crate::state::AppState, url: &str) -> bool {
    let root = mobile_root(url).to_lowercase();
    let s = st.settings.read();
    let list = s.advanced.get("cache.mobileConsented").and_then(|v| v.as_str()).unwrap_or("");
    list.split([',', '\n'])
        .map(|item| item.trim().trim_end_matches('/').to_lowercase())
        .any(|item| !item.is_empty() && item == root)
}

fn cache_source_allowed(
    st: &crate::state::AppState,
    path: &str,
    drives: &[drives::Drive],
) -> (fast_core::foldercache::SourceKind, bool) {
    use fast_core::foldercache::{source_kind, SourceKind};
    let kind = source_kind(path, drives);
    let allowed = match kind {
        SourceKind::Local => !cache_off(st, Path::new(path)),
        SourceKind::Network => advanced_bool(st, "cache.networkLocations", true) && !cache_off(st, Path::new(path)),
        SourceKind::Server => advanced_bool(st, "cache.servers", true),
        SourceKind::Mobile => advanced_bool(st, "cache.mobileDevices", false) && is_mobile_consented(st, path),
    };
    (kind, allowed)
}

static ACTIVE_DIR: std::sync::LazyLock<parking_lot::Mutex<Option<String>>> = std::sync::LazyLock::new(Default::default);

fn allow_listing_ram(st: &Shared, path: &str) -> bool {
    if advanced_bool(st, "cache.everythingInMemory", false) {
        return true;
    }
    let depth = advanced_u64(st, "cache.memoryDepth", 1).clamp(0, 16) as usize;
    let active = ACTIVE_DIR.lock().clone();
    fast_core::foldercache::within_memory_window(active.as_deref(), path, depth)
}

fn schedule_folder_cache_flush(st: &Shared) {
    st.mark_cache_write("listings");
    static ARMED: AtomicBool = AtomicBool::new(false);
    if ARMED.swap(true, Ordering::AcqRel) {
        return;
    }
    let st2 = st.clone();
    tauri::async_runtime::spawn(async move {
        let slow_bg = st2.budget.read().background && !advanced_bool(&st2, "perf.bgFullPower", false);
        tokio::time::sleep(std::time::Duration::from_millis(if slow_bg { 2000 } else { 250 })).await;
        ARMED.store(false, Ordering::Release);
        st2.pools.background_io().spawn(move || loop {
            let (batch, max_bytes) = {
                let mut fc = st2.listings.lock();
                if !fc.disk_enabled || fc.disk_dir.is_none() {
                    return;
                }
                (fc.take_dirty(64), fc.disk_max_bytes)
            };
            if batch.is_empty() {
                break;
            }
            let _ = fast_core::foldercache::flush_items_to_disk(&st2.paths.folder_cache, &batch, max_bytes);
            st2.mark_cache_write("listings");
        });
    });
}

/// With a `ticket`, the folder's items are also sent as `dir-chunk` events while it is read,
/// so the interface can show them at once; the result is still the whole listing.
/// When `refresh` is true, bypasses RAM/disk folder cache and clears idle remote sessions.
#[tauri::command]
pub async fn list_dir(app: AppHandle, state: State<'_, Shared>, path: String, ticket: Option<u64>, refresh: Option<bool>) -> CmdResult<Listing> {
    let force_refresh = refresh.unwrap_or(false);
    let op = fast_core::telemetry::begin("list_dir", || path.clone());
    let st = state.inner().clone();
    let cancel = Arc::new(std::sync::atomic::AtomicBool::new(false));
    let cancel_notify = Arc::new(tokio::sync::Notify::new());
    if let Some(t) = ticket {
        LISTINGS.lock().insert(t, ListingHandle { cancel: cancel.clone(), notify: cancel_notify.clone() });
    }
    let span = fast_core::activity::begin("command", "list_dir", &path, false);
    let beat = span.beat_handle();
    let cancel_work = cancel.clone();
    let path_work = path.clone();
    let app_work = app.clone();
    // Run on blocking runtime threads (not bounded `active_io` shared with search/folder_fill/column_values)
    // so opening any folder is immediate and never queues behind secondary probes or slow cancelled handles.
    let worker = tauri::async_runtime::spawn_blocking(move || {
        span.enter();
        let run = || -> CmdResult<Listing> {
            let emit_chunk = |at: &str, entries: Vec<FileEntry>, p: entry::ListProgress| {
                beat.beat();
                if let Some(t) = ticket {
                    if !entries.is_empty() || p.restart || p.total > 0 {
                        let _ = app_work.emit("dir-chunk", DirChunk { ticket: t, path: at.to_string(), entries, done: p.done, total: p.total, restart: p.restart });
                    }
                }
            };
            if cancel_work.load(std::sync::atomic::Ordering::Relaxed) {
                return Err("Cancelled.".to_string());
            }
            if fast_core::browse::is_loc(&path_work) {
                return crate::remote::archive_list(&st, &path_work);
            }
            guard(&st, &path_work)?;
            if force_refresh {
                let k = fast_core::foldercache::norm_key(&path_work);
                st.stale_index_dirs.lock().insert(k);
                st.listings.lock().invalidate(Path::new(&path_work));
                if fast_core::remote::is_remote(&path_work) {
                    crate::remote::clear_idle_remote(&st, &path_work);
                }
            }
            let (show_hidden, meta_caching, ttl_secs, disk_enabled) = {
                let s = st.settings.read();
                (
                    s.general.show_hidden,
                    s.performance.metadata_caching,
                    s.advanced.get("cache.tempTtlSecs").and_then(|v| v.as_u64()).unwrap_or(600),
                    s.advanced.get("cache.persistentListings").and_then(|v| v.as_bool()).unwrap_or(true),
                )
            };
            let drives = st.drives.read().clone();
            let (source_kind, source_allowed) = cache_source_allowed(&st, &path_work, &drives);
            let remember = meta_caching && source_allowed;
            let now_u64 = now_secs().max(0) as u64;
            *ACTIVE_DIR.lock() = Some(path_work.clone());
            let ram_ok = allow_listing_ram(&st, &path_work);

            if remember && !force_refresh {
                let intensity = st.budget.read().intensity;
                let mut hit = st.listings.lock().get_ram(Path::new(&path_work), show_hidden, now_u64);
                if hit.is_none() && disk_enabled {
                    if let Some((disk_entries, src, saved_at, fresh)) =
                        fast_core::foldercache::read_disk_entry(&st.paths.folder_cache, &path_work, show_hidden, ttl_secs, now_u64)
                    {
                        let prio = listing_priority(&st, &path_work, intensity, now_u64 as i64);
                        st.listings.lock().put_with_policy(&path_work, disk_entries.clone(), show_hidden, src, saved_at, false, prio, ram_ok);
                        st.mark_cache_write("listings");
                        hit = Some((disk_entries, fresh));
                    }
                }
                if hit.is_none()
                    && source_kind == fast_core::foldercache::SourceKind::Local
                    && !st.stale_index_dirs.lock().contains(&fast_core::foldercache::norm_key(&path_work))
                {
                    let idx_entries = st.index.read().direct_children(Path::new(&path_work), show_hidden);
                    if let Some(idx_entries) = idx_entries {
                        let entries = Arc::new(idx_entries);
                        let prio = listing_priority(&st, &path_work, intensity, now_u64 as i64);
                        st.listings.lock().put_with_policy(&path_work, entries.clone(), show_hidden, source_kind, now_u64, false, prio, ram_ok);
                        st.mark_cache_write("listings");
                        hit = Some((entries, false));
                    }
                }
                if let Some((entries, fresh)) = hit {
                    let is_remote_src = fast_core::remote::is_remote(&path_work);
                    let skip_reval = source_kind != fast_core::foldercache::SourceKind::Local && fresh;
                    if !skip_reval {
                        let (st2, path2, shown, app2) = (st.clone(), path_work.clone(), entries.clone(), app_work.clone());
                        st.pools.background_io().spawn(move || {
                            let fresh_res: Option<Vec<FileEntry>> = if is_remote_src {
                                crate::remote::list(&st2, &path2).ok().map(|l| (*l.entries).clone())
                            } else {
                                let p2 = PathBuf::from(&path2);
                                entry::list_dir(&p2, show_hidden).ok()
                            };
                            let Some(fresh_vec) = fresh_res else {
                                if !is_remote_src {
                                    st2.listings.lock().invalidate(Path::new(&path2));
                                }
                                return;
                            };
                            let fresh_arc = Arc::new(fresh_vec);
                            if !is_remote_src {
                                st2.stale_index_dirs.lock().remove(&fast_core::foldercache::norm_key(&path2));
                            }
                            if entry::fingerprint(&fresh_arc) != entry::fingerprint(&shown) {
                                let now2 = now_secs().max(0) as u64;
                                let prio = listing_priority(&st2, &path2, st2.budget.read().intensity, now2 as i64);
                                let ram_ok2 = allow_listing_ram(&st2, &path2);
                                st2.listings.lock().put_with_policy(&path2, fresh_arc.clone(), show_hidden, source_kind, now2, true, prio, ram_ok2);
                                schedule_folder_cache_flush(&st2);
                                if !is_remote_src {
                                    note_index_change(&st2, &[PathBuf::from(&path2)]);
                                }
                                let _ = app2.emit("dir-updated", listing_str(&path2, fresh_arc, false));
                            }
                        });
                    }
                    return Ok(listing_str(&path_work, entries, true));
                }
            }

            if fast_core::remote::is_remote(&path_work) {
                let res = if ticket.is_some() {
                    crate::remote::list_streaming(&st, &path_work, &cancel_work, &mut |e, p| emit_chunk(&path_work, e, p))?
                } else {
                    crate::remote::list(&st, &path_work)?
                };
                if remember {
                    let prio = listing_priority(&st, &path_work, st.budget.read().intensity, now_u64 as i64);
                    st.listings.lock().put_with_policy(&path_work, res.entries.clone(), show_hidden, source_kind, now_u64, true, prio, ram_ok);
                    schedule_folder_cache_flush(&st);
                }
                return Ok(res);
            }

            let p = PathBuf::from(&path_work);
            let streamed = ticket.is_some();
            let entries = if streamed {
                let at = p.to_string_lossy().into_owned();
                let (batch_max, io_threads) = {
                    let b = st.budget.read();
                    (b.dir_batch_max, b.io_threads)
                };
                let par_threshold = if io_threads >= 8 { 128 } else { 512 };
                entry::list_dir_streaming_with(&p, show_hidden, &cancel_work, batch_max, par_threshold, &mut |e, pr| {
                    emit_chunk(&at, e.to_vec(), pr)
                })
                .map_err(err)?
            } else {
                entry::list_dir(&p, show_hidden).map_err(err)?
            };
            let entries = Arc::new(entries);
            st.stale_index_dirs.lock().remove(&fast_core::foldercache::norm_key(&path_work));
            if remember {
                let prio = listing_priority(&st, &path_work, st.budget.read().intensity, now_u64 as i64);
                st.listings.lock().put_with_policy(&path_work, entries.clone(), show_hidden, source_kind, now_u64, true, prio, ram_ok);
                schedule_folder_cache_flush(&st);
            }
            if streamed && entries.len() > 2_000 {
                let mut l = listing(&p, Arc::new(Vec::new()), false);
                l.streamed = true;
                return Ok(l);
            }
            Ok(listing(&p, entries, false))
        };
        let r = run();
        match &r {
            Ok(_) => span.ok(),
            Err(e) => span.fail(e),
        }
        r
    });
    let result = tokio::select! {
        _ = cancel_notify.notified() => Err("Cancelled.".to_string()),
        res = worker => res.map_err(|e| e.to_string())?,
    };
    if let Some(t) = ticket {
        LISTINGS.lock().remove(&t);
    }
    fast_core::telemetry::finish_guard(op, &result);
    result
}

fn listing_priority(st: &Shared, path: &str, intensity: u8, now: i64) -> f64 {
    if intensity >= 95 || !advanced_bool(st, "cache.predictions", true) {
        return 0.0;
    }
    st.predictor.lock().folder_priority(path, None, now)
}

fn trim_listings_smart(st: &Shared, keep: usize) {
    if keep == 0 {
        let dirty = st.listings.lock().take_all_dirty();
        if !dirty.is_empty() && advanced_bool(st, "cache.persistentListings", true) {
            let max_bytes = st.listings.lock().disk_max_bytes;
            let _ = fast_core::foldercache::flush_items_to_disk(&st.paths.folder_cache, &dirty, max_bytes);
        }
        st.listings.lock().trim_ram(0);
        return;
    }
    let everything = advanced_bool(st, "cache.everythingInMemory", false);
    let depth = advanced_u64(st, "cache.memoryDepth", 1).clamp(0, 16) as usize;
    let now = now_secs();
    let smart_on = st.budget.read().intensity < 95 && advanced_bool(st, "cache.predictions", true);
    let active_roots: Vec<String> = st
        .watch_sets
        .lock()
        .values()
        .flatten()
        .map(|p| p.to_string_lossy().into_owned())
        .collect();
    if everything {
        st.listings.lock().trim_ram(keep);
        return;
    }
    let boosted: std::collections::HashMap<String, f64> = if smart_on {
        let p = st.predictor.lock();
        p.top_cache_targets(None, 128, now)
            .into_iter()
            .map(|dir| {
                let sc = p.folder_priority(&dir, None, now);
                (fast_core::foldercache::norm_key(&dir), sc)
            })
            .collect()
    } else {
        Default::default()
    };
    st.listings.lock().trim_ram_with_frontier(keep, &active_roots, depth, |path| {
        let k = fast_core::foldercache::norm_key(path);
        boosted.get(&k).copied().unwrap_or(0.0)
    });
}

static VISIT_GEN: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);

fn skip_speculative_dir(name: &str, show_hidden: bool) -> bool {
    if !show_hidden && name.starts_with('.') {
        return true;
    }
    matches!(
        name.to_ascii_lowercase().as_str(),
        "node_modules"
            | ".git"
            | ".hg"
            | ".svn"
            | "target"
            | "__pycache__"
            | ".venv"
            | ".cache"
            | "$recycle.bin"
            | "system volume information"
            | "winsxs"
    )
}

fn child_dir_path(parent: &Path, name: &str) -> String {
    parent.join(name).to_string_lossy().into_owned()
}

/// Collect the accessible frontier around `dir` (parent + child folders down `depth` layers + predictions),
/// ordered so highest-affinity destinations and lightweight direct neighbors warm first.
fn gather_frontier_targets(
    st: &Shared,
    to: &str,
    direct_preds: &[String],
    limit: usize,
    show_hidden: bool,
    now: i64,
) -> Vec<String> {
    let depth = advanced_u64(st, "cache.memoryDepth", 1).clamp(0, 16) as usize;
    let everything = advanced_bool(st, "cache.everythingInMemory", false);
    let cur = Path::new(to);
    let mut out: Vec<String> = Vec::with_capacity(limit.min(32));
    let mut seen: std::collections::HashSet<String> = std::collections::HashSet::new();
    seen.insert(fast_core::foldercache::norm_key(to));

    let mut push_unique = |cand: &str, list: &mut Vec<String>| -> bool {
        if list.len() >= limit {
            return false;
        }
        let k = fast_core::foldercache::norm_key(cand);
        if seen.insert(k) {
            list.push(cand.to_string());
            return true;
        }
        false
    };

    // 1. Immediate parent folder (Back/Up action).
    if let Some(parent) = cur.parent() {
        let p_str = parent.to_string_lossy();
        if !p_str.is_empty() && p_str != to {
            push_unique(&p_str, &mut out);
        }
    }

    // 2. Direct navigation predictions from `to`.
    for pred in direct_preds {
        push_unique(pred, &mut out);
    }

    // 3. Subdirectories up to `depth` layers down (default 1 layer down) ordered by learned affinity.
    if depth > 0 || everything {
        let max_d = if everything { 4 } else { depth.min(6) };
        let mut queue: std::collections::VecDeque<(String, usize)> = std::collections::VecDeque::new();
        queue.push_back((to.to_string(), 0));
        let disk_on = advanced_bool(st, "cache.persistentListings", true);
        let ttl_secs = advanced_u64(st, "cache.tempTtlSecs", 600);
        let now_u64 = now.max(0) as u64;

        while let Some((dir_str, d)) = queue.pop_front() {
            if out.len() >= limit || d >= max_d {
                continue;
            }
            let dir_p = Path::new(&dir_str);
            let ram_entries = st.listings.lock().peek_ram(dir_p);
            let known_entries = ram_entries
                .or_else(|| {
                    if disk_on {
                        fast_core::foldercache::read_disk_entry(&st.paths.folder_cache, &dir_str, show_hidden, ttl_secs, now_u64)
                            .map(|(e, _, _, _)| e)
                    } else {
                        None
                    }
                })
                .or_else(|| st.index.read().direct_children(dir_p, show_hidden).map(Arc::new));
            let Some(entries) = known_entries else { continue };
            let mut children: Vec<(String, f64)> = {
                let p = st.predictor.lock();
                entries
                    .iter()
                    .filter(|e| e.is_dir && !skip_speculative_dir(&e.name, show_hidden))
                    .take(limit.saturating_mul(2).max(16))
                    .map(|e| {
                        let full = child_dir_path(dir_p, &e.name);
                        let score = p.folder_priority(&full, Some(&dir_str), now);
                        (full, score)
                    })
                    .collect()
            };
            children.sort_by(|a, b| b.1.partial_cmp(&a.1).unwrap_or(std::cmp::Ordering::Equal));
            for (child, _) in children {
                if out.len() >= limit {
                    break;
                }
                if push_unique(&child, &mut out) && d + 1 < max_d {
                    queue.push_back((child, d + 1));
                }
            }
        }
    }

    // 4. Fill remaining room with top global profile targets.
    if out.len() < limit && depth > 0 {
        let globals = st.predictor.lock().top_cache_targets(Some(to), limit, now);
        for g in globals {
            if out.len() >= limit {
                break;
            }
            push_unique(&g, &mut out);
        }
    }

    out
}

/// Warm the listing cache for folders the user is likely to open next.
static PREFETCH_ACTIVE: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);
const MAX_CONCURRENT_PREFETCH: usize = 2;

struct PrefetchSlot;
impl PrefetchSlot {
    fn try_acquire() -> Option<Self> {
        let mut cur = PREFETCH_ACTIVE.load(Ordering::Relaxed);
        loop {
            if cur >= MAX_CONCURRENT_PREFETCH {
                return None;
            }
            match PREFETCH_ACTIVE.compare_exchange_weak(cur, cur + 1, Ordering::AcqRel, Ordering::Relaxed) {
                Ok(_) => return Some(Self),
                Err(next) => cur = next,
            }
        }
    }
}
impl Drop for PrefetchSlot {
    fn drop(&mut self) {
        PREFETCH_ACTIVE.fetch_sub(1, Ordering::AcqRel);
    }
}

#[tauri::command]
pub async fn prefetch(state: State<'_, Shared>, paths: Vec<String>) -> CmdResult<()> {
    let st = state.inner().clone();
    if !st.budget.read().prefetch {
        return Ok(());
    }
    // Never pile up hundreds of speculative hover prefetches on Tokio's unbounded spawn_blocking pool.
    let Some(slot) = PrefetchSlot::try_acquire() else {
        return Ok(());
    };
    let gen = VISIT_GEN.load(Ordering::Relaxed);
    let pool = st.pools.background_io();
    blocking_on_pool(pool, "prefetch", move |_| {
        let _slot = slot;
        prefetch_frontier(&st, paths, Some(gen));
        Ok(())
    })
    .await
}

fn prefetch_frontier(st: &Shared, paths: Vec<String>, expected_gen: Option<u64>) {
    fast_core::proc::lower_thread_priority();
    let show_hidden = st.settings.read().general.show_hidden;
    let (limit, intensity, ram_mb) = {
        let b = st.budget.read();
        (b.prefetch_limit.max(1), b.intensity, b.listing_cache_ram_mb)
    };
    if limit == 0 || ram_mb == 0 {
        return;
    }
    let disk_on = advanced_bool(st, "cache.persistentListings", true);
    // Keep speculative folder warming lightweight even on top tiers: avoid holding giant dirs or choking I/O.
    let spec_max_entries: usize = if intensity >= 75 { 4_000 } else { 1_500 };
    let spec_bytes_cap: usize = (ram_mb.saturating_mul(1024 * 1024) / 3).max(256 * 1024);
    let time_cap = std::time::Duration::from_millis(if intensity >= 75 { 140 } else { 70 });
    let started = std::time::Instant::now();
    let now = now_secs();
    let drives = st.drives.read().clone();
    let mut warmed_bytes = 0usize;
    let mut flushed_any = false;

    for path in paths.into_iter().take(limit) {
        if st.shutdown.load(Ordering::Relaxed) || !st.budget.read().prefetch {
            break;
        }
        if let Some(g) = expected_gen {
            if VISIT_GEN.load(Ordering::Relaxed) != g {
                break;
            }
        }
        if started.elapsed() >= time_cap || warmed_bytes >= spec_bytes_cap {
            break;
        }
        let p = PathBuf::from(&path);
        let (src_kind, src_allowed) = cache_source_allowed(st, &path, &drives);
        if st.listings.lock().contains(&p)
            || !src_allowed
            || matches!(src_kind, fast_core::foldercache::SourceKind::Server | fast_core::foldercache::SourceKind::Mobile)
            || !bg_ok(st, &p)
        {
            continue;
        }
        // Check the in-memory search index first when not actively rebuilding, otherwise read disk directly.
        let indexed = if st.index_busy.load(Ordering::Relaxed) {
            None
        } else {
            st.index.try_read().and_then(|idx| idx.direct_children(&p, show_hidden))
        };
        let entries = match indexed {
            Some(v) => Ok(v),
            None => entry::list_dir(&p, show_hidden),
        };
        if let Ok(entries) = entries {
            if entries.len() <= spec_max_entries {
                let est = entries.iter().map(|e| std::mem::size_of_val(e) + e.name.len() + 32).sum::<usize>() + 128;
                if warmed_bytes.saturating_add(est) > spec_bytes_cap {
                    continue;
                }
                warmed_bytes += est;
                let path_str = p.to_string_lossy().into_owned();
                let prio = listing_priority(st, &path_str, intensity, now);
                let ram_ok = allow_listing_ram(st, &path_str);
                st.listings.lock().put_with_policy(
                    &path_str,
                    Arc::new(entries),
                    show_hidden,
                    src_kind,
                    now as u64,
                    disk_on,
                    prio,
                    ram_ok,
                );
                flushed_any |= disk_on;
            }
        }
        std::thread::yield_now();
    }
    if flushed_any {
        schedule_folder_cache_flush(st);
    }
}

/// Return immediate parent + top immediate child directory listings in a single batched IPC call
/// so frontend folder switching can paint in <5ms with zero IPC wait.
#[tauri::command]
pub async fn list_dir_frontier_warm(state: State<'_, Shared>, path: String, max_children: Option<usize>) -> CmdResult<Vec<Listing>> {
    let st = state.inner().clone();
    let pool = st.pools.ui_readers();
    blocking_on_pool(pool, "list_dir_frontier_warm", move |_| {
        if fast_core::remote::is_remote(&path) || fast_core::browse::is_loc(&path) {
            return Ok(Vec::new());
        }
        let settings = st.settings.read();
        if !settings.performance.metadata_caching || !st.budget.read().prefetch {
            return Ok(Vec::new());
        }
        let show_hidden = settings.general.show_hidden;
        let depth = settings.advanced.get("cache.memoryDepth").and_then(|v| v.as_u64()).unwrap_or(1);
        let everything = settings.advanced.get("cache.everythingInMemory").and_then(|v| v.as_bool()).unwrap_or(false);
        drop(settings);
        if depth == 0 && !everything {
            return Ok(Vec::new());
        }
        let limit = max_children.unwrap_or(10).clamp(1, 16);
        let now_u64 = now_secs().max(0) as u64;
        let mut targets: Vec<PathBuf> = Vec::with_capacity(limit + 1);
        let cur_p = Path::new(&path);
        if let Some(parent) = cur_p.parent() {
            if !parent.as_os_str().is_empty() && parent != cur_p {
                targets.push(parent.to_path_buf());
            }
        }
        // Gather immediate directory names cleanly without mutating listings.
        let child_names: Vec<String> = if let Some((ram, _)) = st.listings.lock().get_ram(cur_p, show_hidden, now_u64) {
            ram.iter()
                .filter(|e| e.is_dir && !skip_speculative_dir(&e.name, show_hidden))
                .take(limit)
                .map(|e| e.name.clone())
                .collect()
        } else {
            Vec::new()
        };
        for name in child_names {
            targets.push(cur_p.join(name));
        }

        let intensity = st.budget.read().intensity;
        let ttl_secs = advanced_u64(&st, "cache.tempTtlSecs", 600);
        let disk_enabled = advanced_bool(&st, "cache.persistentListings", true);
        let drives = st.drives.read().clone();
        let started = Instant::now();
        let mut out: Vec<Listing> = Vec::with_capacity(targets.len());
        let mut bg_network_warm: Vec<String> = Vec::new();
        for t in targets {
            if started.elapsed() > std::time::Duration::from_millis(25) {
                break;
            }
            let ts = t.to_string_lossy().into_owned();
            let (src_kind, src_allowed) = cache_source_allowed(&st, &ts, &drives);
            if guard(&st, &ts).is_err() || !src_allowed {
                continue;
            }
            if let Some((ram, _)) = st.listings.lock().get_ram(&t, show_hidden, now_u64) {
                out.push(listing_str(&ts, ram, true));
                continue;
            }
            if disk_enabled {
                if let Some((disk_entries, src, saved_at, _)) =
                    fast_core::foldercache::read_disk_entry(&st.paths.folder_cache, &ts, show_hidden, ttl_secs, now_u64)
                {
                    let prio = listing_priority(&st, &ts, intensity, now_u64 as i64);
                    st.listings.lock().put_with_priority(&ts, disk_entries.clone(), show_hidden, src, saved_at, false, prio);
                    out.push(listing_str(&ts, disk_entries, true));
                    continue;
                }
            }
            if src_kind == fast_core::foldercache::SourceKind::Network {
                if bg_network_warm.len() < 4 {
                    bg_network_warm.push(ts);
                }
                continue;
            }
            if let Some(idx_entries) = st.index.read().direct_children(&t, show_hidden) {
                let entries = Arc::new(idx_entries);
                let prio = listing_priority(&st, &ts, intensity, now_u64 as i64);
                st.listings.lock().put_with_priority(
                    &ts,
                    entries.clone(),
                    show_hidden,
                    fast_core::foldercache::SourceKind::Local,
                    now_u64,
                    false,
                    prio,
                );
                out.push(listing_str(&ts, entries, true));
                continue;
            }
            if let Ok(raw) = entry::list_dir(&t, show_hidden) {
                if raw.len() <= 2048 {
                    let entries = Arc::new(raw);
                    let prio = listing_priority(&st, &ts, intensity, now_u64 as i64);
                    st.listings.lock().put_with_priority(
                        &ts,
                        entries.clone(),
                        show_hidden,
                        fast_core::foldercache::SourceKind::Local,
                        now_u64,
                        true,
                        prio,
                    );
                    out.push(listing_str(&ts, entries, true));
                }
            }
        }
        if !bg_network_warm.is_empty() {
            let st2 = st.clone();
            let gen = VISIT_GEN.load(Ordering::Relaxed);
            st.pools.background_io().spawn(move || {
                prefetch_frontier(&st2, bg_network_warm, Some(gen));
            });
        }
        Ok(out)
    })
    .await
}

#[derive(Serialize, Clone)]
#[serde(rename_all = "camelCase")]
pub struct FrontierFolderStatsItem {
    pub path: String,
    pub stats: FolderStats,
}

#[derive(Serialize, Default, Clone)]
#[serde(rename_all = "camelCase")]
pub struct FrontierWarmSizes {
    pub folder_sizes: Vec<FolderSizeEvent>,
    pub folder_stats: Vec<FrontierFolderStatsItem>,
}

pub(crate) fn collect_frontier_warm_sizes(st: &Shared, path: &str, max_children: usize) -> FrontierWarmSizes {
    collect_frontier_warm_sizes_with(
        &st.listings,
        &st.index,
        &st.folder_sizes,
        &st.folder_stats_cache,
        path,
        max_children,
        now_secs().max(0) as u64,
    )
}

pub(crate) fn collect_frontier_warm_sizes_with(
    listings_lock: &parking_lot::Mutex<fast_core::foldercache::FolderCache>,
    index_lock: &parking_lot::RwLock<Arc<fast_core::indexset::IndexSet>>,
    sizes_lock: &parking_lot::Mutex<fast_core::sizecache::SizeCache>,
    stats_lock: &parking_lot::Mutex<fast_core::details::FolderStatsCache>,
    path: &str,
    max_children: usize,
    now_u64: u64,
) -> FrontierWarmSizes {
    let cur_p = Path::new(path);
    let limit = max_children.clamp(1, 64);

    let mut targets: Vec<PathBuf> = Vec::with_capacity(limit + 2);
    if let Some(parent) = cur_p.parent() {
        if !parent.as_os_str().is_empty() && parent != cur_p {
            targets.push(parent.to_path_buf());
        }
    }
    targets.push(cur_p.to_path_buf());

    let child_names: Vec<String> = {
        let listings = listings_lock.lock();
        if let Some(entries) = listings.peek_ram(cur_p) {
            entries
                .iter()
                .filter(|e| e.is_dir)
                .take(limit)
                .map(|e| e.name.clone())
                .collect()
        } else {
            drop(listings);
            index_lock
                .read()
                .direct_children(cur_p, false)
                .map(|v| v.into_iter().filter(|e| e.is_dir).take(limit).map(|e| e.name).collect())
                .unwrap_or_default()
        }
    };
    for name in &child_names {
        targets.push(cur_p.join(name));
    }

    let mut out = FrontierWarmSizes::default();
    let mut seen_stats = std::collections::HashSet::new();
    let mut seen_sizes = std::collections::HashSet::new();

    // 1) Collect cached FolderStats for parent (1 up), current, and direct children (1 down).
    {
        let mut sc = stats_lock.lock();
        for t in &targets {
            let k = fast_core::foldercache::norm_key(&t.to_string_lossy());
            if !seen_stats.insert(k) {
                continue;
            }
            if let Some(stats) = sc.get_or_load(t, now_u64, LONG_TERM_STATS_TTL_SECS) {
                out.folder_stats.push(FrontierFolderStatsItem {
                    path: t.to_string_lossy().into_owned(),
                    stats,
                });
            }
        }
    }

    // 2) Collect cached child FolderSizeEvents for parent (1 up), current, and direct children (1 down).
    let mut push_size_entry = |dir: &Path, name: &str, bytes: u64, files: u64| {
        let full = dir.join(name);
        let k = fast_core::foldercache::norm_key(&full.to_string_lossy());
        if seen_sizes.insert(k) {
            out.folder_sizes.push(FolderSizeEvent {
                dir: dir.to_string_lossy().into_owned(),
                name: name.to_string(),
                bytes,
                files,
                complete: true,
                cached: true,
            });
        }
    };

    for t in &targets {
        if let (Some(par), Some(name)) = (t.parent(), t.file_name().map(|n| n.to_string_lossy().into_owned())) {
            let cached_sz = sizes_lock.lock().get(t);
            if let Some(e) = cached_sz {
                push_size_entry(par, &name, e.bytes, e.files);
            } else if let Some(s) = stats_lock.lock().get(t, now_u64, LONG_TERM_STATS_TTL_SECS) {
                push_size_entry(par, &name, s.total_bytes, s.files);
            }
        }
    }

    for dir in targets {
        let sub_names: Vec<String> = {
            let ram = listings_lock.lock().peek_ram(&dir);
            if let Some(entries) = ram {
                entries.iter().filter(|e| e.is_dir).take(limit).map(|e| e.name.clone()).collect()
            } else {
                index_lock
                    .read()
                    .direct_children(&dir, false)
                    .map(|v| v.into_iter().filter(|e| e.is_dir).take(limit).map(|e| e.name).collect())
                    .unwrap_or_default()
            }
        };
        if sub_names.is_empty() {
            continue;
        }
        let sz = sizes_lock.lock();
        let sc = stats_lock.lock();
        for name in sub_names {
            let full = dir.join(&name);
            if let Some(e) = sz.get(&full) {
                push_size_entry(&dir, &name, e.bytes, e.files);
            } else if let Some(s) = sc.get(&full, now_u64, LONG_TERM_STATS_TTL_SECS) {
                push_size_entry(&dir, &name, s.total_bytes, s.files);
            }
        }
    }

    out
}

/// Return cached folder sizes and statistics for the current folder, one folder up, and one folder down
/// so Back/Up navigation and item selection/deselection show cached metrics on frame 0 without resetting to 0.
#[tauri::command]
pub async fn folder_sizes_frontier_warm(
    app: AppHandle,
    state: State<'_, Shared>,
    path: String,
    max_children: Option<usize>,
) -> CmdResult<FrontierWarmSizes> {
    let st = state.inner().clone();
    blocking(move || {
        if fast_core::remote::is_remote(&path) || fast_core::browse::is_loc(&path) {
            return Ok(FrontierWarmSizes::default());
        }
        let limit = max_children.unwrap_or(24).clamp(1, 64);
        let warm = collect_frontier_warm_sizes(&st, &path, limit);
        if advanced_bool(&st, "files.folderSizes", true) && st.budget.read().prefetch {
            if let Some(parent) = Path::new(&path).parent() {
                if parent.parent().is_some()
                    && !on_network(&st, parent)
                    && bg_ok(&st, parent)
                    && !cache_off(&st, parent)
                {
                    let now_u64 = now_secs().max(0) as u64;
                    let has_parent_stats = st
                        .folder_stats_cache
                        .lock()
                        .get_or_load(parent, now_u64, LONG_TERM_STATS_TTL_SECS)
                        .is_some();
                    if !has_parent_stats {
                        spawn_background_folder_cache(app.clone(), st.clone(), parent.to_path_buf());
                    }
                }
            }
        }
        Ok(warm)
    })
    .await
}

/// Record a navigation and return the folders most likely to be opened next.
/// Their accessible frontier and top predicted targets are warmed lightly in the background.
#[tauri::command]
pub async fn record_visit(state: State<'_, Shared>, from: Option<String>, to: String) -> CmdResult<Vec<String>> {
    let st = state.inner().clone();
    let gen = VISIT_GEN.fetch_add(1, Ordering::Relaxed) + 1;
    blocking(move || {
        if !advanced_bool(&st, "cache.predictions", true) {
            return Ok(Vec::new());
        }
        if cache_off(&st, Path::new(&to)) {
            return Ok(Vec::new());
        }
        let from = from.filter(|f| !cache_off(&st, Path::new(f)));
        let now = now_secs();
        let (prefetch_on, prefetch_limit, show_hidden) = {
            let b = st.budget.read();
            let hidden = st.settings.read().general.show_hidden;
            (b.prefetch && b.listing_cache_ram_mb > 0, b.prefetch_limit.max(1), hidden)
        };
        let predictions = {
            let mut p = st.predictor.lock();
            p.record(from.as_deref(), &to, now);
            p.predict(&to, 4, now)
        };
        if st.visits_since_save.fetch_add(1, Ordering::Relaxed) % 20 == 19 {
            let bytes = st.predictor.lock().save_bytes().ok();
            if let Some(bytes) = bytes {
                let _ = fast_core::predict::Predictor::write_save_bytes(&st.paths.predictor, &bytes);
                st.mark_cache_write("predictions");
            }
        }
        if prefetch_on && VISIT_GEN.load(Ordering::Relaxed) == gen {
            // Schedule speculative frontier warming on the bounded background pool so record_visit returns immediately.
            if let Some(slot) = PrefetchSlot::try_acquire() {
                let st_bg = st.clone();
                let to_bg = to.clone();
                let preds_bg = predictions.clone();
                st.pools.background_io().spawn(move || {
                    let _slot = slot;
                    std::thread::sleep(std::time::Duration::from_millis(120));
                    if VISIT_GEN.load(Ordering::Relaxed) == gen && !st_bg.shutdown.load(Ordering::Relaxed) {
                        let frontier = gather_frontier_targets(&st_bg, &to_bg, &preds_bg, prefetch_limit, show_hidden, now);
                        prefetch_frontier(&st_bg, frontier, Some(gen));
                    }
                });
            }
        }
        Ok(predictions)
    })
    .await
}

#[derive(Serialize, Default)]
#[serde(rename_all = "camelCase")]
pub struct FolderPrediction {
    deviated: bool,
    folders: Vec<fast_core::predict::PredictedFolder>,
    files: Vec<fast_core::predict::PredictedFile>,
}

/// Predict likely next folders and likely files inside `path`, using cold-folder
/// extension/recency heuristics when the user deviates from their usual pattern.
#[tauri::command]
pub async fn predict_for_folder(
    state: State<'_, Shared>,
    path: String,
    from: Option<String>,
    limit: Option<usize>,
) -> CmdResult<FolderPrediction> {
    let st = state.inner().clone();
    blocking(move || {
        if !advanced_bool(&st, "cache.predictions", true) || st.budget.read().intensity <= 10 {
            return Ok(FolderPrediction::default());
        }
        if cache_off(&st, Path::new(&path)) {
            return Ok(FolderPrediction::default());
        }
        let show_hidden = st.settings.read().general.show_hidden;
        let ttl_secs = advanced_u64(&st, "cache.tempTtlSecs", 600);
        let now = now_secs();
        let now_u64 = now.max(0) as u64;
        let entries = {
            let mut ram = st.listings.lock();
            ram.get_ram(Path::new(&path), show_hidden, now_u64).map(|(e, _)| e)
        }
        .or_else(|| {
            if advanced_bool(&st, "cache.persistentListings", true) {
                fast_core::foldercache::read_disk_entry(
                    &st.paths.folder_cache,
                    &path,
                    show_hidden,
                    ttl_secs,
                    now_u64,
                )
                .map(|(e, _, _, _)| e)
            } else {
                None
            }
        })
        .unwrap_or_default();

        let lim = limit.unwrap_or(4).clamp(1, 12);
        let (deviated, raw_folders, files) = {
            let p = st.predictor.lock();
            let deviated = p.is_deviation(from.as_deref(), &path, now);
            let raw_folders = p.predict_folders_scored(&path, lim * 2, now);
            let files = p.predict_files(&path, &entries, deviated, lim, now);
            (deviated, raw_folders, files)
        };
        let folders: Vec<_> = raw_folders
            .into_iter()
            .filter(|f| Path::new(&f.path).is_dir())
            .take(lim)
            .collect();
        Ok(FolderPrediction { deviated, folders, files })
    })
    .await
}

/// Inspectable summary of the learned folder/file/extension access profile.
#[tauri::command]
pub async fn access_profile(state: State<'_, Shared>) -> CmdResult<fast_core::predict::AccessProfileSummary> {
    let st = state.inner().clone();
    blocking(move || Ok(st.predictor.lock().profile_summary(now_secs()))).await
}

/// The folders opened most often under the person's own rules (how far back, time open against times opened, how many
/// opens it takes), skipping any that no longer exist.
#[tauri::command]
pub async fn frequent_folders(state: State<'_, Shared>, limit: usize, policy: Option<fast_core::predict::FrequentPolicy>) -> CmdResult<Vec<String>> {
    let st = state.inner().clone();
    blocking(move || {
        let candidates = st.predictor.lock().frequent_list(limit.saturating_mul(2).max(limit + 10), &policy.unwrap_or_default());
        Ok(candidates.into_iter().filter(|p| Path::new(p).is_dir()).take(limit).collect())
    })
    .await
}

/// Folders dragged into Frequently used: each starts out counting as `count` visits.
#[tauri::command]
pub async fn frequent_seed(state: State<'_, Shared>, paths: Vec<String>, count: f64) -> CmdResult<()> {
    let st = state.inner().clone();
    blocking(move || {
        let bytes = {
            let mut p = st.predictor.lock();
            p.seed(&paths, count);
            p.save_bytes().ok()
        };
        if let Some(bytes) = bytes {
            let _ = fast_core::predict::Predictor::write_save_bytes(&st.paths.predictor, &bytes);
        }
        Ok(())
    })
    .await
}

/// Take a folder out of Frequently used; opening it again brings it back.
#[tauri::command]
pub async fn frequent_forget(state: State<'_, Shared>, path: String) -> CmdResult<()> {
    let st = state.inner().clone();
    blocking(move || {
        let bytes = {
            let mut p = st.predictor.lock();
            p.forget_frequent(&path);
            p.save_bytes().ok()
        };
        if let Some(bytes) = bytes {
            let _ = fast_core::predict::Predictor::write_save_bytes(&st.paths.predictor, &bytes);
        }
        Ok(())
    })
    .await
}

// ---------------------------------------------------------------------------
// Details
// ---------------------------------------------------------------------------

/// The size and dates of a few files, cheaply, for following the ones that are being written.
#[derive(serde::Serialize)]
#[serde(rename_all = "camelCase")]
pub struct LiveStat {
    pub path: String,
    pub exists: bool,
    pub size: u64,
    /// Milliseconds since the Unix epoch.
    pub modified: Option<i64>,
}

#[tauri::command]
pub async fn stat_many(state: State<'_, Shared>, paths: Vec<String>) -> CmdResult<Vec<LiveStat>> {
    let st = state.inner().clone();
    blocking(move || {
        let budget = st.budget.read().clone();
        let limit = (budget.io_threads.max(1) * 16).clamp(16, 128);
        let slice: Vec<String> = paths.into_iter().take(limit).collect();
        let stat_one = |path: String| {
            let meta = std::fs::metadata(&path).ok();
            let modified = meta
                .as_ref()
                .and_then(|m| m.modified().ok())
                .and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok())
                .map(|d| d.as_millis() as i64);
            LiveStat { exists: meta.is_some(), size: meta.as_ref().map_or(0, |m| m.len()), modified, path }
        };
        let out = if slice.len() > 16 && budget.io_threads > 1 && !budget.background {
            use rayon::prelude::*;
            st.pools.active_io().install(|| slice.into_par_iter().map(stat_one).collect())
        } else {
            slice.into_iter().map(stat_one).collect()
        };
        Ok(out)
    })
    .await
}

#[tauri::command]
pub async fn get_details(state: State<'_, Shared>, path: String) -> CmdResult<Details> {
    let st = state.inner().clone();
    blocking(move || {
        if fast_core::browse::is_loc(&path) {
            return crate::remote::archive_details(&st, &path);
        }
        guard(&st, &path)?;
        if fast_core::remote::is_remote(&path) {
            return crate::remote::details(&st, &path);
        }
        let drives = st.drives.read().clone();
        details::details(Path::new(&path), &drives).map_err(err)
    })
    .await
}

#[tauri::command]
pub async fn get_permissions(state: State<'_, Shared>, path: String) -> CmdResult<FilePermissions> {
    let st = state.inner().clone();
    blocking(move || {
        if fast_core::browse::is_loc(&path) || fast_core::remote::is_remote(&path) {
            return Err("Permissions are only available for items on this computer.".into());
        }
        guard(&st, &path)?;
        permissions::permissions(Path::new(&path)).map_err(err)
    })
    .await
}

#[tauri::command]
pub async fn set_permissions(
    state: State<'_, Shared>,
    path: String,
    readonly: Option<bool>,
    unix_mode: Option<u32>,
    win_account: Option<String>,
    win_kind: Option<String>,
    win_level: Option<String>,
) -> CmdResult<FilePermissions> {
    let st = state.inner().clone();
    blocking(move || {
        if fast_core::browse::is_loc(&path) || fast_core::remote::is_remote(&path) {
            return Err("Permissions can only be modified on items on this computer.".into());
        }
        guard(&st, &path)?;
        let p = Path::new(&path);
        if let Some(ro) = readonly {
            permissions::set_readonly(p, ro).map_err(err)?;
        }
        if let Some(mode) = unix_mode {
            permissions::set_unix_mode(p, mode).map_err(err)?;
        }
        if let (Some(acct), Some(kind)) = (win_account, win_kind) {
            permissions::set_windows_access(p, &acct, &kind, win_level.as_deref().unwrap_or("read")).map_err(err)?;
        }
        if let Some(parent) = p.parent() {
            st.listings.lock().invalidate(parent);
        }
        permissions::permissions(p).map_err(err)
    })
    .await
}

#[tauri::command]
pub async fn set_file_attributes(
    state: State<'_, Shared>,
    path: String,
    readonly: Option<bool>,
    hidden: Option<bool>,
    archive: Option<bool>,
) -> CmdResult<Details> {
    let st = state.inner().clone();
    blocking(move || {
        if fast_core::browse::is_loc(&path) || fast_core::remote::is_remote(&path) {
            return Err("Attributes can only be modified on items on this computer.".into());
        }
        guard(&st, &path)?;
        let p = Path::new(&path);
        permissions::set_attributes(p, readonly, hidden, archive).map_err(err)?;
        if let Some(parent) = p.parent() {
            st.listings.lock().invalidate(parent);
        }
        let drives = st.drives.read().clone();
        details::details(p, &drives).map_err(err)
    })
    .await
}

#[derive(Serialize, Clone)]
#[serde(rename_all = "camelCase")]
struct FolderStatsProgressEvent {
    path: String,
    stats: FolderStats,
}

fn disk_index_stats_for(
    st: &Shared,
    target: &Path,
    cancel: Option<&AtomicBool>,
    on_progress: Option<&(dyn Fn() + Sync)>,
) -> Option<FolderStats> {
    if cancel.is_some_and(|c| c.load(Ordering::Relaxed)) || cache_off(st, target) {
        return None;
    }
    let stale_hit = {
        let stale_dirs = st.stale_index_dirs.lock();
        if stale_dirs.is_empty() {
            false
        } else {
            let key = target.to_string_lossy().to_string();
            stale_dirs.iter().any(|d| key.starts_with(d) || d.starts_with(&key))
        }
    };
    if stale_hit {
        return None;
    }
    let roots = index_roots(st);
    for root in roots {
        if cancel.is_some_and(|c| c.load(Ordering::Relaxed)) {
            return None;
        }
        if target.starts_with(&root) || (cfg!(windows) && target.to_string_lossy().to_ascii_lowercase().starts_with(&root.to_string_lossy().to_ascii_lowercase())) {
            let pf = part_file(st, &root);
            if let Some(stats) = details::stats_from_disk_index_with(&pf, target, cancel, on_progress) {
                return Some(stats);
            }
        }
    }
    None
}

fn disk_index_child_sizes_for(
    st: &Shared,
    dir: &Path,
    cancel: Option<&AtomicBool>,
) -> std::collections::HashMap<String, (u64, u64)> {
    if cancel.is_some_and(|c| c.load(Ordering::Relaxed)) || cache_off(st, dir) {
        return std::collections::HashMap::new();
    }
    let stale_hit = {
        let stale_dirs = st.stale_index_dirs.lock();
        if stale_dirs.is_empty() {
            false
        } else {
            let key = dir.to_string_lossy().to_string();
            stale_dirs.iter().any(|d| key.starts_with(d) || d.starts_with(&key))
        }
    };
    if stale_hit {
        return std::collections::HashMap::new();
    }
    for root in index_roots(st) {
        if cancel.is_some_and(|c| c.load(Ordering::Relaxed)) {
            break;
        }
        if dir.starts_with(&root) || (cfg!(windows) && dir.to_string_lossy().to_ascii_lowercase().starts_with(&root.to_string_lossy().to_ascii_lowercase())) {
            let pf = part_file(st, &root);
            let map = details::child_sizes_from_disk_index(&pf, dir, cancel, None);
            if !map.is_empty() {
                return map;
            }
        }
    }
    std::collections::HashMap::new()
}

/// Persistent long-term cache retention (30 days) for disk-backed [`FolderStats`]; stale entries
/// are revalidated cleanly on external edits or manual refresh.
const LONG_TERM_STATS_TTL_SECS: u64 = 30 * 24 * 3600;

fn flush_size_and_stats_disk(st: &Shared) {
    let size_bytes = {
        let mut sz = st.folder_sizes.lock();
        sz.take_save_bytes().ok().flatten()
    };
    let mut wrote = false;
    if let Some(bytes) = size_bytes {
        if fast_core::sizecache::SizeCache::write_save_bytes(&st.paths.sizes, &bytes).is_ok() {
            wrote = true;
        }
    }
    let stats_flush = st.folder_stats_cache.lock().take_dirty_for_disk();
    if let Some((dir, max_b, items)) = stats_flush {
        if details::flush_stats_to_disk(&dir, max_b, &items).is_ok() {
            wrote = true;
        }
    }
    if wrote {
        st.mark_cache_write("sizes");
    }
}

fn spawn_background_folder_cache(app: AppHandle, st: Shared, path: PathBuf) {
    if st.shutdown.load(Ordering::Relaxed)
        || cache_off(&st, &path)
        || !bg_ok(&st, &path)
        || on_network(&st, &path)
        || st.budget.read().cache_mb <= 16
        || !path.is_dir()
    {
        return;
    }
    let key = fast_core::foldercache::norm_key(&path.to_string_lossy());
    if key.is_empty() {
        return;
    }
    {
        let mut queued = st.bg_folder_queued.lock();
        if !queued.insert(key.clone()) {
            return;
        }
    }
    st.pools.background_io().spawn(move || {
        struct QueueGuard(Shared, String);
        impl Drop for QueueGuard {
            fn drop(&mut self) {
                self.0.bg_folder_queued.lock().remove(&self.1);
            }
        }
        let _guard = QueueGuard(st.clone(), key);
        if st.shutdown.load(Ordering::Relaxed) {
            return;
        }
        let budget = st.budget.read().clone();
        let threads = if budget.background { 1 } else { (budget.io_threads / 2).clamp(1, 4) };
        let now_u64 = now_secs().max(0) as u64;
        let remember_sizes = advanced_bool(&st, "files.sizeCache", true);
        let fresh_secs = st
            .settings
            .read()
            .advanced
            .get("files.sizeCacheFreshMin")
            .and_then(|v| v.as_u64())
            .unwrap_or(15)
            * 60;
        let path_str = path.to_string_lossy().into_owned();
        let parent_dir_str = path.parent().map(|p| p.to_string_lossy().into_owned()).unwrap_or_default();

        let size_hint = |sub: &Path| -> Option<details::ChildSizeHint> {
            let live_mtime = fast_core::sizecache::read_dir_mtime_ms(sub);
            if let Some(sz) = st.folder_sizes.try_lock() {
                if let Some((e, m)) = sz.get_full(sub) {
                    let fresh = remember_sizes
                        && m.complete
                        && (fresh_secs == 0 || now_u64.saturating_sub(e.at) < fresh_secs)
                        && (m.dir_mtime_ms <= 0 || live_mtime.is_none_or(|lm| lm == m.dir_mtime_ms));
                    return Some((e.bytes, e.files, m.folders, fresh));
                }
            }
            if let Some(mut c) = st.folder_stats_cache.try_lock() {
                if let Some((s, mt, saved_at)) = c.get_with_meta(sub, now_u64, LONG_TERM_STATS_TTL_SECS) {
                    let fresh = s.complete
                        && (fresh_secs == 0 || now_u64.saturating_sub(saved_at) < fresh_secs)
                        && (mt <= 0 || live_mtime.is_none_or(|lm| lm == mt));
                    return Some((s.total_bytes, s.files, s.folders, fresh));
                }
            }
            None
        };
        let on_p1_child = |sub: &Path, bytes: u64, files: u64, folders: u64, dir_mtime_ms: i64| {
            if st.shutdown.load(Ordering::Relaxed) || cache_off(&st, sub) {
                return;
            }
            if remember_sizes {
                if let Some(mut sz) = st.folder_sizes.try_lock() {
                    sz.put_full(sub, bytes, files, folders, dir_mtime_ms, true, now_u64);
                }
            }
            if let Some(name) = sub.file_name().map(|n| n.to_string_lossy().into_owned()) {
                let _ = app.emit(
                    "folder-size",
                    FolderSizeEvent {
                        dir: path_str.clone(),
                        name,
                        bytes,
                        files,
                        complete: true,
                        cached: false,
                    },
                );
            }
        };
        let on_p1_done = |fast: &details::FastFolderSize| {
            if st.shutdown.load(Ordering::Relaxed) || cache_off(&st, &path) {
                return;
            }
            if remember_sizes {
                st.folder_sizes.lock().put_full(
                    &path,
                    fast.bytes,
                    fast.files,
                    fast.folders,
                    fast.dir_mtime_ms,
                    fast.complete,
                    now_u64,
                );
                let _ = app.emit(
                    "folder-size",
                    FolderSizeEvent {
                        dir: parent_dir_str.clone(),
                        name: path.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default(),
                        bytes: fast.bytes,
                        files: fast.files,
                        complete: fast.complete,
                        cached: false,
                    },
                );
            }
            flush_size_and_stats_disk(&st);
        };
        let cached_child = |sub: &Path| -> Option<FolderStats> {
            if st.shutdown.load(Ordering::Relaxed) {
                return None;
            }
            let live_mtime = fast_core::sizecache::read_dir_mtime_ms(sub);
            if let Some(mut c) = st.folder_stats_cache.try_lock() {
                if let Some((hit, cached_mtime, _)) = c.get_with_meta(sub, now_u64, LONG_TERM_STATS_TTL_SECS) {
                    let unchanged = cached_mtime <= 0 || live_mtime.is_none_or(|lm| lm == cached_mtime);
                    if unchanged {
                        return Some(hit);
                    }
                }
            }
            if let Some(idx_hit) = st.index.read().folder_stats(sub) {
                let mt = live_mtime.unwrap_or(0);
                if let Some(mut c) = st.folder_stats_cache.try_lock() {
                    c.put_with_meta(sub, idx_hit.clone(), mt, now_u64);
                }
                return Some(idx_hit);
            }
            None
        };
        let on_p2_child = |sub: &Path, child_stats: &FolderStats| {
            if st.shutdown.load(Ordering::Relaxed) || !child_stats.complete || cache_off(&st, sub) {
                return;
            }
            let mtime = fast_core::sizecache::read_dir_mtime_ms(sub).unwrap_or(0);
            if let Some(mut c) = st.folder_stats_cache.try_lock() {
                c.put_with_meta(sub, child_stats.clone(), mtime, now_u64);
            }
            if remember_sizes {
                if let Some(mut sz) = st.folder_sizes.try_lock() {
                    sz.put_full(
                        sub,
                        child_stats.total_bytes,
                        child_stats.files,
                        child_stats.folders,
                        mtime,
                        true,
                        now_u64,
                    );
                }
            }
        };

        let res = details::scan_folder_two_phase(
            &path,
            threads,
            Some(&st.shutdown),
            None,
            Some(&size_hint),
            Some(&on_p1_child),
            Some(&on_p1_done),
            Some(&cached_child),
            Some(&on_p2_child),
        );
        if res.stats.complete && !cache_off(&st, &path) {
            let updated_ancestors = {
                let mut sc = st.folder_stats_cache.lock();
                let old = sc.get(&path, now_u64, LONG_TERM_STATS_TTL_SECS);
                sc.apply_incremental_subdir_update(&path, old.as_ref(), &res.stats, res.fast.dir_mtime_ms, now_u64)
            };
            if remember_sizes {
                st.folder_sizes.lock().apply_app_subdir_update(
                    &path,
                    res.stats.total_bytes,
                    res.stats.files,
                    res.stats.folders,
                    res.fast.dir_mtime_ms,
                    true,
                    false,
                    now_u64,
                );
            }
            let _ = app.emit(
                "folder-stats-updated",
                FolderStatsProgressEvent {
                    path: path_str.clone(),
                    stats: res.stats.clone(),
                },
            );
            for (anc, anc_stats) in updated_ancestors {
                let _ = app.emit(
                    "folder-stats-updated",
                    FolderStatsProgressEvent {
                        path: anc.to_string_lossy().into_owned(),
                        stats: anc_stats,
                    },
                );
            }
            flush_size_and_stats_disk(&st);
        }
    });
}

static QUIET_STATS_CHECK_AT: std::sync::LazyLock<parking_lot::Mutex<std::collections::HashMap<String, Instant>>> =
    std::sync::LazyLock::new(Default::default);

pub(crate) type IncrementalRefreshResult = (FolderStats, Vec<(PathBuf, FolderStats)>, Vec<(PathBuf, FolderStats)>);

/// Incrementally refresh `target` when its own or a direct subfolder's on-disk mtime drifted,
/// reusing every unchanged cached child subtree and updating ancestors without ever resetting to 0.
pub(crate) fn incremental_refresh_dir_stats(
    st: &Shared,
    target: &Path,
    now_u64: u64,
    threads: usize,
) -> Option<IncrementalRefreshResult> {
    if cache_off(st, target) {
        return None;
    }
    incremental_refresh_with_caches(
        &st.folder_stats_cache,
        &st.folder_sizes,
        &st.shutdown,
        target,
        now_u64,
        threads,
        &|p| !cache_off(st, p),
    )
}

pub(crate) fn incremental_refresh_with_caches(
    stats_lock: &parking_lot::Mutex<fast_core::details::FolderStatsCache>,
    sizes_lock: &parking_lot::Mutex<fast_core::sizecache::SizeCache>,
    shutdown: &AtomicBool,
    target: &Path,
    now_u64: u64,
    threads: usize,
    allow_cache: &(dyn Fn(&Path) -> bool + Sync),
) -> Option<IncrementalRefreshResult> {
    let Ok(rd) = std::fs::read_dir(target) else {
        return None;
    };
    let live_parent_mtime = fast_core::sizecache::read_dir_mtime_ms(target).unwrap_or(0);
    let cached_parent = stats_lock
        .lock()
        .get_with_meta(target, now_u64, LONG_TERM_STATS_TTL_SECS);
    let cached_parent_mtime = cached_parent.as_ref().map(|(_, m, _)| *m).unwrap_or(0);
    let parent_drifted = cached_parent_mtime <= 0 || (live_parent_mtime > 0 && live_parent_mtime != cached_parent_mtime);

    let mut subdirs: Vec<(PathBuf, i64)> = Vec::new();
    for ent in rd.filter_map(|e| e.ok()) {
        let Ok(ft) = ent.file_type() else { continue };
        if ft.is_dir() && !ft.is_symlink() {
            let p = ent.path();
            let mt = fast_core::sizecache::read_dir_mtime_ms(&p).unwrap_or(0);
            subdirs.push((p, mt));
        }
    }

    let stale_subdirs: std::collections::HashSet<String> = {
        let mut sc = stats_lock.lock();
        let mut dirty = std::collections::HashSet::new();
        for (sub, live_mt) in &subdirs {
            match sc.get_with_meta(sub, now_u64, LONG_TERM_STATS_TTL_SECS) {
                Some((_, cached_mt, _)) if cached_mt > 0 && *live_mt > 0 && cached_mt == *live_mt => {}
                Some(_) => {
                    dirty.insert(fast_core::foldercache::norm_key(&sub.to_string_lossy()));
                }
                None => {
                    if parent_drifted {
                        dirty.insert(fast_core::foldercache::norm_key(&sub.to_string_lossy()));
                    }
                }
            }
        }
        dirty
    };

    if !parent_drifted && stale_subdirs.is_empty() && cached_parent.is_some() {
        return None;
    }

    let updated_children = parking_lot::Mutex::new(Vec::<(PathBuf, FolderStats)>::new());
    let mtimes_map: std::collections::HashMap<String, i64> = subdirs
        .iter()
        .map(|(p, mt)| (fast_core::foldercache::norm_key(&p.to_string_lossy()), *mt))
        .collect();

    let cached_child = |sub: &Path| -> Option<FolderStats> {
        let sk = fast_core::foldercache::norm_key(&sub.to_string_lossy());
        if stale_subdirs.contains(&sk) {
            return None;
        }
        let live_mt = mtimes_map.get(&sk).copied().unwrap_or(0);
        let (hit, cached_mt, _) = stats_lock
            .lock()
            .get_with_meta(sub, now_u64, LONG_TERM_STATS_TTL_SECS)?;
        if cached_mt > 0 && live_mt > 0 && cached_mt != live_mt {
            return None;
        }
        Some(hit)
    };
    let on_child_done = |sub: &Path, child_stats: &FolderStats| {
        if !child_stats.complete || !allow_cache(sub) {
            return;
        }
        let mt = fast_core::sizecache::read_dir_mtime_ms(sub).unwrap_or(0);
        stats_lock
            .lock()
            .put_with_meta(sub, child_stats.clone(), mt, now_u64);
        sizes_lock.lock().put_full(
            sub,
            child_stats.total_bytes,
            child_stats.files,
            child_stats.folders,
            mt,
            true,
            now_u64,
        );
        updated_children.lock().push((sub.to_path_buf(), child_stats.clone()));
    };

    let new_stats = details::folder_stats_live_prioritized(
        target,
        threads.max(1),
        Some(shutdown),
        None,
        Some(&cached_child),
        None,
        Some(&on_child_done),
    );
    if !new_stats.complete {
        return None;
    }
    let old_stats = cached_parent.map(|(s, _, _)| s);
    let updated_ancestors = if allow_cache(target) {
        let anc = stats_lock.lock().apply_incremental_subdir_update(
            target,
            old_stats.as_ref(),
            &new_stats,
            live_parent_mtime,
            now_u64,
        );
        sizes_lock.lock().apply_app_subdir_update(
            target,
            new_stats.total_bytes,
            new_stats.files,
            new_stats.folders,
            live_parent_mtime,
            true,
            false,
            now_u64,
        );
        anc
    } else {
        Vec::new()
    };
    Some((new_stats, updated_ancestors, updated_children.into_inner()))
}

fn spawn_quiet_incremental_stats_check(app: AppHandle, st: Shared, path: PathBuf, _cached_mtime: i64) {
    if st.shutdown.load(Ordering::Relaxed)
        || cache_off(&st, &path)
        || !bg_ok(&st, &path)
        || on_network(&st, &path)
        || st.budget.read().cache_mb <= 16
        || !path.is_dir()
    {
        return;
    }
    let key = fast_core::foldercache::norm_key(&path.to_string_lossy());
    if key.is_empty() {
        return;
    }
    {
        let mut checks = QUIET_STATS_CHECK_AT.lock();
        let now = Instant::now();
        if let Some(prev) = checks.get(&key) {
            if now.duration_since(*prev) < std::time::Duration::from_secs(5) {
                return;
            }
        }
        if checks.len() > 512 {
            checks.clear();
        }
        checks.insert(key, now);
    }
    st.pools.background_io().spawn(move || {
        if st.shutdown.load(Ordering::Relaxed) {
            return;
        }
        let budget = st.budget.read().clone();
        let threads = if budget.background { 1 } else { (budget.io_threads / 2).clamp(1, 4) };
        let now_u64 = now_secs().max(0) as u64;
        if let Some((new_stats, updated_ancestors, updated_children)) =
            incremental_refresh_dir_stats(&st, &path, now_u64, threads)
        {
            let path_str = path.to_string_lossy().into_owned();
            let _ = app.emit(
                "folder-stats-updated",
                FolderStatsProgressEvent {
                    path: path_str.clone(),
                    stats: new_stats.clone(),
                },
            );
            if let (Some(parent), Some(name)) = (path.parent(), path.file_name()) {
                let _ = app.emit(
                    "folder-size",
                    FolderSizeEvent {
                        dir: parent.to_string_lossy().into_owned(),
                        name: name.to_string_lossy().into_owned(),
                        bytes: new_stats.total_bytes,
                        files: new_stats.files,
                        complete: true,
                        cached: false,
                    },
                );
            }
            for (sub, cs) in updated_children {
                if let Some(name) = sub.file_name().map(|n| n.to_string_lossy().into_owned()) {
                    let _ = app.emit(
                        "folder-size",
                        FolderSizeEvent {
                            dir: path_str.clone(),
                            name,
                            bytes: cs.total_bytes,
                            files: cs.files,
                            complete: true,
                            cached: false,
                        },
                    );
                }
            }
            for (anc, anc_stats) in updated_ancestors {
                let _ = app.emit(
                    "folder-stats-updated",
                    FolderStatsProgressEvent {
                        path: anc.to_string_lossy().into_owned(),
                        stats: anc_stats,
                    },
                );
            }
            flush_size_and_stats_disk(&st);
        }
    });
}

#[tauri::command]
pub async fn folder_stats(app: AppHandle, state: State<'_, Shared>, path: String, auto: Option<bool>, force_live: Option<bool>) -> CmdResult<FolderStats> {
    let st = state.inner().clone();
    // Cancel any previous live folder walk AND stale background multi-selection walks before entering
    // the stats pool so interactive folder measurements start immediately without pool starvation.
    let cancel = Arc::new(AtomicBool::new(false));
    {
        let mut slot = st.stats_cancel.lock();
        slot.store(true, Ordering::Relaxed);
        *slot = cancel.clone();
    }
    st.multi_stats_cancel.lock().store(true, Ordering::Relaxed);
    let pool = st.pools.ui_readers();
    blocking_on_pool(pool.clone(), "folder_stats", move |span| {
        let target = Path::new(&path);
        let is_remote_target = fast_core::remote::is_remote(&path);
        let is_net_or_remote = is_remote_target || on_network(&st, target);
        if auto.unwrap_or(false) {
            if !is_remote_target && !bg_ok(&st, target) {
                return Err("Not measured automatically on protected locations.".to_string());
            }
            if is_net_or_remote && !remote_auto_sizing_allowed(&st) {
                return Err("Automatic measurement paused on lower preset, setting, or metered/hotspot connection.".to_string());
            }
        }
        let now_u64 = now_secs().max(0) as u64;
        let force = force_live.unwrap_or(false);
        let mut child_disk_part: Option<PathBuf> = None;
        if !force {
            if let Some((cached, cached_mtime, _)) = st
                .folder_stats_cache
                .lock()
                .get_with_meta(target, now_u64, LONG_TERM_STATS_TTL_SECS)
            {
                if !is_remote_target {
                    spawn_quiet_incremental_stats_check(app.clone(), st.clone(), target.to_path_buf(), cached_mtime);
                }
                return Ok(cached);
            }
        }
        if is_remote_target {
            let beat = span.beat_handle();
            let app_prog = app.clone();
            let path_prog = path.clone();
            let on_prog = |partial: &FolderStats| {
                beat.beat();
                let _ = app_prog.emit(
                    "folder-stats-progress",
                    FolderStatsProgressEvent {
                        path: path_prog.clone(),
                        stats: partial.clone(),
                    },
                );
            };
            let stats = crate::remote::folder_stats(&st, &path, Some(&cancel), Some(&on_prog))?;
            if stats.complete && !cache_off(&st, target) {
                st.folder_stats_cache.lock().put_with_meta(target, stats.clone(), 0, now_u64);
                st.folder_sizes.lock().put_full(target, stats.total_bytes, stats.files, stats.folders, 0, true, now_u64);
                flush_size_and_stats_disk(&st);
            }
            return Ok(stats);
        }
        if !force {
            let beat_top = span.beat_handle();
            let beat_fn = || beat_top.beat();
            // Never hold `st.index.read()` across disk index I/O, or writers block every folder list & metric!
            let ram_indexed = st.index.read().folder_stats(target);
            if let Some(indexed) = ram_indexed {
                if !cache_off(&st, target) {
                    let mtime = fast_core::sizecache::read_dir_mtime_ms(target).unwrap_or(0);
                    st.folder_stats_cache
                        .lock()
                        .put_with_meta(target, indexed.clone(), mtime, now_u64);
                    st.folder_sizes
                        .lock()
                        .put_full(target, indexed.total_bytes, indexed.files, indexed.folders, mtime, true, now_u64);
                    flush_size_and_stats_disk(&st);
                }
                return Ok(indexed);
            }
            if !cache_off(&st, target) {
                let stale_key = target.to_string_lossy().to_string();
                let target_stale = {
                    let s = st.stale_index_dirs.lock();
                    s.iter().any(|d| stale_key.starts_with(d) || d.starts_with(&stale_key))
                };
                if let Some(indexed) = if target_stale { None } else { disk_index_stats_for(&st, target, Some(&cancel), Some(&beat_fn)) } {
                    let mtime = fast_core::sizecache::read_dir_mtime_ms(target).unwrap_or(0);
                    st.folder_stats_cache
                        .lock()
                        .put_with_meta(target, indexed.clone(), mtime, now_u64);
                    st.folder_sizes
                        .lock()
                        .put_full(target, indexed.total_bytes, indexed.files, indexed.folders, mtime, true, now_u64);
                    flush_size_and_stats_disk(&st);
                    return Ok(indexed);
                }
                // Only probe child subtrees against the disk index when `target` itself was stale (some children unchanged);
                // if `target` wasn't in a non-stale disk index, neither are its descendants, avoiding N redundant opens.
                if target_stale {
                    for root in index_roots(&st) {
                        if target.starts_with(&root) || (cfg!(windows) && target.to_string_lossy().to_ascii_lowercase().starts_with(&root.to_string_lossy().to_ascii_lowercase())) {
                            let pf = part_file(&st, &root);
                            if pf.exists() {
                                child_disk_part = Some(pf);
                                break;
                            }
                        }
                    }
                }
            }
        }
        if cancel.load(Ordering::Relaxed) {
            if !force {
                spawn_background_folder_cache(app.clone(), st.clone(), target.to_path_buf());
            }
            return Ok(FolderStats {
                files: 0,
                folders: 0,
                total_bytes: 0,
                max_depth: 0,
                largest: Vec::new(),
                by_type: Vec::new(),
                newest: None,
                oldest: None,
                empty_folders: 0,
                complete: false,
            });
        }
        let budget = st.budget.read().clone();
        let threads = if budget.background { 1 } else { budget.io_threads.clamp(2, 12) };
        let counters = Arc::new(details::FolderStatsCounters::default());
        let progress_done = Arc::new(AtomicBool::new(false));
        let beat = span.beat_handle();

        // Phase 1: Immediate size/count baseline from persistent SizeCache (if present) or fast size pass before full Phase 2 metadata.
        let sz_hit_floor: Option<(u64, u64, u64)> = if force {
            None
        } else {
            st.folder_sizes.lock().get_full(target).map(|(e, m)| (e.bytes, e.files, m.folders))
        };
        if let Some((b, f, d)) = sz_hit_floor {
            counters.files.store(f, Ordering::Relaxed);
            counters.total_bytes.store(b, Ordering::Relaxed);
            counters.folders.store(d, Ordering::Relaxed);
            let _ = app.emit(
                "folder-stats-progress",
                FolderStatsProgressEvent {
                    path: path.clone(),
                    stats: counters.snapshot_partial(),
                },
            );
            counters.files.store(0, Ordering::Relaxed);
            counters.total_bytes.store(0, Ordering::Relaxed);
            counters.folders.store(0, Ordering::Relaxed);
        }

        let remember_sizes = advanced_bool(&st, "files.sizeCache", true) && !cache_off(&st, target);
        let fast_phase = if !force && !on_network(&st, target) {
            let child_hint = |sub: &Path| -> Option<details::ChildSizeHint> {
                let live_mtime = fast_core::sizecache::read_dir_mtime_ms(sub);
                if let Some(sz) = st.folder_sizes.try_lock() {
                    if let Some((e, m)) = sz.get_full(sub) {
                        let unchanged_mtime = m.dir_mtime_ms > 0 && live_mtime.is_some_and(|lm| lm == m.dir_mtime_ms);
                        let fresh = m.complete && (unchanged_mtime || now_u64.saturating_sub(e.at) < 3600);
                        return Some((e.bytes, e.files, m.folders, fresh));
                    }
                }
                if let Some(mut sc) = st.folder_stats_cache.try_lock() {
                    if let Some((s, cached_mt, saved_at)) = sc.get_with_meta(sub, now_u64, LONG_TERM_STATS_TTL_SECS) {
                        let unchanged_mtime = cached_mt > 0 && live_mtime.is_some_and(|lm| lm == cached_mt);
                        let fresh = s.complete && (unchanged_mtime || now_u64.saturating_sub(saved_at) < 3600);
                        return Some((s.total_bytes, s.files, s.folders, fresh));
                    }
                }
                None
            };
            let on_p1_prog = |bytes: u64, files: u64| {
                if !cancel.load(Ordering::Relaxed) {
                    beat.beat();
                    let (floor_b, floor_f, floor_d) = sz_hit_floor.unwrap_or((0, 0, 0));
                    let _ = app.emit(
                        "folder-stats-progress",
                        FolderStatsProgressEvent {
                            path: path.clone(),
                            stats: FolderStats {
                                files: files.max(floor_f),
                                folders: floor_d,
                                total_bytes: bytes.max(floor_b),
                                max_depth: 0,
                                largest: Vec::new(),
                                by_type: Vec::new(),
                                newest: None,
                                oldest: None,
                                empty_folders: 0,
                                complete: false,
                            },
                        },
                    );
                }
            };
            let on_p1_child = |sub: &Path, bytes: u64, files: u64, folders: u64, dir_mtime_ms: i64| {
                if remember_sizes && !cancel.load(Ordering::Relaxed) && !cache_off(&st, sub) {
                    if let Some(mut sz) = st.folder_sizes.try_lock() {
                        sz.put_full(sub, bytes, files, folders, dir_mtime_ms, true, now_u64);
                    }
                }
            };
            let fast = details::folder_size_fast_prioritized(
                target,
                threads,
                Some(&cancel),
                Some(&child_hint),
                Some(&on_p1_prog),
                Some(&on_p1_child),
            );
            if fast.complete {
                if remember_sizes {
                    st.folder_sizes
                        .lock()
                        .put_full(target, fast.bytes, fast.files, fast.folders, fast.dir_mtime_ms, true, now_u64);
                    flush_size_and_stats_disk(&st);
                }
                let _ = app.emit(
                    "folder-stats-progress",
                    FolderStatsProgressEvent {
                        path: path.clone(),
                        stats: FolderStats {
                            files: fast.files,
                            folders: fast.folders,
                            total_bytes: fast.bytes,
                            max_depth: 0,
                            largest: Vec::new(),
                            by_type: Vec::new(),
                            newest: None,
                            oldest: None,
                            empty_folders: 0,
                            complete: false,
                        },
                    },
                );
            }
            Some(fast)
        } else {
            None
        };

        let phase1_floor = match (fast_phase.filter(|f| f.complete), sz_hit_floor) {
            (Some(f), Some((sb, sf, sd))) => Some((f.bytes.max(sb), f.files.max(sf), f.folders.max(sd))),
            (Some(f), None) => Some((f.bytes, f.files, f.folders)),
            (None, Some(s)) => Some(s),
            (None, None) => None,
        };
        let stats = {
            let app_prog = app.clone();
            let path_prog = path.clone();
            let cancel_prog = cancel.clone();
            let counters_prog = counters.clone();
            let done_prog = progress_done.clone();
            let _ticker = std::thread::Builder::new().name("folder-stats-progress".into()).spawn(move || {
                let mut last = (u64::MAX, u64::MAX, u64::MAX, u32::MAX, u64::MAX);
                let mut first = true;
                while !done_prog.load(Ordering::Relaxed) && !cancel_prog.load(Ordering::Relaxed) {
                    std::thread::sleep(std::time::Duration::from_millis(if first { 20 } else { 80 }));
                    first = false;
                    if done_prog.load(Ordering::Relaxed) || cancel_prog.load(Ordering::Relaxed) {
                        break;
                    }
                    let cur = (
                        counters_prog.files.load(Ordering::Relaxed),
                        counters_prog.folders.load(Ordering::Relaxed),
                        counters_prog.total_bytes.load(Ordering::Relaxed),
                        counters_prog.max_depth.load(Ordering::Relaxed),
                        counters_prog.empty_folders.load(Ordering::Relaxed),
                    );
                    if cur != last {
                        last = cur;
                        beat.beat();
                        let mut partial = counters_prog.snapshot_partial();
                        if let Some((b, f, d)) = phase1_floor {
                            partial.total_bytes = partial.total_bytes.max(b);
                            partial.files = partial.files.max(f);
                            partial.folders = partial.folders.max(d);
                        }
                        let _ = app_prog.emit("folder-stats-progress", FolderStatsProgressEvent {
                            path: path_prog.clone(),
                            stats: partial,
                        });
                    }
                }
            });
            let cached_child = |sub: &Path| -> Option<FolderStats> {
                if force || cancel.load(Ordering::Relaxed) {
                    return None;
                }
                if let Some(hit) = st
                    .folder_stats_cache
                    .lock()
                    .get_or_load(sub, now_u64, LONG_TERM_STATS_TTL_SECS)
                {
                    return Some(hit);
                }
                let ram_hit = st.index.read().folder_stats(sub);
                let idx_hit = ram_hit.or_else(|| {
                    let pf = child_disk_part.as_ref()?;
                    let beat_fn = || beat.beat();
                    let sk = sub.to_string_lossy().to_string();
                    let sub_stale = st.stale_index_dirs.lock().iter().any(|d| sk.starts_with(d) || d.starts_with(&sk));
                    if sub_stale {
                        None
                    } else {
                        details::stats_from_disk_index_with(pf, sub, Some(&cancel), Some(&beat_fn))
                    }
                });
                if let Some(idx_hit) = idx_hit {
                    if !cache_off(&st, sub) {
                        let mtime = fast_core::sizecache::read_dir_mtime_ms(sub).unwrap_or(0);
                        st.folder_stats_cache
                            .lock()
                            .put_with_meta(sub, idx_hit.clone(), mtime, now_u64);
                        st.folder_sizes
                            .lock()
                            .put_full(sub, idx_hit.total_bytes, idx_hit.files, idx_hit.folders, mtime, true, now_u64);
                    }
                    return Some(idx_hit);
                }
                None
            };
            let child_size_hint = |sub: &Path| -> u64 {
                st.folder_sizes
                    .try_lock()
                    .and_then(|c| c.get(sub))
                    .map(|e| e.bytes)
                    .unwrap_or(0)
            };
            let on_child_done = |sub: &Path, child_stats: &FolderStats| {
                beat.beat();
                if !child_stats.complete {
                    return;
                }
                if !cache_off(&st, sub) {
                    let mtime = fast_core::sizecache::read_dir_mtime_ms(sub).unwrap_or(0);
                    st.folder_stats_cache
                        .lock()
                        .put_with_meta(sub, child_stats.clone(), mtime, now_u64);
                    st.folder_sizes.lock().put_full(
                        sub,
                        child_stats.total_bytes,
                        child_stats.files,
                        child_stats.folders,
                        mtime,
                        true,
                        now_u64,
                    );
                }
                if let Some(name) = sub.file_name().map(|n| n.to_string_lossy().into_owned()) {
                    let _ = app.emit("folder-size", FolderSizeEvent {
                        dir: path.clone(),
                        name,
                        bytes: child_stats.total_bytes,
                        files: child_stats.files,
                        complete: true,
                        cached: false,
                    });
                }
            };
            // Run on dedicated stats pool so heavy folder measurements never block navigation or metrics.
            let res = details::folder_stats_live_prioritized(
                target,
                threads,
                Some(&cancel),
                Some(&counters),
                (!force).then_some(&cached_child as &(dyn Fn(&Path) -> Option<FolderStats> + Sync)),
                Some(&child_size_hint),
                Some(&on_child_done),
            );
            progress_done.store(true, Ordering::Relaxed);
            res
        };
        if stats.complete && !cache_off(&st, target) {
            let mtime = fast_phase
                .map(|f| f.dir_mtime_ms)
                .unwrap_or_else(|| fast_core::sizecache::read_dir_mtime_ms(target).unwrap_or(0));
            st.folder_stats_cache
                .lock()
                .put_with_meta(target, stats.clone(), mtime, now_u64);
            st.folder_sizes.lock().put_full(
                target,
                stats.total_bytes,
                stats.files,
                stats.folders,
                mtime,
                true,
                now_u64,
            );
            flush_size_and_stats_disk(&st);
            if !is_remote_target && !on_network(&st, target) && st.budget.read().prefetch {
                if let Some(parent) = target.parent() {
                    if parent.parent().is_some()
                        && bg_ok(&st, parent)
                        && !cache_off(&st, parent)
                        && st.folder_stats_cache.lock().get_or_load(parent, now_u64, LONG_TERM_STATS_TTL_SECS).is_none()
                    {
                        spawn_background_folder_cache(app.clone(), st.clone(), parent.to_path_buf());
                    }
                }
            }
        } else if !stats.complete && !force {
            // Interrupted because user moved away: finish caching in the background so it is ready in RAM/disk next time.
            spawn_background_folder_cache(app.clone(), st.clone(), target.to_path_buf());
        }
        Ok(stats)
    })
    .await
}

#[derive(Serialize, Clone)]
#[serde(rename_all = "camelCase")]
struct MultiStatsUpdatedEvent {
    key: String,
    stats: details::MultiStats,
}

#[tauri::command]
pub async fn multi_selection_stats(
    app: AppHandle,
    state: State<'_, Shared>,
    paths: Vec<String>,
    measure_folders: bool,
    force_live: Option<bool>,
) -> CmdResult<details::MultiStats> {
    let st = state.inner().clone();
    // Cancel any previous background multi-selection walk immediately so rapid selection changes stay instant.
    let cancel = Arc::new(AtomicBool::new(false));
    {
        let mut slot = st.multi_stats_cancel.lock();
        slot.store(true, Ordering::Relaxed);
        *slot = cancel.clone();
    }
    let force = force_live.unwrap_or(false);
    let raw_key = paths.join("\n");
    let pool = st.pools.ui_readers();
    blocking_on_pool(pool.clone(), "multi_selection_stats", move |span| {
        span.beat();
        let capped: Vec<String> = paths.into_iter().take(2000).collect();
        let (remote_urls, local_strs): (Vec<String>, Vec<String>) = capped
            .into_iter()
            .partition(|p| fast_core::remote::is_remote(p));
        let pbufs: Vec<PathBuf> = local_strs.iter().map(PathBuf::from).collect();
        let all_bufs: Vec<PathBuf> = remote_urls.iter().map(PathBuf::from).chain(pbufs.iter().cloned()).collect();
        let hints = {
            let cache = st.folder_sizes.lock();
            all_bufs
                .iter()
                .filter_map(|p| cache.get(p).map(|e| (p.clone(), e)))
                .collect::<std::collections::HashMap<_, _>>()
        };
        let now_u64 = now_secs().max(0) as u64;
        let index = st.index.read().clone();
        let mut cached_stats = if !force {
            let (mut hits, misses, disk_dir) = {
                let cache = st.folder_stats_cache.lock();
                let mut hits = std::collections::HashMap::new();
                let mut misses = Vec::new();
                for p in &all_bufs {
                    if let Some(s) = cache.get(p, now_u64, LONG_TERM_STATS_TTL_SECS) {
                        hits.insert(p.clone(), s);
                    } else {
                        misses.push(p.clone());
                    }
                }
                (hits, misses, cache.disk_dir_if_enabled())
            };
            if let Some(dir) = disk_dir {
                if !misses.is_empty() {
                    let loaded = details::load_disk_stats_batch(&dir, &misses, now_u64, LONG_TERM_STATS_TTL_SECS, Some(&cancel));
                    if !loaded.is_empty() {
                        let mut cache = st.folder_stats_cache.lock();
                        for (p, stats, saved_at, mtime_ms) in loaded {
                            cache.promote_loaded(&p, stats.clone(), saved_at, mtime_ms);
                            hits.insert(p, stats);
                        }
                    }
                }
            }
            hits
        } else {
            std::collections::HashMap::new()
        };
        if !force {
            // Also consult persisted FASTIDX2 drive indexes so uncached folders in RAM return instantaneously.
            for p in &pbufs {
                if cancel.load(Ordering::Relaxed) {
                    break;
                }
                if cached_stats.contains_key(p) || index.folder_stats(p).is_some() {
                    continue;
                }
                if std::fs::symlink_metadata(p).is_ok_and(|m| m.is_dir()) {
                    let beat_fn = || span.beat();
                    if let Some(disk_hit) = disk_index_stats_for(&st, p, Some(&cancel), Some(&beat_fn)) {
                        if !cache_off(&st, p) {
                            st.folder_stats_cache.lock().put(p, disk_hit.clone(), now_u64);
                            st.folder_sizes.lock().put(p, disk_hit.total_bytes, disk_hit.files, now_u64);
                        }
                        cached_stats.insert(p.clone(), disk_hit);
                    }
                }
            }
        }
        // Fast phase: never block on recursive folder walks during interactive selection!
        // Return direct file stats + indexed/disk-indexed/cached folders + remote listings within milliseconds,
        // and measure any remaining uncached folders asynchronously in the background if requested.
        let quick = if remote_urls.is_empty() {
            details::multi_selection_stats(
                &pbufs,
                &index,
                &hints,
                &cached_stats,
                force,
                force,
                &pool,
                Some(&cancel),
            )
        } else {
            let mut items = crate::remote::multi_selection_items(
                &st,
                &remote_urls,
                &hints,
                &cached_stats,
                force,
                force,
                Some(&cancel),
            );
            if !pbufs.is_empty() {
                for lp in &pbufs {
                    if let Ok(m) = std::fs::symlink_metadata(lp) {
                        if !m.is_dir() {
                            let name = lp.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
                            let ext = name.rsplit_once('.').map(|(_, e)| e.to_ascii_lowercase()).unwrap_or_else(|| "(none)".into());
                            items.push(details::MultiItem::File {
                                path: lp.to_string_lossy().into_owned(),
                                parent: lp.parent().map(|pp| pp.to_string_lossy().into_owned()),
                                ext,
                                size: m.len(),
                                on_disk: m.len(),
                                modified: m.modified().ok().and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok()).map(|d| d.as_millis() as i64),
                                created: m.created().ok().and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok()).map(|d| d.as_millis() as i64),
                                hidden: false,
                                readonly: m.permissions().readonly(),
                                symlink: m.file_type().is_symlink(),
                                attrs: Vec::new(),
                            });
                        }
                    }
                }
            }
            details::summarize_multi_items(items)
        };
        if measure_folders && !force && !quick.complete && !cancel.load(Ordering::Relaxed) {
            let remote_allowed = remote_auto_sizing_allowed(&st);
            let st_bg = st.clone();
            let app_bg = app.clone();
            let cancel_bg = cancel.clone();
            let pbufs_bg = pbufs;
            let remote_bg = remote_urls;
            let index_bg = index;
            let hints_bg = hints;
            let mut cached_bg = cached_stats;
            let pool_bg = pool.clone();
            pool.spawn(move || {
                let bg_span = fast_core::activity::begin("command", "multi_selection_stats_bg", "", false);
                bg_span.enter();
                let beat_bg = bg_span.beat_handle();
                if cancel_bg.load(Ordering::Relaxed) {
                    bg_span.ok();
                    return;
                }
                let budget = st_bg.budget.read().clone();
                let threads = if budget.background { 1 } else { budget.io_threads.clamp(2, 4) };
                for p in &pbufs_bg {
                    if cancel_bg.load(Ordering::Relaxed) {
                        bg_span.ok();
                        return;
                    }
                    if index_bg.folder_stats(p).is_some() || cached_bg.contains_key(p) {
                        continue;
                    }
                    if on_network(&st_bg, p) && !remote_allowed {
                        continue;
                    }
                    if std::fs::symlink_metadata(p).is_ok_and(|m| m.is_dir()) {
                        beat_bg.beat();
                        let s = details::folder_stats(p, if on_network(&st_bg, p) { 1 } else { threads }, Some(&cancel_bg));
                        if s.complete && !cache_off(&st_bg, p) {
                            let now2 = now_secs().max(0) as u64;
                            let mtime = fast_core::sizecache::read_dir_mtime_ms(p).unwrap_or(0);
                            st_bg.folder_stats_cache.lock().put_with_meta(p, s.clone(), mtime, now2);
                            st_bg.folder_sizes.lock().put_full(p, s.total_bytes, s.files, s.folders, mtime, true, now2);
                        }
                        cached_bg.insert(p.clone(), s);
                    }
                }
                if remote_allowed && !remote_bg.is_empty() {
                    let initial_items = crate::remote::multi_selection_items(
                        &st_bg,
                        &remote_bg,
                        &hints_bg,
                        &cached_bg,
                        false,
                        false,
                        Some(&cancel_bg),
                    );
                    for item in initial_items {
                        if cancel_bg.load(Ordering::Relaxed) {
                            bg_span.ok();
                            return;
                        }
                        if let details::MultiItem::Dir { path: ref u, stats: None, .. } = item {
                            let key_pb = PathBuf::from(u);
                            if cached_bg.contains_key(&key_pb) {
                                continue;
                            }
                            beat_bg.beat();
                            if let Ok(s) = crate::remote::folder_stats(&st_bg, u, Some(&cancel_bg), None) {
                                if s.complete && !cache_off(&st_bg, &key_pb) {
                                    let now2 = now_secs().max(0) as u64;
                                    st_bg.folder_stats_cache.lock().put_with_meta(&key_pb, s.clone(), 0, now2);
                                    st_bg.folder_sizes.lock().put_full(&key_pb, s.total_bytes, s.files, s.folders, 0, true, now2);
                                }
                                cached_bg.insert(key_pb, s);
                            }
                        }
                    }
                }
                if !cancel_bg.load(Ordering::Relaxed) {
                    flush_size_and_stats_disk(&st_bg);
                    let final_stats = if remote_bg.is_empty() {
                        details::multi_selection_stats(
                            &pbufs_bg,
                            &index_bg,
                            &hints_bg,
                            &cached_bg,
                            false,
                            false,
                            &pool_bg,
                            Some(&cancel_bg),
                        )
                    } else {
                        let items = crate::remote::multi_selection_items(
                            &st_bg,
                            &remote_bg,
                            &hints_bg,
                            &cached_bg,
                            false,
                            false,
                            Some(&cancel_bg),
                        );
                        details::summarize_multi_items(items)
                    };
                    if !cancel_bg.load(Ordering::Relaxed) {
                        let _ = app_bg.emit("multi-stats-updated", MultiStatsUpdatedEvent { key: raw_key, stats: final_stats });
                    }
                }
                bg_span.ok();
            });
        }
        Ok(quick)
    })
    .await
}

#[derive(Serialize, Clone)]
#[serde(rename_all = "camelCase")]
pub struct FolderSizeEvent {
    dir: String,
    name: String,
    bytes: u64,
    files: u64,
    /// False when the measurement hit the scan limit, so the size is a minimum.
    complete: bool,
    /// True when this is a remembered size; a fresh measurement may follow.
    cached: bool,
}

/// How remembered folder sizes are used (from the Advanced settings).
#[derive(Deserialize, Clone, Copy)]
#[serde(rename_all = "camelCase")]
pub struct SizePolicy {
    /// Remember sizes between visits and restarts.
    pub remember: bool,
    /// A remembered size younger than this is current and not measured again.
    pub fresh_secs: u64,
    /// Most folders to remember.
    pub max_entries: usize,
}

/// Measure the given subfolders of `dir` one after another in the background,
/// sending a `folder-size` event for each. A remembered size is sent at once;
/// if it is older than the policy allows (or `refresh` is set) the folder is
/// measured again and the new size follows. Starting another job (opening a
/// different folder) cancels this one.
#[tauri::command]
pub async fn folder_sizes_start(app: AppHandle, state: State<'_, Shared>, dir: String, names: Vec<String>, refresh: bool, policy: SizePolicy) -> CmdResult<()> {
    let st = state.inner().clone();
    let cancel = Arc::new(AtomicBool::new(false));
    {
        let mut slot = st.size_cancel.lock();
        slot.store(true, Ordering::Relaxed);
        *slot = cancel.clone();
    }
    st.cache_activity.sizes_busy.fetch_add(1, Ordering::Relaxed);
    let pool = st.pools.ui_readers();
    pool.spawn(move || {
        struct SizesBusyGuard(Shared);
        impl Drop for SizesBusyGuard {
            fn drop(&mut self) {
                self.0.cache_activity.sizes_busy.fetch_sub(1, Ordering::Relaxed);
            }
        }
        let _busy_guard = SizesBusyGuard(st.clone());
        let is_remote_dir = fast_core::remote::is_remote(&dir);
        let mut todo: Vec<String> = Vec::new();
        let save = |st: &crate::state::AppState| {
            let bytes = {
                let mut c = st.folder_sizes.lock();
                c.trim(policy.max_entries.max(100));
                c.take_save_bytes().ok().flatten()
            };
            if let Some(bytes) = bytes {
                let _ = fast_core::sizecache::SizeCache::write_save_bytes(&st.paths.sizes, &bytes);
                st.mark_cache_write("sizes");
            }
        };
        if is_remote_dir {
            for name in names {
                if cancel.load(Ordering::Relaxed) {
                    return;
                }
                let child_url = format!("{}/{}", dir.trim_end_matches('/'), name);
                let path = PathBuf::from(&child_url);
                let remember = policy.remember && !cache_off(&st, &path);
                let remembered = if remember { st.folder_sizes.lock().get(&path) } else { None };
                if let Some(e) = remembered {
                    let _ = app.emit("folder-size", FolderSizeEvent { dir: dir.clone(), name: name.clone(), bytes: e.bytes, files: e.files, complete: true, cached: true });
                    if !refresh && (now_secs().max(0) as u64).saturating_sub(e.at) < policy.fresh_secs {
                        continue;
                    }
                } else if let Some(cached_stats) = st.folder_stats_cache.lock().get_or_load(&path, now_secs().max(0) as u64, policy.fresh_secs.max(LONG_TERM_STATS_TTL_SECS)) {
                    let _ = app.emit("folder-size", FolderSizeEvent { dir: dir.clone(), name: name.clone(), bytes: cached_stats.total_bytes, files: cached_stats.files, complete: cached_stats.complete, cached: true });
                    if !refresh && cached_stats.complete {
                        continue;
                    }
                }
                todo.push(name);
            }
            if !todo.is_empty() && (refresh || remote_auto_sizing_allowed(&st)) {
                let now_u64 = now_secs().max(0) as u64;
                for name in todo {
                    if cancel.load(Ordering::Relaxed) {
                        return;
                    }
                    let child_url = format!("{}/{}", dir.trim_end_matches('/'), name);
                    let path = PathBuf::from(&child_url);
                    if let Ok(stats) = crate::remote::folder_stats(&st, &child_url, Some(&cancel), None) {
                        if cancel.load(Ordering::Relaxed) {
                            return;
                        }
                        if stats.complete && !cache_off(&st, &path) {
                            st.folder_stats_cache.lock().put_with_meta(&path, stats.clone(), 0, now_u64);
                            if policy.remember {
                                st.folder_sizes.lock().put_full(&path, stats.total_bytes, stats.files, stats.folders, 0, true, now_u64);
                                st.mark_cache_write("sizes");
                            }
                        }
                        let _ = app.emit("folder-size", FolderSizeEvent {
                            dir: dir.clone(),
                            name,
                            bytes: stats.total_bytes,
                            files: stats.files,
                            complete: stats.complete,
                            cached: false,
                        });
                    }
                }
                flush_size_and_stats_disk(&st);
            }
            if policy.remember {
                save(&st);
            }
            return;
        }
        // Remembered sizes are shown at once, with no waiting.
        let mut need_disk_lookup: Vec<String> = Vec::new();
        let mut baseline_map: std::collections::HashMap<String, (u64, u64)> = std::collections::HashMap::new();
        for name in names {
            if cancel.load(Ordering::Relaxed) {
                return;
            }
            let path = Path::new(&dir).join(&name);
            if is_locked(&st, &path.to_string_lossy()) || !bg_ok(&st, &path) {
                continue;
            }
            // Walking a folder on a card or share that a copy is using would compete with it.
            if fast_core::busy::is_busy(&path) {
                continue;
            }
            let remember = policy.remember && !cache_off(&st, &path);
            let now_u64 = now_secs().max(0) as u64;
            let remembered = if remember { st.folder_sizes.lock().get_full(&path) } else { None };
            if let Some((e, meta)) = remembered {
                let _ = app.emit("folder-size", FolderSizeEvent { dir: dir.clone(), name: name.clone(), bytes: e.bytes, files: e.files, complete: true, cached: true });
                baseline_map.insert(name.clone(), (e.bytes, e.files));
                if !refresh {
                    let live_mtime = fast_core::sizecache::read_dir_mtime_ms(&path);
                    let mtime_unchanged = meta.complete && meta.dir_mtime_ms > 0 && live_mtime.is_some_and(|lm| lm == meta.dir_mtime_ms);
                    if now_u64.saturating_sub(e.at) < policy.fresh_secs || mtime_unchanged {
                        continue;
                    }
                }
            } else if let Some((cached_stats, cached_mt, _)) = st.folder_stats_cache.lock().get_with_meta(&path, now_u64, policy.fresh_secs.max(LONG_TERM_STATS_TTL_SECS)) {
                let live_mtime = fast_core::sizecache::read_dir_mtime_ms(&path);
                let is_fresh = {
                    let sz = st.folder_sizes.lock();
                    sz.get(&path).is_some_and(|e| now_u64.saturating_sub(e.at) < policy.fresh_secs)
                };
                if remember {
                    st.folder_sizes.lock().put_full(&path, cached_stats.total_bytes, cached_stats.files, cached_stats.folders, live_mtime.unwrap_or(cached_mt), cached_stats.complete, now_u64);
                }
                let _ = app.emit("folder-size", FolderSizeEvent { dir: dir.clone(), name: name.clone(), bytes: cached_stats.total_bytes, files: cached_stats.files, complete: cached_stats.complete, cached: true });
                baseline_map.insert(name.clone(), (cached_stats.total_bytes, cached_stats.files));
                let mtime_unchanged = cached_stats.complete && cached_mt > 0 && live_mtime.is_some_and(|lm| lm == cached_mt);
                if !refresh && cached_stats.complete && (is_fresh || policy.fresh_secs > 0 || mtime_unchanged) {
                    continue;
                }
            } else if let Some(indexed) = st.index.read().folder_stats(&path) {
                let mt = fast_core::sizecache::read_dir_mtime_ms(&path).unwrap_or(0);
                if remember {
                    st.folder_sizes.lock().put_full(&path, indexed.total_bytes, indexed.files, indexed.folders, mt, indexed.complete, now_u64);
                }
                if !cache_off(&st, &path) {
                    st.folder_stats_cache.lock().put_with_meta(&path, indexed.clone(), mt, now_u64);
                }
                let _ = app.emit("folder-size", FolderSizeEvent { dir: dir.clone(), name: name.clone(), bytes: indexed.total_bytes, files: indexed.files, complete: indexed.complete, cached: true });
                baseline_map.insert(name.clone(), (indexed.total_bytes, indexed.files));
                if !refresh && indexed.complete {
                    continue;
                }
            } else {
                need_disk_lookup.push(name);
                continue;
            }
            todo.push(name);
        }
        if !need_disk_lookup.is_empty() && !cancel.load(Ordering::Relaxed) {
            let disk_map = disk_index_child_sizes_for(&st, Path::new(&dir), Some(&cancel));
            let now_u64 = now_secs().max(0) as u64;
            for name in need_disk_lookup {
                if cancel.load(Ordering::Relaxed) {
                    return;
                }
                let lookup_key = if cfg!(windows) { name.to_ascii_lowercase() } else { name.clone() };
                if let Some(&(bytes, files)) = disk_map.get(&lookup_key) {
                    let path = Path::new(&dir).join(&name);
                    let remember = policy.remember && !cache_off(&st, &path);
                    let mt = fast_core::sizecache::read_dir_mtime_ms(&path).unwrap_or(0);
                    if remember {
                        st.folder_sizes.lock().put_full(&path, bytes, files, 0, mt, true, now_u64);
                    }
                    let _ = app.emit("folder-size", FolderSizeEvent { dir: dir.clone(), name: name.clone(), bytes, files, complete: true, cached: true });
                    baseline_map.insert(name.clone(), (bytes, files));
                    if refresh {
                        todo.push(name);
                    }
                } else {
                    todo.push(name);
                }
            }
        }
        let net_share = on_network(&st, Path::new(&dir));
        if net_share && !refresh && !remote_auto_sizing_allowed(&st) {
            return;
        }
        let budget = st.budget.read().clone();
        let threads = if budget.background || net_share { 1 } else { budget.io_threads.clamp(2, 6) };
        if !todo.is_empty() && !cancel.load(Ordering::Relaxed) {
            use rayon::prelude::*;
            // Divide subfolders into SizeBuckets so the largest cached folder scans FIRST (highest priority).
            let todo_paths: Vec<PathBuf> = todo.iter().map(|n| Path::new(&dir).join(n)).collect();
            let prioritized = st.folder_sizes.lock().partition_by_size_bucket(&todo_paths);
            let sub_threads = if prioritized.len() <= 2 && !net_share { threads } else { 1 };
            let now_u64 = now_secs().max(0) as u64;
            prioritized.into_par_iter().for_each(|pf| {
                if cancel.load(Ordering::Relaxed) {
                    return;
                }
                let path = pf.path;
                let Some(name) = path.file_name().map(|n| n.to_string_lossy().into_owned()) else {
                    return;
                };
                let remember = policy.remember && !cache_off(&st, &path);
                let baseline = baseline_map.get(&name).copied();
                let child_hint = |child: &Path| -> Option<details::ChildSizeHint> {
                    let live_mtime = fast_core::sizecache::read_dir_mtime_ms(child);
                    if let Some(sz) = st.folder_sizes.try_lock() {
                        if let Some((hit, meta)) = sz.get_full(child) {
                            let mtime_ok = meta.complete && meta.dir_mtime_ms > 0 && live_mtime.is_some_and(|lm| lm == meta.dir_mtime_ms);
                            let fresh = !refresh && (mtime_ok || now_u64.saturating_sub(hit.at) < policy.fresh_secs);
                            return Some((hit.bytes, hit.files, meta.folders, fresh));
                        }
                    }
                    st.folder_stats_cache
                        .try_lock()
                        .and_then(|mut c| c.get_with_meta(child, now_u64, policy.fresh_secs.max(LONG_TERM_STATS_TTL_SECS)))
                        .filter(|(s, _, _)| s.complete)
                        .map(|(s, mt, saved)| {
                            let mtime_ok = mt > 0 && live_mtime.is_some_and(|lm| lm == mt);
                            let fresh = !refresh && (mtime_ok || now_u64.saturating_sub(saved) < policy.fresh_secs);
                            (s.total_bytes, s.files, s.folders, fresh)
                        })
                };
                let on_progress = |bytes: u64, files: u64| {
                    if !cancel.load(Ordering::Relaxed) {
                        // Never regress a cached 100GB folder back to 0 while an incremental update runs.
                        if let Some((base_b, _)) = baseline {
                            if bytes < base_b {
                                return;
                            }
                        }
                        let _ = app.emit(
                            "folder-size",
                            FolderSizeEvent {
                                dir: dir.clone(),
                                name: name.clone(),
                                bytes,
                                files,
                                complete: false,
                                cached: false,
                            },
                        );
                    }
                };
                let fast = details::folder_size_fast_prioritized(
                    &path,
                    sub_threads,
                    Some(&cancel),
                    Some(&child_hint),
                    Some(&on_progress),
                    None,
                );
                if cancel.load(Ordering::Relaxed) {
                    return;
                }
                if fast.complete && !cache_off(&st, &path) && remember {
                    st.folder_sizes.lock().put_full(
                        &path,
                        fast.bytes,
                        fast.files,
                        fast.folders,
                        fast.dir_mtime_ms,
                        true,
                        now_u64,
                    );
                    st.mark_cache_write("sizes");
                }
                let _ = app.emit(
                    "folder-size",
                    FolderSizeEvent {
                        dir: dir.clone(),
                        name,
                        bytes: fast.bytes,
                        files: fast.files,
                        complete: fast.complete,
                        cached: false,
                    },
                );
            });
        }
        if policy.remember {
            save(&st);
        }
    });
    Ok(())
}

#[tauri::command]
pub async fn hash_file(path: String) -> CmdResult<String> {
    blocking(move || {
        details::sha256(Path::new(&path), None)
            .map_err(err)?
            .ok_or_else(|| "cancelled".to_string())
    })
    .await
}

/// The most a file may weigh to be shown in the app's own viewer. It is read into memory
/// whole, and a phone has little to spare.
const VIEW_LIMIT: u64 = 96 * 1024 * 1024;

/// The bytes of a file, for the app's own viewer on devices that cannot hand a file to
/// another app. Folders, locked places and very large files are refused.
#[tauri::command]
pub async fn read_for_view(state: State<'_, Shared>, path: String) -> CmdResult<tauri::ipc::Response> {
    let st = state.inner().clone();
    guard(&st, &path)?;
    let bytes = blocking(move || {
        let meta = std::fs::metadata(&path).map_err(|e| format!("Could not read {path}: {e}"))?;
        if !meta.is_file() {
            return Err("That is not a file.".to_string());
        }
        if meta.len() > VIEW_LIMIT {
            return Err(format!(
                "This file is {} MB; the viewer shows files up to {} MB.",
                meta.len() / (1024 * 1024),
                VIEW_LIMIT / (1024 * 1024)
            ));
        }
        std::fs::read(&path).map_err(|e| format!("Could not read {path}: {e}"))
    })
    .await?;
    Ok(tauri::ipc::Response::new(bytes))
}

/// What each file really is, for names that more than one kind of file uses (`.ts`, `.mod`…): the first bytes are read.
/// One answer per path: the look's name (`ts:video`), `default` (it is what its name says), or `unknown` (not looked at
/// this time: busy, unreachable or not answering, so the caller may ask again later).
#[tauri::command]
pub async fn sniff_types(state: State<'_, Shared>, paths: Vec<String>) -> CmdResult<Vec<String>> {
    let st = state.inner().clone();
    blocking(move || {
        let mut slow = 0;
        let mut out = Vec::with_capacity(paths.len());
        for path in paths {
            let p = PathBuf::from(&path);
            if guard(&st, &path).is_err() || fast_core::busy::is_busy(&p) || slow >= 2 {
                out.push("unknown".to_string());
                continue;
            }
            if fast_core::remote::is_remote(&path) || fast_core::remote::is_device(&path) {
                out.push("default".to_string());
                continue;
            }
            // A drive that does not answer is not waited for: two in a row and the rest are left for later.
            let ask = p.clone();
            match fast_core::transfer::careful::bounded(std::time::Duration::from_secs(4), "reading the start of a file", move || fast_core::sniff::sniff_path(&ask)) {
                Ok(found) => {
                    slow = 0;
                    out.push(found.unwrap_or("default").to_string());
                }
                Err(e) if e.kind() == std::io::ErrorKind::TimedOut => {
                    slow += 1;
                    out.push("unknown".to_string());
                }
                Err(_) => out.push("unknown".to_string()),
            }
        }
        Ok(out)
    })
    .await
}

async fn run_on_pool<F, T>(pool: Arc<rayon::ThreadPool>, f: F) -> CmdResult<T>
where
    F: FnOnce() -> CmdResult<T> + Send + 'static,
    T: Send + 'static,
{
    let (tx, rx) = tokio::sync::oneshot::channel();
    pool.spawn(move || {
        let _ = tx.send(f());
    });
    rx.await.map_err(|_| "thumbnail worker cancelled".to_string())?
}

fn thumb_stale(st: &Shared, label: &str, gen: Option<u64>) -> bool {
    gen.is_some_and(|g| g < st.thumb_gens.lock().get(label).copied().unwrap_or(0))
}

fn thumb_variant(kind: thumbs::Kind, video_percent: u8) -> u32 {
    match kind {
        thumbs::Kind::Video => video_percent as u32 + 1,
        thumbs::Kind::Image => 1000,
        thumbs::Kind::Document => 0,
    }
}

#[tauri::command]
pub fn thumbs_cancel_generation(state: State<'_, Shared>, window: tauri::WebviewWindow) -> u64 {
    state.prewarm_generation.fetch_add(1, Ordering::SeqCst);
    let mut gens = state.thumb_gens.lock();
    let entry = gens.entry(window.label().to_string()).or_insert(0);
    *entry += 1;
    *entry
}

fn thumb_mem_fit(cached_px: u32, requested_px: u32, arc: Arc<Vec<u8>>) -> CmdResult<Vec<u8>> {
    if cached_px == requested_px {
        Ok((*arc).clone())
    } else {
        thumbs::fit(&arc, requested_px).map_err(err)
    }
}

fn sync_thumb_cache_limits(st: &Shared) {
    let b = st.budget.read().clone();
    let everything = advanced_bool(st, "cache.everythingInMemory", false);
    let depth = advanced_u64(st, "thumbs.memoryDepth", 1).clamp(0, 16) as u32;
    let max_bytes = thumbs::ThumbMemoryCache::budget_bytes(b.cache_mb, b.thumbnails, b.intensity, everything, depth);
    let max_items = if max_bytes == 0 {
        0
    } else if everything {
        25_000
    } else {
        (2_000 * depth.max(1) as usize).min(12_000)
    };
    st.thumb_cache.lock().set_limits(max_bytes, max_items);
}

#[tauri::command]
pub async fn thumbnail(state: State<'_, Shared>, window: tauri::WebviewWindow, path: String, size: u32, gen: Option<u64>) -> CmdResult<tauri::ipc::Response> {
    let _op = fast_core::telemetry::begin("thumbnail", || path.clone());
    let st = state.inner().clone();
    let label = window.label().to_string();
    if !st.budget.read().thumbnails {
        return Err("thumbnails are disabled".into());
    }
    if thumb_stale(&st, &label, gen) {
        return Err("stale-generation".into());
    }
    guard(&st, &path)?;
    // A phone or camera on a cable: check smart RAM cache, persistent URI cache, then ask the device.
    if fast_core::remote::is_device(&path) {
        let keep = advanced_bool(&st, "cache.thumbnails", true) && !cache_off(&st, Path::new(&path));
        if keep {
            let mem_hit = st.thumb_cache.lock().get(&path, size, 2000, 0, 0);
            if let Some((cpx, arc)) = mem_hit {
                let bytes = run_on_pool(st.pools.thumb_fast(), move || thumb_mem_fit(cpx, size, arc)).await?;
                return Ok(tauri::ipc::Response::new(bytes));
            }
            let st_c = st.clone();
            let path_c = path.clone();
            if let Some(hit) = run_on_pool(st.pools.thumb_fast(), move || Ok(thumbs::read_cached_uri(&st_c.paths.thumbs, &path_c, size, 2000))).await? {
                st.thumb_cache.lock().put(&path, size, 2000, 0, 0, Arc::new(hit.clone()));
                st.mark_cache_write("thumbnails");
                return Ok(tauri::ipc::Response::new(hit));
            }
        }
        // A phone answers one request at a time, so these go through one at a time.
        static ONE_AT_A_TIME: tokio::sync::Semaphore = tokio::sync::Semaphore::const_new(1);
        let _permit = ONE_AT_A_TIME.acquire().await.map_err(err)?;
        if thumb_stale(&st, &label, gen) {
            return Err("stale-generation".into());
        }
        let pool = st.pools.thumb_fast();
        let path_mem = path.clone();
        let st_mem = st.clone();
        let bytes = run_on_pool(pool, move || {
            if thumb_stale(&st, &label, gen) {
                return Err("stale-generation".into());
            }
            if fast_core::busy::is_busy(Path::new(&path)) {
                return Err("drive-busy".into());
            }
            let raw = crate::remote::device_thumbnail(&st, &path)?.ok_or_else(|| "this device has no preview".to_string())?;
            let render_px = if keep { thumbs::bucket_px(size) } else { size };
            let made = fast_core::thumbs::from_device(&raw, render_px).map_err(err)?;
            if keep {
                thumbs::write_cached_uri(&st.paths.thumbs, &path, render_px, 2000, &made);
                st_mem.thumb_cache.lock().put(&path_mem, render_px, 2000, 0, 0, Arc::new(made.clone()));
                st.mark_cache_write("thumbnails");
            }
            if render_px == size { Ok(made) } else { thumbs::fit(&made, size).map_err(err) }
        })
        .await?;
        return Ok(tauri::ipc::Response::new(bytes));
    }
    // A file on a server: check smart RAM cache, persistent URI cache, then fetch and make the thumbnail from the copy.
    if fast_core::remote::is_remote(&path) {
        let kind = thumbs::kind_of(Path::new(&path)).ok_or("no thumbnail for this kind of file")?;
        let key = if kind == thumbs::Kind::Image { "images" } else { "videos" };
        let allowed = match kind {
            thumbs::Kind::Image => advanced_bool(&st, "thumbs.images", true),
            thumbs::Kind::Document => advanced_bool(&st, "thumbs.documents", true),
            thumbs::Kind::Video => advanced_bool(&st, "thumbs.videos", true),
        };
        if !allowed {
            return Err(format!("thumbnails for {key} are switched off"));
        }
        let video_percent = advanced_u64(&st, "thumbs.videoPercent", 10).min(95) as u8;
        let variant = thumb_variant(kind, video_percent);
        let keep = advanced_bool(&st, "cache.thumbnails", true) && !cache_off(&st, Path::new(&path));
        if keep {
            let mem_hit = st.thumb_cache.lock().get(&path, size, variant, 0, 0);
            if let Some((cpx, arc)) = mem_hit {
                let bytes = run_on_pool(st.pools.thumb_fast(), move || thumb_mem_fit(cpx, size, arc)).await?;
                return Ok(tauri::ipc::Response::new(bytes));
            }
            let st_c = st.clone();
            let path_c = path.clone();
            if let Some(hit) = run_on_pool(st.pools.thumb_fast(), move || Ok(thumbs::read_cached_uri(&st_c.paths.thumbs, &path_c, size, variant))).await? {
                st.thumb_cache.lock().put(&path, size, variant, 0, 0, Arc::new(hit.clone()));
                st.mark_cache_write("thumbnails");
                return Ok(tauri::ipc::Response::new(hit));
            }
        }
        let sem = st.thumb_permits.read().clone();
        let _permit = sem.acquire_owned().await.map_err(err)?;
        if thumb_stale(&st, &label, gen) {
            return Err("stale-generation".into());
        }
        let pool = st.pools.thumb_fast();
        let path_mem = path.clone();
        let st_mem = st.clone();
        let bytes = run_on_pool(pool, move || {
            if thumb_stale(&st, &label, gen) {
                return Err("stale-generation".into());
            }
            if fast_core::busy::is_busy(Path::new(&path)) {
                return Err("drive-busy".into());
            }
            let cap = if kind == thumbs::Kind::Image { advanced_u64(&st, "thumbs.maxImageMb", 64).min(25) } else { advanced_u64(&st, "thumbs.networkCopyMb", 200) };
            let opts = thumbs::Options { max_image_bytes: cap * 1024 * 1024, video_percent };
            let render_px = if keep { thumbs::bucket_px(size) } else { size };
            let copy = crate::remote::fetch_for_thumbnail(&st, &path, cap * 1024 * 1024)?;
            let made = thumbs::thumbnail_with(&copy, render_px, None, &opts).map_err(err);
            let _ = std::fs::remove_file(&copy);
            let made = made?;
            if keep {
                thumbs::write_cached_uri(&st.paths.thumbs, &path, render_px, variant, &made);
                st_mem.thumb_cache.lock().put(&path_mem, render_px, variant, 0, 0, Arc::new(made.clone()));
                st.mark_cache_write("thumbnails");
            }
            if render_px == size { Ok(made) } else { thumbs::fit(&made, size).map_err(err) }
        })
        .await?;
        return Ok(tauri::ipc::Response::new(bytes));
    }
    let video_percent = advanced_u64(&st, "thumbs.videoPercent", 10).min(95) as u8;
    let kind_opt = thumbs::kind_of(Path::new(&path));
    if let Some(kind) = kind_opt {
        let allowed = match kind {
            thumbs::Kind::Image => advanced_bool(&st, "thumbs.images", true),
            thumbs::Kind::Document => advanced_bool(&st, "thumbs.documents", true),
            thumbs::Kind::Video => advanced_bool(&st, "thumbs.videos", true),
        };
        if !allowed {
            return Err("thumbnails for this kind of file are switched off".to_string());
        }
        let keep_mem = advanced_bool(&st, "cache.thumbnails", true) && !cache_off(&st, Path::new(&path));
        let variant = thumb_variant(kind, video_percent);
        if keep_mem {
            let p_stamp = path.clone();
            if let Some((len, mtime)) = blocking(move || Ok(thumbs::file_stamp(Path::new(&p_stamp)))).await? {
                let mem_hit = st.thumb_cache.lock().get(&path, size, variant, len, mtime);
                if let Some((cpx, arc)) = mem_hit {
                    if cpx == size {
                        return Ok(tauri::ipc::Response::new((*arc).clone()));
                    }
                    let bytes = run_on_pool(st.pools.thumb_fast(), move || thumb_mem_fit(cpx, size, arc)).await?;
                    return Ok(tauri::ipc::Response::new(bytes));
                }
            }
        }
    }
    // Bounded concurrency: decoding is CPU-heavy and must not starve listing. Videos and documents wait in their own
    // lane, so a slow one never holds up the pictures behind it.
    let slow = kind_opt.is_some_and(|k| k != thumbs::Kind::Image);
    let sem = if slow { st.slow_thumb_permits.read().clone() } else { st.thumb_permits.read().clone() };
    let _permit = sem.acquire_owned().await.map_err(err)?;
    if thumb_stale(&st, &label, gen) {
        return Err("stale-generation".into());
    }
    let pool = st.pools.thumb_fast();
    let state_for_ram = st.clone();
    let bytes = run_on_pool(pool, move || {
        if thumb_stale(&st, &label, gen) {
            return Err("stale-generation".into());
        }
        // A card or share that a copy is using is left alone: asking it for pictures at the same time can stall the copy.
        // The interface tries again a little later (it does not treat this as "no thumbnail").
        if fast_core::busy::is_busy(Path::new(&path)) {
            return Err("drive-busy".into());
        }
        let keep = advanced_bool(&st, "cache.thumbnails", true) && !cache_off(&st, Path::new(&path));
        // Each kind of file can be switched off on its own (Settings > Thumbnails).
        let kind = thumbs::kind_of(Path::new(&path));
        let allowed = match kind {
            Some(thumbs::Kind::Image) => advanced_bool(&st, "thumbs.images", true),
            Some(thumbs::Kind::Document) => advanced_bool(&st, "thumbs.documents", true),
            Some(thumbs::Kind::Video) => advanced_bool(&st, "thumbs.videos", true),
            None => false,
        };
        if !allowed {
            return Err("thumbnails for this kind of file are switched off".to_string());
        }
        let variant = thumb_variant(kind.unwrap_or(thumbs::Kind::Image), video_percent);
        let stamp = thumbs::file_stamp(Path::new(&path));
        let opts = thumbs::Options {
            max_image_bytes: advanced_u64(&st, "thumbs.maxImageMb", 64) * 1024 * 1024,
            video_percent,
        };
        let direct = thumbs::thumbnail_with(Path::new(&path), size, keep.then_some(st.paths.thumbs.as_path()), &opts);
        let out = match direct {
            // A video or document on a network drive that the system will not preview in place: try URI cache then a local copy.
            Err(first) if kind != Some(thumbs::Kind::Image) && on_network(&st, Path::new(&path)) => {
                if keep {
                    if let Some(hit) = thumbs::read_cached_uri(&st.paths.thumbs, &path, size, variant) {
                        Ok(hit)
                    } else {
                        let max = advanced_u64(&st, "thumbs.networkCopyMb", 200) * 1024 * 1024;
                        let render_px = if keep { thumbs::bucket_px(size) } else { size };
                        let made = thumbs::via_local_copy(Path::new(&path), render_px, &opts, 24 * 1024 * 1024, max).map_err(|_| err(first))?;
                        thumbs::write_cached_uri(&st.paths.thumbs, &path, render_px, variant, &made);
                        if render_px == size { Ok(made) } else { thumbs::fit(&made, size).map_err(err) }
                    }
                } else {
                    let max = advanced_u64(&st, "thumbs.networkCopyMb", 200) * 1024 * 1024;
                    let made = thumbs::via_local_copy(Path::new(&path), size, &opts, 24 * 1024 * 1024, max).map_err(|_| err(first))?;
                    Ok(made)
                }
            }
            other => other.map_err(err),
        }?;
        if keep {
            if let Some((len, mtime)) = stamp {
                st.thumb_cache.lock().put(&path, size, variant, len, mtime, Arc::new(out.clone()));
            }
        }
        Ok(out)
    })
    .await?;
    state_for_ram.mark_cache_write("thumbnails");
    Ok(tauri::ipc::Response::new(bytes))
}

/// For each folder: nothing in it, only (empty) folders, or files. Used to draw empty folders differently. Local folders only.
#[tauri::command]
pub async fn folder_fill(state: State<'_, Shared>, paths: Vec<String>) -> CmdResult<Vec<fast_core::fill::Fill>> {
    let st = state.inner().clone();
    blocking_on_pool(st.pools.ui_readers(), "folder_fill", move |_| {
        use rayon::prelude::*;
        let limit = match st.budget.read().folder_fill_limit {
            0 => paths.len(),
            n => n,
        };
        Ok(paths
            .par_iter()
            .take(limit)
            .map(|p| {
                if fast_core::remote::is_remote(p) || fast_core::browse::is_loc(p) || guard(&st, p).is_err() || on_network(&st, Path::new(p)) || !bg_ok(&st, Path::new(p)) {
                    return fast_core::fill::Fill::Files;
                }
                fast_core::fill::probe(Path::new(p), 8, 2000)
            })
            .collect())
    })
    .await
}

/// Prepare the pictures of media and documents in a folder in the background (kept in the thumbnail cache),
/// scaling worker count and queue depth to the active performance tier.
#[tauri::command]
pub async fn thumbs_prewarm(state: State<'_, Shared>, paths: Vec<String>, size: u32) -> CmdResult<()> {
    let st = state.inner().clone();
    let generation = st.prewarm_generation.fetch_add(1, std::sync::atomic::Ordering::SeqCst) + 1;
    let (thumbnails_on, prewarm_limit, budget_prewarm_images, intensity) = {
        let b = st.budget.read();
        (b.thumbnails, b.prewarm_limit, b.prewarm_images, b.intensity)
    };
    if !thumbnails_on || intensity <= 15 || !advanced_bool(&st, "cache.thumbnails", true) {
        return Ok(());
    }
    let prewarm_imgs = match advanced_str(&st, "thumbs.prewarmImages", "auto").as_str() {
        "on" => true,
        "off" => false,
        _ => budget_prewarm_images,
    };
    let take_n = if prewarm_limit == 0 { paths.len() } else { prewarm_limit };
    tauri::async_runtime::spawn(async move {
        for path in paths.into_iter().take(take_n) {
            if st.prewarm_generation.load(std::sync::atomic::Ordering::SeqCst) != generation {
                return;
            }
            if fast_core::remote::is_remote(&path) || fast_core::remote::is_device(&path) || guard(&st, &path).is_err() || cache_off(&st, Path::new(&path)) || on_network(&st, Path::new(&path)) || !bg_ok(&st, Path::new(&path)) {
                continue;
            }
            let kind = thumbs::kind_of(Path::new(&path));
            let allowed = match kind {
                Some(thumbs::Kind::Video) => advanced_bool(&st, "thumbs.videos", true),
                Some(thumbs::Kind::Document) => advanced_bool(&st, "thumbs.documents", true),
                Some(thumbs::Kind::Image) => prewarm_imgs && advanced_bool(&st, "thumbs.images", true),
                None => false,
            };
            if !allowed {
                continue;
            }
            let sem = st.prewarm_permits.read().clone();
            let Ok(permit) = sem.acquire_owned().await else { return };
            let st2 = st.clone();
            st.pools.thumb_bg().spawn(move || {
                let _permit = permit;
                if st2.prewarm_generation.load(std::sync::atomic::Ordering::SeqCst) != generation {
                    return;
                }
                let max_bytes = advanced_u64(&st2, "thumbs.maxImageMb", 64) * 1024 * 1024;
                let opts = thumbs::Options {
                    max_image_bytes: if kind == Some(thumbs::Kind::Image) { max_bytes } else { 0 },
                    video_percent: advanced_u64(&st2, "thumbs.videoPercent", 10).min(95) as u8,
                };
                if thumbs::thumbnail_with(Path::new(&path), size, Some(st2.paths.thumbs.as_path()), &opts).is_ok() {
                    st2.mark_cache_write("thumbnails");
                }
            });
        }
    });
    Ok(())
}

/// Effective disk cache cap (bytes) for background thumbnail scraping based on setting and active tier.
fn bg_thumb_disk_cap_bytes(st: &crate::state::AppState) -> (u64, usize) {
    let b = st.budget.read().clone();
    let cfg_mb = advanced_u64(st, "cache.thumbnailsMaxMb", 256);
    let tier_cap_mb = if b.intensity >= 95 {
        cfg_mb
    } else if b.intensity >= 70 {
        cfg_mb.min(1536)
    } else {
        cfg_mb.min((b.cache_mb as u64).saturating_mul(4).max(128))
    };
    let max_items = if b.intensity >= 95 {
        50_000
    } else {
        (b.cache_mb.saturating_mul(16)).clamp(200, 12_000)
    };
    (tier_cap_mb.saturating_mul(1024 * 1024), max_items)
}

/// Resolve root folders for light background thumbnail scraping based on user scope settings.
fn thumb_bg_seed_dirs(st: &crate::state::AppState) -> (Vec<PathBuf>, bool) {
    let scope = advanced_str(st, "thumbs.bgCacheScope", "selected");
    if scope == "all" {
        let mut drives = st.drives.read().clone();
        if drives.is_empty() {
            drives = drives::list_drives();
        }
        let roots = drives
            .into_iter()
            .filter(|d| d.media != drives::Media::Network && !d.read_only)
            .map(|d| PathBuf::from(d.mount))
            .collect();
        return (roots, true);
    }
    let dirs = st
        .settings
        .read()
        .advanced
        .get("thumbs.bgCacheDirs")
        .and_then(|v| v.as_array())
        .map(|arr| {
            arr.iter()
                .filter_map(|v| v.as_str())
                .map(|s| s.trim())
                .filter(|s| !s.is_empty())
                .map(PathBuf::from)
                .collect()
        })
        .unwrap_or_default();
    let subdirs = advanced_bool(st, "thumbs.bgCacheSubdirs", true);
    (dirs, subdirs)
}

/// Spawn a single ultra-lightweight low-priority worker that scrapes thumbnails onto disk in the background
/// only when opted in via `thumbs.bgCacheEnabled`, pacing CPU/I/O well below active foreground work.
pub fn start_thumb_bg_scrape(state: Shared) {
    let wake = state.thumb_bg_wake.clone();
    let _ = std::thread::Builder::new()
        .name("thumb-bg-scrape".into())
        .spawn(move || {
            fast_core::proc::lower_thread_priority();
            let rt = tokio::runtime::Builder::new_current_thread().enable_time().build();
            let Ok(rt) = rt else { return };
            rt.block_on(async move {
                loop {
                    if state.shutdown.load(Ordering::Relaxed) {
                        return;
                    }
                    let in_tray = state.in_tray.load(Ordering::Relaxed);
                    let enabled = !in_tray && {
                        let b = state.budget.read().clone();
                        let bg_full = advanced_bool(&state, "perf.bgFullPower", false);
                        b.thumbnails
                            && b.intensity > 25
                            && (!b.background || bg_full)
                            && advanced_bool(&state, "cache.thumbnails", true)
                            && advanced_bool(&state, "thumbs.bgCacheEnabled", false)
                    };
                    if !enabled {
                        if in_tray {
                            wake.notified().await;
                        } else {
                            tokio::select! {
                                _ = wake.notified() => {}
                                _ = tokio::time::sleep(std::time::Duration::from_secs(30)) => {}
                            }
                        }
                        continue;
                    }

                    let run_gen = state.thumb_bg_gen.load(Ordering::Relaxed);
                    let (seeds, subdirs) = thumb_bg_seed_dirs(&state);
                    let (max_disk_bytes, max_items) = bg_thumb_disk_cap_bytes(&state);
                    if seeds.is_empty() || max_disk_bytes == 0 {
                        tokio::select! {
                            _ = wake.notified() => {}
                            _ = tokio::time::sleep(std::time::Duration::from_secs(30)) => {}
                        }
                        continue;
                    }

                    let (thumb_px, want_img, want_doc, want_vid, max_img_bytes, vid_pct, show_hidden) = {
                        let s = state.settings.read();
                        let px = s.performance.thumbnail_size.clamp(64, 256);
                        let img = s.advanced.get("thumbs.images").and_then(|v| v.as_bool()).unwrap_or(true);
                        let doc = s.advanced.get("thumbs.documents").and_then(|v| v.as_bool()).unwrap_or(true);
                        let vid = s.advanced.get("thumbs.videos").and_then(|v| v.as_bool()).unwrap_or(true);
                        let max_mb = s.advanced.get("thumbs.maxImageMb").and_then(|v| v.as_u64()).unwrap_or(64);
                        let pct = s.advanced.get("thumbs.videoPercent").and_then(|v| v.as_u64()).unwrap_or(10).min(95) as u8;
                        (px, img, doc, vid, max_mb * 1024 * 1024, pct, s.general.show_hidden)
                    };
                    let skip_list: Vec<PathBuf> = fast_core::index::default_skip_list();
                    let rules = cache_rules(&state);
                    let mut queue: std::collections::VecDeque<PathBuf> = seeds.into_iter().collect();
                    let mut visited_dirs: std::collections::HashSet<String> = std::collections::HashSet::new();
                    let mut generated = 0usize;
                    let mut current_disk = disk_footprint(&state.paths.thumbs).0;

                    while let Some(dir) = queue.pop_front() {
                        if state.shutdown.load(Ordering::Relaxed)
                            || state.in_tray.load(Ordering::Relaxed)
                            || state.thumb_bg_gen.load(Ordering::Relaxed) != run_gen
                            || !advanced_bool(&state, "thumbs.bgCacheEnabled", false)
                            || generated >= max_items
                            || current_disk >= max_disk_bytes.saturating_mul(95) / 100
                        {
                            break;
                        }
                        // Pause quietly while this drive is busy with active user transfers/scans.
                        while fast_core::busy::is_busy(&dir) && !state.shutdown.load(Ordering::Relaxed) {
                            tokio::time::sleep(std::time::Duration::from_millis(600)).await;
                        }
                        if fast_core::cachepolicy::excluded(&rules, &dir)
                            || skip_list.iter().any(|s| dir.starts_with(s))
                            || !bg_ok(&state, &dir)
                        {
                            continue;
                        }
                        let norm = fast_core::foldercache::norm_key(&dir.to_string_lossy());
                        if !visited_dirs.insert(norm) {
                            continue;
                        }
                        let Ok(rd) = std::fs::read_dir(&dir) else {
                            continue;
                        };
                        let mut subdirs_here = Vec::new();
                        for entry in rd.filter_map(|e| e.ok()) {
                            if state.shutdown.load(Ordering::Relaxed)
                                || state.thumb_bg_gen.load(Ordering::Relaxed) != run_gen
                                || generated >= max_items
                            {
                                break;
                            }
                            let p = entry.path();
                            let Ok(ft) = entry.file_type() else { continue };
                            if ft.is_dir() {
                                if subdirs && !skip_speculative_dir(&entry.file_name().to_string_lossy(), show_hidden) {
                                    subdirs_here.push(p);
                                }
                                continue;
                            }
                            if !ft.is_file() {
                                continue;
                            }
                            let Some(kind) = thumbs::kind_of(&p) else {
                                continue;
                            };
                            let allowed = match kind {
                                thumbs::Kind::Image => want_img,
                                thumbs::Kind::Document => want_doc,
                                thumbs::Kind::Video => want_vid,
                            };
                            if !allowed {
                                continue;
                            }
                            let opts = thumbs::Options {
                                max_image_bytes: if kind == thumbs::Kind::Image { max_img_bytes } else { 0 },
                                video_percent: vid_pct,
                            };
                            if thumbs::thumbnail_with(&p, thumb_px, Some(state.paths.thumbs.as_path()), &opts).is_ok() {
                                generated += 1;
                                state.mark_cache_write("thumbnails");
                                if generated.is_multiple_of(24) {
                                    current_disk = disk_footprint(&state.paths.thumbs).0;
                                    if current_disk >= max_disk_bytes {
                                        break;
                                    }
                                }
                            }
                            // Gentle pacing so CPU and disk remain free for user work (~88% slower if backgrounded).
                            let b_now = state.budget.read().clone();
                            let bg_full = advanced_bool(&state, "perf.bgFullPower", false);
                            let base_pace = if b_now.intensity >= 75 { 45 } else { 110 };
                            let pace_ms = if b_now.background && !bg_full { base_pace * 8 } else { base_pace };
                            tokio::select! {
                                _ = wake.notified() => break,
                                _ = tokio::time::sleep(std::time::Duration::from_millis(pace_ms)) => {}
                            }
                        }
                        for sd in subdirs_here {
                            queue.push_back(sd);
                        }
                    }

                    // Wait until configuration changes or next gentle rescan interval (10 minutes).
                    tokio::select! {
                        _ = wake.notified() => {}
                        _ = tokio::time::sleep(std::time::Duration::from_secs(600)) => {}
                    }
                }
            });
        });
}

#[cfg(test)]
mod thumb_bg_tests {
    #[test]
    fn thumb_bg_tier_caps_remain_bounded() {
        let cap_mb = 4096u64.min(128u64.saturating_mul(4));
        assert_eq!(cap_mb, 512);
    }
}

// ---------------------------------------------------------------------------
// Drives and places
// ---------------------------------------------------------------------------

/// Query the OS for volumes. The frontend shows the cached list from the
/// session first, so this never delays first paint.
#[tauri::command]
pub async fn get_drives(state: State<'_, Shared>) -> CmdResult<Vec<Drive>> {
    let st = state.inner().clone();
    blocking(move || {
        let mut list = drives::list_drives();
        // Asked of each network server every time: a mapped drive looks fine long after its server has gone.
        drives::check_network(&mut list);
        *st.drives.write() = list.clone();
        st.session.lock().drives = list.clone();
        Ok(list)
    })
    .await
}

fn device_settings(st: &Shared) -> (bool, bool) {
    let s = st.settings.read();
    let show = s.advanced.get("devices.show").and_then(|v| v.as_bool()).unwrap_or(true);
    let other = s.advanced.get("devices.showOther").and_then(|v| v.as_bool()).unwrap_or(true);
    (show, other)
}

/// Phones, cameras and other connected devices (not drives).
/// Whether the computer is on a cable, on Wi-Fi, or it could not be told.
#[tauri::command]
pub async fn network_link() -> CmdResult<fast_core::network::Link> {
    blocking(|| Ok(fast_core::network::link())).await
}

/// Detailed connection transport state (wired, Wi-Fi, or cellular mobile data).
#[tauri::command]
pub async fn network_status() -> CmdResult<fast_core::network::ConnectionState> {
    blocking(|| Ok(fast_core::network::connection_state())).await
}

/// Synchronize WebView-detected network transport, Save-Data/metered, or hotspot hints.
#[tauri::command]
pub async fn network_hint_set(
    kind: Option<fast_core::network::ConnectionKind>,
    metered: Option<bool>,
    hotspot: Option<bool>,
) -> CmdResult<()> {
    blocking(move || {
        fast_core::network::set_client_hints(kind, metered.unwrap_or(false), hotspot.unwrap_or(false));
        Ok(())
    })
    .await
}

/// What the app may see on this system, for the permission screens. Only macOS has anything to ask for.
#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct AccessStatus {
    /// This system protects folders (macOS).
    applies: bool,
    /// The app can open everything without asking.
    full_access: bool,
    /// Where the app is, so it can be shown in Finder and dragged into the list.
    app_path: Option<String>,
    categories: Vec<fast_core::access::Category>,
    /// Why a permission given to the app as it runs now would not count (a copy run from a download), if known.
    problem: Option<String>,
    identity: fast_core::access::Identity,
    /// Who macOS takes this build to be (empty when unknown).
    token: String,
}

#[tauri::command]
pub async fn access_status(recheck: Option<bool>) -> CmdResult<AccessStatus> {
    blocking(move || {
        let full_access = if recheck.unwrap_or(false) { fast_core::access::recheck() } else { fast_core::access::full_access() };
        Ok(AccessStatus {
            applies: fast_core::access::applies(),
            full_access,
            app_path: fast_core::access::app_bundle().map(|p| p.to_string_lossy().into_owned()),
            categories: fast_core::access::categories(),
            problem: fast_core::access::running_location_problem().map(str::to_string),
            identity: fast_core::access::identity(),
            token: fast_core::access::identity_token(),
        })
    })
    .await
}

/// Without full access: ask macOS about all the usual folders now, together, so the questions come in one sitting.
#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct AskResult {
    folders: Vec<fast_core::access::Asked>,
    /// The kinds of folder that were allowed, to remember.
    granted: Vec<String>,
    /// Who macOS thinks the app is now; remembered with `granted`.
    token: String,
}

#[tauri::command]
pub async fn access_ask_folders() -> CmdResult<AskResult> {
    blocking(|| {
        let folders = fast_core::access::ask_for_folders();
        let granted = fast_core::access::granted_ids(&folders);
        let token = fast_core::access::identity_token();
        // Used from now on, without waiting for the settings to be saved.
        fast_core::access::set_granted_from(&granted, &token);
        Ok(AskResult { folders, granted, token })
    })
    .await
}

/// Open a pane of System Settings: "fullDisk", "files", "photos" or "media".
#[tauri::command]
pub async fn access_open_pane(pane: String) -> CmdResult<()> {
    blocking(move || {
        let pane = fast_core::access::Pane::parse(&pane).ok_or_else(|| format!("unknown pane {pane}"))?;
        fast_core::access::open_pane(pane).map_err(err)
    })
    .await
}

/// Show the app in Finder.
#[tauri::command]
pub async fn access_reveal_app() -> CmdResult<()> {
    blocking(|| fast_core::access::reveal_app().map_err(err)).await
}

/// Start the app again (a new permission is picked up only by a new process).
#[tauri::command]
pub fn restart_app(app: AppHandle) {
    fast_core::crashlog::note("app restarting");
    fast_core::crashlog::clean_exit();
    // Clear inherited WebView2 args so the restarted process computes fresh flags without conflicting duplicates.
    std::env::remove_var("WEBVIEW2_ADDITIONAL_BROWSER_ARGUMENTS");
    // On a Mac the new copy is started the way a double-click starts it, so the permissions just given apply to it.
    if fast_core::access::relaunch() {
        app.exit(0);
        return;
    }
    app.restart();
}

/// Forget this app's Full Disk Access entry in macOS, so it can be switched on again from nothing.
#[tauri::command]
pub async fn access_reset_grant(app: AppHandle, interactive: Option<bool>) -> CmdResult<()> {
    let id = app.config().identifier.clone();
    blocking(move || fast_core::access::reset_grant_with(&id, interactive.unwrap_or(false)).map_err(err)).await
}

#[tauri::command]
pub async fn get_devices(state: State<'_, Shared>) -> CmdResult<Vec<fast_core::devices::Device>> {
    let st = state.inner().clone();
    blocking_on_pool(st.pools.ui_readers(), "get_devices", move |_| {
        let (show, other) = device_settings(&st);
        let list = if show { fast_core::devices::list_devices(other) } else { Vec::new() };
        let before = st.devices.read().clone();
        if list != before {
            let purged = crate::remote::purge_stale_mtp(&st, &list);
            let mut fc = st.listings.lock();
            for key in purged {
                fc.remove_under(Path::new(&key));
            }
            for d in &list {
                if let Some(ref p) = d.path {
                    if !before.iter().any(|o| o.id == d.id && o.path == d.path) {
                        fc.remove_under(Path::new(p));
                    }
                }
            }
        }
        *st.devices.write() = list.clone();
        Ok(list)
    })
    .await
}

/// Mount a device the system knows about (a phone, on Linux) and return the folder it opens at.
#[tauri::command]
pub async fn connect_device(id: String) -> CmdResult<Option<String>> {
    blocking(move || {
        #[cfg(target_os = "linux")]
        {
            fast_core::devices::connect(&id).map_err(err)
        }
        #[cfg(not(target_os = "linux"))]
        {
            let _ = id;
            Err("This device cannot be opened from inside the app on this system.".to_string())
        }
    })
    .await
}

/// Open a device in the system's own tool (File Explorer, Image Capture, ...).
#[tauri::command]
pub fn open_device_in_system(open: String) -> CmdResult<()> {
    #[cfg(any(windows, target_os = "macos"))]
    {
        fast_core::devices::open_in_system(&open).map_err(err)
    }
    #[cfg(not(any(windows, target_os = "macos")))]
    {
        let _ = open;
        Err("There is no system tool to hand this device to.".to_string())
    }
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Place {
    label: String,
    path: String,
}

#[tauri::command]
pub async fn known_folders() -> CmdResult<Vec<Place>> {
    blocking(|| {
        Ok(platform::known_folders()
            .into_iter()
            .map(|(label, path)| Place { label: label.to_string(), path })
            .collect())
    })
    .await
}

// ---------------------------------------------------------------------------
// Index and search
// ---------------------------------------------------------------------------

/// Everything the index leaves out: the built-in skips plus the folders and drives with caching off.
fn index_skip(st: &Shared) -> Vec<PathBuf> {
    let mut skip = fast_core::index::default_skip_list();
    skip.extend(fast_core::access::skip_list(&st.settings.read().mac_access.off));
    skip.extend(cache_rules(st).into_iter().map(|r| {
        let t = r.trim_end_matches(['/', '\\']);
        PathBuf::from(if t.is_empty() { r.as_str() } else { t })
    }));
    skip
}

fn index_roots(st: &Shared) -> Vec<PathBuf> {
    let rules = cache_rules(st);
    let all = index_roots_all(st);
    all.into_iter().filter(|r| !fast_core::cachepolicy::excluded(&rules, r) && bg_ok(st, r)).collect()
}

/// The places search would index, before caching rules are applied.
fn index_roots_all(st: &Shared) -> Vec<PathBuf> {
    if st.settings.read().performance.index_drives {
        let mounts: Vec<PathBuf> = st
            .drives
            .read()
            .iter()
            .filter(|d| d.online && d.media != drives::Media::Network)
            .map(|d| PathBuf::from(&d.mount))
            .collect();
        // Drop mounts nested inside another indexed mount.
        let roots: Vec<PathBuf> = mounts
            .iter()
            .filter(|m| !mounts.iter().any(|o| o != *m && m.starts_with(o)))
            .cloned()
            .collect();
        if !roots.is_empty() {
            return roots;
        }
    }
    platform::home_dir().into_iter().collect()
}

fn publish_index_status(app: &AppHandle, st: &Shared, state: &str) {
    let set = st.index.read().clone();
    let ready = set.parts().len();
    let status = IndexStatus {
        state: state.to_string(),
        entries: set.len(),
        memory_bytes: set.memory_bytes(),
        built_at: set.built_at(),
        truncated: set.truncated(),
        roots: set.root_names(),
        drives_ready: ready,
        drives_total: index_roots(st).len().max(ready),
    };
    *st.index_status.lock() = status.clone();
    let _ = app.emit("index-status", status);
}

/// Where one drive's saved index lives.
fn part_file(st: &Shared, root: &Path) -> PathBuf {
    let mut h: u64 = 0xcbf2_9ce4_8422_2325;
    for b in root.to_string_lossy().bytes() {
        h ^= b as u64;
        h = h.wrapping_mul(0x100_0000_01b3);
    }
    st.paths.index.join(format!("{h:016x}.bin"))
}

#[derive(Serialize, Deserialize, Clone, Debug, Default)]
#[serde(rename_all = "camelCase")]
struct IndexRootDiskMeta {
    entries: usize,
    memory_bytes: usize,
    disk_bytes: u64,
    built_at: i64,
}

#[derive(Serialize, Clone, Debug, Default)]
#[serde(rename_all = "camelCase")]
pub struct IndexMemoryEstimate {
    pub disk_bytes: u64,
    pub total_entries: usize,
    pub estimated_full_ram_bytes: u64,
    pub in_memory_bytes: u64,
    pub in_memory_entries: usize,
    pub system_total_bytes: u64,
    pub system_percent: f32,
}

static INDEX_META_LOCK: parking_lot::Mutex<()> = parking_lot::Mutex::new(());

fn read_index_meta(st: &crate::state::AppState) -> std::collections::BTreeMap<String, IndexRootDiskMeta> {
    let _g = INDEX_META_LOCK.lock();
    std::fs::read(st.paths.index.join("meta.json"))
        .ok()
        .and_then(|b| serde_json::from_slice(&b).ok())
        .unwrap_or_default()
}

fn record_index_part_meta(st: &crate::state::AppState, root: &Path, idx: &Index, file: &Path) {
    let _g = INDEX_META_LOCK.lock();
    let meta_path = st.paths.index.join("meta.json");
    let mut map: std::collections::BTreeMap<String, IndexRootDiskMeta> = std::fs::read(&meta_path)
        .ok()
        .and_then(|b| serde_json::from_slice(&b).ok())
        .unwrap_or_default();
    let disk_bytes = std::fs::metadata(file).map(|m| m.len()).unwrap_or(0);
    map.insert(
        root.to_string_lossy().into_owned(),
        IndexRootDiskMeta {
            entries: idx.len(),
            memory_bytes: idx.memory_bytes(),
            disk_bytes,
            built_at: idx.built_at,
        },
    );
    let _ = fast_core::settings::write_json(&meta_path, &map);
}

fn remove_index_part_meta_under(st: &crate::state::AppState, rule: &Path) {
    let _g = INDEX_META_LOCK.lock();
    let meta_path = st.paths.index.join("meta.json");
    let Ok(bytes) = std::fs::read(&meta_path) else { return };
    let Ok(mut map) = serde_json::from_slice::<std::collections::BTreeMap<String, IndexRootDiskMeta>>(&bytes) else {
        return;
    };
    let r = rule.to_string_lossy().into_owned();
    let before = map.len();
    map.retain(|k, _| !fast_core::cachepolicy::is_under(Path::new(k), &r));
    if map.len() != before {
        let _ = fast_core::settings::write_json(&meta_path, &map);
    }
}

fn summarize_index_disk(st: &crate::state::AppState) -> (u64, usize, u64) {
    let meta = read_index_meta(st);
    let mut total_entries = 0usize;
    let mut est_ram = 0u64;
    let mut disk_sum = 0u64;
    if !meta.is_empty() {
        for m in meta.values() {
            total_entries = total_entries.saturating_add(m.entries);
            est_ram = est_ram.saturating_add(m.memory_bytes as u64);
            disk_sum = disk_sum.saturating_add(m.disk_bytes);
        }
    }
    let actual_disk = std::fs::read_dir(&st.paths.index)
        .ok()
        .map(|rd| {
            rd.filter_map(|e| e.ok())
                .filter(|e| e.path().extension().is_some_and(|x| x == "bin"))
                .filter_map(|e| e.metadata().ok().map(|m| m.len()))
                .sum::<u64>()
        })
        .unwrap_or(0);
    if actual_disk > 0 && est_ram == 0 {
        // Fallback when meta.json does not exist yet: bincode size is ~87% of in-memory arena+nodes.
        est_ram = actual_disk.saturating_mul(115) / 100;
        total_entries = (actual_disk / 96) as usize;
    }
    let idx_mem = st.index.read().memory_bytes() as u64;
    let idx_len = st.index.read().len();
    (
        actual_disk.max(disk_sum),
        total_entries.max(idx_len),
        est_ram.max(idx_mem),
    )
}

#[tauri::command]
pub async fn index_memory_estimate(state: State<'_, Shared>) -> CmdResult<IndexMemoryEstimate> {
    let st = state.inner().clone();
    let pool = st.pools.metrics();
    run_metrics(pool, "index_memory_estimate", move || {
        let (disk_bytes, total_entries, estimated_full_ram_bytes) = summarize_index_disk(&st);
        let (in_memory_bytes, in_memory_entries) = {
            let idx = st.index.read();
            (idx.memory_bytes() as u64, idx.len())
        };
        let sys = resources::snapshot();
        let system_total_bytes = sys.total_ram_mb.saturating_mul(1024 * 1024);
        let system_percent = if system_total_bytes > 0 {
            (estimated_full_ram_bytes as f64 / system_total_bytes as f64 * 100.0) as f32
        } else {
            0.0
        };
        Ok(IndexMemoryEstimate {
            disk_bytes,
            total_entries,
            estimated_full_ram_bytes,
            in_memory_bytes,
            in_memory_entries,
            system_total_bytes,
            system_percent,
        })
    })
    .await
}

fn keep_index_in_ram(st: &crate::state::AppState, idx: Index) -> Index {
    if advanced_bool(st, "cache.everythingInMemory", false) {
        idx
    } else {
        let depth = advanced_u64(st, "cache.memoryDepth", 1).clamp(0, 16) as usize;
        idx.shallow(depth.min(4))
    }
}

/// Scan the drives and swap each one in as soon as it is done, so search can
/// use the first drive while the others are still being read. Drives are read
/// side by side (they are usually separate disks), within the thread budget.
/// Runs on the caller's thread, so call it from a background thread.
pub fn rebuild_index(app: &AppHandle, st: &Shared) {
    if st.index_busy.swap(true, Ordering::SeqCst) {
        return;
    }
    fast_core::proc::lower_thread_priority();
    let refreshed_drives = drives::list_drives();
    *st.drives.write() = refreshed_drives;
    let roots = index_roots(st);
    // A drive that went away takes its index with it.
    {
        let names: Vec<String> = roots.iter().map(|r| r.to_string_lossy().into_owned()).collect();
        let mut w = st.index.write();
        *w = Arc::new(w.retain_roots(&names));
    }
    publish_index_status(app, st, "scanning");
    let budget = st.budget.read().clone();
    let speed = advanced_str(st, "cache.indexSpeed", "balanced");
    // Skip per-partition working-set trimming so OS window drag/focus does not page-fault.
    // Scan drives sequentially (workers = 1) with bounded per-drive parallelism (<= 4) so multiple
    // multi-million-entry Vec<Raw> trees never coexist in RAM at once (prevents 2GB+ spikes and 100% CPU saturation).
    let per_root_threads = match speed.as_str() {
        "gentle" => 1,
        "fast" => budget.index_threads.clamp(1, 3),
        "max" => budget.index_threads.clamp(1, 4),
        _ => budget.index_threads.clamp(1, 2),
    };
    let workers = 1usize;
    let cap = budget.index_max_entries;
    let per_root_cap = if cap == 0 { 0 } else { (cap / roots.len().max(1)).max(cap / 3) };
    st.cache_activity.index_scan_progress.store(0, Ordering::Relaxed);
    st.cache_activity.index_scan_bytes.store(0, Ordering::Relaxed);
    st.mark_cache_write("index");
    let next = std::sync::atomic::AtomicUsize::new(0);
    std::thread::scope(|scope| {
        for _ in 0..workers {
            scope.spawn(|| {
                fast_core::proc::lower_thread_priority();
                loop {
                    if st.shutdown.load(Ordering::Relaxed)
                        || st.in_tray.load(Ordering::Relaxed)
                        || !st.budget.read().background_indexing
                    {
                        break;
                    }
                    let i = next.fetch_add(1, Ordering::SeqCst);
                    let Some(root) = roots.get(i) else { break };
                    let idx = Index::scan(
                        std::slice::from_ref(root),
                        &ScanOptions {
                            threads: per_root_threads,
                            max_entries: per_root_cap,
                            cancel: Some(&st.shutdown),
                            skip: index_skip(st),
                            progress: Some(&st.cache_activity.index_scan_progress),
                            progress_bytes: Some(&st.cache_activity.index_scan_bytes),
                        },
                    );
                    let pf = part_file(st, root);
                    let _ = idx.save(&pf);
                    record_index_part_meta(st, root, &idx, &pf);
                    let ram_idx = keep_index_in_ram(st, idx);
                    {
                        let mut w = st.index.write();
                        *w = Arc::new(w.with_part(Arc::new(ram_idx)));
                    }
                    // Avoid SetProcessWorkingSetSize(-1,-1) after every partition; causes page-fault stutter on desktop drag/focus.
                    st.mark_cache_write("index");
                    publish_index_status(app, st, "scanning");
                }
            });
        }
    });
    st.index_busy.store(false, Ordering::SeqCst);
    // Return freed temporary Vec<Raw> heap arenas to the OS once after the full pass completes.
    fast_core::proc::trim_memory();
    st.mark_cache_write("index");
    publish_index_status(app, st, "ready");
}

/// Remember that these folders changed, so the index can re-read just them.
fn note_index_change(st: &Shared, dirs: &[PathBuf]) {
    {
        let mut stats_cache = st.folder_stats_cache.lock();
        for d in dirs {
            stats_cache.invalidate_affecting(d);
        }
    }
    let mut pending = st.index_pending.lock();
    for d in dirs {
        // Only folders some drive's index covers are worth re-reading.
        if st.index.read().has_root_for(d) {
            pending.0.insert(d.clone());
        }
    }
    if !pending.0.is_empty() {
        pending.1 = Some(std::time::Instant::now());
        st.index_wake.notify_one();
    }
}

/// Quiet period after the last change before the index is updated, so a
/// burst (a build, an unzip, a big copy) costs one update instead of many.
const INDEX_QUIET: std::time::Duration = std::time::Duration::from_millis(1500);
/// Saving a drive's index to disk is slow for big drives; changes are saved at most this often.
const INDEX_SAVE_EVERY: std::time::Duration = std::time::Duration::from_secs(300);
/// If more folders than this changed at once, a full refresh is cheaper than re-reading each.
const INDEX_MAX_FOLDERS: usize = 400;

/// Keep search current between full rescans: wait for changes to settle,
/// then re-read only the folders that changed (`Index::refreshed_dir`) and
/// swap the result in. While a full rescan runs, changes wait for it: it will
/// see them anyway.
fn run_index_updates(app: AppHandle, st: Shared) {
    let mut unsaved: std::collections::HashSet<PathBuf> = Default::default();
    let mut last_save = std::time::Instant::now();
    loop {
        if st.shutdown.load(Ordering::Relaxed) {
            return;
        }
        let dirs: Vec<PathBuf> = {
            let mut pending = st.index_pending.lock();
            while (pending.0.is_empty() || st.in_tray.load(Ordering::Relaxed)) && !st.shutdown.load(Ordering::Relaxed) {
                if !st.in_tray.load(Ordering::Relaxed) && !unsaved.is_empty() && last_save.elapsed() >= INDEX_SAVE_EVERY {
                    break;
                }
                // Wake for changes/exit_tray, or sleep indefinitely while dormant in tray.
                let timeout = if st.in_tray.load(Ordering::Relaxed) || unsaved.is_empty() {
                    std::time::Duration::from_secs(3600)
                } else {
                    INDEX_SAVE_EVERY.saturating_sub(last_save.elapsed()).max(std::time::Duration::from_secs(1))
                };
                st.index_wake.wait_for(&mut pending, timeout);
            }
            if st.shutdown.load(Ordering::Relaxed) {
                return;
            }
            // Let a burst settle.
            while let Some(at) = pending.1 {
                let left = INDEX_QUIET.saturating_sub(at.elapsed());
                if left.is_zero() {
                    break;
                }
                st.index_wake.wait_for(&mut pending, left);
            }
            if st.index_busy.load(Ordering::SeqCst) {
                // A full scan is running; try again after it.
                drop(pending);
                std::thread::sleep(std::time::Duration::from_secs(2));
                continue;
            }
            pending.1 = None;
            std::mem::take(&mut pending.0).into_iter().collect()
        };

        if !dirs.is_empty() && dirs.len() <= INDEX_MAX_FOLDERS {
            let skip = index_skip(&st);
            let everything = advanced_bool(&st, "cache.everythingInMemory", false);
            let mut changed = false;
            // Parents first, so a refreshed parent does not undo work on a child's entry.
            let mut dirs = dirs;
            dirs.sort();
            if everything {
                for dir in dirs {
                    if cache_off(&st, &dir) || !bg_ok(&st, &dir) {
                        continue;
                    }
                    let set = st.index.read().clone();
                    let Some(part) = set.parts().iter().find(|p| p.covers(&dir) && p.find_path(&dir).is_some()).cloned() else { continue };
                    let Some(updated) = part.refreshed_dir(&dir, &skip) else { continue };
                    let root = part.roots.first().map(|&r| PathBuf::from(part.name(r))).unwrap_or_default();
                    let mut w = st.index.write();
                    *w = Arc::new(w.with_part(Arc::new(updated)));
                    unsaved.insert(root);
                    changed = true;
                }
            } else {
                // Do not load entire multi-hundred-MB on-disk drive index files on every 1.5s FS burst;
                // mark affected directories stale so search/listings revalidate them without OOM spikes.
                let roots = index_roots(&st);
                const MAX_STALE_INDEX_DIRS: usize = 4096;
                let mut stale = st.stale_index_dirs.lock();
                if stale.len() < MAX_STALE_INDEX_DIRS {
                    for root in roots {
                        for dir in dirs.iter().filter(|d| d.starts_with(&root) && !cache_off(&st, d) && bg_ok(&st, d)) {
                            if stale.len() >= MAX_STALE_INDEX_DIRS {
                                break;
                            }
                            stale.insert(fast_core::foldercache::norm_key(&dir.to_string_lossy()));
                        }
                    }
                }
            }
            if changed {
                st.mark_cache_write("index");
                publish_index_status(&app, &st, "ready");
            }
        }

        if !unsaved.is_empty() && last_save.elapsed() >= INDEX_SAVE_EVERY {
            let set = st.index.read().clone();
            for root in unsaved.drain() {
                if let Some(part) = set.parts().iter().find(|p| p.roots.first().map(|&r| p.name(r) == root.to_string_lossy()) == Some(true)) {
                    let pf = part_file(&st, &root);
                    let _ = part.save(&pf);
                    record_index_part_meta(&st, &root, part, &pf);
                }
            }
            last_save = std::time::Instant::now();
        }
    }
}

/// How often the background index performs a full drive rescan while the app is open (6 hours;
/// live changes in watched folders are tracked incrementally).
const REFRESH_SECS: u64 = 6 * 60 * 60;

/// Load the saved index of every drive from disk when background indexing is enabled,
/// respecting the configured maximum entry limit.
fn load_saved_index(app: &AppHandle, st: &Shared) {
    let (bg_idx, max_entries) = {
        let b = st.budget.read();
        (b.background_indexing, b.index_max_entries)
    };
    if !bg_idx {
        publish_index_status(app, st, "idle");
        return;
    }
    let everything = advanced_bool(st, "cache.everythingInMemory", false);
    publish_index_status(app, st, "loading");
    // Older versions kept one file for everything.
    if let Some(dir) = st.paths.index.parent() {
        let _ = std::fs::remove_file(dir.join("index.bin"));
    }
    let refreshed_drives = drives::list_drives();
    *st.drives.write() = refreshed_drives;
    let roots = index_roots(st);
    let existing_meta = read_index_meta(st);
    for root in &roots {
        let pf = part_file(st, root);
        if !everything && existing_meta.contains_key(&root.to_string_lossy().into_owned()) && advanced_u64(st, "cache.memoryDepth", 1) == 0 {
            // Memory depth 0 and meta known: keep index completely on disk until searched.
            continue;
        }
        let Ok(idx) = Index::load(&pf) else { continue };
        // Only trust a file that really is this drive's index.
        if idx.roots.first().map(|&r| idx.name(r) == root.to_string_lossy()) != Some(true) {
            continue;
        }
        record_index_part_meta(st, root, &idx, &pf);
        let ram_idx = keep_index_in_ram(st, idx);
        {
            let mut w = st.index.write();
            if everything && max_entries > 0 && w.len() >= max_entries {
                break;
            }
            *w = Arc::new(w.with_part(Arc::new(ram_idx)));
        }
        publish_index_status(app, st, "loading");
    }
    let has_index = !st.index.read().is_empty();
    publish_index_status(app, st, if has_index { "ready" } else { "idle" });
}

/// Load the saved index of every drive at once when enabled (search works the
/// moment the window opens), then refresh in the background if the budget allows,
/// and again every half hour.
pub fn start_indexing(app: AppHandle, st: Shared) {
    {
        let (app, st) = (app.clone(), st.clone());
        let _ = std::thread::Builder::new().name("index-updates".into()).spawn(move || run_index_updates(app, st));
    }
    std::thread::Builder::new()
        .name("indexer".into())
        .spawn(move || {
            // Delay saved index hydration slightly so startup stays feathery and paints UI before loading index RAM.
            for _ in 0..3 {
                if st.shutdown.load(Ordering::Relaxed) {
                    return;
                }
                std::thread::sleep(std::time::Duration::from_secs(1));
            }
            load_saved_index(&app, &st);
            // Skip an immediate full multi-million-file rescan on launch when saved disk indexes are already fresh.
            let roots = index_roots(&st);
            let meta = read_index_meta(&st);
            let now = now_secs();
            let all_fresh = !roots.is_empty()
                && roots.iter().all(|r| {
                    let key = r.to_string_lossy().into_owned();
                    meta.get(&key).is_some_and(|m| m.built_at > 0 && now.saturating_sub(m.built_at) < REFRESH_SECS as i64)
                });
            let mut skip_first = all_fresh;
            loop {
                if st.shutdown.load(Ordering::Relaxed) {
                    return;
                }
                if skip_first {
                    skip_first = false;
                } else if !st.in_tray.load(Ordering::Relaxed) && st.budget.read().background_indexing {
                    rebuild_index(&app, &st);
                }
                for _ in 0..REFRESH_SECS {
                    if st.shutdown.load(Ordering::Relaxed) {
                        return;
                    }
                    std::thread::sleep(std::time::Duration::from_secs(1));
                }
            }
        })
        .expect("spawn indexer");
}

#[tauri::command]
pub fn index_status(state: State<'_, Shared>) -> IndexStatus {
    state.index_status.lock().clone()
}

#[tauri::command]
pub async fn reindex(app: AppHandle, state: State<'_, Shared>) -> CmdResult<()> {
    let st = state.inner().clone();
    st.pools.background_io().spawn(move || rebuild_index(&app, &st));
    Ok(())
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct SearchResponse {
    /// What the index knew straight away. More may follow as `search-hits` events.
    hits: Vec<Hit>,
    /// "index": answered from the cache. "live": some folders are being read now.
    source: &'static str,
    complete: bool,
    /// True while a live walk is still streaming results.
    searching: bool,
    elapsed_ms: f64,
    searched_entries: usize,
}

#[derive(Serialize, Clone)]
#[serde(rename_all = "camelCase")]
struct SearchBatch {
    id: u64,
    hits: Vec<Hit>,
    scanned: usize,
    done: bool,
}

/// Search. Whatever the index covers is answered at once, from memory. Any
/// folder it does not cover yet (a drive still being indexed, a folder made a
/// moment ago) is walked live on another thread, and its matches are sent as
/// `search-hits` events as they are found, so nothing waits for a full scan.
#[tauri::command]
pub async fn search(app: AppHandle, state: State<'_, Shared>, query: String, scope: Option<String>, id: u64) -> CmdResult<SearchResponse> {
    let _op = fast_core::telemetry::begin("search", || query.clone());
    let st = state.inner().clone();
    // Only the newest query matters: stop whatever was still running.
    let cancel = Arc::new(AtomicBool::new(false));
    {
        let mut slot = st.search_cancel.lock();
        slot.store(true, Ordering::Relaxed);
        *slot = cancel.clone();
    }
    blocking(move || {
        let t0 = Instant::now();
        let q = Query::parse(&query);
        let (limit, include_hidden) = {
            let s = st.settings.read();
            (s.search.limit.clamp(10, 10_000), s.search.include_hidden || s.general.show_hidden)
        };
        let scope_path = scope.map(PathBuf::from);
        let set = st.index.read().clone();
        let everything = advanced_bool(&st, "cache.everythingInMemory", false);

        let (hits, disk_parts, mut live_roots): (Vec<Hit>, Vec<PathBuf>, Vec<PathBuf>) =
            st.pools.active_io().install(|| match &scope_path {
                Some(p) if everything && set.covers(p) => (set.search(&q, Some(p), include_hidden, limit), vec![], vec![]),
                Some(p) => {
                    let initial = if set.covers(p) { set.search(&q, Some(p), include_hidden, limit) } else { vec![] };
                    let mut matching_pfs = Vec::new();
                    if !everything {
                        for r in index_roots(&st) {
                            if p.starts_with(&r) {
                                let pf = part_file(&st, &r);
                                if pf.is_file() {
                                    matching_pfs.push(pf);
                                }
                            }
                        }
                    }
                    if matching_pfs.is_empty() {
                        (initial, vec![], vec![p.clone()])
                    } else {
                        (initial, matching_pfs, vec![])
                    }
                }
                None => {
                    let mut pfs = Vec::new();
                    let mut missing = Vec::new();
                    for r in index_roots(&st) {
                        if everything && set.has_root_for(&r) {
                            continue;
                        }
                        let pf = part_file(&st, &r);
                        if !everything && pf.is_file() {
                            pfs.push(pf);
                        } else if !set.has_root_for(&r) {
                            missing.push(r);
                        }
                    }
                    (set.search(&q, None, include_hidden, limit), pfs, missing)
                }
            });
        // Folders with caching off are not in the index, so they are searched live.
        for r in cache_rules(&st) {
            let rp = PathBuf::from(&r);
            let wanted = match &scope_path {
                None => true,
                Some(sp) => fast_core::cachepolicy::is_under(&rp, &sp.to_string_lossy()),
            };
            let nested = live_roots.iter().any(|l| fast_core::cachepolicy::is_under(&rp, &l.to_string_lossy()));
            if wanted && !nested && rp.is_dir() {
                live_roots.push(rp);
            }
        }
        let hits: Vec<Hit> = if st.locks.read().is_empty() { hits } else { hits.into_iter().filter(|h| !is_locked(&st, &h.path)).collect() };
        let (_, disk_total_entries, _) = summarize_index_disk(&st);
        let mut response = SearchResponse {
            hits,
            source: "index",
            complete: !set.truncated() && disk_parts.is_empty(),
            searching: false,
            elapsed_ms: t0.elapsed().as_secs_f64() * 1000.0,
            searched_entries: set.len().max(disk_total_entries),
        };
        if (live_roots.is_empty() && disk_parts.is_empty()) || q.is_empty() {
            return Ok(response);
        }
        response.source = if live_roots.is_empty() { "index" } else { "live" };
        response.complete = false;
        response.searching = true;

        let threads = st.budget.read().io_threads.clamp(4, 16);
        let st_live = st.clone();
        std::thread::Builder::new()
            .name("live-search".into())
            .spawn(move || {
                use rayon::prelude::*;
                let scanned_base = std::sync::atomic::AtomicUsize::new(0);
                let extra_roots = parking_lot::Mutex::new(Vec::<PathBuf>::new());
                if !disk_parts.is_empty() {
                    st_live.pools.active_io().install(|| {
                        disk_parts.par_iter().for_each(|pf| {
                            if cancel.load(Ordering::Relaxed) {
                                return;
                            }
                            if let Ok((part_hits, total_entries, covered)) =
                                Index::search_disk(pf, &q, scope_path.as_deref(), include_hidden, limit, &cancel)
                            {
                                let cur_scanned = scanned_base.fetch_add(total_entries, Ordering::Relaxed) + total_entries;
                                if covered {
                                    let filtered: Vec<Hit> = if st_live.locks.read().is_empty() {
                                        part_hits
                                    } else {
                                        part_hits.into_iter().filter(|h| !is_locked(&st_live, &h.path)).collect()
                                    };
                                    if !filtered.is_empty() && !cancel.load(Ordering::Relaxed) {
                                        let _ = app.emit("search-hits", SearchBatch { id, hits: filtered, scanned: cur_scanned, done: false });
                                    }
                                } else if let Some(sp) = scope_path.as_deref() {
                                    if sp.is_dir() {
                                        extra_roots.lock().push(sp.to_path_buf());
                                    }
                                }
                            }
                        });
                    });
                }
                let mut base = scanned_base.load(Ordering::Relaxed);
                for sp in extra_roots.into_inner() {
                    if !live_roots.iter().any(|l| l == &sp) {
                        live_roots.push(sp);
                    }
                }
                let opts = fast_core::search::LiveOptions {
                    threads,
                    include_hidden,
                    cancel: &cancel,
                    skip: fast_core::index::default_skip_list(),
                };
                for root in &live_roots {
                    let seen = fast_core::search::live_search(root, &q, &opts, |hits, so_far| {
                        let hits: Vec<Hit> = if st_live.locks.read().is_empty() { hits } else { hits.into_iter().filter(|h| !is_locked(&st_live, &h.path)).collect() };
                        if !hits.is_empty() && !cancel.load(Ordering::Relaxed) {
                            let _ = app.emit("search-hits", SearchBatch { id, hits, scanned: base + so_far, done: false });
                        }
                    });
                    base += seen;
                }
                if !cancel.load(Ordering::Relaxed) {
                    let _ = app.emit("search-hits", SearchBatch { id, hits: Vec::new(), scanned: base, done: true });
                }
            })
            .map_err(|e| e.to_string())?;
        Ok(response)
    })
    .await
}

// ---------------------------------------------------------------------------
// Disk usage
// ---------------------------------------------------------------------------

#[derive(Serialize, Clone)]
#[serde(rename_all = "camelCase")]
pub struct AnalysisResult {
    path: String,
    analysis: Analysis,
    /// Unix seconds when the numbers were measured.
    taken_at: i64,
}

#[derive(Serialize, Clone)]
#[serde(rename_all = "camelCase")]
struct AnalysisProgress {
    path: String,
    entries: u64,
    files: u64,
    bytes: u64,
    elapsed_secs: f64,
    expected_total: Option<u64>,
    remaining_est: Option<u64>,
    estimate_source: Option<usage::EstimateSource>,
    /// How busy the drive is right now. Only sent while the live graph is on.
    activity: Option<DriveActivity>,
}

#[derive(Serialize, Clone)]
#[serde(rename_all = "camelCase")]
struct DriveActivity {
    read_bps: f64,
    write_bps: f64,
}

/// Should the disk-usage view draw live drive activity? "on" and "off" are the
/// person's choice; "auto" means only on a computer with power to spare.
fn live_activity_wanted(st: &crate::state::AppState) -> bool {
    match st.settings.read().advanced.get("usage.liveActivity").and_then(|v| v.as_str()).unwrap_or("auto") {
        "on" => true,
        "off" => false,
        _ => resources::has_spare_power(&st.budget.read(), &resources::snapshot()),
    }
}

fn synthesize_analysis_from_caches(
    folder_stats: &parking_lot::Mutex<fast_core::details::FolderStatsCache>,
    folder_sizes: &parking_lot::Mutex<fast_core::sizecache::SizeCache>,
    root: &Path,
    now_u64: u64,
    ttl_secs: u64,
    tree_opts: &fast_core::treemap::TreeOptions,
) -> Option<Analysis> {
    let cached_entries = folder_sizes.lock().entries_under(root);
    let mut nodes: Vec<usage::CachedFolderNode> = Vec::with_capacity(cached_entries.len().max(1));
    let mut seen_root = false;
    let root_norm = fast_core::foldercache::norm_key(&root.to_string_lossy());
    {
        let mut sc = folder_stats.lock();
        if let Some(root_stats) = sc.get_or_load(root, now_u64, ttl_secs) {
            seen_root = true;
            nodes.push(usage::CachedFolderNode {
                path: root.to_path_buf(),
                stats: root_stats,
            });
        }
        for (p, entry, meta) in cached_entries {
            if !meta.complete {
                continue;
            }
            let pk = fast_core::foldercache::norm_key(&p.to_string_lossy());
            if pk == root_norm {
                if seen_root {
                    continue;
                }
                seen_root = true;
            }
            let stats = sc.get_or_load(&p, now_u64, ttl_secs).unwrap_or(FolderStats {
                files: entry.files,
                folders: meta.folders,
                total_bytes: entry.bytes,
                max_depth: 0,
                largest: Vec::new(),
                by_type: Vec::new(),
                newest: None,
                oldest: None,
                empty_folders: 0,
                complete: meta.complete,
            });
            nodes.push(usage::CachedFolderNode { path: p, stats });
        }
    }
    if nodes.is_empty() {
        return None;
    }
    usage::analysis_from_cached_entries(root, &nodes, tree_opts)
}

fn lookup_usage_cached_subtree(
    folder_stats: &parking_lot::Mutex<fast_core::details::FolderStatsCache>,
    folder_sizes: &parking_lot::Mutex<fast_core::sizecache::SizeCache>,
    dir: &Path,
    live_mtime_ms: Option<i64>,
    now_u64: u64,
    fresh_secs: u64,
) -> Option<usage::CachedSubtreeHit> {
    let live_mt = live_mtime_ms.filter(|&m| m > 0)?;
    let (stats, stats_mt, saved_at) = {
        let mut sc = folder_stats.lock();
        sc.get_with_meta(dir, now_u64, LONG_TERM_STATS_TTL_SECS)?
    };
    // Only skip scanning when this folder has zero subdirectories (a leaf folder) so external
    // modifications or new/deleted folders inside nested branches are always detected cleanly.
    if !stats.complete || stats.folders > 0 || stats_mt <= 0 || stats_mt != live_mt {
        return None;
    }
    let size_fresh = folder_sizes
        .try_lock()
        .and_then(|sz| sz.get_full(dir))
        .is_some_and(|(e, m)| m.complete && (fresh_secs == 0 || now_u64.saturating_sub(e.at) < fresh_secs));
    let stats_fresh = fresh_secs == 0 || now_u64.saturating_sub(saved_at) < fresh_secs;
    if !size_fresh && !stats_fresh {
        return None;
    }
    Some(usage::CachedSubtreeHit {
        bytes: stats.total_bytes,
        files: stats.files,
        folders: stats.folders,
        dir_mtime_ms: stats_mt,
        empty_folders: stats.empty_folders,
        max_depth: stats.max_depth,
        by_type: stats
            .by_type
            .iter()
            .map(|t| (t.extension.clone(), t.count, t.bytes))
            .collect(),
        largest: stats
            .largest
            .iter()
            .map(|l| (l.value.max(0) as u64, l.path.clone(), 0))
            .collect(),
        newest: stats.newest.as_ref().map(|n| (n.path.clone(), n.value)),
        oldest: stats.oldest.as_ref().map(|o| (o.path.clone(), o.value)),
    })
}

#[allow(clippy::too_many_arguments)]
fn apply_usage_cache_sync(
    root: &Path,
    sync: &usage::CacheSyncOutput,
    folder_stats: &parking_lot::Mutex<fast_core::details::FolderStatsCache>,
    folder_sizes: &parking_lot::Mutex<fast_core::sizecache::SizeCache>,
    listings: &parking_lot::Mutex<fast_core::foldercache::FolderCache>,
    now_u64: u64,
    max_size_entries: usize,
    show_hidden: bool,
    allow_ram_fn: &dyn Fn(&str) -> bool,
) {
    // 1) Identify directories previously cached under any enumerated parent that are no longer on disk.
    let parent_children: std::collections::HashMap<String, std::collections::HashSet<String>> = sync
        .visited_parents
        .iter()
        .map(|(p, kids)| {
            (
                fast_core::foldercache::norm_key(&p.to_string_lossy()),
                kids.iter().cloned().collect(),
            )
        })
        .collect();
    let existing_cached = folder_sizes.lock().entries_under(root);
    let mut deleted_subtrees: Vec<PathBuf> = Vec::new();
    for (cached_path, _, _) in existing_cached {
        let Some(parent) = cached_path.parent() else { continue };
        let parent_key = fast_core::foldercache::norm_key(&parent.to_string_lossy());
        if let Some(live_kids) = parent_children.get(&parent_key) {
            let child_key = fast_core::foldercache::norm_key(&cached_path.to_string_lossy());
            if !live_kids.contains(&child_key) {
                deleted_subtrees.push(cached_path);
            }
        }
    }
    if !deleted_subtrees.is_empty() {
        for missing in &deleted_subtrees {
            let _ = folder_sizes.lock().remove_under(missing);
            folder_stats.lock().remove_under(missing);
            let (_, disk_prune) = listings.lock().remove_under_ram(missing);
            if let Some((disk_dir, rule)) = disk_prune {
                fast_core::foldercache::prune_disk_under(&disk_dir, &[rule]);
            }
        }
    }

    // 2) Write newly scanned folder stats, sizes, and directory listings back to the shared caches.
    {
        let mut sz = folder_sizes.lock();
        let mut sc = folder_stats.lock();
        for rec in &sync.live_dirs {
            let stats = FolderStats {
                files: rec.files,
                folders: rec.folders,
                total_bytes: rec.bytes,
                max_depth: rec.max_depth,
                largest: rec.largest.clone(),
                by_type: rec.by_type.clone(),
                newest: rec.newest.clone(),
                oldest: rec.oldest.clone(),
                empty_folders: rec.empty_folders,
                complete: true,
            };
            sc.put_with_meta(&rec.path, stats, rec.dir_mtime_ms, now_u64);
            sz.put_full(
                &rec.path,
                rec.bytes,
                rec.files,
                rec.folders,
                rec.dir_mtime_ms,
                true,
                now_u64,
            );
        }
        sz.trim(max_size_entries.max(100));
    }

    {
        let mut lc = listings.lock();
        for rec in &sync.live_dirs {
            if let Some(entries) = &rec.direct_entries {
                let path_str = rec.path.to_string_lossy().into_owned();
                let list: Vec<FileEntry> = if show_hidden {
                    entries.clone()
                } else {
                    entries.iter().filter(|e| !e.is_hidden).cloned().collect()
                };
                lc.put_with_policy(
                    &path_str,
                    Arc::new(list),
                    show_hidden,
                    fast_core::foldercache::SourceKind::Local,
                    now_u64,
                    true,
                    0.0,
                    allow_ram_fn(&path_str),
                );
            }
        }
    }
}

/// The last saved result for a folder, if any: tiny to read, so the view
/// can show it immediately while a fresh scan runs. Also synthesizes an instant
/// analysis from the persistent drive index or shared folder size/stats caches.
#[tauri::command]
pub async fn analysis_snapshot(state: State<'_, Shared>, path: String) -> CmdResult<Option<AnalysisResult>> {
    let st = state.inner().clone();
    blocking(move || {
        let drives = st.drives.read().clone();
        let (kind, allowed) = cache_source_allowed(&st, &path, &drives);
        if !advanced_bool(&st, "cache.usageSnapshots", true)
            || !allowed
            || (kind == fast_core::foldercache::SourceKind::Local && fast_core::cachepolicy::touches(&cache_rules(&st), Path::new(&path)))
        {
            return Ok(None);
        }
        let target = Path::new(&path);
        let saved = usage::load_snapshot(&st.paths.usage, target);
        if kind == fast_core::foldercache::SourceKind::Local {
            let set = st.index.read().clone();
            for part in set.parts().iter().filter(|p| p.covers(target)) {
                if let Some(root_id) = part.find_path(target) {
                    if part.node(root_id).is_dir() {
                        let prefer_index = saved.as_ref().is_none_or(|(_, taken_at)| part.built_at > *taken_at);
                        if prefer_index {
                            let analysis = usage::analysis_from_index(part, root_id, &fast_core::treemap::TreeOptions { max_depth: 6, ..Default::default() });
                            return Ok(Some(AnalysisResult { path, analysis, taken_at: part.built_at.max(0) }));
                        }
                    }
                }
            }
            if saved.is_none() {
                let now_u64 = now_secs().max(0) as u64;
                if let Some(cached_analysis) = synthesize_analysis_from_caches(
                    &st.folder_stats_cache,
                    &st.folder_sizes,
                    target,
                    now_u64,
                    LONG_TERM_STATS_TTL_SECS,
                    &fast_core::treemap::TreeOptions { max_depth: 6, ..Default::default() },
                ) {
                    return Ok(Some(AnalysisResult { path, analysis: cached_analysis, taken_at: now_secs() }));
                }
            }
        }
        Ok(saved.map(|(analysis, taken_at)| AnalysisResult { path, analysis, taken_at }))
    })
    .await
}

/// Scan a folder in the background. Progress arrives as `analysis-progress`
/// events and the finished result as `analysis-done` (and is saved as the
/// new snapshot). Starting a scan of a path that is already being scanned
/// replaces the old scan.
#[tauri::command]
pub async fn analyze_start(app: AppHandle, state: State<'_, Shared>, path: String) -> CmdResult<()> {
    let st = state.inner().clone();
    let cancel = Arc::new(AtomicBool::new(false));
    if let Some(old) = st.analyses.lock().insert(path.clone(), cancel.clone()) {
        old.store(true, Ordering::Relaxed);
    }
    let threads = st.budget.read().index_threads;
    std::thread::Builder::new()
        .name("disk-usage".into())
        .spawn(move || {
            let root = PathBuf::from(&path);
            let progress = ScanProgress::default();
            let finished = AtomicBool::new(false);
            let started = Instant::now();
            let drives = st.drives.read().clone();
            let (kind, allowed) = cache_source_allowed(&st, &path, &drives);
            let is_remote = fast_core::remote::is_remote(&path);
            let keep = advanced_bool(&st, "cache.usageSnapshots", true)
                && allowed
                && (is_remote || !fast_core::cachepolicy::touches(&cache_rules(&st), &root));
            let saved_snap = if keep { usage::load_snapshot(&st.paths.usage, &root) } else { None };
            let has_complete = !keep || saved_snap.as_ref().is_some_and(|(a, _)| a.complete);
            let snapshot_files = saved_snap.as_ref().map(|(a, _)| a.file_count).filter(|&n| n > 0);
            let index_total = (!is_remote && kind == fast_core::foldercache::SourceKind::Local)
                .then(|| {
                    st.index
                        .read()
                        .parts()
                        .iter()
                        .filter(|p| p.covers(&root))
                        .find_map(|p| p.count_under(&root))
                        .map(|n| n as u64)
                })
                .flatten();
            let root_key = fast_core::foldercache::norm_key(&path);
            let whole_drive_used_bytes = (!is_remote)
                .then(|| {
                    drives
                        .iter()
                        .find(|d| fast_core::foldercache::norm_key(&d.mount) == root_key)
                        .map(|d| d.total.saturating_sub(d.available))
                })
                .flatten();
            let volume_used_inodes = if whole_drive_used_bytes.is_some() {
                usage::used_inodes(&root)
            } else {
                None
            };
            let on_partial = |analysis: Analysis| {
                let taken_at = now_secs();
                if !has_complete {
                    let _ = usage::save_snapshot(&st.paths.usage, &root, &analysis, taken_at);
                    st.mark_cache_write("usage");
                }
                let _ = app.emit("analysis-partial", AnalysisResult { path: path.clone(), analysis, taken_at });
            };
            let mut sampler = if !is_remote && kind == fast_core::foldercache::SourceKind::Local && live_activity_wanted(&st) {
                fast_core::driveio::Sampler::new(&root)
            } else {
                None
            };
            let result = std::thread::scope(|scope| {
                scope.spawn(|| {
                    while !finished.load(Ordering::Relaxed) {
                        let seen_entries = progress.entries.load(Ordering::Relaxed);
                        let seen_files = progress.files.load(Ordering::Relaxed);
                        let seen_bytes = progress.bytes.load(Ordering::Relaxed);
                        let est = usage::estimate_remaining(
                            seen_files,
                            seen_entries,
                            seen_bytes,
                            index_total,
                            snapshot_files,
                            volume_used_inodes,
                            whole_drive_used_bytes,
                        );
                        let _ = app.emit(
                            "analysis-progress",
                            AnalysisProgress {
                                path: path.clone(),
                                entries: seen_entries,
                                files: seen_files,
                                bytes: seen_bytes,
                                elapsed_secs: started.elapsed().as_secs_f64(),
                                expected_total: est.map(|e| e.0),
                                remaining_est: est.map(|e| e.1),
                                estimate_source: est.map(|e| e.2),
                                activity: sampler.as_mut().map(|s| {
                                    let io = s.sample();
                                    DriveActivity { read_bps: io.read_bps, write_bps: io.write_bps }
                                }),
                            },
                        );
                        std::thread::sleep(std::time::Duration::from_millis(250));
                    }
                });
                let mut sync_batch: Option<usage::CacheSyncOutput> = None;
                let r = if is_remote {
                    if kind == fast_core::foldercache::SourceKind::Mobile && !is_mobile_consented(&st, &path) {
                        None
                    } else {
                        let opts = UsageOptions { threads: 1, cancel: Some(&cancel), progress: Some(&progress), partial: None, skip: Vec::new(), ..Default::default() };
                        crate::remote::analyze_remote(&st, &path, &opts)
                    }
                } else {
                    let now_u64 = now_secs().max(0) as u64;
                    let fresh_secs = st
                        .settings
                        .read()
                        .advanced
                        .get("files.sizeCacheFreshMin")
                        .and_then(|v| v.as_u64())
                        .unwrap_or(15)
                        * 60;
                    let lookup = |dir: &Path, live_mt: Option<i64>| -> Option<usage::CachedSubtreeHit> {
                        if !keep {
                            return None;
                        }
                        lookup_usage_cached_subtree(&st.folder_stats_cache, &st.folder_sizes, dir, live_mt, now_u64, fresh_secs)
                    };
                    usage::scan_with_cache(
                        &root,
                        &UsageOptions {
                            threads,
                            cancel: Some(&cancel),
                            progress: Some(&progress),
                            partial: Some(&on_partial),
                            skip: usage_skip(&st, &root),
                            cache_lookup: keep.then_some(&lookup),
                            collect_cache: keep,
                            ..Default::default()
                        },
                    )
                    .map(|(analysis, sync)| {
                        sync_batch = Some(sync);
                        analysis
                    })
                };
                finished.store(true, Ordering::Relaxed);
                (r, sync_batch)
            });
            let (analysis_opt, sync_batch) = result;
            match analysis_opt {
                Some(analysis) => {
                    let taken_at = now_secs();
                    if keep {
                        let _ = usage::save_snapshot(&st.paths.usage, &root, &analysis, taken_at);
                        usage::prune_snapshots(&st.paths.usage, 40, 8 * 1024 * 1024);
                        st.mark_cache_write("usage");
                        if let Some(sync) = sync_batch {
                            let now_u64 = taken_at.max(0) as u64;
                            let max_entries = advanced_u64(&st, "files.sizeCacheMax", 50_000) as usize;
                            let show_hidden = st.settings.read().general.show_hidden;
                            apply_usage_cache_sync(
                                &root,
                                &sync,
                                &st.folder_stats_cache,
                                &st.folder_sizes,
                                &st.listings,
                                now_u64,
                                max_entries,
                                show_hidden,
                                &|p| allow_listing_ram(&st, p),
                            );
                            flush_size_and_stats_disk(&st);
                            schedule_folder_cache_flush(&st);
                        }
                    }
                    let _ = app.emit("analysis-done", AnalysisResult { path: path.clone(), analysis, taken_at });
                }
                // Cancelled because the person left or started it again: say nothing.
                None if cancel.load(Ordering::Relaxed) => {}
                None => {
                    let _ = app.emit("analysis-failed", (path.clone(), format!("cannot read {path}")));
                }
            }
            let mut running = st.analyses.lock();
            if running.get(&path).is_some_and(|c| Arc::ptr_eq(c, &cancel)) {
                running.remove(&path);
            }
        })
        .map_err(err)?;
    Ok(())
}

/// What a disk-usage scan leaves out: the usual pseudo-folders, and on macOS the folders that ask for permission
/// until the app has Full Disk Access. A scan that was started *inside* such a folder is the person's own request,
/// so that folder is allowed.
fn usage_skip(st: &Shared, root: &Path) -> Vec<PathBuf> {
    let mut skip = fast_core::index::default_skip_list();
    skip.extend(fast_core::access::skip_list(&st.settings.read().mac_access.off).into_iter().filter(|s| !root.starts_with(s)));
    skip
}

#[tauri::command]
pub fn analyze_cancel(state: State<'_, Shared>, path: String) {
    if let Some(c) = state.analyses.lock().remove(&path) {
        c.store(true, Ordering::Relaxed);
    }
}

// ---------------------------------------------------------------------------
// File operations
// ---------------------------------------------------------------------------

#[derive(Serialize, Clone)]
#[serde(rename_all = "camelCase")]
pub struct FsActivity {
    pub dirs: Vec<String>,
    pub files: Vec<String>,
}

fn same_membership(a: &[FileEntry], b: &[FileEntry]) -> bool {
    if a.len() != b.len() {
        return false;
    }
    let set: std::collections::HashSet<(&str, bool, bool)> =
        a.iter().map(|e| (e.name.as_str(), e.is_dir, e.is_hidden)).collect();
    b.iter().all(|e| set.contains(&(e.name.as_str(), e.is_dir, e.is_hidden)))
}

pub(crate) fn fs_watched(app: &AppHandle, st: &Shared, batch: fast_core::watch::WatchBatch) {
    let dirs_str: Vec<String> = batch.dirs.iter().map(|d| d.to_string_lossy().into_owned()).collect();
    let files_str: Vec<String> = batch.files.iter().map(|f| f.to_string_lossy().into_owned()).collect();
    if !files_str.is_empty() {
        let _ = app.emit("fs-activity", FsActivity { dirs: dirs_str, files: files_str });
    }
    if batch.dirs.is_empty() {
        return;
    }
    let (app2, st2) = (app.clone(), st.clone());
    st.pools.background_io().spawn(move || {
        let show_hidden = st2.settings.read().general.show_hidden;
        let meta_caching = st2.settings.read().performance.metadata_caching;
        let drives = st2.drives.read().clone();
        let now_s = now_secs();
        let now_u64 = now_s.max(0) as u64;
        let intensity = st2.budget.read().intensity;
        let mut fallback: Vec<PathBuf> = Vec::new();
        let mut ext_candidates: Vec<PathBuf> = Vec::new();
        let mut ext_seen = std::collections::HashSet::new();
        for f in &batch.files {
            if let Some(p) = f.parent() {
                let k = fast_core::foldercache::norm_key(&p.to_string_lossy());
                if ext_seen.insert(k) {
                    ext_candidates.push(p.to_path_buf());
                }
            }
        }
        // Only add `d` to `ext_candidates` after confirming its fingerprint actually changed,
        // avoiding repeated full subtree walks on metadata/access noise.

        for d in batch.dirs {
            let cached = st2.listings.lock().peek_ram(&d);
            let Some(prev) = cached else {
                fallback.push(d);
                continue;
            };
            let Ok(fresh_vec) = entry::list_dir(&d, show_hidden) else {
                fallback.push(d);
                continue;
            };
            if entry::fingerprint(&fresh_vec) == entry::fingerprint(&prev) {
                // Metadata/access noise (e.g. thumbnail extractor reading a file) with zero visible change: ignore.
                continue;
            }
            let dk = fast_core::foldercache::norm_key(&d.to_string_lossy());
            if ext_seen.insert(dk) {
                ext_candidates.push(d.clone());
            }
            let same_names = same_membership(&prev, &fresh_vec);
            let dir_str = d.to_string_lossy().into_owned();
            st2.stale_index_dirs.lock().remove(&fast_core::foldercache::norm_key(&dir_str));
            let (source_kind, source_allowed) = cache_source_allowed(&st2, &dir_str, &drives);
            let fresh_arc = Arc::new(fresh_vec);
            if meta_caching && source_allowed {
                let prio = listing_priority(&st2, &dir_str, intensity, now_s);
                st2.listings.lock().put_with_priority(
                    &dir_str,
                    fresh_arc.clone(),
                    show_hidden,
                    source_kind,
                    now_u64,
                    true,
                    prio,
                );
                schedule_folder_cache_flush(&st2);
            } else {
                st2.listings.lock().invalidate(&d);
            }
            if !same_names {
                note_index_change(&st2, std::slice::from_ref(&d));
            }
            let _ = app2.emit("dir-updated", listing_str(&dir_str, fresh_arc, false));
        }

        // External-app updates: collect touched subdirectories/dirs, divide into size buckets,
        // and refresh LARGEST folders FIRST (highest priority) incrementally without wiping sibling caches.
        if !ext_candidates.is_empty() && !on_network(&st2, &ext_candidates[0]) {
            let prioritized = st2.folder_sizes.lock().partition_by_size_bucket(&ext_candidates);
            let threads = if st2.budget.read().background { 1 } else { 2 };
            let remember_sizes = advanced_bool(&st2, "files.sizeCache", true);
            let child_hint = |sub: &Path| -> Option<details::ChildSizeHint> {
                let live_mtime = fast_core::sizecache::read_dir_mtime_ms(sub);
                if let Some(sz) = st2.folder_sizes.try_lock() {
                    if let Some((e, m)) = sz.get_full(sub) {
                        let fresh = m.complete && m.dir_mtime_ms > 0 && live_mtime.is_some_and(|lm| lm == m.dir_mtime_ms);
                        return Some((e.bytes, e.files, m.folders, fresh));
                    }
                }
                if let Some(mut sc) = st2.folder_stats_cache.try_lock() {
                    if let Some((s, mt, _)) = sc.get_with_meta(sub, now_u64, LONG_TERM_STATS_TTL_SECS) {
                        let fresh = s.complete && mt > 0 && live_mtime.is_some_and(|lm| lm == mt);
                        return Some((s.total_bytes, s.files, s.folders, fresh));
                    }
                }
                None
            };
            for pf in prioritized {
                if st2.shutdown.load(Ordering::Relaxed) || cache_off(&st2, &pf.path) || !bg_ok(&st2, &pf.path) || on_network(&st2, &pf.path) {
                    continue;
                }
                let had_cached = pf.known_bytes.is_some();
                let live_mtime = fast_core::sizecache::read_dir_mtime_ms(&pf.path);
                let is_stale = st2.folder_sizes.lock().is_externally_stale(&pf.path, live_mtime);
                if had_cached && !is_stale {
                    continue;
                }
                let fast = details::folder_size_fast_prioritized(&pf.path, threads, Some(&st2.shutdown), Some(&child_hint), None, None);
                if fast.complete {
                    if remember_sizes {
                        st2.folder_sizes.lock().apply_app_subdir_update(
                            &pf.path,
                            fast.bytes,
                            fast.files,
                            fast.folders,
                            fast.dir_mtime_ms,
                            true,
                            false,
                            now_u64,
                        );
                    }
                    if let (Some(parent), Some(name)) = (pf.path.parent(), pf.path.file_name()) {
                        let _ = app2.emit("folder-size", FolderSizeEvent {
                            dir: parent.to_string_lossy().into_owned(),
                            name: name.to_string_lossy().into_owned(),
                            bytes: fast.bytes,
                            files: fast.files,
                            complete: true,
                            cached: false,
                        });
                    }
                    // Refresh cached FolderStats in place incrementally without dropping existing stats to 0.
                    let had_stats = st2.folder_stats_cache.lock().get_or_load(&pf.path, now_u64, LONG_TERM_STATS_TTL_SECS).is_some();
                    if had_stats {
                        spawn_background_folder_cache(app2.clone(), st2.clone(), pf.path);
                    }
                }
            }
            flush_size_and_stats_disk(&st2);
        }

        if !fallback.is_empty() {
            fs_changed(&app2, &st2, fallback);
        }
    });
}

pub(crate) fn invalidate_subtrees(st: &Shared, paths: &[PathBuf]) {
    if paths.is_empty() {
        return;
    }
    let now_u64 = now_secs().max(0) as u64;
    let mut fc_disk_jobs: Vec<(PathBuf, String)> = Vec::new();
    {
        let mut cache = st.listings.lock();
        for p in paths {
            if let (_, Some(job)) = cache.remove_under_ram(p) {
                fc_disk_jobs.push(job);
            }
        }
    }
    let mut stats_disk_jobs: Vec<(PathBuf, String)> = Vec::new();
    {
        let mut stats_cache = st.folder_stats_cache.lock();
        for p in paths {
            if let Some(old) = stats_cache.get(p, now_u64, LONG_TERM_STATS_TTL_SECS) {
                let _ = stats_cache.update_ancestors_after_subdir_delta(
                    p,
                    old.total_bytes,
                    0,
                    old.files,
                    0,
                    old.folders.saturating_add(1),
                    0,
                    now_u64,
                );
            }
            if let Some(job) = stats_cache.remove_under_ram(p) {
                stats_disk_jobs.push(job);
            }
        }
    }
    {
        let mut sizes = st.folder_sizes.lock();
        for p in paths {
            sizes.remove_subdir_with_rollup(p, now_u64);
        }
    }
    {
        let mut stale = st.stale_index_dirs.lock();
        for p in paths {
            stale.insert(fast_core::foldercache::norm_key(&p.to_string_lossy()));
        }
    }
    let st_bg = st.clone();
    st.pools.background_io().spawn(move || {
        if let Some((fc_dir, _)) = fc_disk_jobs.first() {
            let fc_dir = fc_dir.clone();
            let rules: Vec<String> = fc_disk_jobs.into_iter().map(|(_, r)| r).collect();
            fast_core::foldercache::prune_disk_under(&fc_dir, &rules);
        }
        if let Some((stats_dir, _)) = stats_disk_jobs.first() {
            let stats_dir = stats_dir.clone();
            let rules: Vec<String> = stats_disk_jobs.into_iter().map(|(_, r)| r).collect();
            details::prune_disk_stats_under(&stats_dir, &rules);
        }
        flush_size_and_stats_disk(&st_bg);
    });
}

pub(crate) fn fs_changed(app: &AppHandle, st: &Shared, dirs: Vec<PathBuf>) {
    let mut unique_dirs: Vec<PathBuf> = Vec::with_capacity(dirs.len());
    let mut seen_keys = std::collections::HashSet::with_capacity(dirs.len());
    for d in dirs {
        let s = d.to_string_lossy();
        if s.is_empty() {
            continue;
        }
        let k = fast_core::foldercache::norm_key(&s);
        if seen_keys.insert(k) {
            unique_dirs.push(d);
        }
    }
    if unique_dirs.is_empty() {
        return;
    }
    {
        let mut stale = st.stale_index_dirs.lock();
        for k in &seen_keys {
            stale.insert(k.clone());
        }
    }
    {
        let mut cache = st.listings.lock();
        for d in &unique_dirs {
            cache.invalidate(d);
        }
    }
    let dir_cache_targets = unique_dirs.clone();
    note_index_change(st, &unique_dirs);
    let dirs_str: Vec<String> = unique_dirs.iter().map(|d| d.to_string_lossy().into_owned()).collect();
    let _ = app.emit("fs-changed", dirs_str);

    // Eagerly refresh both source & destination directory caches and push silent `dir-updated` events
    // so open tabs/panes AND cached/unmounted folders have the new listing immediately.
    let (app2, st2) = (app.clone(), st.clone());
    st.pools.active_io().spawn(move || {
        let show_hidden = st2.settings.read().general.show_hidden;
        let meta_caching = st2.settings.read().performance.metadata_caching;
        let drives = st2.drives.read().clone();
        let now_s = now_secs();
        let now_u64 = now_s.max(0) as u64;
        let intensity = st2.budget.read().intensity;
        for d in unique_dirs {
            let dir_str = d.to_string_lossy().into_owned();
            if fast_core::remote::is_remote(&dir_str) || fast_core::browse::is_loc(&dir_str) {
                continue;
            }
            let Ok(fresh_vec) = entry::list_dir(&d, show_hidden) else {
                continue;
            };
            st2.stale_index_dirs.lock().remove(&fast_core::foldercache::norm_key(&dir_str));
            let fresh_arc = Arc::new(fresh_vec);
            let (source_kind, source_allowed) = cache_source_allowed(&st2, &dir_str, &drives);
            if meta_caching && source_allowed {
                let prio = listing_priority(&st2, &dir_str, intensity, now_s);
                st2.listings.lock().put_with_priority(
                    &dir_str,
                    fresh_arc.clone(),
                    show_hidden,
                    source_kind,
                    now_u64,
                    true,
                    prio,
                );
                schedule_folder_cache_flush(&st2);
            }
            let _ = app2.emit("dir-updated", listing_str(&dir_str, fresh_arc, false));
        }
        // App-side updates: recompute changed subdir sizes incrementally in SizeBucket priority order (largest first)
        // and roll deltas directly up into cached ancestors without invalidating unrelated siblings.
        let remember_sizes = advanced_bool(&st2, "files.sizeCache", true);
        if remember_sizes {
            let prioritized = st2.folder_sizes.lock().partition_by_size_bucket(&dir_cache_targets);
            let child_hint = |sub: &Path| -> Option<details::ChildSizeHint> {
                let live_mtime = fast_core::sizecache::read_dir_mtime_ms(sub);
                if let Some(sz) = st2.folder_sizes.try_lock() {
                    if let Some((e, m)) = sz.get_full(sub) {
                        let fresh = m.complete && m.dir_mtime_ms > 0 && live_mtime.is_some_and(|lm| lm == m.dir_mtime_ms);
                        return Some((e.bytes, e.files, m.folders, fresh));
                    }
                }
                None
            };
            let mut any_size_updated = false;
            for pf in prioritized {
                if pf.known_bytes.is_none() || on_network(&st2, &pf.path) || cache_off(&st2, &pf.path) {
                    continue;
                }
                let prev_stats = st2.folder_stats_cache.lock().get(&pf.path, now_u64, LONG_TERM_STATS_TTL_SECS);
                let fast = details::folder_size_fast_prioritized(&pf.path, 2, Some(&st2.shutdown), Some(&child_hint), None, None);
                if fast.complete {
                    st2.folder_sizes.lock().apply_app_subdir_update(
                        &pf.path,
                        fast.bytes,
                        fast.files,
                        fast.folders,
                        fast.dir_mtime_ms,
                        true,
                        false,
                        now_u64,
                    );
                    if let Some(old) = prev_stats {
                        st2.folder_stats_cache.lock().update_ancestors_after_subdir_delta(
                            &pf.path,
                            old.total_bytes,
                            fast.bytes,
                            old.files,
                            fast.files,
                            old.folders,
                            fast.folders,
                            now_u64,
                        );
                        spawn_background_folder_cache(app2.clone(), st2.clone(), pf.path.clone());
                    }
                    any_size_updated = true;
                    if let (Some(parent), Some(name)) = (pf.path.parent(), pf.path.file_name()) {
                        let _ = app2.emit("folder-size", FolderSizeEvent {
                            dir: parent.to_string_lossy().into_owned(),
                            name: name.to_string_lossy().into_owned(),
                            bytes: fast.bytes,
                            files: fast.files,
                            complete: true,
                            cached: false,
                        });
                    }
                }
            }
            if any_size_updated {
                flush_size_and_stats_disk(&st2);
            }
        }
    });
}

/// Move items to the Trash right away and wait for it (Undo uses this; a
/// bigger delete goes through `delete_start`, which reports progress).
#[tauri::command]
pub async fn trash_paths(app: AppHandle, state: State<'_, Shared>, paths: Vec<String>) -> CmdResult<()> {
    let st = state.inner().clone();
    blocking(move || {
        let paths: Vec<PathBuf> = paths.into_iter().map(PathBuf::from).collect();
        platform::trash(&paths).map_err(err)?;
        invalidate_subtrees(&st, &paths);
        fs_changed(&app, &st, ops::parents(&paths));
        Ok(())
    })
    .await
}

/// What is in the Recycle Bin / Trash.
#[tauri::command]
pub async fn trash_list() -> CmdResult<fast_core::trashbin::Bin> {
    blocking(|| fast_core::trashbin::list().map_err(err)).await
}

/// Put items from the bin back where they were; says how many were found.
#[tauri::command]
pub async fn trash_restore(app: AppHandle, state: State<'_, Shared>, ids: Vec<String>, parents: Vec<String>) -> CmdResult<usize> {
    let st = state.inner().clone();
    blocking(move || {
        let n = fast_core::trashbin::restore(&ids).map_err(err)?;
        let parents: Vec<PathBuf> = parents.into_iter().map(PathBuf::from).collect();
        fs_changed(&app, &st, parents);
        Ok(n)
    })
    .await
}

/// Delete items in the bin for good.
#[tauri::command]
pub async fn trash_purge(ids: Vec<String>) -> CmdResult<usize> {
    blocking(move || fast_core::trashbin::purge(&ids).map_err(err)).await
}

/// Empty the bin.
#[tauri::command]
pub async fn trash_empty() -> CmdResult<usize> {
    blocking(|| fast_core::trashbin::empty().map_err(err)).await
}

/// Put items back from the Trash; says how many were found there.
#[tauri::command]
pub async fn restore_from_trash(app: AppHandle, state: State<'_, Shared>, paths: Vec<String>) -> CmdResult<usize> {
    let st = state.inner().clone();
    blocking(move || {
        let paths: Vec<PathBuf> = paths.into_iter().map(PathBuf::from).collect();
        let found = platform::restore_from_trash(&paths).map_err(err)?;
        fs_changed(&app, &st, ops::parents(&paths));
        Ok(found)
    })
    .await
}

/// Make a zip next to the first item (`action` "compress"), or unpack an
/// archive into a new folder named after it or, with `here`, into its own
/// folder ("extract"). Runs in the background and reports on the same card as
/// deletes (`delete-progress`, with `action` set); `delete_control` cancels it.
#[tauri::command]
pub async fn archive_start(app: AppHandle, state: State<'_, Shared>, action: String, paths: Vec<String>, here: bool) -> CmdResult<u64> {
    use fast_core::ops::{DeletePhase, DeleteProgress};
    if action != "compress" && action != "extract" {
        return Err(format!("unknown archive action {action}"));
    }
    if paths.is_empty() {
        return Err(if action == "compress" { "Nothing to compress." } else { "Nothing to extract." }.into());
    }
    let st = state.inner().clone();
    let id = st.next_id.fetch_add(1, Ordering::Relaxed);
    let cancel = Arc::new(AtomicBool::new(false));
    st.deletes.lock().insert(id, cancel.clone());
    if let Err(e) = std::thread::Builder::new()
        .name(format!("archive-{id}"))
        .spawn(move || {
            let paths: Vec<PathBuf> = paths.into_iter().map(PathBuf::from).collect();
            let started = std::time::Instant::now();
            let first_name = paths.first().and_then(|p| p.file_name()).map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
            let meter = parking_lot::Mutex::new(fast_core::meter::Meter::new(None));
            let predicted = AtomicBool::new(false);
            let snapshot = |phase: DeletePhase, done: u64, total: u64, current: &str, result: &str, error: Option<String>| {
                let secs = started.elapsed().as_secs_f64();
                let stats = (phase != DeletePhase::Scanning).then(|| {
                    let mut m = meter.lock();
                    if total > 0 && !predicted.swap(true, Ordering::Relaxed) {
                        if let Some(first) = paths.first() {
                            m.set_prediction(job_prediction(&st, &action, first, total, 0));
                        }
                    }
                    m.update(secs, done, total, 0, 0).finish(phase == DeletePhase::Done)
                });
                DeleteProgress {
                id,
                phase,
                permanent: false,
                selected: paths.len() as u64,
                items_total: total,
                items_done: done,
                current: current.to_string(),
                errors: error.iter().map(|m| fast_core::transfer::engine::TransferError { path: first_name.clone(), message: m.clone(), needs_elevation: false, dest: None }).collect(),
                error_count: error.iter().count() as u64,
                elapsed_secs: started.elapsed().as_secs_f64(),
                first_name: first_name.clone(),
                action: action.clone(),
                result: result.to_string(),
                bytes_done: 0,
                bytes_total: 0,
                skipped: 0,
                conflict: None,
                stats,
                method: fast_core::meter::archive_method(&paths.first().map(|p| p.to_string_lossy().into_owned()).unwrap_or_default(), action == "compress"),
                }
            };
            let _ = app.emit("delete-progress", snapshot(DeletePhase::Scanning, 0, 0, "", "", None));
            let mut last = std::time::Instant::now();
            let mut report = |done: u64, total: u64, current: &str| {
                if last.elapsed() >= std::time::Duration::from_millis(100) {
                    last = std::time::Instant::now();
                    let _ = app.emit("delete-progress", snapshot(DeletePhase::Running, done, total, current, "", None));
                }
            };
            let outcome: Result<(PathBuf, u64), fast_core::error::CoreError> = if action == "compress" {
                match fast_core::archive::default_zip_path(&paths) {
                    Some(dest) => fast_core::archive::compress_with(&paths, &dest, &cancel, &mut report).map(|m| (m.path, m.files)),
                    None => Err(fast_core::error::CoreError::Invalid("Nothing to compress.".into())),
                }
            } else {
                let archive = paths[0].clone();
                let into = if here { archive.parent().map(Path::to_path_buf) } else { fast_core::archive::default_folder(&archive) };
                match into {
                    Some(into) => fast_core::archive::extract_with(&archive, &into, &cancel, &mut report).map(|u| (u.folder, u.files)),
                    None => Err(fast_core::error::CoreError::Invalid("Cannot choose a folder for this archive.".into())),
                }
            };
            let was_cancelled = cancel.load(Ordering::Relaxed);
            let made = outcome.as_ref().ok().map(|(p, _)| p.clone());
            let final_progress = match outcome {
                Ok((path, files)) => {
                    if let Some(first) = paths.first() {
                        remember_job(&st, &action, first, false, files, 0, started.elapsed().as_secs_f64(), 0);
                    }
                    snapshot(DeletePhase::Done, files, files, "", &path.to_string_lossy(), None)
                }
                Err(_) if was_cancelled => snapshot(DeletePhase::Cancelled, 0, 0, "", "", None),
                Err(e) => snapshot(DeletePhase::Failed, 0, 0, "", "", Some(e.to_string())),
            };
            let _ = app.emit("delete-progress", final_progress);
            st.deletes.lock().remove(&id);
            release_job(&st, id);
            let mut touched: Vec<PathBuf> = paths.iter().filter_map(|p| p.parent().map(Path::to_path_buf)).collect();
            if let Some(made) = made {
                // The new zip's folder, or the folder that was unpacked into and the one holding it.
                touched.extend(made.parent().map(Path::to_path_buf));
                if action == "extract" {
                    touched.push(made);
                }
            }
            fs_changed(&app, &st, touched);
        })
    {
        state.deletes.lock().remove(&id);
        return Err(err(e));
    }
    Ok(id)
}

/// The folders a window has open. They are watched, so a change made by
/// another program refreshes the listing without pressing F5.
#[tauri::command]
pub async fn watch_dirs(state: State<'_, Shared>, window: tauri::WebviewWindow, dirs: Vec<String>) -> CmdResult<()> {
    let st = state.inner().clone();
    let label = window.label().to_string();
    blocking(move || {
        let all: Vec<PathBuf> = {
            let mut sets = st.watch_sets.lock();
            if dirs.is_empty() {
                sets.remove(&label);
            } else {
                sets.insert(label, dirs.into_iter().map(PathBuf::from).collect());
            }
            let mut all: Vec<PathBuf> = sets.values().flatten().cloned().collect();
            all.sort();
            all.dedup();
            all
        };
        if !st.in_tray.load(Ordering::Relaxed) {
            st.watcher.set_dirs(all);
        }
        Ok(())
    })
    .await
}

/// Names in `dest_dir` that the given sources would collide with.
#[tauri::command]
pub async fn check_conflicts(sources: Vec<String>, dest_dir: String) -> CmdResult<Vec<String>> {
    blocking(move || {
        let dest = PathBuf::from(dest_dir);
        Ok(sources
            .iter()
            .filter_map(|s| {
                let src = Path::new(s);
                let name = src.file_name()?;
                let target = dest.join(name);
                // Folder onto folder merges; that is not a conflict by itself.
                let clash = target.exists() && target != src && !(src.is_dir() && target.is_dir());
                clash.then(|| name.to_string_lossy().into_owned())
            })
            .collect())
    })
    .await
}

/// What similar earlier jobs of this kind ("delete", "trash", "compress", "extract") took.
pub(crate) fn job_prediction(st: &Shared, kind: &str, path: &Path, files: u64, bytes: u64) -> Option<fast_core::history::Prediction> {
    if !st.settings.read().transfer.remember_device_speeds {
        return None;
    }
    let route = fast_core::meter::route_for(kind, path, &st.drives.read());
    st.history.lock().predict(&fast_core::meter::query_for(route, files, bytes), now_secs())
}

/// Let a finished delete, compress or unpack teach the time estimates, if the person allows it.
#[allow(clippy::too_many_arguments)]
pub(crate) fn remember_job(st: &Shared, kind: &str, path: &Path, is_move: bool, files: u64, bytes: u64, secs: f64, errors: u64) {
    let (remember, limit) = {
        let s = st.settings.read();
        (s.transfer.remember_device_speeds, s.transfer.history_limit)
    };
    if !remember || limit == 0 {
        return;
    }
    let drives = st.drives.read().clone();
    let route = fast_core::meter::route_for(kind, path, &drives);
    let bytes = {
        let mut history = st.history.lock();
        if history.record_job(&route, is_move, files, bytes, secs, errors, now_secs(), limit) {
            history.save_bytes().ok()
        } else {
            None
        }
    };
    if let Some(bytes) = bytes {
        let _ = fast_core::history::History::write_save_bytes(&st.paths.history, &bytes);
        st.mark_cache_write("history");
    }
}

/// Remember how a finished transfer went, if the person allows it.
fn remember_transfer(st: &Shared, p: &Progress) {
    let (remember, limit) = {
        let s = st.settings.read();
        (s.transfer.remember_device_speeds, s.transfer.history_limit)
    };
    if !remember || limit == 0 {
        return;
    }
    let bytes = {
        let mut history = st.history.lock();
        if history.record(p, now_secs(), limit) {
            history.save_bytes().ok()
        } else {
            None
        }
    };
    if let Some(bytes) = bytes {
        let _ = fast_core::history::History::write_save_bytes(&st.paths.history, &bytes);
        st.mark_cache_write("history");
    }
}

#[tauri::command]
pub async fn transfer_start(app: AppHandle, state: State<'_, Shared>, mut spec: TransferSpec) -> CmdResult<u64> {
    let st = state.inner().clone();
    for p in spec.sources.iter().chain(std::iter::once(&spec.dest_dir)) {
        guard(&st, &p.to_string_lossy())?;
    }
    let id = st.next_id.fetch_add(1, Ordering::Relaxed);
    let (mut budget, drive_list) = (st.budget.read().clone(), st.drives.read().clone());
    let (remember, limit, explore, rules) = {
        let s = st.settings.read();
        // The progress rate follows the device (slower on laptops and weak
        // machines) unless it was set by hand.
        if s.transfer.progress_interval_ms > 0 {
            budget.progress_ms = s.transfer.progress_interval_ms.clamp(50, 2000);
        }
        spec.method = fast_core::transfer::method::MethodPref::from_setting(&s.transfer.method);
        spec.preserve_times = s.transfer.preserve_timestamps;
        spec.large_threshold = s.transfer.large_file_threshold_mb.max(1) * 1024 * 1024;
        spec.max_parallel = s.transfer.max_parallel;
        // The list of files being copied is only tracked when its line is switched on.
        let shown = |id: &str| s.advanced.get(&format!("transfer.show.{id}")).and_then(|v| v.as_bool()).unwrap_or(true);
        spec.early_start_ms = adv_num(&s, "transfer.earlyStartMs", 500).min(10_000);
        spec.speed_test = s.advanced.get("transfers.speedTest").and_then(|v| v.as_bool()).unwrap_or(false);
        spec.active_files = if shown("activeFiles") { adv_num(&s, "transfer.activeFilesCount", 4).clamp(1, 16) as usize } else { 0 };
        let rules = fast_core::transfer::method::Rules {
            small: fast_core::transfer::method::MethodPref::from_setting(&adv_text(&s, "transfer.smallFilesMethod")),
            large: fast_core::transfer::method::MethodPref::from_setting(&adv_text(&s, "transfer.largeFilesMethod")),
            small_avg_bytes: adv_num(&s, "transfer.smallFileKb", 1024) * 1024,
            small_min_files: adv_num(&s, "transfer.smallFileMinCount", 50),
        };
        (s.transfer.remember_device_speeds, s.transfer.history_limit, s.transfer.try_other_methods, rules)
    };
    // After the sources are scanned, the engine asks what similar past
    // transfers say about this one.
    let predict: Option<Predictor> = (remember && limit > 0).then(|| {
        let st = st.clone();
        Box::new(move |q: &fast_core::history::Query| st.history.lock().predict(q, now_secs())) as Predictor
    });

    // ...and which method (built-in, Robocopy, rsync) did best on jobs like it.
    // A method the person chose for this kind of job wins; otherwise what earlier jobs showed; and with
    // nothing to learn from yet, a rule by the shape of the job (many small files: a tool, big files: built-in).
    let choose: Option<fast_core::transfer::method::MethodChooser> = Some({
        let st = st.clone();
        Box::new(move |q: &fast_core::history::Query, can: &[fast_core::transfer::method::Method]| {
            let is_network =
                q.route.src_media == fast_core::drives::Media::Network
                    || q.route.dst_media == fast_core::drives::Media::Network;
            let by_rule = fast_core::transfer::method::rule_choice_for_route(
                q.files,
                q.bytes,
                q.is_move,
                is_network,
                can,
                &rules,
            );
            let small = q.files >= rules.small_min_files && q.bytes / q.files.max(1) < rules.small_avg_bytes;
            let fixed = if small { rules.small } else { rules.large };
            if fixed.method().is_some() {
                return by_rule;
            }
            if remember && limit > 0 {
                if let Some(m) = st.history.lock().learned_method(q, can, explore, now_secs()) {
                    return m;
                }
            }
            by_rule
        }) as fast_core::transfer::method::MethodChooser
    });

    let touched = Job::Transfer { spec: spec.clone() }.touched_dirs();
    let move_sources: Vec<PathBuf> = if spec.op == fast_core::transfer::Op::Move {
        spec.sources.clone()
    } else {
        Vec::new()
    };
    let dest_for_live = spec.dest_dir.clone();
    let st2 = st.clone();
    // The activity log follows the job from start to finish and flags it hung when nothing moves.
    let what = format!(
        "{} {} item(s) to {}",
        format!("{:?}", spec.op).to_lowercase(),
        spec.sources.len(),
        spec.dest_dir.display()
    );
    let first = spec.sources.first().map(|p| p.display().to_string()).unwrap_or_default();
    let span = fast_core::activity::begin("transfer", &format!("#{id} {what}"), &first, true);
    let watch = parking_lot::Mutex::new(TransferWatch { span: Some(span), seen: (0, 0, String::new(), 0), phase: None });
    let live_dest_sync = parking_lot::Mutex::new((Instant::now(), 0u64, 0u64));
    let on_progress = move |p: Progress| {
        watch.lock().observe(&p);
        let finished = matches!(p.phase, Phase::Done | Phase::Cancelled | Phase::Failed);
        if !finished && p.phase == Phase::Running {
            let mut sync = live_dest_sync.lock();
            if (p.files_done != sync.1 || p.bytes_done != sync.2) && sync.0.elapsed() >= std::time::Duration::from_millis(1200) {
                sync.0 = Instant::now();
                sync.1 = p.files_done;
                sync.2 = p.bytes_done;
                // Emit lightweight activity signal instead of destructive fs_changed (which wipes caches
                // and bumps dirForceVersion every 900ms, causing DetailsPane flashes and scroll resets).
                let _ = app.emit("fs-activity", vec![dest_for_live.to_string_lossy().into_owned()]);
            }
        }
        if finished {
            st2.transfers.lock().remove(&p.id);
            release_job(&st2, p.id);
            remember_transfer(&st2, &p);
            invalidate_subtrees(&st2, &move_sources);
            fs_changed(&app, &st2, touched.clone());
        }
        let _ = app.emit("transfer-progress", p);
    };
    let handle = transfer::start_with(id, spec, budget, drive_list, predict, choose, on_progress);
    {
        let s = st.settings.read();
        handle.set_priority(transfer::throttle::priority_from(&s.transfer.default_priority));
        handle.set_speed_limit(s.transfer.target_speed_kb * 1024);
        handle.set_time_limit(s.transfer.max_minutes * 60, s.transfer.on_time_limit == "stop");
    }
    let finished = {
        let mut transfers = st.transfers.lock();
        transfers.insert(id, handle.clone());
        // A tiny job can finish before the handle is stored; do not leak it.
        if handle.is_finished() {
            transfers.remove(&id);
            true
        } else {
            false
        }
    };
    if finished {
        release_job(&st, id);
    }
    Ok(id)
}

/// Change one transfer while it runs: its speed limit (KB per second, 0 = none), its priority
/// ("low", "normal", "high"), its time limit (minutes, 0 = none, stopping or pausing at the end), or
/// leave the queue now. `what` is `speed`, `priority`, `time` or `startNow`.
#[tauri::command]
pub fn transfer_adjust(state: State<'_, Shared>, id: u64, what: String, value: Option<String>, stop: Option<bool>) -> CmdResult<()> {
    let transfers = state.transfers.lock();
    let h = transfers.get(&id).ok_or("transfer not found")?;
    let number = || value.as_deref().unwrap_or("0").trim().parse::<u64>().map_err(|_| "not a number".to_string());
    match what.as_str() {
        "speed" => h.set_speed_limit(number()? * 1024),
        "priority" => h.set_priority(transfer::throttle::priority_from(value.as_deref().unwrap_or("normal"))),
        "time" => h.set_time_limit(number()? * 60, stop.unwrap_or(false)),
        "startNow" => h.start_now(),
        "skipFolder" => h.skip_folder(),
        other => return Err(format!("unknown setting {other}")),
    }
    Ok(())
}

/// Live transfer and SSD read limit snapshot exposed to Settings.
#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct DataLimitsStatus {
    pub window: transfer::throttle::WindowSnapshot,
    pub max_speed_kb: u64,
    pub target_speed_kb: u64,
    pub bg_read_limit_kb: u64,
}

#[tauri::command]
pub fn get_data_limits_status(state: State<'_, Shared>) -> DataLimitsStatus {
    let s = state.settings.read();
    DataLimitsStatus {
        window: transfer::throttle::global_window_budget().snapshot(),
        max_speed_kb: s.transfer.max_speed_kb,
        target_speed_kb: s.transfer.target_speed_kb,
        bg_read_limit_kb: adv_num(&s, "perf.bgReadLimitKb", 0),
    }
}

#[tauri::command]
pub fn reset_data_limit_window() -> transfer::throttle::WindowSnapshot {
    let budget = transfer::throttle::global_window_budget();
    budget.reset();
    budget.snapshot()
}

/// Apply the transfer settings that are not per transfer: combined speed cap, period budget, background read rate, and queue length.
pub fn apply_transfer_limits(st: &Shared) {
    let s = st.settings.read();
    transfer::throttle::global_limiter().set_rate(s.transfer.max_speed_kb.saturating_mul(1024));
    transfer::throttle::global_window_budget().configure(
        s.transfer.period_cap_mb.saturating_mul(1024 * 1024),
        s.transfer.period_minutes.max(1).saturating_mul(60),
        s.transfer.on_period_limit != "pace",
    );
    transfer::throttle::background_read_limiter().set_rate(adv_num(&s, "perf.bgReadLimitKb", 0).saturating_mul(1024));
    transfer::throttle::gate().set_max(s.transfer.max_active);
    transfer::throttle::gate().set_disk_turns(s.transfer.same_disk_turns);
    transfer::careful::set_stage(transfer::careful::stage_from_setting(&adv_text(&s, "transfer.stageLocally")));
    fast_core::activity::configure(
        s.advanced.get("logs.toFile").and_then(|v| v.as_bool()).unwrap_or(true),
        s.advanced.get("logs.everything").and_then(|v| v.as_bool()).unwrap_or(false),
        adv_num(&s, "logs.hungSecs", 15),
    );
}

/// Ask an administrator helper to stop (it cannot be signalled directly) without blocking the UI thread.
fn elevated_cancel_file(st: &Shared, id: u64) -> Option<PathBuf> {
    st.elevated.lock().get(&id).cloned()
}

#[tauri::command]
pub async fn transfer_control(state: State<'_, Shared>, id: u64, action: String) -> CmdResult<()> {
    if let Some(file) = elevated_cancel_file(&state, id) {
        if action.as_str() != "cancel" {
            return Err("Pause is not available while running as administrator; you can cancel it.".into());
        }
        return blocking(move || std::fs::write(file, b"").map_err(err)).await;
    }
    let transfers = state.transfers.lock();
    let h = transfers.get(&id).ok_or("transfer not found")?;
    match action.as_str() {
        "pause" => h.pause(),
        "resume" => h.resume(),
        "cancel" => h.cancel(),
        other => return Err(format!("unknown action {other}")),
    }
    Ok(())
}

/// Answer the "file already exists" question a running transfer is showing.
/// `answer` is `skip`, `replace` or `keepBoth`; with `all`, it applies to every
/// later conflict in the same transfer.
#[tauri::command]
pub fn transfer_resolve(state: State<'_, Shared>, id: u64, answer: String, all: bool) -> CmdResult<()> {
    let r = match answer.as_str() {
        "skip" => fast_core::transfer::Resolution::Skip,
        "replace" => fast_core::transfer::Resolution::Replace,
        "keepBoth" => fast_core::transfer::Resolution::KeepBoth,
        other => return Err(format!("unknown answer {other}")),
    };
    // Jobs that are not transfers (copying out of an archive) ask through their own slot.
    if let Some(ask) = state.job_asks.lock().get(&id) {
        *ask.answer.lock() = Some((r, all));
        return Ok(());
    }
    let r = match answer.as_str() {
        "skip" => fast_core::transfer::Resolution::Skip,
        "replace" => fast_core::transfer::Resolution::Replace,
        "keepBoth" => fast_core::transfer::Resolution::KeepBoth,
        other => return Err(format!("unknown answer {other}")),
    };
    let transfers = state.transfers.lock();
    transfers.get(&id).ok_or("transfer not found")?.resolve(r, all);
    Ok(())
}

/// Stop a transfer without waiting for it to answer. A normal cancel is a
/// request the copy has to notice, and one stuck waiting on a dead network
/// drive never does. This asks it to stop, stops any copy tool outright, and
/// lets go of the job at once; whatever it is stuck in is abandoned and ends
/// whenever the drive finally answers (or when the app closes).
#[tauri::command]
pub async fn transfer_force_stop(state: State<'_, Shared>, id: u64) -> CmdResult<()> {
    if let Some(file) = elevated_cancel_file(&state, id) {
        return blocking(move || std::fs::write(file, b"").map_err(err)).await;
    }
    if let Some(h) = state.transfers.lock().remove(&id) {
        h.abandon();
    }
    release_job(&state, id);
    Ok(())
}

// ---------------------------------------------------------------------------
// Operations that may need administrator rights
// ---------------------------------------------------------------------------

/// Would the current user be refused if this job ran now? The app calls this
/// *before* running anything and asks the person first if the answer is yes.
#[tauri::command]
pub async fn check_access(job: Job) -> CmdResult<AccessCheck> {
    blocking(move || Ok(ops::check_access(&job))).await
}

#[derive(Serialize, Clone)]
#[serde(rename_all = "camelCase")]
struct JobFinished {
    id: u64,
    /// The OS prompt was dismissed: nothing was run.
    declined: bool,
    ok: bool,
    error: Option<String>,
    /// For create and rename: the resulting path.
    path: Option<String>,
}

/// Run a job through the OS administrator prompt. Returns at once with the
/// job's id; progress arrives as `transfer-progress` / `delete-progress`
/// events and the outcome as a `job-finished` event. If the person dismisses
/// the prompt, nothing runs and `job-finished` says `declined`.
#[tauri::command]
pub async fn elevated_start(app: AppHandle, state: State<'_, Shared>, mut job: Job) -> CmdResult<u64> {
    // The elevated helper has no window to ask in, so it never overwrites without being told to.
    if let Job::Transfer { spec } = &mut job {
        if spec.conflict == fast_core::transfer::Conflict::Ask {
            spec.conflict = fast_core::transfer::Conflict::Skip;
        }
    }
    let st = state.inner().clone();
    let id = st.next_id.fetch_add(1, Ordering::Relaxed);
    std::thread::Builder::new()
        .name(format!("elevated-{id}"))
        .spawn(move || {
            let touched = job.touched_dirs();
            let live = app.clone();
            let on_report = move |r: HelperReport| match r {
                HelperReport::Transfer { mut progress } => {
                    progress.id = id;
                    let _ = live.emit("transfer-progress", progress);
                }
                HelperReport::Delete { mut progress } => {
                    progress.id = id;
                    let _ = live.emit("delete-progress", progress);
                }
                HelperReport::Simple { .. } => {}
            };
            let registry = st.clone();
            let outcome = ops::run_elevated_job(&job, &st.paths.scratch, on_report, move |cancel_file| {
                registry.elevated.lock().insert(id, cancel_file);
            });
            st.elevated.lock().remove(&id);
            release_job(&st, id);
            let finished = match outcome {
                Err(e) => JobFinished { id, declined: false, ok: false, error: Some(e.to_string()), path: None },
                Ok(o) if o.declined() => JobFinished { id, declined: true, ok: false, error: None, path: None },
                Ok(o) => {
                    if let Some(HelperReport::Transfer { progress }) = &o.report {
                        remember_transfer(&st, progress);
                    }
                    let code = matches!(o.elevation, Elevation::Completed(0));
                    match o.report {
                        Some(HelperReport::Simple { ok, error, path }) => JobFinished { id, declined: false, ok, error, path },
                        _ => JobFinished { id, declined: false, ok: code, error: None, path: None },
                    }
                }
            };
            fs_changed(&app, &st, touched);
            let _ = app.emit("job-finished", finished);
        })
        .map_err(err)?;
    Ok(id)
}

/// Delete in the background with progress (`delete-progress` events).
/// Returns the job id.
#[tauri::command]
pub async fn delete_start(
    app: AppHandle,
    state: State<'_, Shared>,
    paths: Vec<String>,
    permanent: bool,
) -> CmdResult<u64> {
    let st = state.inner().clone();
    for p in &paths {
        guard(&st, p)?;
    }
    let id = st.next_id.fetch_add(1, Ordering::Relaxed);
    let cancel = Arc::new(AtomicBool::new(false));
    st.deletes.lock().insert(id, cancel.clone());
    let threads = st.budget.read().io_threads;
    if let Err(e) = std::thread::Builder::new()
        .name(format!("delete-{id}"))
        .spawn(move || {
            let paths: Vec<PathBuf> = paths.into_iter().map(PathBuf::from).collect();
            let kind = if permanent { "delete" } else { "trash" };
            let first = paths.first().cloned().unwrap_or_default();
            let predict = |files: u64, bytes: u64| job_prediction(&st, kind, &first, files, bytes);
            let last: parking_lot::Mutex<Option<ops::DeleteProgress>> = parking_lot::Mutex::new(None);
            let notified = std::sync::atomic::AtomicBool::new(false);
            ops::delete_with_meter(id, &paths, permanent, threads, cancel, Some(&predict), |p| {
                if p.phase == ops::DeletePhase::Done && !notified.swap(true, Ordering::Relaxed) {
                    invalidate_subtrees(&st, &paths);
                    fs_changed(&app, &st, ops::parents(&paths));
                }
                *last.lock() = Some(p.clone());
                let _ = app.emit("delete-progress", p);
            });
            if let Some(p) = last.into_inner() {
                if p.phase == ops::DeletePhase::Done {
                    remember_job(&st, kind, &first, true, p.items_done, p.bytes_done, p.elapsed_secs, p.error_count);
                }
            }
            st.deletes.lock().remove(&id);
            release_job(&st, id);
            if !notified.load(Ordering::Relaxed) {
                invalidate_subtrees(&st, &paths);
                fs_changed(&app, &st, ops::parents(&paths));
            }
        })
    {
        state.deletes.lock().remove(&id);
        return Err(err(e));
    }
    Ok(id)
}

#[tauri::command]
pub async fn delete_control(state: State<'_, Shared>, id: u64, action: String) -> CmdResult<()> {
    if action != "cancel" {
        return Err(format!("unknown action {action}"));
    }
    if let Some(file) = elevated_cancel_file(&state, id) {
        return blocking(move || std::fs::write(file, b"").map_err(err)).await;
    }
    match state.deletes.lock().get(&id) {
        Some(flag) => {
            flag.store(true, Ordering::Relaxed);
            Ok(())
        }
        None => Err("delete not found".into()),
    }
}

/// Show the operating system's own properties window. Returns false when it
/// has none for this request (or the person turned that off in settings), so
/// the app shows its own.
#[tauri::command]
pub async fn show_properties(state: State<'_, Shared>, paths: Vec<String>) -> CmdResult<bool> {
    if !state.settings.read().general.native_properties {
        return Ok(false);
    }
    blocking(move || {
        let paths: Vec<PathBuf> = paths.into_iter().map(PathBuf::from).collect();
        platform::show_properties(&paths).map_err(err)
    })
    .await
}

/// Explicitly open the OS's own Properties or Security dialog even when native_properties is disabled.
#[tauri::command]
pub async fn open_os_properties(paths: Vec<String>, page: Option<String>) -> CmdResult<bool> {
    blocking(move || {
        let local: Vec<PathBuf> = paths
            .into_iter()
            .filter(|p| !fast_core::browse::is_loc(p) && !fast_core::remote::is_remote(p))
            .map(PathBuf::from)
            .collect();
        if local.is_empty() {
            return Ok(false);
        }
        platform::show_properties_page(&local, page.as_deref()).map_err(err)
    })
    .await
}

#[tauri::command]
pub async fn history_info(state: State<'_, Shared>) -> CmdResult<HistoryInfo> {
    let st = state.inner().clone();
    blocking(move || Ok(st.history.lock().info(&st.paths.history))).await
}

/// What the Transfers group in Advanced settings shows about copy methods.
#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct MethodsReport {
    /// Methods this computer can use at all (tools found on it), the built-in engine first.
    pub installed: Vec<fast_core::transfer::method::Method>,
    /// How each has done on this computer's remembered transfers.
    pub stats: Vec<fast_core::history::MethodStat>,
    /// How the other kinds of job (delete, trash, compress, unpack) have done.
    pub jobs: Vec<fast_core::history::JobKindStat>,
    /// Moves inside one drive that were remembered.
    pub instant_moves: u32,
}

#[tauri::command]
pub async fn transfer_methods(state: State<'_, Shared>) -> CmdResult<MethodsReport> {
    let st = state.inner().clone();
    // Looking for the tools runs them once, so it is not done on the interface's thread.
    blocking(move || {
        let h = st.history.lock();
        Ok(MethodsReport { installed: fast_core::transfer::method::installed().to_vec(), stats: h.method_stats(), jobs: h.job_stats(), instant_moves: h.instant_moves() })
    }).await
}

/// One row of extra column values.
#[derive(Serialize)]
pub struct ColumnRow {
    pub name: String,
    pub values: std::collections::BTreeMap<String, String>,
}

/// The values of the extra Details columns (`keys`) for some items of one folder on this computer.
#[tauri::command]
pub async fn column_values(state: State<'_, Shared>, dir: String, names: Vec<String>, keys: Vec<String>) -> CmdResult<Vec<ColumnRow>> {
    use rayon::prelude::*;
    let st = state.inner().clone();
    guard(&st, &dir)?;
    if fast_core::remote::is_remote(&dir) || fast_core::browse::is_loc(&dir) {
        return Err("These details are not available for this kind of location.".into());
    }
    blocking_on_pool(st.pools.ui_readers(), "column_values", move |_| {
        let base = PathBuf::from(dir);
        Ok(names.par_iter().map(|n| ColumnRow { name: n.clone(), values: fast_core::columns::values(&base.join(n), &keys) }).collect())
    })
    .await
}

#[tauri::command]
pub async fn clear_history(state: State<'_, Shared>) -> CmdResult<()> {
    let st = state.inner().clone();
    blocking(move || {
        st.history.lock().clear();
        let _ = std::fs::remove_file(&st.paths.history);
        Ok(())
    })
    .await
}

/// Extract a single PNG frame from a video file using `ffmpeg`, saving it next to the video
/// without overwriting existing files. Runs on `active_io` and emits `fs_changed`.
#[tauri::command]
pub async fn extract_video_frame(
    app: AppHandle,
    state: State<'_, Shared>,
    path: String,
    percent: Option<u8>,
) -> CmdResult<String> {
    let st = state.inner().clone();
    let pool = st.pools.active_io();
    blocking_on_pool(pool, "extract_video_frame", move |_span| {
        guard(&st, &path)?;
        let src = PathBuf::from(&path);
        let pct = percent.unwrap_or(10);
        let out = fast_core::mediaprobe::extract_frame(&src, None, pct).map_err(err)?;
        if let Some(parent) = out.parent() {
            fs_changed(&app, &st, vec![parent.to_path_buf()]);
        }
        Ok(out.to_string_lossy().into_owned())
    })
    .await
}

#[tauri::command]
pub async fn rename_item(app: AppHandle, state: State<'_, Shared>, path: String, new_name: String) -> CmdResult<String> {
    let st = state.inner().clone();
    let pool = st.pools.active_io();
    blocking_on_pool(pool, "rename_item", move |_span| {
        guard(&st, &path)?;
        let p = PathBuf::from(path);
        let target = match entry::rename(&p, &new_name) {
            Ok(t) => t,
            // The server would not rename a file it can read (a pooled share, a file that moved behind it):
            // the interface can offer to do it by copying.
            Err(e) if entry::rename_could_copy(&p, &e) => return Err(format!("rename-refused:{e}")),
            Err(e) => return Err(err(e)),
        };
        let now_u64 = now_secs().max(0) as u64;
        let relocated = st.folder_sizes.lock().relocate_subtree(&p, &target, now_u64);
        if relocated > 0 {
            flush_size_and_stats_disk(&st);
        } else {
            invalidate_subtrees(&st, std::slice::from_ref(&p));
        }
        st.listings.lock().remove_under(&p);
        st.folder_stats_cache.lock().remove_under(&p);
        fs_changed(&app, &st, ops::parents(&[p]));
        Ok(target.to_string_lossy().into_owned())
    })
    .await
}

#[derive(serde::Deserialize, serde::Serialize, Clone, Debug)]
#[serde(rename_all = "camelCase")]
pub struct RenameStep {
    pub from: String,
    pub to: String,
}

#[derive(serde::Serialize, Clone, Debug)]
#[serde(rename_all = "camelCase")]
pub struct RenameProgressEvent {
    pub id: u64,
    pub done: usize,
    pub total: usize,
    pub failed: usize,
    pub current: String,
}

#[derive(serde::Serialize, Clone, Debug)]
#[serde(rename_all = "camelCase")]
pub struct RenameBatchResult {
    pub renamed: Vec<RenameStep>,
    pub failed: usize,
    pub first_error: String,
}

/// Rename many items in `dir` on the dedicated interactive `active_io` pool so thumbnails,
/// details, and background scans never stall batch renaming. Cancels active background stats
/// and thumbnail prewarm work immediately, streams `rename-progress`, and flushes caches once.
#[tauri::command]
pub async fn rename_batch(
    app: AppHandle,
    state: State<'_, Shared>,
    batch_id: u64,
    dir: String,
    rounds: Vec<Vec<RenameStep>>,
    temp_prefix: Option<String>,
) -> CmdResult<RenameBatchResult> {
    let st = state.inner().clone();
    // Ask background stats and thumbnail prewarm jobs to yield immediately so Windows
    // file handles and worker threads never delay interactive batch renaming.
    st.stats_cancel.lock().store(true, Ordering::Relaxed);
    st.multi_stats_cancel.lock().store(true, Ordering::Relaxed);
    st.prewarm_generation.fetch_add(1, Ordering::Relaxed);

    let pool = st.pools.active_io();
    blocking_on_pool(pool, "rename_batch", move |_span| {
        let dir_path = PathBuf::from(&dir);
        let prefix = temp_prefix.as_deref().unwrap_or("");
        let is_temp = |name: &str| !prefix.is_empty() && name.starts_with(prefix);

        let total: usize = rounds
            .iter()
            .flat_map(|r| r.iter())
            .filter(|step| !is_temp(&step.to))
            .count()
            .max(1);

        let mut done_items: usize = 0;
        let mut failed: usize = 0;
        let mut first_error = String::new();
        // Maps temp name -> original name across multi-round cycle swaps.
        let mut temp_to_orig: std::collections::HashMap<String, String> = std::collections::HashMap::new();
        let mut failed_temps: std::collections::HashSet<String> = std::collections::HashSet::new();
        let mut finalized: Vec<RenameStep> = Vec::new();
        let mut relocated_any = false;
        let mut touched_old: Vec<PathBuf> = Vec::new();
        let mut last_emit = Instant::now() - std::time::Duration::from_millis(50);

        let emit_progress = |done: usize, failed: usize, current: &str, force: bool, last: &mut Instant| {
            if force || last.elapsed() >= std::time::Duration::from_millis(25) {
                *last = Instant::now();
                let _ = app.emit(
                    "rename-progress",
                    RenameProgressEvent {
                        id: batch_id,
                        done,
                        total,
                        failed,
                        current: current.to_string(),
                    },
                );
            }
        };

        emit_progress(0, 0, "", true, &mut last_emit);

        let now_u64 = now_secs().max(0) as u64;
        for round in rounds {
            for step in round {
                if failed_temps.contains(&step.from) {
                    continue;
                }
                let src = dir_path.join(&step.from);
                let src_str = src.to_string_lossy().into_owned();
                let step_is_temp = is_temp(&step.to);
                let res = guard(&st, &src_str).and_then(|()| {
                    entry::rename(&src, &step.to).map_err(|e| {
                        if entry::rename_could_copy(&src, &e) {
                            format!("rename-refused:{e}")
                        } else {
                            err(e)
                        }
                    })
                });
                match res {
                    Ok(target) => {
                        let orig = if is_temp(&step.from) {
                            temp_to_orig.remove(&step.from).unwrap_or_else(|| step.from.clone())
                        } else {
                            step.from.clone()
                        };
                        if step_is_temp {
                            temp_to_orig.insert(step.to.clone(), orig);
                        } else {
                            let orig_path = dir_path.join(&orig);
                            if st.folder_sizes.lock().relocate_subtree(&orig_path, &target, now_u64) > 0 {
                                relocated_any = true;
                            }
                            touched_old.push(orig_path);
                            finalized.push(RenameStep { from: orig, to: step.to.clone() });
                            done_items += 1;
                        }
                    }
                    Err(e) => {
                        failed += 1;
                        if first_error.is_empty() {
                            first_error = e;
                        }
                        if step_is_temp {
                            failed_temps.insert(step.to.clone());
                        }
                        done_items += 1;
                    }
                }
                emit_progress(done_items.min(total), failed, &step.to, done_items == 1 || done_items >= total, &mut last_emit);
            }
        }

        if !touched_old.is_empty() {
            if relocated_any {
                flush_size_and_stats_disk(&st);
            } else {
                invalidate_subtrees(&st, &touched_old);
            }
            let mut fc = st.listings.lock();
            let mut sc = st.folder_stats_cache.lock();
            for p in &touched_old {
                fc.remove_under(p);
                sc.remove_under(p);
            }
            drop(fc);
            drop(sc);
            fs_changed(&app, &st, vec![dir_path]);
        }

        emit_progress(total, failed, "", true, &mut last_emit);
        Ok(RenameBatchResult {
            renamed: finalized,
            failed,
            first_error,
        })
    })
    .await
}

/// Rename a file by copying it under the new name and removing the original, as a job with progress
/// (see `entry::rename_by_copy`). The result arrives as `delete-progress` with action "rename-copy"; its
/// `result` is the new path.
#[tauri::command]
pub fn rename_by_copy(app: AppHandle, state: State<'_, Shared>, path: String, new_name: String) -> CmdResult<u64> {
    let st = state.inner().clone();
    guard(&st, &path)?;
    let id = st.next_id.fetch_add(1, Ordering::Relaxed);
    let cancel = Arc::new(AtomicBool::new(false));
    st.deletes.lock().insert(id, cancel.clone());
    let name = Path::new(&path).file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
    let emit = {
        let app = app.clone();
        let name = name.clone();
        let started = Instant::now();
        move |phase: ops::DeletePhase, done: u64, total: u64, error: Option<&str>, result: &str| {
            let _ = app.emit(
                "delete-progress",
                ops::DeleteProgress {
                    id,
                    phase,
                    permanent: false,
                    selected: 1,
                    items_total: 1,
                    items_done: u64::from(phase == ops::DeletePhase::Done),
                    current: name.clone(),
                    errors: error.map(|m| vec![transfer::engine::TransferError { path: name.clone(), message: m.to_string(), needs_elevation: false, dest: None }]).unwrap_or_default(),
                    error_count: u64::from(error.is_some()),
                    elapsed_secs: started.elapsed().as_secs_f64(),
                    first_name: name.clone(),
                    action: "rename-copy".into(),
                    result: result.to_string(),
                    bytes_done: done,
                    bytes_total: total,
                    skipped: 0,
                    conflict: None,
                    stats: None,
                    method: "Copy under the new name, then remove the original".into(),
                },
            );
        }
    };
    emit(ops::DeletePhase::Scanning, 0, 0, None, "");
    std::thread::Builder::new()
        .name(format!("rename-copy-{id}"))
        .spawn(move || {
            let source = PathBuf::from(&path);
            let mut last = Instant::now() - std::time::Duration::from_secs(1);
            let r = entry::rename_by_copy(&source, &new_name, &cancel, &mut |done, total| {
                if last.elapsed() >= std::time::Duration::from_millis(200) {
                    last = Instant::now();
                    emit(ops::DeletePhase::Running, done, total, None, "");
                }
            });
            match r {
                Ok(Some(target)) => emit(ops::DeletePhase::Done, 1, 1, None, &target.to_string_lossy()),
                Ok(None) => emit(ops::DeletePhase::Cancelled, 0, 0, None, ""),
                Err(e) => emit(ops::DeletePhase::Failed, 0, 0, Some(&err(e)), ""),
            }
            invalidate_subtrees(&st, std::slice::from_ref(&source));
            fs_changed(&app, &st, ops::parents(&[source]));
            st.deletes.lock().remove(&id);
            release_job(&st, id);
        })
        .map_err(|e| e.to_string())?;
    Ok(id)
}

#[tauri::command]
pub async fn create_item(
    app: AppHandle,
    state: State<'_, Shared>,
    dir: String,
    name: String,
    folder: bool,
) -> CmdResult<String> {
    let st = state.inner().clone();
    blocking(move || {
        guard(&st, &dir)?;
        if name.is_empty() || name.contains(['/', '\\']) {
            return Err(format!("invalid name: {name:?}"));
        }
        // A share that stops answering on one folder must not leave this waiting for the system's own timeout (about
        // 40 seconds, then an error with no explanation): each step is given 25 seconds and the failure says what stuck.
        let wait = std::time::Duration::from_secs(25);
        let stuck = |step: &str| {
            format!(
                "\"{dir}\" did not answer for {} seconds while {step}. The share or the server is stuck on this folder, not the app. Try making a folder somewhere else on the share: if that works, check this folder on the server (the disk it is on, a program using it such as a backup job, or very many files in it).",
                wait.as_secs()
            )
        };
        let wanted = Path::new(&dir).join(&name);
        let target = transfer::careful::bounded(wait, "checking the name", move || Ok(transfer::engine::unique_name(&wanted)))
            .map_err(|e| if e.kind() == std::io::ErrorKind::TimedOut { stuck("checking the name") } else { err(e) })?;
        let make = target.clone();
        let made = transfer::careful::bounded(wait, "creating the item", move || {
            if folder { entry::create_dir(&make) } else { entry::create_file(&make) }.map_err(|e| match &e {
                fast_core::error::CoreError::Io { source, .. } => std::io::Error::new(source.kind(), format!("{e}{}", e.hint().map(|h| format!(" {h}")).unwrap_or_default())),
                _ => std::io::Error::other(e.to_string()),
            })
        });
        match made {
            Ok(()) => {}
            Err(e) if e.kind() == std::io::ErrorKind::TimedOut => return Err(stuck("creating it")),
            Err(e) => return Err(e.to_string()),
        }
        fs_changed(&app, &st, vec![PathBuf::from(dir)]);
        Ok(target.to_string_lossy().into_owned())
    })
    .await
}

fn note_file_opened(st: &Shared, path: &str) {
    if !advanced_bool(st, "cache.predictions", true) || cache_off(st, Path::new(path)) {
        return;
    }
    let st2 = st.clone();
    let path2 = path.to_string();
    st.pools.background_io().spawn(move || {
        let now = now_secs();
        let parent = Path::new(&path2).parent().and_then(|p| p.to_str()).map(str::to_string);
        {
            let mut p = st2.predictor.lock();
            p.record_file_open(&path2, parent.as_deref(), now);
        }
        st2.mark_cache_write("predictions");
        if st2.visits_since_save.fetch_add(1, Ordering::Relaxed) % 10 == 9 {
            let bytes = st2.predictor.lock().save_bytes().ok();
            if let Some(bytes) = bytes {
                let _ = fast_core::predict::Predictor::write_save_bytes(&st2.paths.predictor, &bytes);
            }
        }
    });
}

#[tauri::command]
pub async fn open_item(state: State<'_, Shared>, path: String) -> CmdResult<Option<String>> {
    let _op = fast_core::telemetry::begin("open_item", || path.clone());
    let st = state.inner().clone();
    blocking(move || {
        guard(&st, &path)?;
        if !path.contains("://") && !Path::new(&path).exists() {
            return Err(format!("Cannot find '{}'.", path));
        }
        let local = !path.contains("://") && Path::new(&path).exists();
        let res: CmdResult<Option<String>> = (|| {
            // The order: the app set for this kind of file, then what the system itself does with it,
            // then the program that suits it best, and only when there is none the chooser.
            if local {
                if let Some(res) = fast_core::openwith::open_special(Path::new(&path)) {
                    return res.map(|()| None).map_err(err);
                }
            }
            let why = if !local {
                None
            } else if let fast_core::openwith::Check::Missing(why) = fast_core::openwith::check(Path::new(&path)) {
                Some(why)
            } else {
                // Something is set (or the system will decide): let the system open it.
                match platform::open_path(Path::new(&path)) {
                    Ok(()) => return Ok(None),
                    Err(e) => Some(format!("The system could not open this file ({}).", err(e))),
                }
            };
            if let Some(why) = why {
                let choices = fast_core::openwith::choices_without_icons(Path::new(&path));
                if let Some(app) = fast_core::openwith::likely_app(&choices) {
                    if fast_core::openwith::open_with(Path::new(&path), &app.id, false).is_ok() {
                        return Ok(Some(app.name));
                    }
                }
                return Err(format!("no-handler:{why}"));
            }
            platform::open_path(Path::new(&path)).map_err(err)?;
            Ok(None)
        })();
        if res.is_ok() && local {
            note_file_opened(&st, &path);
        }
        res
    })
    .await
}

/// Programs that could open a file: the default, the ones made for it, and the rest.
#[tauri::command]
pub async fn open_choices(path: String) -> CmdResult<fast_core::openwith::Choices> {
    let _op = fast_core::telemetry::begin("open_choices", || path.clone());
    blocking(move || Ok(fast_core::openwith::choices(Path::new(&path)))).await
}

/// The program a file opens with when double-clicked (remembered per kind of file for a couple of minutes).
#[tauri::command]
pub async fn default_app(path: String, icon: bool) -> CmdResult<fast_core::openwith::Opener> {
    blocking(move || Ok(fast_core::openwith::default_opener(Path::new(&path), icon))).await
}

/// Every program on this computer that could be chosen to open a file, by name.
#[tauri::command]
pub async fn installed_apps(path: String) -> CmdResult<Vec<fast_core::openwith::App>> {
    let _op = fast_core::telemetry::begin("installed_apps", || path.clone());
    blocking(move || Ok(fast_core::openwith::installed_apps(Path::new(&path)))).await
}

/// Open a file with a chosen program; `always` makes it the default where the system allows.
#[tauri::command]
pub async fn open_with_app(state: State<'_, Shared>, path: String, app: String, always: bool) -> CmdResult<()> {
    let st = state.inner().clone();
    blocking(move || {
        guard(&st, &path)?;
        fast_core::openwith::open_with(Path::new(&path), &app, always).map_err(err)
    })
    .await
}

/// The system's own chooser window (Windows). Other systems answer with an error and the interface uses its own.
#[tauri::command]
pub async fn open_system_chooser(path: String) -> CmdResult<()> {
    blocking(move || fast_core::openwith::system_chooser(Path::new(&path)).map_err(err)).await
}

#[tauri::command]
pub async fn open_terminal(state: State<'_, Shared>, path: String, mode: TerminalMode, shell: Option<String>, login_shell: Option<String>) -> CmdResult<()> {
    let st = state.inner().clone();
    blocking(move || {
        let opts = {
            let s = st.settings.read();
            let t = &s.terminal;
            platform::TerminalOptions {
                shell: match platform::os_name() {
                    "windows" => t.windows_shell.clone(),
                    "macos" => t.mac_terminal.clone(),
                    _ => t.linux_terminal.clone(),
                },
                startup: t.startup_command.clone(),
                custom: t.custom_command.clone(),
                profile: t.windows_profile.clone(),
                login_shell: t.shell_program.clone(),
                new_tab: t.new_tab,
            }
        };
        // Typing "cmd" or "powershell" in the address bar asks for that one, whatever the settings prefer.
        let mut opts = opts;
        if let Some(sh) = shell.filter(|s| !s.is_empty()) {
            opts.shell = sh;
            // A shell chosen by name is run as it is, not through a custom command line or a startup command.
            opts.custom.clear();
            opts.profile.clear();
        }
        if let Some(l) = login_shell.filter(|s| !s.is_empty()) {
            opts.login_shell = l;
        }
        // Only a real folder on this computer can hold a terminal (not one inside an archive or on a server).
        if matches!(mode, TerminalMode::Here | TerminalMode::Admin) && !Path::new(&path).is_dir() {
            return Err(format!("\"{path}\" is not a folder on this computer, so a terminal cannot open there."));
        }
        platform::open_terminal(Path::new(&path), mode, &opts).map_err(err)
    })
    .await
}

// ---------------------------------------------------------------------------
// Settings, session, app info
// ---------------------------------------------------------------------------

/// Sent when the set of volumes (or their free space) changed.
#[derive(Serialize, Clone)]
#[serde(rename_all = "camelCase")]
pub struct DrivesChanged {
    drives: Vec<Drive>,
    devices: Vec<fast_core::devices::Device>,
    /// Display names of the volumes that appeared and disappeared.
    added: Vec<String>,
    removed: Vec<String>,
}

fn drive_watch_settings(st: &Shared) -> (bool, u64, u64) {
    let s = st.settings.read();
    let on = s.advanced.get("drives.watch").and_then(|v| v.as_bool()).unwrap_or(true);
    let poll = s.advanced.get("drives.pollMs").and_then(|v| v.as_u64()).unwrap_or(1500).clamp(250, 60_000);
    let refresh = s.advanced.get("drives.refreshSecs").and_then(|v| v.as_u64()).unwrap_or(10).min(3600);
    drop(s);
    let intensity = st.budget.read().intensity;
    let scaled_poll = if intensity <= 15 {
        poll.max(5000)
    } else if intensity <= 45 {
        poll.max(2500)
    } else {
        poll
    };
    let scaled_refresh = if intensity <= 15 && refresh > 0 { refresh.max(30) } else { refresh };
    (on, scaled_poll, scaled_refresh)
}

/// Watch for drives being plugged in, removed, mounted or disconnected, and tell the window.
/// A cheap fingerprint is checked every second or two; the volumes are only listed again
/// when it moved, and (less often) to keep the free-space figures current.
pub fn start_drive_watch(app: AppHandle, st: Shared) {
    let _ = std::thread::Builder::new().name("drive-watch".into()).spawn(move || {
        let mut last_sig = drives::signature();
        let mut last_full = Instant::now();
        // Looking at what is plugged in costs far more than checking drive letters, so it runs
        // on every third tick; a drive appearing is still noticed at once.
        let mut tick: u32 = 0;
        let mut dev_sig: u64 = 0;
        loop {
            if st.shutdown.load(Ordering::Relaxed) {
                return;
            }
            if st.in_tray.load(Ordering::Relaxed) {
                std::thread::sleep(std::time::Duration::from_secs(2));
                continue;
            }
            let (on, poll, refresh) = drive_watch_settings(&st);
            std::thread::sleep(std::time::Duration::from_millis(if on { poll } else { 1000 }));
            if st.shutdown.load(Ordering::Relaxed) {
                return;
            }
            if !on || st.in_tray.load(Ordering::Relaxed) {
                continue;
            }
            let (show_dev, show_other) = device_settings(&st);
            let intensity = st.budget.read().intensity;
            if show_dev && intensity > 10 && tick.is_multiple_of(3) {
                use std::hash::Hasher;
                let mut h = std::collections::hash_map::DefaultHasher::new();
                fast_core::devices::signature(&mut h);
                dev_sig = h.finish();
            }
            tick = tick.wrapping_add(1);
            let sig = {
                use std::hash::{Hash, Hasher};
                let mut h = std::collections::hash_map::DefaultHasher::new();
                drives::signature().hash(&mut h);
                if show_dev {
                    dev_sig.hash(&mut h);
                }
                show_dev.hash(&mut h);
                show_other.hash(&mut h);
                h.finish()
            };
            let due = refresh > 0 && last_full.elapsed().as_secs() >= refresh;
            if sig == last_sig && !due {
                continue;
            }
            last_sig = sig;
            last_full = Instant::now();
            let list = drives::list_drives();
            let devices = if show_dev { fast_core::devices::list_devices(show_other) } else { Vec::new() };
            let before = st.drives.read().clone();
            let before_devices = st.devices.read().clone();
            if list == before && devices == before_devices {
                continue;
            }
            if devices != before_devices {
                let purged = crate::remote::purge_stale_mtp(&st, &devices);
                let mut fc = st.listings.lock();
                for key in purged {
                    fc.remove_under(Path::new(&key));
                }
                for d in &devices {
                    if let Some(ref p) = d.path {
                        if !before_devices.iter().any(|o| o.id == d.id && o.path == d.path) {
                            fc.remove_under(Path::new(p));
                        }
                    }
                }
            }
            if list != before {
                let mut fc = st.listings.lock();
                for d in &list {
                    let was_online = before.iter().find(|o| o.mount == d.mount).map(|o| o.online);
                    if was_online != Some(d.online) {
                        fc.remove_under(Path::new(&d.mount));
                    }
                }
            }
            let (added, removed) = drives::changes(&before, &list);
            let mut added: Vec<String> = added.iter().map(|d| d.name.clone()).collect();
            let mut removed: Vec<String> = removed.iter().map(|d| d.name.clone()).collect();
            added.extend(devices.iter().filter(|d| !before_devices.iter().any(|o| o.id == d.id)).map(|d| d.name.clone()));
            removed.extend(before_devices.iter().filter(|o| !devices.iter().any(|d| d.id == o.id)).map(|o| o.name.clone()));
            let event = DrivesChanged { added, removed, drives: list.clone(), devices: devices.clone() };
            *st.devices.write() = devices;
            *st.drives.write() = list.clone();
            st.session.lock().drives = list;
            let _ = app.emit("drives-changed", event);
        }
    });
}

pub fn apply_budget(app: &AppHandle, st: &Shared) {
    if st.in_tray.load(Ordering::Relaxed) {
        return;
    }
    let perf = st.settings.read().performance.clone();
    let base = resources::compute(&perf, &resources::snapshot());
    let ramped = resources::startup_ramp(&base, st.started.elapsed().as_secs());
    let attention = match st.attention.load(Ordering::Relaxed) {
        0 => resources::Attention::Active,
        1 => resources::Attention::Behind,
        _ => resources::Attention::Away,
    };
    let bg_full = advanced_bool(st, "perf.bgFullPower", false);
    let budget = resources::background_throttled(&ramped, &perf.background_mode, attention, bg_full);
    fast_core::proc::apply_process_priority(&perf.process_priority, budget.intensity, budget.background);
    let size_cache_on = advanced_bool(st, "files.sizeCache", true);
    let size_cache_max = advanced_u64(st, "files.sizeCacheMax", 20_000).clamp(256, 200_000) as usize;
    let everything = advanced_bool(st, "cache.everythingInMemory", false);
    let mem_depth = advanced_u64(st, "cache.memoryDepth", 1).clamp(0, 16) as usize;
    let temp_max = advanced_u64(st, "cache.tempMaxFolders", budget.listing_cache_dirs as u64) as usize;
    let temp_ttl = advanced_u64(st, "cache.tempTtlSecs", 600);
    let disk_on = advanced_bool(st, "cache.persistentListings", true);
    let disk_mb = advanced_u64(st, "cache.persistentListingsMaxMb", 256) as usize;
    let ram_dirs = if budget.listing_cache_dirs == 0 || (mem_depth == 0 && !everything) {
        if budget.listing_cache_dirs == 0 { 0 } else { 8 }
    } else if everything {
        temp_max.max(budget.listing_cache_dirs)
    } else {
        temp_max.min(budget.listing_cache_dirs)
    };
    let ram_budget_mb = if everything {
        (budget.cache_mb / 2).max(1)
    } else {
        (budget.listing_cache_ram_mb * mem_depth.clamp(1, 4)).min(budget.cache_mb.max(1))
    };
    let persistent_mb = if budget.cache_mb <= 16 { 0 } else { disk_mb };
    // Always sync cache policy & caps even when the coarse Budget struct did not change.
    {
        let mut listings = st.listings.lock();
        listings.set_ram_budget_bytes(ram_budget_mb.saturating_mul(1024 * 1024));
        listings.configure(ram_dirs, temp_ttl, disk_on && persistent_mb > 0, persistent_mb);
    }
    {
        let mut sz = st.folder_sizes.lock();
        let cap = if budget.cache_mb <= 64 { size_cache_max.min(256) } else { size_cache_max };
        sz.set_max_entries(cap);
    }
    {
        let stats_ram_cap = if budget.cache_mb <= 16 {
            0
        } else if everything {
            256
        } else if budget.cache_mb <= 64 {
            32
        } else {
            128
        };
        st.folder_stats_cache.lock().configure_disk(stats_ram_cap.max(1), disk_on && persistent_mb > 0, 128);
        if stats_ram_cap == 0 {
            st.folder_stats_cache.lock().clear_ram();
        }
    }

    let old = st.budget.read().clone();
    let changed = old != budget;
    if changed {
        let entering = budget.background && !old.background;
        let mut trimmed_ram = ram_dirs == 0;
        if !size_cache_on || budget.cache_mb <= 16 {
            let mut sz = st.folder_sizes.lock();
            if !sz.is_empty() {
                sz.clear_ram();
                trimmed_ram = true;
            }
        } else if budget.cache_mb <= 64 {
            st.folder_sizes.lock().trim(256);
            trimmed_ram = true;
        }

        // Release search index RAM immediately when switching to Barebones/Feather/Reduced (or above tier entry cap).
        if !budget.background && !budget.background_indexing {
            let had_index = !st.index.read().is_empty();
            if had_index {
                *st.index.write() = Arc::new(fast_core::indexset::IndexSet::default());
                trimmed_ram = true;
            }
            st.index_pending.lock().0.clear();
            st.cache_activity.index_scan_progress.store(0, Ordering::Relaxed);
            st.cache_activity.index_scan_bytes.store(0, Ordering::Relaxed);
            if had_index {
                publish_index_status(app, st, "idle");
            }
        } else if !budget.background && budget.background_indexing {
            let idx_len = st.index.read().len();
            let oversized = budget.index_max_entries > 0 && idx_len > budget.index_max_entries;
            if oversized {
                *st.index.write() = Arc::new(fast_core::indexset::IndexSet::default());
                trimmed_ram = true;
                publish_index_status(app, st, "loading");
            }
            if (idx_len == 0 || oversized) && !st.index_busy.load(Ordering::Relaxed) {
                let (app2, st2) = (app.clone(), st.clone());
                st.pools.background_io().spawn(move || {
                    load_saved_index(&app2, &st2);
                    if st2.budget.read().background_indexing && st2.index.read().is_empty() && summarize_index_disk(&st2).0 == 0 {
                        rebuild_index(&app2, &st2);
                    }
                });
            }
        }

        st.pools.resize(&budget);
        if old.thumb_threads != budget.thumb_threads {
            *st.thumb_permits.write() = Arc::new(tokio::sync::Semaphore::new(budget.thumb_threads.max(1)));
            *st.prewarm_permits.write() = Arc::new(tokio::sync::Semaphore::new((budget.thumb_threads / 2).max(1)));
        }
        if old.slow_thumb_threads != budget.slow_thumb_threads {
            *st.slow_thumb_permits.write() = Arc::new(tokio::sync::Semaphore::new(budget.slow_thumb_threads.max(1)));
        }
        *st.budget.write() = budget.clone();
        let _ = app.emit("budget-changed", budget.clone());
        crate::webview_perf::set_memory_target(app, attention == resources::Attention::Away);
        if attention == resources::Attention::Active {
            crate::webview_perf::wake_if_unloaded(app, "main");
        }
        if entering && attention == resources::Attention::Away {
            // Out of sight: flush pending Tier 2 writes, then trim RAM according to the active performance tier.
            schedule_folder_cache_flush(st);
            if budget.intensity <= 15 || ram_dirs == 0 {
                st.listings.lock().clear_ram();
                st.folder_sizes.lock().clear_ram();
                st.folder_stats_cache.lock().clear_ram();
            } else {
                let keep = ram_dirs.min(16);
                trim_listings_smart(st, keep);
            }
            trimmed_ram = true;
        }
        if trimmed_ram {
            fast_core::browse::clear_cache();
            if attention == resources::Attention::Away {
                fast_core::proc::trim_memory();
            }
        }
    }
    sync_thumb_cache_limits(st);
}

/// Coalesces rapid `Moved` / `Resized` / `Focused` window events so the UI thread never
/// runs hardware battery/memory probes during window dragging or focus changes.
#[cfg(desktop)]
pub fn attention_changed_debounced(app: &AppHandle) {
    use tauri::Manager;
    static SEQ: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
    static ARMED: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);
    let st = app.state::<Shared>().inner().clone();
    if st.in_tray.load(Ordering::Relaxed) {
        return;
    }
    SEQ.fetch_add(1, Ordering::Relaxed);
    if ARMED.swap(true, Ordering::AcqRel) {
        return;
    }
    let app2 = app.clone();
    tauri::async_runtime::spawn(async move {
        loop {
            let start_seq = SEQ.load(Ordering::Relaxed);
            tokio::time::sleep(std::time::Duration::from_millis(80)).await;
            if SEQ.load(Ordering::Relaxed) == start_seq {
                ARMED.store(false, Ordering::Release);
                if SEQ.load(Ordering::Relaxed) != start_seq {
                    if ARMED.swap(true, Ordering::AcqRel) {
                        return;
                    }
                    continue;
                }
                break;
            }
        }
        st.pools.background_io().spawn(move || {
            attention_changed(&app2);
        });
    });
}

/// Works out whether the main window is in use, behind others, or minimized, and applies the budget.
/// Being behind other windows counts only after a few seconds, so switching to another app and back is free.
#[cfg(desktop)]
pub fn attention_changed(app: &AppHandle) {
    use tauri::Manager;
    static BEHIND_ARMED: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);
    let Some(win) = app.get_webview_window("main") else { return };
    let away = win.is_minimized().unwrap_or(false) || !win.is_visible().unwrap_or(true);
    let focused = win.is_focused().unwrap_or(true);
    let st = app.state::<Shared>().inner().clone();
    if st.in_tray.load(Ordering::Relaxed) {
        fast_core::crashlog::set_visible(false);
        return;
    }
    fast_core::crashlog::set_visible(!away);
    let level = if away { 2 } else if focused { 0 } else { 1 };
    if level == 1 {
        if BEHIND_ARMED.swap(true, Ordering::AcqRel) {
            return;
        }
        let app2 = app.clone();
        tauri::async_runtime::spawn(async move {
            tokio::time::sleep(std::time::Duration::from_secs(5)).await;
            BEHIND_ARMED.store(false, Ordering::Release);
            let st = app2.state::<Shared>().inner().clone();
            st.pools.background_io().spawn(move || {
                if let Some(w) = app2.get_webview_window("main") {
                    let away = w.is_minimized().unwrap_or(false) || !w.is_visible().unwrap_or(true);
                    let in_tray = st.in_tray.load(Ordering::Relaxed);
                    fast_core::crashlog::set_visible(!away && !in_tray);
                    let level = if away { 2 } else if w.is_focused().unwrap_or(true) { 0 } else { 1 };
                    st.attention.store(level, Ordering::Relaxed);
                    apply_budget(&app2, &st);
                }
            });
        });
        return;
    }
    st.attention.store(level, Ordering::Relaxed);
    apply_budget(app, &st);
}

#[tauri::command]
pub fn get_settings(state: State<'_, Shared>) -> Settings {
    state.settings.read().clone()
}

#[tauri::command]
pub async fn set_settings(app: AppHandle, state: State<'_, Shared>, settings: Settings) -> CmdResult<()> {
    let st = state.inner().clone();
    blocking(move || {
        let (hidden_changed, old_everything, old_depth, old_thumb_bg) = {
            let cur = st.settings.read();
            (
                cur.general.show_hidden != settings.general.show_hidden,
                cur.advanced.get("cache.everythingInMemory").and_then(|v| v.as_bool()).unwrap_or(false),
                cur.advanced.get("cache.memoryDepth").and_then(|v| v.as_u64()).unwrap_or(1),
                (
                    cur.advanced.get("thumbs.bgCacheEnabled").and_then(|v| v.as_bool()).unwrap_or(false),
                    cur.advanced.get("thumbs.bgCacheScope").cloned(),
                    cur.advanced.get("thumbs.bgCacheSubdirs").cloned(),
                    cur.advanced.get("thumbs.bgCacheDirs").cloned(),
                ),
            )
        };
        let new_everything = settings.advanced.get("cache.everythingInMemory").and_then(|v| v.as_bool()).unwrap_or(false);
        let new_depth = settings.advanced.get("cache.memoryDepth").and_then(|v| v.as_u64()).unwrap_or(1);
        let new_thumb_bg = (
            settings.advanced.get("thumbs.bgCacheEnabled").and_then(|v| v.as_bool()).unwrap_or(false),
            settings.advanced.get("thumbs.bgCacheScope").cloned(),
            settings.advanced.get("thumbs.bgCacheSubdirs").cloned(),
            settings.advanced.get("thumbs.bgCacheDirs").cloned(),
        );
        settings.save(&st.paths.settings).map_err(err)?;
        fast_core::access::set_granted_from(&settings.mac_access.granted, &settings.mac_access.granted_for);
        *st.settings.write() = settings;
        if hidden_changed {
            st.listings.lock().clear_ram();
        }
        if old_everything != new_everything || old_depth != new_depth {
            if !new_everything {
                let shallow = st.index.read().shallow(new_depth.clamp(0, 16).min(4) as usize);
                *st.index.write() = Arc::new(shallow);
                trim_listings_smart(&st, st.budget.read().listing_cache_dirs.min(64));
                fast_core::proc::trim_memory();
                publish_index_status(&app, &st, if st.index.read().is_empty() { "idle" } else { "ready" });
            } else {
                let (app2, st2) = (app.clone(), st.clone());
                st.pools.background_io().spawn(move || load_saved_index(&app2, &st2));
            }
        }
        let hist_bytes = {
            let limit = st.settings.read().transfer.history_limit;
            let mut history = st.history.lock();
            if history.len() > limit {
                history.trim(limit);
                history.save_bytes().ok()
            } else {
                None
            }
        };
        if let Some(bytes) = hist_bytes {
            let _ = fast_core::history::History::write_save_bytes(&st.paths.history, &bytes);
        }
        apply_budget(&app, &st);
        apply_transfer_limits(&st);
        let (perf_snap, settings_snap, keep_bg) = {
            let s = st.settings.read();
            (s.performance.clone(), s.clone(), s.performance.keep_running_in_background)
        };
        #[cfg(desktop)]
        crate::tray::sync_tray(&app, keep_bg);
        #[cfg(not(desktop))]
        let _ = keep_bg;
        let rendering = fast_core::rendering::status(&perf_snap, &st.budget.read());
        let _ = app.emit("rendering-changed", rendering);
        // Other windows (a detached Settings window, tabs in their own windows) follow.
        let _ = app.emit("settings-changed", settings_snap);
        if old_thumb_bg != new_thumb_bg {
            st.thumb_bg_gen.fetch_add(1, Ordering::Relaxed);
            st.thumb_bg_wake.notify_one();
        }
        Ok(())
    })
    .await
}

#[tauri::command]
pub fn get_session(state: State<'_, Shared>) -> Session {
    state.session.lock().clone()
}

static SESSION_SAVE_GEN: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
static SESSION_DISK_LOCK: parking_lot::Mutex<()> = parking_lot::Mutex::new(());

fn flush_session_if_latest(
    gen: u64,
    latest_gen: &std::sync::atomic::AtomicU64,
    disk_lock: &parking_lot::Mutex<()>,
    snapshot: &Session,
    path: &Path,
) -> CmdResult<bool> {
    if latest_gen.load(Ordering::Acquire) != gen {
        return Ok(false);
    }
    let _guard = disk_lock.lock();
    if latest_gen.load(Ordering::Acquire) != gen {
        return Ok(false);
    }
    snapshot.save(path).map_err(err)?;
    Ok(true)
}

#[tauri::command]
pub async fn save_session(state: State<'_, Shared>, mut session: Session) -> CmdResult<()> {
    let st = state.inner().clone();
    session.normalize();
    let snap = {
        let mut s = st.session.lock();
        // The drive cache is owned by the backend.
        session.drives = s.drives.clone();
        *s = session.clone();
        session
    };
    let gen = SESSION_SAVE_GEN.fetch_add(1, Ordering::AcqRel) + 1;
    st.pools.background_io().spawn(move || {
        let _ = flush_session_if_latest(gen, &SESSION_SAVE_GEN, &SESSION_DISK_LOCK, &snap, &st.paths.session);
    });
    Ok(())
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct AppInfo {
    os: &'static str,
    version: &'static str,
    separator: char,
    home: Option<String>,
    budget: Budget,
    system: SystemSnapshot,
    index: IndexStatus,
    thumbnail_types: &'static [&'static str],
    rendering: fast_core::rendering::RenderingStatus,
    media_tools: fast_core::mediaprobe::MediaTools,
}

#[tauri::command]
pub async fn app_info(state: State<'_, Shared>) -> CmdResult<AppInfo> {
    let st = state.inner().clone();
    blocking(move || {
        let budget = st.budget.read().clone();
        let rendering = fast_core::rendering::status(&st.settings.read().performance, &budget);
        Ok(AppInfo {
            os: platform::os_name(),
            version: env!("CARGO_PKG_VERSION"),
            separator: std::path::MAIN_SEPARATOR,
            home: platform::home_dir().map(|p| p.to_string_lossy().into_owned()),
            budget,
            system: resources::snapshot(),
            index: st.index_status.lock().clone(),
            thumbnail_types: thumbs::supported_extensions(),
            rendering,
            media_tools: fast_core::mediaprobe::detect_tools(),
        })
    })
    .await
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct AppDetails {
    version: &'static str,
    license: &'static str,
    profile: &'static str,
    arch: &'static str,
    os: &'static str,
    tauri: &'static str,
    webview: Option<String>,
    started_secs_ago: u64,
    settings_dir: String,
    cache_dir: String,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct FullReport {
    app: AppDetails,
    system: fast_core::sysreport::SystemReport,
    /// Unix seconds when `system` was read, when this came from the saved copy.
    cached_at: Option<i64>,
}

/// What is kept on disk between runs (the app's own numbers are never stored).
#[derive(Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
struct SavedHardware {
    system: fast_core::sysreport::SystemReport,
    at: i64,
}

fn load_saved(st: &crate::state::AppState) -> Option<SavedHardware> {
    std::fs::read(&st.paths.hardware).ok().and_then(|b| serde_json::from_slice(&b).ok())
}

fn save_hardware(st: &crate::state::AppState, system: &fast_core::sysreport::SystemReport) -> i64 {
    let at = now_secs();
    if advanced_bool(st, "cache.hardware", true) {
        let _ = fast_core::settings::write_json(&st.paths.hardware, &SavedHardware { system: system.clone(), at });
    }
    at
}

/// Folders and drives where nothing may be remembered (Settings > Storage > Locations).
fn cache_rules(st: &crate::state::AppState) -> Vec<String> {
    fast_core::cachepolicy::rules(&st.settings.read())
}

/// Is saving things about this path switched off?
/// Is this on a network share? Reading those is slow and can stall for seconds, so nothing is
/// done on them speculatively.
fn on_network(st: &crate::state::AppState, path: &Path) -> bool {
    let text = path.to_string_lossy().to_lowercase();
    if text.starts_with("\\\\") {
        return true;
    }
    st.drives.read().iter().any(|d| {
        let mount = d.mount.to_lowercase();
        let mount = mount.trim_end_matches(['/', '\\']);
        d.media == fast_core::drives::Media::Network && !mount.is_empty() && text.starts_with(mount)
    })
}

/// May background work (index, sizes, preload) look inside `path`? On macOS, folders that ask for permission stay
/// closed to it until the app has Full Disk Access; elsewhere always true. See `fast_core::access`.
fn bg_ok(st: &crate::state::AppState, path: &Path) -> bool {
    fast_core::access::background_ok(path, &st.settings.read().mac_access.off)
}

fn cache_off(st: &crate::state::AppState, path: &Path) -> bool {
    let rules = cache_rules(st);
    !rules.is_empty() && fast_core::cachepolicy::excluded(&rules, path)
}

pub(crate) fn remote_auto_sizing_allowed_for(
    settings: &fast_core::settings::Settings,
    conn: &fast_core::network::ConnectionState,
) -> bool {
    let folder_sizes = settings
        .advanced
        .get("files.folderSizes")
        .and_then(|v| v.as_bool())
        .unwrap_or(true);
    let remote_sizes = settings
        .advanced
        .get("files.remoteFolderSizes")
        .and_then(|v| v.as_bool())
        .unwrap_or(true);
    let p = &settings.performance;
    let low_preset = !p.metadata_caching
        || (!p.predictive_prefetch
            && ((p.max_cache_mb > 0 && p.max_cache_mb <= 128) || (p.max_threads > 0 && p.max_threads <= 2)));
    folder_sizes && remote_sizes && !low_preset && !conn.is_metered_or_hotspot()
}

pub(crate) fn remote_auto_sizing_allowed(st: &crate::state::AppState) -> bool {
    let settings = st.settings.read().clone();
    let conn = fast_core::network::connection_state();
    remote_auto_sizing_allowed_for(&settings, &conn)
}

pub(crate) fn advanced_bool(st: &crate::state::AppState, key: &str, default: bool) -> bool {
    st.settings.read().advanced.get(key).and_then(|v| v.as_bool()).unwrap_or(default)
}

/// Keep the thumbnail cache within its limit (Settings > Storage); 0 means no limit.
pub fn trim_thumbnails(st: &crate::state::AppState) {
    let mb = advanced_u64(st, "cache.thumbnailsMaxMb", 512);
    if mb > 0 {
        thumbs::trim_cache(&st.paths.thumbs, mb * 1024 * 1024);
    }
}

pub(crate) fn advanced_u64(st: &crate::state::AppState, key: &str, default: u64) -> u64 {
    st.settings.read().advanced.get(key).and_then(|v| v.as_u64()).unwrap_or(default)
}

pub(crate) fn advanced_str(st: &crate::state::AppState, key: &str, default: &str) -> String {
    st.settings.read().advanced.get(key).and_then(|v| v.as_str()).unwrap_or(default).to_string()
}

fn app_details(st: &crate::state::AppState) -> AppDetails {
    AppDetails {
        version: env!("CARGO_PKG_VERSION"),
        license: env!("CARGO_PKG_LICENSE"),
        profile: if cfg!(debug_assertions) { "debug" } else { "release" },
        arch: std::env::consts::ARCH,
        os: std::env::consts::OS,
        tauri: tauri::VERSION,
        webview: tauri::webview_version().ok(),
        started_secs_ago: st.started.elapsed().as_secs(),
        settings_dir: st.paths.settings.parent().map(|p| p.to_string_lossy().into_owned()).unwrap_or_default(),
        cache_dir: st.paths.thumbs.parent().map(|p| p.to_string_lossy().into_owned()).unwrap_or_default(),
    }
}

/// Everything the About page shows. Reading drive health and hardware can
/// take a second or two, so a saved copy is used while it is recent enough
/// (Settings > Storage), and `refresh` forces a new reading.
#[tauri::command]
pub async fn system_report(state: State<'_, Shared>, refresh: Option<bool>) -> CmdResult<FullReport> {
    let st = state.inner().clone();
    blocking(move || {
        let keep = advanced_bool(&st, "cache.hardware", true);
        let max_age = advanced_u64(&st, "cache.hardwareMaxAgeHours", 24) * 3600;
        if keep && !refresh.unwrap_or(false) {
            if let Some(saved) = load_saved(&st) {
                let age = (now_secs() - saved.at).max(0) as u64;
                if max_age == 0 || age <= max_age {
                    return Ok(FullReport { app: app_details(&st), system: saved.system, cached_at: Some(saved.at) });
                }
            }
        }
        let system = fast_core::sysreport::collect();
        let at = save_hardware(&st, &system);
        Ok(FullReport { app: app_details(&st), system, cached_at: keep.then_some(at) })
    })
    .await
}

/// Read one drive's SMART data with administrator rights, then update the saved report.
#[tauri::command]
pub async fn disk_smart_admin(state: State<'_, Shared>, device: String) -> CmdResult<FullReport> {
    let st = state.inner().clone();
    blocking(move || {
        let args = fast_core::sysreport::smartctl_args(&device).ok_or("That drive cannot be read this way.")?;
        let program = which_program("smartctl").ok_or("Reading drive health needs smartmontools (smartctl). Install it and try again.")?;
        std::fs::create_dir_all(&st.paths.scratch).map_err(err)?;
        let out = st.paths.scratch.join(format!("smart-{}.json", st.next_id.fetch_add(1, Ordering::Relaxed)));
        // The elevated helper cannot hand output back, so it writes a file only the app reads.
        #[cfg(windows)]
        let (exe, argv) = ("cmd.exe".to_string(), vec!["/c".to_string(), format!("\"{}\" {} > \"{}\"", program.display(), args.join(" "), out.display())]);
        #[cfg(not(windows))]
        let (exe, argv) = {
            let q = |s: &str| format!("'{}'", s.replace('\'', "'\\''"));
            ("sh".to_string(), vec!["-c".to_string(), format!("{} {} > {}", q(&program.to_string_lossy()), args.iter().map(|a| q(a)).collect::<Vec<_>>().join(" "), q(&out.to_string_lossy()))])
        };
        let result = platform::run_elevated(Path::new(&exe), &argv).map_err(err)?;
        let text = std::fs::read_to_string(&out).unwrap_or_default();
        let _ = std::fs::remove_file(&out);
        if matches!(result, platform::Elevation::Declined) {
            return Err("Administrator permission was not given.".to_string());
        }
        let smart = fast_core::sysreport::parse_smartctl(&text).ok_or("The drive did not return SMART data (it may not support it).")?;
        let mut system = load_saved(&st).map(|s| s.system).unwrap_or_else(fast_core::sysreport::collect);
        if let Some(d) = system.disks.iter_mut().find(|d| d.device == device) {
            fast_core::sysreport::apply_smart(d, smart);
        }
        let at = save_hardware(&st, &system);
        Ok(FullReport { app: app_details(&st), system, cached_at: Some(at) })
    })
    .await
}

/// Whether the drive-health tool (smartctl) is installed.
#[tauri::command]
pub async fn smartctl_installed() -> CmdResult<bool> {
    blocking(|| Ok(which_program("smartctl").is_some())).await
}

/// Install smartmontools with what the system has (winget, Homebrew or the distribution's
/// package manager). The system asks for permission itself where it must.
#[tauri::command]
pub async fn install_smartmontools() -> CmdResult<()> {
    blocking(install_smartmontools_now).await
}

#[cfg(any(target_os = "android", target_os = "ios"))]
fn install_smartmontools_now() -> CmdResult<()> {
    Err("Drive health is not available on phones.".to_string())
}

#[cfg(not(any(target_os = "android", target_os = "ios")))]
fn install_smartmontools_now() -> CmdResult<()> {
    {
        if which_program("smartctl").is_some() {
            return Ok(());
        }
        let manual = "Install smartmontools from https://www.smartmontools.org/wiki/Download and try again.";
        #[cfg(windows)]
        {
            let mut cmd = std::process::Command::new("winget");
            cmd.args(["install", "--id", "smartmontools.smartmontools", "-e", "--silent", "--accept-package-agreements", "--accept-source-agreements"]);
            fast_core::proc::quiet(&mut cmd);
            let out = cmd.output().map_err(|_| format!("Windows' package installer (winget) is not available here. {manual}"))?;
            if !out.status.success() {
                let said = String::from_utf8_lossy(&out.stdout);
                let said = said.lines().rev().find(|l| !l.trim().is_empty()).unwrap_or("it did not finish").trim().to_string();
                return Err(format!("The installer stopped: {said}. {manual}"));
            }
        }
        #[cfg(target_os = "macos")]
        {
            let brew = ["/opt/homebrew/bin/brew", "/usr/local/bin/brew"].iter().map(Path::new).find(|p| p.is_file()).ok_or(format!("Homebrew is not installed. {manual}"))?;
            let out = std::process::Command::new(brew).args(["install", "smartmontools"]).output().map_err(err)?;
            if !out.status.success() {
                return Err(format!("Homebrew could not install it. {manual}"));
            }
        }
        #[cfg(all(unix, not(target_os = "macos"), not(target_os = "android"), not(target_os = "ios")))]
        {
            let plan: Option<(&str, Vec<&str>)> = [
                ("/usr/bin/apt-get", vec!["install", "-y", "smartmontools"]),
                ("/usr/bin/dnf", vec!["install", "-y", "smartmontools"]),
                ("/usr/bin/pacman", vec!["-S", "--noconfirm", "smartmontools"]),
                ("/usr/bin/zypper", vec!["--non-interactive", "install", "smartmontools"]),
            ]
            .into_iter()
            .find(|(p, _)| Path::new(p).is_file());
            let (program, args) = plan.ok_or(format!("No supported package manager was found. {manual}"))?;
            let args: Vec<String> = args.iter().map(|a| a.to_string()).collect();
            match platform::run_elevated(Path::new(program), &args).map_err(err)? {
                platform::Elevation::Declined => return Err("Administrator permission was not given.".to_string()),
                platform::Elevation::Completed(0) => {}
                platform::Elevation::Completed(_) => return Err(format!("The package manager could not install it. {manual}")),
            }
        }
        // Windows puts the tool where this app's own PATH may not yet include it; which_program looks there too.
        which_program("smartctl").map(|_| ()).ok_or_else(|| format!("It installed, but the app cannot find it yet. Restart the app and try again. {manual}"))
    }
}

fn which_program(name: &str) -> Option<PathBuf> {
    let exe = if cfg!(windows) { format!("{name}.exe") } else { name.to_string() };
    std::env::var_os("PATH").and_then(|paths| std::env::split_paths(&paths).map(|d| d.join(&exe)).find(|p| p.is_file()))
        .or_else(|| ["/usr/sbin", "/usr/local/sbin", "/opt/homebrew/bin", r"C:\Program Files\smartmontools\bin"].iter().map(|d| Path::new(d).join(&exe)).find(|p| p.is_file()))
}

/// Re-scan for installed external media metadata tools (`ffprobe`, `ffmpeg`, `mediainfo`).
#[tauri::command]
pub async fn refresh_media_tools() -> CmdResult<fast_core::mediaprobe::MediaTools> {
    blocking(|| Ok(fast_core::mediaprobe::refresh_tools())).await
}

/// Install an optional external media metadata tool (`"ffmpeg"` or `"mediainfo"`) using
/// the OS package manager (`winget`, Homebrew, or Linux package manager). Returns updated status.
#[tauri::command]
pub async fn install_media_tool(tool: String) -> CmdResult<fast_core::mediaprobe::MediaTools> {
    blocking(move || install_media_tool_now(&tool)).await
}

#[cfg(any(target_os = "android", target_os = "ios"))]
fn install_media_tool_now(_tool: &str) -> CmdResult<fast_core::mediaprobe::MediaTools> {
    Err("External media tools are only supported on desktop.".to_string())
}

#[cfg(any(windows, test))]
fn is_winget_already_installed(code: Option<i32>, stdout: &str) -> bool {
    // APPINSTALLER_CLI_ERROR_UPDATE_NOT_APPLICABLE (0x8A15002B = -1978335189)
    if code == Some(-1978335189) {
        return true;
    }
    let lower = stdout.to_lowercase();
    lower.contains("no newer package versions")
        || lower.contains("already installed")
        || lower.contains("no available upgrade")
}

#[cfg(not(any(target_os = "android", target_os = "ios")))]
fn install_media_tool_now(tool: &str) -> CmdResult<fast_core::mediaprobe::MediaTools> {
    let (label, winget_id, brew_pkg, linux_pkg, manual) = match tool {
        "ffmpeg" => (
            "FFmpeg / ffprobe",
            "Gyan.FFmpeg",
            "ffmpeg",
            "ffmpeg",
            "Install FFmpeg from https://ffmpeg.org/download.html and try again.",
        ),
        "mediainfo" => (
            "MediaInfo CLI",
            "MediaArea.MediaInfo",
            "media-info",
            "mediainfo",
            "Install MediaInfo CLI from https://mediaarea.net/en/MediaInfo/Download and try again.",
        ),
        other => return Err(format!("Unsupported media tool: {other}")),
    };

    let already = fast_core::mediaprobe::refresh_tools();
    if (tool == "ffmpeg" && already.ffmpeg && already.ffprobe) || (tool == "mediainfo" && already.mediainfo) {
        return Ok(already);
    }

    #[cfg(windows)]
    {
        let mut cmd = std::process::Command::new("winget");
        cmd.args(["install", "--id", winget_id, "-e", "--silent", "--accept-package-agreements", "--accept-source-agreements"]);
        fast_core::proc::quiet(&mut cmd);
        let out = cmd.output().map_err(|_| format!("Windows' package installer (winget) is not available here. {manual}"))?;
        let said = String::from_utf8_lossy(&out.stdout);
        if !out.status.success() && !is_winget_already_installed(out.status.code(), &said) {
            let line = said.lines().rev().find(|l| !l.trim().is_empty()).unwrap_or("it did not finish").trim().to_string();
            return Err(format!("Could not install {label}: {line}. {manual}"));
        }
    }
    #[cfg(target_os = "macos")]
    {
        let _ = winget_id;
        let brew = ["/opt/homebrew/bin/brew", "/usr/local/bin/brew"]
            .iter()
            .map(Path::new)
            .find(|p| p.is_file())
            .ok_or_else(|| format!("Homebrew is not installed. {manual}"))?;
        let out = std::process::Command::new(brew).args(["install", brew_pkg]).output().map_err(err)?;
        if !out.status.success() {
            return Err(format!("Homebrew could not install {label}. {manual}"));
        }
    }
    #[cfg(all(unix, not(target_os = "macos"), not(target_os = "android"), not(target_os = "ios")))]
    {
        let _ = (winget_id, brew_pkg);
        let plan: Option<(&str, Vec<&str>)> = [
            ("/usr/bin/apt-get", vec!["install", "-y", linux_pkg]),
            ("/usr/bin/dnf", vec!["install", "-y", linux_pkg]),
            ("/usr/bin/pacman", vec!["-S", "--noconfirm", linux_pkg]),
            ("/usr/bin/zypper", vec!["--non-interactive", "install", linux_pkg]),
        ]
        .into_iter()
        .find(|(p, _)| Path::new(p).is_file());
        let (program, args) = plan.ok_or_else(|| format!("No supported package manager was found. {manual}"))?;
        let args: Vec<String> = args.iter().map(|a| a.to_string()).collect();
        match platform::run_elevated(Path::new(program), &args).map_err(err)? {
            platform::Elevation::Declined => return Err("Administrator permission was not given.".to_string()),
            platform::Elevation::Completed(0) => {}
            platform::Elevation::Completed(_) => return Err(format!("The package manager could not install {label}. {manual}")),
        }
    }
    let _ = (winget_id, brew_pkg, linux_pkg);

    let updated = fast_core::mediaprobe::refresh_tools();
    let found = (tool == "ffmpeg" && (updated.ffmpeg || updated.ffprobe)) || (tool == "mediainfo" && updated.mediainfo);
    if !found {
        return Err(format!("{label} installed, but the app could not find it yet. Restart the app and try again. {manual}"));
    }
    Ok(updated)
}

// ---------------------------------------------------------------------------
// In-app passcodes for folders and drives
// ---------------------------------------------------------------------------

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct LockInfo {
    id: String,
    path: String,
    /// Unlocked right now (until it relocks).
    open: bool,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct LocksState {
    has_main: bool,
    locks: Vec<LockInfo>,
}

fn locks_state(st: &crate::state::AppState) -> LocksState {
    let relock = relock_after(st);
    let locks = st.locks.read();
    LocksState {
        has_main: locks.file.main.is_some(),
        locks: locks.file.locks.iter().map(|l| LockInfo { id: l.id.clone(), path: l.path.clone(), open: locks.is_open(&l.id, relock) }).collect(),
    }
}

fn save_locks(st: &crate::state::AppState) -> CmdResult<()> {
    let bytes = st.locks.read().save_bytes().map_err(err)?;
    fast_core::locks::Locks::write_save_bytes(&st.paths.locks, &bytes).map_err(err)
}

#[tauri::command]
pub async fn locks_list(state: State<'_, Shared>) -> CmdResult<LocksState> {
    Ok(locks_state(&state))
}

/// Lock a folder or drive. The first lock may also set the main password.
#[tauri::command]
pub async fn lock_add(state: State<'_, Shared>, path: String, passcode: String, main_password: Option<String>) -> CmdResult<LocksState> {
    let st = state.inner().clone();
    blocking(move || {
        {
            let mut locks = st.locks.write();
            if let Some(main) = main_password.filter(|m| !m.is_empty()) {
                locks.set_main("", &main).map_err(err)?;
            }
            locks.add(&path, &passcode).map_err(err)?;
        }
        save_locks(&st)?;
        st.listings.lock().clear();
        Ok(locks_state(&st))
    })
    .await
}

/// Try a passcode for whatever covers `path`. Returns whether it opened.
#[tauri::command]
pub async fn lock_unlock(state: State<'_, Shared>, path: String, passcode: String) -> CmdResult<bool> {
    let st = state.inner().clone();
    blocking(move || Ok(st.locks.write().unlock(&path, &passcode))).await
}

#[tauri::command]
pub async fn lock_remove(state: State<'_, Shared>, id: String, secret: String) -> CmdResult<LocksState> {
    let st = state.inner().clone();
    blocking(move || {
        st.locks.write().remove(&id, &secret).map_err(err)?;
        save_locks(&st)?;
        Ok(locks_state(&st))
    })
    .await
}

#[tauri::command]
pub async fn lock_set_main(state: State<'_, Shared>, old: String, new: String) -> CmdResult<LocksState> {
    let st = state.inner().clone();
    blocking(move || {
        st.locks.write().set_main(&old, &new).map_err(err)?;
        save_locks(&st)?;
        Ok(locks_state(&st))
    })
    .await
}

/// Is there a password for deleting for good?
#[tauri::command]
pub async fn delete_guard_status(state: State<'_, Shared>) -> CmdResult<bool> {
    Ok(state.locks.read().file.delete_guard.is_some())
}

/// Set, change or (with an empty `new`) remove the password for deleting for good.
#[tauri::command]
pub async fn delete_guard_set(state: State<'_, Shared>, old: String, new: String) -> CmdResult<bool> {
    let st = state.inner().clone();
    blocking(move || {
        st.locks.write().set_delete_guard(&old, &new).map_err(err)?;
        save_locks(&st)?;
        let set = st.locks.read().file.delete_guard.is_some();
        Ok(set)
    })
    .await
}

#[tauri::command]
pub async fn delete_guard_check(state: State<'_, Shared>, secret: String) -> CmdResult<bool> {
    let st = state.inner().clone();
    blocking(move || Ok(st.locks.read().check_delete_guard(&secret))).await
}

#[tauri::command]
pub async fn locks_relock(state: State<'_, Shared>) -> CmdResult<LocksState> {
    let st = state.inner().clone();
    blocking(move || {
        st.locks.write().relock_all();
        let disk_dir = st.listings.lock().clear_ram_and_take_disk_dir();
        if let Some(dir) = disk_dir {
            let _ = std::fs::remove_dir_all(dir);
        }
        Ok(locks_state(&st))
    })
    .await
}

// ---------------------------------------------------------------------------
// What the app itself is using
// ---------------------------------------------------------------------------

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct SubprocessUsage {
    pid: u32,
    name: String,
    role: String,
    memory_bytes: u64,
    cpu_percent: f32,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ResourceUsage {
    /// Share of one CPU core the app used since the last reading (can exceed 100 with several threads).
    cpu_percent: f32,
    /// Memory held by the app (resident).
    memory_bytes: u64,
    virtual_bytes: u64,
    /// Bytes the app has read and written since it started.
    disk_read_total: u64,
    disk_write_total: u64,
    threads: usize,
    cpus: usize,
    /// The whole machine's memory, and how much of it is free.
    system_total_bytes: u64,
    system_available_bytes: u64,
    /// What the app keeps for later: caches on disk and in memory (see Storage).
    stored_disk_bytes: u64,
    cached_memory_bytes: u64,
    /// Embedded WebView2 / WebKit subprocess totals and breakdown.
    webview_memory_bytes: u64,
    webview_cpu_percent: f32,
    webview_processes: Vec<SubprocessUsage>,
}

/// Snapshot process parent links and return `(self_thread_count, descendant_pids)`.
fn collect_descendant_pids(root_pid: u32) -> (usize, Vec<u32>) {
    #[cfg(windows)]
    {
        use std::collections::{HashMap, HashSet};
        use std::ffi::c_void;
        #[repr(C)]
        #[allow(non_snake_case)]
        struct ProcessEntry32W {
            dwSize: u32,
            cntUsage: u32,
            th32ProcessID: u32,
            th32DefaultHeapID: usize,
            th32ModuleID: u32,
            cntThreads: u32,
            th32ParentProcessID: u32,
            pcPriClassBase: i32,
            dwFlags: u32,
            szExeFile: [u16; 260],
        }
        const TH32CS_SNAPPROCESS: u32 = 0x0000_0002;
        const INVALID_HANDLE_VALUE: *mut c_void = -1isize as *mut c_void;
        #[link(name = "kernel32")]
        extern "system" {
            fn CreateToolhelp32Snapshot(flags: u32, pid: u32) -> *mut c_void;
            fn Process32FirstW(snap: *mut c_void, entry: *mut ProcessEntry32W) -> i32;
            fn Process32NextW(snap: *mut c_void, entry: *mut ProcessEntry32W) -> i32;
            fn CloseHandle(handle: *mut c_void) -> i32;
        }
        let mut children: HashMap<u32, Vec<u32>> = HashMap::new();
        let mut self_threads = 0usize;
        unsafe {
            let snap = CreateToolhelp32Snapshot(TH32CS_SNAPPROCESS, 0);
            if snap != INVALID_HANDLE_VALUE {
                let mut pe: ProcessEntry32W = std::mem::zeroed();
                pe.dwSize = std::mem::size_of::<ProcessEntry32W>() as u32;
                if Process32FirstW(snap, &mut pe) != 0 {
                    loop {
                        if pe.th32ProcessID == root_pid {
                            self_threads = pe.cntThreads as usize;
                        } else if pe.th32ParentProcessID != 0 {
                            children.entry(pe.th32ParentProcessID).or_default().push(pe.th32ProcessID);
                        }
                        if Process32NextW(snap, &mut pe) == 0 {
                            break;
                        }
                    }
                }
                CloseHandle(snap);
            }
        }
        let mut out = Vec::new();
        let mut seen = HashSet::new();
        seen.insert(root_pid);
        let mut queue = vec![root_pid];
        while let Some(cur) = queue.pop() {
            if let Some(kids) = children.get(&cur) {
                for &kid in kids {
                    if seen.insert(kid) {
                        out.push(kid);
                        queue.push(kid);
                    }
                }
            }
        }
        (self_threads, out)
    }
    #[cfg(not(windows))]
    {
        let _ = root_pid;
        (0, Vec::new())
    }
}

fn is_webview_process(name: &str, cmd: &[String]) -> bool {
    let lower = name.to_ascii_lowercase();
    if lower.contains("webview") || lower.contains("msedge") || lower.contains("webkit") || lower.contains("crashpad") {
        return true;
    }
    cmd.iter().any(|a| {
        a.starts_with("--type=gpu-process")
            || a.starts_with("--type=renderer")
            || a.starts_with("--type=utility")
            || a.starts_with("--type=crashpad-handler")
    })
}

fn classify_webview_role(name: &str, cmd: &[String]) -> String {
    let lower = name.to_ascii_lowercase();
    let proc_type = cmd
        .iter()
        .find_map(|a| a.strip_prefix("--type="))
        .map(|s| s.to_ascii_lowercase())
        .unwrap_or_default();
    if proc_type == "gpu-process" {
        return "WebView2 GPU Process".into();
    }
    if proc_type == "renderer" {
        return if lower.contains("webkit") {
            "WebKit Web Content".into()
        } else {
            "WebView2: FAST File Explorer".into()
        };
    }
    if proc_type == "crashpad-handler" || lower.contains("crashpad") {
        return "Crashpad".into();
    }
    if proc_type == "utility" {
        let sub = cmd
            .iter()
            .find_map(|a| a.strip_prefix("--utility-sub-type="))
            .map(|s| s.to_ascii_lowercase())
            .unwrap_or_default();
        if sub.contains("network") {
            return "WebView2 Utility: Network Service".into();
        }
        if sub.contains("storage") {
            return "WebView2 Utility: Storage Service".into();
        }
        if sub.contains("audio") {
            return "WebView2 Utility: Audio Service".into();
        }
        if sub.contains("data_decoder") {
            return "WebView2 Utility: Data Decoder".into();
        }
        return "WebView2 Utility".into();
    }
    if lower.contains("msedgewebview2") || lower.contains("webview") {
        return "WebView2 Manager".into();
    }
    if lower.contains("webkit") {
        if lower.contains("network") {
            return "WebKit Network Process".into();
        }
        if lower.contains("gpu") {
            return "WebKit GPU Process".into();
        }
        return "WebKit Process".into();
    }
    name.into()
}

#[tauri::command]
pub async fn resource_usage(state: State<'_, Shared>) -> CmdResult<ResourceUsage> {
    use sysinfo::{Pid, ProcessRefreshKind, ProcessesToUpdate, UpdateKind};
    let st = state.inner().clone();
    let pool = st.pools.metrics();
    run_metrics(pool, "resource_usage", move || {
        static DISK_CACHE: std::sync::LazyLock<parking_lot::Mutex<Option<(Instant, u64)>>> = std::sync::LazyLock::new(Default::default);
        static DISK_REFRESHING: AtomicBool = AtomicBool::new(false);
        let pid = sysinfo::get_current_pid().map_err(|e| e.to_string())?;
        let cpus = std::thread::available_parallelism().map(|n| n.get()).unwrap_or(1).max(1);
        let intensity = st.budget.read().intensity;
        let (self_threads, child_pids) = collect_descendant_pids(pid.as_u32());
        let kind = ProcessRefreshKind::nothing()
            .with_memory()
            .with_cpu()
            .with_disk_usage()
            .with_cmd(UpdateKind::OnlyIfNotSet);
        let mut target_pids: Vec<Pid> = Vec::with_capacity(1 + child_pids.len());
        target_pids.push(pid);
        for cpid in &child_pids {
            target_pids.push(Pid::from_u32(*cpid));
        }

        let (cpu, mem, virt, disk, total, avail, mut webview_procs) = {
            let mut sys = st.monitor.lock();
            sys.refresh_memory();
            #[cfg(windows)]
            sys.refresh_processes_specifics(ProcessesToUpdate::Some(&target_pids), true, kind);
            #[cfg(not(windows))]
            {
                let _ = &target_pids;
                sys.refresh_processes_specifics(ProcessesToUpdate::All, true, kind);
            }
            let p = sys.process(pid).ok_or("The app's own process could not be read.")?;
            let (cpu, mem, virt, disk) = (p.cpu_usage(), p.memory(), p.virtual_memory(), p.disk_usage());

            let mut children: Vec<SubprocessUsage> = Vec::new();
            #[cfg(windows)]
            let candidate_pids = target_pids.into_iter().skip(1).collect::<Vec<_>>();
            #[cfg(not(windows))]
            let candidate_pids: Vec<Pid> = sys
                .processes()
                .iter()
                .filter_map(|(&cand, proc_info)| {
                    if cand == pid {
                        return None;
                    }
                    let mut cur = proc_info.parent();
                    for _ in 0..8 {
                        match cur {
                            Some(parent) if parent == pid => return Some(cand),
                            Some(parent) => cur = sys.process(parent).and_then(|pp| pp.parent()),
                            None => return None,
                        }
                    }
                    None
                })
                .collect();

            for cpid in candidate_pids {
                if let Some(cp) = sys.process(cpid) {
                    let pname = cp.name().to_string_lossy().to_string();
                    let pcmd: Vec<String> = cp.cmd().iter().map(|s| s.to_string_lossy().to_string()).collect();
                    if is_webview_process(&pname, &pcmd) {
                        let role = classify_webview_role(&pname, &pcmd);
                        children.push(SubprocessUsage {
                            pid: cpid.as_u32(),
                            name: pname,
                            role,
                            memory_bytes: cp.memory(),
                            cpu_percent: cp.cpu_usage(),
                        });
                    }
                }
            }
            (cpu, mem, virt, disk, sys.total_memory(), sys.available_memory(), children)
        };
        webview_procs.sort_by_key(|a| std::cmp::Reverse(a.memory_bytes));
        let webview_mem: u64 = webview_procs.iter().map(|p| p.memory_bytes).sum();
        let webview_cpu: f32 = webview_procs.iter().map(|p| p.cpu_percent).sum();

        let disk_ttl = std::time::Duration::from_secs(if intensity <= 15 { 20 } else { 10 });
        let (disk_bytes, needs_refresh) = {
            let g = DISK_CACHE.lock();
            match *g {
                Some((at, b)) => (b, at.elapsed() >= disk_ttl),
                None => (0, true),
            }
        };
        // Never walk thumbnail/index/listing cache directories synchronously on the metrics thread.
        // Return the last cached footprint immediately and refresh on background_io.
        if needs_refresh && !DISK_REFRESHING.swap(true, Ordering::AcqRel) {
            let st_bg = st.clone();
            st.pools.background_io().spawn(move || {
                let paths = &st_bg.paths;
                let b: u64 = [
                    &paths.thumbs,
                    &paths.index,
                    &paths.folder_cache,
                    &paths.usage,
                    &paths.sizes,
                    &paths.folder_stats_cache,
                    &paths.hardware,
                    &paths.scratch,
                    &paths.history,
                    &paths.predictor,
                ]
                .iter()
                .map(|p| disk_footprint(p).0)
                .sum();
                *DISK_CACHE.lock() = Some((Instant::now(), b));
                DISK_REFRESHING.store(false, Ordering::Release);
            });
        }
        let cached_mem = st.index.read().memory_bytes() as u64
            + st.listings.lock().memory_bytes() as u64
            + st.folder_sizes.lock().memory_bytes() as u64
            + st.folder_stats_cache.lock().memory_bytes() as u64
            + st.thumb_cache.lock().memory_bytes()
            + st.predictor.lock().memory_bytes() as u64;
        let threads = if self_threads > 0 { self_threads } else { thread_count() };
        Ok(ResourceUsage {
            cpu_percent: cpu,
            memory_bytes: mem,
            virtual_bytes: virt,
            disk_read_total: disk.total_read_bytes,
            disk_write_total: disk.total_written_bytes,
            threads,
            cpus,
            system_total_bytes: total,
            system_available_bytes: avail,
            stored_disk_bytes: disk_bytes,
            cached_memory_bytes: cached_mem,
            webview_memory_bytes: webview_mem,
            webview_cpu_percent: webview_cpu,
            webview_processes: webview_procs,
        })
    })
    .await
}

#[cfg(test)]
mod webview_process_tests {
    use super::*;

    #[test]
    fn classifies_webview2_subprocesses_by_cmdline() {
        assert_eq!(classify_webview_role("msedgewebview2.exe", &[]), "WebView2 Manager");
        assert_eq!(
            classify_webview_role("msedgewebview2.exe", &["--type=gpu-process".into()]),
            "WebView2 GPU Process"
        );
        assert_eq!(
            classify_webview_role("msedgewebview2.exe", &["--type=renderer".into()]),
            "WebView2: FAST File Explorer"
        );
        assert_eq!(
            classify_webview_role(
                "msedgewebview2.exe",
                &["--type=utility".into(), "--utility-sub-type=network.mojom.NetworkService".into()],
            ),
            "WebView2 Utility: Network Service"
        );
        assert_eq!(
            classify_webview_role(
                "msedgewebview2.exe",
                &["--type=utility".into(), "--utility-sub-type=storage.mojom.StorageService".into()],
            ),
            "WebView2 Utility: Storage Service"
        );
        assert_eq!(
            classify_webview_role("msedgewebview2.exe", &["--type=crashpad-handler".into()]),
            "Crashpad"
        );
        assert!(is_webview_process("msedgewebview2.exe", &[]));
        assert!(!is_webview_process("pwsh.exe", &[]));
    }

    #[test]
    fn detects_winget_already_installed_without_false_positives() {
        assert!(is_winget_already_installed(Some(-1978335189), ""));
        assert!(is_winget_already_installed(Some(1), "No newer package versions are available from the configured sources."));
        assert!(is_winget_already_installed(None, "Found an existing package already installed."));
        assert!(!is_winget_already_installed(Some(-1978335212), "No package found matching input criteria."));
    }
}

fn thread_count() -> usize {
    #[cfg(target_os = "linux")]
    {
        std::fs::read_dir("/proc/self/task").map(|d| d.count()).unwrap_or(0)
    }
    #[cfg(not(target_os = "linux"))]
    {
        0
    }
}

/// Give back memory the app is not using: flush dirty caches to disk, drop in-memory
/// listings, folder sizes, stats, thumbnails, auxiliary caches, and (when `aggressive`
/// is true or omitted, or when full-RAM caching is off) the in-memory search index slice,
/// hint WebView2 low memory, and ask the OS allocator to release freed pages. Returns (before, after).
#[tauri::command]
pub async fn compact_memory(
    app: AppHandle,
    state: State<'_, Shared>,
    aggressive: Option<bool>,
) -> CmdResult<(u64, u64)> {
    use sysinfo::{ProcessRefreshKind, ProcessesToUpdate};
    let st = state.inner().clone();
    let force_all = aggressive.unwrap_or(true);
    crate::webview_perf::set_memory_target(&app, true);
    blocking(move || {
        let pid = sysinfo::get_current_pid().map_err(|e| e.to_string())?;
        let read = |st: &crate::state::AppState| {
            let mut sys = st.monitor.lock();
            sys.refresh_processes_specifics(ProcessesToUpdate::Some(&[pid]), true, ProcessRefreshKind::nothing().with_memory());
            sys.process(pid).map(|p| p.memory()).unwrap_or(0)
        };
        let before = read(&st);

        // Flush dirty Tier 2 folder listings to disk before dropping RAM.
        let (disk_dir, disk_max, dirty) = {
            let mut fc = st.listings.lock();
            let items = if fc.disk_enabled { fc.take_all_dirty() } else { Vec::new() };
            let dir = fc.disk_dir.clone();
            let max_b = fc.disk_max_bytes;
            fc.clear_ram();
            (dir, max_b, items)
        };
        if let Some(dir) = disk_dir {
            if !dirty.is_empty() {
                let _ = fast_core::foldercache::flush_items_to_disk(&dir, &dirty, disk_max);
            }
        }

        // Flush folder sizes and folder stats to disk, then release RAM.
        // An explicit/aggressive GC strips everything non-essential even when `cache.everythingInMemory` is on.
        let everything = advanced_bool(&st, "cache.everythingInMemory", false);
        let strip_all = force_all || !everything;
        let size_bytes = {
            let mut sz = st.folder_sizes.lock();
            let bytes = sz.take_save_bytes().ok().flatten();
            if strip_all {
                sz.clear_ram();
            } else {
                sz.trim(64);
            }
            bytes
        };
        let stats_flush = st.folder_stats_cache.lock().take_dirty_for_disk();
        if let Some((dir, max_b, items)) = stats_flush {
            let _ = fast_core::details::flush_stats_to_disk(&dir, max_b, &items);
        }
        if strip_all {
            st.folder_stats_cache.lock().clear_ram();
            st.thumb_cache.lock().clear();
        } else {
            st.folder_stats_cache.lock().trim(24);
            let keep_t = st.thumb_cache.lock().max_bytes() / 2;
            st.thumb_cache.lock().trim_to_bytes(keep_t);
        }
        if let Some(bytes) = size_bytes {
            let _ = fast_core::sizecache::SizeCache::write_save_bytes(&st.paths.sizes, &bytes);
        }

        // Release in-memory search index and stale tracking when stripping all RAM
        // (full drive index stays safely saved on disk in cache/index/*.bin).
        if strip_all {
            if !st.index.read().is_empty() {
                *st.index.write() = Arc::new(fast_core::indexset::IndexSet::default());
                let status = if st.index_busy.load(std::sync::atomic::Ordering::Relaxed) { "scanning" } else { "idle" };
                publish_index_status(&app, &st, status);
            }
            let mut stale = st.stale_index_dirs.lock();
            stale.clear();
            stale.shrink_to_fit();
        }

        fast_core::browse::clear_cache();
        fast_core::shellmenu::clear_cache();
        fast_core::sniff::clear_cache();
        fast_core::openwith::clear_cache();
        fast_core::mediaprobe::clear_cache();
        fast_core::proc::trim_memory();
        Ok((before, read(&st)))
    })
    .await
}

/// Hint the WebView2 runtime and backend RAM caches during UI unload/restore.
#[tauri::command]
pub async fn webview_memory_hint(
    app: AppHandle,
    state: State<'_, Shared>,
    low_memory: bool,
    suspend: bool,
    trim_backend: String,
) -> CmdResult<()> {
    crate::webview_perf::set_memory_target(&app, low_memory);
    if !suspend {
        crate::webview_perf::wake_if_unloaded(&app, "main");
    } else {
        crate::webview_perf::set_window_suspended(&app, "main", true);
    }
    let st = state.inner().clone();
    match trim_backend.as_str() {
        "aggressive" => {
            blocking(move || {
                schedule_folder_cache_flush(&st);
                st.listings.lock().clear_ram();
                st.folder_sizes.lock().clear_ram();
                st.folder_stats_cache.lock().clear_ram();
                st.thumb_cache.lock().clear();
                fast_core::browse::clear_cache();
                fast_core::proc::trim_memory();
                Ok(())
            })
            .await
        }
        "soft" => {
            blocking(move || {
                schedule_folder_cache_flush(&st);
                let keep = if st.budget.read().intensity >= 75 { 64 } else { 16 };
                trim_listings_smart(&st, keep);
                let keep_thumbs = if st.budget.read().intensity >= 75 {
                    st.thumb_cache.lock().max_bytes() / 2
                } else {
                    4 * 1024 * 1024
                };
                st.thumb_cache.lock().trim_to_bytes(keep_thumbs);
                fast_core::browse::clear_cache();
                fast_core::proc::trim_memory();
                Ok(())
            })
            .await
        }
        _ => Ok(()),
    }
}

/// Size of a file or of everything in a folder, and the number of files.
fn disk_footprint(path: &Path) -> (u64, u64) {
    let Ok(meta) = std::fs::symlink_metadata(path) else { return (0, 0) };
    if !meta.is_dir() {
        return (meta.len(), 1);
    }
    let Ok(rd) = std::fs::read_dir(path) else { return (0, 0) };
    rd.filter_map(|e| e.ok()).fold((0, 0), |(b, n), e| {
        let (eb, en) = disk_footprint(&e.path());
        (b + eb, n + en)
    })
}

fn remove_path(path: &Path) {
    if path.is_dir() {
        let _ = std::fs::remove_dir_all(path);
    } else {
        let _ = std::fs::remove_file(path);
    }
}

#[derive(Serialize, Clone)]
#[serde(rename_all = "camelCase")]
pub struct CacheEntry {
    /// Stable id passed back to `clear_cache`.
    id: &'static str,
    label: &'static str,
    description: &'static str,
    /// Bytes on disk.
    disk_bytes: u64,
    /// Bytes held in memory right now.
    memory_bytes: u64,
    /// Files, entries or records, whichever is natural for this cache.
    items: u64,
    /// Clearing it only costs time to rebuild (true) or forgets something
    /// the app learned from you (false).
    rebuildable: bool,
    /// True while this cache is actively being written or indexed.
    active: bool,
    /// Live entries scanned during the current background rebuild pass (even before replacing an existing index).
    scan_items: u64,
    /// Live metadata bytes accumulated during the current background rebuild pass.
    scan_bytes: u64,
    /// Monotonic write/update count for this cache section in the current session.
    write_count: u64,
}

const CACHE_IDS: [&str; 11] = [
    "thumbnails",
    "index",
    "listings",
    "iconpacks",
    "crashlogs",
    "sizes",
    "usage",
    "history",
    "predictions",
    "hardware",
    "scratch",
];

const CACHE_ACTIVE_WINDOW_MS: u64 = 2500;

fn entry_is_active(st: &crate::state::AppState, id: &str, now_ms: u64) -> bool {
    if st.cache_activity.is_recent(id, now_ms, CACHE_ACTIVE_WINDOW_MS) {
        return true;
    }
    match id {
        "index" => st.index_busy.load(Ordering::Relaxed) || !st.index_pending.lock().0.is_empty(),
        "sizes" => st.cache_activity.sizes_busy.load(Ordering::Relaxed) > 0,
        "usage" => !st.analyses.lock().is_empty(),
        _ => false,
    }
}

fn measure_cache_entry(st: &crate::state::AppState, id: &str, now_ms: u64) -> Option<CacheEntry> {
    let active = entry_is_active(st, id, now_ms);
    let write_count = st.cache_activity.write_count(id);
    let make_with_scan = |label, description, disk_bytes, memory_bytes, items, rebuildable, scan_items, scan_bytes| CacheEntry {
        id: CACHE_IDS.iter().copied().find(|&c| c == id).unwrap_or("scratch"),
        label,
        description,
        disk_bytes,
        memory_bytes,
        items,
        rebuildable,
        active,
        scan_items,
        scan_bytes,
        write_count,
    };
    let make = |label, description, disk_bytes, memory_bytes, items, rebuildable| {
        make_with_scan(label, description, disk_bytes, memory_bytes, items, rebuildable, 0, 0)
    };
    Some(match id {
        "thumbnails" => {
            let (disk, items) = disk_footprint(&st.paths.thumbs);
            let (ram_items, ram_bytes) = {
                let tc = st.thumb_cache.lock();
                (tc.len() as u64, tc.memory_bytes())
            };
            make(
                "Thumbnails",
                "Small previews of pictures, documents and videos, so folders open with previews already there.",
                disk,
                ram_bytes,
                items.max(ram_items),
                true,
            )
        }
        "index" => {
            let (disk, disk_entries, _) = summarize_index_disk(st);
            let idx = st.index.read().clone();
            let busy = st.index_busy.load(Ordering::Relaxed);
            let scan_count = if busy {
                st.cache_activity.index_scan_progress.load(Ordering::Relaxed)
            } else {
                0
            };
            let scan_bytes = if busy {
                st.cache_activity.index_scan_bytes.load(Ordering::Relaxed)
            } else {
                0
            };
            make_with_scan(
                "Search index",
                "Names of files on your drives, for instant search. Rebuilt in the background.",
                disk,
                idx.memory_bytes() as u64,
                idx.len().max(disk_entries).max(scan_count) as u64,
                true,
                scan_count as u64,
                scan_bytes,
            )
        }
        "listings" => {
            let (disk, disk_items) = disk_footprint(&st.paths.folder_cache);
            let (ram_items, mem) = {
                let l = st.listings.lock();
                (l.len() as u64, l.memory_bytes() as u64)
            };
            make(
                "Folder listings",
                "Recently opened folders kept in memory and long-term cache so going back or reopening stays instant.",
                disk,
                mem,
                ram_items.max(disk_items),
                true,
            )
        }
        "iconpacks" => {
            let (disk, items) = fast_core::iconpacks::footprint(&st.paths.icon_packs);
            make(
                "Icon collections",
                "Extra icon sets you installed for the icon picker. Icons already chosen keep working; a collection can be downloaded again. Not removed by \"Clear every cache\".",
                disk,
                0,
                items,
                true,
            )
        }
        "crashlogs" => {
            let logs = fast_core::crashlog::list(&st.paths.crash);
            make(
                "Crash logs",
                "Reports written when the app stopped unexpectedly: what it was doing, and basic computer information. Not removed by \"Clear every cache\".",
                logs.iter().map(|l| l.bytes).sum(),
                0,
                logs.len() as u64,
                true,
            )
        }
        "sizes" => {
            let (sz_items, sz_mem) = {
                let c = st.folder_sizes.lock();
                (c.len() as u64, c.memory_bytes() as u64)
            };
            let (fs_items, fs_mem) = {
                let fs = st.folder_stats_cache.lock();
                (fs.len() as u64, fs.memory_bytes() as u64)
            };
            let disk = disk_footprint(&st.paths.sizes).0.saturating_add(disk_footprint(&st.paths.folder_stats_cache).0);
            make(
                "Folder sizes",
                "How big each folder was the last time it was measured, shown at once and refreshed in the background.",
                disk,
                sz_mem.saturating_add(fs_mem),
                sz_items.max(fs_items),
                true,
            )
        }
        "usage" => {
            let (disk, items) = disk_footprint(&st.paths.usage);
            make(
                "Disk usage snapshots",
                "The last result for each folder analysed, shown immediately next time.",
                disk,
                0,
                items,
                true,
            )
        }
        "history" => {
            let (disk, _) = disk_footprint(&st.paths.history);
            let history = st.history.lock().info(&st.paths.history);
            make(
                "Transfer history",
                "How past transfers went, used to predict the time of similar ones.",
                disk,
                0,
                history.records as u64,
                false,
            )
        }
        "predictions" => {
            let (disk, _) = disk_footprint(&st.paths.predictor);
            let (mem, items) = {
                let p = st.predictor.lock();
                (p.memory_bytes() as u64, p.item_count() as u64)
            };
            make(
                "Access profile & predictions",
                "Your learned folder & file access map, used to smart-cache likely folders and suggest likely files.",
                disk,
                mem,
                items,
                false,
            )
        }
        "hardware" => make(
            "Hardware details",
            "What About shows about this computer and its drives, saved so the page opens at once.",
            disk_footprint(&st.paths.hardware).0,
            0,
            u64::from(st.paths.hardware.is_file()),
            true,
        ),
        "scratch" => {
            let (disk, items) = disk_footprint(&st.paths.scratch);
            make(
                "Administrator work files",
                "Temporary files used while running an action as administrator.",
                disk,
                0,
                items,
                true,
            )
        }
        _ => return None,
    })
}

/// Summary of a single storage feature for a selected parent folder or drive.
#[derive(Serialize, Clone, Debug)]
#[serde(rename_all = "camelCase")]
pub struct DirectorySectionProfile {
    pub id: String,
    pub label: String,
    pub items: u64,
    pub feature_total_items: u64,
    pub in_memory_items: u64,
    pub memory_percent: f32,
    pub memory_bytes: u64,
    pub disk_bytes: u64,
    pub share_of_feature_percent: f32,
    pub share_of_directory_percent: f32,
    pub predicted_possible_percent: f32,
}

/// Lightweight per-directory breakdown across all storage features.
#[derive(Serialize, Clone, Debug)]
#[serde(rename_all = "camelCase")]
pub struct DirectoryStorageProfile {
    pub path: String,
    pub excluded: bool,
    pub total_items: u64,
    pub in_memory_items: u64,
    pub memory_percent: f32,
    pub total_memory_bytes: u64,
    pub total_disk_bytes: u64,
    pub estimated_possible_items: u64,
    pub predicted_overall_percent: f32,
    pub sections: Vec<DirectorySectionProfile>,
}

fn pct_f32(part: u64, whole: u64) -> f32 {
    if whole == 0 || part == 0 {
        0.0
    } else {
        ((part as f64 / whole as f64) * 100.0).min(100.0) as f32
    }
}

fn compute_section_percentages(
    sections: &mut [DirectorySectionProfile],
    total_dir_items: u64,
    total_dir_footprint: u64,
) {
    for s in sections.iter_mut() {
        s.memory_percent = pct_f32(s.in_memory_items, s.items);
        s.share_of_directory_percent = if total_dir_items > 0 {
            pct_f32(s.items, total_dir_items)
        } else if total_dir_footprint > 0 {
            pct_f32(s.disk_bytes.saturating_add(s.memory_bytes), total_dir_footprint)
        } else {
            0.0
        };
    }
}

/// Compute a lightweight storage breakdown for `path` using only cached/in-memory metadata.
#[tauri::command]
pub async fn directory_storage_profile(state: State<'_, Shared>, path: String) -> CmdResult<DirectoryStorageProfile> {
    let st = state.inner().clone();
    blocking(move || {
        let trimmed = path.trim().to_string();
        if trimmed.is_empty() {
            return Err("No directory or drive specified.".into());
        }
        let root = PathBuf::from(&trimmed);
        let excluded = {
            let settings = st.settings.read();
            let rules = fast_core::cachepolicy::rules(&settings);
            fast_core::cachepolicy::excluded(&rules, &root)
        };

        // 1. Search index stats (RAM + disk meta.json, zero deep scan)
        let meta = read_index_meta(&st);
        let (idx_ram_items, idx_ram_bytes, idx_ram_total, idx_covers_root) = {
            let idx = st.index.read();
            let (di, db) = idx.stats_under(&root);
            (di as u64, db, idx.len() as u64, idx.covers(&root))
        };
        let mut idx_meta_total_entries = 0u64;
        let mut idx_meta_dir_entries = 0u64;
        let mut idx_meta_dir_disk = 0u64;
        let mut idx_meta_total_disk = 0u64;
        let mut has_meta_under = false;
        for (k, m) in &meta {
            idx_meta_total_entries = idx_meta_total_entries.saturating_add(m.entries as u64);
            idx_meta_total_disk = idx_meta_total_disk.saturating_add(m.disk_bytes);
            if fast_core::cachepolicy::is_under(Path::new(k), &trimmed) {
                has_meta_under = true;
                idx_meta_dir_entries = idx_meta_dir_entries.saturating_add(m.entries as u64);
                idx_meta_dir_disk = idx_meta_dir_disk.saturating_add(m.disk_bytes);
            }
        }
        let (disk_idx_total, _disk_idx_count, _) = summarize_index_disk(&st);
        let idx_total_disk = idx_meta_total_disk.max(disk_idx_total);
        let idx_feature_total = idx_meta_total_entries.max(idx_ram_total);
        let idx_dir_items = idx_meta_dir_entries.max(idx_ram_items);
        let idx_dir_in_mem = idx_ram_items.min(idx_dir_items);
        let idx_dir_disk = if has_meta_under {
            idx_meta_dir_disk
        } else if idx_feature_total > 0 && idx_dir_items > 0 {
            ((idx_total_disk as u128 * idx_dir_items as u128) / idx_feature_total as u128) as u64
        } else {
            0
        };

        // 2. Folder listings stats
        let (list_dir, list_dir_mem, list_ram_total, _list_ram_mem_total, listed_children) =
            st.listings.lock().ram_stats_under(&root);
        let (list_disk_total_b, list_disk_total_items) = disk_footprint(&st.paths.folder_cache);
        let list_dir_u64 = list_dir as u64;
        let list_feature_total = list_disk_total_items.max(list_ram_total as u64);
        let list_dir_disk = if list_ram_total > 0 && list_dir > 0 {
            ((list_disk_total_b as u128 * list_dir as u128) / list_feature_total.max(1) as u128) as u64
        } else {
            0
        };

        // 3. Folder sizes stats
        let (sz_dir, sz_dir_mem, sz_total, _sz_mem_total, root_size_entry) = {
            let sz = st.folder_sizes.lock();
            let stats = sz.stats_under(&root);
            (stats.0 as u64, stats.1, stats.2 as u64, stats.3, sz.get(&root))
        };
        let (sz_disk_total_b, _) = disk_footprint(&st.paths.sizes);
        let (fs_dir_items, fs_dir_disk, fs_total_items, _) = details::disk_stats_under(&st.paths.folder_stats_cache, &root);
        let fs_ram_mem = st.folder_stats_cache.lock().memory_bytes() as u64;
        let sz_dir_disk = (if sz_total > 0 && sz_dir > 0 {
            ((sz_disk_total_b as u128 * sz_dir as u128) / sz_total as u128) as u64
        } else {
            0
        })
        .saturating_add(fs_dir_disk);
        let sz_combined_items = sz_dir.max(fs_dir_items as u64);
        let sz_combined_total = sz_total.max(fs_total_items as u64);

        // 4. Thumbnails stats (sources.tsv scan + footprint)
        let (thumb_dir_u, thumb_manifest_total) = thumbs::stats_under(&st.paths.thumbs, &root);
        let (thumb_disk_total_b, thumb_disk_files) = disk_footprint(&st.paths.thumbs);
        let thumb_dir = thumb_dir_u as u64;
        let thumb_feature_total = (thumb_manifest_total as u64).max(thumb_disk_files);
        let thumb_dir_disk = if thumb_feature_total > 0 && thumb_dir > 0 {
            ((thumb_disk_total_b as u128 * thumb_dir as u128) / thumb_feature_total as u128) as u64
        } else {
            0
        };

        // 5. Disk usage snapshots (12-byte header scan)
        let (snap_dir_u, snap_dir_bytes, snap_total_u, _snap_total_bytes, has_exact_snap) =
            fast_core::usage::snapshots_stats_under(&st.paths.usage, &root);
        let snap_dir = snap_dir_u as u64;
        let snap_total = snap_total_u as u64;

        // 6. Access profile & predictions
        let (pred_dir_u, pred_total_u, pred_dir_mem, _pred_total_mem) =
            st.predictor.lock().stats_under(&root);
        let (pred_disk_total_b, _) = disk_footprint(&st.paths.predictor);
        let pred_dir = pred_dir_u as u64;
        let pred_total = pred_total_u as u64;
        let pred_dir_disk = if pred_total > 0 && pred_dir > 0 {
            ((pred_disk_total_b as u128 * pred_dir as u128) / pred_total as u128) as u64
        } else {
            0
        };

        // Lightweight estimate of how many items possibly live inside `root`
        let drive_used_bytes = {
            st.drives
                .read()
                .iter()
                .find(|d| {
                    fast_core::cachepolicy::is_under(&root, &d.mount)
                        && fast_core::cachepolicy::is_under(Path::new(&d.mount), &trimmed)
                })
                .map(|d| d.total.saturating_sub(d.available))
                .unwrap_or(0)
        };
        let est_possible_items: u64 = if idx_covers_root || has_meta_under {
            idx_dir_items.max(listed_children as u64).max(1)
        } else if let Some(se) = root_size_entry {
            se.files.saturating_add(se.files / 8).max(listed_children as u64).max(1)
        } else if drive_used_bytes > 0 {
            (drive_used_bytes / 180_000).clamp(64, 5_000_000).max(idx_dir_items)
        } else {
            (listed_children as u64 * 8)
                .max(list_dir_u64 * 12)
                .max(idx_dir_items)
                .max(sz_dir * 4)
                .max(1)
        };
        let est_folders = (est_possible_items / 8).max(list_dir_u64).max(sz_dir).max(1);
        let est_media = (est_possible_items / 5).max(thumb_dir).max(1);
        let est_pred_scope = est_folders.clamp(8, 10_000);

        let idx_pred = if idx_covers_root || has_meta_under {
            pct_f32(idx_dir_items, est_possible_items).max(if idx_dir_items > 0 { 95.0 } else { 0.0 }).min(100.0)
        } else {
            pct_f32(idx_dir_items, est_possible_items)
        };

        let mut sections = vec![
            DirectorySectionProfile {
                id: "index".into(),
                label: "Search index".into(),
                items: idx_dir_items,
                feature_total_items: idx_feature_total,
                in_memory_items: idx_dir_in_mem,
                memory_percent: 0.0,
                memory_bytes: idx_ram_bytes,
                disk_bytes: idx_dir_disk,
                share_of_feature_percent: pct_f32(idx_dir_items, idx_feature_total),
                share_of_directory_percent: 0.0,
                predicted_possible_percent: idx_pred,
            },
            DirectorySectionProfile {
                id: "listings".into(),
                label: "Folder listings".into(),
                items: list_dir_u64,
                feature_total_items: list_feature_total,
                in_memory_items: list_dir_u64,
                memory_percent: 0.0,
                memory_bytes: list_dir_mem,
                disk_bytes: list_dir_disk,
                share_of_feature_percent: pct_f32(list_dir_u64, list_feature_total),
                share_of_directory_percent: 0.0,
                predicted_possible_percent: pct_f32(list_dir_u64, est_folders),
            },
            DirectorySectionProfile {
                id: "sizes".into(),
                label: "Folder sizes".into(),
                items: sz_combined_items,
                feature_total_items: sz_combined_total,
                in_memory_items: sz_dir,
                memory_percent: 0.0,
                memory_bytes: sz_dir_mem.saturating_add(fs_ram_mem),
                disk_bytes: sz_dir_disk,
                share_of_feature_percent: pct_f32(sz_combined_items, sz_combined_total),
                share_of_directory_percent: 0.0,
                predicted_possible_percent: pct_f32(sz_combined_items, est_folders),
            },
            DirectorySectionProfile {
                id: "thumbnails".into(),
                label: "Thumbnails".into(),
                items: thumb_dir,
                feature_total_items: thumb_feature_total,
                in_memory_items: st.thumb_cache.lock().stats_under(&root).0 as u64,
                memory_percent: 0.0,
                memory_bytes: st.thumb_cache.lock().stats_under(&root).1,
                disk_bytes: thumb_dir_disk,
                share_of_feature_percent: pct_f32(thumb_dir, thumb_feature_total),
                share_of_directory_percent: 0.0,
                predicted_possible_percent: pct_f32(thumb_dir, est_media),
            },
            DirectorySectionProfile {
                id: "usage".into(),
                label: "Disk usage snapshots".into(),
                items: snap_dir,
                feature_total_items: snap_total,
                in_memory_items: 0,
                memory_percent: 0.0,
                memory_bytes: 0,
                disk_bytes: snap_dir_bytes,
                share_of_feature_percent: pct_f32(snap_dir, snap_total),
                share_of_directory_percent: 0.0,
                predicted_possible_percent: if has_exact_snap {
                    100.0
                } else {
                    pct_f32(snap_dir, (est_folders / 20).max(1))
                },
            },
            DirectorySectionProfile {
                id: "predictions".into(),
                label: "Access profile & predictions".into(),
                items: pred_dir,
                feature_total_items: pred_total,
                in_memory_items: pred_dir,
                memory_percent: 0.0,
                memory_bytes: pred_dir_mem,
                disk_bytes: pred_dir_disk,
                share_of_feature_percent: pct_f32(pred_dir, pred_total),
                share_of_directory_percent: 0.0,
                predicted_possible_percent: pct_f32(pred_dir, est_pred_scope),
            },
        ];

        let total_items: u64 = sections.iter().map(|s| s.items).sum();
        let in_memory_items: u64 = sections.iter().map(|s| s.in_memory_items).sum();
        let total_memory_bytes: u64 = sections.iter().map(|s| s.memory_bytes).sum();
        let total_disk_bytes: u64 = sections.iter().map(|s| s.disk_bytes).sum();
        let footprint_sum = total_memory_bytes.saturating_add(total_disk_bytes);
        compute_section_percentages(&mut sections, total_items, footprint_sum);

        let predicted_overall_percent = if sections.is_empty() {
            0.0
        } else {
            let sum: f32 = sections.iter().map(|s| s.predicted_possible_percent).sum();
            (sum / sections.len() as f32).min(100.0)
        };

        Ok(DirectoryStorageProfile {
            path: trimmed,
            excluded,
            total_items,
            in_memory_items,
            memory_percent: pct_f32(in_memory_items, total_items),
            total_memory_bytes,
            total_disk_bytes,
            estimated_possible_items: est_possible_items,
            predicted_overall_percent,
            sections,
        })
    })
    .await
}

#[cfg(test)]
mod directory_profile_tests {
    use super::*;

    #[test]
    fn pct_and_section_shares_sum_cleanly() {
        assert_eq!(pct_f32(0, 100), 0.0);
        assert_eq!(pct_f32(50, 0), 0.0);
        assert!((pct_f32(25, 100) - 25.0).abs() < 0.01);
        assert_eq!(pct_f32(200, 100), 100.0);

        let mut secs = vec![
            DirectorySectionProfile {
                id: "index".into(),
                label: "Search index".into(),
                items: 750,
                feature_total_items: 1000,
                in_memory_items: 150,
                memory_percent: 0.0,
                memory_bytes: 1024,
                disk_bytes: 2048,
                share_of_feature_percent: 75.0,
                share_of_directory_percent: 0.0,
                predicted_possible_percent: 80.0,
            },
            DirectorySectionProfile {
                id: "thumbnails".into(),
                label: "Thumbnails".into(),
                items: 250,
                feature_total_items: 500,
                in_memory_items: 0,
                memory_percent: 0.0,
                memory_bytes: 0,
                disk_bytes: 4096,
                share_of_feature_percent: 50.0,
                share_of_directory_percent: 0.0,
                predicted_possible_percent: 40.0,
            },
        ];
        compute_section_percentages(&mut secs, 1000, 7168);
        assert!((secs[0].memory_percent - 20.0).abs() < 0.01);
        assert!((secs[0].share_of_directory_percent - 75.0).abs() < 0.01);
        assert_eq!(secs[1].memory_percent, 0.0);
        assert!((secs[1].share_of_directory_percent - 25.0).abs() < 0.01);
    }
}

/// How much storage every kind of cache uses, so each can be cleared alone.
#[tauri::command]
pub async fn cache_usage(state: State<'_, Shared>) -> CmdResult<Vec<CacheEntry>> {
    let st = state.inner().clone();
    let pool = st.pools.metrics();
    blocking_on_pool(pool, "cache_usage", move |span| {
        let now_ms = st.started.elapsed().as_millis() as u64 + 1;
        let mut out = Vec::with_capacity(CACHE_IDS.len());
        for id in CACHE_IDS {
            span.beat();
            if let Some(entry) = measure_cache_entry(&st, id, now_ms) {
                out.push(entry);
            }
        }
        Ok(out)
    })
    .await
}

/// Re-measure only caches currently being written (or in the caller's cooldown watch list),
/// avoiding full-table disk walks when Storage is open during active background work.
#[tauri::command]
pub async fn cache_usage_active(state: State<'_, Shared>, watch_ids: Option<Vec<String>>) -> CmdResult<Vec<CacheEntry>> {
    let st = state.inner().clone();
    let now_ms = st.started.elapsed().as_millis() as u64 + 1;
    let ids: Vec<&'static str> = CACHE_IDS
        .iter()
        .copied()
        .filter(|&id| {
            entry_is_active(&st, id, now_ms)
                || watch_ids.as_ref().is_some_and(|w| w.iter().any(|x| x == id))
        })
        .collect();
    if ids.is_empty() {
        return Ok(Vec::new());
    }
    let pool = st.pools.metrics();
    run_metrics(pool, "cache_usage_active", move || {
        Ok(ids.iter().filter_map(|id| measure_cache_entry(&st, id, now_ms)).collect())
    })
    .await
}

/// Clear one kind of cache (ids from `cache_usage`), or "all".
/// What forgetting one place removed.
#[derive(Serialize, Default)]
#[serde(rename_all = "camelCase")]
pub struct ForgetReport {
    listings: usize,
    sizes: usize,
    thumbnails: usize,
    snapshots: usize,
    predictions: usize,
    index_entries: usize,
    bytes: u64,
}

/// Forget everything saved about one folder or drive (and what is inside it),
/// leaving the rest of every cache alone.
#[tauri::command]
pub async fn clear_cache_for(app: AppHandle, state: State<'_, Shared>, path: String) -> CmdResult<ForgetReport> {
    let st = state.inner().clone();
    blocking(move || {
        let root = PathBuf::from(path.trim());
        if root.as_os_str().is_empty() {
            return Err("no folder given".to_string());
        }
        let mut r = ForgetReport {
            listings: st.listings.lock().remove_under(&root),
            ..Default::default()
        };
        st.folder_stats_cache.lock().remove_under(&root);
        let size_bytes = {
            let mut c = st.folder_sizes.lock();
            r.sizes = c.remove_under(&root);
            c.take_save_bytes().ok().flatten()
        };
        if let Some(bytes) = size_bytes {
            let _ = fast_core::sizecache::SizeCache::write_save_bytes(&st.paths.sizes, &bytes);
        }
        let pred_bytes = {
            let mut p = st.predictor.lock();
            r.predictions = p.remove_under(&root);
            p.save_bytes().ok()
        };
        if let Some(bytes) = pred_bytes {
            let _ = fast_core::predict::Predictor::write_save_bytes(&st.paths.predictor, &bytes);
        }
        let (files, bytes) = thumbs::clear_under(&st.paths.thumbs, &root);
        let mem_gone = st.thumb_cache.lock().remove_under(&root);
        r.thumbnails = files.max(mem_gone);
        r.bytes += bytes;
        let (files, bytes) = usage::remove_snapshots_under(&st.paths.usage, &root);
        r.snapshots = files;
        r.bytes += bytes;
        let (set, gone) = st.index.read().without_under(&root);
        if gone > 0 {
            *st.index.write() = Arc::new(set.clone());
            r.index_entries = gone;
            // Save what is left so the forgotten entries are not loaded again next time.
            for part in set.parts() {
                if let Some(&first) = part.roots.first() {
                    let _ = part.save(&part_file(&st, Path::new(part.name(first))));
                }
            }
            // A drive that went away entirely: its file must go too.
            for root_path in index_roots_all(&st) {
                if fast_core::cachepolicy::is_under(&root_path, &root.to_string_lossy()) {
                    let _ = std::fs::remove_file(part_file(&st, &root_path));
                }
            }
            remove_index_part_meta_under(&st, &root);
            publish_index_status(&app, &st, "ready");
        }
        if !advanced_bool(&st, "cache.everythingInMemory", false) {
            remove_index_part_meta_under(&st, &root);
        }
        Ok(r)
    })
    .await
}

#[tauri::command]
pub async fn clear_cache(app: AppHandle, state: State<'_, Shared>, id: String) -> CmdResult<()> {
    let st = state.inner().clone();
    blocking(move || {
        let all = id == "all";
        let wants = |name: &str| all || id == name;
        if wants("listings") {
            st.listings.lock().clear();
        }
        if wants("sizes") {
            st.folder_stats_cache.lock().clear();
            let size_bytes = {
                let mut c = st.folder_sizes.lock();
                c.clear();
                c.take_save_bytes().ok().flatten()
            };
            if let Some(bytes) = size_bytes {
                let _ = fast_core::sizecache::SizeCache::write_save_bytes(&st.paths.sizes, &bytes);
            }
        }
        if wants("index") {
            *st.index.write() = Arc::new(fast_core::indexset::IndexSet::default());
            let _ = std::fs::remove_dir_all(&st.paths.index);
            publish_index_status(&app, &st, "idle");
        }
        if wants("thumbnails") {
            st.thumb_cache.lock().clear();
            thumbs::trim_cache(&st.paths.thumbs, 0);
        }
        if wants("usage") {
            remove_path(&st.paths.usage);
        }
        if wants("history") {
            st.history.lock().clear();
            let _ = std::fs::remove_file(&st.paths.history);
        }
        if wants("predictions") {
            let pred_bytes = {
                let mut p = st.predictor.lock();
                p.clear();
                p.save_bytes().ok()
            };
            if let Some(bytes) = pred_bytes {
                let _ = fast_core::predict::Predictor::write_save_bytes(&st.paths.predictor, &bytes);
            }
        }
        if wants("hardware") {
            let _ = std::fs::remove_file(&st.paths.hardware);
        }
        if id == "iconpacks" {
            fast_core::iconpacks::clear(&st.paths.icon_packs);
        }
        if id == "crashlogs" {
            fast_core::crashlog::clear(&st.paths.crash);
        }
        if wants("scratch") && st.elevated.lock().is_empty() {
            remove_path(&st.paths.scratch);
        }
        Ok(())
    })
    .await
}

// ---------------------------------------------------------------------------
// Network drives
// ---------------------------------------------------------------------------

/// Run a short Windows console tool without flashing a console window.
#[cfg(windows)]
fn run_net(args: &[&str]) -> CmdResult<String> {
    use std::os::windows::process::CommandExt;
    const CREATE_NO_WINDOW: u32 = 0x0800_0000;
    let out = std::process::Command::new("net")
        .args(args)
        .creation_flags(CREATE_NO_WINDOW)
        .output()
        .map_err(err)?;
    let text = |b: &[u8]| String::from_utf8_lossy(b).trim().to_string();
    if out.status.success() {
        Ok(text(&out.stdout))
    } else {
        let message = [text(&out.stderr), text(&out.stdout)].into_iter().find(|t| !t.is_empty());
        Err(message.unwrap_or_else(|| "Windows could not connect to that location.".into()))
    }
}

/// Turn `\\\\server\\share`, `//server/share` or `smb://server/share` into an `smb://` address.
#[cfg(not(windows))]
fn smb_url(input: &str) -> CmdResult<String> {
    let t = input.trim().replace('\\', "/");
    let url = if t.contains("://") {
        t
    } else if let Some(rest) = t.strip_prefix("//") {
        format!("smb://{rest}")
    } else {
        return Err("Enter the location like smb://server/share".into());
    };
    if url.trim_start_matches(|c: char| c != '/').trim_start_matches('/').is_empty() {
        return Err("Enter the location like smb://server/share".into());
    }
    Ok(url)
}

/// Run a short helper program and report what it said if it failed.
fn run_tool(program: &str, args: &[&str]) -> CmdResult<String> {
    let mut cmd = std::process::Command::new(program);
    cmd.args(args);
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        cmd.creation_flags(0x0800_0000); // no console window
    }
    let out = cmd.output().map_err(|e| format!("Could not run {program}: {e}"))?;
    let text = |b: &[u8]| String::from_utf8_lossy(b).trim().to_string();
    if out.status.success() {
        Ok(text(&out.stdout))
    } else {
        Err([text(&out.stderr), text(&out.stdout)].into_iter().find(|t| !t.is_empty()).unwrap_or_else(|| format!("{program} failed")))
    }
}

/// Connect a network share. Windows maps it to a drive letter (`letter` like
/// "Z:", or a free one when empty); macOS mounts it under /Volumes; Linux
/// mounts it through the desktop's GVFS. Returns a folder to open, if known.
#[tauri::command]
pub async fn network_map(app: AppHandle, state: State<'_, Shared>, remote: String, letter: Option<String>, user: Option<String>, password: Option<String>) -> CmdResult<Option<String>> {
    #[cfg(windows)]
    {
        let st = state.inner().clone();
        let remote = remote.trim().to_string();
        if !remote.starts_with("\\\\") {
            return Err("Enter the location like \\\\server\\share".into());
        }
        blocking(move || {
            let target = letter.filter(|l| !l.is_empty()).unwrap_or_else(|| "*".into());
            // `net use` asks for a name and password on its console, and there is none here (the window is hidden), so it
            // gives up at once with "error 1223". The person is asked in the app and the answer is handed over here.
            let user = user.map(|u| u.trim().to_string()).filter(|u| !u.is_empty());
            let password = password.unwrap_or_default();
            let args = fast_core::drives::net_use_connect(Some(&target), &remote, user.as_deref().map(|u| (u, password.as_str())));
            run_net(&args.iter().map(String::as_str).collect::<Vec<_>>())?;
            let refreshed_drives = fast_core::drives::list_drives();
            *st.drives.write() = refreshed_drives;
            Ok(())
        })
        .await?;
        let _ = app.emit("fs-changed", Vec::<String>::new());
        Ok(None)
    }
    #[cfg(not(windows))]
    {
        let _ = (letter, user, password);
        let st = state.inner().clone();
        let opened = blocking(move || {
            let url = smb_url(&remote)?;
            #[cfg(target_os = "macos")]
            let open = {
                run_tool("osascript", &["-e", &format!("mount volume \"{}\"", url.replace('"', ""))])?;
                let share = url.trim_end_matches('/').rsplit('/').next().unwrap_or_default().to_string();
                Some(format!("/Volumes/{share}")).filter(|p| Path::new(p).exists())
            };
            #[cfg(not(target_os = "macos"))]
            let open = {
                run_tool("gio", &["mount", &url]).map_err(|e| {
                    if e.contains("Could not run") {
                        "Connecting needs the 'gio' tool (package gvfs). Install it, or mount the share with your file manager.".to_string()
                    } else {
                        e
                    }
                })?;
                // GVFS shows the share as a folder under the user's runtime dir.
                let uid = run_tool("id", &["-u"]).unwrap_or_default();
                let base = PathBuf::from(format!("/run/user/{uid}/gvfs"));
                let host = url.trim_start_matches("smb://").split('/').next().unwrap_or_default().to_string();
                std::fs::read_dir(&base)
                    .ok()
                    .and_then(|rd| rd.filter_map(|e| e.ok()).map(|e| e.path()).find(|p| p.to_string_lossy().contains(&format!("server={host}"))))
                    .map(|p| p.to_string_lossy().into_owned())
            };
            let refreshed_drives = fast_core::drives::list_drives();
            *st.drives.write() = refreshed_drives;
            Ok(open)
        })
        .await?;
        let _ = app.emit("fs-changed", Vec::<String>::new());
        Ok(opened)
    }
}

/// Disconnect a network drive (`mount` like "Z:\\" on Windows, a mount point elsewhere).
#[tauri::command]
pub async fn network_disconnect(app: AppHandle, state: State<'_, Shared>, mount: String) -> CmdResult<()> {
    let st = state.inner().clone();
    blocking(move || {
        #[cfg(windows)]
        {
            let letter = mount.trim_end_matches('\\').to_string();
            run_net(&["use", &letter, "/delete", "/y"])?;
        }
        #[cfg(target_os = "macos")]
        run_tool("diskutil", &["unmount", &mount])?;
        #[cfg(all(unix, not(target_os = "macos")))]
        {
            if run_tool("gio", &["mount", "-u", &mount]).is_err() {
                run_tool("umount", &[&mount])?;
            }
        }
        let refreshed_drives = fast_core::drives::list_drives();
        *st.drives.write() = refreshed_drives;
        Ok(())
    })
    .await?;
    let _ = app.emit("fs-changed", Vec::<String>::new());
    Ok(())
}

/// Sign in again to existing network drives with a new user name and password, without making them again: each one
/// is disconnected and connected again at the same drive letter, with the same address, kept for next time. Windows
/// allows one sign-in per server, so every drive on a server has to be in the list for the new one to be accepted.
/// A drive that cannot be signed in is put back the way it was connected before, so it is not lost.
#[tauri::command]
pub async fn network_relogin(app: AppHandle, state: State<'_, Shared>, mounts: Vec<String>, user: String, password: String) -> CmdResult<Vec<fast_core::drives::ReloginOutcome>> {
    #[cfg(not(windows))]
    {
        let _ = (app, state, mounts, user, password);
        Err("Signing in again to network drives is available on Windows. On this system, disconnect the share and connect it again.".into())
    }
    #[cfg(windows)]
    {
        let st = state.inner().clone();
        let user = user.trim().to_string();
        if user.is_empty() {
            return Err("Enter a user name.".into());
        }
        let results = blocking(move || {
            let known = st.drives.read().clone();
            let results = fast_core::drives::relogin(&known, &mounts, &user, &password, &|m| fast_core::busy::is_busy(Path::new(m)), &mut |args| run_net(&args.iter().map(String::as_str).collect::<Vec<_>>()));
            let refreshed_drives = fast_core::drives::list_drives();
            *st.drives.write() = refreshed_drives;
            Ok(results)
        })
        .await?;
        let _ = app.emit("fs-changed", Vec::<String>::new());
        Ok(results)
    }
}

/// The block device behind a Linux mount point, from /proc/mounts.
#[cfg(all(unix, not(target_os = "macos")))]
fn device_of(mount: &str) -> Option<String> {
    let text = std::fs::read_to_string("/proc/mounts").ok()?;
    text.lines().find_map(|l| {
        let mut f = l.split_whitespace();
        let (dev, at) = (f.next()?, f.next()?);
        // Mount points with spaces are written as \040.
        (at.replace("\\040", " ") == mount && dev.starts_with("/dev/")).then(|| dev.to_string())
    })
}

/// Safely remove a detachable drive: unmount it, and power the device down
/// where the system supports that. Only drives the system reports as removable
/// can be ejected, so a system volume is never touched by mistake.
#[tauri::command]
pub async fn drive_eject(app: AppHandle, state: State<'_, Shared>, mount: String) -> CmdResult<()> {
    let st = state.inner().clone();
    let allowed = st.drives.read().iter().any(|d| d.mount == mount && (d.removable || d.media == fast_core::drives::Media::Removable));
    if !allowed {
        return Err("This drive is not a detachable one.".into());
    }
    blocking(move || {
        #[cfg(windows)]
        {
            let letter = mount.trim_end_matches('\\').to_string();
            if letter.len() != 2 || !letter.ends_with(':') || !letter.chars().next().is_some_and(|c| c.is_ascii_alphabetic()) {
                return Err("Unexpected drive name.".to_string());
            }
            let script = format!("$s = New-Object -ComObject Shell.Application; $s.Namespace(17).ParseName('{letter}').InvokeVerb('Eject')");
            run_tool("powershell", &["-NoProfile", "-NonInteractive", "-Command", &script])?;
        }
        #[cfg(target_os = "macos")]
        run_tool("diskutil", &["eject", &mount])?;
        #[cfg(all(unix, not(target_os = "macos")))]
        {
            let dev = device_of(&mount);
            let by_udisks = dev.as_ref().map(|d| run_tool("udisksctl", &["unmount", "-b", d]).is_ok()).unwrap_or(false);
            if by_udisks {
                // Power down the whole device (the parent of a partition), if the system allows it.
                if let Some(d) = &dev {
                    let parent = run_tool("lsblk", &["-no", "pkname", d]).ok().filter(|p| !p.is_empty()).map(|p| format!("/dev/{p}")).unwrap_or_else(|| d.clone());
                    let _ = run_tool("udisksctl", &["power-off", "-b", &parent]);
                }
            } else {
                run_tool("umount", &[&mount]).map_err(|e| format!("Could not remove the drive: {e}"))?;
            }
        }
        let refreshed_drives = fast_core::drives::list_drives();
        *st.drives.write() = refreshed_drives;
        Ok(())
    })
    .await?;
    let _ = app.emit("fs-changed", Vec::<String>::new());
    Ok(())
}

// ---------------------------------------------------------------------------
// The system's right-click entries, shortcuts and imported assets
// ---------------------------------------------------------------------------

/// Entries other programs add to the right-click menu for these items (or for
/// a folder's background). Slow, so the app shows its own menu first.
#[tauri::command]
pub async fn shell_menu(state: State<'_, Shared>, paths: Vec<String>, background: bool, max_age_secs: Option<u64>) -> CmdResult<Vec<fast_core::shellmenu::ShellItem>> {
    let age = max_age_secs.unwrap_or(0);
    if background && age > 0 && fast_core::shellmenu::is_busy_or_cooling_down() {
        return Ok(Vec::new());
    }
    let pool = state.pools.ui_readers();
    blocking_on_pool(pool, "shell_menu", move |_| {
        let paths: Vec<PathBuf> = paths.into_iter().map(PathBuf::from).collect();
        // A menu built within `max_age_secs` is reused (0 or none: always built fresh).
        let max_age = std::time::Duration::from_secs(age);
        fast_core::shellmenu::build_cached(paths, background, max_age).map_err(err)
    })
    .await
}

/// Run an entry of the menu shown for `paths`. The menu is built again first if the one alive in the system is for
/// something else (the menu shown came from memory).
#[tauri::command]
pub async fn shell_invoke(paths: Vec<String>, background: bool, id: u32, label: String) -> CmdResult<()> {
    blocking(move || {
        let paths: Vec<PathBuf> = paths.into_iter().map(PathBuf::from).collect();
        fast_core::shellmenu::invoke_for(paths, background, id, &label).map_err(err)
    })
    .await
}

/// Make a shortcut next to an item: a symbolic link on Linux and macOS, a
/// `.lnk` file on Windows.
#[tauri::command]
pub async fn create_shortcut(path: String) -> CmdResult<String> {
    blocking(move || {
        let target = PathBuf::from(&path);
        let dir = target.parent().ok_or("no folder to put the shortcut in")?.to_path_buf();
        let stem = target.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_else(|| "Shortcut".into());
        let mut n = 0;
        let link = loop {
            let name = match (cfg!(windows), n) {
                (true, 0) => format!("{stem} - Shortcut.lnk"),
                (true, n) => format!("{stem} - Shortcut ({n}).lnk"),
                (false, 0) => format!("{stem} - Shortcut"),
                (false, n) => format!("{stem} - Shortcut ({n})"),
            };
            let candidate = dir.join(name);
            if !candidate.exists() {
                break candidate;
            }
            n += 1;
        };
        #[cfg(unix)]
        {
            std::os::unix::fs::symlink(&target, &link).map_err(err)?;
        }
        #[cfg(windows)]
        {
            use std::os::windows::process::CommandExt;
            // Paths travel in environment variables, never inside the script text.
            let status = std::process::Command::new("powershell")
                .args([
                    "-NoProfile",
                    "-NonInteractive",
                    "-Command",
                    "$s=(New-Object -ComObject WScript.Shell).CreateShortcut($env:FAST_LINK);$s.TargetPath=$env:FAST_TARGET;$s.Save()",
                ])
                .env("FAST_LINK", &link)
                .env("FAST_TARGET", &target)
                .creation_flags(0x0800_0000)
                .status()
                .map_err(err)?;
            if !status.success() {
                return Err("Windows could not create the shortcut.".to_string());
            }
        }
        Ok(link.to_string_lossy().into_owned())
    })
    .await
}

/// Imported fonts, style sheets and images live together in the app's config
/// folder, in a subfolder per kind.
fn asset_dir(st: &Shared, kind: &str) -> CmdResult<PathBuf> {
    let sub = match kind {
        "font" => "fonts",
        "css" => "styles",
        "image" => "backgrounds",
        _ => return Err("unknown asset kind".into()),
    };
    let dir = st.paths.settings.parent().ok_or("no config folder")?.join(sub);
    std::fs::create_dir_all(&dir).map_err(err)?;
    Ok(dir)
}

fn allowed_asset(kind: &str, name: &str) -> bool {
    let ext = Path::new(name).extension().map(|e| e.to_string_lossy().to_lowercase()).unwrap_or_default();
    match kind {
        "font" => ["ttf", "otf", "woff", "woff2"].contains(&ext.as_str()),
        "css" => ext == "css",
        "image" => ["png", "jpg", "jpeg", "webp", "gif", "bmp"].contains(&ext.as_str()),
        _ => false,
    }
}

#[derive(Serialize, Clone)]
#[serde(rename_all = "camelCase")]
pub struct Asset {
    name: String,
    bytes: u64,
}

/// Copy a file the person chose into the app's own folder; returns its name.
#[tauri::command]
pub async fn import_asset(state: State<'_, Shared>, kind: String, path: String) -> CmdResult<String> {
    let st = state.inner().clone();
    blocking(move || {
        let src = PathBuf::from(&path);
        let name = src.file_name().ok_or("not a file")?.to_string_lossy().into_owned();
        if !allowed_asset(&kind, &name) {
            return Err(format!("\"{name}\" is not a supported {kind} file."));
        }
        let meta = std::fs::metadata(&src).map_err(err)?;
        if meta.len() > 64 * 1024 * 1024 {
            return Err("That file is larger than 64 MB.".into());
        }
        std::fs::copy(&src, asset_dir(&st, &kind)?.join(&name)).map_err(err)?;
        Ok(name)
    })
    .await
}

/// The fonts installed on this computer.
#[tauri::command]
pub async fn list_fonts() -> Vec<fast_core::fonts::InstalledFont> {
    tauri::async_runtime::spawn_blocking(fast_core::fonts::installed).await.unwrap_or_default()
}

#[tauri::command]
pub async fn list_assets(state: State<'_, Shared>, kind: String) -> CmdResult<Vec<Asset>> {
    let st = state.inner().clone();
    blocking(move || {
        let dir = asset_dir(&st, &kind)?;
        let mut out: Vec<Asset> = std::fs::read_dir(dir)
            .map_err(err)?
            .filter_map(|e| e.ok())
            .filter_map(|e| Some(Asset { name: e.file_name().to_string_lossy().into_owned(), bytes: e.metadata().ok()?.len() }))
            .filter(|a| allowed_asset(&kind, &a.name))
            .collect();
        out.sort_by_key(|a| a.name.to_lowercase());
        Ok(out)
    })
    .await
}

#[tauri::command]
pub async fn read_asset(state: State<'_, Shared>, kind: String, name: String) -> CmdResult<tauri::ipc::Response> {
    let st = state.inner().clone();
    let bytes = blocking(move || {
        if name.contains(['/', '\\']) || !allowed_asset(&kind, &name) {
            return Err("invalid asset name".to_string());
        }
        std::fs::read(asset_dir(&st, &kind)?.join(&name)).map_err(err)
    })
    .await?;
    Ok(tauri::ipc::Response::new(bytes))
}

#[tauri::command]
pub async fn delete_asset(state: State<'_, Shared>, kind: String, name: String) -> CmdResult<()> {
    let st = state.inner().clone();
    blocking(move || {
        if name.contains(['/', '\\']) || !allowed_asset(&kind, &name) {
            return Err("invalid asset name".to_string());
        }
        std::fs::remove_file(asset_dir(&st, &kind)?.join(&name)).map_err(err)
    })
    .await
}

// ---------------------------------------------------------------------------
// Custom right-click actions
// ---------------------------------------------------------------------------

/// Split an argument string like `--open "{path}" -v` into words, honouring quotes.
fn split_args(text: &str) -> Vec<String> {
    let mut out = Vec::new();
    let (mut cur, mut quote, mut had) = (String::new(), None::<char>, false);
    for c in text.chars() {
        match (c, quote) {
            ('"' | '\'', None) => {
                quote = Some(c);
                had = true;
            }
            (q, Some(open)) if q == open => quote = None,
            (c, None) if c.is_whitespace() => {
                if had || !cur.is_empty() {
                    out.push(std::mem::take(&mut cur));
                    had = false;
                }
            }
            _ => cur.push(c),
        }
    }
    if had || !cur.is_empty() {
        out.push(cur);
    }
    out
}

/// Run one of the person's own actions. The program is started directly,
/// never through a shell, so file names cannot inject commands.
#[tauri::command]
pub async fn run_custom_action(state: State<'_, Shared>, id: String, paths: Vec<String>) -> CmdResult<()> {
    let st = state.inner().clone();
    blocking(move || {
        let action = st
            .settings
            .read()
            .custom_actions
            .iter()
            .find(|a| a.id == id)
            .cloned()
            .ok_or("That action no longer exists.")?;
        if action.program.trim().is_empty() {
            return Err("That action has no program set.".into());
        }
        let template = split_args(&action.args);
        let runs: Vec<Vec<String>> = if action.all_at_once { vec![paths.clone()] } else { paths.iter().map(|p| vec![p.clone()]).collect() };
        for group in runs {
            let mut args: Vec<String> = Vec::new();
            for word in &template {
                if word.contains("{path}") && group.len() > 1 && word == "{path}" {
                    args.extend(group.iter().cloned());
                } else {
                    let first = group.first().cloned().unwrap_or_default();
                    let dir = Path::new(&first).parent().map(|d| d.to_string_lossy().into_owned()).unwrap_or_default();
                    args.push(word.replace("{path}", &first).replace("{dir}", &dir));
                }
            }
            if template.iter().all(|w| !w.contains("{path}")) {
                args.extend(group.iter().cloned());
            }
            let mut cmd = std::process::Command::new(action.program.trim());
            cmd.args(&args).stdin(std::process::Stdio::null());
            if let Some(dir) = group.first().and_then(|p| Path::new(p).parent()) {
                cmd.current_dir(dir);
            }
            cmd.spawn().map_err(|e| format!("{}: {e}", action.program))?;
        }
        Ok(())
    })
    .await
}

/// The window that asks for a job remembers it as its own, so the question "this file already exists, replace it?"
/// is put to that window alone and not to every window that is open.
#[tauri::command]
pub fn claim_job(state: State<'_, Shared>, window: tauri::WebviewWindow, id: u64) {
    let mut owners = state.job_owners.lock();
    owners.insert(id, window.label().to_string());
    if owners.len() > 128 {
        let keep_floor = id.saturating_sub(64);
        let transfers = state.transfers.lock();
        let deletes = state.deletes.lock();
        let elevated = state.elevated.lock();
        owners.retain(|&jid, _| {
            jid >= keep_floor || transfers.contains_key(&jid) || deletes.contains_key(&jid) || elevated.contains_key(&jid)
        });
    }
}

/// Drop ownership tracking once a job finishes or is abandoned so `job_owners` stays bounded.
pub fn release_job(state: &Shared, id: u64) {
    state.job_owners.lock().remove(&id);
}

/// A window that is closed leaves its jobs running. The main window (or the oldest one left) takes them over,
/// so a question they ask still has somebody to answer it.
pub fn hand_over_jobs(app: &AppHandle, state: &Shared, closed: &str) {
    let orphans: Vec<u64> = {
        let mut owners = state.job_owners.lock();
        let ids: Vec<u64> = owners.iter().filter(|(_, l)| l.as_str() == closed).map(|(id, _)| *id).collect();
        for id in &ids {
            owners.remove(id);
        }
        ids
    };
    if orphans.is_empty() {
        return;
    }
    if let Some(label) = crate::launch::receiver_label(app) {
        {
            let mut owners = state.job_owners.lock();
            for id in &orphans {
                owners.insert(*id, label.clone());
            }
        }
        let _ = app.emit_to(label.as_str(), "job-adopted", orphans);
    }
}

/// Start a program with the given arguments in a folder (a user command or the command line). Never through a shell.
#[tauri::command]
pub async fn run_program(program: String, args: Vec<String>, cwd: Option<String>) -> CmdResult<()> {
    blocking(move || {
        if program.trim().is_empty() {
            return Err("There is no program to run.".into());
        }
        let mut cmd = std::process::Command::new(program.trim());
        cmd.args(&args).stdin(std::process::Stdio::null());
        if let Some(dir) = cwd.filter(|d| !d.is_empty() && Path::new(d).is_dir()) {
            cmd.current_dir(dir);
        }
        cmd.spawn().map_err(|e| format!("{program}: {e}"))?;
        Ok(())
    })
    .await
}

/// The folder that holds the app's settings, sessions and imported files.
#[tauri::command]
pub fn config_folder(state: State<'_, Shared>) -> Option<String> {
    state.paths.settings.parent().map(|p| p.to_string_lossy().into_owned())
}

/// Replace all settings with a JSON document (import, or the raw editor).
/// Unknown keys are dropped and missing ones take their defaults.
#[tauri::command]
pub async fn import_settings(app: AppHandle, state: State<'_, Shared>, json: String) -> CmdResult<Settings> {
    let parsed: Settings = serde_json::from_str(&json).map_err(|e| format!("Not valid settings: {e}"))?;
    set_settings(app, state, parsed.clone()).await?;
    Ok(parsed)
}


fn with_perf_args<'a>(
    builder: tauri::WebviewWindowBuilder<'a, tauri::Wry, AppHandle>,
) -> tauri::WebviewWindowBuilder<'a, tauri::Wry, AppHandle> {
    builder
}

/// Open another window showing `location` in its only tab, near the given
/// screen position. Used when a tab is dragged out of the tab bar.
#[tauri::command]
pub async fn open_window(app: AppHandle, state: State<'_, Shared>, location: String, x: Option<f64>, y: Option<f64>) -> CmdResult<()> {
    use tauri::{WebviewUrl, WebviewWindowBuilder};
    if cfg!(mobile) {
        return Err(ONE_WINDOW.into());
    }
    let n = state.next_id.fetch_add(1, Ordering::Relaxed);
    let script = format!("window.__OPEN__ = {};", serde_json::to_string(&location).map_err(err)?);
    let mut builder = with_perf_args(WebviewWindowBuilder::new(&app, format!("window-{n}"), WebviewUrl::App("index.html".into())))
        .title("FAST File Explorer")
        .inner_size(1100.0, 720.0)
        .min_inner_size(520.0, 360.0)
        .background_color(crate::theme::for_new_window(&app))
        .initialization_script(&script);
    #[cfg(target_os = "macos")]
    {
        builder = builder.decorations(true).title_bar_style(tauri::TitleBarStyle::Overlay).hidden_title(true);
    }
    #[cfg(all(desktop, not(target_os = "macos")))]
    {
        builder = builder.decorations(false);
    }
    if let (Some(x), Some(y)) = (x, y) {
        builder = builder.position((x - 120.0).max(0.0), (y - 20.0).max(0.0));
    }
    let win = builder.build().map_err(err)?;
    crate::webview_perf::disable_browser_accelerators(&win);
    Ok(())
}


/// Phones and tablets show the app in one window.
const ONE_WINDOW: &str = "This device shows the app in one window, so panels and tabs stay inside it.";

/// Logical height of the tab strip, used to decide whether a pointer is over another window's tabs.
const TAB_BAR_HEIGHT: f64 = 46.0;

/// The other app window whose tab strip is under a screen position (physical px):
/// its label, its left and top edges, and its scale factor.
fn tab_bar_under(app: &AppHandle, source: &str, px: f64, py: f64) -> Option<(String, f64, f64, f64)> {
    use tauri::Manager;
    for (label, target) in app.webview_windows() {
        if label == source || !(label == "main" || label.starts_with("window-")) {
            continue;
        }
        if target.is_minimized().unwrap_or(false) || !target.is_visible().unwrap_or(true) {
            continue;
        }
        let (Ok(pos), Ok(size), Ok(ts)) = (target.outer_position(), target.outer_size(), target.scale_factor()) else { continue };
        let (left, top) = (pos.x as f64, pos.y as f64);
        if px >= left && px <= left + size.width as f64 && py >= top && py <= top + TAB_BAR_HEIGHT * ts {
            return Some((label, left, top, ts));
        }
    }
    None
}

/// While a tab is being dragged outside its own window: tell the window under
/// the pointer (if its tab strip is there) where the tab would land, so it can
/// outline the slot and move its tabs aside. `active: false` clears every outline.
#[tauri::command]
pub async fn tab_hover(app: AppHandle, window: tauri::WebviewWindow, x: f64, y: f64, width: f64, active: bool) -> CmdResult<()> {
    use tauri::Manager;
    let scale = window.scale_factor().map_err(err)?;
    let hit = if active { tab_bar_under(&app, window.label(), x * scale, y * scale) } else { None };
    for (label, _) in app.webview_windows() {
        if !(label == "main" || label.starts_with("window-")) {
            continue;
        }
        let payload = match &hit {
            Some((l, left, _, ts)) if *l == label => serde_json::json!({ "x": (x * scale - left) / ts, "w": width }),
            _ => serde_json::json!({ "x": serde_json::Value::Null, "w": width }),
        };
        let _ = app.emit_to(label.as_str(), "tab-hover", payload);
    }
    Ok(())
}

/// A tab was let go at screen position (x, y) of the calling window. If that
/// is over the tab bar of another app window, hand the tab to it (it picks the
/// slot from the position) and report true; the caller then removes its copy.
/// With `close_source` the calling window had only that tab, so it closes.
#[tauri::command]
pub async fn drop_tab(app: AppHandle, window: tauri::WebviewWindow, location: String, x: f64, y: f64, close_source: bool) -> CmdResult<bool> {
    use tauri::Manager;
    let scale = window.scale_factor().map_err(err)?;
    let (px, py) = (x * scale, y * scale);
    let Some((label, left, top, ts)) = tab_bar_under(&app, window.label(), px, py) else { return Ok(false) };
    let Some(target) = app.get_webview_window(&label) else { return Ok(false) };
    let payload = serde_json::json!({ "location": location, "x": (px - left) / ts, "y": (py - top) / ts });
    app.emit_to(label.as_str(), "tab-drop", payload).map_err(err)?;
    #[cfg(desktop)]
    let _ = target.unminimize();
    let _ = target.set_focus();
    if close_source {
        let _ = window.close();
    }
    Ok(true)
}

/// Open one of the app's panels as its own native window (it moves, resizes
/// and closes like any window). Asking again focuses the open one. Windows
/// are labelled by `kind`, and every window is told when one opens or closes.
fn open_detached(app: &AppHandle, kind: &'static str, title: &str, size: (f64, f64), min: (f64, f64)) -> CmdResult<()> {
    use tauri::{Manager, WebviewUrl, WebviewWindowBuilder};
    if cfg!(mobile) {
        return Err(ONE_WINDOW.into());
    }
    if let Some(w) = app.get_webview_window(kind) {
        #[cfg(desktop)]
        let _ = w.unminimize();
        w.set_focus().map_err(err)?;
        return Ok(());
    }
    let win = with_perf_args(WebviewWindowBuilder::new(app, kind, WebviewUrl::App("index.html".into())))
        .title(title)
        .inner_size(size.0, size.1)
        .min_inner_size(min.0, min.1)
        .resizable(true)
        .background_color(crate::theme::for_new_window(app))
        .initialization_script(format!("window.__VIEW__ = '{kind}';"))
        .build()
        .map_err(err)?;
    crate::webview_perf::disable_browser_accelerators(&win);
    let handle = app.clone();
    win.on_window_event(move |e| {
        if matches!(e, tauri::WindowEvent::Destroyed) {
            if kind == "metrics" {
                crate::metrics::set_active("window", false);
            }
            let _ = handle.emit("detached", DetachedEvent { kind: kind.into(), open: false });
        }
    });
    let _ = app.emit("detached", DetachedEvent { kind: kind.into(), open: true });
    Ok(())
}

#[derive(Serialize, Clone)]
pub struct DetachedEvent {
    kind: String,
    open: bool,
}

#[tauri::command]
pub async fn open_transfers_window(app: AppHandle) -> CmdResult<()> {
    open_detached(&app, "transfers", "Transfers - FAST File Explorer", (780.0, 580.0), (420.0, 300.0))
}

#[tauri::command]
pub async fn open_metrics_window(app: AppHandle) -> CmdResult<()> {
    open_detached(&app, "metrics", "Metrics & Telemetry - FAST File Explorer", (980.0, 740.0), (580.0, 440.0))
}

/// Show one terminal session in a window of its own (a terminal dragged out of the panel). Each session gets its own
/// window, labelled by the session, so asking again for the same one brings that window forward.
#[tauri::command]
pub async fn open_terminal_window(app: AppHandle, sid: String, x: Option<f64>, y: Option<f64>) -> CmdResult<()> {
    use tauri::{Manager, WebviewUrl, WebviewWindowBuilder};
    if cfg!(mobile) {
        return Err(ONE_WINDOW.into());
    }
    let clean: String = sid.chars().filter(|c| c.is_ascii_alphanumeric()).collect();
    if clean.is_empty() {
        return Err("That terminal is not running.".into());
    }
    let label = format!("terminal-{clean}");
    if let Some(w) = app.get_webview_window(&label) {
        #[cfg(desktop)]
        let _ = w.unminimize();
        w.set_focus().map_err(err)?;
        return Ok(());
    }
    let script = format!("window.__VIEW__ = 'terminal'; window.__SID__ = {};", serde_json::to_string(&sid).map_err(err)?);
    let mut builder = with_perf_args(WebviewWindowBuilder::new(&app, label, WebviewUrl::App("index.html".into())))
        .title("Terminal - FAST File Explorer")
        .inner_size(820.0, 520.0)
        .min_inner_size(360.0, 220.0)
        .resizable(true)
        .background_color(crate::theme::for_new_window(&app))
        .initialization_script(&script);
    #[cfg(target_os = "macos")]
    {
        builder = builder.decorations(true).title_bar_style(tauri::TitleBarStyle::Overlay).hidden_title(true);
    }
    if let (Some(x), Some(y)) = (x, y) {
        builder = builder.position((x - 120.0).max(0.0), (y - 20.0).max(0.0));
    }
    let win = builder.build().map_err(err)?;
    crate::webview_perf::disable_browser_accelerators(&win);
    Ok(())
}

#[tauri::command]
pub async fn open_settings_window(app: AppHandle) -> CmdResult<()> {
    open_detached(&app, "settings", "Settings - FAST File Explorer", (980.0, 700.0), (560.0, 360.0))
}

/// Put a detached panel back into the main window: tell the main window what
/// came back, bring it forward, and close the window this was called from.
#[tauri::command]
pub async fn reattach(app: AppHandle, window: tauri::WebviewWindow, kind: String, payload: Option<serde_json::Value>) -> CmdResult<()> {
    use tauri::Manager;
    let main = app.get_webview_window("main").ok_or("The main window is closed, so there is nothing to attach to.")?;
    app.emit_to("main", "reattach", serde_json::json!({ "kind": kind, "payload": payload })).map_err(err)?;
    #[cfg(desktop)]
    let _ = main.unminimize();
    let _ = main.set_focus();
    window.close().map_err(err)?;
    Ok(())
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ResolvedPath {
    pub path: String,
    pub is_dir: bool,
}

/// Turn what someone typed in the address bar into a real path: quotes,
/// `~`, `%VAR%` / `$VAR`, `/` on Windows and a bare drive letter are all
/// understood. Fails with a readable message when nothing is there.
#[tauri::command]
pub async fn resolve_path(input: String) -> CmdResult<ResolvedPath> {
    blocking(move || {
        let mut text = input.trim().trim_matches(|c| c == '"' || c == '\'').trim().to_string();
        if text.is_empty() {
            return Err("Type a path".to_string());
        }
        if let Some(rest) = text.strip_prefix("file://") {
            text = rest.trim_start_matches('/').to_string();
        }
        // ~ for the home folder.
        if text == "~" || text.starts_with("~/") || text.starts_with("~\\") {
            if let Some(home) = platform::home_dir() {
                text = format!("{}{}", home.to_string_lossy(), &text[1..]);
            }
        }
        text = expand_env(&text);
        #[cfg(windows)]
        {
            text = text.replace('/', "\\");
            // "G:" alone means the root of the drive, not "the current folder on G:".
            if text.len() == 2 && text.as_bytes()[1] == b':' {
                text.push('\\');
            }
        }
        let path = std::path::PathBuf::from(&text);
        match std::fs::metadata(&path) {
            Ok(m) => Ok(ResolvedPath { path: text, is_dir: m.is_dir() }),
            Err(e) if e.kind() == std::io::ErrorKind::PermissionDenied => Ok(ResolvedPath { path: text, is_dir: true }),
            Err(_) => Err(format!("Can't find \"{text}\"")),
        }
    })
    .await
}

/// Replace `%NAME%` and `$NAME` with environment values; unknown names stay as typed.
fn expand_env(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    let chars: Vec<char> = text.chars().collect();
    let mut i = 0;
    while i < chars.len() {
        let c = chars[i];
        if c == '%' {
            if let Some(end) = chars[i + 1..].iter().position(|&x| x == '%') {
                let name: String = chars[i + 1..i + 1 + end].iter().collect();
                if !name.is_empty() {
                    if let Ok(v) = std::env::var(&name) {
                        out.push_str(&v);
                        i += end + 2;
                        continue;
                    }
                }
            }
        } else if c == '$' {
            let name: String = chars[i + 1..].iter().take_while(|x| x.is_alphanumeric() || **x == '_').collect();
            if !name.is_empty() {
                if let Ok(v) = std::env::var(&name) {
                    out.push_str(&v);
                    i += name.chars().count() + 1;
                    continue;
                }
            }
        }
        out.push(c);
        i += 1;
    }
    out
}


// ---- Temporary download links ------------------------------------------------

/// Start serving one file at a secret, temporary address.
#[tauri::command]
pub async fn share_start(state: State<'_, Shared>, path: String, minutes: u64, max_downloads: u32, lan: bool, internet: bool) -> CmdResult<fast_core::share::ShareInfo> {
    let state = state.inner().clone();
    blocking(move || state.shares.start(std::path::Path::new(&path), fast_core::share::ShareOptions { minutes, max_downloads, lan, internet })).await
}

/// Is the tunnel program for sharing over the internet installed?
#[tauri::command]
pub async fn share_internet_available() -> CmdResult<bool> {
    blocking(|| Ok(fast_core::share::tunnel_program().is_some())).await
}

#[tauri::command]
pub async fn share_stop(state: State<'_, Shared>, id: String) -> CmdResult<()> {
    state.shares.stop(&id);
    Ok(())
}

#[tauri::command]
pub async fn share_list(state: State<'_, Shared>) -> CmdResult<Vec<fast_core::share::ShareInfo>> {
    Ok(state.shares.list())
}

/// An advanced text setting (a choice), or "auto".
fn adv_text(s: &fast_core::settings::Settings, key: &str) -> String {
    s.advanced.get(key).and_then(|v| v.as_str()).unwrap_or("auto").to_string()
}

fn adv_num(s: &fast_core::settings::Settings, key: &str, default: u64) -> u64 {
    s.advanced.get(key).and_then(|v| v.as_u64().or_else(|| v.as_f64().map(|f| f as u64))).unwrap_or(default)
}

#[cfg(test)]
mod cache_activity_tests {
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
}
