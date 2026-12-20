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
mod tests {
    #[cfg(windows)]
    #[test]
    fn windows_case_and_slash_normalization_hits_cache() {
        let mut c = SizeCache::default();
        c.put(Path::new("C:/Users/Test/Docs/"), 4096, 12, 999);
        let hit = c.get(Path::new("c:\\users\\test\\docs"));
        assert_eq!(hit, Some(SizeEntry { bytes: 4096, files: 12, at: 999 }));
    }

    #[test]
    fn forgets_one_location_only() {
        let mut c = super::SizeCache::default();
        for p in ["/d/a", "/d/a/b", "/d/ab", "/e/x"] {
            c.put(std::path::Path::new(p), 1, 1, 1);
        }
        assert_eq!(c.remove_under(std::path::Path::new("/d/a")), 2);
        assert!(c.get(std::path::Path::new("/d/ab")).is_some(), "a sibling stays");
        assert!(c.get(std::path::Path::new("/e/x")).is_some());
        assert_eq!(c.len(), 2);
    }

    use super::*;

    fn tmp(name: &str) -> std::path::PathBuf {
        let d = std::env::temp_dir().join(format!("fast-sizecache-{}-{name}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        std::fs::create_dir_all(&d).unwrap();
        d
    }

    #[test]
    fn survives_a_restart() {
        let dir = tmp("restart");
        let file = dir.join("sizes.json");
        let mut c = SizeCache::load(&file);
        c.put(Path::new("/a/b"), 10, 2, 100);
        c.save(&file).unwrap();
        let again = SizeCache::load(&file);
        assert_eq!(again.get(Path::new("/a/b")), Some(SizeEntry { bytes: 10, files: 2, at: 100 }));
        assert_eq!(again.get(Path::new("/a/c")), None);
    }

    #[test]
    fn saving_without_changes_writes_nothing() {
        let dir = tmp("clean");
        let file = dir.join("sizes.json");
        let mut c = SizeCache::load(&file);
        c.save(&file).unwrap();
        assert!(!file.exists());
        c.put(Path::new("/x"), 1, 1, 1);
        c.save(&file).unwrap();
        assert!(file.exists());
        let before = std::fs::metadata(&file).unwrap().modified().unwrap();
        c.put(Path::new("/x"), 1, 1, 1); // same value
        c.save(&file).unwrap();
        assert_eq!(std::fs::metadata(&file).unwrap().modified().unwrap(), before);
    }

    #[test]
    fn clearing_removes_the_file() {
        let dir = tmp("clear");
        let file = dir.join("sizes.json");
        let mut c = SizeCache::load(&file);
        c.put(Path::new("/x"), 1, 1, 1);
        c.save(&file).unwrap();
        c.clear();
        c.save(&file).unwrap();
        assert!(!file.exists());
        assert!(c.is_empty());
    }

    #[test]
    fn trim_keeps_the_newest() {
        let mut c = SizeCache::default();
        for i in 0..10u64 {
            c.put(Path::new(&format!("/f{i}")), i, 1, i);
        }
        c.trim(3);
        assert_eq!(c.len(), 3);
        assert!(c.get(Path::new("/f9")).is_some() && c.get(Path::new("/f7")).is_some());
        assert!(c.get(Path::new("/f0")).is_none());
    }

    #[test]
    fn damaged_file_is_an_empty_cache() {
        let dir = tmp("bad");
        let file = dir.join("sizes.json");
        std::fs::write(&file, b"{not json").unwrap();
        assert!(SizeCache::load(&file).is_empty());
    }

    #[test]
    fn a_cache_still_loading_writes_nothing_and_keeps_newer_sizes() {
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("sizes.json");
        let mut old = super::SizeCache::default();
        old.put(std::path::Path::new("/a"), 1, 1, 1);
        old.put(std::path::Path::new("/b"), 2, 2, 2);
        old.save(&file).unwrap();

        let mut c = super::SizeCache::loading();
        c.put(std::path::Path::new("/a"), 99, 9, 50);
        c.save(&file).unwrap();
        assert!(super::SizeCache::load(&file).get(std::path::Path::new("/b")).is_some(), "the saved file was not overwritten while loading");
        c.finish_loading(super::SizeCache::load(&file));
        assert_eq!(c.get(std::path::Path::new("/a")).unwrap().bytes, 99);
        assert_eq!(c.get(std::path::Path::new("/b")).unwrap().bytes, 2);
        c.save(&file).unwrap();
        assert_eq!(super::SizeCache::load(&file).get(std::path::Path::new("/a")).unwrap().bytes, 99);
    }

    #[test]
    fn rejects_unknown_version_handles_invalidate_and_hits_5k_perf_target() {
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("badver.json");
        std::fs::write(&file, br#"{"version":99,"entries":[["/a",{"bytes":1,"files":1,"at":1}]]}"#).unwrap();
        assert!(SizeCache::load(&file).is_empty(), "unknown on-disk version must be ignored");

        let mut c = SizeCache::default();
        c.put(Path::new("/work/docs/"), 42, 3, 100);
        c.invalidate(Path::new("/work/docs"));
        assert!(c.get(Path::new("/work/docs/")).is_none());
        assert_eq!(c.memory_bytes(), 0);

        crate::test_strict::strict_budget_ms("sizecache.5k_ops", 250, || {
            for i in 0..5_000u64 {
                c.put(Path::new(&format!("/bulk/dir_{i}")), i * 1024, i % 100, i);
            }
            let (dir_items, _, total_items, _) = c.stats_under(Path::new("/bulk"));
            assert_eq!(dir_items, 5_000);
            assert_eq!(total_items, 5_000);
            c.trim(128);
            assert_eq!(c.len(), 128);
            c.trim(0);
            assert!(c.is_empty());
        });
    }

    #[test]
    fn fastsz2_binary_roundtrip_and_legacy_v1_migration() {
        let dir = tmp("fastsz2");
        let bin_file = dir.join("sizes.bin");
        let mut c = SizeCache::default();
        c.put_full(Path::new("/big"), 12 * 1024 * 1024 * 1024, 50_000, 1200, 1_700_000_123_000, true, 500);
        c.put_full(Path::new("/small"), 1024, 2, 0, 1_700_000_100_000, true, 500);
        c.save(&bin_file).unwrap();

        let raw = std::fs::read(&bin_file).unwrap();
        assert!(raw.starts_with(b"FASTSZ2\0"), "saved file must use FASTSZ2 binary header");

        let loaded = SizeCache::load(&bin_file);
        assert_eq!(loaded.get_bucket(Path::new("/big")), SizeBucket::Massive);
        assert_eq!(loaded.get_bucket(Path::new("/small")), SizeBucket::Tiny);
        assert_eq!(
            loaded.get_meta(Path::new("/big")),
            Some(SizeMeta { folders: 1200, dir_mtime_ms: 1_700_000_123_000, complete: true })
        );

        let legacy_file = dir.join("legacy.json");
        std::fs::write(
            &legacy_file,
            br#"{"version":1,"entries":[["/legacy/sub",{"bytes":5242880,"files":19,"at":42}]]}"#,
        )
        .unwrap();
        let migrated = SizeCache::load(&legacy_file);
        assert_eq!(migrated.get(Path::new("/legacy/sub")), Some(SizeEntry { bytes: 5_242_880, files: 19, at: 42 }));
        assert_eq!(migrated.get_bucket(Path::new("/legacy/sub")), SizeBucket::Small);
    }

    #[test]
    fn app_subdir_updates_and_deletions_roll_up_to_ancestors_without_wiping_siblings() {
        let mut c = SizeCache::default();
        c.put_full(Path::new("/root"), 1_000, 10, 4, 100, true, 10);
        c.put_full(Path::new("/root/a"), 600, 6, 2, 100, true, 10);
        c.put_full(Path::new("/root/a/leaf"), 250, 2, 0, 100, true, 10);
        c.put_full(Path::new("/root/b"), 400, 4, 0, 100, true, 10);

        // In-app update of `/root/a` (+300 bytes, +2 files, +1 nested folder) rolls up to `/root` cleanly.
        let touched = c.apply_app_subdir_update(Path::new("/root/a"), 900, 8, 3, 200, true, false, 20);
        assert_eq!(touched.len(), 1);
        assert_eq!(c.get(Path::new("/root")), Some(SizeEntry { bytes: 1_300, files: 12, at: 20 }));
        assert_eq!(c.get_meta(Path::new("/root")).unwrap().folders, 5);
        assert_eq!(c.get(Path::new("/root/b")), Some(SizeEntry { bytes: 400, files: 4, at: 10 }));

        // Deleting `/root/a` inside the app removes `/root/a` & `/root/a/leaf` and subtracts from `/root`.
        let removed_anc = c.remove_subdir_with_rollup(Path::new("/root/a"), 30);
        assert_eq!(removed_anc.len(), 1);
        assert!(c.get(Path::new("/root/a")).is_none());
        assert!(c.get(Path::new("/root/a/leaf")).is_none());
        assert_eq!(c.get(Path::new("/root")), Some(SizeEntry { bytes: 400, files: 4, at: 30 }));
        assert_eq!(c.get_meta(Path::new("/root")).unwrap().folders, 1);
        assert_eq!(c.get(Path::new("/root/b")), Some(SizeEntry { bytes: 400, files: 4, at: 10 }));

        // Moving `/root/b` to `/other/b` updates source (`/root`) and dest (`/other`) ancestors cleanly.
        c.put_full(Path::new("/other"), 50, 1, 0, 100, true, 10);
        assert_eq!(c.relocate_subtree(Path::new("/root/b"), Path::new("/other/b"), 40), 1);
        assert_eq!(c.get(Path::new("/root")).unwrap().bytes, 0);
        assert_eq!(c.get(Path::new("/other")).unwrap().bytes, 450);
        assert_eq!(c.get(Path::new("/other/b")).unwrap().bytes, 400);
    }

    #[test]
    fn external_size_buckets_prioritize_largest_folders_first_and_detect_mtime_drift() {
        let mut c = SizeCache::default();
        c.put_full(Path::new("/root/tiny"), 128, 1, 0, 1000, true, 50);
        c.put_full(Path::new("/root/med"), 25 * 1024 * 1024, 20, 2, 1000, true, 50);
        c.put_full(Path::new("/root/huge"), 4 * 1024 * 1024 * 1024, 800, 12, 1000, true, 50);
        c.put_full(Path::new("/root/massive"), 15 * 1024 * 1024 * 1024, 3000, 40, 2000, true, 50);

        let input = vec![
            PathBuf::from("/root/tiny"),
            PathBuf::from("/root/unknown"),
            PathBuf::from("/root/med"),
            PathBuf::from("/root/massive"),
            PathBuf::from("/root/huge"),
        ];
        let plan = c.partition_by_size_bucket(&input);
        let order: Vec<&str> = plan.iter().map(|p| p.path.to_str().unwrap()).collect();
        assert_eq!(
            order,
            vec!["/root/massive", "/root/huge", "/root/med", "/root/tiny", "/root/unknown"]
        );
        assert_eq!(plan[0].bucket, SizeBucket::Massive);
        assert_eq!(plan[1].bucket, SizeBucket::Huge);
        assert_eq!(plan[4].bucket, SizeBucket::Unknown);

        assert!(!c.is_externally_stale(Path::new("/root/massive"), Some(2000)));
        assert!(c.is_externally_stale(Path::new("/root/massive"), Some(2500)));
        assert!(c.is_externally_stale(Path::new("/root/unknown"), Some(100)));
    }

    #[test]
    fn fastsz2_50k_serialize_and_reload_hits_strict_perf_budget() {
        let dir = tmp("perf50k");
        let file = dir.join("sizes50k.bin");
        let mut c = SizeCache::default();
        for i in 0..50_000u64 {
            c.put_full(
                Path::new(&format!("/bulk/grp_{:02}/dir_{i:05}", i % 50)),
                (i % 200) * 1024 * 1024,
                i % 500,
                i % 20,
                1_700_000_000_000 + i as i64,
                true,
                100 + i,
            );
        }
        crate::test_strict::strict_budget_ms("sizecache.50k_fastsz2_save_and_load", 600, || {
            c.save(&file).unwrap();
            let loaded = SizeCache::load(&file);
            assert_eq!(loaded.len(), 50_000);
        });
    }

    #[test]
    fn incremental_partition_reuses_unchanged_children_and_isolates_modified_subdir() {
        let mut c = SizeCache::default();
        let big_unchanged = PathBuf::from("/root/big_archive");
        let touched_sub = PathBuf::from("/root/active_sub");
        let brand_new = PathBuf::from("/root/new_dir");

        c.put_full(&big_unchanged, 90 * 1024 * 1024 * 1024, 12_000, 300, 1_700_000_000_000, true, 500);
        c.put_full(&touched_sub, 10 * 1024 * 1024 * 1024, 2_000, 40, 1_700_000_000_000, true, 500);

        let (reused, dirty) = c.partition_incremental_children(
            &[
                (big_unchanged.clone(), Some(1_700_000_000_000)),
                (touched_sub.clone(), Some(1_700_000_999_000)),
                (brand_new.clone(), Some(1_700_001_000_000)),
            ],
            560,
            900,
        );
        assert_eq!(reused.len(), 1);
        assert_eq!(reused[0].0, big_unchanged);
        assert_eq!(reused[0].1.bytes, 90 * 1024 * 1024 * 1024);
        assert_eq!(dirty, vec![touched_sub, brand_new]);
    }

    #[test]
    fn entries_under_and_prune_missing_under_remove_only_deleted_descendants() {
        let mut c = SizeCache::default();
        let root = Path::new("/pool");
        let keep_a = Path::new("/pool/alpha");
        let keep_b = Path::new("/pool/alpha/sub");
        let ghost = Path::new("/pool/deleted_dir");
        let outside = Path::new("/other/kept");
        for (p, sz) in [(root, 500), (keep_a, 300), (keep_b, 100), (ghost, 200), (outside, 999)] {
            c.put_full(p, sz, 2, 1, 1000, true, 50);
        }
        let under = c.entries_under(root);
        assert_eq!(under.len(), 4);

        let mut live = std::collections::HashSet::new();
        live.insert(crate::foldercache::norm_key(&keep_a.to_string_lossy()));
        live.insert(crate::foldercache::norm_key(&keep_b.to_string_lossy()));

        let removed = c.prune_missing_under(root, &live);
        assert_eq!(removed.len(), 1);
        assert_eq!(crate::foldercache::norm_key(&removed[0].to_string_lossy()), crate::foldercache::norm_key("/pool/deleted_dir"));
        assert!(c.get(root).is_some());
        assert!(c.get(keep_a).is_some());
        assert!(c.get(keep_b).is_some());
        assert!(c.get(ghost).is_none());
        assert!(c.get(outside).is_some());
    }
}
