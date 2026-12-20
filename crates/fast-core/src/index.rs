//! Compact in-memory file index.
//!
//! One `Node` per file or folder (40 bytes) plus two string arenas holding
//! every name (original and lower-cased). Nodes are stored in depth-first
//! pre-order, so a parent always has a smaller id than its children. That
//! ordering makes subtree aggregation a single reverse pass and lets search
//! run one SIMD substring scan over a contiguous buffer.
//!
//! The index is built by a parallel directory walk that needs no special
//! privileges. Faster privileged sources (NTFS MFT/USN journal on Windows)
//! can populate the same structure later; see `docs/ROADMAP.md`.

use crate::{to_millis, CoreError, Result};
use rayon::prelude::*;
use serde::{Deserialize, Serialize};
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};

pub const NO_PARENT: u32 = u32::MAX;
const FLAG_DIR: u8 = 1;
const FLAG_HIDDEN: u8 = 2;
/// Separator between names in the lower-case arena. It cannot occur in a file
/// name or in a query, so a substring match can never span two names.
pub(crate) const SEP: u8 = 0;

#[derive(Serialize, Deserialize, Clone, Copy, Debug)]
pub struct Node {
    pub parent: u32,
    pub(crate) name_off: u32,
    lower_off: u32,
    pub(crate) name_len: u16,
    lower_len: u16,
    flags: u8,
    pub size: u64,
    /// Seconds since the Unix epoch (0 when unknown).
    pub mtime: i64,
}

impl Node {
    pub fn is_dir(&self) -> bool {
        self.flags & FLAG_DIR != 0
    }
    pub fn is_hidden(&self) -> bool {
        self.flags & FLAG_HIDDEN != 0
    }
    pub(crate) fn name_len_hint(&self) -> u16 {
        self.name_len
    }
}

#[derive(Serialize, Deserialize, Default)]
pub struct Index {
    pub(crate) nodes: Vec<Node>,
    names: String,
    pub(crate) lower: Vec<u8>,
    /// Ids of root nodes. A root's "name" is its full path.
    pub roots: Vec<u32>,
    /// True when the scan stopped early (entry cap or cancellation).
    pub truncated: bool,
    /// Unix seconds when the scan finished.
    pub built_at: i64,
    /// Maximum directory depth retained when built via [`Index::shallow`]; `None` for a full-depth scan.
    #[serde(skip)]
    pub shallow_depth: Option<usize>,
}

pub struct ScanOptions<'a> {
    pub threads: usize,
    /// Stop adding entries beyond this count (0 = unlimited).
    pub max_entries: usize,
    pub cancel: Option<&'a AtomicBool>,
    /// Absolute paths never descended into.
    pub skip: Vec<PathBuf>,
    /// Optional live counter incremented as directories are scanned.
    pub progress: Option<&'a AtomicUsize>,
    /// Optional live estimated metadata bytes counter accumulated during scan.
    pub progress_bytes: Option<&'a std::sync::atomic::AtomicU64>,
}

impl Default for ScanOptions<'_> {
    fn default() -> Self {
        ScanOptions { threads: 0, max_entries: 0, cancel: None, skip: default_skip_list(), progress: None, progress_bytes: None }
    }
}

/// Pseudo-filesystems and duplicates that would only pollute an index.
pub fn default_skip_list() -> Vec<PathBuf> {
    let list: &[&str] = if cfg!(target_os = "linux") || cfg!(target_os = "android") {
        &["/proc", "/sys", "/dev", "/run", "/snap", "/var/lib/docker"]
    } else if cfg!(target_os = "macos") {
        &["/dev", "/System/Volumes", "/private/var/vm", "/Volumes/.timemachine"]
    } else {
        &[]
    };
    list.iter().map(PathBuf::from).collect()
}

struct Raw {
    name: String,
    is_dir: bool,
    hidden: bool,
    size: u64,
    mtime: i64,
    children: Vec<Raw>,
}

struct Ctx<'a> {
    opts: &'a ScanOptions<'a>,
    count: AtomicUsize,
    truncated: AtomicBool,
}

impl Ctx<'_> {
    fn stop(&self) -> bool {
        if self.opts.cancel.map(|c| c.load(Ordering::Relaxed)).unwrap_or(false) {
            self.truncated.store(true, Ordering::Relaxed);
            return true;
        }
        if self.opts.max_entries > 0 && self.count.load(Ordering::Relaxed) >= self.opts.max_entries {
            self.truncated.store(true, Ordering::Relaxed);
            return true;
        }
        false
    }
}

fn scan_dir(path: &Path, ctx: &Ctx) -> Vec<Raw> {
    if ctx.stop() {
        return Vec::new();
    }
    #[cfg(windows)]
    let mut out: Vec<Raw> = {
        let Ok(entries) = crate::entry::list_dir(path, true) else {
            return Vec::new();
        };
        entries
            .into_iter()
            .map(|e| Raw {
                name: e.name,
                // Never follow NTFS junctions or directory symlinks: avoids exponential/cyclic recursion & RAM blowup.
                is_dir: e.is_dir && !e.is_symlink,
                hidden: e.is_hidden,
                size: e.size,
                mtime: e.modified.map(|ms| ms / 1000).unwrap_or(0),
                children: Vec::new(),
            })
            .collect()
    };
    #[cfg(not(windows))]
    let mut out: Vec<Raw> = {
        let Ok(rd) = fs::read_dir(path) else { return Vec::new() };
        let mut out: Vec<Raw> = Vec::new();
        for e in rd.filter_map(|e| e.ok()) {
            let Ok(ft) = e.file_type() else { continue };
            let name = e.file_name().to_string_lossy().into_owned();
            // Never follow symlinks: avoids cycles and double counting.
            let meta = e.metadata().ok();
            let is_dir = ft.is_dir();
            let hidden = crate::entry::is_hidden(&name, meta.as_ref());
            let (size, mtime) = match &meta {
                Some(m) => (
                    if is_dir { 0 } else { m.len() },
                    to_millis(m.modified()).map(|ms| ms / 1000).unwrap_or(0),
                ),
                None => (0, 0),
            };
            out.push(Raw { name, is_dir, hidden, size, mtime, children: Vec::new() });
        }
        out
    };
    ctx.count.fetch_add(out.len(), Ordering::Relaxed);
    if let Some(p) = ctx.opts.progress {
        p.fetch_add(out.len(), Ordering::Relaxed);
    }
    if let Some(pb) = ctx.opts.progress_bytes {
        let bytes: u64 = out.iter().map(|r| 32u64 + (r.name.len() as u64) * 2).sum();
        pb.fetch_add(bytes, Ordering::Relaxed);
    }

    out.par_iter_mut().filter(|r| r.is_dir).for_each(|r| {
        let child = path.join(&r.name);
        if !ctx.opts.skip.iter().any(|s| s == &child) {
            r.children = scan_dir(&child, ctx);
        }
    });
    out
}

impl Index {
    /// Walk `roots` in parallel and build an index of everything below them.
    pub fn scan(roots: &[PathBuf], opts: &ScanOptions) -> Index {
        // Reuse a single bounded scan pool for default parallelism (`threads == 0`) instead of
        // spawning and tearing down up to 32 OS threads on every incremental refresh or test scan.
        static DEFAULT_POOL: std::sync::OnceLock<Option<rayon::ThreadPool>> = std::sync::OnceLock::new();
        let ctx = Ctx { opts, count: AtomicUsize::new(0), truncated: AtomicBool::new(false) };
        let run = || -> Vec<(PathBuf, Vec<Raw>)> {
            roots.par_iter().map(|r| (r.clone(), scan_dir(r, &ctx))).collect()
        };
        let scanned = if opts.threads == 0 {
            let pool = DEFAULT_POOL.get_or_init(|| {
                let n = std::thread::available_parallelism().map(|n| n.get()).unwrap_or(4).min(16);
                rayon::ThreadPoolBuilder::new()
                    .num_threads(n)
                    .thread_name(|i| format!("fast-index-{i}"))
                    .start_handler(|_| crate::proc::lower_thread_priority())
                    .build()
                    .ok()
            });
            match pool {
                Some(p) => p.install(run),
                None => run(),
            }
        } else {
            match rayon::ThreadPoolBuilder::new()
                .num_threads(opts.threads)
                .thread_name(|i| format!("fast-index-{i}"))
                .start_handler(|_| crate::proc::lower_thread_priority())
                .build()
            {
                Ok(pool) => pool.install(run),
                Err(_) => run(),
            }
        };

        let mut idx = Index::default();
        let total = ctx.count.load(Ordering::Relaxed) + roots.len();
        idx.nodes.reserve(total);
        for (root, children) in scanned {
            let mtime = fs::metadata(&root)
                .ok()
                .and_then(|m| to_millis(m.modified()))
                .map(|ms| ms / 1000)
                .unwrap_or(0);
            let id = idx.push(NO_PARENT, &root.to_string_lossy(), FLAG_DIR, 0, mtime);
            idx.roots.push(id);
            idx.flatten(id, children);
        }
        idx.truncated = ctx.truncated.load(Ordering::Relaxed);
        idx.built_at = to_millis(Ok(std::time::SystemTime::now())).unwrap_or(0) / 1000;
        idx.nodes.shrink_to_fit();
        idx.names.shrink_to_fit();
        idx.lower.shrink_to_fit();
        idx
    }

    fn push(&mut self, parent: u32, name: &str, flags: u8, size: u64, mtime: i64) -> u32 {
        // Names longer than u16::MAX bytes cannot exist on supported filesystems.
        let name = if name.len() > u16::MAX as usize { &name[..floor_boundary(name, u16::MAX as usize)] } else { name };
        let lower_off = self.lower.len() as u32;
        let lower_len = if name.is_ascii() {
            self.lower.extend_from_slice(name.as_bytes());
            let slice = &mut self.lower[lower_off as usize..];
            slice.make_ascii_lowercase();
            slice.len() as u16
        } else {
            let lower = name.to_lowercase();
            let lower = if lower.len() > u16::MAX as usize {
                &lower[..floor_boundary(&lower, u16::MAX as usize)]
            } else {
                &lower[..]
            };
            self.lower.extend_from_slice(lower.as_bytes());
            lower.len() as u16
        };
        let id = self.nodes.len() as u32;
        self.nodes.push(Node {
            parent,
            name_off: self.names.len() as u32,
            lower_off,
            name_len: name.len() as u16,
            lower_len,
            flags,
            size,
            mtime,
        });
        self.names.push_str(name);
        self.lower.push(SEP);
        id
    }

    fn flatten(&mut self, parent: u32, children: Vec<Raw>) {
        for c in children {
            // u32 ids and offsets cap the index at ~4 billion entries / 4 GB of names.
            if self.nodes.len() >= (u32::MAX - 1) as usize || self.names.len() >= (u32::MAX as usize - 70_000) {
                self.truncated = true;
                return;
            }
            let flags = (c.is_dir as u8 * FLAG_DIR) | (c.hidden as u8 * FLAG_HIDDEN);
            let id = self.push(parent, &c.name, flags, c.size, c.mtime);
            if !c.children.is_empty() {
                self.flatten(id, c.children);
            }
        }
    }

    /// Append a copy of the subtree rooted at `old_id` in `from`, under
    /// `parent` (an id in `self`). Names are copied as they are, not rebuilt.
    fn copy_subtree(&mut self, from: &Index, old_id: u32, parent: u32) {
        let end = from.subtree_end(old_id);
        let base = self.nodes.len() as u32;
        for old in old_id..end {
            let n = &from.nodes[old as usize];
            let new_parent = if old == old_id { parent } else { base + (n.parent - old_id) };
            let name_off = self.names.len() as u32;
            let lower_off = self.lower.len() as u32;
            self.names.push_str(from.name(old));
            self.lower.extend_from_slice(from.lower_name(old));
            self.lower.push(SEP);
            self.nodes.push(Node { parent: new_parent, name_off, lower_off, ..*n });
        }
    }

    /// A copy of this index in which the contents of the folder `dir` are
    /// re-read from disk, leaving everything else as it was. Only `dir`'s
    /// direct children are looked at again: a subfolder that is still there
    /// keeps its entries, a new one is scanned, a missing one disappears.
    /// This is what keeps search current after a change without rescanning
    /// the drive. `None` when `dir` is not in the index or cannot be read.
    pub fn refreshed_dir(&self, dir: &Path, skip: &[PathBuf]) -> Option<Index> {
        let id = self.find_path(dir)?;
        if !self.node(id).is_dir() {
            return None;
        }
        let read = fs::read_dir(dir).ok()?;
        // What the index knew about each child folder, to reuse its subtree.
        let old_dirs: std::collections::HashMap<&str, u32> = self.children_scan(id).filter(|&c| self.nodes[c as usize].is_dir()).map(|c| (self.name(c), c)).collect();

        const TOP: u32 = u32::MAX - 1;
        let mut rep = Index::default();
        let ctx_opts = ScanOptions { skip: skip.to_vec(), threads: 1, ..Default::default() };
        let ctx = Ctx { opts: &ctx_opts, count: AtomicUsize::new(0), truncated: AtomicBool::new(false) };
        let mut entries: Vec<_> = read.filter_map(|e| e.ok()).collect();
        entries.sort_by_key(|e| e.file_name());
        for e in entries {
            let Ok(ft) = e.file_type() else { continue };
            let name = e.file_name().to_string_lossy().into_owned();
            let meta = e.metadata().ok();
            let is_dir = ft.is_dir();
            let hidden = crate::entry::is_hidden(&name, meta.as_ref());
            let (size, mtime) = match &meta {
                Some(m) => (if is_dir { 0 } else { m.len() }, to_millis(m.modified()).map(|ms| ms / 1000).unwrap_or(0)),
                None => (0, 0),
            };
            let flags = (is_dir as u8 * FLAG_DIR) | (hidden as u8 * FLAG_HIDDEN);
            if is_dir {
                if let Some(&old) = old_dirs.get(name.as_str()) {
                    // Same folder as before: keep what is inside, with its own fresh time.
                    let at = rep.nodes.len();
                    rep.copy_subtree(self, old, TOP);
                    rep.nodes[at].mtime = mtime;
                    rep.nodes[at].flags = flags;
                    continue;
                }
                let at = rep.push(TOP, &name, flags, 0, mtime);
                let child = dir.join(&name);
                if !skip.iter().any(|s| s == &child) {
                    let sub = scan_dir(&child, &ctx);
                    rep.flatten(at, sub);
                }
            } else {
                rep.push(TOP, &name, flags, size, mtime);
            }
        }

        Some(self.spliced(id, dir, &rep))
    }

    /// This index with what is inside folder `id` (at `dir`) replaced by `rep`:
    /// [0..=id] + replacement + [end..], offsets and parents adjusted.
    fn spliced(&self, id: u32, dir: &Path, rep: &Index) -> Index {
        const TOP: u32 = u32::MAX - 1;
        let end = self.subtree_end(id);
                let first = id as usize + 1;
        let tail_start = end as usize;
        let cut_names = (
            self.nodes.get(first).map(|n| n.name_off as usize).unwrap_or(self.names.len()),
            self.nodes.get(tail_start).map(|n| n.name_off as usize).unwrap_or(self.names.len()),
        );
        let cut_lower = (
            self.nodes.get(first).map(|n| n.lower_off as usize).unwrap_or(self.lower.len()),
            self.nodes.get(tail_start).map(|n| n.lower_off as usize).unwrap_or(self.lower.len()),
        );
        let node_delta = rep.nodes.len() as i64 - (end as i64 - id as i64 - 1);
        let names_delta = rep.names.len() as i64 - (cut_names.1 as i64 - cut_names.0 as i64);
        let lower_delta = rep.lower.len() as i64 - (cut_lower.1 as i64 - cut_lower.0 as i64);

        let mut out = Index { truncated: self.truncated, built_at: to_millis(Ok(std::time::SystemTime::now())).unwrap_or(0) / 1000, shallow_depth: self.shallow_depth, ..Default::default() };
        out.nodes.reserve(self.nodes.len().saturating_add_signed(node_delta as isize));
        out.nodes.extend_from_slice(&self.nodes[..first]);
        if let Some(m) = fs::metadata(dir).ok().and_then(|m| to_millis(m.modified())) {
            out.nodes[id as usize].mtime = m / 1000;
        }
        for n in &rep.nodes {
            let parent = if n.parent == TOP { id } else { id + 1 + n.parent };
            out.nodes.push(Node { parent, name_off: n.name_off + cut_names.0 as u32, lower_off: n.lower_off + cut_lower.0 as u32, ..*n });
        }
        for n in &self.nodes[tail_start..] {
            let parent = if n.parent == NO_PARENT || n.parent <= id { n.parent } else { (n.parent as i64 + node_delta) as u32 };
            out.nodes.push(Node {
                parent,
                name_off: (n.name_off as i64 + names_delta) as u32,
                lower_off: (n.lower_off as i64 + lower_delta) as u32,
                ..*n
            });
        }
        out.names.reserve(self.names.len());
        out.names.push_str(&self.names[..cut_names.0]);
        out.names.push_str(&rep.names);
        out.names.push_str(&self.names[cut_names.1..]);
        out.lower.reserve(self.lower.len());
        out.lower.extend_from_slice(&self.lower[..cut_lower.0]);
        out.lower.extend_from_slice(&rep.lower);
        out.lower.extend_from_slice(&self.lower[cut_lower.1..]);
        out.roots = self.roots.iter().map(|&r| if r > id { (r as i64 + node_delta) as u32 } else { r }).collect();
        out
    }

    /// A copy in which folder `dir` is still listed but nothing inside it is:
    /// used to forget a folder's contents without scanning anything. `None`
    /// when `dir` is not in the index or is not a folder.
    pub fn without_contents(&self, dir: &Path) -> Option<Index> {
        let id = self.find_path(dir)?;
        if !self.node(id).is_dir() {
            return None;
        }
        Some(self.spliced(id, dir, &Index::default()))
    }

    pub fn len(&self) -> usize {
        self.nodes.len()
    }
    pub fn is_empty(&self) -> bool {
        self.nodes.is_empty()
    }
    pub fn node(&self, id: u32) -> &Node {
        &self.nodes[id as usize]
    }
    pub fn name(&self, id: u32) -> &str {
        let n = &self.nodes[id as usize];
        &self.names[n.name_off as usize..n.name_off as usize + n.name_len as usize]
    }
    pub(crate) fn lower_name(&self, id: u32) -> &[u8] {
        let n = &self.nodes[id as usize];
        &self.lower[n.lower_off as usize..n.lower_off as usize + n.lower_len as usize]
    }
    /// Map a byte offset in the lower-case arena back to the node that owns it.
    pub(crate) fn node_at_lower_offset(&self, off: usize) -> u32 {
        (self.nodes.partition_point(|n| n.lower_off as usize <= off) - 1) as u32
    }

    /// Approximate heap use in bytes.
    pub fn memory_bytes(&self) -> usize {
        self.nodes.capacity() * std::mem::size_of::<Node>() + self.names.capacity() + self.lower.capacity()
    }

    pub fn path_of(&self, id: u32) -> PathBuf {
        let mut parts: Vec<&str> = Vec::new();
        let mut cur = id;
        loop {
            parts.push(self.name(cur));
            let p = self.nodes[cur as usize].parent;
            if p == NO_PARENT {
                break;
            }
            cur = p;
        }
        let mut path = PathBuf::from(parts.pop().unwrap_or_default());
        while let Some(p) = parts.pop() {
            path.push(p);
        }
        path
    }

    /// Find the node for an absolute path, if it is in the index.
    pub fn find_path(&self, path: &Path) -> Option<u32> {
        // Pick the deepest root that is a prefix of `path`.
        let (root, rest) = self
            .roots
            .iter()
            .filter_map(|&r| path.strip_prefix(self.name(r)).ok().map(|rest| (r, rest)))
            .min_by_key(|(_, rest)| rest.as_os_str().len())?;
        let mut cur = root;
        for comp in rest.components() {
            let want = comp.as_os_str().to_string_lossy();
            cur = self.children_scan(cur).find(|&c| self.name(c) == want)?;
        }
        Some(cur)
    }

    /// Iterate direct children of `id` by skipping over whole subtrees.
    fn children_scan(&self, id: u32) -> impl Iterator<Item = u32> + '_ {
        let end = self.subtree_end(id);
        let mut next = id + 1;
        std::iter::from_fn(move || {
            while next < end {
                let c = next;
                if self.nodes[c as usize].parent == id {
                    next = c + 1;
                    return Some(c);
                }
                next += 1;
            }
            None
        })
    }

    /// One past the last node in `id`'s subtree (pre-order makes it contiguous).
    pub fn subtree_end(&self, id: u32) -> u32 {
        let mut end = id + 1;
        let n = self.nodes.len() as u32;
        while end < n {
            // A node belongs to the subtree while its ancestor chain reaches `id`.
            // Because parents precede children, the first node whose parent is
            // < id (or a root) ends the subtree.
            let p = self.nodes[end as usize].parent;
            if p == NO_PARENT || p < id {
                break;
            }
            end += 1;
        }
        end
    }

    pub fn is_under(&self, mut id: u32, ancestor: u32) -> bool {
        loop {
            if id == ancestor {
                return true;
            }
            // Parents always have smaller ids, so stop once we pass the target.
            if id < ancestor {
                return false;
            }
            let p = self.nodes[id as usize].parent;
            if p == NO_PARENT {
                return false;
            }
            id = p;
        }
    }

    /// Whether `path` lies inside an indexed root.
    pub fn covers(&self, path: &Path) -> bool {
        self.roots.iter().any(|&r| path.starts_with(self.name(r)))
    }

    /// Directory depth of `id` relative to its root (`0` = root itself).
    pub fn node_depth(&self, mut id: u32) -> usize {
        let mut depth = 0usize;
        while (id as usize) < self.nodes.len() {
            let p = self.nodes[id as usize].parent;
            if p == NO_PARENT {
                break;
            }
            depth += 1;
            id = p;
        }
        depth
    }

    /// Reconstruct direct children of an indexed directory as `FileEntry` values
    /// so opening a folder already covered by the drive index is instant.
    pub fn direct_children(&self, dir: &Path, show_hidden: bool) -> Option<Vec<crate::entry::FileEntry>> {
        let dir_id = self.find_path(dir)?;
        if !self.node(dir_id).is_dir() {
            return None;
        }
        // Shallow RAM indexes drop everything deeper than `shallow_depth`; do not mistake a trimmed
        // frontier directory for an empty directory.
        if self.shallow_depth.is_some_and(|limit| self.node_depth(dir_id) >= limit) {
            return None;
        }
        let end = self.subtree_end(dir_id);
        let mut out = Vec::new();
        for id in (dir_id + 1)..end {
            let n = self.node(id);
            if n.parent != dir_id {
                continue;
            }
            if n.is_hidden() && !show_hidden {
                continue;
            }
            out.push(crate::entry::FileEntry {
                name: self.name(id).to_string(),
                is_dir: n.is_dir(),
                is_symlink: false,
                is_hidden: n.is_hidden(),
                size: if n.is_dir() { 0 } else { n.size },
                modified: (n.mtime > 0).then_some(n.mtime * 1000),
                created: None,
            });
        }
        Some(out)
    }

    /// Total size of every subtree, indexed by node id. Single reverse pass.
    pub fn subtree_sizes(&self) -> Vec<u64> {
        let mut sizes: Vec<u64> = self.nodes.iter().map(|n| n.size).collect();
        for i in (0..self.nodes.len()).rev() {
            let p = self.nodes[i].parent;
            if p != NO_PARENT {
                sizes[p as usize] += sizes[i];
            }
        }
        sizes
    }

    /// Return a compact shallow copy keeping only nodes up to `max_depth` directory layers below each root
    /// (`0` = roots only, `1` = roots + immediate children). Preserves pre-order and all arena offsets.
    pub fn shallow(&self, max_depth: usize) -> Index {
        if self.nodes.is_empty() {
            return Index {
                built_at: self.built_at,
                truncated: self.truncated,
                shallow_depth: Some(self.shallow_depth.map_or(max_depth, |prev| prev.min(max_depth))),
                ..Default::default()
            };
        }
        let mut depths = vec![0usize; self.nodes.len()];
        let mut remap = vec![NO_PARENT; self.nodes.len()];
        let mut out = Index {
            built_at: self.built_at,
            truncated: self.truncated || max_depth < 64,
            shallow_depth: Some(self.shallow_depth.map_or(max_depth, |prev| prev.min(max_depth))),
            ..Default::default()
        };
        for i in 0..self.nodes.len() {
            let n = &self.nodes[i];
            let d = if n.parent == NO_PARENT { 0 } else { depths[n.parent as usize] + 1 };
            depths[i] = d;
            if d > max_depth {
                continue;
            }
            let new_parent = if n.parent == NO_PARENT { NO_PARENT } else { remap[n.parent as usize] };
            if n.parent != NO_PARENT && new_parent == NO_PARENT {
                continue;
            }
            let new_id = out.push(new_parent, self.name(i as u32), n.flags, n.size, n.mtime);
            remap[i] = new_id;
            if new_parent == NO_PARENT {
                out.roots.push(new_id);
            }
        }
        out.nodes.shrink_to_fit();
        out.names.shrink_to_fit();
        out.lower.shrink_to_fit();
        out
    }

    /// Number of indexed entries at or below `dir` in RAM.
    pub fn count_under(&self, dir: &Path) -> Option<usize> {
        let id = self.find_path(dir)?;
        let end = self.subtree_end(id);
        Some((end - id) as usize)
    }

    pub fn save(&self, file: &Path) -> Result<()> {
        use std::io::Write;
        if let Some(dir) = file.parent() {
            fs::create_dir_all(dir).map_err(|e| CoreError::io(dir, e))?;
        }
        let tmp = file.with_extension("tmp");
        let f = fs::File::create(&tmp).map_err(|e| CoreError::io(&tmp, e))?;
        let mut w = std::io::BufWriter::with_capacity(256 * 1024, f);
        let write_err = |e: std::io::Error| CoreError::Invalid(format!("index save failed: {e}"));
        w.write_all(FASTIDX_MAGIC).map_err(write_err)?;
        w.write_all(&self.built_at.to_le_bytes()).map_err(write_err)?;
        w.write_all(&[u8::from(self.truncated)]).map_err(write_err)?;
        w.write_all(&(self.roots.len() as u32).to_le_bytes()).map_err(write_err)?;
        w.write_all(&(self.nodes.len() as u64).to_le_bytes()).map_err(write_err)?;
        w.write_all(&(self.names.len() as u64).to_le_bytes()).map_err(write_err)?;
        w.write_all(&(self.lower.len() as u64).to_le_bytes()).map_err(write_err)?;
        for &r in &self.roots {
            w.write_all(&r.to_le_bytes()).map_err(write_err)?;
        }
        w.write_all(&self.lower).map_err(write_err)?;
        w.write_all(self.names.as_bytes()).map_err(write_err)?;
        let mut rec = [0u8; DISK_NODE_BYTES];
        for n in &self.nodes {
            encode_disk_node(n, &mut rec);
            w.write_all(&rec).map_err(write_err)?;
        }
        w.flush().map_err(write_err)?;
        drop(w);
        fs::rename(&tmp, file).map_err(|e| CoreError::io(file, e))
    }

    pub fn load(file: &Path) -> Result<Index> {
        use std::io::{Read, Seek, SeekFrom};
        let mut f = fs::File::open(file).map_err(|e| CoreError::io(file, e))?;
        let mut magic = [0u8; 8];
        if f.read_exact(&mut magic).is_ok() && &magic == FASTIDX_MAGIC {
            let hdr = read_fastidx_header(&mut f, magic)?;
            let mut roots = Vec::with_capacity(hdr.roots_len);
            let mut root_buf = vec![0u8; hdr.roots_len * 4];
            f.read_exact(&mut root_buf).map_err(|e| CoreError::Invalid(format!("index load failed: {e}")))?;
            for &c in root_buf.as_chunks::<4>().0 {
                roots.push(u32::from_le_bytes(c));
            }
            let mut lower = vec![0u8; hdr.lower_len as usize];
            f.read_exact(&mut lower).map_err(|e| CoreError::Invalid(format!("index load failed: {e}")))?;
            let mut name_bytes = vec![0u8; hdr.names_len as usize];
            f.read_exact(&mut name_bytes).map_err(|e| CoreError::Invalid(format!("index load failed: {e}")))?;
            let names = String::from_utf8(name_bytes)
                .map_err(|e| CoreError::Invalid(format!("index load failed: {e}")))?;
            let mut raw_nodes = vec![0u8; (hdr.nodes_len as usize) * DISK_NODE_BYTES];
            f.read_exact(&mut raw_nodes).map_err(|e| CoreError::Invalid(format!("index load failed: {e}")))?;
            let mut nodes = Vec::with_capacity(hdr.nodes_len as usize);
            for rec in raw_nodes.as_chunks::<DISK_NODE_BYTES>().0 {
                nodes.push(decode_disk_node(rec));
            }
            return Ok(Index {
                nodes,
                names,
                lower,
                roots,
                truncated: hdr.truncated,
                built_at: hdr.built_at,
                shallow_depth: None,
            });
        }
        f.seek(SeekFrom::Start(0)).map_err(|e| CoreError::io(file, e))?;
        bincode::deserialize_from(std::io::BufReader::new(f))
            .map_err(|e| CoreError::Invalid(format!("index load failed: {e}")))
    }
}

pub(crate) const FASTIDX_MAGIC: &[u8; 8] = b"FASTIDX2";
pub(crate) const FASTIDX_HDR_LEN: u64 = 45;
pub(crate) const DISK_NODE_BYTES: usize = 33;

#[derive(Clone, Copy, Debug)]
pub(crate) struct FastIdxHeader {
    pub built_at: i64,
    pub truncated: bool,
    pub roots_len: usize,
    pub nodes_len: u64,
    pub names_len: u64,
    pub lower_len: u64,
}

impl FastIdxHeader {
    pub fn roots_offset(&self) -> u64 {
        FASTIDX_HDR_LEN
    }
    pub fn lower_offset(&self) -> u64 {
        self.roots_offset() + (self.roots_len as u64) * 4
    }
    pub fn names_offset(&self) -> u64 {
        self.lower_offset() + self.lower_len
    }
    pub fn nodes_offset(&self) -> u64 {
        self.names_offset() + self.names_len
    }
}

fn read_fastidx_header(f: &mut fs::File, magic: [u8; 8]) -> Result<FastIdxHeader> {
    use std::io::Read;
    if &magic != FASTIDX_MAGIC {
        return Err(CoreError::Invalid("not FASTIDX2".into()));
    }
    let mut buf = [0u8; 37];
    f.read_exact(&mut buf)
        .map_err(|e| CoreError::Invalid(format!("index header read failed: {e}")))?;
    Ok(FastIdxHeader {
        built_at: i64::from_le_bytes(buf[0..8].try_into().unwrap()),
        truncated: buf[8] != 0,
        roots_len: u32::from_le_bytes(buf[9..13].try_into().unwrap()) as usize,
        nodes_len: u64::from_le_bytes(buf[13..21].try_into().unwrap()),
        names_len: u64::from_le_bytes(buf[21..29].try_into().unwrap()),
        lower_len: u64::from_le_bytes(buf[29..37].try_into().unwrap()),
    })
}

fn encode_disk_node(n: &Node, out: &mut [u8; DISK_NODE_BYTES]) {
    out[0..4].copy_from_slice(&n.parent.to_le_bytes());
    out[4..8].copy_from_slice(&n.name_off.to_le_bytes());
    out[8..12].copy_from_slice(&n.lower_off.to_le_bytes());
    out[12..14].copy_from_slice(&n.name_len.to_le_bytes());
    out[14..16].copy_from_slice(&n.lower_len.to_le_bytes());
    out[16] = n.flags;
    out[17..25].copy_from_slice(&n.size.to_le_bytes());
    out[25..33].copy_from_slice(&n.mtime.to_le_bytes());
}

fn decode_disk_node(b: &[u8]) -> Node {
    Node {
        parent: u32::from_le_bytes(b[0..4].try_into().unwrap()),
        name_off: u32::from_le_bytes(b[4..8].try_into().unwrap()),
        lower_off: u32::from_le_bytes(b[8..12].try_into().unwrap()),
        name_len: u16::from_le_bytes(b[12..14].try_into().unwrap()),
        lower_len: u16::from_le_bytes(b[14..16].try_into().unwrap()),
        flags: b[16],
        size: u64::from_le_bytes(b[17..25].try_into().unwrap()),
        mtime: i64::from_le_bytes(b[25..33].try_into().unwrap()),
    }
}

/// Low-memory reader over a `FASTIDX2` disk index file (~2 MB buffer + 64 KB node page cache, zero full-drive RAM retention).
pub(crate) struct DiskIndexReader {
    file: fs::File,
    pub hdr: FastIdxHeader,
    pub roots: Vec<u32>,
    node_buf: Vec<u8>,
    node_buf_start: u32,
    node_buf_count: u32,
    name_buf: Vec<u8>,
    name_buf_start: u64,
    name_buf_len: usize,
}

const NODE_PAGE_COUNT: usize = 2048;
const NAME_PAGE_BYTES: usize = 256 * 1024;

impl DiskIndexReader {
    pub fn open(path: &Path) -> Result<Option<Self>> {
        use std::io::Read;
        let mut f = fs::File::open(path).map_err(|e| CoreError::io(path, e))?;
        let mut magic = [0u8; 8];
        if f.read_exact(&mut magic).is_err() || &magic != FASTIDX_MAGIC {
            return Ok(None);
        }
        let hdr = read_fastidx_header(&mut f, magic)?;
        let mut root_buf = vec![0u8; hdr.roots_len * 4];
        f.read_exact(&mut root_buf)
            .map_err(|e| CoreError::Invalid(format!("index roots read failed: {e}")))?;
        let roots = root_buf
            .as_chunks::<4>()
            .0
            .iter()
            .map(|&c| u32::from_le_bytes(c))
            .collect();
        Ok(Some(DiskIndexReader {
            file: f,
            hdr,
            roots,
            node_buf: Vec::new(),
            node_buf_start: 0,
            node_buf_count: 0,
            name_buf: Vec::new(),
            name_buf_start: 0,
            name_buf_len: 0,
        }))
    }

    pub fn read_node(&mut self, id: u32) -> Option<Node> {
        use std::io::{Read, Seek, SeekFrom};
        if (id as u64) >= self.hdr.nodes_len {
            return None;
        }
        if id >= self.node_buf_start && id < self.node_buf_start.saturating_add(self.node_buf_count) {
            let idx = (id - self.node_buf_start) as usize * DISK_NODE_BYTES;
            return Some(decode_disk_node(&self.node_buf[idx..idx + DISK_NODE_BYTES]));
        }
        let remaining = (self.hdr.nodes_len - id as u64).min(NODE_PAGE_COUNT as u64) as usize;
        let want_bytes = remaining * DISK_NODE_BYTES;
        if self.node_buf.len() < want_bytes {
            self.node_buf.resize(want_bytes, 0);
        }
        let off = self.hdr.nodes_offset() + (id as u64) * (DISK_NODE_BYTES as u64);
        self.file.seek(SeekFrom::Start(off)).ok()?;
        let mut filled = 0usize;
        while filled < want_bytes {
            match self.file.read(&mut self.node_buf[filled..want_bytes]) {
                Ok(0) => break,
                Ok(n) => filled += n,
                Err(_) => return None,
            }
        }
        let got_nodes = (filled / DISK_NODE_BYTES) as u32;
        if got_nodes == 0 {
            return None;
        }
        self.node_buf_start = id;
        self.node_buf_count = got_nodes;
        Some(decode_disk_node(&self.node_buf[0..DISK_NODE_BYTES]))
    }

    pub fn read_name(&mut self, n: &Node) -> Option<String> {
        use std::io::{Read, Seek, SeekFrom};
        let off = n.name_off as u64;
        let len = n.name_len as usize;
        if len == 0 {
            return Some(String::new());
        }
        let avail = self.hdr.names_len.saturating_sub(off);
        if (len as u64) > avail {
            return None;
        }
        let end_rel = off + len as u64;
        if off >= self.name_buf_start && end_rel <= self.name_buf_start.saturating_add(self.name_buf_len as u64) {
            let start = (off - self.name_buf_start) as usize;
            return std::str::from_utf8(&self.name_buf[start..start + len]).ok().map(str::to_string);
        }
        let want_bytes = (self.hdr.names_len - off).min(NAME_PAGE_BYTES.max(len) as u64) as usize;
        if self.name_buf.len() < want_bytes {
            self.name_buf.resize(want_bytes, 0);
        }
        self.file.seek(SeekFrom::Start(self.hdr.names_offset() + off)).ok()?;
        let mut filled = 0usize;
        while filled < want_bytes {
            match self.file.read(&mut self.name_buf[filled..want_bytes]) {
                Ok(0) => break,
                Ok(nread) => filled += nread,
                Err(_) => return None,
            }
        }
        if filled < len {
            return None;
        }
        self.name_buf_start = off;
        self.name_buf_len = filled;
        std::str::from_utf8(&self.name_buf[..len]).ok().map(str::to_string)
    }

    pub fn path_and_name_cached(&mut self, id: u32, dir_cache: &mut std::collections::HashMap<u32, PathBuf>) -> Option<(PathBuf, String)> {
        let leaf_node = self.read_node(id)?;
        let leaf = self.read_name(&leaf_node)?;
        let parent_id = leaf_node.parent;
        if parent_id == NO_PARENT {
            return Some((PathBuf::from(&leaf), leaf));
        }
        let mut chain: Vec<(u32, String)> = Vec::new();
        let mut cur = parent_id;
        let base_path = loop {
            if let Some(p) = dir_cache.get(&cur) {
                break p.clone();
            }
            let n = self.read_node(cur)?;
            let name = self.read_name(&n)?;
            chain.push((cur, name));
            if n.parent == NO_PARENT {
                let (_, root_name) = chain.pop().unwrap();
                let root_pb = PathBuf::from(root_name);
                dir_cache.insert(cur, root_pb.clone());
                break root_pb;
            }
            cur = n.parent;
        };
        let mut running = base_path;
        for (cid, cname) in chain.into_iter().rev() {
            running.push(&cname);
            dir_cache.insert(cid, running.clone());
        }
        running.push(&leaf);
        Some((running, leaf))
    }

    pub fn read_lower_slice(&mut self, rel_off: u64, dst: &mut [u8]) -> std::io::Result<usize> {
        use std::io::{Read, Seek, SeekFrom};
        self.file.seek(SeekFrom::Start(self.hdr.lower_offset() + rel_off))?;
        self.file.read(dst)
    }

    pub fn read_names_range(&mut self, min_off: u64, len: usize) -> Option<Vec<u8>> {
        use std::io::{Read, Seek, SeekFrom};
        if len == 0 {
            return Some(Vec::new());
        }
        self.file.seek(SeekFrom::Start(self.hdr.names_offset() + min_off)).ok()?;
        let mut buf = vec![0u8; len];
        self.file.read_exact(&mut buf).ok()?;
        Some(buf)
    }

    pub fn find_path_cancel_with(
        &mut self,
        path: &Path,
        cancel: Option<&AtomicBool>,
        on_progress: Option<&(dyn Fn() + Sync)>,
    ) -> Option<u32> {
        let eq_comp = |a: &str, b: &str| {
            if cfg!(windows) {
                a.eq_ignore_ascii_case(b)
            } else {
                a == b
            }
        };
        let mut best: Option<(u32, PathBuf)> = None;
        let path_str = path.to_string_lossy();
        for &r in &self.roots.clone() {
            if cancel.is_some_and(|c| c.load(Ordering::Relaxed)) {
                return None;
            }
            let rn = self.read_node(r)?;
            let rname = self.read_name(&rn)?;
            let matched = if let Ok(rest) = path.strip_prefix(&rname) {
                Some(rest.to_path_buf())
            } else if cfg!(windows) && path_str.get(..rname.len()).is_some_and(|head| head.eq_ignore_ascii_case(&rname)) {
                let tail = path_str[rname.len()..].trim_start_matches(['\\', '/']);
                Some(PathBuf::from(tail))
            } else {
                None
            };
            if let Some(rest) = matched {
                if best.as_ref().is_none_or(|(_, b)| rest.as_os_str().len() < b.as_os_str().len()) {
                    best = Some((r, rest));
                }
            }
        }
        let (mut cur, rest) = best?;
        let total = self.hdr.nodes_len as u32;
        for comp in rest.components() {
            let want = comp.as_os_str().to_string_lossy();
            if want.is_empty() {
                continue;
            }
            let mut next = cur + 1;
            let mut found = None;
            let mut ticks = 0u32;
            while next < total {
                ticks = ticks.wrapping_add(1);
                if ticks & 255 == 0 && cancel.is_some_and(|c| c.load(Ordering::Relaxed)) {
                    return None;
                }
                if ticks & 2047 == 0 {
                    if let Some(beat) = on_progress {
                        beat();
                    }
                }
                let n = self.read_node(next)?;
                if n.parent == NO_PARENT || n.parent < cur {
                    break;
                }
                if n.parent == cur {
                    if let Some(cname) = self.read_name(&n) {
                        if eq_comp(&cname, &want) {
                            found = Some(next);
                            break;
                        }
                    }
                }
                next += 1;
            }
            cur = found?;
        }
        Some(cur)
    }
}

fn floor_boundary(s: &str, mut i: usize) -> usize {
    while !s.is_char_boundary(i) {
        i -= 1;
    }
    i
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;

    pub fn sample_tree() -> tempfile::TempDir {
        let d = tempfile::tempdir().unwrap();
        let p = d.path();
        fs::create_dir_all(p.join("docs/reports")).unwrap();
        fs::create_dir_all(p.join("photos")).unwrap();
        fs::write(p.join("docs/readme.md"), vec![0u8; 100]).unwrap();
        fs::write(p.join("docs/reports/Q1-Report.pdf"), vec![0u8; 3000]).unwrap();
        fs::write(p.join("docs/reports/q2-report.pdf"), vec![0u8; 5000]).unwrap();
        fs::write(p.join("photos/Beach.JPG"), vec![0u8; 20000]).unwrap();
        fs::write(p.join("notes.txt"), vec![0u8; 10]).unwrap();
        d
    }

    #[test]
    fn scan_builds_preorder_tree_with_paths() {
        let d = sample_tree();
        let progress = AtomicUsize::new(0);
        let progress_bytes = std::sync::atomic::AtomicU64::new(0);
        let idx = Index::scan(
            &[d.path().to_path_buf()],
            &ScanOptions { progress: Some(&progress), progress_bytes: Some(&progress_bytes), ..Default::default() },
        );
        assert_eq!(idx.len(), 9); // root + 3 dirs + 5 files
        assert_eq!(progress.load(Ordering::Relaxed), 8); // 3 dirs + 5 files below root
        assert!(progress_bytes.load(Ordering::Relaxed) > 256);
        assert!(!idx.truncated);
        for (i, n) in idx.nodes.iter().enumerate() {
            assert!(n.parent == NO_PARENT || (n.parent as usize) < i);
        }
        let id = idx.find_path(&d.path().join("docs/reports/q2-report.pdf")).unwrap();
        assert_eq!(idx.node(id).size, 5000);
        assert_eq!(idx.path_of(id), d.path().join("docs/reports/q2-report.pdf"));
        assert!(idx.find_path(&d.path().join("nope")).is_none());
    }

    /// The refreshed index must be indistinguishable from scanning again.
    fn same_as_fresh_scan(refreshed: &Index, root: &Path) {
        let fresh = Index::scan(&[root.to_path_buf()], &ScanOptions { threads: 1, ..Default::default() });
        let listing = |i: &Index| {
            let mut v: Vec<(String, u64, bool)> = (0..i.len() as u32).map(|id| (i.path_of(id).to_string_lossy().into_owned(), i.node(id).size, i.node(id).is_dir())).collect();
            v.sort();
            v
        };
        assert_eq!(listing(refreshed), listing(&fresh));
        for (i, n) in refreshed.nodes.iter().enumerate() {
            assert!(n.parent == NO_PARENT || (n.parent as usize) < i, "parents come first");
        }
        // The arenas must stay in node order for search to map matches back.
        let offs: Vec<u32> = refreshed.nodes.iter().map(|n| n.lower_off).collect();
        assert!(offs.windows(2).all(|w| w[0] < w[1]));
        // And lookups by lower-case offset must land on the right node.
        for id in 0..refreshed.len() as u32 {
            let off = refreshed.node(id).lower_off as usize;
            assert_eq!(refreshed.node_at_lower_offset(off), id);
            assert_eq!(refreshed.lower_name(id), refreshed.name(id).to_lowercase().as_bytes());
        }
    }

    #[test]
    fn refreshing_a_folder_matches_a_fresh_scan() {
        let d = sample_tree();
        let p = d.path();
        let idx = Index::scan(&[p.to_path_buf()], &ScanOptions { threads: 1, ..Default::default() });

        // New file, new folder with content, a removed file and a removed folder.
        fs::write(p.join("docs/new-file.txt"), b"12345").unwrap();
        fs::create_dir_all(p.join("docs/Fresh/inner")).unwrap();
        fs::write(p.join("docs/Fresh/inner/deep.txt"), b"x").unwrap();
        fs::remove_file(p.join("docs/readme.md")).unwrap();
        let once = idx.refreshed_dir(&p.join("docs"), &[]).unwrap();
        same_as_fresh_scan(&once, p);
        assert!(once.find_path(&p.join("docs/Fresh/inner/deep.txt")).is_some());
        assert!(once.find_path(&p.join("docs/readme.md")).is_none());
        // The subfolder that did not change was kept, with its files.
        assert!(once.find_path(&p.join("docs/reports/q2-report.pdf")).is_some());

        fs::remove_dir_all(p.join("docs/reports")).unwrap();
        let twice = once.refreshed_dir(&p.join("docs"), &[]).unwrap();
        same_as_fresh_scan(&twice, p);
        assert!(twice.find_path(&p.join("docs/reports")).is_none());
    }

    #[test]
    fn refreshing_the_root_the_last_folder_and_an_empty_folder_work() {
        let d = sample_tree();
        let p = d.path();
        let idx = Index::scan(&[p.to_path_buf()], &ScanOptions { threads: 1, ..Default::default() });
        fs::write(p.join("zzz.txt"), b"z").unwrap();
        let a = idx.refreshed_dir(p, &[]).unwrap();
        same_as_fresh_scan(&a, p);
        // `photos` sorts after `docs`, so changes there shift nothing after it but the tail.
        fs::write(p.join("photos/more.jpg"), b"jj").unwrap();
        let b = a.refreshed_dir(&p.join("photos"), &[]).unwrap();
        same_as_fresh_scan(&b, p);
        fs::create_dir(p.join("emptydir")).unwrap();
        let c = b.refreshed_dir(p, &[]).unwrap();
        fs::write(p.join("emptydir/now-full.txt"), b"1").unwrap();
        let d2 = c.refreshed_dir(&p.join("emptydir"), &[]).unwrap();
        same_as_fresh_scan(&d2, p);
    }

    #[test]
    fn many_random_changes_always_match_a_fresh_scan() {
        // A small deterministic generator, so a failure can be reproduced.
        let mut state = 0x2545_F491_4F6C_DD1Du64;
        let mut next = move |n: usize| {
            state ^= state << 13;
            state ^= state >> 7;
            state ^= state << 17;
            (state % n as u64) as usize
        };
        let d = sample_tree();
        let p = d.path();
        let mut idx = Index::scan(&[p.to_path_buf()], &ScanOptions { threads: 1, ..Default::default() });
        let mut dirs: Vec<PathBuf> = vec![p.to_path_buf(), p.join("docs"), p.join("docs/reports"), p.join("photos")];
        for step in 0..120 {
            let dir = dirs[next(dirs.len())].clone();
            if !dir.is_dir() {
                dirs.retain(|d| d != &dir);
                continue;
            }
            match next(5) {
                0 | 1 => {
                    let _ = fs::write(dir.join(format!("f{step}-{}.txt", next(9))), vec![1u8; next(500)]);
                }
                2 => {
                    let sub = dir.join(format!("d{step}"));
                    if fs::create_dir_all(sub.join("x")).is_ok() {
                        let _ = fs::write(sub.join("x/y.bin"), b"y");
                        dirs.push(sub);
                    }
                }
                3 => {
                    if let Some(e) = fs::read_dir(&dir).unwrap().filter_map(|e| e.ok()).find(|e| e.path().is_file()) {
                        let _ = fs::remove_file(e.path());
                    }
                }
                _ => {
                    if let Some(e) = fs::read_dir(&dir).unwrap().filter_map(|e| e.ok()).filter(|e| e.path().is_dir()).nth(next(2)) {
                        let gone = e.path();
                        let _ = fs::remove_dir_all(&gone);
                        dirs.retain(|d| !d.starts_with(&gone));
                    }
                }
            }
            idx = idx.refreshed_dir(&dir, &[]).expect("the folder is indexed and exists");
            same_as_fresh_scan(&idx, p);
        }
    }

    #[test]
    fn forgetting_a_folders_contents_matches_scanning_without_them() {
        let d = sample_tree();
        let p = d.path();
        let idx = Index::scan(&[p.to_path_buf()], &ScanOptions::default());
        let cut = idx.without_contents(&p.join("docs")).unwrap();
        let mut opts = ScanOptions { threads: 1, ..Default::default() };
        opts.skip.push(p.join("docs"));
        let expect = Index::scan(&[p.to_path_buf()], &opts);
        let listing = |i: &Index| {
            let mut v: Vec<(String, u64, bool)> = (0..i.len() as u32).map(|id| (i.path_of(id).to_string_lossy().into_owned(), i.node(id).size, i.node(id).is_dir())).collect();
            v.sort();
            v
        };
        assert_eq!(listing(&cut), listing(&expect));
        assert!(cut.find_path(&p.join("docs")).is_some(), "the folder itself stays listed");
        assert!(cut.find_path(&p.join("docs/readme.md")).is_none());
        assert!(cut.find_path(&p.join("photos/Beach.JPG")).is_some(), "other folders are untouched");
        for (i, n) in cut.nodes.iter().enumerate() {
            assert!(n.parent == NO_PARENT || (n.parent as usize) < i, "parents come first");
        }
        assert!(idx.without_contents(&p.join("notes.txt")).is_none(), "a file has no contents");
    }

    #[test]
    fn refreshing_unknown_or_missing_folders_gives_nothing() {
        let d = sample_tree();
        let p = d.path();
        let idx = Index::scan(&[p.to_path_buf()], &ScanOptions::default());
        assert!(idx.refreshed_dir(&p.join("nope"), &[]).is_none());
        assert!(idx.refreshed_dir(&p.join("notes.txt"), &[]).is_none(), "a file is not a folder");
        fs::remove_dir_all(p.join("photos")).unwrap();
        assert!(idx.refreshed_dir(&p.join("photos"), &[]).is_none(), "gone from disk");
    }

    #[test]
    fn search_finds_files_added_by_a_refresh() {
        use crate::search::Query;
        let d = sample_tree();
        let p = d.path();
        let idx = Index::scan(&[p.to_path_buf()], &ScanOptions::default());
        fs::write(p.join("photos/Sunset-Photo.png"), b"p").unwrap();
        let idx = idx.refreshed_dir(&p.join("photos"), &[]).unwrap();
        let hits = idx.search(&Query::parse("sunset"), None, true, 10);
        assert_eq!(hits.len(), 1);
        assert_eq!(std::path::Path::new(&hits[0].path), p.join("photos/Sunset-Photo.png"));
        // Older entries are still found, and by the right path.
        let hits = idx.search(&Query::parse("q2-report"), None, true, 10);
        assert_eq!(std::path::Path::new(&hits[0].path), p.join("docs/reports/q2-report.pdf"));
    }

    #[test]
    fn subtree_sizes_aggregate() {
        let d = sample_tree();
        let idx = Index::scan(&[d.path().to_path_buf()], &ScanOptions::default());
        let sizes = idx.subtree_sizes();
        assert_eq!(sizes[idx.roots[0] as usize], 28110);
        let docs = idx.find_path(&d.path().join("docs")).unwrap();
        assert_eq!(sizes[docs as usize], 8100);
        let end = idx.subtree_end(docs);
        assert_eq!(end - docs, 5); // docs, readme, reports, 2 pdfs
    }

    #[test]
    fn save_load_roundtrip_and_entry_cap() {
        let d = sample_tree();
        let idx = Index::scan(&[d.path().to_path_buf()], &ScanOptions::default());
        let f = d.path().join("cache/index.bin");
        idx.save(&f).unwrap();
        let back = Index::load(&f).unwrap();
        assert_eq!(back.len(), idx.len());
        assert_eq!(back.path_of(5), idx.path_of(5));

        let capped = Index::scan(
            &[d.path().to_path_buf()],
            &ScanOptions { max_entries: 2, threads: 1, ..Default::default() },
        );
        assert!(capped.truncated);
        assert!(capped.len() < 10);
    }

    #[test]
    fn direct_children_lists_immediate_items_only() {
        let d = sample_tree();
        let p = d.path();
        let idx = Index::scan(&[p.to_path_buf()], &ScanOptions { threads: 1, ..Default::default() });
        let children = idx.direct_children(&p.join("docs"), true).unwrap();
        let names: Vec<&str> = children.iter().map(|c| c.name.as_str()).collect();
        assert_eq!(names.len(), 2);
        assert!(names.contains(&"readme.md"));
        assert!(names.contains(&"reports"));
        assert!(idx.direct_children(&p.join("notes.txt"), true).is_none());
    }

    #[test]
    fn shallow_keeps_only_nodes_within_max_depth() {
        let d = sample_tree();
        let p = d.path();
        let idx = Index::scan(&[p.to_path_buf()], &ScanOptions { threads: 1, ..Default::default() });

        let s0 = idx.shallow(0);
        assert_eq!(s0.len(), 1);
        assert!(s0.find_path(p).is_some());
        assert!(s0.find_path(&p.join("docs")).is_none());

        let s1 = idx.shallow(1);
        assert_eq!(s1.len(), 4); // root + docs + photos + notes.txt
        assert!(s1.find_path(&p.join("docs")).is_some());
        assert!(s1.find_path(&p.join("notes.txt")).is_some());
        assert!(s1.find_path(&p.join("docs/readme.md")).is_none());
        // Root's direct children at depth 0 < 1 are complete, while frontier folder `docs` at depth 1 >= 1 returns None.
        assert_eq!(s1.direct_children(p, true).unwrap().len(), 3);
        assert!(s1.direct_children(&p.join("docs"), true).is_none());

        let s2 = idx.shallow(2);
        assert!(s2.find_path(&p.join("docs/readme.md")).is_some());
        assert!(s2.find_path(&p.join("docs/reports")).is_some());
        assert!(s2.find_path(&p.join("docs/reports/q2-report.pdf")).is_none());
        same_as_shallow_offsets(&s2);
    }

    fn same_as_shallow_offsets(idx: &Index) {
        for id in 0..idx.len() as u32 {
            let off = idx.node(id).lower_off as usize;
            assert_eq!(idx.node_at_lower_offset(off), id);
        }
    }

    #[test]
    fn disk_index_reader_paged_names_and_cancel() {
        let d = sample_tree();
        let p = d.path();
        let idx = Index::scan(&[p.to_path_buf()], &ScanOptions { threads: 1, ..Default::default() });
        let f = p.join("paged.fastidx2");
        idx.save(&f).unwrap();
        let mut reader = DiskIndexReader::open(&f).unwrap().unwrap();
        assert!(reader.find_path_cancel_with(&p.join("docs/reports"), None, None).is_some());
        let cancel = AtomicBool::new(true);
        assert!(reader.find_path_cancel_with(&p.join("docs/reports"), Some(&cancel), None).is_none());
    }

    #[test]
    fn corrupt_fastidx2_headers_never_panic_and_utf8_search_hits_strict_latency_budget() {
        let d = tempfile::tempdir().unwrap();
        let bad = d.path().join("corrupt.fastidx2");

        // 1. Truncated FASTIDX2 header and invalid UTF-8 / truncated payloads must return Err, never panic.
        for payload in [
            b"FASTIDX2\x00\x01".as_slice(),
            b"NOTMAGIC_AND_NOT_BINCODE_PAYLOAD".as_slice(),
            b"".as_slice(),
        ] {
            fs::write(&bad, payload).unwrap();
            let loaded = crate::test_strict::strict_no_panic("index.load_corrupt", || Index::load(&bad).map(|idx| idx.len()));
            let _ = crate::test_strict::strict_err("index.corrupt_err", loaded);
        }

        // Valid FASTIDX2 header pointing at truncated / invalid UTF-8 names bytes must fail safely.
        let mut bad_utf8 = Vec::new();
        bad_utf8.extend_from_slice(FASTIDX_MAGIC);
        bad_utf8.extend_from_slice(&0i64.to_le_bytes()); // built_at
        bad_utf8.push(0); // truncated
        bad_utf8.extend_from_slice(&1u32.to_le_bytes()); // roots_len
        bad_utf8.extend_from_slice(&1u64.to_le_bytes()); // nodes_len
        bad_utf8.extend_from_slice(&3u64.to_le_bytes()); // names_len
        bad_utf8.extend_from_slice(&3u64.to_le_bytes()); // lower_len
        bad_utf8.extend_from_slice(&0u32.to_le_bytes()); // root id
        bad_utf8.extend_from_slice(b"abc"); // lower
        bad_utf8.extend_from_slice(&[0xff, 0xfe, 0xfd]); // invalid UTF-8
        bad_utf8.extend_from_slice(&[0u8; DISK_NODE_BYTES]);
        fs::write(&bad, bad_utf8).unwrap();
        let _ = crate::test_strict::strict_err("index.bad_utf8_err", Index::load(&bad).map(|idx| idx.len()));

        // 2. Scan 600 Unicode + nested files and run 50 searches within tight latency ceiling.
        let root = d.path().join("corpus");
        for b in 0..20 {
            let sub = root.join(format!("branch_{b:02}_résumé"));
            fs::create_dir_all(&sub).unwrap();
            for j in 0..30 {
                fs::write(sub.join(format!("note_{j:02}_日.txt")), b"hi").unwrap();
            }
        }
        let idx = Index::scan(&[root], &ScanOptions { threads: 2, ..Default::default() });
        assert!(idx.len() >= 620);
        crate::test_strict::strict_budget_ms("index.50_searches", 120, || {
            let q = crate::search::Query::parse("résumé");
            let q_ext = crate::search::Query::parse("note_15 ext:txt");
            for _ in 0..25 {
                assert_eq!(idx.search(&q, None, true, 50).len(), 20);
                assert_eq!(idx.search(&q_ext, None, true, 50).len(), 20);
            }
        });
    }
}
