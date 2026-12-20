//! Two-tier folder listing cache:
//! - Tier 1 (RAM): fast bounded LRU + configurable freshness TTL ("how many folders back" / "how long fresh").
//! - Tier 2 (Disk): persistent bincode listing files in `cache/listings/` so reopening folders or restarting
//!   the app loads listings immediately while validating changes in the background.

use crate::drives::{Drive, Media};
use crate::entry::FileEntry;
use crate::remote;
use crate::{CoreError, Result};
use serde::{Deserialize, Serialize};
use std::collections::HashMap;
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::Arc;

const DISK_VERSION: u32 = 1;

#[derive(Serialize, Deserialize, Clone, Copy, Debug, PartialEq, Eq)]
#[repr(u8)]
pub enum SourceKind {
    Local = 0,
    Network = 1,
    Server = 2,
    Mobile = 3,
}

impl SourceKind {
    fn from_u8(v: u8) -> Self {
        match v {
            1 => SourceKind::Network,
            2 => SourceKind::Server,
            3 => SourceKind::Mobile,
            _ => SourceKind::Local,
        }
    }
}

/// Classify a path/URI so cache policy toggles can govern local, network, server, and mobile sources.
pub fn source_kind(path: &str, drives: &[Drive]) -> SourceKind {
    let trimmed = path.trim();
    if trimmed.starts_with("mtp://") {
        return SourceKind::Mobile;
    }
    if remote::is_remote(trimmed) {
        return SourceKind::Server;
    }
    if trimmed.starts_with("\\\\") || trimmed.starts_with("//") {
        return SourceKind::Network;
    }
    if drives
        .iter()
        .any(|d| d.media == Media::Network && crate::cachepolicy::is_under(Path::new(trimmed), &d.mount))
    {
        return SourceKind::Network;
    }
    SourceKind::Local
}

/// Canonical cache key preserving `/` on URLs while normalizing local folder separators and case on Windows/macOS.
pub fn norm_key(path: &str) -> String {
    let p = path.trim();
    if remote::is_remote(p) {
        return p.trim_end_matches('/').to_string();
    }
    let replaced = p.replace('\\', "/");
    let stripped = replaced.trim_end_matches('/');
    let base = if stripped.is_empty() {
        "/"
    } else if stripped.len() == 2 && stripped.as_bytes()[1] == b':' {
        // Keep drive roots distinct from bare drive letters if needed.
        stripped
    } else {
        stripped
    };
    if cfg!(any(windows, target_os = "macos")) {
        base.to_lowercase()
    } else {
        base.to_string()
    }
}

/// Number of folder levels `target` is down from `root` (0 = same folder,
/// 1 = direct child or immediate parent, etc.), or `None` when outside `root`'s window.
pub fn dir_depth_from(root: &str, target: &str) -> Option<usize> {
    let r = norm_key(root);
    let t = norm_key(target);
    if r.is_empty() || t.is_empty() {
        return None;
    }
    if t == r {
        return Some(0);
    }
    if let Some(rest) = t.strip_prefix(&r).filter(|s| s.starts_with('/') || r.ends_with('/')) {
        let trimmed = rest.trim_start_matches('/');
        if trimmed.is_empty() {
            return Some(0);
        }
        return Some(trimmed.split('/').filter(|s| !s.is_empty()).count());
    }
    if let Some(rest) = r.strip_prefix(&t).filter(|s| s.starts_with('/') || t.ends_with('/')) {
        let up = rest.trim_start_matches('/').split('/').filter(|s| !s.is_empty()).count();
        if up <= 1 {
            return Some(1);
        }
    }
    None
}

/// Whether `target` lies inside the `max_depth` memory-caching window around `active_root`.
/// Outside this window, directories skip RAM and write straight to disk.
pub fn within_memory_window(active_root: Option<&str>, target: &str, max_depth: usize) -> bool {
    let Some(root) = active_root else { return true };
    match dir_depth_from(root, target) {
        Some(d) => d <= max_depth,
        None => false,
    }
}

fn disk_file(dir: &Path, key: &str, show_hidden: bool) -> PathBuf {
    let mut h: u64 = 0xcbf29ce484222325;
    for b in key.bytes() {
        h ^= b as u64;
        h = h.wrapping_mul(0x100000001b3);
    }
    h ^= u64::from(show_hidden);
    h = h.wrapping_mul(0x100000001b3);
    dir.join(format!("{h:016x}.bin"))
}

#[derive(Clone)]
struct RamEntry {
    display_path: String,
    entries: Arc<Vec<FileEntry>>,
    approx_bytes: usize,
    show_hidden: bool,
    cached_at_secs: u64,
    stamp: u64,
    priority: f64,
}

fn estimate_entry_bytes(entries: &[FileEntry]) -> usize {
    let n = entries.len();
    let items: usize = if n > 4_096 {
        let step = (n / 256).max(1);
        let (mut sum, mut count) = (0usize, 0usize);
        let mut i = 0;
        while i < n {
            let e = &entries[i];
            sum += std::mem::size_of_val(e) + e.name.len() + 32;
            count += 1;
            i += step;
        }
        (sum / count.max(1)).saturating_mul(n)
    } else {
        entries
            .iter()
            .map(|e| std::mem::size_of_val(e) + e.name.len() + 32)
            .sum()
    };
    items + std::mem::size_of::<RamEntry>() + 64
}

#[derive(Serialize, Deserialize)]
struct DiskListing {
    version: u32,
    key: String,
    display_path: String,
    show_hidden: bool,
    saved_at_secs: u64,
    source: u8,
    entries: Vec<FileEntry>,
}

#[derive(Clone)]
pub struct DiskFlushItem {
    pub key: String,
    pub display_path: String,
    pub show_hidden: bool,
    pub saved_at_secs: u64,
    pub source: SourceKind,
    pub entries: Arc<Vec<FileEntry>>,
}

pub struct FolderCache {
    ram: HashMap<String, RamEntry>,
    dirty: HashMap<String, DiskFlushItem>,
    clock: u64,
    current_ram_bytes: usize,
    pub max_dirs: usize,
    pub max_ram_bytes: usize,
    pub ttl_secs: u64,
    pub disk_dir: Option<PathBuf>,
    pub disk_enabled: bool,
    pub disk_max_bytes: u64,
}

impl FolderCache {
    pub fn new(
        max_dirs: usize,
        ttl_secs: u64,
        disk_dir: Option<PathBuf>,
        disk_enabled: bool,
        disk_max_mb: usize,
    ) -> Self {
        Self {
            ram: HashMap::new(),
            dirty: HashMap::new(),
            clock: 0,
            current_ram_bytes: 0,
            max_dirs,
            max_ram_bytes: 0,
            ttl_secs: ttl_secs.max(5),
            disk_dir,
            disk_enabled,
            disk_max_bytes: if disk_max_mb == 0 { u64::MAX } else { (disk_max_mb as u64) * 1024 * 1024 },
        }
    }

    pub fn configure(&mut self, max_dirs: usize, ttl_secs: u64, disk_enabled: bool, disk_max_mb: usize) {
        self.ttl_secs = ttl_secs.max(5);
        self.disk_enabled = disk_enabled;
        self.disk_max_bytes = if disk_max_mb == 0 { u64::MAX } else { (disk_max_mb as u64) * 1024 * 1024 };
        self.set_capacity(max_dirs);
    }

    pub fn set_ram_budget_bytes(&mut self, max_bytes: usize) {
        self.max_ram_bytes = max_bytes;
        self.trim_ram(self.max_dirs);
    }

    pub fn with_ram_budget_bytes(mut self, max_bytes: usize) -> Self {
        self.max_ram_bytes = max_bytes;
        self.trim_ram(self.max_dirs);
        self
    }

    pub fn set_capacity(&mut self, capacity: usize) {
        self.max_dirs = capacity;
        self.trim_ram(capacity);
    }

    fn needs_trim(&self, max_dirs: usize) -> bool {
        self.ram.len() > max_dirs || (self.max_ram_bytes > 0 && self.current_ram_bytes > self.max_ram_bytes)
    }

    fn remove_ram_key(&mut self, key: &str) {
        if let Some(old) = self.ram.remove(key) {
            self.current_ram_bytes = self.current_ram_bytes.saturating_sub(old.approx_bytes);
        }
    }

    pub fn trim_ram(&mut self, max_dirs: usize) {
        if max_dirs == 0 {
            self.clear_ram();
            return;
        }
        while self.needs_trim(max_dirs) {
            let Some(oldest) = self.ram.iter().min_by_key(|(_, e)| e.stamp).map(|(k, _)| k.clone()) else {
                break;
            };
            self.remove_ram_key(&oldest);
        }
    }

    /// Evict lowest-retention RAM entries using both recency and a predictive access score.
    pub fn trim_ram_with_scores<F: Fn(&str) -> f64>(&mut self, max_dirs: usize, score_fn: F) {
        if max_dirs == 0 {
            self.clear_ram();
            return;
        }
        let clock = self.clock.max(1) as f64;
        while self.needs_trim(max_dirs) {
            let over_bytes = self.max_ram_bytes > 0 && self.current_ram_bytes > self.max_ram_bytes;
            let Some(drop_key) = self
                .ram
                .iter()
                .map(|(k, e)| {
                    let recency = (e.stamp as f64) / clock;
                    let pred = score_fn(&e.display_path).max(e.priority).max(0.0);
                    let byte_cost = if over_bytes {
                        ((e.approx_bytes as f64) / 65_536.0).ln_1p() * 0.08
                    } else {
                        0.0
                    };
                    let retention = recency * 0.35 + (pred / (1.0 + pred)) * 0.65 - byte_cost;
                    (k, retention, e.stamp)
                })
                .min_by(|a, b| {
                    a.1.partial_cmp(&b.1)
                        .unwrap_or(std::cmp::Ordering::Equal)
                        .then_with(|| a.2.cmp(&b.2))
                })
                .map(|(k, _, _)| k.clone())
            else {
                break;
            };
            self.remove_ram_key(&drop_key);
        }
    }

    /// Look up in Tier 1 RAM. Returns `(entries, is_fresh_within_ttl)`.
    /// Even expired entries are returned so UI renders immediately while revalidating in background.
    pub fn get_ram(&mut self, path: &Path, show_hidden: bool, now_secs: u64) -> Option<(Arc<Vec<FileEntry>>, bool)> {
        let k = norm_key(&path.to_string_lossy());
        self.clock += 1;
        let clock = self.clock;
        let entry = self.ram.get_mut(&k)?;
        if entry.show_hidden != show_hidden {
            return None;
        }
        entry.stamp = clock;
        let fresh = now_secs.saturating_sub(entry.cached_at_secs) < self.ttl_secs;
        Some((entry.entries.clone(), fresh))
    }

    /// Backwards-compatible helper used by callers that only pass `(path, show_hidden)`.
    pub fn get(&mut self, path: &Path, show_hidden: bool) -> Option<Arc<Vec<FileEntry>>> {
        let now = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|d| d.as_secs())
            .unwrap_or(0);
        self.get_ram(path, show_hidden, now).map(|(e, _)| e)
    }

    pub fn contains(&self, path: &Path) -> bool {
        let k = norm_key(&path.to_string_lossy());
        self.ram.contains_key(&k)
    }

    /// Non-mutating lookup of cached entries without advancing LRU clocks.
    pub fn peek_ram(&self, path: &Path) -> Option<Arc<Vec<FileEntry>>> {
        let k = norm_key(&path.to_string_lossy());
        self.ram.get(&k).map(|e| e.entries.clone())
    }

    pub fn put_with(
        &mut self,
        path: &str,
        entries: Arc<Vec<FileEntry>>,
        show_hidden: bool,
        source: SourceKind,
        now_secs: u64,
        mark_dirty: bool,
    ) {
        self.put_with_priority(path, entries, show_hidden, source, now_secs, mark_dirty, 0.0);
    }

    #[allow(clippy::too_many_arguments)]
    pub fn put_with_priority(
        &mut self,
        path: &str,
        entries: Arc<Vec<FileEntry>>,
        show_hidden: bool,
        source: SourceKind,
        now_secs: u64,
        mark_dirty: bool,
        priority: f64,
    ) {
        self.put_with_policy(path, entries, show_hidden, source, now_secs, mark_dirty, priority, true);
    }

    /// Store a directory listing with explicit RAM policy. When `allow_ram` is false (outside the
    /// `cache.memoryDepth` window), memory is skipped completely and the listing is queued only for disk.
    #[allow(clippy::too_many_arguments)]
    pub fn put_with_policy(
        &mut self,
        path: &str,
        entries: Arc<Vec<FileEntry>>,
        show_hidden: bool,
        source: SourceKind,
        now_secs: u64,
        mark_dirty: bool,
        priority: f64,
        allow_ram: bool,
    ) {
        let k = norm_key(path);
        let approx_bytes = estimate_entry_bytes(&entries);
        let fits_ram = allow_ram && self.max_dirs > 0 && (self.max_ram_bytes == 0 || approx_bytes <= self.max_ram_bytes);
        if fits_ram {
            self.clock += 1;
            if let Some(prev) = self.ram.insert(
                k.clone(),
                RamEntry {
                    display_path: path.to_string(),
                    entries: entries.clone(),
                    approx_bytes,
                    show_hidden,
                    cached_at_secs: now_secs,
                    stamp: self.clock,
                    priority,
                },
            ) {
                self.current_ram_bytes = self.current_ram_bytes.saturating_sub(prev.approx_bytes);
            }
            self.current_ram_bytes = self.current_ram_bytes.saturating_add(approx_bytes);
            if priority > 0.0 || self.ram.values().any(|e| e.priority > 0.0) {
                self.trim_ram_with_scores(self.max_dirs, |_| 0.0);
            } else {
                self.trim_ram(self.max_dirs);
            }
        } else if self.ram.contains_key(&k) {
            self.remove_ram_key(&k);
        }
        if mark_dirty && self.disk_enabled && self.disk_dir.is_some() {
            self.dirty.insert(
                k.clone(),
                DiskFlushItem {
                    key: k,
                    display_path: path.to_string(),
                    show_hidden,
                    saved_at_secs: now_secs,
                    source,
                    entries,
                },
            );
            // Bound pending dirty queue so it never accumulates unbounded Arc<Vec<FileEntry>> clones in RAM.
            const MAX_DIRTY_ITEMS: usize = 128;
            if self.dirty.len() > MAX_DIRTY_ITEMS {
                if let Some(oldest_k) = self
                    .dirty
                    .iter()
                    .min_by_key(|(_, v)| v.saved_at_secs)
                    .map(|(dk, _)| dk.clone())
                {
                    self.dirty.remove(&oldest_k);
                }
            }
        }
    }

    pub fn put(&mut self, path: PathBuf, entries: Arc<Vec<FileEntry>>, show_hidden: bool) {
        let now = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|d| d.as_secs())
            .unwrap_or(0);
        self.put_with(&path.to_string_lossy(), entries, show_hidden, SourceKind::Local, now, true);
    }

    pub fn take_dirty(&mut self, max_batch: usize) -> Vec<DiskFlushItem> {
        let take = max_batch.max(1);
        let keys: Vec<String> = self.dirty.keys().take(take).cloned().collect();
        keys.into_iter().filter_map(|k| self.dirty.remove(&k)).collect()
    }

    pub fn take_all_dirty(&mut self) -> Vec<DiskFlushItem> {
        self.dirty.drain().map(|(_, v)| v).collect()
    }

    /// Evict RAM entries beyond `max_depth` layers from `active_roots` first, keeping the immediate
    /// frontier warm in RAM while leaving everything safely cached on disk.
    pub fn trim_ram_with_frontier<F: Fn(&str) -> f64>(
        &mut self,
        max_dirs: usize,
        active_roots: &[String],
        max_depth: usize,
        score_fn: F,
    ) {
        let norm_roots: Vec<String> = active_roots.iter().map(|r| norm_key(r)).collect();
        self.trim_ram_with_scores(max_dirs, |path| {
            let base = score_fn(path);
            let Some(depth) = depth_from_any_norm_root(&norm_key(path), &norm_roots) else {
                return base;
            };
            if depth <= max_depth {
                base + 100.0 / (depth as f64 + 1.0)
            } else {
                base - (depth - max_depth) as f64 * 10.0
            }
        });
    }

    pub fn dirty_len(&self) -> usize {
        self.dirty.len()
    }

    pub fn invalidate(&mut self, path: &Path) {
        let k = norm_key(&path.to_string_lossy());
        self.remove_ram_key(&k);
        self.dirty.remove(&k);
        if let Some(dir) = &self.disk_dir {
            let _ = fs::remove_file(disk_file(dir, &k, false));
            let _ = fs::remove_file(disk_file(dir, &k, true));
        }
    }

    /// Remove in-memory + dirty listings under `root`, returning `(removed, disk_dir_and_rule)` so
    /// callers can prune Tier-2 `.bin` files outside any mutex lock.
    pub fn remove_under_ram(&mut self, root: &Path) -> (usize, Option<(PathBuf, String)>) {
        let rule = root.to_string_lossy().into_owned();
        let before = self.ram.len();
        self.ram.retain(|_, e| !crate::cachepolicy::is_under(Path::new(&e.display_path), &rule));
        self.current_ram_bytes = self.ram.values().map(|e| e.approx_bytes).sum();
        self.dirty.retain(|_, e| !crate::cachepolicy::is_under(Path::new(&e.display_path), &rule));
        let disk = self.disk_dir.as_ref().map(|d| (d.clone(), rule));
        (before - self.ram.len(), disk)
    }

    pub fn remove_under(&mut self, root: &Path) -> usize {
        let (removed, disk) = self.remove_under_ram(root);
        if let Some((dir, rule)) = disk {
            prune_disk_under(&dir, &[rule]);
        }
        removed
    }

    /// Snapshot pending disk flush location and clear RAM + dirty entries so callers can delete `dir` lock-free.
    pub fn clear_ram_and_take_disk_dir(&mut self) -> Option<PathBuf> {
        self.ram.clear();
        self.current_ram_bytes = 0;
        self.dirty.clear();
        self.disk_dir.clone()
    }

    /// Clear Tier 1 RAM only (never wipes persistent Tier 2 disk cache).
    pub fn clear_ram(&mut self) {
        self.ram.clear();
        self.ram.shrink_to_fit();
        self.current_ram_bytes = 0;
    }

    /// Clear both Tier 1 RAM and Tier 2 disk cache (explicit user Clear Cache).
    pub fn clear(&mut self) {
        self.ram.clear();
        self.current_ram_bytes = 0;
        self.dirty.clear();
        if let Some(dir) = &self.disk_dir {
            let _ = fs::remove_dir_all(dir);
        }
    }

    pub fn len(&self) -> usize {
        self.ram.len()
    }

    pub fn is_empty(&self) -> bool {
        self.ram.is_empty()
    }

    pub fn dirty_bytes(&self) -> usize {
        self.dirty
            .values()
            .map(|item| item.key.len() + item.display_path.len() + estimate_entry_bytes(&item.entries))
            .sum()
    }

    pub fn memory_bytes(&self) -> usize {
        self.current_ram_bytes.saturating_add(self.dirty_bytes())
    }

    /// Lightweight in-memory stats for listings under `root`:
    /// `(dir_folders, dir_ram_bytes, total_ram_folders, total_ram_bytes, listed_child_items)`.
    pub fn ram_stats_under(&self, root: &Path) -> (usize, u64, usize, u64, usize) {
        let rule = root.to_string_lossy().into_owned();
        let (mut dir_count, mut dir_bytes, mut children) = (0usize, 0u64, 0usize);
        for e in self.ram.values() {
            if crate::cachepolicy::is_under(Path::new(&e.display_path), &rule) {
                dir_count += 1;
                dir_bytes += e.approx_bytes as u64;
                children += e.entries.len();
            }
        }
        (dir_count, dir_bytes, self.ram.len(), self.current_ram_bytes as u64, children)
    }
}

/// Remove persisted Tier-2 listing `.bin` files whose `display_path` lies under any of `rules` without holding locks.
pub fn prune_disk_under(dir: &Path, rules: &[String]) {
    if rules.is_empty() {
        return;
    }
    let Ok(rd) = fs::read_dir(dir) else {
        return;
    };
    for de in rd.filter_map(|e| e.ok()) {
        let fp = de.path();
        if fp.extension().is_none_or(|x| x != "bin") {
            continue;
        }
        if let Some(dl) = fs::read(&fp).ok().and_then(|b| bincode::deserialize::<DiskListing>(&b).ok()) {
            if rules.iter().any(|rule| crate::cachepolicy::is_under(Path::new(&dl.display_path), rule)) {
                let _ = fs::remove_file(fp);
            }
        }
    }
}

/// Compute directory layer distance from any normalized `active_roots` (0 = same dir, 1 = child or immediate parent).
pub fn depth_from_any_norm_root(norm_path: &str, norm_roots: &[String]) -> Option<usize> {
    let mut best: Option<usize> = None;
    for root in norm_roots {
        if root.is_empty() {
            continue;
        }
        if norm_path == root {
            return Some(0);
        }
        let d = if root == "/" {
            let segs = norm_path.trim_start_matches('/').split('/').filter(|s| !s.is_empty()).count();
            Some(segs)
        } else if let Some(rest) = norm_path.strip_prefix(root).and_then(|r| r.strip_prefix('/')) {
            let segs = rest.split('/').filter(|s| !s.is_empty()).count();
            Some(segs)
        } else if let Some(rest) = root.strip_prefix(norm_path).and_then(|r| r.strip_prefix('/')) {
            let up = rest.split('/').filter(|s| !s.is_empty()).count();
            if up <= 1 { Some(1) } else { None }
        } else if norm_path == "/" && !root.trim_start_matches('/').contains('/') {
            Some(1)
        } else {
            None
        };
        if let Some(depth) = d {
            best = Some(best.map_or(depth, |b| b.min(depth)));
        }
    }
    best
}

/// Lock-free Tier 2 disk read: loads cached listing from disk if present and matching `show_hidden`.
pub fn read_disk_entry(
    disk_dir: &Path,
    path: &str,
    show_hidden: bool,
    ttl_secs: u64,
    now_secs: u64,
) -> Option<(Arc<Vec<FileEntry>>, SourceKind, u64, bool)> {
    let k = norm_key(path);
    let file = disk_file(disk_dir, &k, show_hidden);
    let bytes = fs::read(file).ok()?;
    let dl: DiskListing = bincode::deserialize(&bytes).ok()?;
    if dl.version != DISK_VERSION || dl.key != k || dl.show_hidden != show_hidden {
        return None;
    }
    let fresh = now_secs.saturating_sub(dl.saved_at_secs) < ttl_secs.max(5);
    Some((Arc::new(dl.entries), SourceKind::from_u8(dl.source), dl.saved_at_secs, fresh))
}

/// Lock-free Tier 2 disk flush: writes pending dirty listings atomically and trims oldest disk files past `max_bytes`.
pub fn flush_items_to_disk(disk_dir: &Path, items: &[DiskFlushItem], max_bytes: u64) -> Result<()> {
    if items.is_empty() {
        return Ok(());
    }
    fs::create_dir_all(disk_dir).map_err(|e| CoreError::io(disk_dir, e))?;
    for item in items {
        let dl = DiskListing {
            version: DISK_VERSION,
            key: item.key.clone(),
            display_path: item.display_path.clone(),
            show_hidden: item.show_hidden,
            saved_at_secs: item.saved_at_secs,
            source: item.source as u8,
            entries: (*item.entries).clone(),
        };
        if let Ok(bytes) = bincode::serialize(&dl) {
            let file = disk_file(disk_dir, &item.key, item.show_hidden);
            let tmp = file.with_extension("tmp");
            if fs::write(&tmp, &bytes).is_ok() {
                let _ = fs::rename(&tmp, &file);
            }
        }
    }
    trim_disk_dir(disk_dir, max_bytes);
    Ok(())
}

pub fn trim_disk_dir(disk_dir: &Path, max_bytes: u64) {
    if max_bytes == u64::MAX {
        return;
    }
    let Ok(rd) = fs::read_dir(disk_dir) else { return };
    let mut files: Vec<(std::time::SystemTime, u64, PathBuf)> = rd
        .filter_map(|e| e.ok())
        .filter(|e| e.path().extension().is_some_and(|x| x == "bin"))
        .filter_map(|e| {
            let m = e.metadata().ok()?;
            Some((m.modified().ok()?, m.len(), e.path()))
        })
        .collect();
    files.sort_by_key(|f| std::cmp::Reverse(f.0));
    let mut total = 0u64;
    for (_, len, path) in files {
        total = total.saturating_add(len);
        if total > max_bytes {
            let _ = fs::remove_file(path);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn mk_entry(name: &str, size: u64) -> FileEntry {
        FileEntry {
            name: name.into(),
            is_dir: false,
            is_symlink: false,
            is_hidden: false,
            size,
            modified: Some(1234),
            created: None,
        }
    }

    #[test]
    fn ram_lru_and_ttl_behave_cleanly() {
        let mut fc = FolderCache::new(2, 60, None, false, 0);
        let e1 = Arc::new(vec![mk_entry("a.txt", 10)]);
        let e2 = Arc::new(vec![mk_entry("b.txt", 20)]);
        let e3 = Arc::new(vec![mk_entry("c.txt", 30)]);

        fc.put_with("/d/1", e1, false, SourceKind::Local, 100, false);
        fc.put_with("/d/2", e2, false, SourceKind::Local, 100, false);
        // Touch /d/1 so /d/2 becomes LRU.
        let (got, fresh) = fc.get_ram(Path::new("/d/1"), false, 120).unwrap();
        assert!(fresh);
        assert_eq!(got[0].name, "a.txt");

        // Adding /d/3 evicts /d/2.
        fc.put_with("/d/3", e3, false, SourceKind::Local, 120, false);
        assert!(fc.get_ram(Path::new("/d/2"), false, 120).is_none());

        // After TTL passes, entry is still returned for instant render, marked stale (`fresh == false`).
        let (got_stale, fresh_late) = fc.get_ram(Path::new("/d/1"), false, 200).unwrap();
        assert!(!fresh_late);
        assert_eq!(got_stale[0].name, "a.txt");
    }

    #[test]
    fn tier2_disk_persists_across_restarts_and_survives_clear_ram() {
        let dir = tempfile::tempdir().unwrap();
        let disk_dir = dir.path().join("listings");
        let entries = Arc::new(vec![mk_entry("photo.jpg", 42)]);
        {
            let mut fc = FolderCache::new(16, 300, Some(disk_dir.clone()), true, 64);
            fc.put_with("sftp://user@host/pics", entries, false, SourceKind::Server, 1000, true);
            let dirty = fc.take_dirty(10);
            assert_eq!(dirty.len(), 1);
            flush_items_to_disk(&disk_dir, &dirty, 64 * 1024 * 1024).unwrap();
            fc.clear_ram();
            assert_eq!(fc.len(), 0);
        }
        // Reload from disk in a fresh cache instance.
        let (loaded, source, saved_at, fresh) = read_disk_entry(&disk_dir, "sftp://user@host/pics/", false, 300, 1100).unwrap();
        assert!(fresh);
        assert_eq!(source, SourceKind::Server);
        assert_eq!(saved_at, 1000);
        assert_eq!(loaded[0].name, "photo.jpg");
    }

    #[test]
    fn classifies_source_kinds_and_removes_under() {
        let drives = vec![Drive {
            name: "NAS".into(),
            mount: "Z:\\".into(),
            total: 1,
            available: 1,
            fs: "SMB".into(),
            media: Media::Network,
            online: true,
            read_only: false,
            remote: Some("\\\\nas\\share".into()),
            removable: false,
        }];
        assert_eq!(source_kind("mtp://Phone/DCIM", &drives), SourceKind::Mobile);
        assert_eq!(source_kind("sftp://h/a", &drives), SourceKind::Server);
        assert_eq!(source_kind("\\\\nas\\share", &drives), SourceKind::Network);
        assert_eq!(source_kind("Z:\\", &drives), SourceKind::Network);
        assert_eq!(source_kind("Z:\\movies", &drives), SourceKind::Network);
        assert_eq!(source_kind("C:\\Users", &drives), SourceKind::Local);

        let dir = tempfile::tempdir().unwrap();
        let disk_dir = dir.path().join("listings");
        let mut fc = FolderCache::new(8, 300, Some(disk_dir.clone()), true, 64);
        let e = Arc::new(vec![mk_entry("x", 1)]);
        fc.put_with("Z:\\", e.clone(), false, SourceKind::Network, 10, true);
        fc.put_with("/keep/a", e.clone(), false, SourceKind::Local, 10, true);
        fc.put_with("/drop/sub", e, false, SourceKind::Local, 10, true);
        let dirty = fc.take_dirty(10);
        flush_items_to_disk(&disk_dir, &dirty, 64 * 1024 * 1024).unwrap();
        let (net_disk, net_src, _, net_fresh) = read_disk_entry(&disk_dir, "Z:\\", false, 300, 10).unwrap();
        assert_eq!(net_src, SourceKind::Network);
        assert!(net_fresh);
        assert_eq!(net_disk.len(), 1);
        let gone = fc.remove_under(Path::new("/drop"));
        assert_eq!(gone, 1);
        assert!(read_disk_entry(&disk_dir, "/drop/sub", false, 300, 10).is_none());
        assert!(read_disk_entry(&disk_dir, "/keep/a", false, 300, 10).is_some());
    }

    #[test]
    fn smart_trim_keeps_high_priority_predicted_folders_over_one_off_visits() {
        let mut fc = FolderCache::new(10, 300, None, false, 0);
        let e = Arc::new(vec![mk_entry("a.txt", 1)]);
        // Old, frequently accessed folder vs two newer one-off folders.
        fc.put_with_priority("/frequent/work", e.clone(), false, SourceKind::Local, 10, false, 20.0);
        fc.put_with_priority("/oneoff/recent1", e.clone(), false, SourceKind::Local, 20, false, 0.0);
        fc.put_with_priority("/oneoff/recent2", e, false, SourceKind::Local, 30, false, 0.0);

        fc.trim_ram_with_scores(2, |p| if p == "/frequent/work" { 20.0 } else { 0.0 });
        assert_eq!(fc.len(), 2);
        assert!(fc.contains(Path::new("/frequent/work")));
        assert!(fc.contains(Path::new("/oneoff/recent2")));
        assert!(!fc.contains(Path::new("/oneoff/recent1")));
    }

    #[test]
    fn ram_byte_budget_caps_memory_and_rejects_oversized_single_folder() {
        let mut fc = FolderCache::new(64, 300, None, false, 0);
        let small: Arc<Vec<FileEntry>> = Arc::new((0..5).map(|i| mk_entry(&format!("f{i}.txt"), 10)).collect());
        let big: Arc<Vec<FileEntry>> = Arc::new((0..400).map(|i| mk_entry(&format!("huge_{i}.bin"), 10)).collect());
        let small_sz = estimate_entry_bytes(&small);
        // Budget fits ~3 small folders, not 10 and not a single `big` folder.
        fc.set_ram_budget_bytes(small_sz * 3 + 128);
        for i in 0..8 {
            fc.put_with(&format!("/small/{i}"), small.clone(), false, SourceKind::Local, 10 + i, false);
        }
        assert!(fc.memory_bytes() <= small_sz * 3 + 128);
        assert!(fc.len() <= 3);

        // Oversized folder should be skipped from RAM rather than blowing the byte cap or wiping the frontier.
        let len_before = fc.len();
        fc.put_with("/huge", big, false, SourceKind::Local, 50, false);
        assert!(!fc.contains(Path::new("/huge")));
        assert_eq!(fc.len(), len_before);
        assert!(fc.memory_bytes() <= small_sz * 3 + 128);
    }

    #[test]
    fn frontier_depth_retains_n_layers_and_evicts_deeper_to_disk() {
        let dir = tempfile::tempdir().unwrap();
        let disk_dir = dir.path().join("listings");
        let mut fc = FolderCache::new(10, 300, Some(disk_dir.clone()), true, 64);
        let e = Arc::new(vec![mk_entry("a.txt", 1)]);
        fc.put_with("/root", e.clone(), false, SourceKind::Local, 100, true);
        fc.put_with("/root/sub1", e.clone(), false, SourceKind::Local, 100, true);
        fc.put_with("/root/sub1/deep2", e.clone(), false, SourceKind::Local, 200, true);
        fc.put_with("/root/sub1/deep2/deep3", e, false, SourceKind::Local, 300, true);

        let dirty = fc.take_all_dirty();
        flush_items_to_disk(&disk_dir, &dirty, 64 * 1024 * 1024).unwrap();

        // Depth = 1 around /root keeps /root (depth 0) and /root/sub1 (depth 1), evicting deeper layers from RAM.
        fc.trim_ram_with_frontier(2, &["/root".into()], 1, |_| 0.0);
        assert_eq!(fc.len(), 2);
        assert!(fc.contains(Path::new("/root")));
        assert!(fc.contains(Path::new("/root/sub1")));
        assert!(!fc.contains(Path::new("/root/sub1/deep2")));
        assert!(!fc.contains(Path::new("/root/sub1/deep2/deep3")));

        // Deeper layers remain cached on Tier 2 disk!
        assert!(read_disk_entry(&disk_dir, "/root/sub1/deep2", false, 300, 150).is_some());
        assert!(read_disk_entry(&disk_dir, "/root/sub1/deep2/deep3", false, 300, 150).is_some());
    }

    #[test]
    fn outside_memory_window_skips_ram_and_queues_disk_directly() {
        let dir = tempfile::tempdir().unwrap();
        let disk_dir = dir.path().join("listings");
        let mut fc = FolderCache::new(10, 300, Some(disk_dir.clone()), true, 64);
        let e = Arc::new(vec![mk_entry("file.txt", 42)]);

        assert!(within_memory_window(Some("/root/a"), "/root/a/sub", 1));
        assert!(!within_memory_window(Some("/root/a"), "/root/a/sub/deep", 1));
        assert!(!within_memory_window(Some("/root/a"), "/other/branch", 1));

        fc.put_with_policy("/root/a/sub/deep", e, false, SourceKind::Local, 100, true, 1.0, false);
        assert!(!fc.contains(Path::new("/root/a/sub/deep")), "must skip RAM when outside memoryDepth window");
        let dirty = fc.take_all_dirty();
        assert_eq!(dirty.len(), 1);
        flush_items_to_disk(&disk_dir, &dirty, 64 * 1024 * 1024).unwrap();
        assert!(read_disk_entry(&disk_dir, "/root/a/sub/deep", false, 300, 120).is_some());
    }

    #[test]
    fn corrupt_disk_entries_never_panic_disk_trim_enforces_cap_and_2k_ram_ops_meet_budget() {
        let dir = tempfile::tempdir().unwrap();
        let disk_dir = dir.path().join("corrupt-cache");
        std::fs::create_dir_all(&disk_dir).unwrap();

        // Write corrupt bincode bytes to the exact hash file expected for /damaged.
        let k = norm_key("/damaged");
        let target = disk_file(&disk_dir, &k, false);
        std::fs::write(&target, b"\x01\x00\x00\x00\x09\xffgarbage").unwrap();
        assert!(crate::test_strict::strict_no_panic("foldercache.corrupt_disk", || {
            read_disk_entry(&disk_dir, "/damaged", false, 300, 100)
        })
        .is_none());

        // Verify disk trim deletes excess .bin files once cumulative size exceeds budget.
        for i in 0..8 {
            std::fs::write(disk_dir.join(format!("old_{i}.bin")), vec![7u8; 1024]).unwrap();
        }
        trim_disk_dir(&disk_dir, 3 * 1024);
        let remaining_bins = std::fs::read_dir(&disk_dir)
            .unwrap()
            .flatten()
            .filter(|e| e.path().extension().is_some_and(|x| x == "bin"))
            .count();
        assert!(remaining_bins <= 3, "expected <= 3 .bin files after 3 KiB cap trim, got {remaining_bins}");

        // Edge cases in norm_key & depth_from_any_norm_root across OS paths & remotes.
        assert_eq!(norm_key(""), "/");
        assert_eq!(norm_key("\\"), "/");
        assert_eq!(norm_key("sftp://u@h/path/"), "sftp://u@h/path");
        assert_eq!(depth_from_any_norm_root("/a/b", &["/a".into()]), Some(1));
        assert_eq!(depth_from_any_norm_root("/", &["/a".into()]), Some(1));

        // 2,000 RAM puts + lookups must complete cleanly inside 150ms.
        let mut fc = FolderCache::new(512, 300, None, false, 0);
        let batch = Arc::new(vec![mk_entry("item.txt", 128)]);
        crate::test_strict::strict_budget_ms("foldercache.2k_ram_ops", 150, || {
            for i in 0..2_000u64 {
                let p = format!("/perf/dir_{i}");
                fc.put_with(&p, batch.clone(), false, SourceKind::Local, i, false);
                if i >= 512 {
                    assert!(fc.get_ram(Path::new(&p), false, i).is_some());
                }
            }
            assert!(fc.len() <= 512);
        });
    }

    #[test]
    fn remove_under_ram_and_prune_disk_under_prune_subtrees_outside_lock() {
        let dir = tempfile::tempdir().unwrap();
        let disk_dir = dir.path().join("split-prune");
        let mut fc = FolderCache::new(32, 300, Some(disk_dir.clone()), true, 64);
        let batch = Arc::new(vec![mk_entry("a.txt", 10)]);
        fc.put_with("/work/proj/sub", batch.clone(), false, SourceKind::Local, 10, true);
        fc.put_with("/work/keep/sub", batch, false, SourceKind::Local, 10, true);
        let dirty = fc.take_all_dirty();
        flush_items_to_disk(&disk_dir, &dirty, 64 * 1024 * 1024).unwrap();

        let (removed, disk_job) = fc.remove_under_ram(Path::new("/work/proj"));
        assert_eq!(removed, 1);
        assert!(fc.get_ram(Path::new("/work/proj/sub"), false, 15).is_none());
        assert!(fc.get_ram(Path::new("/work/keep/sub"), false, 15).is_some());
        let (d_dir, rule) = disk_job.expect("disk dir");
        prune_disk_under(&d_dir, &[rule]);
        assert!(read_disk_entry(&disk_dir, "/work/proj/sub", false, 300, 15).is_none());
        assert!(read_disk_entry(&disk_dir, "/work/keep/sub", false, 300, 15).is_some());
    }
}
