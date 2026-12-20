//! Rich properties for the details pane: more than Explorer shows, and
//! computed off the UI thread.

use crate::drives::{self, Drive};
use crate::index::{DiskIndexReader, Index, NO_PARENT};
use crate::{to_millis, CoreError, Result};
use serde::{Deserialize, Serialize};
use std::collections::HashMap;
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};

#[derive(Serialize, Debug, Clone)]
#[serde(rename_all = "camelCase")]
pub struct UnixInfo {
    /// e.g. `rwxr-xr-x`
    pub mode: String,
    /// e.g. `755`
    pub octal: String,
    pub uid: u32,
    pub gid: u32,
    pub inode: u64,
    pub hard_links: u64,
}

#[derive(Serialize, Debug, Clone)]
#[serde(rename_all = "camelCase")]
pub struct Details {
    pub name: String,
    pub path: String,
    pub parent: Option<String>,
    /// "file", "folder" or "symlink"
    pub kind: String,
    pub size: u64,
    /// Space actually allocated on disk, where the OS reports it.
    pub size_on_disk: Option<u64>,
    pub created: Option<i64>,
    pub modified: Option<i64>,
    pub accessed: Option<i64>,
    pub readonly: bool,
    pub hidden: bool,
    pub extension: Option<String>,
    pub mime: Option<String>,
    pub symlink_target: Option<String>,
    pub unix: Option<UnixInfo>,
    /// Windows attribute names (Archive, System, Compressed, ...).
    pub attributes: Vec<String>,
    /// Pixel dimensions for images.
    pub image: Option<(usize, usize)>,
    /// Direct children, for folders.
    pub item_count: Option<u64>,
    pub volume: Option<Drive>,
    /// What a photo, song or video says about itself (camera, tags, length…).
    pub media: Vec<crate::media::Fact>,
}

pub fn details(path: &Path, drives: &[Drive]) -> Result<Details> {
    let lmeta = fs::symlink_metadata(path).map_err(|e| CoreError::io(path, e))?;
    let is_symlink = lmeta.file_type().is_symlink();
    // Describe the target for symlinks when it resolves, else the link itself.
    let meta = if is_symlink { fs::metadata(path).unwrap_or_else(|_| lmeta.clone()) } else { lmeta };
    let name = path
        .file_name()
        .map(|n| n.to_string_lossy().into_owned())
        .unwrap_or_else(|| path.to_string_lossy().into_owned());
    let is_dir = meta.is_dir();
    let extension = if is_dir { None } else { path.extension().map(|e| e.to_string_lossy().to_lowercase()) };
    let mime = if is_dir { None } else { mime_guess::from_path(path).first().map(|m| m.to_string()) };
    let image = match &mime {
        Some(m) if m.starts_with("image/") => imagesize::size(path).ok().map(|s| (s.width, s.height)),
        _ => None,
    };
    let item_count = if is_dir { crate::entry::count_dir(path).ok() } else { None };

    Ok(Details {
        hidden: crate::entry::is_hidden(&name, Some(&meta)),
        name,
        path: path.to_string_lossy().into_owned(),
        parent: path.parent().map(|p| p.to_string_lossy().into_owned()),
        kind: if is_symlink { "symlink" } else if is_dir { "folder" } else { "file" }.into(),
        size: if is_dir { 0 } else { meta.len() },
        size_on_disk: size_on_disk(&meta),
        created: to_millis(meta.created()),
        modified: to_millis(meta.modified()),
        accessed: to_millis(meta.accessed()),
        readonly: meta.permissions().readonly(),
        extension,
        mime,
        symlink_target: if is_symlink {
            fs::read_link(path).ok().map(|t| t.to_string_lossy().into_owned())
        } else {
            None
        },
        unix: unix_info(&meta),
        attributes: attributes(&meta),
        image,
        item_count,
        media: if is_dir { Vec::new() } else { crate::media::read(path) },
        volume: drives::volume_for(path, drives).cloned(),
    })
}

#[cfg(unix)]
fn size_on_disk(meta: &fs::Metadata) -> Option<u64> {
    use std::os::unix::fs::MetadataExt;
    Some(meta.blocks() * 512)
}
#[cfg(not(unix))]
fn size_on_disk(_meta: &fs::Metadata) -> Option<u64> {
    None
}

#[cfg(unix)]
fn unix_info(meta: &fs::Metadata) -> Option<UnixInfo> {
    use std::os::unix::fs::MetadataExt;
    let bits = meta.mode() & 0o777;
    let mut mode = String::with_capacity(9);
    for (i, c) in "rwxrwxrwx".chars().enumerate() {
        mode.push(if bits & (0o400 >> i) != 0 { c } else { '-' });
    }
    Some(UnixInfo {
        mode,
        octal: format!("{bits:o}"),
        uid: meta.uid(),
        gid: meta.gid(),
        inode: meta.ino(),
        hard_links: meta.nlink(),
    })
}
#[cfg(not(unix))]
fn unix_info(_meta: &fs::Metadata) -> Option<UnixInfo> {
    None
}

#[cfg(windows)]
fn attributes(meta: &fs::Metadata) -> Vec<String> {
    use std::os::windows::fs::MetadataExt;
    const NAMES: &[(u32, &str)] = &[
        (0x1, "Read-only"), (0x2, "Hidden"), (0x4, "System"), (0x20, "Archive"),
        (0x100, "Temporary"), (0x200, "Sparse"), (0x400, "Reparse point"),
        (0x800, "Compressed"), (0x1000, "Offline"), (0x2000, "Not indexed"),
        (0x4000, "Encrypted"),
    ];
    let a = meta.file_attributes();
    NAMES.iter().filter(|(bit, _)| a & bit != 0).map(|(_, n)| n.to_string()).collect()
}
#[cfg(not(windows))]
fn attributes(_meta: &fs::Metadata) -> Vec<String> {
    Vec::new()
}

#[derive(Serialize, Deserialize, Debug, Clone)]
#[serde(rename_all = "camelCase")]
pub struct TypeUsage {
    pub extension: String,
    pub count: u64,
    pub bytes: u64,
}

#[derive(Serialize, Deserialize, Debug, Clone)]
#[serde(rename_all = "camelCase")]
pub struct PathStat {
    pub path: String,
    pub value: i64,
}

#[derive(Serialize, Debug, Clone)]
#[serde(rename_all = "camelCase")]
pub struct CategoryUsage {
    pub category: String,
    pub count: u64,
    pub bytes: u64,
}

#[derive(Serialize, Debug, Clone)]
#[serde(rename_all = "camelCase")]
pub struct AttrCount {
    pub name: String,
    pub count: u64,
}

/// Rich collective metrics for a multi-item selection, populated automatically from
/// the index and folder-size cache where available, and computed in parallel.
#[derive(Serialize, Debug, Clone)]
#[serde(rename_all = "camelCase")]
pub struct MultiStats {
    pub total_items: usize,
    pub file_count: usize,
    pub folder_count: usize,
    pub symlink_count: usize,
    pub hidden_count: usize,
    pub readonly_count: usize,
    pub zero_byte_count: usize,
    pub nested_files: u64,
    pub nested_folders: u64,
    pub empty_folders: u64,
    pub max_depth: u32,
    pub folders_measured: usize,
    pub folders_from_cache: usize,
    pub total_bytes: u64,
    pub direct_file_bytes: u64,
    pub folder_bytes: u64,
    pub total_size_on_disk: u64,
    pub min_size: Option<u64>,
    pub max_size: Option<u64>,
    pub average_size: Option<u64>,
    pub median_size: Option<u64>,
    pub newest_modified: Option<PathStat>,
    pub oldest_modified: Option<PathStat>,
    pub newest_created: Option<PathStat>,
    pub oldest_created: Option<PathStat>,
    pub common_parent: Option<String>,
    pub unique_parents: usize,
    pub unique_extensions: usize,
    pub categories: Vec<CategoryUsage>,
    pub by_type: Vec<TypeUsage>,
    pub largest: Vec<PathStat>,
    pub attributes: Vec<AttrCount>,
    pub complete: bool,
}

fn category_for_ext(ext: &str) -> &'static str {
    match ext {
        "jpg" | "jpeg" | "png" | "gif" | "webp" | "bmp" | "svg" | "avif" | "heic" | "heif" | "tif" | "tiff" | "ico" | "raw" | "dng" | "cr2" | "nef" | "arw" => "Images",
        "mp4" | "mkv" | "mov" | "avi" | "webm" | "wmv" | "flv" | "m4v" | "mts" | "m2ts" | "mpg" | "mpeg" | "3gp" => "Video",
        "mp3" | "flac" | "wav" | "aac" | "ogg" | "m4a" | "opus" | "wma" | "aiff" | "alac" => "Audio",
        "pdf" | "doc" | "docx" | "xls" | "xlsx" | "ppt" | "pptx" | "txt" | "md" | "rtf" | "odt" | "ods" | "odp" | "csv" | "epub" => "Documents",
        "rs" | "ts" | "tsx" | "js" | "jsx" | "py" | "go" | "java" | "c" | "cpp" | "h" | "hpp" | "cs" | "rb" | "php" | "swift" | "kt" | "html" | "css" | "scss" | "json" | "yaml" | "yml" | "toml" | "xml" | "sql" | "sh" | "ps1" | "bat" => "Code",
        "zip" | "7z" | "rar" | "tar" | "gz" | "bz2" | "xz" | "zst" | "iso" | "cab" => "Archives",
        "exe" | "msi" | "dll" | "so" | "dylib" | "app" | "deb" | "rpm" | "apk" => "Programs",
        _ => "Other",
    }
}

fn update_max(slot: &mut Option<PathStat>, path: &str, ts: i64) {
    if slot.as_ref().is_none_or(|cur| ts > cur.value) {
        *slot = Some(PathStat { path: path.to_string(), value: ts });
    }
}

fn update_min(slot: &mut Option<PathStat>, path: &str, ts: i64) {
    if slot.as_ref().is_none_or(|cur| ts < cur.value) {
        *slot = Some(PathStat { path: path.to_string(), value: ts });
    }
}

/// Normalized item representation shared by local and remote multi-selection statistics.
#[derive(Clone, Debug)]
pub enum MultiItem {
    File {
        path: String,
        parent: Option<String>,
        ext: String,
        size: u64,
        on_disk: u64,
        modified: Option<i64>,
        created: Option<i64>,
        hidden: bool,
        readonly: bool,
        symlink: bool,
        attrs: Vec<String>,
    },
    Dir {
        path: String,
        parent: Option<String>,
        modified: Option<i64>,
        created: Option<i64>,
        hidden: bool,
        readonly: bool,
        symlink: bool,
        attrs: Vec<String>,
        stats: Option<FolderStats>,
        from_cache: bool,
    },
}

/// Compute collective multi-selection metrics using cached index/size data first and
/// parallel filesystem stats on `pool`, honoring cooperative cancellation `cancel`.
#[allow(clippy::too_many_arguments)]
pub fn multi_selection_stats(
    paths: &[std::path::PathBuf],
    index: &crate::indexset::IndexSet,
    size_hints: &HashMap<std::path::PathBuf, crate::sizecache::SizeEntry>,
    cached_stats: &HashMap<std::path::PathBuf, FolderStats>,
    measure_uncached: bool,
    force_live: bool,
    pool: &rayon::ThreadPool,
    cancel: Option<&AtomicBool>,
) -> MultiStats {
    use rayon::prelude::*;

    let items: Vec<MultiItem> = pool.install(|| {
        paths
            .par_iter()
            .filter_map(|p| {
                if cancel.is_some_and(|c| c.load(Ordering::Relaxed)) {
                    return None;
                }
                let lmeta = fs::symlink_metadata(p).ok()?;
                let symlink = lmeta.file_type().is_symlink();
                // Do not chase remote symlink targets during collective stat bursts.
                let is_dir = lmeta.is_dir();
                let p_str = p.to_string_lossy().into_owned();
                let name = p.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_else(|| p_str.clone());
                let parent = p.parent().map(|pp| pp.to_string_lossy().into_owned());
                let modified = to_millis(lmeta.modified());
                let created = to_millis(lmeta.created());
                let hidden = crate::entry::is_hidden(&name, Some(&lmeta));
                let readonly = lmeta.permissions().readonly();
                let attrs = attributes(&lmeta);

                if is_dir {
                    let (stats, from_cache) = if !force_live {
                        if let Some(indexed) = index.folder_stats(p) {
                            (Some(indexed), true)
                        } else if let Some(cached) = cached_stats.get(p) {
                            (Some(cached.clone()), true)
                        } else if measure_uncached {
                            (Some(folder_stats(p, 1, cancel)), false)
                        } else if let Some(hint) = size_hints.get(p) {
                            (
                                Some(FolderStats {
                                    files: hint.files,
                                    folders: 0,
                                    total_bytes: hint.bytes,
                                    max_depth: 0,
                                    largest: Vec::new(),
                                    by_type: Vec::new(),
                                    newest: None,
                                    oldest: None,
                                    empty_folders: 0,
                                    complete: true,
                                }),
                                true,
                            )
                        } else {
                            (None, false)
                        }
                    } else {
                        (Some(folder_stats(p, 1, cancel)), false)
                    };
                    Some(MultiItem::Dir {
                        path: p_str,
                        parent,
                        modified,
                        created,
                        hidden,
                        readonly,
                        symlink,
                        attrs,
                        stats,
                        from_cache,
                    })
                } else {
                    let size = lmeta.len();
                    let on_disk = size_on_disk(&lmeta).unwrap_or(size);
                    let ext = match name.rfind('.') {
                        Some(i) if i > 0 && i + 1 < name.len() => name[i + 1..].to_ascii_lowercase(),
                        _ => "(none)".to_string(),
                    };
                    Some(MultiItem::File {
                        path: p_str,
                        parent,
                        ext,
                        size,
                        on_disk,
                        modified,
                        created,
                        hidden,
                        readonly,
                        symlink,
                        attrs,
                    })
                }
            })
            .collect()
    });

    summarize_multi_items(items)
}

/// Aggregate normalized local or remote items into [`MultiStats`].
pub fn summarize_multi_items(items: Vec<MultiItem>) -> MultiStats {
    let mut file_count = 0usize;
    let mut folder_count = 0usize;
    let mut symlink_count = 0usize;
    let mut hidden_count = 0usize;
    let mut readonly_count = 0usize;
    let mut zero_byte_count = 0usize;
    let mut nested_files = 0u64;
    let mut nested_folders = 0u64;
    let mut empty_folders = 0u64;
    let mut max_depth = 0u32;
    let mut folders_measured = 0usize;
    let mut folders_from_cache = 0usize;
    let mut direct_file_bytes = 0u64;
    let mut folder_bytes = 0u64;
    let mut total_size_on_disk = 0u64;
    let mut file_sizes: Vec<u64> = Vec::new();
    let mut parents: std::collections::HashSet<String> = std::collections::HashSet::new();
    let mut by_ext: HashMap<String, (u64, u64)> = HashMap::new();
    let mut by_cat: HashMap<&'static str, (u64, u64)> = HashMap::new();
    let mut attr_map: HashMap<String, u64> = HashMap::new();
    let mut largest: Vec<PathStat> = Vec::new();
    let mut newest_modified: Option<PathStat> = None;
    let mut oldest_modified: Option<PathStat> = None;
    let mut newest_created: Option<PathStat> = None;
    let mut oldest_created: Option<PathStat> = None;
    let mut complete = true;

    for item in items {
        match item {
            MultiItem::File { path, parent, ext, size, on_disk, modified, created, hidden, readonly, symlink, attrs } => {
                file_count += 1;
                if symlink { symlink_count += 1; }
                if hidden { hidden_count += 1; }
                if readonly { readonly_count += 1; }
                if size == 0 { zero_byte_count += 1; }
                direct_file_bytes += size;
                total_size_on_disk += on_disk;
                file_sizes.push(size);
                if let Some(par) = parent { parents.insert(par); }
                let ee = by_ext.entry(ext.clone()).or_default();
                ee.0 += 1;
                ee.1 += size;
                let cat = by_cat.entry(category_for_ext(&ext)).or_default();
                cat.0 += 1;
                cat.1 += size;
                for a in attrs {
                    *attr_map.entry(a).or_default() += 1;
                }
                largest.push(PathStat { path: path.clone(), value: size as i64 });
                if let Some(m) = modified {
                    update_max(&mut newest_modified, &path, m);
                    update_min(&mut oldest_modified, &path, m);
                }
                if let Some(c) = created {
                    update_max(&mut newest_created, &path, c);
                    update_min(&mut oldest_created, &path, c);
                }
            }
            MultiItem::Dir { path, parent, modified, created, hidden, readonly, symlink, attrs, stats, from_cache } => {
                folder_count += 1;
                if symlink { symlink_count += 1; }
                if hidden { hidden_count += 1; }
                if readonly { readonly_count += 1; }
                if let Some(par) = parent { parents.insert(par); }
                for a in attrs {
                    *attr_map.entry(a).or_default() += 1;
                }
                if let Some(m) = modified {
                    update_max(&mut newest_modified, &path, m);
                    update_min(&mut oldest_modified, &path, m);
                }
                if let Some(c) = created {
                    update_max(&mut newest_created, &path, c);
                    update_min(&mut oldest_created, &path, c);
                }
                if let Some(st) = stats {
                    folders_measured += 1;
                    if from_cache { folders_from_cache += 1; }
                    if !st.complete { complete = false; }
                    folder_bytes += st.total_bytes;
                    total_size_on_disk += st.total_bytes;
                    nested_files += st.files;
                    nested_folders += st.folders;
                    empty_folders += st.empty_folders;
                    max_depth = max_depth.max(st.max_depth);
                    for t in st.by_type {
                        let ee = by_ext.entry(t.extension.clone()).or_default();
                        ee.0 += t.count;
                        ee.1 += t.bytes;
                        let cat = by_cat.entry(category_for_ext(&t.extension)).or_default();
                        cat.0 += t.count;
                        cat.1 += t.bytes;
                    }
                    for lf in st.largest {
                        largest.push(lf);
                    }
                    if let Some(n) = st.newest {
                        update_max(&mut newest_modified, &n.path, n.value);
                    }
                    if let Some(o) = st.oldest {
                        update_min(&mut oldest_modified, &o.path, o.value);
                    }
                } else {
                    complete = false;
                }
            }
        }
    }

    file_sizes.sort_unstable();
    let min_size = file_sizes.first().copied();
    let max_size = file_sizes.last().copied();
    let average_size = if file_sizes.is_empty() {
        None
    } else {
        Some(direct_file_bytes / file_sizes.len() as u64)
    };
    let median_size = if file_sizes.is_empty() {
        None
    } else {
        let mid = file_sizes.len() / 2;
        if file_sizes.len() % 2 == 1 {
            Some(file_sizes[mid])
        } else {
            Some((file_sizes[mid - 1] + file_sizes[mid]) / 2)
        }
    };

    let unique_extensions = by_ext.len();
    let mut by_type: Vec<TypeUsage> = by_ext
        .into_iter()
        .map(|(extension, (count, bytes))| TypeUsage { extension, count, bytes })
        .collect();
    by_type.sort_by(|a, b| b.bytes.cmp(&a.bytes).then(b.count.cmp(&a.count)));
    by_type.truncate(12);

    let mut categories: Vec<CategoryUsage> = by_cat
        .into_iter()
        .map(|(category, (count, bytes))| CategoryUsage { category: category.to_string(), count, bytes })
        .collect();
    categories.sort_by(|a, b| b.bytes.cmp(&a.bytes).then(b.count.cmp(&a.count)));

    largest.sort_by(|a, b| b.value.cmp(&a.value).then(a.path.cmp(&b.path)));
    largest.dedup_by(|a, b| a.path == b.path);
    largest.truncate(8);

    let mut attributes: Vec<AttrCount> = attr_map
        .into_iter()
        .map(|(name, count)| AttrCount { name, count })
        .collect();
    attributes.sort_by(|a, b| b.count.cmp(&a.count).then(a.name.cmp(&b.name)));

    let unique_parents = parents.len();
    let common_parent = if unique_parents == 1 { parents.into_iter().next() } else { None };

    MultiStats {
        total_items: file_count + folder_count,
        file_count,
        folder_count,
        symlink_count,
        hidden_count,
        readonly_count,
        zero_byte_count,
        nested_files,
        nested_folders,
        empty_folders,
        max_depth,
        folders_measured,
        folders_from_cache,
        total_bytes: direct_file_bytes + folder_bytes,
        direct_file_bytes,
        folder_bytes,
        total_size_on_disk,
        min_size,
        max_size,
        average_size,
        median_size,
        newest_modified,
        oldest_modified,
        newest_created,
        oldest_created,
        common_parent,
        unique_parents,
        unique_extensions,
        categories,
        by_type,
        largest,
        attributes,
        complete,
    }
}

/// Deep statistics for a folder: what Explorer's Properties dialog shows,
/// plus the breakdown people usually open another tool to get.
#[derive(Serialize, Deserialize, Debug, Clone)]
#[serde(rename_all = "camelCase")]
pub struct FolderStats {
    pub files: u64,
    pub folders: u64,
    pub total_bytes: u64,
    pub max_depth: u32,
    pub largest: Vec<PathStat>,
    pub by_type: Vec<TypeUsage>,
    pub newest: Option<PathStat>,
    pub oldest: Option<PathStat>,
    pub empty_folders: u64,
    /// False when the scan was cancelled or hit the entry cap.
    pub complete: bool,
}

const MAX_LARGEST: usize = 10;

#[derive(Default, Clone)]
struct StatsAccum {
    files: u64,
    folders: u64,
    total_bytes: u64,
    max_depth: u32,
    empty_folders: u64,
    by_ext: HashMap<String, (u64, u64)>,
    newest: Option<PathStat>,
    oldest: Option<PathStat>,
    largest: Vec<(u64, String)>,
    min_largest: u64,
    cancelled: bool,
}

impl StatsAccum {
    fn push_largest(&mut self, size: u64, build_path: &mut dyn FnMut() -> String) {
        if self.largest.len() < MAX_LARGEST || size > self.min_largest {
            self.largest.push((size, build_path()));
            if self.largest.len() > MAX_LARGEST {
                self.largest.sort_unstable_by(|a, b| b.0.cmp(&a.0).then_with(|| a.1.cmp(&b.1)));
                self.largest.truncate(MAX_LARGEST);
                self.min_largest = self.largest.last().map(|x| x.0).unwrap_or(0);
            } else if self.largest.len() == MAX_LARGEST {
                self.min_largest = self.largest.iter().map(|x| x.0).min().unwrap_or(0);
            }
        }
    }

    fn merge(&mut self, other: StatsAccum) {
        self.files += other.files;
        self.folders += other.folders;
        self.total_bytes += other.total_bytes;
        self.empty_folders += other.empty_folders;
        self.max_depth = self.max_depth.max(other.max_depth);
        self.cancelled |= other.cancelled;
        for (ext, (cnt, bytes)) in other.by_ext {
            let e = self.by_ext.entry(ext).or_default();
            e.0 += cnt;
            e.1 += bytes;
        }
        if let Some(n) = other.newest {
            update_max(&mut self.newest, &n.path, n.value);
        }
        if let Some(o) = other.oldest {
            update_min(&mut self.oldest, &o.path, o.value);
        }
        for (sz, p) in other.largest {
            self.push_largest(sz, &mut || p.clone());
        }
    }
}

/// Lock-free atomic progress counters plus an incrementally merged breakdown updated during live scans
/// so the UI can render meaningful partial stats before a large folder finishes measuring.
#[derive(Default)]
pub struct FolderStatsCounters {
    pub files: AtomicU64,
    pub folders: AtomicU64,
    pub total_bytes: AtomicU64,
    pub max_depth: std::sync::atomic::AtomicU32,
    pub empty_folders: AtomicU64,
    live: parking_lot::Mutex<StatsAccum>,
}

impl FolderStatsCounters {
    /// Lock-free incremental batch flush so huge flat folders report progress mid-scan.
    fn record_batch(&self, files: u64, folders: u64, bytes: u64, depth: u32) {
        if files > 0 {
            self.files.fetch_add(files, Ordering::Relaxed);
        }
        if folders > 0 {
            self.folders.fetch_add(folders, Ordering::Relaxed);
        }
        if bytes > 0 {
            self.total_bytes.fetch_add(bytes, Ordering::Relaxed);
        }
        if depth > 0 {
            self.max_depth.fetch_max(depth, Ordering::Relaxed);
        }
    }

    fn record_dir(&self, files: u64, folders: u64, bytes: u64, depth: u32, dir_acc: &StatsAccum) {
        self.record_batch(files, folders, bytes, depth);
        if files > 0 || !dir_acc.largest.is_empty() || dir_acc.newest.is_some() || dir_acc.oldest.is_some() {
            // Non-blocking try_lock prevents worker threads from stalling behind a single live mutex.
            if let Some(mut g) = self.live.try_lock() {
                for (ext, &(cnt, sz)) in &dir_acc.by_ext {
                    if let Some(slot) = g.by_ext.get_mut(ext) {
                        slot.0 += cnt;
                        slot.1 += sz;
                    } else {
                        g.by_ext.insert(ext.clone(), (cnt, sz));
                    }
                }
                if let Some(n) = &dir_acc.newest {
                    update_max(&mut g.newest, &n.path, n.value);
                }
                if let Some(o) = &dir_acc.oldest {
                    update_min(&mut g.oldest, &o.path, o.value);
                }
                for (sz, p) in &dir_acc.largest {
                    g.push_largest(*sz, &mut || p.clone());
                }
            }
        }
    }

    fn record_cached_child(&self, cached: &FolderStats) {
        let is_empty = cached.files == 0 && cached.folders == 0;
        self.files.fetch_add(cached.files, Ordering::Relaxed);
        self.folders.fetch_add(cached.folders, Ordering::Relaxed);
        self.total_bytes.fetch_add(cached.total_bytes, Ordering::Relaxed);
        self.max_depth.fetch_max(if is_empty { 1 } else { cached.max_depth + 1 }, Ordering::Relaxed);
        if is_empty {
            self.empty_folders.fetch_add(1, Ordering::Relaxed);
        } else if cached.empty_folders > 0 {
            self.empty_folders.fetch_add(cached.empty_folders, Ordering::Relaxed);
        }
        if cached.files > 0 || !cached.by_type.is_empty() || !cached.largest.is_empty() {
            let mut g = self.live.lock();
            for t in &cached.by_type {
                if let Some(slot) = g.by_ext.get_mut(&t.extension) {
                    slot.0 += t.count;
                    slot.1 += t.bytes;
                } else {
                    g.by_ext.insert(t.extension.clone(), (t.count, t.bytes));
                }
            }
            if let Some(n) = &cached.newest {
                update_max(&mut g.newest, &n.path, n.value);
            }
            if let Some(o) = &cached.oldest {
                update_min(&mut g.oldest, &o.path, o.value);
            }
            for item in &cached.largest {
                let sz = item.value.max(0) as u64;
                g.push_largest(sz, &mut || item.path.clone());
            }
        }
    }

    /// Snapshot all metrics gathered so far while the live walk is still running (`complete == false`).
    pub fn snapshot_partial(&self) -> FolderStats {
        let files = self.files.load(Ordering::Relaxed);
        let folders = self.folders.load(Ordering::Relaxed);
        let total_bytes = self.total_bytes.load(Ordering::Relaxed);
        let max_depth = self.max_depth.load(Ordering::Relaxed);
        let empty_folders = self.empty_folders.load(Ordering::Relaxed);
        let snap = self.live.lock().clone();
        let mut out = finalize_stats_accum(snap);
        out.files = files;
        out.folders = folders;
        out.total_bytes = total_bytes;
        out.max_depth = max_depth;
        out.empty_folders = empty_folders;
        out.complete = false;
        out
    }
}

fn walk_folder_stats(
    dir: &Path,
    depth: u32,
    threads: usize,
    skip: &[std::path::PathBuf],
    cancel: Option<&AtomicBool>,
    progress: Option<&FolderStatsCounters>,
) -> (StatsAccum, bool) {
    use rayon::prelude::*;

    let mut acc = StatsAccum::default();
    if cancel.is_some_and(|c| c.load(Ordering::Relaxed)) {
        acc.cancelled = true;
        return (acc, false);
    }

    let mut subdirs: Vec<std::path::PathBuf> = Vec::new();
    let mut folders_here = 0u64;
    let mut files_here = 0u64;
    let mut bytes_here = 0u64;
    let mut flushed_files = 0u64;
    let mut flushed_bytes = 0u64;
    let child_depth = depth + 1;
    let check_skip = !skip.is_empty();
    let any = match crate::entry::scan_dir_stats(
        dir,
        cancel,
        &mut |name, is_symlink| {
            folders_here += 1;
            if !is_symlink {
                let child = dir.join(&name);
                if !check_skip || !skip.iter().any(|s| s == &child) {
                    subdirs.push(child);
                }
            }
        },
        &mut |ext, size, mtime, build_name| {
            acc.files += 1;
            acc.total_bytes += size;
            files_here += 1;
            bytes_here += size;
            acc.max_depth = acc.max_depth.max(child_depth);
            if let Some(slot) = acc.by_ext.get_mut(ext) {
                slot.0 += 1;
                slot.1 += size;
            } else {
                acc.by_ext.insert(ext.to_string(), (1, size));
            }
            let mut full_cached: Option<String> = None;
            let mut full_path = || -> String {
                if let Some(s) = &full_cached {
                    return s.clone();
                }
                let s = dir.join(build_name()).to_string_lossy().into_owned();
                full_cached = Some(s.clone());
                s
            };
            if let Some(ms) = mtime.filter(|&v| v > 0) {
                if acc.newest.as_ref().is_none_or(|cur| ms > cur.value) {
                    acc.newest = Some(PathStat { path: full_path(), value: ms });
                }
                if acc.oldest.as_ref().is_none_or(|cur| ms < cur.value) {
                    acc.oldest = Some(PathStat { path: full_path(), value: ms });
                }
            }
            acc.push_largest(size, &mut full_path);
            if let Some(p) = progress {
                if files_here - flushed_files >= 256 {
                    p.record_batch(files_here - flushed_files, 0, bytes_here - flushed_bytes, child_depth);
                    flushed_files = files_here;
                    flushed_bytes = bytes_here;
                }
            }
        },
    ) {
        Ok(any) => any,
        Err(_) => {
            if cancel.is_some_and(|c| c.load(Ordering::Relaxed)) {
                acc.cancelled = true;
            }
            return (acc, false);
        }
    };
    if let Some(p) = progress {
        let live_depth = if files_here > 0 || folders_here > 0 { child_depth } else { 0 };
        p.record_dir(files_here - flushed_files, folders_here, bytes_here - flushed_bytes, live_depth, &acc);
    }
    if folders_here > 0 {
        acc.folders += folders_here;
        acc.max_depth = acc.max_depth.max(child_depth);
    }

    if subdirs.is_empty() {
        return (acc, !any);
    }

    let children: Vec<(StatsAccum, bool)> = if threads > 1 && subdirs.len() > 1 && depth < 12 {
        subdirs
            .par_iter()
            .map(|sub| walk_folder_stats(sub, child_depth, threads, skip, cancel, progress))
            .collect()
    } else {
        subdirs
            .iter()
            .map(|sub| walk_folder_stats(sub, child_depth, threads, skip, cancel, progress))
            .collect()
    };

    for (child_acc, child_empty) in children {
        if child_empty {
            acc.empty_folders += 1;
            if let Some(p) = progress {
                p.empty_folders.fetch_add(1, Ordering::Relaxed);
            }
        }
        acc.merge(child_acc);
    }
    (acc, false)
}

fn finalize_stats_accum(mut acc: StatsAccum) -> FolderStats {
    acc.largest.sort_unstable_by(|a, b| b.0.cmp(&a.0).then_with(|| a.1.cmp(&b.1)));
    acc.largest.truncate(MAX_LARGEST);

    let mut by_type: Vec<TypeUsage> = acc
        .by_ext
        .into_iter()
        .map(|(extension, (count, bytes))| TypeUsage { extension, count, bytes })
        .collect();
    by_type.sort_by(|a, b| b.bytes.cmp(&a.bytes).then(b.count.cmp(&a.count)));
    by_type.truncate(12);

    FolderStats {
        files: acc.files,
        folders: acc.folders,
        total_bytes: acc.total_bytes,
        max_depth: acc.max_depth,
        largest: acc
            .largest
            .into_iter()
            .map(|(size, p)| PathStat { path: p, value: size as i64 })
            .collect(),
        by_type,
        newest: acc.newest,
        oldest: acc.oldest,
        empty_folders: acc.empty_folders,
        complete: !acc.cancelled,
    }
}

impl StatsAccum {
    fn from_cached_child(s: &FolderStats) -> (Self, bool) {
        let is_empty = s.files == 0 && s.folders == 0;
        let mut by_ext = HashMap::with_capacity(s.by_type.len());
        for t in &s.by_type {
            by_ext.insert(t.extension.clone(), (t.count, t.bytes));
        }
        let largest: Vec<(u64, String)> = s.largest.iter().map(|p| (p.value.max(0) as u64, p.path.clone())).collect();
        let min_largest = if largest.len() >= MAX_LARGEST {
            largest.iter().map(|x| x.0).min().unwrap_or(0)
        } else {
            0
        };
        (
            StatsAccum {
                files: s.files,
                folders: s.folders,
                total_bytes: s.total_bytes,
                max_depth: if is_empty { 1 } else { s.max_depth + 1 },
                empty_folders: s.empty_folders,
                by_ext,
                newest: s.newest.clone(),
                oldest: s.oldest.clone(),
                largest,
                min_largest,
                cancelled: !s.complete,
            },
            is_empty,
        )
    }
}

/// Fast single-pass parallel folder statistics without constructing a search `Index` or spawning per-call thread pools.
pub fn folder_stats(path: &Path, threads: usize, cancel: Option<&AtomicBool>) -> FolderStats {
    let skip = crate::index::default_skip_list();
    let (acc, _) = walk_folder_stats(path, 0, threads.max(1), &skip, cancel, None);
    finalize_stats_accum(acc)
}

/// Walk a remote server (`sftp://`, `ftp://`, `dav://`) or mobile device (`mtp://`) folder tree
/// via a caller-supplied listing callback to produce full `FolderStats` (size + content distribution),
/// streaming partial snapshots via `on_progress` and honoring cooperative `cancel`.
pub fn folder_stats_remote_with(
    root_url: &str,
    root_remote_path: &str,
    mut list_fn: impl FnMut(&str) -> crate::Result<Vec<crate::remote::Entry>>,
    cancel: Option<&AtomicBool>,
    on_progress: Option<&dyn Fn(&FolderStats)>,
) -> crate::Result<FolderStats> {
    struct RemoteWalkCtx<'a> {
        acc: StatsAccum,
        list_fn: &'a mut dyn FnMut(&str) -> crate::Result<Vec<crate::remote::Entry>>,
        cancel: Option<&'a AtomicBool>,
        on_progress: Option<&'a dyn Fn(&FolderStats)>,
        last_emit: std::time::Instant,
    }

    fn walk_remote(
        dir_url: &str,
        remote_path: &str,
        depth: u32,
        ctx: &mut RemoteWalkCtx<'_>,
    ) -> crate::Result<bool> {
        if ctx.cancel.is_some_and(|c| c.load(Ordering::Relaxed)) {
            ctx.acc.cancelled = true;
            return Ok(false);
        }
        if depth > 64 {
            return Ok(true);
        }
        let entries = (ctx.list_fn)(remote_path)?;
        let mut is_empty = true;
        let mut subdirs: Vec<(String, String)> = Vec::new();
        for e in entries {
            if ctx.cancel.is_some_and(|c| c.load(Ordering::Relaxed)) {
                ctx.acc.cancelled = true;
                return Ok(false);
            }
            is_empty = false;
            let child_url = format!("{}/{}", dir_url.trim_end_matches('/'), e.name);
            let base_rp = remote_path.trim_end_matches('/');
            let child_rp = if base_rp.is_empty() {
                format!("/{}", e.name)
            } else {
                format!("{base_rp}/{}", e.name)
            };
            if e.is_dir {
                ctx.acc.folders += 1;
                subdirs.push((child_url, child_rp));
            } else {
                ctx.acc.files += 1;
                ctx.acc.total_bytes += e.size;
                let ext = match e.name.rfind('.') {
                    Some(i) if i > 0 && i + 1 < e.name.len() => e.name[i + 1..].to_ascii_lowercase(),
                    _ => "(none)".to_string(),
                };
                let slot = ctx.acc.by_ext.entry(ext).or_insert((0, 0));
                slot.0 += 1;
                slot.1 += e.size;
                if let Some(secs) = e.modified {
                    let ms = secs.saturating_mul(1000);
                    update_max(&mut ctx.acc.newest, &child_url, ms);
                    update_min(&mut ctx.acc.oldest, &child_url, ms);
                }
                ctx.acc.push_largest(e.size, &mut || child_url.clone());
            }
        }
        if !is_empty {
            ctx.acc.max_depth = ctx.acc.max_depth.max(depth + 1);
        }
        if let Some(cb) = ctx.on_progress {
            if ctx.last_emit.elapsed() >= std::time::Duration::from_millis(80) {
                ctx.last_emit = std::time::Instant::now();
                let mut partial = finalize_stats_accum(ctx.acc.clone());
                partial.complete = false;
                cb(&partial);
            }
        }
        for (child_url, child_rp) in subdirs {
            let sub_empty = walk_remote(&child_url, &child_rp, depth + 1, ctx)?;
            if ctx.acc.cancelled {
                return Ok(false);
            }
            if sub_empty {
                ctx.acc.empty_folders += 1;
                ctx.acc.max_depth = ctx.acc.max_depth.max(depth + 2);
            }
        }
        Ok(is_empty)
    }

    let mut ctx = RemoteWalkCtx {
        acc: StatsAccum::default(),
        list_fn: &mut list_fn,
        cancel,
        on_progress,
        last_emit: std::time::Instant::now() - std::time::Duration::from_secs(1),
    };
    let _ = walk_remote(root_url, root_remote_path, 0, &mut ctx)?;
    Ok(finalize_stats_accum(ctx.acc))
}

/// Result of a Phase-1 fast folder size scan (`bytes`, `files`, `folders`, `dir_mtime_ms`, `complete`).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct FastFolderSize {
    pub bytes: u64,
    pub files: u64,
    pub folders: u64,
    pub dir_mtime_ms: i64,
    pub complete: bool,
}

/// Hint returned by a caller's cache for a direct subdirectory during Phase-1 scanning:
/// `(bytes, files, folders, is_fresh)`.
pub type ChildSizeHint = (u64, u64, u64, bool);

/// Ultra-fast folder `(bytes, files, complete)` measurement prioritizing size metadata only.
/// Avoids timestamp conversion, extension maps, and largest/newest/oldest tracking, and reuses
/// `cached_child` hits on subdirectories while reporting atomic progress.
#[allow(clippy::type_complexity)]
pub fn folder_size_fast(
    path: &Path,
    threads: usize,
    cancel: Option<&AtomicBool>,
    cached_child: Option<&(dyn Fn(&Path) -> Option<(u64, u64)> + Sync)>,
    on_progress: Option<&(dyn Fn(u64, u64) + Sync)>,
) -> (u64, u64, bool) {
    let hint_adapter = |sub: &Path| -> Option<ChildSizeHint> {
        let (b, f) = cached_child?(sub)?;
        Some((b, f, 0, true))
    };
    let res = folder_size_fast_prioritized(
        path,
        threads,
        cancel,
        cached_child.map(|_| &hint_adapter as &(dyn Fn(&Path) -> Option<ChildSizeHint> + Sync)),
        on_progress,
        None,
    );
    (res.bytes, res.files, res.complete)
}

/// Phase-1 size-prioritized folder scanner:
/// 1. Uses zero-UTF8 `scan_dir_sizes_raw` so thousands of folders incur minimal allocation overhead.
/// 2. Partitions subdirectories by cached size bucket so the LARGEST folders scan FIRST (highest priority).
/// 3. Emits `on_child_done(sub, bytes, files, folders, dir_mtime_ms)` as each child completes so sizes cache immediately.
#[allow(clippy::type_complexity)]
pub fn folder_size_fast_prioritized(
    path: &Path,
    threads: usize,
    cancel: Option<&AtomicBool>,
    child_hint: Option<&(dyn Fn(&Path) -> Option<ChildSizeHint> + Sync)>,
    on_progress: Option<&(dyn Fn(u64, u64) + Sync)>,
    on_child_done: Option<&(dyn Fn(&Path, u64, u64, u64, i64) + Sync)>,
) -> FastFolderSize {
    use rayon::prelude::*;

    if cancel.is_some_and(|c| c.load(Ordering::Relaxed)) {
        return FastFolderSize::default();
    }
    let skip = crate::index::default_skip_list();
    let check_skip = !skip.is_empty();
    let dir_mtime_ms = crate::sizecache::read_dir_mtime_ms(path).unwrap_or(0);
    let bytes_acc = AtomicU64::new(0);
    let files_acc = AtomicU64::new(0);
    let folders_acc = AtomicU64::new(0);
    let aborted = AtomicBool::new(false);
    let last_emit_ms = AtomicU64::new(0);
    let start = std::time::Instant::now();

    fn maybe_emit(
        start: std::time::Instant,
        last_emit_ms: &AtomicU64,
        bytes_acc: &AtomicU64,
        files_acc: &AtomicU64,
        cb: Option<&(dyn Fn(u64, u64) + Sync)>,
    ) {
        let Some(emit) = cb else { return };
        let now_ms = start.elapsed().as_millis() as u64;
        let prev = last_emit_ms.load(Ordering::Relaxed);
        if now_ms.saturating_sub(prev) >= 120
            && last_emit_ms.compare_exchange(prev, now_ms, Ordering::Relaxed, Ordering::Relaxed).is_ok()
        {
            emit(bytes_acc.load(Ordering::Relaxed), files_acc.load(Ordering::Relaxed));
        }
    }

    #[allow(clippy::too_many_arguments, clippy::type_complexity)]
    fn walk_sizes(
        dir: &Path,
        depth: u32,
        threads: usize,
        skip: &[std::path::PathBuf],
        check_skip: bool,
        cancel: Option<&AtomicBool>,
        child_hint: Option<&(dyn Fn(&Path) -> Option<ChildSizeHint> + Sync)>,
        on_child_done: Option<&(dyn Fn(&Path, u64, u64, u64, i64) + Sync)>,
        bytes_acc: &AtomicU64,
        files_acc: &AtomicU64,
        folders_acc: &AtomicU64,
        aborted: &AtomicBool,
        start: std::time::Instant,
        last_emit_ms: &AtomicU64,
        on_progress: Option<&(dyn Fn(u64, u64) + Sync)>,
    ) {
        if aborted.load(Ordering::Relaxed) || cancel.is_some_and(|c| c.load(Ordering::Relaxed)) {
            aborted.store(true, Ordering::Relaxed);
            return;
        }
        let mut subdirs: Vec<std::path::PathBuf> = Vec::new();
        let mut local_bytes = 0u64;
        let mut local_files = 0u64;
        if crate::entry::scan_dir_sizes_raw(
            dir,
            cancel,
            &mut |os_name| {
                let child = dir.join(os_name);
                if !check_skip || !skip.iter().any(|s| s == &child) {
                    subdirs.push(child);
                }
            },
            &mut |sz| {
                local_bytes += sz;
                local_files += 1;
                if local_files & 511 == 0 {
                    bytes_acc.fetch_add(local_bytes, Ordering::Relaxed);
                    files_acc.fetch_add(local_files, Ordering::Relaxed);
                    local_bytes = 0;
                    local_files = 0;
                    maybe_emit(start, last_emit_ms, bytes_acc, files_acc, on_progress);
                }
            },
        )
        .is_err()
        {
            if cancel.is_some_and(|c| c.load(Ordering::Relaxed)) {
                aborted.store(true, Ordering::Relaxed);
            }
            return;
        }

        let direct_subdirs = subdirs.len() as u64;
        if direct_subdirs > 0 {
            folders_acc.fetch_add(direct_subdirs, Ordering::Relaxed);
        }
        if local_files > 0 || local_bytes > 0 {
            bytes_acc.fetch_add(local_bytes, Ordering::Relaxed);
            files_acc.fetch_add(local_files, Ordering::Relaxed);
            if subdirs.is_empty() {
                maybe_emit(start, last_emit_ms, bytes_acc, files_acc, on_progress);
            }
        }
        if subdirs.is_empty() {
            return;
        }

        // Partition children by cached size: fresh hits reuse instantly, stale/known ones sort Largest -> Highest priority!
        let mut remaining: Vec<(std::path::PathBuf, crate::sizecache::SizeBucket, u64)> = Vec::new();
        let mut added_fresh = false;
        for sub in subdirs {
            if let Some((cb, cf, cfolders, fresh)) = child_hint.and_then(|f| f(&sub)) {
                if fresh {
                    bytes_acc.fetch_add(cb, Ordering::Relaxed);
                    files_acc.fetch_add(cf, Ordering::Relaxed);
                    if cfolders > 0 {
                        folders_acc.fetch_add(cfolders, Ordering::Relaxed);
                    }
                    added_fresh = true;
                } else {
                    remaining.push((sub, crate::sizecache::SizeBucket::from_bytes(cb), cb));
                }
            } else {
                remaining.push((sub, crate::sizecache::SizeBucket::Unknown, 0));
            }
        }
        if added_fresh && depth == 0 {
            if let Some(emit) = on_progress {
                last_emit_ms.store(start.elapsed().as_millis() as u64, Ordering::Relaxed);
                emit(bytes_acc.load(Ordering::Relaxed), files_acc.load(Ordering::Relaxed));
            }
        } else if added_fresh || local_files > 0 || local_bytes > 0 {
            maybe_emit(start, last_emit_ms, bytes_acc, files_acc, on_progress);
        }
        if remaining.is_empty() {
            return;
        }
        if remaining.len() > 1 {
            remaining.sort_unstable_by(|a, b| b.1.cmp(&a.1).then_with(|| b.2.cmp(&a.2)));
        }

        let run_child = |sub: &std::path::PathBuf| {
            if aborted.load(Ordering::Relaxed) || cancel.is_some_and(|c| c.load(Ordering::Relaxed)) {
                aborted.store(true, Ordering::Relaxed);
                return;
            }
            if on_child_done.is_some() && depth <= 2 {
                let c_bytes = AtomicU64::new(0);
                let c_files = AtomicU64::new(0);
                let c_folders = AtomicU64::new(0);
                walk_sizes(
                    sub,
                    depth + 1,
                    threads,
                    skip,
                    check_skip,
                    cancel,
                    child_hint,
                    on_child_done,
                    &c_bytes,
                    &c_files,
                    &c_folders,
                    aborted,
                    start,
                    last_emit_ms,
                    None,
                );
                let b = c_bytes.load(Ordering::Relaxed);
                let f = c_files.load(Ordering::Relaxed);
                let d = c_folders.load(Ordering::Relaxed);
                bytes_acc.fetch_add(b, Ordering::Relaxed);
                files_acc.fetch_add(f, Ordering::Relaxed);
                folders_acc.fetch_add(d, Ordering::Relaxed);
                maybe_emit(start, last_emit_ms, bytes_acc, files_acc, on_progress);
                if !aborted.load(Ordering::Relaxed) && !cancel.is_some_and(|c| c.load(Ordering::Relaxed)) {
                    if let Some(done_cb) = on_child_done {
                        let mtime = crate::sizecache::read_dir_mtime_ms(sub).unwrap_or(0);
                        done_cb(sub, b, f, d, mtime);
                    }
                }
            } else {
                walk_sizes(
                    sub,
                    depth + 1,
                    threads,
                    skip,
                    check_skip,
                    cancel,
                    child_hint,
                    None,
                    bytes_acc,
                    files_acc,
                    folders_acc,
                    aborted,
                    start,
                    last_emit_ms,
                    on_progress,
                );
            }
        };

        if threads > 1 && remaining.len() > 1 && depth < 12 {
            remaining.par_iter().for_each(|(sub, _, _)| run_child(sub));
        } else {
            for (sub, _, _) in &remaining {
                run_child(sub);
            }
        }
    }

    walk_sizes(
        path,
        0,
        threads.max(1),
        &skip,
        check_skip,
        cancel,
        child_hint,
        on_child_done,
        &bytes_acc,
        &files_acc,
        &folders_acc,
        &aborted,
        start,
        &last_emit_ms,
        on_progress,
    );

    let done = !aborted.load(Ordering::Relaxed) && !cancel.is_some_and(|c| c.load(Ordering::Relaxed));
    FastFolderSize {
        bytes: bytes_acc.load(Ordering::Relaxed),
        files: files_acc.load(Ordering::Relaxed),
        folders: folders_acc.load(Ordering::Relaxed),
        dir_mtime_ms,
        complete: done,
    }
}

/// Live parallel folder measurement that reuses cached direct-child stats, emits per-child stats as each
/// direct subdirectory finishes, and updates lock-free atomic progress counters along the way.
#[allow(clippy::type_complexity)]
pub fn folder_stats_live(
    path: &Path,
    threads: usize,
    cancel: Option<&AtomicBool>,
    progress: Option<&FolderStatsCounters>,
    cached_child: Option<&(dyn Fn(&Path) -> Option<FolderStats> + Sync)>,
    on_child_done: Option<&(dyn Fn(&Path, &FolderStats) + Sync)>,
) -> FolderStats {
    folder_stats_live_prioritized(path, threads, cancel, progress, cached_child, None, on_child_done)
}

/// Same as [`folder_stats_live`], plus `child_size_hint` to sort subdirectories by cached/known size bucket
/// descending so the largest folders execute first with highest priority.
#[allow(clippy::type_complexity)]
pub fn folder_stats_live_prioritized(
    path: &Path,
    threads: usize,
    cancel: Option<&AtomicBool>,
    progress: Option<&FolderStatsCounters>,
    cached_child: Option<&(dyn Fn(&Path) -> Option<FolderStats> + Sync)>,
    child_size_hint: Option<&(dyn Fn(&Path) -> u64 + Sync)>,
    on_child_done: Option<&(dyn Fn(&Path, &FolderStats) + Sync)>,
) -> FolderStats {
    use rayon::prelude::*;

    if cancel.is_some_and(|c| c.load(Ordering::Relaxed)) {
        return FolderStats {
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
        };
    }

    let skip = crate::index::default_skip_list();
    let check_skip = !skip.is_empty();
    let mut acc = StatsAccum::default();
    let mut subdirs: Vec<std::path::PathBuf> = Vec::new();
    let mut folders_here = 0u64;
    let mut files_here = 0u64;
    let mut bytes_here = 0u64;
    let mut flushed_files = 0u64;
    let mut flushed_bytes = 0u64;
    match crate::entry::scan_dir_stats(
        path,
        cancel,
        &mut |name, is_symlink| {
            folders_here += 1;
            if !is_symlink {
                let child = path.join(&name);
                if !check_skip || !skip.iter().any(|s| s == &child) {
                    subdirs.push(child);
                }
            }
        },
        &mut |ext, size, mtime, build_name| {
            acc.files += 1;
            acc.total_bytes += size;
            files_here += 1;
            bytes_here += size;
            acc.max_depth = acc.max_depth.max(1);
            if let Some(slot) = acc.by_ext.get_mut(ext) {
                slot.0 += 1;
                slot.1 += size;
            } else {
                acc.by_ext.insert(ext.to_string(), (1, size));
            }
            let mut full_cached: Option<String> = None;
            let mut full_path = || -> String {
                if let Some(s) = &full_cached {
                    return s.clone();
                }
                let s = path.join(build_name()).to_string_lossy().into_owned();
                full_cached = Some(s.clone());
                s
            };
            if let Some(ms) = mtime.filter(|&v| v > 0) {
                if acc.newest.as_ref().is_none_or(|cur| ms > cur.value) {
                    acc.newest = Some(PathStat { path: full_path(), value: ms });
                }
                if acc.oldest.as_ref().is_none_or(|cur| ms < cur.value) {
                    acc.oldest = Some(PathStat { path: full_path(), value: ms });
                }
            }
            acc.push_largest(size, &mut full_path);
            if let Some(p) = progress {
                if files_here - flushed_files >= 256 {
                    p.record_batch(files_here - flushed_files, 0, bytes_here - flushed_bytes, 1);
                    flushed_files = files_here;
                    flushed_bytes = bytes_here;
                }
            }
        },
    ) {
        Ok(_) => {}
        Err(_) => {
            if cancel.is_some_and(|c| c.load(Ordering::Relaxed)) {
                acc.cancelled = true;
            }
            return finalize_stats_accum(acc);
        }
    };

    if let Some(p) = progress {
        let live_depth = if files_here > 0 || folders_here > 0 { 1 } else { 0 };
        p.record_dir(files_here - flushed_files, folders_here, bytes_here - flushed_bytes, live_depth, &acc);
    }
    if folders_here > 0 {
        acc.folders += folders_here;
        acc.max_depth = acc.max_depth.max(1);
    }
    if subdirs.is_empty() {
        return finalize_stats_accum(acc);
    }

    if let Some(hint_fn) = child_size_hint {
        if subdirs.len() > 1 {
            let mut ranked: Vec<(crate::sizecache::SizeBucket, u64, std::path::PathBuf)> = subdirs
                .into_iter()
                .map(|sub| {
                    let b = hint_fn(&sub);
                    let bucket = if b > 0 { crate::sizecache::SizeBucket::from_bytes(b) } else { crate::sizecache::SizeBucket::Unknown };
                    (bucket, b, sub)
                })
                .collect();
            ranked.sort_unstable_by(|a, b| b.0.cmp(&a.0).then_with(|| b.1.cmp(&a.1)));
            subdirs = ranked.into_iter().map(|(_, _, s)| s).collect();
        }
    }

    // Resolve and accumulate ALL cached complete child subtrees BEFORE dispatching any uncached walk
    // so live progress counters start from the full cached subtotal rather than 0.
    let mut uncached_subdirs: Vec<std::path::PathBuf> = Vec::with_capacity(subdirs.len());
    for sub in subdirs {
        if cancel.is_some_and(|c| c.load(Ordering::Relaxed)) {
            acc.cancelled = true;
            return finalize_stats_accum(acc);
        }
        if let Some(cached) = cached_child.and_then(|f| f(&sub)) {
            if cached.complete {
                if let Some(p) = progress {
                    p.record_cached_child(&cached);
                }
                let (child_acc, child_empty) = StatsAccum::from_cached_child(&cached);
                if child_empty {
                    acc.empty_folders += 1;
                    if let Some(p) = progress {
                        p.empty_folders.fetch_add(1, Ordering::Relaxed);
                    }
                }
                acc.merge(child_acc);
                continue;
            }
        }
        uncached_subdirs.push(sub);
    }

    let measure_child = |sub: &std::path::PathBuf| -> (StatsAccum, bool) {
        if cancel.is_some_and(|c| c.load(Ordering::Relaxed)) {
            return (StatsAccum { cancelled: true, ..Default::default() }, false);
        }
        let (mut child_acc, child_empty) = walk_folder_stats(sub, 0, threads.max(1), &skip, cancel, progress);
        if !child_acc.cancelled {
            if let Some(cb) = on_child_done {
                let child_stats = finalize_stats_accum(StatsAccum {
                    files: child_acc.files,
                    folders: child_acc.folders,
                    total_bytes: child_acc.total_bytes,
                    max_depth: child_acc.max_depth,
                    empty_folders: child_acc.empty_folders,
                    by_ext: child_acc.by_ext.clone(),
                    newest: child_acc.newest.clone(),
                    oldest: child_acc.oldest.clone(),
                    largest: child_acc.largest.clone(),
                    min_largest: child_acc.min_largest,
                    cancelled: child_acc.cancelled,
                });
                cb(sub, &child_stats);
            }
        }
        if !child_empty {
            child_acc.max_depth += 1;
        } else {
            child_acc.max_depth = 1;
        }
        (child_acc, child_empty)
    };

    let children: Vec<(StatsAccum, bool)> = if threads > 1 && uncached_subdirs.len() > 1 {
        uncached_subdirs.par_iter().map(measure_child).collect()
    } else {
        uncached_subdirs.iter().map(measure_child).collect()
    };

    for (child_acc, child_empty) in children {
        if child_empty {
            acc.empty_folders += 1;
            if let Some(p) = progress {
                p.empty_folders.fetch_add(1, Ordering::Relaxed);
            }
        }
        acc.merge(child_acc);
    }
    finalize_stats_accum(acc)
}

/// Two-phase directory measurement result: Phase 1 fast size/count total + Phase 2 complex metadata stats.
pub struct TwoPhaseResult {
    pub fast: FastFolderSize,
    pub stats: FolderStats,
}

/// Run Phase 1 (fast size & counts scan, cached immediately via `on_phase1`) followed by Phase 2
/// (complex metadata: file types, largest files, oldest/newest, empty folders, depth) ordered largest-first.
#[allow(clippy::too_many_arguments, clippy::type_complexity)]
pub fn scan_folder_two_phase(
    path: &Path,
    threads: usize,
    cancel: Option<&AtomicBool>,
    progress: Option<&FolderStatsCounters>,
    size_hint: Option<&(dyn Fn(&Path) -> Option<ChildSizeHint> + Sync)>,
    on_phase1_child: Option<&(dyn Fn(&Path, u64, u64, u64, i64) + Sync)>,
    on_phase1_done: Option<&(dyn Fn(&FastFolderSize) + Sync)>,
    cached_child_stats: Option<&(dyn Fn(&Path) -> Option<FolderStats> + Sync)>,
    on_phase2_child: Option<&(dyn Fn(&Path, &FolderStats) + Sync)>,
) -> TwoPhaseResult {
    let discovered_sizes = parking_lot::Mutex::new(HashMap::<std::path::PathBuf, u64>::new());
    let phase1_child_wrap = |sub: &Path, b: u64, f: u64, d: u64, m: i64| {
        discovered_sizes.lock().insert(sub.to_path_buf(), b);
        if let Some(cb) = on_phase1_child {
            cb(sub, b, f, d, m);
        }
    };
    let fast = folder_size_fast_prioritized(
        path,
        threads,
        cancel,
        size_hint,
        None,
        Some(&phase1_child_wrap),
    );
    if fast.complete {
        if let Some(cb) = on_phase1_done {
            cb(&fast);
        }
    }
    let hint_lookup = |sub: &Path| -> u64 {
        discovered_sizes
            .lock()
            .get(sub)
            .copied()
            .or_else(|| size_hint.and_then(|f| f(sub)).map(|(b, _, _, _)| b))
            .unwrap_or(0)
    };
    let stats = folder_stats_live_prioritized(
        path,
        threads,
        cancel,
        progress,
        cached_child_stats,
        Some(&hint_lookup),
        on_phase2_child,
    );
    TwoPhaseResult { fast, stats }
}

const STATS_DISK_MAGIC: &[u8; 8] = b"FASTFS1\0";
const STATS_DISK_VERSION: u32 = 1;

fn stats_cache_key(path: &Path) -> String {
    crate::foldercache::norm_key(&path.to_string_lossy())
}

fn stats_disk_file(dir: &Path, key: &str) -> std::path::PathBuf {
    let mut h: u64 = 0xcbf29ce484222325;
    for b in key.bytes() {
        h ^= b as u64;
        h = h.wrapping_mul(0x100000001b3);
    }
    dir.join(format!("{h:016x}.bin"))
}

fn key_is_under(path_key: &str, rule_key: &str) -> bool {
    if rule_key.is_empty() {
        return false;
    }
    if path_key == rule_key {
        return true;
    }
    let sep_ok = rule_key.ends_with('/');
    path_key.starts_with(rule_key) && (sep_ok || path_key[rule_key.len()..].starts_with('/'))
}

#[derive(Serialize, Deserialize, Clone)]
struct DiskStatsRecord {
    version: u32,
    key: String,
    display_path: String,
    saved_at_secs: u64,
    dir_mtime_ms: i64,
    stats: FolderStats,
}

#[derive(Clone)]
pub struct DiskStatsFlushItem {
    pub key: String,
    pub display_path: String,
    pub saved_at_secs: u64,
    pub dir_mtime_ms: i64,
    pub stats: FolderStats,
}

fn read_disk_stats_file(file: &Path) -> Option<DiskStatsRecord> {
    let raw = fs::read(file).ok()?;
    if !raw.starts_with(STATS_DISK_MAGIC) {
        return None;
    }
    let rec: DiskStatsRecord = bincode::deserialize(&raw[STATS_DISK_MAGIC.len()..]).ok()?;
    (rec.version == STATS_DISK_VERSION).then_some(rec)
}

/// Prune persisted Tier-2 folder-stats `.bin` files matching any normalized `rule_key` without holding locks.
pub fn prune_disk_stats_under(dir: &Path, rules: &[String]) {
    if rules.is_empty() {
        return;
    }
    let Ok(rd) = fs::read_dir(dir) else {
        return;
    };
    for ent in rd.filter_map(|e| e.ok()) {
        let p = ent.path();
        if p.extension().and_then(|s| s.to_str()) == Some("bin") {
            if let Some(rec) = read_disk_stats_file(&p) {
                if rules.iter().any(|rule| key_is_under(&rec.key, rule)) {
                    let _ = fs::remove_file(&p);
                }
            }
        }
    }
}

/// Load persisted Tier-2 [`FolderStats`] files from disk without holding any [`FolderStatsCache`] mutex.
pub fn load_disk_stats_batch(
    dir: &Path,
    paths: &[PathBuf],
    now_secs: u64,
    ttl_secs: u64,
    cancel: Option<&AtomicBool>,
) -> Vec<(PathBuf, FolderStats, u64, i64)> {
    let mut out = Vec::new();
    for p in paths {
        if cancel.is_some_and(|c| c.load(Ordering::Relaxed)) {
            break;
        }
        let key = stats_cache_key(p);
        let Some(rec) = read_disk_stats_file(&stats_disk_file(dir, &key)) else {
            continue;
        };
        if rec.key != key || !rec.stats.complete || now_secs.saturating_sub(rec.saved_at_secs) > ttl_secs {
            continue;
        }
        out.push((p.clone(), rec.stats, rec.saved_at_secs, rec.dir_mtime_ms));
    }
    out
}

/// Write a batch of [`DiskStatsFlushItem`] files to `disk_dir` atomically and trim oldest files if exceeding `max_bytes`.
pub fn flush_stats_to_disk(disk_dir: &Path, max_bytes: u64, items: &[DiskStatsFlushItem]) -> Result<()> {
    if items.is_empty() {
        return Ok(());
    }
    fs::create_dir_all(disk_dir).map_err(|e| CoreError::io(disk_dir, e))?;
    for item in items {
        let dest = stats_disk_file(disk_dir, &item.key);
        let tmp = dest.with_extension("tmp");
        let payload = bincode::serialize(&DiskStatsRecord {
            version: STATS_DISK_VERSION,
            key: item.key.clone(),
            display_path: item.display_path.clone(),
            saved_at_secs: item.saved_at_secs,
            dir_mtime_ms: item.dir_mtime_ms,
            stats: item.stats.clone(),
        })
        .map_err(|e| CoreError::Invalid(e.to_string()))?;
        let mut buf = Vec::with_capacity(STATS_DISK_MAGIC.len() + payload.len());
        buf.extend_from_slice(STATS_DISK_MAGIC);
        buf.extend_from_slice(&payload);
        fs::write(&tmp, &buf).map_err(|e| CoreError::io(&tmp, e))?;
        let _ = fs::rename(&tmp, &dest);
    }
    if max_bytes > 0 && max_bytes < u64::MAX {
        prune_disk_stats_to_budget(disk_dir, max_bytes);
    }
    Ok(())
}

fn prune_disk_stats_to_budget(disk_dir: &Path, max_bytes: u64) {
    let Ok(rd) = fs::read_dir(disk_dir) else { return };
    let mut files: Vec<(std::path::PathBuf, u64, i64)> = Vec::new();
    let mut total = 0u64;
    for ent in rd.filter_map(|e| e.ok()) {
        let p = ent.path();
        if p.extension().and_then(|s| s.to_str()) != Some("bin") {
            continue;
        }
        if let Ok(m) = ent.metadata() {
            let len = m.len();
            total += len;
            let mt = to_millis(m.modified()).unwrap_or(0);
            files.push((p, len, mt));
        }
    }
    if total <= max_bytes {
        return;
    }
    files.sort_unstable_by_key(|a| a.2);
    for (p, len, _) in files {
        if total <= max_bytes {
            break;
        }
        if fs::remove_file(&p).is_ok() {
            total = total.saturating_sub(len);
        }
    }
}

/// Two-tier folder statistics cache:
/// - Tier 1 (RAM): fast bounded LRU for instant rendering while browsing.
/// - Tier 2 (Disk): persistent `FASTFS1` binary files in `cache/folder-stats/` so restarting or
///   evicting from RAM reloads cached folder stats straight back into memory on demand.
pub struct FolderStatsCache {
    map: HashMap<String, (FolderStats, u64, i64)>,
    order: std::collections::VecDeque<String>,
    dirty: HashMap<String, DiskStatsFlushItem>,
    pub max_entries: usize,
    pub disk_dir: Option<PathBuf>,
    pub disk_enabled: bool,
    pub disk_max_bytes: u64,
}

impl Default for FolderStatsCache {
    fn default() -> Self {
        Self::with_capacity(512)
    }
}

impl FolderStatsCache {
    pub fn with_capacity(max_entries: usize) -> Self {
        Self {
            map: HashMap::new(),
            order: std::collections::VecDeque::new(),
            dirty: HashMap::new(),
            max_entries: max_entries.max(1),
            disk_dir: None,
            disk_enabled: false,
            disk_max_bytes: u64::MAX,
        }
    }

    pub fn with_disk(
        max_entries: usize,
        disk_dir: Option<PathBuf>,
        disk_enabled: bool,
        disk_max_mb: usize,
    ) -> Self {
        Self {
            map: HashMap::new(),
            order: std::collections::VecDeque::new(),
            dirty: HashMap::new(),
            max_entries: max_entries.max(1),
            disk_dir,
            disk_enabled,
            disk_max_bytes: if disk_max_mb == 0 {
                u64::MAX
            } else {
                (disk_max_mb as u64) * 1024 * 1024
            },
        }
    }

    pub fn configure_disk(&mut self, max_entries: usize, disk_enabled: bool, disk_max_mb: usize) {
        self.max_entries = max_entries.max(1);
        self.disk_enabled = disk_enabled;
        self.disk_max_bytes = if disk_max_mb == 0 {
            u64::MAX
        } else {
            (disk_max_mb as u64) * 1024 * 1024
        };
        self.trim(self.max_entries);
    }

    fn insert_ram(&mut self, key: String, stats: FolderStats, now_secs: u64, dir_mtime_ms: i64) {
        if self.map.contains_key(&key) {
            self.order.retain(|k| k != &key);
        }
        self.map.insert(key.clone(), (stats, now_secs, dir_mtime_ms));
        self.order.push_back(key);
        while self.map.len() > self.max_entries {
            if let Some(evicted) = self.order.pop_front() {
                self.map.remove(&evicted);
            } else {
                break;
            }
        }
    }

    /// Directory for Tier-2 persisted stats when disk caching is enabled.
    pub fn disk_dir_if_enabled(&self) -> Option<PathBuf> {
        if self.disk_enabled {
            self.disk_dir.clone()
        } else {
            None
        }
    }

    /// Promote a stats entry already read from disk into Tier-1 RAM under a short lock.
    pub fn promote_loaded(&mut self, path: &Path, stats: FolderStats, saved_at_secs: u64, dir_mtime_ms: i64) {
        if stats.complete {
            let key = stats_cache_key(path);
            self.insert_ram(key, stats, saved_at_secs, dir_mtime_ms);
        }
    }

    /// Read from Tier-1 RAM only (immutable lookup; keeps existing signature compatible).
    pub fn get(&self, path: &Path, now_secs: u64, ttl_secs: u64) -> Option<FolderStats> {
        let key = stats_cache_key(path);
        let (stats, saved_at, _) = self.map.get(&key)?;
        if now_secs.saturating_sub(*saved_at) > ttl_secs {
            return None;
        }
        Some(stats.clone())
    }

    /// Read from Tier-1 RAM first; on RAM miss, load from persistent Tier-2 disk cache and promote back into RAM.
    pub fn get_or_load(&mut self, path: &Path, now_secs: u64, ttl_secs: u64) -> Option<FolderStats> {
        self.get_with_meta(path, now_secs, ttl_secs).map(|(stats, _, _)| stats)
    }

    /// Read from RAM or Tier-2 disk cache and return `(stats, dir_mtime_ms, saved_at_secs)`.
    pub fn get_with_meta(&mut self, path: &Path, now_secs: u64, ttl_secs: u64) -> Option<(FolderStats, i64, u64)> {
        let key = stats_cache_key(path);
        if let Some((stats, saved_at, mtime_ms)) = self.map.get(&key) {
            if now_secs.saturating_sub(*saved_at) <= ttl_secs {
                let cloned = stats.clone();
                let saved = *saved_at;
                let mtime = *mtime_ms;
                self.order.retain(|k| k != &key);
                self.order.push_back(key);
                return Some((cloned, mtime, saved));
            }
        }
        if !self.disk_enabled {
            return None;
        }
        let dir = self.disk_dir.as_ref()?;
        let rec = read_disk_stats_file(&stats_disk_file(dir, &key))?;
        if rec.key != key || !rec.stats.complete {
            return None;
        }
        if now_secs.saturating_sub(rec.saved_at_secs) > ttl_secs {
            return None;
        }
        let cloned = rec.stats.clone();
        self.insert_ram(key, rec.stats, rec.saved_at_secs, rec.dir_mtime_ms);
        Some((cloned, rec.dir_mtime_ms, rec.saved_at_secs))
    }

    pub fn put(&mut self, path: &Path, stats: FolderStats, now_secs: u64) {
        self.put_with_meta(path, stats, 0, now_secs);
    }

    pub fn put_with_meta(&mut self, path: &Path, stats: FolderStats, dir_mtime_ms: i64, now_secs: u64) {
        if !stats.complete {
            return;
        }
        let key = stats_cache_key(path);
        if self.disk_enabled && self.disk_dir.is_some() {
            self.dirty.insert(
                key.clone(),
                DiskStatsFlushItem {
                    key: key.clone(),
                    display_path: path.to_string_lossy().into_owned(),
                    saved_at_secs: now_secs,
                    dir_mtime_ms,
                    stats: stats.clone(),
                },
            );
            // Bound pending dirty snapshots so RAM cannot grow unboundedly before a disk flush.
            const MAX_DIRTY_STATS: usize = 128;
            if self.dirty.len() > MAX_DIRTY_STATS {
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
        self.insert_ram(key, stats, now_secs, dir_mtime_ms);
    }

    /// Snapshot pending disk writes so callers release the mutex before doing file I/O.
    pub fn take_dirty_for_disk(&mut self) -> Option<(PathBuf, u64, Vec<DiskStatsFlushItem>)> {
        if !self.disk_enabled || self.dirty.is_empty() {
            return None;
        }
        let dir = self.disk_dir.clone()?;
        let items: Vec<DiskStatsFlushItem> = self.dirty.drain().map(|(_, v)| v).collect();
        Some((dir, self.disk_max_bytes, items))
    }

    /// Update cached ancestor [`FolderStats`] totals when a subdirectory inside the app changes
    /// instead of throwing away unrelated sibling subtrees. Returns count of ancestors updated.
    #[allow(clippy::too_many_arguments)]
    pub fn update_ancestors_after_subdir_delta(
        &mut self,
        edited_dir: &Path,
        old_bytes: u64,
        new_bytes: u64,
        old_files: u64,
        new_files: u64,
        old_folders: u64,
        new_folders: u64,
        now_secs: u64,
    ) -> usize {
        let self_key = stats_cache_key(edited_dir);
        let db = new_bytes as i128 - old_bytes as i128;
        let df = new_files as i128 - old_files as i128;
        let ddirs = new_folders as i128 - old_folders as i128;
        let apply = |base: u64, delta: i128| -> u64 {
            if delta >= 0 {
                base.saturating_add(delta.min(u64::MAX as i128) as u64)
            } else {
                base.saturating_sub(delta.unsigned_abs().min(u64::MAX as u128) as u64)
            }
        };
        let mut updated = 0usize;
        let mut cur = edited_dir.parent();
        let mut seen = std::collections::HashSet::new();
        while let Some(anc) = cur {
            let ak = stats_cache_key(anc);
            if ak.is_empty() || ak == self_key || !seen.insert(ak.clone()) {
                break;
            }
            if let Some((stats, saved_at, mtime)) = self.map.get_mut(&ak) {
                stats.total_bytes = apply(stats.total_bytes, db);
                stats.files = apply(stats.files, df);
                stats.folders = apply(stats.folders, ddirs);
                *saved_at = now_secs;
                let stats_clone = stats.clone();
                let mt = *mtime;
                if self.disk_enabled && self.disk_dir.is_some() {
                    self.dirty.insert(
                        ak.clone(),
                        DiskStatsFlushItem {
                            key: ak,
                            display_path: anc.to_string_lossy().into_owned(),
                            saved_at_secs: now_secs,
                            dir_mtime_ms: mt,
                            stats: stats_clone,
                        },
                    );
                }
                updated += 1;
            }
            cur = anc.parent();
        }
        updated
    }

    /// Update `edited_dir` in cache and incrementally roll the signed delta up into every cached ancestor
    /// (preserving siblings and ancestor totals without dropping to 0). Returns updated `(ancestor_path, stats)`.
    pub fn apply_incremental_subdir_update(
        &mut self,
        edited_dir: &Path,
        prev_snapshot: Option<&FolderStats>,
        new_stats: &FolderStats,
        new_mtime_ms: i64,
        now_secs: u64,
    ) -> Vec<(PathBuf, FolderStats)> {
        if !new_stats.complete {
            return Vec::new();
        }
        let self_key = stats_cache_key(edited_dir);
        let old = prev_snapshot
            .cloned()
            .or_else(|| self.map.get(&self_key).map(|(s, _, _)| s.clone()));
        self.put_with_meta(edited_dir, new_stats.clone(), new_mtime_ms, now_secs);
        let Some(old) = old else {
            return Vec::new();
        };

        let db = new_stats.total_bytes as i128 - old.total_bytes as i128;
        let df = new_stats.files as i128 - old.files as i128;
        let ddirs = new_stats.folders as i128 - old.folders as i128;
        let apply = |base: u64, delta: i128| -> u64 {
            if delta >= 0 {
                base.saturating_add(delta.min(u64::MAX as i128) as u64)
            } else {
                base.saturating_sub(delta.unsigned_abs().min(u64::MAX as u128) as u64)
            }
        };

        let mut updated = Vec::new();
        let mut cur = edited_dir.parent();
        let mut seen = std::collections::HashSet::new();
        while let Some(anc) = cur {
            let ak = stats_cache_key(anc);
            if ak.is_empty() || ak == self_key || !seen.insert(ak.clone()) {
                break;
            }
            if let Some((stats, saved_at, mtime)) = self.map.get_mut(&ak) {
                stats.total_bytes = apply(stats.total_bytes, db);
                stats.files = apply(stats.files, df);
                stats.folders = apply(stats.folders, ddirs);
                if let Some(ref nw) = new_stats.newest {
                    if stats.newest.as_ref().is_none_or(|cur_n| nw.value > cur_n.value) {
                        stats.newest = Some(nw.clone());
                    }
                }
                if let Some(ref ol) = new_stats.oldest {
                    if stats.oldest.as_ref().is_none_or(|cur_o| ol.value < cur_o.value) {
                        stats.oldest = Some(ol.clone());
                    }
                }
                *saved_at = now_secs;
                let stats_clone = stats.clone();
                let mt = *mtime;
                if self.disk_enabled && self.disk_dir.is_some() {
                    self.dirty.insert(
                        ak.clone(),
                        DiskStatsFlushItem {
                            key: ak,
                            display_path: anc.to_string_lossy().into_owned(),
                            saved_at_secs: now_secs,
                            dir_mtime_ms: mt,
                            stats: stats_clone.clone(),
                        },
                    );
                }
                updated.push((anc.to_path_buf(), stats_clone));
            }
            cur = anc.parent();
        }
        updated
    }

    /// Quietly detect direct subdirectories of `parent` whose on-disk mtime differs from cache.
    pub fn stale_cached_subdirs(
        &mut self,
        live_subdirs: &[(PathBuf, i64)],
        now_secs: u64,
        ttl_secs: u64,
    ) -> Vec<PathBuf> {
        let mut dirty = Vec::new();
        for (sub, live_mtime) in live_subdirs {
            match self.get_with_meta(sub, now_secs, ttl_secs) {
                Some((_, cached_mtime, _)) if cached_mtime > 0 && *live_mtime > 0 && cached_mtime == *live_mtime => {}
                _ => dirty.push(sub.clone()),
            }
        }
        dirty
    }

    pub fn len(&self) -> usize {
        self.map.len()
    }

    pub fn dirty_len(&self) -> usize {
        self.dirty.len()
    }

    /// Approximate RAM held by Tier-1 entries and pending Tier-2 dirty snapshots.
    pub fn memory_bytes(&self) -> usize {
        let stats_size = |s: &FolderStats| -> usize {
            std::mem::size_of::<FolderStats>()
                + (s.largest.len() + s.newest.iter().count() + s.oldest.iter().count()) * 96
                + s.by_type.len() * 48
        };
        let ram: usize = self
            .map
            .iter()
            .map(|(k, (s, _, _))| k.len() + 64 + stats_size(s))
            .sum();
        let dirty: usize = self
            .dirty
            .values()
            .map(|item| item.key.len() + item.display_path.len() + 64 + stats_size(&item.stats))
            .sum();
        ram.saturating_add(dirty)
    }

    pub fn is_empty(&self) -> bool {
        self.map.is_empty()
    }

    /// Remove one exact cached directory entry from RAM, dirty queue, and Tier-2 disk storage.
    pub fn remove_exact(&mut self, dir: &Path) -> bool {
        let key = stats_cache_key(dir);
        let removed_ram = self.map.remove(&key).is_some();
        let removed_dirty = self.dirty.remove(&key).is_some();
        if removed_ram {
            self.order.retain(|k| k != &key);
        }
        let mut removed_disk = false;
        if let Some(d) = &self.disk_dir {
            removed_disk = fs::remove_file(stats_disk_file(d, &key)).is_ok();
        }
        removed_ram || removed_dirty || removed_disk
    }

    /// Prune RAM, dirty, and cached entries strictly under `root` whose normalized key is absent from `live_norm_keys`.
    pub fn prune_missing_under(
        &mut self,
        root: &Path,
        live_norm_keys: &std::collections::HashSet<String>,
    ) -> usize {
        let rule = stats_cache_key(root);
        let drop_keys: Vec<String> = self
            .map
            .keys()
            .filter(|k| key_is_under(k.as_str(), &rule) && k.as_str() != rule.as_str() && !live_norm_keys.contains(*k))
            .cloned()
            .collect();
        let mut removed = 0usize;
        for k in &drop_keys {
            self.map.remove(k);
            self.dirty.remove(k);
            if let Some(d) = &self.disk_dir {
                let _ = fs::remove_file(stats_disk_file(d, k));
            }
            removed += 1;
        }
        if !drop_keys.is_empty() {
            self.order.retain(|k| !drop_keys.iter().any(|d| d == k));
        }
        let dirty_drop: Vec<String> = self
            .dirty
            .keys()
            .filter(|k| key_is_under(k.as_str(), &rule) && k.as_str() != rule.as_str() && !live_norm_keys.contains(*k))
            .cloned()
            .collect();
        for k in dirty_drop {
            self.dirty.remove(&k);
            if let Some(d) = &self.disk_dir {
                let _ = fs::remove_file(stats_disk_file(d, &k));
            }
            removed += 1;
        }
        removed
    }

    /// Invalidate any cached entry that either contains `dir` (ancestors) or lies inside `dir`.
    pub fn invalidate_affecting(&mut self, dir: &Path) {
        let key = stats_cache_key(dir);
        let keys_to_drop: Vec<String> = self
            .map
            .keys()
            .filter(|k| key_is_under(k.as_str(), &key) || key_is_under(&key, k.as_str()))
            .cloned()
            .collect();
        if !keys_to_drop.is_empty() {
            for k in &keys_to_drop {
                self.map.remove(k);
                self.dirty.remove(k);
                if let Some(d) = &self.disk_dir {
                    let _ = fs::remove_file(stats_disk_file(d, k));
                }
            }
            self.order.retain(|k| !keys_to_drop.iter().any(|d| d == k));
        }
        self.dirty.retain(|k, _| !key_is_under(k.as_str(), &key) && !key_is_under(&key, k.as_str()));
        if let Some(d) = &self.disk_dir {
            let _ = fs::remove_file(stats_disk_file(d, &key));
        }
    }

    /// Remove in-memory and pending dirty entries under `prefix`, returning `(disk_dir, rule_key)` for lock-free disk pruning.
    pub fn remove_under_ram(&mut self, prefix: &Path) -> Option<(PathBuf, String)> {
        let rule = stats_cache_key(prefix);
        let keys_to_drop: Vec<String> = self
            .map
            .keys()
            .filter(|k| key_is_under(k.as_str(), &rule))
            .cloned()
            .collect();
        if !keys_to_drop.is_empty() {
            for k in &keys_to_drop {
                self.map.remove(k);
            }
            self.order.retain(|k| !keys_to_drop.iter().any(|d| d == k));
        }
        self.dirty.retain(|k, _| !key_is_under(k.as_str(), &rule));
        self.disk_dir.as_ref().map(|d| (d.clone(), rule))
    }

    pub fn remove_under(&mut self, prefix: &Path) {
        if let Some((d, rule)) = self.remove_under_ram(prefix) {
            prune_disk_stats_under(&d, &[rule]);
        }
    }

    pub fn trim(&mut self, keep: usize) {
        while self.map.len() > keep {
            if let Some(evicted) = self.order.pop_front() {
                self.map.remove(&evicted);
            } else {
                break;
            }
        }
    }

    /// Clear Tier-1 RAM entries only (never wipes pending dirty writes or persistent Tier-2 disk storage).
    pub fn clear_ram(&mut self) {
        self.map.clear();
        self.map.shrink_to_fit();
        self.order.clear();
        self.order.shrink_to_fit();
    }

    /// Clear both Tier-1 RAM and Tier-2 disk cache (explicit user Clear Cache).
    pub fn clear(&mut self) {
        self.map.clear();
        self.order.clear();
        self.dirty.clear();
        if let Some(d) = &self.disk_dir {
            let _ = fs::remove_dir_all(d);
        }
    }
}

/// Count persistent [`FolderStats`] disk files under `root`: `(dir_items, dir_bytes, total_items, total_bytes)`.
pub fn disk_stats_under(disk_dir: &Path, root: &Path) -> (usize, u64, usize, u64) {
    let Ok(rd) = fs::read_dir(disk_dir) else {
        return (0, 0, 0, 0);
    };
    let rule = stats_cache_key(root);
    let (mut dir_items, mut dir_bytes, mut total_items, mut total_bytes) = (0usize, 0u64, 0usize, 0u64);
    for ent in rd.filter_map(|e| e.ok()) {
        let p = ent.path();
        if p.extension().and_then(|s| s.to_str()) != Some("bin") {
            continue;
        }
        let len = ent.metadata().map(|m| m.len()).unwrap_or(0);
        if let Some(rec) = read_disk_stats_file(&p) {
            total_items += 1;
            total_bytes += len;
            if key_is_under(&rec.key, &rule) {
                dir_items += 1;
                dir_bytes += len;
            }
        }
    }
    (dir_items, dir_bytes, total_items, total_bytes)
}

/// Compute stats for the subtree rooted at `root` in an existing index.
pub fn stats_from_index(idx: &Index, root: u32) -> FolderStats {
    let end = idx.subtree_end(root);
    let (mut files, mut folders, mut total) = (0u64, 0u64, 0u64);
    let mut by_ext: HashMap<String, (u64, u64)> = HashMap::new();
    let mut newest: Option<(u32, i64)> = None;
    let mut oldest: Option<(u32, i64)> = None;
    let mut largest: Vec<(u64, u32)> = Vec::new();
    // Depth per node relative to root; parents precede children.
    let mut depth = vec![0u32; (end - root) as usize];
    let mut child_count = vec![0u32; (end - root) as usize];
    let mut max_depth = 0;

    for id in root + 1..end {
        let n = idx.node(id);
        let rel = (id - root) as usize;
        if n.parent != NO_PARENT && n.parent >= root {
            let p = (n.parent - root) as usize;
            depth[rel] = depth[p] + 1;
            child_count[p] += 1;
        }
        max_depth = max_depth.max(depth[rel]);
        if n.is_dir() {
            folders += 1;
            continue;
        }
        files += 1;
        total += n.size;
        let name = idx.name(id);
        let ext = match name.rfind('.') {
            Some(i) if i > 0 && i + 1 < name.len() => name[i + 1..].to_lowercase(),
            _ => "(none)".to_string(),
        };
        let e = by_ext.entry(ext).or_default();
        e.0 += 1;
        e.1 += n.size;
        if n.mtime > 0 {
            if newest.map(|(_, t)| n.mtime > t).unwrap_or(true) {
                newest = Some((id, n.mtime));
            }
            if oldest.map(|(_, t)| n.mtime < t).unwrap_or(true) {
                oldest = Some((id, n.mtime));
            }
        }
        largest.push((n.size, id));
        if largest.len() > 4096 {
            largest.sort_unstable_by(|a, b| b.cmp(a));
            largest.truncate(10);
        }
    }
    largest.sort_unstable_by(|a, b| b.cmp(a));
    largest.truncate(10);

    let empty_folders = (root + 1..end)
        .filter(|&id| idx.node(id).is_dir() && child_count[(id - root) as usize] == 0)
        .count() as u64;

    let mut by_type: Vec<TypeUsage> = by_ext
        .into_iter()
        .map(|(extension, (count, bytes))| TypeUsage { extension, count, bytes })
        .collect();
    by_type.sort_by(|a, b| b.bytes.cmp(&a.bytes).then(b.count.cmp(&a.count)));
    by_type.truncate(12);

    let stat = |(id, t): (u32, i64)| PathStat { path: idx.path_of(id).to_string_lossy().into_owned(), value: t * 1000 };
    FolderStats {
        files,
        folders,
        total_bytes: total,
        max_depth,
        largest: largest
            .into_iter()
            .map(|(size, id)| PathStat { path: idx.path_of(id).to_string_lossy().into_owned(), value: size as i64 })
            .collect(),
        by_type,
        newest: newest.map(stat),
        oldest: oldest.map(stat),
        empty_folders,
        complete: !idx.truncated,
    }
}

/// Compute complete folder statistics directly from a saved `FASTIDX2` disk index file without
/// loading the whole drive index into memory. Returns `None` when the file is missing, truncated,
/// or does not contain `path` as a directory.
pub fn stats_from_disk_index(disk_path: &Path, path: &Path) -> Option<FolderStats> {
    stats_from_disk_index_with(disk_path, path, None, None)
}

/// Same as [`stats_from_disk_index`], with cooperative cancellation and periodic heartbeat callbacks
/// so large drive indexes abort immediately on navigation and never trigger false hung-command alarms.
pub fn stats_from_disk_index_with(
    disk_path: &Path,
    path: &Path,
    cancel: Option<&AtomicBool>,
    on_progress: Option<&(dyn Fn() + Sync)>,
) -> Option<FolderStats> {
    if cancel.is_some_and(|c| c.load(Ordering::Relaxed)) {
        return None;
    }
    let mut reader = DiskIndexReader::open(disk_path).ok().flatten()?;
    if reader.hdr.truncated {
        return None;
    }
    if let Some(beat) = on_progress {
        beat();
    }
    let root = reader.find_path_cancel_with(path, cancel, on_progress)?;
    let root_node = reader.read_node(root)?;
    if !root_node.is_dir() {
        return None;
    }

    let total_nodes = reader.hdr.nodes_len as u32;
    let mut end = root + 1;
    let (mut files, mut folders, mut total) = (0u64, 0u64, 0u64);
    let mut depth: Vec<u32> = vec![0];
    let mut child_count: Vec<u32> = vec![0];
    let mut is_dir_flags: Vec<bool> = vec![true];
    let mut file_slices: Vec<(u32, u16, u64)> = Vec::new();
    let mut min_name_off = u64::MAX;
    let mut max_name_end = 0u64;
    let mut max_depth = 0u32;
    let mut newest: Option<(u32, i64)> = None;
    let mut oldest: Option<(u32, i64)> = None;
    let mut largest: Vec<(u64, u32)> = Vec::new();
    let mut ticks = 0u32;

    while end < total_nodes {
        ticks = ticks.wrapping_add(1);
        if ticks & 1023 == 0 {
            if cancel.is_some_and(|c| c.load(Ordering::Relaxed)) {
                return None;
            }
            if let Some(beat) = on_progress {
                beat();
            }
        }
        let n = reader.read_node(end)?;
        if n.parent == NO_PARENT || n.parent < root {
            break;
        }
        let p_rel = (n.parent - root) as usize;
        let d = depth.get(p_rel).copied().unwrap_or(0) + 1;
        if let Some(cc) = child_count.get_mut(p_rel) {
            *cc += 1;
        }
        depth.push(d);
        child_count.push(0);
        let dir = n.is_dir();
        is_dir_flags.push(dir);
        max_depth = max_depth.max(d);
        if dir {
            folders += 1;
        } else {
            files += 1;
            total += n.size;
            let off = n.name_off as u64;
            min_name_off = min_name_off.min(off);
            max_name_end = max_name_end.max(off + n.name_len as u64);
            file_slices.push((n.name_off, n.name_len, n.size));
            if n.mtime > 0 {
                if newest.map(|(_, t)| n.mtime > t).unwrap_or(true) {
                    newest = Some((end, n.mtime));
                }
                if oldest.map(|(_, t)| n.mtime < t).unwrap_or(true) {
                    oldest = Some((end, n.mtime));
                }
            }
            largest.push((n.size, end));
            if largest.len() > 4096 {
                largest.sort_unstable_by(|a, b| b.cmp(a));
                largest.truncate(10);
            }
        }
        end += 1;
    }
    largest.sort_unstable_by(|a, b| b.cmp(a));
    largest.truncate(10);

    let mut by_ext: HashMap<String, (u64, u64)> = HashMap::new();
    let span = max_name_end.saturating_sub(min_name_off);
    if !file_slices.is_empty() && span > 0 && span <= 32 * 1024 * 1024 {
        let names_buf = reader.read_names_range(min_name_off, span as usize)?;
        for (idx, (off, len, sz)) in file_slices.into_iter().enumerate() {
            if idx & 4095 == 0 {
                if cancel.is_some_and(|c| c.load(Ordering::Relaxed)) {
                    return None;
                }
                if let Some(beat) = on_progress {
                    beat();
                }
            }
            let start = (off as u64 - min_name_off) as usize;
            let end_i = start.saturating_add(len as usize);
            if end_i <= names_buf.len() {
                let name = std::str::from_utf8(&names_buf[start..end_i]).unwrap_or("");
                let ext = match name.rfind('.') {
                    Some(i) if i > 0 && i + 1 < name.len() => name[i + 1..].to_ascii_lowercase(),
                    _ => "(none)".to_string(),
                };
                let e = by_ext.entry(ext).or_default();
                e.0 += 1;
                e.1 += sz;
            }
        }
    } else {
        for (idx, id) in (root + 1..end).enumerate() {
            if idx & 1023 == 0 {
                if cancel.is_some_and(|c| c.load(Ordering::Relaxed)) {
                    return None;
                }
                if let Some(beat) = on_progress {
                    beat();
                }
            }
            let rel = (id - root) as usize;
            if is_dir_flags[rel] {
                continue;
            }
            let n = reader.read_node(id)?;
            let name = reader.read_name(&n)?;
            let ext = match name.rfind('.') {
                Some(i) if i > 0 && i + 1 < name.len() => name[i + 1..].to_ascii_lowercase(),
                _ => "(none)".to_string(),
            };
            let e = by_ext.entry(ext).or_default();
            e.0 += 1;
            e.1 += n.size;
        }
    }

    let empty_folders = (1..child_count.len()).filter(|&rel| is_dir_flags[rel] && child_count[rel] == 0).count() as u64;
    let mut by_type: Vec<TypeUsage> = by_ext
        .into_iter()
        .map(|(extension, (count, bytes))| TypeUsage { extension, count, bytes })
        .collect();
    by_type.sort_by(|a, b| b.bytes.cmp(&a.bytes).then(b.count.cmp(&a.count)));
    by_type.truncate(12);

    let mut dir_cache = HashMap::new();
    let mut resolve_stat = |id: u32, val: i64| -> PathStat {
        let full = reader
            .path_and_name_cached(id, &mut dir_cache)
            .map(|(p, _)| p.to_string_lossy().into_owned())
            .unwrap_or_default();
        PathStat { path: full, value: val }
    };

    Some(FolderStats {
        files,
        folders,
        total_bytes: total,
        max_depth,
        largest: largest.into_iter().map(|(sz, id)| resolve_stat(id, sz as i64)).collect(),
        by_type,
        newest: newest.map(|(id, t)| resolve_stat(id, t * 1000)),
        oldest: oldest.map(|(id, t)| resolve_stat(id, t * 1000)),
        empty_folders,
        complete: true,
    })
}

/// Compute `(total_bytes, files)` for every direct subfolder of `dir` in a single sequential pass
/// over a `FASTIDX2` disk index file so listing views never re-open and scan huge indexes N times.
pub fn child_sizes_from_disk_index(
    disk_path: &Path,
    dir: &Path,
    cancel: Option<&AtomicBool>,
    on_progress: Option<&(dyn Fn() + Sync)>,
) -> HashMap<String, (u64, u64)> {
    let mut out = HashMap::new();
    if cancel.is_some_and(|c| c.load(Ordering::Relaxed)) {
        return out;
    }
    let Some(mut reader) = DiskIndexReader::open(disk_path).ok().flatten() else {
        return out;
    };
    if reader.hdr.truncated {
        return out;
    }
    let Some(parent_id) = reader.find_path_cancel_with(dir, cancel, on_progress) else {
        return out;
    };
    let Some(parent_node) = reader.read_node(parent_id) else {
        return out;
    };
    if !parent_node.is_dir() {
        return out;
    }
    let total_nodes = reader.hdr.nodes_len as u32;
    let mut active: Option<(String, u64, u64)> = None;
    let mut ticks = 0u32;
    let mut id = parent_id + 1;
    while id < total_nodes {
        ticks = ticks.wrapping_add(1);
        if ticks & 1023 == 0 {
            if cancel.is_some_and(|c| c.load(Ordering::Relaxed)) {
                return out;
            }
            if let Some(beat) = on_progress {
                beat();
            }
        }
        let Some(n) = reader.read_node(id) else {
            break;
        };
        if n.parent == NO_PARENT || n.parent < parent_id {
            break;
        }
        if n.parent == parent_id {
            if let Some((name, bytes, files)) = active.take() {
                let key = if cfg!(windows) { name.to_ascii_lowercase() } else { name };
                out.insert(key, (bytes, files));
            }
            if n.is_dir() {
                if let Some(name) = reader.read_name(&n) {
                    active = Some((name, 0, 0));
                }
            }
        } else if let Some((_, ref mut bytes, ref mut files)) = active {
            if !n.is_dir() {
                *files += 1;
                *bytes += n.size;
            }
        }
        id += 1;
    }
    if let Some((name, bytes, files)) = active {
        let key = if cfg!(windows) { name.to_ascii_lowercase() } else { name };
        out.insert(key, (bytes, files));
    }
    out
}

/// SHA-256 of a file, streamed. Returns `None` if cancelled.
pub fn sha256(path: &Path, cancel: Option<&AtomicBool>) -> Result<Option<String>> {
    use sha2::{Digest, Sha256};
    use std::io::Read;
    let mut f = fs::File::open(path).map_err(|e| CoreError::io(path, e))?;
    let mut hasher = Sha256::new();
    let mut buf = vec![0u8; 1 << 20];
    loop {
        if cancel.map(|c| c.load(std::sync::atomic::Ordering::Relaxed)).unwrap_or(false) {
            return Ok(None);
        }
        let n = f.read(&mut buf).map_err(|e| CoreError::io(path, e))?;
        if n == 0 {
            break;
        }
        hasher.update(&buf[..n]);
    }
    Ok(Some(hasher.finalize().iter().map(|b| format!("{b:02x}")).collect()))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::index::tests::sample_tree;
    use crate::index::ScanOptions;

    #[test]
    fn file_and_folder_details() {
        let d = sample_tree();
        let f = details(&d.path().join("docs/reports/q2-report.pdf"), &[]).unwrap();
        assert_eq!(f.kind, "file");
        assert_eq!(f.size, 5000);
        assert_eq!(f.extension.as_deref(), Some("pdf"));
        assert_eq!(f.mime.as_deref(), Some("application/pdf"));
        assert!(f.modified.is_some());
        #[cfg(unix)]
        assert_eq!(f.unix.as_ref().unwrap().mode.len(), 9);

        let dir = details(&d.path().join("docs"), &[]).unwrap();
        assert_eq!(dir.kind, "folder");
        assert_eq!(dir.item_count, Some(2));
        assert!(details(&d.path().join("nope"), &[]).is_err());
    }

    #[test]
    fn folder_statistics() {
        let d = sample_tree();
        fs::create_dir(d.path().join("hollow")).unwrap();
        let s = folder_stats(d.path(), 2, None);
        assert_eq!((s.files, s.folders, s.total_bytes), (5, 4, 28110));
        assert_eq!(s.max_depth, 3);
        assert_eq!(s.empty_folders, 1);
        assert!(s.largest[0].path.ends_with("Beach.JPG"));
        assert_eq!(s.largest[0].value, 20000);
        assert_eq!(s.by_type[0].extension, "jpg");
        let pdf = s.by_type.iter().find(|t| t.extension == "pdf").unwrap();
        assert_eq!((pdf.count, pdf.bytes), (2, 8000));
        assert!(s.complete);
    }

    #[test]
    fn hashes_files() {
        let d = tempfile::tempdir().unwrap();
        let f = d.path().join("x");
        fs::write(&f, b"abc").unwrap();
        assert_eq!(
            sha256(&f, None).unwrap().unwrap(),
            "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad"
        );
    }

    #[test]
    fn multi_selection_aggregates_files_and_indexed_folders() {
        let d = sample_tree();
        fs::write(d.path().join("empty.txt"), b"").unwrap();
        let idx = std::sync::Arc::new(Index::scan(&[d.path().to_path_buf()], &ScanOptions { threads: 1, ..Default::default() }));
        let set = crate::indexset::IndexSet::default().with_part(idx);
        let pool = rayon::ThreadPoolBuilder::new().num_threads(2).build().unwrap();
        let paths = vec![
            d.path().join("notes.txt"),
            d.path().join("empty.txt"),
            d.path().join("docs"),
            d.path().join("photos"),
        ];
        let stats = multi_selection_stats(&paths, &set, &HashMap::new(), &HashMap::new(), false, false, &pool, None);
        assert_eq!(stats.total_items, 4);
        assert_eq!(stats.file_count, 2);
        assert_eq!(stats.folder_count, 2);
        assert_eq!(stats.zero_byte_count, 1);
        assert_eq!(stats.folders_measured, 2);
        assert_eq!(stats.folders_from_cache, 2);
        assert_eq!(stats.direct_file_bytes, 10);
        assert_eq!(stats.folder_bytes, 28100);
        assert_eq!(stats.total_bytes, 28110);
        assert_eq!(stats.min_size, Some(0));
        assert_eq!(stats.max_size, Some(10));
        assert_eq!(stats.median_size, Some(5));
        assert!(!stats.categories.is_empty());
        assert!(!stats.by_type.is_empty());
        assert!(stats.largest[0].path.ends_with("Beach.JPG"));
        assert_eq!(stats.common_parent.as_deref(), Some(d.path().to_string_lossy().as_ref()));
    }

    #[test]
    fn folder_stats_cache_bounds_and_invalidates_ancestors() {
        let d = sample_tree();
        let sub = d.path().join("docs");
        let stats_root = folder_stats(d.path(), 1, None);
        let stats_sub = folder_stats(&sub, 1, None);
        let mut cache = FolderStatsCache::with_capacity(2);
        cache.put(d.path(), stats_root.clone(), 100);
        cache.put(&sub, stats_sub.clone(), 100);
        assert!(cache.get(d.path(), 110, 60).is_some());
        assert!(cache.get(&sub, 110, 60).is_some());
        // Adding a 3rd evicts oldest (root).
        cache.put(&d.path().join("photos"), stats_sub.clone(), 100);
        assert!(cache.get(d.path(), 110, 60).is_none());
        // Re-insert root and invalidate a child dir: root (ancestor) and child must both drop.
        cache.put(d.path(), stats_root, 100);
        cache.invalidate_affecting(&d.path().join("photos/sub"));
        assert!(cache.get(d.path(), 110, 60).is_none());
        assert!(cache.get(&d.path().join("photos"), 110, 60).is_none());
    }

    #[test]
    fn disk_index_stats_match_live_walk_exact() {
        let d = sample_tree();
        fs::create_dir(d.path().join("hollow")).unwrap();
        let live = folder_stats(d.path(), 2, None);
        let idx = Index::scan(&[d.path().to_path_buf()], &ScanOptions { threads: 1, ..Default::default() });
        let idx_file = d.path().join("test.fastidx2");
        idx.save(&idx_file).unwrap();
        // Exclude `test.fastidx2` from live already measured before save!
        let disk = stats_from_disk_index(&idx_file, d.path()).unwrap();
        assert_eq!((disk.files, disk.folders, disk.total_bytes), (live.files, live.folders, live.total_bytes));
        assert_eq!((disk.max_depth, disk.empty_folders, disk.complete), (live.max_depth, live.empty_folders, live.complete));
        assert_eq!(disk.by_type.len(), live.by_type.len());
        assert_eq!(disk.largest[0].value, live.largest[0].value);

        // Cancelled disk index lookup must abort immediately with None, while progress beats fire when active.
        let cancelled = AtomicBool::new(true);
        assert!(stats_from_disk_index_with(&idx_file, d.path(), Some(&cancelled), None).is_none());
        let beats = AtomicU64::new(0);
        let active = stats_from_disk_index_with(&idx_file, d.path(), None, Some(&|| {
            beats.fetch_add(1, Ordering::Relaxed);
        }));
        assert!(active.is_some());
        assert!(beats.load(Ordering::Relaxed) >= 1);
    }

    #[test]
    fn live_stats_reuse_cached_child_subtrees_and_emit_children() {
        let d = sample_tree();
        fs::create_dir(d.path().join("hollow")).unwrap();
        let docs_path = d.path().join("docs");
        let cached_docs = folder_stats(&docs_path, 1, None);
        let seen_children = parking_lot::Mutex::new(Vec::<std::path::PathBuf>::new());
        let counters = FolderStatsCounters::default();
        let combined = folder_stats_live(
            d.path(),
            2,
            None,
            Some(&counters),
            Some(&|p| (p == docs_path).then(|| cached_docs.clone())),
            Some(&|p, _| seen_children.lock().push(p.to_path_buf())),
        );
        let baseline = folder_stats(d.path(), 2, None);
        assert_eq!((combined.files, combined.folders, combined.total_bytes), (baseline.files, baseline.folders, baseline.total_bytes));
        assert_eq!((combined.max_depth, combined.empty_folders), (baseline.max_depth, baseline.empty_folders));
        // Cached `docs` was reused instead of walked, while uncached children (`photos`, `hollow`) triggered callbacks.
        let walked = seen_children.lock();
        assert!(!walked.contains(&docs_path));
        assert!(walked.contains(&d.path().join("photos")));

        // Partial snapshots produced from live counters contain accumulated file/folder/type/largest stats
        // marked `complete == false` while a live folder measurement is still reading.
        let partial = counters.snapshot_partial();
        assert!(!partial.complete);
        assert_eq!((partial.files, partial.folders, partial.total_bytes), (baseline.files, baseline.folders, baseline.total_bytes));
        assert!(!partial.by_type.is_empty());
        assert!(!partial.largest.is_empty());
    }

    #[test]
    fn multi_selection_honors_cancellation_and_cached_folder_stats() {
        let d = sample_tree();
        let cached = folder_stats(&d.path().join("docs"), 1, None);
        let mut cached_map = HashMap::new();
        cached_map.insert(d.path().join("docs"), cached);
        let pool = rayon::ThreadPoolBuilder::new().num_threads(2).build().unwrap();
        let set = crate::indexset::IndexSet::default();

        let paths = vec![d.path().join("notes.txt"), d.path().join("docs")];
        let stats = multi_selection_stats(&paths, &set, &HashMap::new(), &cached_map, false, false, &pool, None);
        assert_eq!(stats.folders_from_cache, 1);
        assert_eq!(stats.folders_measured, 1);
        assert_eq!(stats.folder_bytes, 8100);

        let cancel = AtomicBool::new(true);
        let aborted = multi_selection_stats(&paths, &set, &HashMap::new(), &HashMap::new(), true, true, &pool, Some(&cancel));
        assert_eq!(aborted.total_items, 0);
    }

    #[test]
    fn child_sizes_from_disk_index_resolves_direct_subfolders_in_one_pass() {
        let d = sample_tree();
        fs::create_dir_all(d.path().join("hollow")).unwrap();
        let disk = d.path().join("idx.fastidx2");
        let idx = Index::scan(&[d.path().to_path_buf()], &ScanOptions { threads: 1, ..Default::default() });
        idx.save(&disk).unwrap();
        let sizes = child_sizes_from_disk_index(&disk, d.path(), None, None);
        assert_eq!(sizes.get("docs").copied(), Some((8100, 3)));
        assert_eq!(sizes.get("photos").copied(), Some((20000, 1)));
        assert_eq!(sizes.get("hollow").copied(), Some((0, 0)));
    }

    #[test]
    fn persistent_folder_stats_disk_cache_reloads_into_ram_and_updates_ancestors() {
        let d = sample_tree();
        let disk_dir = d.path().join("_stats_disk_cache");
        let docs = d.path().join("docs");
        let photos = d.path().join("photos");
        let stats_root = folder_stats(d.path(), 2, None);
        let stats_docs = folder_stats(&docs, 1, None);
        let stats_photos = folder_stats(&photos, 1, None);

        {
            let mut cache = FolderStatsCache::with_disk(2, Some(disk_dir.clone()), true, 64);
            cache.put_with_meta(d.path(), stats_root.clone(), 12345, 1_000);
            cache.put_with_meta(&docs, stats_docs.clone(), 12345, 1_000);
            cache.put_with_meta(&photos, stats_photos.clone(), 12345, 1_000);
            // Evicted root from RAM LRU (cap 2), so only disk holds root!
            assert!(cache.get(d.path(), 1_001, 3_600).is_none());
            let (dir, max_b, items) = cache.take_dirty_for_disk().unwrap();
            flush_stats_to_disk(&dir, max_b, &items).unwrap();
        }

        // Fresh process / empty RAM cache loads persisted stats back into RAM on demand!
        let mut reloaded = FolderStatsCache::with_disk(16, Some(disk_dir.clone()), true, 64);
        assert!(reloaded.is_empty());
        let root_hit = reloaded.get_or_load(d.path(), 1_100, 3_600).unwrap();
        assert_eq!(root_hit.total_bytes, stats_root.total_bytes);
        assert_eq!(root_hit.files, stats_root.files);
        assert!(reloaded.get(d.path(), 1_100, 3_600).is_some(), "disk hit must promote back into RAM");

        // Subdir in-app delta rolls up to cached ancestor without wiping siblings.
        let docs_hit = reloaded.get_or_load(&docs, 1_100, 3_600).unwrap();
        let photos_hit = reloaded.get_or_load(&photos, 1_100, 3_600).unwrap();
        let updated_anc = reloaded.update_ancestors_after_subdir_delta(
            &docs,
            docs_hit.total_bytes,
            docs_hit.total_bytes + 4096,
            docs_hit.files,
            docs_hit.files + 2,
            docs_hit.folders,
            docs_hit.folders + 1,
            1_200,
        );
        assert_eq!(updated_anc, 1);
        let root_after = reloaded.get(d.path(), 1_200, 3_600).unwrap();
        assert_eq!(root_after.total_bytes, stats_root.total_bytes + 4096);
        assert_eq!(root_after.files, stats_root.files + 2);
        assert_eq!(root_after.folders, stats_root.folders + 1);
        assert_eq!(reloaded.get(&photos, 1_200, 3_600).unwrap().total_bytes, photos_hit.total_bytes);

        let (under_cnt, under_bytes, _, _) = disk_stats_under(&disk_dir, d.path());
        assert_eq!(under_cnt, 3);
        assert!(under_bytes > 0);
        reloaded.remove_under(&docs);
        let (after_cnt, _, _, _) = disk_stats_under(&disk_dir, d.path());
        assert_eq!(after_cnt, 2);
        reloaded.clear();
        assert_eq!(disk_stats_under(&disk_dir, d.path()).0, 0);
    }

    #[test]
    fn two_phase_scanner_prioritizes_largest_folders_first_and_caches_phase1_immediately() {
        let d = tempfile::tempdir().unwrap();
        let sub_small = d.path().join("aaa_small");
        let sub_big = d.path().join("zzz_big");
        let sub_unk = d.path().join("mmm_unknown");
        fs::create_dir_all(&sub_small).unwrap();
        fs::create_dir_all(&sub_big).unwrap();
        fs::create_dir_all(&sub_unk).unwrap();
        fs::write(sub_small.join("s.txt"), vec![1u8; 64]).unwrap();
        fs::write(sub_big.join("b.bin"), vec![2u8; 16 * 1024]).unwrap();
        fs::write(sub_unk.join("u.log"), vec![3u8; 512]).unwrap();

        let p1_order = parking_lot::Mutex::new(Vec::<std::path::PathBuf>::new());
        let phase1_root = parking_lot::Mutex::new(None::<FastFolderSize>);
        let phase2_children = parking_lot::Mutex::new(Vec::<std::path::PathBuf>::new());

        let hints = |p: &Path| -> Option<ChildSizeHint> {
            if p == sub_small {
                Some((64, 1, 0, false))
            } else if p == sub_big {
                Some((2 * 1024 * 1024 * 1024, 1, 0, false))
            } else {
                None
            }
        };

        let res = scan_folder_two_phase(
            d.path(),
            1, // single-threaded here to observe exact deterministic scheduling order
            None,
            None,
            Some(&hints),
            Some(&|sub, b, f, _, _| {
                if sub.parent() == Some(d.path()) {
                    p1_order.lock().push(sub.to_path_buf());
                    assert!(f >= 1 && b > 0);
                }
            }),
            Some(&|fast| {
                *phase1_root.lock() = Some(*fast);
            }),
            None,
            Some(&|sub, _| {
                if sub.parent() == Some(d.path()) {
                    phase2_children.lock().push(sub.to_path_buf());
                }
            }),
        );

        let expected_total = 64 + 16 * 1024 + 512;
        assert!(res.fast.complete && res.stats.complete);
        assert_eq!(res.fast.bytes, expected_total);
        assert_eq!(res.stats.total_bytes, expected_total);
        assert_eq!(res.fast.files, 3);
        assert!(phase1_root.lock().is_some());
        assert_eq!(p1_order.lock()[0], sub_big, "largest folder must execute FIRST in Phase 1");
        assert_eq!(phase2_children.lock()[0], sub_big, "largest folder must execute FIRST in Phase 2");
        assert_eq!(p1_order.lock().last().unwrap(), &sub_unk, "unknown size runs after known tiers");
    }

    #[test]
    fn remote_folder_stats_and_multi_item_aggregation_compute_sizes_and_distribution() {
        use crate::remote::Entry;
        let tree = |rp: &str| -> crate::Result<Vec<Entry>> {
            match rp {
                "/root" => Ok(vec![
                    Entry { name: "photos".into(), is_dir: true, size: 0, modified: None },
                    Entry { name: "empty".into(), is_dir: true, size: 0, modified: None },
                    Entry { name: "readme.md".into(), is_dir: false, size: 400, modified: Some(1_700_000_010) },
                ]),
                "/root/photos" => Ok(vec![
                    Entry { name: "a.jpg".into(), is_dir: false, size: 1200, modified: Some(1_700_000_020) },
                    Entry { name: "b.jpg".into(), is_dir: false, size: 800, modified: Some(1_700_000_005) },
                ]),
                "/root/empty" => Ok(vec![]),
                _ => Ok(vec![]),
            }
        };

        let progress_seen = std::sync::atomic::AtomicUsize::new(0);
        let stats = folder_stats_remote_with(
            "sftp://host/root",
            "/root",
            tree,
            None,
            Some(&|_| {
                progress_seen.fetch_add(1, Ordering::Relaxed);
            }),
        )
        .unwrap();
        assert!(stats.complete);
        assert_eq!(stats.files, 3);
        assert_eq!(stats.folders, 2);
        assert_eq!(stats.empty_folders, 1);
        assert_eq!(stats.total_bytes, 2400);
        assert_eq!(stats.max_depth, 2);
        assert_eq!(stats.by_type[0].extension, "jpg");
        assert_eq!(stats.by_type[0].bytes, 2000);
        assert!(progress_seen.load(Ordering::Relaxed) >= 1);

        let multi = summarize_multi_items(vec![
            MultiItem::Dir {
                path: "mtp://Pixel/DCIM".into(),
                parent: Some("mtp://Pixel".into()),
                modified: None,
                created: None,
                hidden: false,
                readonly: false,
                symlink: false,
                attrs: vec![],
                stats: Some(stats),
                from_cache: false,
            },
            MultiItem::File {
                path: "mtp://Pixel/notes.txt".into(),
                parent: Some("mtp://Pixel".into()),
                ext: "txt".into(),
                size: 600,
                on_disk: 600,
                modified: Some(1_700_000_030_000),
                created: None,
                hidden: false,
                readonly: false,
                symlink: false,
                attrs: vec![],
            },
        ]);
        assert_eq!(multi.total_bytes, 3000);
        assert_eq!(multi.nested_files, 3);
        assert_eq!(multi.folders_measured, 1);
        assert_eq!(multi.unique_extensions, 3);
        assert!(!multi.categories.is_empty());

        let cancel = AtomicBool::new(true);
        let cancelled = folder_stats_remote_with("sftp://host/root", "/root", tree, Some(&cancel), None).unwrap();
        assert!(!cancelled.complete);
    }

    #[test]
    fn incremental_scan_seeds_progress_from_cached_children_and_applies_ancestor_delta() {
        let d = sample_tree();
        let docs = d.path().join("docs");
        let photos = d.path().join("photos");
        let docs_stats = folder_stats(&docs, 1, None);
        let photos_stats = folder_stats(&photos, 1, None);

        // 1) Phase 1 progress must include cached fresh siblings up front instead of reporting from 0.
        let p1_seen = parking_lot::Mutex::new(Vec::<u64>::new());
        let hint = |sub: &Path| -> Option<ChildSizeHint> {
            (sub == docs).then_some((docs_stats.total_bytes, docs_stats.files, docs_stats.folders, true))
        };
        let fast = folder_size_fast_prioritized(
            d.path(),
            1,
            None,
            Some(&hint),
            Some(&|bytes, _| p1_seen.lock().push(bytes)),
            None,
        );
        assert!(fast.complete);
        let observed = p1_seen.lock();
        assert!(!observed.is_empty(), "Phase 1 must emit progress once fresh cached children are accumulated");
        assert!(observed[0] >= docs_stats.total_bytes, "first progress {} must already include cached child {}", observed[0], docs_stats.total_bytes);
        assert!(observed.windows(2).all(|w| w[1] >= w[0]), "Phase 1 progress must remain non-decreasing");

        // 2) Phase 2 must record all cached children into counters BEFORE any uncached child finishes.
        let counters = FolderStatsCounters::default();
        let seen_during_uncached = parking_lot::Mutex::new(Vec::<u64>::new());
        let combined = folder_stats_live_prioritized(
            d.path(),
            1,
            None,
            Some(&counters),
            Some(&|p| (p == docs).then(|| docs_stats.clone())),
            None,
            Some(&|_sub, _| {
                seen_during_uncached.lock().push(counters.total_bytes.load(Ordering::Relaxed));
            }),
        );
        assert!(combined.complete);
        let during = seen_during_uncached.lock();
        assert_eq!(during.len(), 1);
        assert!(
            during[0] >= docs_stats.total_bytes + photos_stats.total_bytes,
            "counters during uncached child walk ({}) must already include cached docs ({})",
            during[0],
            docs_stats.total_bytes
        );

        // 3) Quiet mtime drift detection + incremental parent stats update without invalidating siblings.
        let mut cache = FolderStatsCache::with_capacity(16);
        let root_mtime = crate::sizecache::read_dir_mtime_ms(d.path()).unwrap_or(1000).max(1);
        let docs_mtime = crate::sizecache::read_dir_mtime_ms(&docs).unwrap_or(1000).max(1);
        let photos_mtime = crate::sizecache::read_dir_mtime_ms(&photos).unwrap_or(1000).max(1);
        cache.put_with_meta(d.path(), combined.clone(), root_mtime, 100);
        cache.put_with_meta(&docs, docs_stats.clone(), docs_mtime, 100);
        cache.put_with_meta(&photos, photos_stats.clone(), photos_mtime, 100);

        let dirty_none = cache.stale_cached_subdirs(
            &[(docs.clone(), docs_mtime), (photos.clone(), photos_mtime)],
            110,
            3600,
        );
        assert!(dirty_none.is_empty(), "unchanged child mtimes must trigger zero re-walks");

        let dirty_one = cache.stale_cached_subdirs(
            &[(docs.clone(), docs_mtime + 5_000), (photos.clone(), photos_mtime)],
            110,
            3600,
        );
        assert_eq!(dirty_one, vec![docs.clone()]);

        let mut updated_docs = docs_stats.clone();
        updated_docs.total_bytes += 4096;
        updated_docs.files += 1;
        let ancestors = cache.apply_incremental_subdir_update(&docs, None, &updated_docs, docs_mtime + 5_000, 120);
        assert_eq!(ancestors.len(), 1);
        assert_eq!(ancestors[0].0, d.path());
        assert_eq!(ancestors[0].1.total_bytes, combined.total_bytes + 4096);
        assert_eq!(cache.get(d.path(), 120, 3600).unwrap().total_bytes, combined.total_bytes + 4096);
        assert_eq!(cache.get(&photos, 120, 3600).unwrap().total_bytes, photos_stats.total_bytes);

        let mut live = std::collections::HashSet::new();
        live.insert(crate::foldercache::norm_key(&docs.to_string_lossy()));
        let dropped = cache.prune_missing_under(d.path(), &live);
        assert_eq!(dropped, 1);
        assert!(cache.get(&photos, 120, 3600).is_none());
        assert!(cache.get(&docs, 120, 3600).is_some());
        assert!(cache.get(d.path(), 120, 3600).is_some());
    }
}
