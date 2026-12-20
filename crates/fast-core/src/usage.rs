//! Disk usage scanning for the WinDirStat-style view, and the compact
//! snapshot that lets the view appear instantly next time.
//!
//! Unlike the search index, this scanner never keeps a record per file. It
//! keeps one record per *folder* plus a few of the largest files in each, which
//! is all a treemap can draw. A drive with millions of files therefore needs
//! memory proportional to its folder count, not its file count.
//!
//! The finished result is pruned to what the treemap draws and written as a
//! small binary snapshot (names and sizes only; paths are rebuilt from the
//! root on load), so reopening the view shows the last result at once while a
//! fresh scan runs.

use crate::index::default_skip_list;
use crate::treemap::{Analysis, LargeFile, SizeNode, TreeOptions, TypeStat};
use crate::{to_millis, CoreError, Result};
use parking_lot::Mutex;
use rayon::prelude::*;
use serde::{Deserialize, Serialize};
use std::cmp::Reverse;
use std::collections::{BinaryHeap, HashMap};
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicI64, AtomicU32, AtomicU64, Ordering};

/// Largest files remembered per folder; the rest of its files become "(other)".
const BIG_PER_DIR: usize = 32;

/// Live counters a caller can read while a scan runs.
#[derive(Default)]
pub struct ScanProgress {
    /// Files and folders seen so far.
    pub entries: AtomicU64,
    /// Non-directory files seen so far.
    pub files: AtomicU64,
    /// Total size of the files seen so far.
    pub bytes: AtomicU64,
}

/// Which signal produced the expected-total / remaining-items estimate.
#[derive(Serialize, Deserialize, Clone, Copy, Debug, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub enum EstimateSource {
    Index,
    Snapshot,
    Inodes,
    BytesRatio,
}

/// Query filesystem used inode count on Unix (`statvfs`). Returns `None` on non-Unix
/// or filesystems that do not expose inode counts (e.g. FAT/exFAT/virtual mounts).
#[cfg(unix)]
pub fn used_inodes(path: &Path) -> Option<u64> {
    use std::ffi::CString;
    use std::os::unix::ffi::OsStrExt;
    let cstr = CString::new(path.as_os_str().as_bytes()).ok()?;
    let mut st: libc::statvfs = unsafe { std::mem::zeroed() };
    if unsafe { libc::statvfs(cstr.as_ptr(), &mut st) } != 0 {
        return None;
    }
    let total = st.f_files as u64;
    let free = st.f_ffree as u64;
    (total > 0 && total > free).then(|| total - free)
}

#[cfg(not(unix))]
pub fn used_inodes(_path: &Path) -> Option<u64> {
    None
}

/// Estimate `(expected_total, remaining_est, source)` from the best available prior:
/// local index count > previous saved snapshot file count > Unix volume inodes > used-bytes ratio.
/// Always clamps `expected_total >= seen` so `remaining_est` is monotonic and non-negative.
pub fn estimate_remaining(
    seen_files: u64,
    seen_entries: u64,
    seen_bytes: u64,
    index_total: Option<u64>,
    snapshot_files: Option<u64>,
    volume_used_inodes: Option<u64>,
    volume_used_bytes: Option<u64>,
) -> Option<(u64, u64, EstimateSource)> {
    if let Some(idx) = index_total.filter(|&n| n > 0) {
        let expected = idx.max(seen_entries);
        return Some((expected, expected.saturating_sub(seen_entries), EstimateSource::Index));
    }
    if let Some(snap) = snapshot_files.filter(|&n| n > 0) {
        let expected = snap.max(seen_files);
        return Some((expected, expected.saturating_sub(seen_files), EstimateSource::Snapshot));
    }
    if let Some(inodes) = volume_used_inodes.filter(|&n| n > 0) {
        let expected = inodes.max(seen_entries);
        return Some((expected, expected.saturating_sub(seen_entries), EstimateSource::Inodes));
    }
    if let Some(used_bytes) = volume_used_bytes.filter(|&n| n > 0) {
        if seen_files >= 256 && seen_bytes > 0 {
            let est = ((used_bytes as f64 / seen_bytes as f64) * seen_files as f64).round() as u64;
            let expected = est.max(seen_files);
            return Some((expected, expected.saturating_sub(seen_files), EstimateSource::BytesRatio));
        }
    }
    None
}

/// Called now and then during a scan with what has been measured so far.
pub type PartialFn<'a> = &'a (dyn Fn(Analysis) + Sync);

/// Cached subtree statistics supplied to Disk Usage when a folder's metadata is already known and fresh.
#[derive(Clone, Debug)]
pub struct CachedSubtreeHit {
    pub bytes: u64,
    pub files: u64,
    pub folders: u64,
    pub dir_mtime_ms: i64,
    pub empty_folders: u64,
    pub max_depth: u32,
    pub by_type: Vec<(String, u64, u64)>,
    pub largest: Vec<(u64, String, i64)>,
    pub newest: Option<(String, i64)>,
    pub oldest: Option<(String, i64)>,
}

/// Callback checked per visited folder (`(path, live_dir_mtime_ms)` -> verified cached subtree).
pub type CacheLookupFn<'a> = &'a (dyn Fn(&Path, Option<i64>) -> Option<CachedSubtreeHit> + Sync);

/// Cached folder record supplied to synthesize an instant Disk Usage view without walking disk.
#[derive(Clone, Debug)]
pub struct CachedFolderNode {
    pub path: PathBuf,
    pub stats: crate::details::FolderStats,
}

/// Per-directory metadata & listing produced by `scan_with_cache` to write back into shared app caches.
#[derive(Clone, Debug)]
pub struct ScannedDirRecord {
    pub path: PathBuf,
    pub dir_mtime_ms: i64,
    pub bytes: u64,
    pub files: u64,
    pub folders: u64,
    pub empty_folders: u64,
    pub max_depth: u32,
    pub by_type: Vec<crate::details::TypeUsage>,
    pub largest: Vec<crate::details::PathStat>,
    pub newest: Option<crate::details::PathStat>,
    pub oldest: Option<crate::details::PathStat>,
    pub direct_entries: Option<Vec<crate::entry::FileEntry>>,
    pub cached_reused: bool,
}

/// Write-back batch emitted after `scan_with_cache`: discovered folders, enumerated parents for pruning, and counters.
#[derive(Clone, Debug, Default)]
pub struct CacheSyncOutput {
    pub live_dirs: Vec<ScannedDirRecord>,
    pub visited_parents: Vec<(PathBuf, Vec<String>)>,
    pub cache_hits: u64,
    pub scanned_dirs: u64,
}

pub struct UsageOptions<'a> {
    /// Receives partial results (`complete == false`): after a few seconds,
    /// then at growing intervals, so the picture settles slowly.
    pub partial: Option<PartialFn<'a>>,
    /// 0 = one per CPU.
    pub threads: usize,
    pub cancel: Option<&'a AtomicBool>,
    pub progress: Option<&'a ScanProgress>,
    pub skip: Vec<PathBuf>,
    pub tree: TreeOptions,
    /// Optional shared-cache lookup to reuse verified unchanged leaf/cached subtrees without re-reading files.
    pub cache_lookup: Option<CacheLookupFn<'a>>,
    /// When true, captures per-folder stats, listings, and visited-parent child lists into `CacheSyncOutput`.
    pub collect_cache: bool,
}

impl Default for UsageOptions<'_> {
    fn default() -> Self {
        UsageOptions {
            partial: None,
            threads: 0,
            cancel: None,
            progress: None,
            skip: default_skip_list(),
            tree: TreeOptions { max_depth: 6, ..TreeOptions::default() },
            cache_lookup: None,
            collect_cache: false,
        }
    }
}

struct BigFile {
    name: String,
    size: u64,
}

#[derive(Default)]
struct DirData {
    name: String,
    /// Total size of the files directly in this folder.
    files_bytes: u64,
    file_count: u64,
    /// The largest files directly in this folder, in no particular order.
    big: Vec<BigFile>,
    /// Files directly in this folder by type: (type id, bytes, files).
    types: Vec<(u16, u64, u64)>,
    dirs: Vec<DirData>,
}

/// A folder as it is being scanned. Folders register with their parent before
/// their contents are read, so a snapshot taken mid-scan sees everything
/// found so far.
struct LiveDir {
    path: PathBuf,
    name: String,
    dir_mtime_ms: AtomicI64,
    files_bytes: AtomicU64,
    file_count: AtomicU64,
    subtree_folders_offset: AtomicU64,
    empty_folders_offset: AtomicU64,
    cached_depth: AtomicU32,
    cached_reused: AtomicBool,
    big: Mutex<Vec<BigFile>>,
    types: Mutex<Vec<(u16, u64, u64)>>,
    newest: Mutex<Option<crate::details::PathStat>>,
    oldest: Mutex<Option<crate::details::PathStat>>,
    largest_local: Mutex<Vec<(u64, String, i64)>>,
    direct_entries: Mutex<Option<Vec<crate::entry::FileEntry>>>,
    dirs: Mutex<Vec<std::sync::Arc<LiveDir>>>,
}

impl LiveDir {
    fn new(path: PathBuf, name: String) -> Self {
        LiveDir {
            path,
            name,
            dir_mtime_ms: AtomicI64::new(0),
            files_bytes: AtomicU64::new(0),
            file_count: AtomicU64::new(0),
            subtree_folders_offset: AtomicU64::new(0),
            empty_folders_offset: AtomicU64::new(0),
            cached_depth: AtomicU32::new(0),
            cached_reused: AtomicBool::new(false),
            big: Mutex::new(Vec::new()),
            types: Mutex::new(Vec::new()),
            newest: Mutex::new(None),
            oldest: Mutex::new(None),
            largest_local: Mutex::new(Vec::new()),
            direct_entries: Mutex::new(None),
            dirs: Mutex::new(Vec::new()),
        }
    }

    /// A plain copy of what is known now.
    fn freeze(&self) -> DirData {
        DirData {
            name: self.name.clone(),
            files_bytes: self.files_bytes.load(Ordering::Relaxed),
            file_count: self.file_count.load(Ordering::Relaxed),
            big: self.big.lock().iter().map(|b| BigFile { name: b.name.clone(), size: b.size }).collect(),
            types: self.types.lock().clone(),
            dirs: self.dirs.lock().iter().map(|d| d.freeze()).collect(),
        }
    }
}

/// File type names, shared by all threads. Id 0 is "no extension", 1 is the
/// overflow bucket once there are too many distinct types.
struct ExtTable {
    map: Mutex<HashMap<String, u16>>,
    names: Mutex<Vec<String>>,
}

const MAX_TYPES: usize = 4000;

impl ExtTable {
    fn new() -> Self {
        ExtTable { map: Mutex::new(HashMap::new()), names: Mutex::new(vec!["(no extension)".into(), "(other)".into()]) }
    }

    fn id(&self, ext: &str) -> u16 {
        if ext.is_empty() {
            return 0;
        }
        let mut map = self.map.lock();
        if let Some(&id) = map.get(ext) {
            return id;
        }
        let mut names = self.names.lock();
        if names.len() >= MAX_TYPES {
            return 1;
        }
        let id = names.len() as u16;
        names.push(ext.to_string());
        map.insert(ext.to_string(), id);
        id
    }
}

/// The file type of a name: lower-case text after the last dot ("" if none).
fn ext_of(name: &str) -> String {
    match name.rfind('.') {
        Some(i) if i > 0 && i + 1 < name.len() && name.len() - i <= 12 => name[i + 1..].to_ascii_lowercase(),
        _ => String::new(),
    }
}

struct Ctx<'a> {
    exts: ExtTable,
    opts: &'a UsageOptions<'a>,
    /// Smallest size currently in `largest`, so most files skip the lock.
    threshold: AtomicU64,
    largest: Mutex<BinaryHeap<Reverse<(u64, PathBuf, i64)>>>,
    largest_cap: usize,
    cache_hits: AtomicU64,
    scanned_dirs: AtomicU64,
    visited_parents: Mutex<Vec<(PathBuf, Vec<String>)>>,
}

#[cfg(windows)]
fn entry_hidden(meta: &fs::Metadata, _name: &str) -> bool {
    use std::os::windows::fs::MetadataExt;
    (meta.file_attributes() & 0x2) != 0
}

#[cfg(not(windows))]
fn entry_hidden(_meta: &fs::Metadata, name: &str) -> bool {
    name.starts_with('.')
}

fn consider_local_largest(buf: &mut Vec<(u64, String, i64)>, size: u64, path: impl FnOnce() -> String, mtime_secs: i64) {
    const CAP: usize = 10;
    if buf.len() >= CAP && buf.last().is_some_and(|x| size <= x.0) {
        return;
    }
    buf.push((size, path(), mtime_secs));
    buf.sort_unstable_by(|a, b| b.0.cmp(&a.0).then_with(|| a.1.cmp(&b.1)));
    buf.truncate(CAP);
}

fn update_stat_max(slot: &mut Option<crate::details::PathStat>, path: &str, value: i64) {
    if value <= 0 {
        return;
    }
    if slot.as_ref().is_none_or(|cur| value > cur.value) {
        *slot = Some(crate::details::PathStat { path: path.to_string(), value });
    }
}

fn update_stat_min(slot: &mut Option<crate::details::PathStat>, path: &str, value: i64) {
    if value <= 0 {
        return;
    }
    if slot.as_ref().is_none_or(|cur| value < cur.value) {
        *slot = Some(crate::details::PathStat { path: path.to_string(), value });
    }
}

impl Ctx<'_> {
    fn new<'a>(opts: &'a UsageOptions<'a>, largest_cap: usize) -> Ctx<'a> {
        Ctx {
            exts: ExtTable::new(),
            opts,
            threshold: AtomicU64::new(0),
            largest: Mutex::new(BinaryHeap::new()),
            largest_cap,
            cache_hits: AtomicU64::new(0),
            scanned_dirs: AtomicU64::new(0),
            visited_parents: Mutex::new(Vec::new()),
        }
    }

    fn cancelled(&self) -> bool {
        self.opts.cancel.map(|c| c.load(Ordering::Relaxed)).unwrap_or(false)
    }

    fn consider_largest(&self, size: u64, path: impl FnOnce() -> PathBuf, mtime: i64) {
        if size < self.threshold.load(Ordering::Relaxed) {
            return;
        }
        let mut heap = self.largest.lock();
        heap.push(Reverse((size, path(), mtime)));
        if heap.len() > self.largest_cap {
            heap.pop();
        }
        if heap.len() == self.largest_cap {
            if let Some(Reverse((min, _, _))) = heap.peek() {
                self.threshold.store(*min, Ordering::Relaxed);
            }
        }
    }
}

fn scan_dir(path: &Path, node: &std::sync::Arc<LiveDir>, ctx: &Ctx) {
    if ctx.cancelled() {
        return;
    }
    let dir_mtime_ms = if ctx.opts.cache_lookup.is_some() || ctx.opts.collect_cache {
        crate::sizecache::read_dir_mtime_ms(path).unwrap_or(0)
    } else {
        0
    };
    node.dir_mtime_ms.store(dir_mtime_ms, Ordering::Relaxed);

    if let Some(lookup) = ctx.opts.cache_lookup {
        if let Some(hit) = lookup(path, (dir_mtime_ms > 0).then_some(dir_mtime_ms)) {
            ctx.cache_hits.fetch_add(1, Ordering::Relaxed);
            node.cached_reused.store(true, Ordering::Relaxed);
            node.files_bytes.store(hit.bytes, Ordering::Relaxed);
            node.file_count.store(hit.files, Ordering::Relaxed);
            node.subtree_folders_offset.store(hit.folders, Ordering::Relaxed);
            node.empty_folders_offset.store(hit.empty_folders, Ordering::Relaxed);
            node.cached_depth.store(hit.max_depth, Ordering::Relaxed);
            node.dir_mtime_ms.store(if dir_mtime_ms > 0 { dir_mtime_ms } else { hit.dir_mtime_ms }, Ordering::Relaxed);
            let types_mapped: Vec<(u16, u64, u64)> = hit
                .by_type
                .iter()
                .map(|(ext, files, bytes)| (ctx.exts.id(ext), *bytes, *files))
                .collect();
            *node.types.lock() = types_mapped;
            let mut big_local = Vec::new();
            for (sz, p, mt) in &hit.largest {
                ctx.consider_largest(*sz, || PathBuf::from(p), *mt);
                if big_local.len() < BIG_PER_DIR {
                    let fname = Path::new(p).file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_else(|| p.clone());
                    big_local.push(BigFile { name: fname, size: *sz });
                }
            }
            *node.big.lock() = big_local;
            *node.largest_local.lock() = hit.largest;
            if let Some((np, nv)) = hit.newest {
                *node.newest.lock() = Some(crate::details::PathStat { path: np, value: nv });
            }
            if let Some((op, ov)) = hit.oldest {
                *node.oldest.lock() = Some(crate::details::PathStat { path: op, value: ov });
            }
            if let Some(p) = ctx.opts.progress {
                p.entries.fetch_add(hit.files.saturating_add(hit.folders).saturating_add(1), Ordering::Relaxed);
                p.files.fetch_add(hit.files, Ordering::Relaxed);
                p.bytes.fetch_add(hit.bytes, Ordering::Relaxed);
            }
            return;
        }
    }

    let Ok(rd) = fs::read_dir(path) else { return };
    ctx.scanned_dirs.fetch_add(1, Ordering::Relaxed);
    let mut subdirs: Vec<(PathBuf, String)> = Vec::new();
    let (mut seen, mut bytes) = (0u64, 0u64);
    let (mut files_bytes, mut file_count) = (0u64, 0u64);
    let mut big: Vec<BigFile> = Vec::new();
    let mut smallest_big = 0u64;
    let mut local_types: HashMap<String, (u64, u64)> = HashMap::new();
    let mut local_largest: Vec<(u64, String, i64)> = Vec::new();
    let mut newest: Option<crate::details::PathStat> = None;
    let mut oldest: Option<crate::details::PathStat> = None;
    let mut direct_entries = ctx.opts.collect_cache.then(Vec::new);
    let mut any_child = false;

    for e in rd.filter_map(|e| e.ok()) {
        let Ok(ft) = e.file_type() else { continue };
        seen += 1;
        any_child = true;
        let is_symlink = ft.is_symlink();
        let name = e.file_name().to_string_lossy().into_owned();
        if let Some(ref mut entries) = direct_entries {
            if let Ok(meta) = e.metadata() {
                entries.push(crate::entry::FileEntry {
                    name: name.clone(),
                    is_dir: ft.is_dir() && !is_symlink,
                    is_symlink,
                    is_hidden: entry_hidden(&meta, &name),
                    size: if ft.is_dir() || is_symlink { 0 } else { meta.len() },
                    modified: to_millis(meta.modified()),
                    created: to_millis(meta.created()),
                });
            }
        }
        // Links are neither followed nor counted: that avoids cycles and
        // counting the same data twice.
        if is_symlink {
            continue;
        }
        if ft.is_dir() {
            let child = e.path();
            if !ctx.opts.skip.iter().any(|s| s == &child) {
                subdirs.push((child, name));
            }
            continue;
        }
        let Ok(meta) = e.metadata() else { continue };
        let size = meta.len();
        bytes += size;
        files_bytes += size;
        file_count += 1;
        {
            let t = local_types.entry(ext_of(&name)).or_insert((0, 0));
            t.0 += size;
            t.1 += 1;
        }
        if size > 0 && (big.len() < BIG_PER_DIR || size > smallest_big) {
            if big.len() >= BIG_PER_DIR {
                let i = big.iter().enumerate().min_by_key(|(_, b)| b.size).map(|(i, _)| i).unwrap_or(0);
                big.swap_remove(i);
            }
            big.push(BigFile { name: name.clone(), size });
            smallest_big = if big.len() >= BIG_PER_DIR { big.iter().map(|b| b.size).min().unwrap_or(0) } else { 0 };
        }
        let mod_ms = to_millis(meta.modified());
        let mod_secs = mod_ms.map(|ms| ms / 1000).unwrap_or(0);
        if ctx.opts.collect_cache {
            let full_str = e.path().to_string_lossy().into_owned();
            consider_local_largest(&mut local_largest, size, || full_str.clone(), mod_secs);
            if let Some(ms) = mod_ms {
                update_stat_max(&mut newest, &full_str, ms);
                update_stat_min(&mut oldest, &full_str, ms);
            }
        }
        ctx.consider_largest(size, || e.path(), mod_secs);
    }
    if !any_child {
        node.empty_folders_offset.store(1, Ordering::Relaxed);
    }
    node.files_bytes.store(files_bytes, Ordering::Relaxed);
    node.file_count.store(file_count, Ordering::Relaxed);
    *node.big.lock() = big;
    {
        let mut merged: HashMap<u16, (u64, u64)> = HashMap::new();
        for (ext, (b, n)) in local_types {
            let t = merged.entry(ctx.exts.id(&ext)).or_insert((0, 0));
            t.0 += b;
            t.1 += n;
        }
        *node.types.lock() = merged.into_iter().map(|(id, (b, n))| (id, b, n)).collect();
    }
    if ctx.opts.collect_cache {
        *node.largest_local.lock() = local_largest;
        *node.newest.lock() = newest;
        *node.oldest.lock() = oldest;
        *node.direct_entries.lock() = direct_entries;
        let child_keys: Vec<String> = subdirs
            .iter()
            .map(|(p, _)| crate::foldercache::norm_key(&p.to_string_lossy()))
            .collect();
        ctx.visited_parents.lock().push((path.to_path_buf(), child_keys));
    }
    if let Some(p) = ctx.opts.progress {
        p.entries.fetch_add(seen, Ordering::Relaxed);
        p.files.fetch_add(file_count, Ordering::Relaxed);
        p.bytes.fetch_add(bytes, Ordering::Relaxed);
    }
    let kids: Vec<std::sync::Arc<LiveDir>> = subdirs.iter().map(|(p, n)| std::sync::Arc::new(LiveDir::new(p.clone(), n.clone()))).collect();
    *node.dirs.lock() = kids.clone();
    subdirs.par_iter().zip(kids.par_iter()).for_each(|((p, _), k)| scan_dir(p, k, ctx));
}

/// File types under a folder: type id to (bytes, files).
fn type_totals(d: &DirData, out: &mut HashMap<u16, (u64, u64)>) {
    for &(id, b, n) in &d.types {
        let t = out.entry(id).or_insert((0, 0));
        t.0 += b;
        t.1 += n;
    }
    d.dirs.iter().for_each(|c| type_totals(c, out));
}

/// Largest file types kept on each folder of the tree.
const TYPES_PER_NODE: usize = 24;

/// Total bytes and file count under a folder.
fn totals(d: &DirData) -> (u64, u64) {
    d.dirs.iter().map(totals).fold((d.files_bytes, d.file_count), |a, b| (a.0 + b.0, a.1 + b.1))
}

fn build(d: &DirData, path: &Path, display_name: String, opts: &TreeOptions, min_size: u64, depth: u32) -> SizeNode {
    let (size, _) = totals(d);
    let mut node = SizeNode {
        name: display_name,
        path: path.to_string_lossy().into_owned(),
        size,
        is_dir: true,
        children: Vec::new(),
        types: {
            let mut all = HashMap::new();
            type_totals(d, &mut all);
            let mut v: Vec<(u16, u64)> = all.into_iter().map(|(id, (b, _))| (id, b)).collect();
            v.sort_unstable_by_key(|t| Reverse(t.1));
            v.truncate(TYPES_PER_NODE);
            v
        },
    };
    if depth >= opts.max_depth {
        return node;
    }
    // Candidates: sub-folders (sized in full) and this folder's big files.
    let mut cands: Vec<(u64, Option<&DirData>, Option<&BigFile>)> = d
        .dirs
        .iter()
        .map(|c| (totals(c).0, Some(c), None))
        .chain(d.big.iter().map(|b| (b.size, None, Some(b))))
        .collect();
    cands.sort_unstable_by_key(|c| Reverse(c.0));
    let mut kept = 0u64;
    for (i, (s, dir, file)) in cands.into_iter().enumerate() {
        if i >= opts.max_children || s < min_size || s == 0 {
            break;
        }
        kept += s;
        let child_path = PathBuf::from(join_snap_path(
            path,
            dir.map(|c| c.name.as_str()).or(file.map(|f| f.name.as_str())).unwrap_or_default(),
        ));
        node.children.push(match (dir, file) {
            (Some(c), _) => build(c, &child_path, c.name.clone(), opts, min_size, depth + 1),
            (_, Some(f)) => SizeNode {
                name: f.name.clone(),
                path: child_path.to_string_lossy().into_owned(),
                size: f.size,
                is_dir: false,
                children: Vec::new(),
                types: Vec::new(),
            },
            _ => continue,
        });
    }
    if size > kept && !node.children.is_empty() {
        node.children.push(SizeNode {
            name: "(other)".into(),
            path: String::new(),
            size: size - kept,
            is_dir: false,
            children: Vec::new(),
            types: Vec::new(),
        });
    }
    node
}

/// Turn scan data into what the treemap draws.
fn analysis_from(data: &DirData, root: &Path, ctx: &Ctx, complete: bool) -> Analysis {
    let (total, files) = totals(data);
    let min_size = (total as f64 * ctx.opts.tree.min_fraction) as u64;
    let tree = build(data, root, root.to_string_lossy().into_owned(), &ctx.opts.tree, min_size, 0);
    let mut largest: Vec<(u64, PathBuf, i64)> = ctx.largest.lock().iter().map(|Reverse(t)| t.clone()).collect();
    largest.sort_unstable_by(|a, b| b.0.cmp(&a.0).then_with(|| a.1.cmp(&b.1)));
    let mut all = HashMap::new();
    type_totals(data, &mut all);
    let mut types: Vec<TypeStat> = all.into_iter().map(|(ext, (bytes, files))| TypeStat { ext, bytes, files }).collect();
    types.sort_unstable_by_key(|t| Reverse(t.bytes));
    types.truncate(300);
    Analysis {
        ext_names: ctx.exts.names.lock().clone(),
        types,
        tree,
        largest: largest
            .into_iter()
            .map(|(size, path, modified)| LargeFile {
                name: path.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default(),
                path: path.to_string_lossy().into_owned(),
                size,
                modified: modified * 1000,
            })
            .collect(),
        total_bytes: total,
        file_count: files,
        complete,
    }
}

/// First partial result after this long, then at growing gaps up to the cap.
const PARTIAL_FIRST_SECS: f64 = 4.0;
const PARTIAL_GROWTH: f64 = 1.6;
const PARTIAL_MAX_SECS: f64 = 30.0;

struct CollectedSubtree {
    bytes: u64,
    files: u64,
    folders: u64,
    empty_folders: u64,
    max_depth: u32,
    types: HashMap<u16, (u64, u64)>,
    largest: Vec<(u64, String, i64)>,
    newest: Option<crate::details::PathStat>,
    oldest: Option<crate::details::PathStat>,
}

fn collect_cache_records(
    node: &LiveDir,
    ext_names: &[String],
    out: &mut Vec<ScannedDirRecord>,
) -> CollectedSubtree {
    let reused = node.cached_reused.load(Ordering::Relaxed);
    let mut agg = CollectedSubtree {
        bytes: node.files_bytes.load(Ordering::Relaxed),
        files: node.file_count.load(Ordering::Relaxed),
        folders: node.subtree_folders_offset.load(Ordering::Relaxed),
        empty_folders: node.empty_folders_offset.load(Ordering::Relaxed),
        max_depth: node.cached_depth.load(Ordering::Relaxed),
        types: HashMap::new(),
        largest: node.largest_local.lock().clone(),
        newest: node.newest.lock().clone(),
        oldest: node.oldest.lock().clone(),
    };
    for &(id, b, f) in &*node.types.lock() {
        let e = agg.types.entry(id).or_insert((0, 0));
        e.0 += b;
        e.1 += f;
    }

    let kids = node.dirs.lock().clone();
    for k in kids {
        let child = collect_cache_records(&k, ext_names, out);
        agg.bytes += child.bytes;
        agg.files += child.files;
        agg.folders += 1 + child.folders;
        agg.empty_folders += child.empty_folders;
        agg.max_depth = agg.max_depth.max(1 + child.max_depth);
        for (id, (b, f)) in child.types {
            let e = agg.types.entry(id).or_insert((0, 0));
            e.0 += b;
            e.1 += f;
        }
        for (sz, p, mt) in child.largest {
            consider_local_largest(&mut agg.largest, sz, || p, mt);
        }
        if let Some(n) = child.newest {
            update_stat_max(&mut agg.newest, &n.path, n.value);
        }
        if let Some(o) = child.oldest {
            update_stat_min(&mut agg.oldest, &o.path, o.value);
        }
    }

    if !reused {
        let mut by_type: Vec<crate::details::TypeUsage> = agg
            .types
            .iter()
            .filter_map(|(&id, &(bytes, count))| {
                ext_names.get(id as usize).map(|ext| crate::details::TypeUsage {
                    extension: ext.clone(),
                    count,
                    bytes,
                })
            })
            .collect();
        by_type.sort_unstable_by_key(|t| Reverse(t.bytes));
        by_type.truncate(16);

        let largest = agg
            .largest
            .iter()
            .map(|(sz, p, _)| crate::details::PathStat { path: p.clone(), value: *sz as i64 })
            .collect();

        out.push(ScannedDirRecord {
            path: node.path.clone(),
            dir_mtime_ms: node.dir_mtime_ms.load(Ordering::Relaxed),
            bytes: agg.bytes,
            files: agg.files,
            folders: agg.folders,
            empty_folders: agg.empty_folders,
            max_depth: agg.max_depth,
            by_type,
            largest,
            newest: agg.newest.clone(),
            oldest: agg.oldest.clone(),
            direct_entries: node.direct_entries.lock().take(),
            cached_reused: false,
        });
    }

    agg
}

/// Measure everything under `root`, reusing verified cached entries when available and returning
/// the finished `Analysis` together with write-back records for the shared folder caches.
pub fn scan_with_cache(root: &Path, opts: &UsageOptions) -> Option<(Analysis, CacheSyncOutput)> {
    fs::read_dir(root).ok()?;
    let ctx = Ctx::new(opts, opts.tree.largest_files.max(1));
    let threads = if opts.threads == 0 {
        std::thread::available_parallelism().map(|n| n.get()).unwrap_or(4)
    } else {
        opts.threads
    };
    let live = std::sync::Arc::new(LiveDir::new(root.to_path_buf(), root.to_string_lossy().into_owned()));
    let done = AtomicBool::new(false);
    std::thread::scope(|scope| {
        if let Some(partial) = opts.partial {
            let (live, ctx, done) = (&live, &ctx, &done);
            scope.spawn(move || {
                let mut gap = PARTIAL_FIRST_SECS;
                let mut next = std::time::Instant::now() + std::time::Duration::from_secs_f64(gap);
                while !done.load(Ordering::Relaxed) && !ctx.cancelled() {
                    std::thread::sleep(std::time::Duration::from_millis(100));
                    if std::time::Instant::now() >= next {
                        partial(analysis_from(&live.freeze(), root, ctx, false));
                        gap = (gap * PARTIAL_GROWTH).min(PARTIAL_MAX_SECS);
                        next = std::time::Instant::now() + std::time::Duration::from_secs_f64(gap);
                    }
                }
            });
        }
        let run = || scan_dir(root, &live, &ctx);
        match rayon::ThreadPoolBuilder::new()
            .num_threads(threads)
            .thread_name(|i| format!("fast-usage-{i}"))
            .start_handler(|_| crate::proc::lower_thread_priority())
            .build()
        {
            Ok(pool) => pool.install(run),
            Err(_) => run(),
        }
        done.store(true, Ordering::Relaxed);
    });
    if ctx.cancelled() {
        return None;
    }
    let analysis = analysis_from(&live.freeze(), root, &ctx, true);
    let mut sync = CacheSyncOutput {
        live_dirs: Vec::new(),
        visited_parents: std::mem::take(&mut *ctx.visited_parents.lock()),
        cache_hits: ctx.cache_hits.load(Ordering::Relaxed),
        scanned_dirs: ctx.scanned_dirs.load(Ordering::Relaxed),
    };
    if opts.collect_cache {
        collect_cache_records(&live, &analysis.ext_names, &mut sync.live_dirs);
    }
    Some((analysis, sync))
}

/// Measure everything under `root`. Returns `None` if cancelled or the root
/// cannot be read at all.
pub fn scan(root: &Path, opts: &UsageOptions) -> Option<Analysis> {
    scan_with_cache(root, opts).map(|(a, _)| a)
}

/// Synthesize an instant `Analysis` hierarchy from previously cached folder stats (`FolderStatsCache` +
/// `SizeCache`) under `root` without double-counting nested cached subtrees.
pub fn analysis_from_cached_entries(
    root: &Path,
    entries: &[CachedFolderNode],
    tree_opts: &TreeOptions,
) -> Option<Analysis> {
    let root_norm = crate::foldercache::norm_key(&root.to_string_lossy());
    let mut by_key: HashMap<String, CachedFolderNode> = HashMap::new();
    for item in entries {
        let k = crate::foldercache::norm_key(&item.path.to_string_lossy());
        let sep_ok = root_norm.ends_with('/');
        let is_under = k == root_norm || (k.starts_with(&root_norm) && (sep_ok || k[root_norm.len()..].starts_with('/')));
        if is_under {
            by_key.entry(k).or_insert_with(|| item.clone());
        }
    }
    if by_key.is_empty() {
        return None;
    }
    if !by_key.contains_key(&root_norm) {
        // Synthesize virtual root container from direct top-level cached subtrees if root itself wasn't cached.
        let mut total_bytes = 0u64;
        let mut files = 0u64;
        let mut folders = 0u64;
        let mut by_ext: HashMap<String, (u64, u64)> = HashMap::new();
        for (k, node) in &by_key {
            let has_cached_anc = {
                let mut cur = node.path.parent();
                let mut found = false;
                while let Some(p) = cur {
                    let pk = crate::foldercache::norm_key(&p.to_string_lossy());
                    if pk != *k && by_key.contains_key(&pk) {
                        found = true;
                        break;
                    }
                    if pk == root_norm {
                        break;
                    }
                    cur = p.parent();
                }
                found
            };
            if !has_cached_anc {
                total_bytes = total_bytes.saturating_add(node.stats.total_bytes);
                files = files.saturating_add(node.stats.files);
                folders = folders.saturating_add(1 + node.stats.folders);
                for tu in &node.stats.by_type {
                    let e = by_ext.entry(tu.extension.clone()).or_insert((0, 0));
                    e.0 += tu.count;
                    e.1 += tu.bytes;
                }
            }
        }
        let by_type = by_ext
            .into_iter()
            .map(|(extension, (count, bytes))| crate::details::TypeUsage { extension, count, bytes })
            .collect();
        by_key.insert(
            root_norm.clone(),
            CachedFolderNode {
                path: root.to_path_buf(),
                stats: crate::details::FolderStats {
                    files,
                    folders,
                    total_bytes,
                    max_depth: 1,
                    largest: Vec::new(),
                    by_type,
                    newest: None,
                    oldest: None,
                    empty_folders: 0,
                    complete: false,
                },
            },
        );
    }

    // Order deepest paths first so we subtract each cached child subtree from its nearest cached parent cleanly.
    let mut ordered_keys: Vec<String> = by_key.keys().cloned().collect();
    ordered_keys.sort_by_key(|k| Reverse(k.len()));

    let mut children_of: HashMap<String, Vec<String>> = HashMap::new();
    for k in &ordered_keys {
        if *k == root_norm {
            continue;
        }
        let node_path = &by_key[k].path;
        let mut parent_key = root_norm.clone();
        let mut cur = node_path.parent();
        while let Some(p) = cur {
            let pk = crate::foldercache::norm_key(&p.to_string_lossy());
            if by_key.contains_key(&pk) {
                parent_key = pk;
                break;
            }
            if pk == root_norm {
                break;
            }
            cur = p.parent();
        }
        children_of.entry(parent_key).or_default().push(k.clone());
    }

    let opts = UsageOptions { tree: tree_opts.clone(), ..Default::default() };
    let ctx = Ctx::new(&opts, tree_opts.largest_files.max(1));

    let mut dir_map: HashMap<String, DirData> = HashMap::new();
    for k in &ordered_keys {
        let item = &by_key[k];
        let kid_keys = children_of.get(k).cloned().unwrap_or_default();
        let mut child_bytes_sum = 0u64;
        let mut child_files_sum = 0u64;
        let mut child_type_sums: HashMap<String, (u64, u64)> = HashMap::new();
        let mut child_dirs = Vec::with_capacity(kid_keys.len());
        for ck in kid_keys {
            if let Some(cn) = by_key.get(&ck) {
                child_bytes_sum = child_bytes_sum.saturating_add(cn.stats.total_bytes);
                child_files_sum = child_files_sum.saturating_add(cn.stats.files);
                for tu in &cn.stats.by_type {
                    let e = child_type_sums.entry(tu.extension.clone()).or_insert((0, 0));
                    e.0 += tu.count;
                    e.1 += tu.bytes;
                }
            }
            if let Some(cd) = dir_map.remove(&ck) {
                child_dirs.push(cd);
            }
        }
        let direct_bytes = item.stats.total_bytes.saturating_sub(child_bytes_sum);
        let direct_files = item.stats.files.saturating_sub(child_files_sum);
        let mut direct_types = Vec::new();
        for tu in &item.stats.by_type {
            let (cf, cb) = child_type_sums.get(&tu.extension).copied().unwrap_or((0, 0));
            let df = tu.count.saturating_sub(cf);
            let db = tu.bytes.saturating_sub(cb);
            if df > 0 || db > 0 {
                direct_types.push((ctx.exts.id(&tu.extension), db, df));
            }
        }
        for lf in &item.stats.largest {
            let lp = PathBuf::from(&lf.path);
            let sz = lf.value.max(0) as u64;
            ctx.consider_largest(sz, || lp, 0);
        }
        let display_name = if *k == root_norm {
            root.to_string_lossy().into_owned()
        } else {
            item.path
                .file_name()
                .map(|n| n.to_string_lossy().into_owned())
                .unwrap_or_else(|| item.path.to_string_lossy().into_owned())
        };
        dir_map.insert(
            k.clone(),
            DirData {
                name: display_name,
                files_bytes: direct_bytes,
                file_count: direct_files,
                big: Vec::new(),
                types: direct_types,
                dirs: child_dirs,
            },
        );
    }

    let root_data = dir_map.remove(&root_norm)?;
    let root_complete = by_key.get(&root_norm).is_some_and(|n| n.stats.complete);
    Some(analysis_from(&root_data, root, &ctx, root_complete))
}

/// Instant disk-usage `Analysis` synthesized directly from an indexed subtree
/// (used to populate the Disk Usage treemap and breakdown immediately before/while a live walk runs).
pub fn analysis_from_index(idx: &crate::index::Index, root: u32, tree_opts: &TreeOptions) -> Analysis {
    let end = idx.subtree_end(root);
    let span = (end - root) as usize;
    let opts = UsageOptions { tree: tree_opts.clone(), ..Default::default() };
    let ctx = Ctx::new(&opts, tree_opts.largest_files.max(1));

    // Accumulate direct file stats and child folder indices per node in `root..end`.
    let mut dirs: Vec<DirData> = (root..end)
        .map(|id| DirData {
            name: if id == root {
                idx.path_of(root).to_string_lossy().into_owned()
            } else {
                idx.name(id).to_string()
            },
            files_bytes: 0,
            file_count: 0,
            big: Vec::new(),
            types: Vec::new(),
            dirs: Vec::new(),
        })
        .collect();
    let mut dir_types: Vec<HashMap<u16, (u64, u64)>> = vec![HashMap::new(); span];
    let mut dir_children: Vec<Vec<usize>> = vec![Vec::new(); span];

    for id in (root + 1)..end {
        let n = idx.node(id);
        let rel = (id - root) as usize;
        if n.parent == crate::index::NO_PARENT || n.parent < root {
            continue;
        }
        let parent_rel = (n.parent - root) as usize;
        if n.is_dir() {
            dir_children[parent_rel].push(rel);
            continue;
        }
        let size = n.size;
        let name = idx.name(id).to_string();
        let ext_id = ctx.exts.id(&ext_of(&name));
        let p = &mut dirs[parent_rel];
        p.files_bytes += size;
        p.file_count += 1;
        let t = dir_types[parent_rel].entry(ext_id).or_insert((0, 0));
        t.0 += size;
        t.1 += 1;
        if size > 0 {
            if p.big.len() < BIG_PER_DIR {
                p.big.push(BigFile { name, size });
            } else if let Some((min_i, _)) = p.big.iter().enumerate().min_by_key(|(_, b)| b.size) {
                if size > p.big[min_i].size {
                    p.big[min_i] = BigFile { name, size };
                }
            }
        }
        ctx.consider_largest(size, || idx.path_of(id), n.mtime);
    }

    for rel in (0..span).rev() {
        if !idx.node(root + rel as u32).is_dir() {
            continue;
        }
        dirs[rel].types = dir_types[rel].drain().map(|(id, (b, n))| (id, b, n)).collect();
        let kids = std::mem::take(&mut dir_children[rel]);
        for c in kids {
            let child = std::mem::take(&mut dirs[c]);
            dirs[rel].dirs.push(child);
        }
    }

    let root_path = idx.path_of(root);
    analysis_from(&dirs[0], &root_path, &ctx, !idx.truncated)
}

/// Walk a remote or mobile location using a caller-supplied listing callback (e.g. an open
/// SFTP/FTP/WebDAV/MTP `Session`) and produce a full `Analysis` that caches cleanly as a snapshot.
pub fn scan_remote_with(
    root_url: &str,
    root_remote_path: &str,
    mut list_fn: impl FnMut(&str) -> Result<Vec<crate::remote::Entry>>,
    opts: &UsageOptions,
) -> Option<Analysis> {
    let ctx = Ctx::new(opts, opts.tree.largest_files.max(1));
    fn walk(
        dir_url: &str,
        remote_path: &str,
        display_name: String,
        list_fn: &mut dyn FnMut(&str) -> Result<Vec<crate::remote::Entry>>,
        ctx: &Ctx,
    ) -> Option<DirData> {
        if ctx.cancelled() {
            return None;
        }
        let entries = list_fn(remote_path).ok()?;
        let mut files_bytes = 0u64;
        let mut file_count = 0u64;
        let mut big: Vec<BigFile> = Vec::new();
        let mut smallest_big = 0u64;
        let mut local_types: HashMap<String, (u64, u64)> = HashMap::new();
        let mut subdirs: Vec<(String, String, String)> = Vec::new();
        let mut seen = 0u64;

        for e in entries {
            if ctx.cancelled() {
                return None;
            }
            seen += 1;
            if e.is_dir {
                let child_url = format!("{}/{}", dir_url.trim_end_matches('/'), e.name);
                let base_rp = remote_path.trim_end_matches('/');
                let child_rp = if base_rp.is_empty() { format!("/{}", e.name) } else { format!("{base_rp}/{}", e.name) };
                subdirs.push((child_url, child_rp, e.name));
                continue;
            }
            files_bytes += e.size;
            file_count += 1;
            let t = local_types.entry(ext_of(&e.name)).or_insert((0, 0));
            t.0 += e.size;
            t.1 += 1;
            if e.size > 0 && (big.len() < BIG_PER_DIR || e.size > smallest_big) {
                if big.len() >= BIG_PER_DIR {
                    let i = big.iter().enumerate().min_by_key(|(_, b)| b.size).map(|(i, _)| i).unwrap_or(0);
                    big.swap_remove(i);
                }
                big.push(BigFile { name: e.name.clone(), size: e.size });
                smallest_big = if big.len() >= BIG_PER_DIR { big.iter().map(|b| b.size).min().unwrap_or(0) } else { 0 };
            }
            let child_url = format!("{}/{}", dir_url.trim_end_matches('/'), e.name);
            ctx.consider_largest(e.size, || PathBuf::from(&child_url), e.modified.unwrap_or(0));
        }

        if let Some(p) = ctx.opts.progress {
            p.entries.fetch_add(seen, Ordering::Relaxed);
            p.files.fetch_add(file_count, Ordering::Relaxed);
            p.bytes.fetch_add(files_bytes, Ordering::Relaxed);
        }

        let types: Vec<(u16, u64, u64)> = local_types
            .into_iter()
            .map(|(ext, (b, n))| (ctx.exts.id(&ext), b, n))
            .collect();
        let mut dirs = Vec::new();
        for (cu, crp, name) in subdirs {
            if let Some(sub) = walk(&cu, &crp, name, list_fn, ctx) {
                dirs.push(sub);
            } else if ctx.cancelled() {
                return None;
            }
        }
        Some(DirData { name: display_name, files_bytes, file_count, big, types, dirs })
    }

    let root_data = walk(root_url, root_remote_path, root_url.to_string(), &mut list_fn, &ctx)?;
    if ctx.cancelled() {
        return None;
    }
    Some(analysis_from(&root_data, Path::new(root_url), &ctx, true))
}

// ---------------------------------------------------------------------------
// Snapshots
// ---------------------------------------------------------------------------

fn join_snap_path(root: &Path, rel: &str) -> String {
    let r = root.to_string_lossy();
    if crate::remote::is_remote(&r) {
        let r = r.trim_end_matches('/');
        let rel = rel.replace('\\', "/");
        let rel = rel.trim_start_matches('/');
        if rel.is_empty() { r.to_string() } else { format!("{r}/{rel}") }
    } else {
        root.join(rel).to_string_lossy().into_owned()
    }
}

fn strip_snap_prefix(root: &Path, full: &str) -> String {
    let r = root.to_string_lossy();
    if crate::remote::is_remote(&r) {
        let base = r.trim_end_matches('/');
        let f = full.replace('\\', "/");
        f.strip_prefix(base).map(|s| s.trim_start_matches('/').to_string()).unwrap_or(f)
    } else {
        Path::new(full).strip_prefix(root).map(|p| p.to_string_lossy().into_owned()).unwrap_or_else(|_| full.to_string())
    }
}

const SNAPSHOT_VERSION: u32 = 3;

#[derive(Serialize, Deserialize)]
struct SnapNode {
    name: String,
    size: u64,
    is_dir: bool,
    types: Vec<(u16, u64)>,
    children: Vec<SnapNode>,
}

#[derive(Serialize, Deserialize)]
struct SnapLarge {
    /// Path below the scan root.
    rel: String,
    size: u64,
    modified: i64,
}

#[derive(Serialize, Deserialize)]
struct Snapshot {
    version: u32,
    root: String,
    taken_at: i64,
    total_bytes: u64,
    file_count: u64,
    /// False for a checkpoint written while a scan was still running.
    complete: bool,
    ext_names: Vec<String>,
    types: Vec<(u16, u64, u64)>,
    tree: SnapNode,
    largest: Vec<SnapLarge>,
}

fn compact(n: &SizeNode, is_root: bool) -> SnapNode {
    SnapNode {
        // Paths are rebuilt from the root, so only the last segment is kept.
        name: if is_root { String::new() } else { n.name.clone() },
        size: n.size,
        is_dir: n.is_dir,
        types: n.types.clone(),
        children: n.children.iter().map(|c| compact(c, false)).collect(),
    }
}

fn expand(n: &SnapNode, path: &Path, display: String) -> SizeNode {
    SizeNode {
        name: display,
        // The "(other)" bucket has no path: it is not a real item.
        path: if n.name == "(other)" { String::new() } else { path.to_string_lossy().into_owned() },
        size: n.size,
        is_dir: n.is_dir,
        types: n.types.clone(),
        children: n
            .children
            .iter()
            .map(|c| {
                let child = PathBuf::from(join_snap_path(path, &c.name));
                expand(c, &child, c.name.clone())
            })
            .collect(),
    }
}

/// Stable file name for a root: FNV-1a of its lower-cased path.
fn key(root: &Path) -> String {
    let mut h: u64 = 0xcbf29ce484222325;
    for b in root.to_string_lossy().to_lowercase().bytes() {
        h ^= b as u64;
        h = h.wrapping_mul(0x100000001b3);
    }
    format!("{h:016x}.bin")
}

pub fn snapshot_file(dir: &Path, root: &Path) -> PathBuf {
    dir.join(key(root))
}

/// Save a finished analysis of `root`. Overwrites the previous snapshot.
pub fn save_snapshot(dir: &Path, root: &Path, a: &Analysis, taken_at: i64) -> Result<()> {
    fs::create_dir_all(dir).map_err(|e| CoreError::io(dir, e))?;
    let snap = Snapshot {
        version: SNAPSHOT_VERSION,
        root: root.to_string_lossy().into_owned(),
        taken_at,
        total_bytes: a.total_bytes,
        file_count: a.file_count,
        complete: a.complete,
        ext_names: a.ext_names.clone(),
        types: a.types.iter().map(|t| (t.ext, t.bytes, t.files)).collect(),
        tree: compact(&a.tree, true),
        largest: a
            .largest
            .iter()
            .map(|l| SnapLarge {
                rel: strip_snap_prefix(root, &l.path),
                size: l.size,
                modified: l.modified,
            })
            .collect(),
    };
    use std::sync::atomic::{AtomicU64, Ordering};
    static TMP_SEQ: AtomicU64 = AtomicU64::new(0);
    let bytes = bincode::serialize(&snap).map_err(|e| CoreError::Invalid(e.to_string()))?;
    let file = snapshot_file(dir, root);
    let seq = TMP_SEQ.fetch_add(1, Ordering::Relaxed);
    let name = file.file_name().and_then(|n| n.to_str()).unwrap_or("usage");
    let tmp = file.with_file_name(format!("{name}.{}.{seq}.tmp", std::process::id()));
    let res = fs::write(&tmp, bytes)
        .map_err(|e| CoreError::io(&tmp, e))
        .and_then(|_| fs::rename(&tmp, &file).map_err(|e| CoreError::io(&file, e)));
    if res.is_err() {
        let _ = fs::remove_file(&tmp);
    }
    res
}

/// Load the last snapshot of `root` and when it was taken (Unix seconds).
/// A missing, damaged or outdated file simply yields `None`.
pub fn load_snapshot(dir: &Path, root: &Path) -> Option<(Analysis, i64)> {
    let bytes = fs::read(snapshot_file(dir, root)).ok()?;
    let snap: Snapshot = bincode::deserialize(&bytes).ok()?;
    if snap.version != SNAPSHOT_VERSION || Path::new(&snap.root) != root {
        return None;
    }
    let tree = expand(&snap.tree, root, root.to_string_lossy().into_owned());
    let largest = snap
        .largest
        .into_iter()
        .map(|l| {
            let full = join_snap_path(root, &l.rel);
            let name = Path::new(&full).file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
            LargeFile {
                name,
                path: full,
                size: l.size,
                modified: l.modified,
            }
        })
        .collect();
    Some((
        Analysis {
            tree,
            largest,
            total_bytes: snap.total_bytes,
            file_count: snap.file_count,
            complete: snap.complete,
            ext_names: snap.ext_names,
            types: snap.types.into_iter().map(|(ext, bytes, files)| TypeStat { ext, bytes, files }).collect(),
        },
        snap.taken_at,
    ))
}

/// The root a snapshot file was taken of, read from its header alone (the
/// version number, then the root as a length-prefixed string).
fn snapshot_root(file: &Path) -> Option<String> {
    use std::io::Read;
    let mut f = fs::File::open(file).ok()?;
    let mut head = [0u8; 12];
    f.read_exact(&mut head).ok()?;
    let len = u64::from_le_bytes(head[4..12].try_into().ok()?) as usize;
    if len > 4096 {
        return None;
    }
    let mut buf = vec![0u8; len];
    f.read_exact(&mut buf).ok()?;
    String::from_utf8(buf).ok()
}

/// Lightweight header-only stats of disk-usage snapshots under `root`:
/// `(dir_files, dir_bytes, total_files, total_bytes, has_exact_root)`.
pub fn snapshots_stats_under(dir: &Path, root: &Path) -> (usize, u64, usize, u64, bool) {
    let rule = root.to_string_lossy().into_owned();
    let Ok(rd) = fs::read_dir(dir) else {
        return (0, 0, 0, 0, false);
    };
    let (mut dir_files, mut dir_bytes, mut total_files, mut total_bytes, mut exact) = (0usize, 0u64, 0usize, 0u64, false);
    for e in rd.filter_map(|e| e.ok()) {
        let path = e.path();
        if path.extension().is_none_or(|x| x != "bin") {
            continue;
        }
        let len = e.metadata().map(|m| m.len()).unwrap_or(0);
        total_files += 1;
        total_bytes += len;
        let Some(r) = snapshot_root(&path) else { continue };
        if crate::cachepolicy::is_under(Path::new(&r), &rule) {
            dir_files += 1;
            dir_bytes += len;
            if crate::cachepolicy::is_under(root, &r) {
                exact = true;
            }
        }
    }
    (dir_files, dir_bytes, total_files, total_bytes, exact)
}

/// Delete the saved analyses of `root` and of every folder or drive below it.
/// Returns how many files and bytes went.
pub fn remove_snapshots_under(dir: &Path, root: &Path) -> (usize, u64) {
    let rule = root.to_string_lossy().into_owned();
    let Ok(rd) = fs::read_dir(dir) else { return (0, 0) };
    let (mut files, mut bytes) = (0, 0);
    for e in rd.filter_map(|e| e.ok()) {
        let path = e.path();
        if path.extension().is_none_or(|x| x != "bin") {
            continue;
        }
        let Some(r) = snapshot_root(&path) else { continue };
        if crate::cachepolicy::is_under(Path::new(&r), &rule) {
            let len = e.metadata().map(|m| m.len()).unwrap_or(0);
            if fs::remove_file(&path).is_ok() {
                files += 1;
                bytes += len;
            }
        }
    }
    (files, bytes)
}

/// Keep the snapshot folder small: drop the oldest files beyond `max_files`
/// or `max_bytes` in total.
pub fn prune_snapshots(dir: &Path, max_files: usize, max_bytes: u64) {
    let Ok(rd) = fs::read_dir(dir) else { return };
    let mut files: Vec<(std::time::SystemTime, u64, PathBuf)> = rd
        .filter_map(|e| e.ok())
        .filter(|e| e.path().extension().is_some_and(|x| x == "bin"))
        .filter_map(|e| {
            let m = e.metadata().ok()?;
            Some((m.modified().ok()?, m.len(), e.path()))
        })
        .collect();
    files.sort_by_key(|f| Reverse(f.0)); // newest first
    let (mut count, mut bytes) = (0usize, 0u64);
    for (_, len, path) in files {
        count += 1;
        bytes += len;
        if count > max_files || bytes > max_bytes {
            let _ = fs::remove_file(path);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// root/ photos/{a.jpg 9000, b.jpg 4000, raw/c.raw 20000}  docs/{d.txt 100}  n.txt 10
    fn sample() -> tempfile::TempDir {
        let d = tempfile::tempdir().unwrap();
        let p = d.path();
        fs::create_dir_all(p.join("photos/raw")).unwrap();
        fs::create_dir_all(p.join("docs")).unwrap();
        fs::create_dir_all(p.join("empty")).unwrap();
        for (f, n) in [("photos/a.jpg", 9000), ("photos/b.jpg", 4000), ("photos/raw/c.raw", 20000), ("docs/d.txt", 100), ("n.txt", 10)] {
            fs::write(p.join(f), vec![7u8; n]).unwrap();
        }
        d
    }

    fn full() -> UsageOptions<'static> {
        UsageOptions { tree: TreeOptions { min_fraction: 0.0, ..TreeOptions::default() }, skip: vec![], ..Default::default() }
    }

    #[test]
    fn measures_folders_and_files() {
        let d = sample();
        let a = scan(d.path(), &full()).unwrap();
        assert_eq!(a.total_bytes, 33110);
        assert_eq!(a.file_count, 5);
        assert_eq!(a.tree.size, 33110);
        let names: Vec<&str> = a.tree.children.iter().map(|c| c.name.as_str()).collect();
        assert_eq!(names, vec!["photos", "docs", "n.txt"]);
        assert_eq!(a.tree.children[0].size, 33000);
        assert_eq!(a.largest[0].name, "c.raw");
        assert_eq!(a.largest.len(), 5);
        assert!(a.largest.windows(2).all(|w| w[0].size >= w[1].size));
        assert!(a.tree.children[0].path.ends_with("photos"));
    }

    #[test]
    fn every_folder_equals_the_sum_of_its_children() {
        let d = sample();
        let a = scan(d.path(), &full()).unwrap();
        fn check(n: &SizeNode) {
            if !n.children.is_empty() {
                assert_eq!(n.size, n.children.iter().map(|c| c.size).sum::<u64>(), "{}", n.name);
                n.children.iter().for_each(check);
            }
        }
        check(&a.tree);
    }

    #[test]
    fn small_files_and_excess_children_fold_into_other() {
        let d = tempfile::tempdir().unwrap();
        for i in 0..5 {
            fs::write(d.path().join(format!("f{i}")), vec![0u8; 100 * (i + 1)]).unwrap();
        }
        let opts = UsageOptions {
            tree: TreeOptions { max_children: 2, min_fraction: 0.0, max_depth: 3, largest_files: 3 },
            skip: vec![],
            ..Default::default()
        };
        let a = scan(d.path(), &opts).unwrap();
        assert_eq!(a.tree.children.len(), 3);
        assert_eq!(a.tree.children[2].name, "(other)");
        assert_eq!(a.tree.children[2].size, 1500 - 500 - 400);
        assert_eq!(a.tree.children[2].path, "");
        assert_eq!(a.largest.len(), 3);
        assert_eq!(a.total_bytes, 1500);
    }

    #[test]
    fn many_files_in_one_folder_are_still_totalled() {
        let d = tempfile::tempdir().unwrap();
        for i in 0..200u32 {
            fs::write(d.path().join(format!("f{i:03}")), vec![0u8; 10 + i as usize]).unwrap();
        }
        let a = scan(d.path(), &full()).unwrap();
        assert_eq!(a.file_count, 200);
        assert_eq!(a.total_bytes, (0..200u64).map(|i| 10 + i).sum::<u64>());
        // Only BIG_PER_DIR files are kept as tiles; the rest is one bucket.
        assert_eq!(a.tree.children.len(), BIG_PER_DIR + 1);
        assert_eq!(a.tree.children.iter().map(|c| c.size).sum::<u64>(), a.total_bytes);
        assert_eq!(a.largest[0].size, 10 + 199);
    }

    #[test]
    fn counts_progress_and_honours_cancel() {
        let d = sample();
        let progress = ScanProgress::default();
        let a = scan(d.path(), &UsageOptions { progress: Some(&progress), ..full() }).unwrap();
        assert_eq!(progress.bytes.load(Ordering::Relaxed), a.total_bytes);
        // 5 files + 4 folders (photos, raw, docs, empty).
        assert_eq!(progress.entries.load(Ordering::Relaxed), 9);

        let cancel = AtomicBool::new(true);
        assert!(scan(d.path(), &UsageOptions { cancel: Some(&cancel), ..full() }).is_none());
        assert!(scan(&d.path().join("missing"), &full()).is_none());
    }

    #[test]
    fn skipped_folders_are_left_out() {
        let d = sample();
        let skip = vec![d.path().join("photos")];
        let a = scan(d.path(), &UsageOptions { skip, ..full() }).unwrap();
        assert_eq!(a.total_bytes, 110);
    }

    #[cfg(unix)]
    #[test]
    fn symlinks_are_not_followed_or_counted() {
        let d = sample();
        std::os::unix::fs::symlink(d.path().join("photos"), d.path().join("loop")).unwrap();
        std::os::unix::fs::symlink(d.path(), d.path().join("photos/up")).unwrap();
        let a = scan(d.path(), &full()).unwrap();
        assert_eq!(a.total_bytes, 33110);
    }

    #[test]
    fn snapshot_round_trips_and_is_small() {
        let d = sample();
        let store = tempfile::tempdir().unwrap();
        let a = scan(d.path(), &full()).unwrap();
        save_snapshot(store.path(), d.path(), &a, 1_700_000_000).unwrap();
        let (b, at) = load_snapshot(store.path(), d.path()).unwrap();
        assert_eq!(at, 1_700_000_000);
        assert_eq!(b.total_bytes, a.total_bytes);
        assert_eq!(b.file_count, a.file_count);
        fn flatten(n: &SizeNode, out: &mut Vec<(String, String, u64, bool)>) {
            out.push((n.name.clone(), n.path.clone(), n.size, n.is_dir));
            n.children.iter().for_each(|c| flatten(c, out));
        }
        let (mut x, mut y) = (vec![], vec![]);
        flatten(&a.tree, &mut x);
        flatten(&b.tree, &mut y);
        assert_eq!(x, y, "paths, sizes and kinds survive the round trip");
        let paths = |l: &[LargeFile]| l.iter().map(|f| (f.path.clone(), f.size, f.modified)).collect::<Vec<_>>();
        assert_eq!(paths(&a.largest), paths(&b.largest));
        let len = fs::metadata(snapshot_file(store.path(), d.path())).unwrap().len();
        assert!(len < 2048, "snapshot of a tiny tree is {len} bytes");
    }

    #[test]
    fn file_types_are_counted_per_folder_and_overall() {
        let d = tempfile::tempdir().unwrap();
        fs::create_dir(d.path().join("sub")).unwrap();
        fs::write(d.path().join("a.TXT"), vec![0u8; 100]).unwrap();
        fs::write(d.path().join("b.txt"), vec![0u8; 50]).unwrap();
        fs::write(d.path().join("noext"), vec![0u8; 10]).unwrap();
        fs::write(d.path().join("sub/c.png"), vec![0u8; 400]).unwrap();
        let a = scan(d.path(), &full()).unwrap();
        let name = |id: u16| a.ext_names[id as usize].clone();
        let overall: Vec<(String, u64, u64)> = a.types.iter().map(|t| (name(t.ext), t.bytes, t.files)).collect();
        assert_eq!(overall[0], ("png".to_string(), 400, 1));
        assert!(overall.contains(&("txt".to_string(), 150, 2)), "{overall:?}");
        assert!(overall.contains(&("(no extension)".to_string(), 10, 1)));
        let sub = a.tree.children.iter().find(|c| c.name == "sub").unwrap();
        assert_eq!(sub.types.iter().map(|t| (name(t.0), t.1)).collect::<Vec<_>>(), vec![("png".to_string(), 400)]);
    }

    #[test]
    fn partial_checkpoints_keep_their_flag() {
        let d = sample();
        let store = tempfile::tempdir().unwrap();
        let mut a = scan(d.path(), &full()).unwrap();
        assert!(a.complete);
        a.complete = false;
        save_snapshot(store.path(), d.path(), &a, 5).unwrap();
        let (b, _) = load_snapshot(store.path(), d.path()).unwrap();
        assert!(!b.complete, "a checkpoint must not pass for a finished scan");
    }

    #[test]
    fn a_live_tree_can_be_read_mid_scan() {
        let live = std::sync::Arc::new(LiveDir::new(PathBuf::from("root"), "root".into()));
        live.files_bytes.store(100, Ordering::Relaxed);
        live.file_count.store(2, Ordering::Relaxed);
        let child = std::sync::Arc::new(LiveDir::new(PathBuf::from("root/sub"), "sub".into()));
        child.files_bytes.store(50, Ordering::Relaxed);
        child.file_count.store(1, Ordering::Relaxed);
        live.dirs.lock().push(child);
        // A folder that is registered but not read yet counts as empty, not as an error.
        live.dirs.lock().push(std::sync::Arc::new(LiveDir::new(PathBuf::from("root/pending"), "pending".into())));
        let (bytes, files) = totals(&live.freeze());
        assert_eq!((bytes, files), (150, 3));
    }

    #[test]
    fn bad_or_foreign_snapshots_are_ignored() {
        let d = sample();
        let store = tempfile::tempdir().unwrap();
        assert!(load_snapshot(store.path(), d.path()).is_none());
        fs::write(snapshot_file(store.path(), d.path()), b"not a snapshot").unwrap();
        assert!(load_snapshot(store.path(), d.path()).is_none());
        let a = scan(d.path(), &full()).unwrap();
        save_snapshot(store.path(), d.path(), &a, 1).unwrap();
        // Same file name, different root recorded inside: rejected.
        let other = d.path().join("photos");
        fs::copy(snapshot_file(store.path(), d.path()), snapshot_file(store.path(), &other)).unwrap();
        assert!(load_snapshot(store.path(), &other).is_none());
    }

    #[test]
    fn snapshots_of_one_place_can_be_removed() {
        let (a, b) = (sample(), sample());
        let store = tempfile::tempdir().unwrap();
        for d in [&a, &b] {
            let an = scan(d.path(), &full()).unwrap();
            save_snapshot(store.path(), d.path(), &an, 1).unwrap();
        }
        assert_eq!(snapshot_root(&snapshot_file(store.path(), a.path())).as_deref(), Some(a.path().to_str().unwrap()));
        let (files, bytes) = remove_snapshots_under(store.path(), a.path());
        assert_eq!((files, bytes > 0), (1, true));
        assert!(load_snapshot(store.path(), a.path()).is_none());
        assert!(load_snapshot(store.path(), b.path()).is_some());
        assert_eq!(remove_snapshots_under(store.path(), Path::new("/nowhere")).0, 0);
    }

    #[test]
    fn old_snapshots_are_pruned() {
        let store = tempfile::tempdir().unwrap();
        for i in 0..5 {
            fs::write(store.path().join(format!("{i}.bin")), vec![0u8; 100]).unwrap();
            std::thread::sleep(std::time::Duration::from_millis(15));
        }
        prune_snapshots(store.path(), 3, u64::MAX);
        assert_eq!(fs::read_dir(store.path()).unwrap().count(), 3);
        assert!(store.path().join("4.bin").exists(), "newest are kept");
        prune_snapshots(store.path(), 10, 150);
        assert_eq!(fs::read_dir(store.path()).unwrap().count(), 1);
    }

    #[test]
    fn analysis_from_index_matches_totals_types_and_largest() {
        let d = sample();
        let idx = crate::index::Index::scan(&[d.path().to_path_buf()], &crate::index::ScanOptions { threads: 1, ..Default::default() });
        let a = analysis_from_index(&idx, 0, &TreeOptions { min_fraction: 0.0, ..Default::default() });
        assert_eq!(a.total_bytes, 33110);
        assert_eq!(a.file_count, 5);
        assert!(!a.ext_names.is_empty());
        assert!(!a.types.is_empty());
        assert_eq!(a.largest[0].name, "c.raw");
        assert!(a.complete);
    }

    #[test]
    fn remaining_estimate_prefers_index_then_snapshot_then_inodes_then_bytes_ratio() {
        let progress = ScanProgress::default();
        let d = sample();
        let a = scan(d.path(), &UsageOptions { progress: Some(&progress), ..full() }).unwrap();
        assert_eq!(progress.files.load(Ordering::Relaxed), a.file_count);
        assert_eq!(progress.files.load(Ordering::Relaxed), 5);

        assert_eq!(
            estimate_remaining(100, 120, 10_000, Some(500), Some(400), Some(300), Some(90_000)),
            Some((500, 380, EstimateSource::Index))
        );
        assert_eq!(
            estimate_remaining(100, 120, 10_000, None, Some(400), Some(300), Some(90_000)),
            Some((400, 300, EstimateSource::Snapshot))
        );
        // Monotonic clamping when folder grew past prior snapshot:
        assert_eq!(
            estimate_remaining(450, 500, 50_000, None, Some(400), None, None),
            Some((450, 0, EstimateSource::Snapshot))
        );
        assert_eq!(
            estimate_remaining(100, 120, 10_000, None, None, Some(1000), Some(90_000)),
            Some((1000, 880, EstimateSource::Inodes))
        );
        // Bytes ratio requires a fair sample of >= 256 files first:
        assert_eq!(estimate_remaining(100, 120, 10_000, None, None, None, Some(90_000)), None);
        assert_eq!(
            estimate_remaining(300, 340, 30_000, None, None, None, Some(90_000)),
            Some((900, 600, EstimateSource::BytesRatio))
        );
    }

    #[test]
    fn concurrent_live_dir_freeze_zero_bytes_edge_and_600_file_scan_budget() {
        // Zero-byte ratio edge cases must never divide by zero or panic.
        assert_eq!(estimate_remaining(500, 600, 0, None, None, None, Some(100_000)), None);
        assert_eq!(estimate_remaining(500, 600, 10_000, None, None, None, Some(0)), None);

        // Concurrent LiveDir mutations + freeze() readers across 6 threads.
        let root = std::sync::Arc::new(LiveDir::new(PathBuf::from("root"), "root".into()));
        let r2 = root.clone();
        crate::test_strict::strict_concurrent("usage.livedir_race", 6, move |tid| {
            let sub = std::sync::Arc::new(LiveDir::new(PathBuf::from(format!("root/w_{tid}")), format!("w_{tid}")));
            sub.file_count.store(10, Ordering::Relaxed);
            sub.files_bytes.store(1024, Ordering::Relaxed);
            r2.dirs.lock().push(sub);
            let _ = totals(&r2.freeze());
        });
        let (b, f) = totals(&root.freeze());
        assert_eq!((b, f), (6 * 1024, 6 * 10));

        // 600-file disk usage scan + snapshot save completes fast.
        let d = tempfile::tempdir().unwrap();
        for folder in 0..12 {
            let sub = d.path().join(format!("pkg_{folder:02}"));
            fs::create_dir_all(&sub).unwrap();
            for item in 0..50 {
                fs::write(sub.join(format!("f_{item:02}.dat")), b"abcd").unwrap();
            }
        }
        let analyzed = crate::test_strict::strict_budget_ms("usage.scan_600", 500, || {
            scan(d.path(), &full()).unwrap_or_else(|| {
                crate::test_strict::log_error("usage.scan_600_res", "scan returned None unexpectedly");
                panic!("scan returned None")
            })
        });
        assert_eq!(analyzed.file_count, 600);
        assert_eq!(analyzed.total_bytes, 2_400);
    }

    #[test]
    fn scan_with_cache_reuses_unchanged_leaf_hits_and_captures_listings_and_stats() {
        let d = sample();
        let photos_raw = d.path().join("photos/raw");
        let docs = d.path().join("docs");
        let photos_raw_mt = crate::sizecache::read_dir_mtime_ms(&photos_raw).unwrap_or(1000).max(1);

        let lookup = |p: &Path, live_mt: Option<i64>| -> Option<CachedSubtreeHit> {
            if p == photos_raw && live_mt.is_none_or(|m| m == photos_raw_mt) {
                Some(CachedSubtreeHit {
                    bytes: 20_000,
                    files: 1,
                    folders: 0,
                    dir_mtime_ms: photos_raw_mt,
                    empty_folders: 0,
                    max_depth: 0,
                    by_type: vec![("raw".into(), 1, 20_000)],
                    largest: vec![(20_000, photos_raw.join("c.raw").to_string_lossy().into_owned(), 1)],
                    newest: None,
                    oldest: None,
                })
            } else {
                None
            }
        };

        let opts = UsageOptions {
            cache_lookup: Some(&lookup),
            collect_cache: true,
            tree: TreeOptions { min_fraction: 0.0, ..Default::default() },
            skip: vec![],
            ..Default::default()
        };
        let (analysis, sync) = scan_with_cache(d.path(), &opts).unwrap();
        assert_eq!(analysis.total_bytes, 33_110);
        assert_eq!(analysis.file_count, 5);
        assert_eq!(analysis.largest[0].name, "c.raw");
        assert_eq!(sync.cache_hits, 1, "unchanged cached leaf photos/raw must hit cache");
        assert_eq!(sync.scanned_dirs, 4, "only root, photos, docs, empty scanned on disk");
        assert_eq!(sync.live_dirs.len(), 4, "reused cache node does not duplicate live write-back");

        let docs_rec = sync.live_dirs.iter().find(|r| r.path == docs).unwrap();
        assert_eq!(docs_rec.bytes, 100);
        assert_eq!(docs_rec.files, 1);
        assert!(docs_rec.direct_entries.as_ref().is_some_and(|e| e.len() == 1 && e[0].name == "d.txt"));

        let root_parent = sync.visited_parents.iter().find(|(p, _)| p == d.path()).unwrap();
        assert_eq!(root_parent.1.len(), 3);
    }

    #[test]
    fn analysis_from_cached_entries_avoids_double_counting_and_synthesizes_1k_folders_fast() {
        let root = Path::new("/vol");
        let a = Path::new("/vol/a");
        let b = Path::new("/vol/b");
        let nodes = vec![
            CachedFolderNode {
                path: root.to_path_buf(),
                stats: crate::details::FolderStats {
                    files: 15,
                    folders: 2,
                    total_bytes: 1_500,
                    max_depth: 1,
                    largest: vec![crate::details::PathStat { path: "/vol/a/big.bin".into(), value: 900 }],
                    by_type: vec![crate::details::TypeUsage { extension: "bin".into(), count: 15, bytes: 1_500 }],
                    newest: None,
                    oldest: None,
                    empty_folders: 0,
                    complete: true,
                },
            },
            CachedFolderNode {
                path: a.to_path_buf(),
                stats: crate::details::FolderStats {
                    files: 10,
                    folders: 0,
                    total_bytes: 1_000,
                    max_depth: 0,
                    largest: vec![crate::details::PathStat { path: "/vol/a/big.bin".into(), value: 900 }],
                    by_type: vec![crate::details::TypeUsage { extension: "bin".into(), count: 10, bytes: 1_000 }],
                    newest: None,
                    oldest: None,
                    empty_folders: 0,
                    complete: true,
                },
            },
            CachedFolderNode {
                path: b.to_path_buf(),
                stats: crate::details::FolderStats {
                    files: 2,
                    folders: 0,
                    total_bytes: 200,
                    max_depth: 0,
                    largest: vec![],
                    by_type: vec![crate::details::TypeUsage { extension: "bin".into(), count: 2, bytes: 200 }],
                    newest: None,
                    oldest: None,
                    empty_folders: 0,
                    complete: true,
                },
            },
        ];
        let synthesized = analysis_from_cached_entries(root, &nodes, &TreeOptions { min_fraction: 0.0, ..Default::default() }).unwrap();
        assert_eq!(synthesized.total_bytes, 1_500, "parent total must equal root total with zero double-counting");
        assert_eq!(synthesized.file_count, 15);
        assert!(synthesized.complete);
        assert_eq!(synthesized.tree.children[0].name, "a");
        assert_eq!(synthesized.tree.children[0].size, 1_000);

        let mut bulk = Vec::with_capacity(1_000);
        for i in 0..1_000u64 {
            bulk.push(CachedFolderNode {
                path: PathBuf::from(format!("/vol/sub_{:04}", i)),
                stats: crate::details::FolderStats {
                    files: 10,
                    folders: 0,
                    total_bytes: 4096 + i,
                    max_depth: 0,
                    largest: vec![],
                    by_type: vec![crate::details::TypeUsage { extension: "dat".into(), count: 10, bytes: 4096 + i }],
                    newest: None,
                    oldest: None,
                    empty_folders: 0,
                    complete: true,
                },
            });
        }
        let bulk_res = crate::test_strict::strict_budget_ms("usage.synth_1k_cached", 80, || {
            analysis_from_cached_entries(root, &bulk, &TreeOptions::default()).unwrap()
        });
        assert_eq!(bulk_res.file_count, 10_000);
    }

    #[test]
    fn scan_with_cache_concurrent_incremental_reuse_hits_perf_budget() {
        let d = tempfile::tempdir().unwrap();
        let mut leaves = Vec::with_capacity(20);
        for i in 0..20 {
            let sub = d.path().join(format!("mod_{i:02}"));
            fs::create_dir_all(&sub).unwrap();
            for j in 0..20 {
                fs::write(sub.join(format!("item_{j:02}.dat")), vec![5u8; 128]).unwrap();
            }
            leaves.push(sub);
        }
        let first_opts = UsageOptions {
            threads: 4,
            collect_cache: true,
            tree: TreeOptions { min_fraction: 0.0, ..Default::default() },
            skip: vec![],
            ..Default::default()
        };
        let (first_analysis, first_sync) = scan_with_cache(d.path(), &first_opts).unwrap();
        assert_eq!(first_analysis.file_count, 400);
        assert_eq!(first_analysis.total_bytes, 400 * 128);

        // Cache all 20 leaf records keyed by path.
        let mut cached_leaves: HashMap<PathBuf, (ScannedDirRecord, i64)> = HashMap::new();
        for rec in first_sync.live_dirs {
            if rec.folders == 0 && rec.path != d.path() {
                let mt = rec.dir_mtime_ms.max(1);
                cached_leaves.insert(rec.path.clone(), (rec, mt));
            }
        }
        assert_eq!(cached_leaves.len(), 20);

        // Modify leaf #7 externally (force mtime drift so filesystem timestamp granularity never interferes).
        let dirty_leaf = leaves[7].clone();
        fs::write(dirty_leaf.join("added.dat"), vec![9u8; 256]).unwrap();
        if let Some((_, mt)) = cached_leaves.get_mut(&dirty_leaf) {
            *mt = mt.saturating_sub(10_000);
        }

        let lookup = |p: &Path, live_mt: Option<i64>| -> Option<CachedSubtreeHit> {
            let (rec, cached_mt) = cached_leaves.get(p)?;
            if live_mt.is_none_or(|m| m != *cached_mt) {
                return None;
            }
            Some(CachedSubtreeHit {
                bytes: rec.bytes,
                files: rec.files,
                folders: 0,
                dir_mtime_ms: *cached_mt,
                empty_folders: rec.empty_folders,
                max_depth: rec.max_depth,
                by_type: rec.by_type.iter().map(|t| (t.extension.clone(), t.count, t.bytes)).collect(),
                largest: rec.largest.iter().map(|l| (l.value.max(0) as u64, l.path.clone(), 0)).collect(),
                newest: None,
                oldest: None,
            })
        };

        let (second_analysis, second_sync) = crate::test_strict::strict_budget_ms("usage.incremental_cache_rescan", 250, || {
            scan_with_cache(
                d.path(),
                &UsageOptions {
                    threads: 4,
                    cache_lookup: Some(&lookup),
                    collect_cache: true,
                    tree: TreeOptions { min_fraction: 0.0, ..Default::default() },
                    skip: vec![],
                    ..Default::default()
                },
            )
            .unwrap()
        });
        assert_eq!(second_analysis.file_count, 401);
        assert_eq!(second_analysis.total_bytes, 400 * 128 + 256);
        assert_eq!(second_sync.cache_hits, 19, "19 unchanged leaves must skip file reads via shared cache");
        assert_eq!(second_sync.scanned_dirs, 2, "only root and modified leaf #7 scan on disk");
    }
}
