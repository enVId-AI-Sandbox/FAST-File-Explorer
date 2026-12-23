//! Remembered folder sizes.
//!
//! Measuring a folder means walking everything inside it, so the answer is
//! kept on disk and shown at once the next time the folder is listed. The
//! caller decides when a remembered size is still current (`age`) and
//! measures again in the background when it is not.

use serde::{Deserialize, Serialize};
use std::collections::HashMap;
use std::path::{Path, PathBuf};

const MAGIC_V2: &[u8; 8] = b"FASTSZ2\0";
const VERSION_V2: u32 = 2;

/// Priority tier based on cached/measured folder byte size so large folders are refreshed and
/// scanned before smaller ones (because large folders dominate total directory size).
#[derive(Serialize, Deserialize, Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
#[repr(u8)]
pub enum SizeBucket {
    Unknown = 0,
    Tiny = 1,    // < 1 MiB
    Small = 2,   // 1 MiB .. < 10 MiB
    Medium = 3,  // 10 MiB .. < 100 MiB
    Large = 4,   // 100 MiB .. < 1 GiB
    Huge = 5,    // 1 GiB .. < 10 GiB
    Massive = 6, // >= 10 GiB
}

impl SizeBucket {
    pub fn from_bytes(bytes: u64) -> Self {
        const MIB: u64 = 1024 * 1024;
        const GIB: u64 = 1024 * MIB;
        if bytes >= 10 * GIB {
            SizeBucket::Massive
        } else if bytes >= GIB {
            SizeBucket::Huge
        } else if bytes >= 100 * MIB {
            SizeBucket::Large
        } else if bytes >= 10 * MIB {
            SizeBucket::Medium
        } else if bytes >= MIB {
            SizeBucket::Small
        } else {
            SizeBucket::Tiny
        }
    }

    pub fn priority_rank(self) -> u8 {
        self as u8
    }

    pub fn label(self) -> &'static str {
        match self {
            SizeBucket::Massive => ">= 10 GiB",
            SizeBucket::Huge => "1 GiB - 10 GiB",
            SizeBucket::Large => "100 MiB - 1 GiB",
            SizeBucket::Medium => "10 MiB - 100 MiB",
            SizeBucket::Small => "1 MiB - 10 MiB",
            SizeBucket::Tiny => "< 1 MiB",
            SizeBucket::Unknown => "Unknown",
        }
    }
}

#[derive(Serialize, Deserialize, Clone, Copy, Debug, PartialEq)]
pub struct SizeEntry {
    pub bytes: u64,
    pub files: u64,
    /// Seconds since the Unix epoch when this was measured.
    pub at: u64,
}

#[derive(Serialize, Deserialize, Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct SizeMeta {
    pub folders: u64,
    pub dir_mtime_ms: i64,
    pub complete: bool,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PrioritizedFolder {
    pub path: PathBuf,
    pub bucket: SizeBucket,
    pub known_bytes: Option<u64>,
    pub known_files: Option<u64>,
    pub known_mtime_ms: Option<i64>,
}

#[derive(Default)]
pub struct SizeCache {
    map: HashMap<String, SizeEntry>,
    meta: HashMap<String, SizeMeta>,
    dirty: bool,
    /// The saved file is still being read in the background: nothing is written until it has been merged in.
    loading: bool,
    /// Hard cap on RAM entries (0 = default 20_000).
    max_entries: usize,
}

#[derive(Serialize, Deserialize)]
struct OnDisk {
    version: u32,
    entries: Vec<(String, SizeEntry)>,
}

#[derive(Serialize, Deserialize)]
struct OnDiskV2 {
    version: u32,
    entries: Vec<(String, SizeEntry, SizeMeta)>,
}

fn key(path: &Path) -> String {
    crate::foldercache::norm_key(&path.to_string_lossy())
}

fn norm_is_under(norm_path: &str, norm_rule: &str) -> bool {
    if norm_rule.is_empty() {
        return false;
    }
    if norm_path == norm_rule {
        return true;
    }
    let sep_ok = norm_rule.ends_with('/');
    norm_path.starts_with(norm_rule) && (sep_ok || norm_path[norm_rule.len()..].starts_with('/'))
}

fn ancestors_of(path: &Path) -> Vec<String> {
    let mut out = Vec::new();
    let self_key = key(path);
    let mut cur = path.parent();
    while let Some(p) = cur {
        let k = key(p);
        if k.is_empty() || k == self_key {
            break;
        }
        if out.last().is_some_and(|prev| prev == &k) {
            break;
        }
        out.push(k);
        cur = p.parent();
    }
    out
}

fn apply_signed_delta(base: u64, delta: i128) -> u64 {
    if delta >= 0 {
        base.saturating_add(delta.min(u64::MAX as i128) as u64)
    } else {
        base.saturating_sub(delta.unsigned_abs().min(u64::MAX as u128) as u64)
    }
}

/// Read a folder's last-modified timestamp in Unix milliseconds without walking its children.
pub fn read_dir_mtime_ms(path: &Path) -> Option<i64> {
    let meta = std::fs::metadata(path).ok()?;
    crate::to_millis(meta.modified())
}

impl SizeCache {
    /// Reads the saved file (`FASTSZ2` binary or legacy JSON `version == 1`);
    /// a missing, unknown-version, or damaged file is an empty cache.
    pub fn load(file: &Path) -> SizeCache {
        let Ok(raw) = std::fs::read(file) else {
            return SizeCache::default();
        };
        if raw.starts_with(MAGIC_V2) {
            if let Ok(d) = bincode::deserialize::<OnDiskV2>(&raw[MAGIC_V2.len()..]) {
                if d.version == VERSION_V2 {
                    let mut map = HashMap::with_capacity(d.entries.len());
                    let mut meta = HashMap::with_capacity(d.entries.len());
                    for (k, e, m) in d.entries {
                        map.insert(k.clone(), e);
                        meta.insert(k, m);
                    }
                    return SizeCache { map, meta, dirty: false, loading: false, max_entries: 0 };
                }
            }
            return SizeCache::default();
        }
        let entries = serde_json::from_slice::<OnDisk>(&raw)
            .ok()
            .filter(|d| d.version == 1)
            .map(|d| d.entries)
            .unwrap_or_default();
        SizeCache { map: entries.into_iter().collect(), meta: HashMap::new(), dirty: false, loading: false, max_entries: 0 }
    }

    /// An empty cache that is waiting for `finish_loading`, so the app need not read a big file before it starts.
    pub fn loading() -> SizeCache {
        SizeCache { loading: true, ..Default::default() }
    }

    /// Merge what was read from the file; sizes measured in the meantime win over older ones.
    pub fn finish_loading(&mut self, loaded: SizeCache) {
        for (k, v) in loaded.map {
            let inserted = !self.map.contains_key(&k);
            self.map.entry(k.clone()).or_insert(v);
            if inserted {
                if let Some(m) = loaded.meta.get(&k) {
                    self.meta.insert(k, *m);
                }
            }
        }
        self.loading = false;
    }

    pub fn get(&self, path: &Path) -> Option<SizeEntry> {
        self.map.get(&key(path)).copied()
    }

    pub fn get_meta(&self, path: &Path) -> Option<SizeMeta> {
        self.meta.get(&key(path)).copied()
    }

    /// Return both cached size counts and directory mtime metadata in one lookup.
    pub fn get_full(&self, path: &Path) -> Option<(SizeEntry, SizeMeta)> {
        let k = key(path);
        let e = self.map.get(&k).copied()?;
        let m = self.meta.get(&k).copied().unwrap_or_default();
        Some((e, m))
    }

    /// True when `path` has a complete cached entry whose recorded `dir_mtime_ms` still matches `live_mtime_ms`
    /// and is within `fresh_secs` (or `fresh_secs == 0`).
    pub fn is_fresh_and_unchanged(
        &self,
        path: &Path,
        live_mtime_ms: Option<i64>,
        now_secs: u64,
        fresh_secs: u64,
    ) -> bool {
        let Some((e, m)) = self.get_full(path) else {
            return false;
        };
        if !m.complete {
            return false;
        }
        if let Some(live) = live_mtime_ms {
            if m.dir_mtime_ms > 0 && m.dir_mtime_ms != live {
                return false;
            }
        }
        fresh_secs == 0 || now_secs.saturating_sub(e.at) < fresh_secs
    }

    /// Partition direct child directories into unchanged cached hits and changed/uncached paths
    /// so incremental refreshes only re-walk subfolders whose mtime drifted or TTL expired.
    pub fn partition_incremental_children(
        &self,
        children: &[(PathBuf, Option<i64>)],
        now_secs: u64,
        fresh_secs: u64,
    ) -> (Vec<(PathBuf, SizeEntry, SizeMeta)>, Vec<PathBuf>) {
        let mut reused = Vec::new();
        let mut dirty = Vec::new();
        for (p, live_mtime_ms) in children {
            if self.is_fresh_and_unchanged(p, *live_mtime_ms, now_secs, fresh_secs) {
                if let Some((e, m)) = self.get_full(p) {
                    reused.push((p.clone(), e, m));
                    continue;
                }
            }
            dirty.push(p.clone());
        }
        (reused, dirty)
    }

    pub fn get_bucket(&self, path: &Path) -> SizeBucket {
        self.map
            .get(&key(path))
            .map(|e| SizeBucket::from_bytes(e.bytes))
            .unwrap_or(SizeBucket::Unknown)
    }

    pub fn set_max_entries(&mut self, max: usize) {
        self.max_entries = max;
        if max > 0 && self.map.len() > max {
            self.trim(max);
        }
    }

    fn effective_cap(&self) -> usize {
        self.max_entries
    }

    pub fn put(&mut self, path: &Path, bytes: u64, files: u64, now: u64) {
        let new = SizeEntry { bytes, files, at: now };
        if self.map.insert(key(path), new) != Some(new) {
            self.dirty = true;
            let cap = self.effective_cap();
            if cap > 0 && self.map.len() > cap.saturating_add(cap / 10).max(cap + 16) {
                self.trim(cap);
            }
        }
    }

    #[allow(clippy::too_many_arguments)]
    pub fn put_full(
        &mut self,
        path: &Path,
        bytes: u64,
        files: u64,
        folders: u64,
        dir_mtime_ms: i64,
        complete: bool,
        now: u64,
    ) {
        let k = key(path);
        let new_e = SizeEntry { bytes, files, at: now };
        let new_m = SizeMeta { folders, dir_mtime_ms, complete };
        let changed_e = self.map.insert(k.clone(), new_e) != Some(new_e);
        let changed_m = self.meta.insert(k, new_m) != Some(new_m);
        if changed_e || changed_m {
            self.dirty = true;
            let cap = self.effective_cap();
            if cap > 0 && self.map.len() > cap.saturating_add(cap / 10).max(cap + 16) {
                self.trim(cap);
            }
        }
    }

    /// Update a subdirectory after an in-app edit or re-measurement and roll deltas up to any cached ancestors
    /// without throwing away sibling caches. When `created_in_app` is true and `dir` had no prior cache entry,
    /// ancestors are credited with `dir` (+1 folder plus its nested items). Returns the ancestor keys updated.
    #[allow(clippy::too_many_arguments)]
    pub fn apply_app_subdir_update(
        &mut self,
        dir: &Path,
        new_bytes: u64,
        new_files: u64,
        new_folders: u64,
        dir_mtime_ms: i64,
        complete: bool,
        created_in_app: bool,
        now: u64,
    ) -> Vec<String> {
        let k = key(dir);
        let prev_e = self.map.get(&k).copied();
        let prev_m = self.meta.get(&k).copied();
        self.put_full(dir, new_bytes, new_files, new_folders, dir_mtime_ms, complete, now);

        let (db, df, ddirs): (i128, i128, i128) = match prev_e {
            Some(old) => (
                new_bytes as i128 - old.bytes as i128,
                new_files as i128 - old.files as i128,
                new_folders as i128 - prev_m.map(|m| m.folders).unwrap_or(0) as i128,
            ),
            None if created_in_app => (
                new_bytes as i128,
                new_files as i128,
                new_folders as i128 + 1,
            ),
            None => return Vec::new(),
        };

        if db == 0 && df == 0 && ddirs == 0 {
            return Vec::new();
        }
        self.propagate_deltas_to_ancestors(dir, db, df, ddirs, now)
    }

    /// Remove a deleted folder (and its cached subtree) and subtract its known totals (+1 folder) from cached ancestors.
    pub fn remove_subdir_with_rollup(&mut self, sub: &Path, now: u64) -> Vec<String> {
        let k = key(sub);
        let prev_e = self.map.get(&k).copied();
        let prev_m = self.meta.get(&k).copied();
        let gone = self.remove_under(sub);
        if gone == 0 && prev_e.is_none() {
            return Vec::new();
        }
        let Some(old) = prev_e else {
            return Vec::new();
        };
        let db = -(old.bytes as i128);
        let df = -(old.files as i128);
        let ddirs = -((prev_m.map(|m| m.folders).unwrap_or(0) + 1) as i128);
        self.propagate_deltas_to_ancestors(sub, db, df, ddirs, now)
    }

    /// Roll direct file delta `(delta_bytes, delta_files)` up into all cached ancestor directories after an in-app file change.
    pub fn apply_file_delta_to_ancestors(
        &mut self,
        parent_dir: &Path,
        delta_bytes: i128,
        delta_files: i128,
        now: u64,
    ) -> Vec<String> {
        if delta_bytes == 0 && delta_files == 0 {
            return Vec::new();
        }
        let mut updated = Vec::new();
        let p_key = key(parent_dir);
        if let Some(cur) = self.map.get_mut(&p_key) {
            cur.bytes = apply_signed_delta(cur.bytes, delta_bytes);
            cur.files = apply_signed_delta(cur.files, delta_files);
            cur.at = now;
            self.dirty = true;
            updated.push(p_key);
        }
        updated.extend(self.propagate_deltas_to_ancestors(parent_dir, delta_bytes, delta_files, 0, now));
        updated
    }

    fn propagate_deltas_to_ancestors(
        &mut self,
        from: &Path,
        delta_bytes: i128,
        delta_files: i128,
        delta_folders: i128,
        now: u64,
    ) -> Vec<String> {
        let mut updated = Vec::new();
        for anc in ancestors_of(from) {
            if let Some(entry) = self.map.get_mut(&anc) {
                entry.bytes = apply_signed_delta(entry.bytes, delta_bytes);
                entry.files = apply_signed_delta(entry.files, delta_files);
                entry.at = now;
                if let Some(meta) = self.meta.get_mut(&anc) {
                    meta.folders = apply_signed_delta(meta.folders, delta_folders);
                }
                self.dirty = true;
                updated.push(anc);
            }
        }
        updated
    }

    /// Relocate cached entries from `from` (and its subtree) to `to` on in-app rename/move without re-walking.
    pub fn relocate_subtree(&mut self, from: &Path, to: &Path, now: u64) -> usize {
        let old_root = key(from);
        let new_root = key(to);
        if old_root.is_empty() || new_root.is_empty() || old_root == new_root {
            return 0;
        }
        let sep_slash = format!("{old_root}/");
        let moved_keys: Vec<String> = self
            .map
            .keys()
            .filter(|k| k.as_str() == old_root || k.starts_with(&sep_slash))
            .cloned()
            .collect();
        if moved_keys.is_empty() {
            return 0;
        }
        let same_parent = from.parent().map(key) == to.parent().map(key);
        let root_entry = self.map.get(&old_root).copied();
        let root_meta = self.meta.get(&old_root).copied();

        if !same_parent {
            if let Some(e) = root_entry {
                let ddirs = (root_meta.map(|m| m.folders).unwrap_or(0) + 1) as i128;
                self.propagate_deltas_to_ancestors(from, -(e.bytes as i128), -(e.files as i128), -ddirs, now);
                self.propagate_deltas_to_ancestors(to, e.bytes as i128, e.files as i128, ddirs, now);
            }
        }

        let mut relocated = 0usize;
        for old_k in moved_keys {
            let suffix = &old_k[old_root.len()..];
            let next_k = format!("{new_root}{suffix}");
            if let Some(mut entry) = self.map.remove(&old_k) {
                entry.at = now;
                self.map.insert(next_k.clone(), entry);
                if let Some(meta) = self.meta.remove(&old_k) {
                    self.meta.insert(next_k, meta);
                }
                relocated += 1;
            }
        }
        if relocated > 0 {
            self.dirty = true;
        }
        relocated
    }

    /// Divide candidate folders into size buckets (`Massive` -> `Tiny` -> `Unknown`),
    /// ordering largest folders FIRST (highest priority) for external-change refreshes or prioritized scans.
    pub fn partition_by_size_bucket(&self, paths: &[PathBuf]) -> Vec<PrioritizedFolder> {
        let mut out: Vec<PrioritizedFolder> = paths
            .iter()
            .map(|p| {
                let k = key(p);
                let e = self.map.get(&k);
                let m = self.meta.get(&k);
                let bucket = e.map(|v| SizeBucket::from_bytes(v.bytes)).unwrap_or(SizeBucket::Unknown);
                PrioritizedFolder {
                    path: p.clone(),
                    bucket,
                    known_bytes: e.map(|v| v.bytes),
                    known_files: e.map(|v| v.files),
                    known_mtime_ms: m.map(|v| v.dir_mtime_ms).filter(|&t| t > 0),
                }
            })
            .collect();
        out.sort_by(|a, b| {
            b.bucket
                .cmp(&a.bucket)
                .then_with(|| b.known_bytes.unwrap_or(0).cmp(&a.known_bytes.unwrap_or(0)))
                .then_with(|| a.path.cmp(&b.path))
        });
        out
    }

    /// Return true when a cached folder's directory mtime differs from `live_mtime_ms`,
    /// indicating another app likely modified direct contents since last measurement.
    pub fn is_externally_stale(&self, path: &Path, live_mtime_ms: Option<i64>) -> bool {
        let Some(live) = live_mtime_ms else {
            return true;
        };
        match self.meta.get(&key(path)) {
            Some(m) if m.dir_mtime_ms > 0 => m.dir_mtime_ms != live,
            _ => true,
        }
    }

    pub fn invalidate(&mut self, path: &Path) {
        let exact = key(path);
        let removed_exact = self.map.remove(&exact).is_some();
        self.meta.remove(&exact);
        let norm = crate::foldercache::norm_key(&exact);
        let before = self.map.len();
        self.map.retain(|k, _| crate::foldercache::norm_key(k) != norm);
        self.meta.retain(|k, _| crate::foldercache::norm_key(k) != norm);
        if removed_exact || self.map.len() < before {
            self.dirty = true;
        }
    }

    pub fn len(&self) -> usize {
        self.map.len()
    }

    pub fn is_empty(&self) -> bool {
        self.map.is_empty()
    }

    /// Rough memory held by the entries, for the cache list.
    pub fn memory_bytes(&self) -> usize {
        self.map.keys().map(|k| k.len() + 88).sum()
    }

    /// Forget everything remembered for `root` and the folders below it; how many entries went.
    pub fn remove_under(&mut self, root: &Path) -> usize {
        let root_norm = key(root);
        let before = self.map.len();
        self.map.retain(|k, _| !norm_is_under(&crate::foldercache::norm_key(k), &root_norm));
        self.meta.retain(|k, _| self.map.contains_key(k));
        let gone = before - self.map.len();
        if gone > 0 {
            self.dirty = true;
        }
        gone
    }

    /// Clear RAM entries without marking dirty or deleting the persisted `FASTSZ2` file on disk.
    pub fn clear_ram(&mut self) {
        self.map.clear();
        self.map.shrink_to_fit();
        self.meta.clear();
        self.meta.shrink_to_fit();
    }

    /// Clear both RAM and disk state (explicit user Clear Cache).
    pub fn clear(&mut self) {
        if !self.map.is_empty() || !self.meta.is_empty() {
            self.dirty = true;
        }
        self.map.clear();
        self.meta.clear();
    }

    /// Keeps the `max` most recently measured entries.
    pub fn trim(&mut self, max: usize) {
        if self.map.len() <= max {
            return;
        }
        let mut by_age: Vec<(u64, String)> = self.map.iter().map(|(k, v)| (v.at, k.clone())).collect();
        by_age.sort_unstable_by_key(|a| std::cmp::Reverse(a.0));
        for (_, k) in by_age.into_iter().skip(max) {
            self.map.remove(&k);
            self.meta.remove(&k);
        }
        self.dirty = true;
    }

    /// Snapshot encoded `FASTSZ2` binary bytes under lock so callers can release the mutex before disk I/O.
    /// Returns `None` when nothing changed or initial loading has not finished.
    pub fn take_save_bytes(&mut self) -> crate::Result<Option<Vec<u8>>> {
        if !self.dirty || self.loading {
            return Ok(None);
        }
        let bytes = if self.map.is_empty() {
            Vec::new()
        } else {
            let mut entries: Vec<_> = self
                .map
                .iter()
                .map(|(k, v)| (k.clone(), *v, self.meta.get(k).copied().unwrap_or_default()))
                .collect();
            entries.sort_by(|a, b| a.0.cmp(&b.0));
            let payload = bincode::serialize(&OnDiskV2 { version: VERSION_V2, entries })
                .map_err(|e| crate::CoreError::Invalid(e.to_string()))?;
            let mut out = Vec::with_capacity(MAGIC_V2.len() + payload.len());
            out.extend_from_slice(MAGIC_V2);
            out.extend_from_slice(&payload);
            out
        };
        self.dirty = false;
        Ok(Some(bytes))
    }

    /// Writes pre-encoded snapshot bytes to disk without holding `SizeCache`'s lock.
    pub fn write_save_bytes(file: &Path, bytes: &[u8]) -> crate::Result<()> {
        if bytes.is_empty() {
            let _ = std::fs::remove_file(file);
            return Ok(());
        }
        if let Some(dir) = file.parent() {
            std::fs::create_dir_all(dir).map_err(|e| crate::CoreError::io(dir, e))?;
        }
        let tmp = file.with_extension("tmp");
        std::fs::write(&tmp, bytes).map_err(|e| crate::CoreError::io(&tmp, e))?;
        std::fs::rename(&tmp, file).map_err(|e| crate::CoreError::io(file, e))
    }

    /// Lightweight stats for cached folder sizes under `root`:
    /// `(dir_items, dir_mem_bytes, total_items, total_mem_bytes)`.
    pub fn stats_under(&self, root: &Path) -> (usize, u64, usize, u64) {
        let rule = root.to_string_lossy().into_owned();
        let (mut dir_items, mut dir_bytes, mut total_bytes) = (0usize, 0u64, 0u64);
        for k in self.map.keys() {
            let b = (k.len() + 88) as u64;
            total_bytes += b;
            if crate::cachepolicy::is_under(Path::new(k), &rule) {
                dir_items += 1;
                dir_bytes += b;
            }
        }
        (dir_items, dir_bytes, self.map.len(), total_bytes)
    }

    /// Enumerate all cached folder entries at or under `root` in a single fast pass over RAM.
    pub fn entries_under(&self, root: &Path) -> Vec<(PathBuf, SizeEntry, SizeMeta)> {
        let root_norm = key(root);
        let mut out = Vec::new();
        for (k, entry) in &self.map {
            let kn = crate::foldercache::norm_key(k);
            if norm_is_under(&kn, &root_norm) {
                let meta = self.meta.get(k).copied().unwrap_or_default();
                out.push((PathBuf::from(k), *entry, meta));
            }
        }
        out
    }

    /// Prune any cached entries strictly under `root` whose normalized key is absent from `live_norm_keys`,
    /// returning the removed paths so sibling caches can also drop deleted directories cleanly.
    pub fn prune_missing_under(
        &mut self,
        root: &Path,
        live_norm_keys: &std::collections::HashSet<String>,
    ) -> Vec<PathBuf> {
        let root_norm = key(root);
        let gone_keys: Vec<String> = self
            .map
            .keys()
            .filter(|k| {
                let nk = crate::foldercache::norm_key(k);
                norm_is_under(&nk, &root_norm) && nk != root_norm && !live_norm_keys.contains(&nk)
            })
            .cloned()
            .collect();
        if gone_keys.is_empty() {
            return Vec::new();
        }
        self.dirty = true;
        gone_keys
            .into_iter()
            .filter_map(|k| {
                self.meta.remove(&k);
                self.map.remove(&k).map(|_| PathBuf::from(k))
            })
            .collect()
    }

    /// Writes the file if anything changed since the last save.
    pub fn save(&mut self, file: &Path) -> crate::Result<()> {
        if let Some(bytes) = self.take_save_bytes()? {
            Self::write_save_bytes(file, &bytes)?;
        }
        Ok(())
    }
}

#[cfg(test)]
#[path = "../../../tests/rust/fast-core/unit/sizecache.rs"]
mod tests;
