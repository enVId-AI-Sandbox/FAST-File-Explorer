//! Directory listing. This is the hottest path in the app, so it does the
//! minimum work per entry and fans metadata calls out across threads for
//! large folders.

use crate::{to_millis, CoreError, Result};
use rayon::prelude::*;
use serde::{Deserialize, Serialize};
use std::fs;
use std::path::Path;

#[derive(Serialize, Deserialize, Clone, Debug, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct FileEntry {
    pub name: String,
    pub is_dir: bool,
    pub is_symlink: bool,
    pub is_hidden: bool,
    pub size: u64,
    /// Milliseconds since the Unix epoch.
    pub modified: Option<i64>,
    pub created: Option<i64>,
}

/// How far a folder listing has come.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct ListProgress {
    /// Items looked at so far, including ones left out (hidden files).
    pub done: usize,
    /// Items in the folder, as far as the system has said (0 when it has not).
    pub total: usize,
    /// The listing started over (a stale device handle): batches handed over before are void.
    pub restart: bool,
}

/// Folders above this size have their metadata fetched in parallel.
const PARALLEL_THRESHOLD: usize = 512;

pub fn list_dir(path: &Path, show_hidden: bool) -> Result<Vec<FileEntry>> {
    #[cfg(windows)]
    {
        list_dir_win32(path, show_hidden)
    }
    #[cfg(not(windows))]
    {
        list_dir_stdlib(path, show_hidden)
    }
}

/// Fast direct entry count inside `path` with zero per-entry heap allocations on Windows.
pub fn count_dir(path: &Path) -> Result<u64> {
    #[cfg(windows)]
    {
        use windows_sys::Win32::Storage::FileSystem::FindNextFileW;
        let Some((handle, mut data)) = open_find_ex(path)? else {
            return Ok(0);
        };
        let _guard = FindCloseGuard(handle);
        let mut count = 0u64;
        loop {
            if !utf16_name_is_dot_or_dotdot(&data.cFileName) {
                count += 1;
            }
            if unsafe { FindNextFileW(handle, &mut data) } == 0 {
                break;
            }
        }
        Ok(count)
    }
    #[cfg(not(windows))]
    {
        let rd = fs::read_dir(path).map_err(|e| CoreError::io(path, e))?;
        Ok(rd.filter_map(|e| e.ok()).count() as u64)
    }
}

/// Low-allocation directory scan callback specifically for fast folder statistics computation.
/// On Windows uses `FindFirstFileExW(LARGE_FETCH)` directly, passing raw extension / mtime / size
/// without allocating `FileEntry` or filename Strings for non-record files.
/// Returns `Ok(any_child_seen)` so callers know whether `path` is empty without another syscall.
#[allow(clippy::type_complexity)]
pub(crate) fn scan_dir_stats(
    path: &Path,
    cancel: Option<&std::sync::atomic::AtomicBool>,
    on_dir: &mut dyn FnMut(String, bool),
    on_file: &mut dyn FnMut(&str, u64, Option<i64>, &mut dyn FnMut() -> String),
) -> Result<bool> {
    use std::sync::atomic::Ordering;
    if cancel.is_some_and(|c| c.load(Ordering::Relaxed)) {
        return Err(CoreError::Invalid("Cancelled.".into()));
    }
    #[cfg(windows)]
    {
        use windows_sys::Win32::Storage::FileSystem::{FindNextFileW, FILE_ATTRIBUTE_DIRECTORY};
        let Some((handle, mut data)) = open_find_ex(path)? else {
            return Ok(false);
        };
        let _guard = FindCloseGuard(handle);
        let mut any = false;
        let mut ext_stack = [0u8; 32];
        let mut ticks = 0u32;
        loop {
            ticks = ticks.wrapping_add(1);
            if ticks & 31 == 0 && cancel.is_some_and(|c| c.load(Ordering::Relaxed)) {
                return Err(CoreError::Invalid("Cancelled.".into()));
            }
            if !utf16_name_is_dot_or_dotdot(&data.cFileName) {
                any = true;
                let attrs = data.dwFileAttributes;
                let is_dir = attrs & FILE_ATTRIBUTE_DIRECTORY != 0;
                let end = data.cFileName.iter().position(|&c| c == 0).unwrap_or(data.cFileName.len());
                let slice = &data.cFileName[..end];
                if is_dir {
                    let is_symlink = is_symlink_reparse(attrs, data.dwReserved0);
                    on_dir(String::from_utf16_lossy(slice), is_symlink);
                } else {
                    let size = ((data.nFileSizeHigh as u64) << 32) | (data.nFileSizeLow as u64);
                    let mtime = filetime_to_unix_ms(data.ftLastWriteTime.dwLowDateTime, data.ftLastWriteTime.dwHighDateTime);
                    let dot = slice.iter().rposition(|&c| c == b'.' as u16);
                    let mut owned_ext: Option<String> = None;
                    let ext_str: &str = match dot {
                        Some(i) if i > 0 && i + 1 < slice.len() => {
                            let ext_u16 = &slice[i + 1..];
                            if ext_u16.len() <= ext_stack.len() && ext_u16.iter().all(|&c| c <= 0x7f) {
                                for (k, &c) in ext_u16.iter().enumerate() {
                                    ext_stack[k] = (c as u8).to_ascii_lowercase();
                                }
                                // Safe because all bytes are <= 0x7f ASCII.
                                unsafe { std::str::from_utf8_unchecked(&ext_stack[..ext_u16.len()]) }
                            } else {
                                owned_ext.insert(String::from_utf16_lossy(ext_u16).to_lowercase())
                            }
                        }
                        _ => "(none)",
                    };
                    let mut build_name = || String::from_utf16_lossy(slice);
                    on_file(ext_str, size, mtime, &mut build_name);
                }
            }
            if unsafe { FindNextFileW(handle, &mut data) } == 0 {
                break;
            }
        }
        Ok(any)
    }
    #[cfg(not(windows))]
    {
        let rd = fs::read_dir(path).map_err(|e| CoreError::io(path, e))?;
        let mut any = false;
        let mut ext_stack = [0u8; 32];
        let mut ticks = 0u32;
        for e in rd.filter_map(|e| e.ok()) {
            ticks = ticks.wrapping_add(1);
            if ticks & 31 == 0 && cancel.is_some_and(|c| c.load(Ordering::Relaxed)) {
                return Err(CoreError::Invalid("Cancelled.".into()));
            }
            let Ok(ft) = e.file_type() else { continue };
            any = true;
            if ft.is_dir() {
                on_dir(e.file_name().to_string_lossy().into_owned(), ft.is_symlink());
                continue;
            }
            let meta = e.metadata().ok();
            let (size, mtime) = match &meta {
                Some(m) => (m.len(), to_millis(m.modified())),
                None => (0, None),
            };
            let name_os = e.file_name();
            let name_lossy = name_os.to_string_lossy();
            let bytes = name_lossy.as_bytes();
            let mut owned_ext: Option<String> = None;
            let ext_str: &str = match bytes.iter().rposition(|&b| b == b'.') {
                Some(i) if i > 0 && i + 1 < bytes.len() => {
                    let ext_b = &bytes[i + 1..];
                    if ext_b.len() <= ext_stack.len() && ext_b.is_ascii() {
                        for (k, &b) in ext_b.iter().enumerate() {
                            ext_stack[k] = b.to_ascii_lowercase();
                        }
                        unsafe { std::str::from_utf8_unchecked(&ext_stack[..ext_b.len()]) }
                    } else {
                        owned_ext.insert(name_lossy[i + 1..].to_lowercase())
                    }
                }
                _ => "(none)",
            };
            let mut build_name = || name_lossy.to_string();
            on_file(ext_str, size, mtime, &mut build_name);
        }
        Ok(any)
    }
}

/// Ultra-fast directory scan for folder size totals: skips extension/mtime/filename parsing
/// completely, only allocating an `OsString` subdir name for non-symlink child directories (zero UTF-8 transcoding).
pub(crate) fn scan_dir_sizes_raw(
    path: &Path,
    cancel: Option<&std::sync::atomic::AtomicBool>,
    on_subdir: &mut dyn FnMut(std::ffi::OsString),
    on_file: &mut dyn FnMut(u64),
) -> Result<()> {
    use std::sync::atomic::Ordering;
    if cancel.is_some_and(|c| c.load(Ordering::Relaxed)) {
        return Err(CoreError::Invalid("Cancelled.".into()));
    }
    #[cfg(windows)]
    {
        use std::os::windows::ffi::OsStringExt;
        use windows_sys::Win32::Storage::FileSystem::{FindNextFileW, FILE_ATTRIBUTE_DIRECTORY};
        let Some((handle, mut data)) = open_find_ex(path)? else {
            return Ok(());
        };
        let _guard = FindCloseGuard(handle);
        let mut ticks = 0u32;
        loop {
            ticks = ticks.wrapping_add(1);
            if ticks & 63 == 0 && cancel.is_some_and(|c| c.load(Ordering::Relaxed)) {
                return Err(CoreError::Invalid("Cancelled.".into()));
            }
            if !utf16_name_is_dot_or_dotdot(&data.cFileName) {
                let attrs = data.dwFileAttributes;
                if attrs & FILE_ATTRIBUTE_DIRECTORY != 0 {
                    if !is_symlink_reparse(attrs, data.dwReserved0) {
                        let end = data
                            .cFileName
                            .iter()
                            .position(|&c| c == 0)
                            .unwrap_or(data.cFileName.len());
                        on_subdir(std::ffi::OsString::from_wide(&data.cFileName[..end]));
                    }
                } else {
                    let size = ((data.nFileSizeHigh as u64) << 32) | (data.nFileSizeLow as u64);
                    on_file(size);
                }
            }
            if unsafe { FindNextFileW(handle, &mut data) } == 0 {
                break;
            }
        }
        Ok(())
    }
    #[cfg(not(windows))]
    {
        let rd = fs::read_dir(path).map_err(|e| CoreError::io(path, e))?;
        let mut ticks = 0u32;
        for e in rd.filter_map(|e| e.ok()) {
            ticks = ticks.wrapping_add(1);
            if ticks & 63 == 0 && cancel.is_some_and(|c| c.load(Ordering::Relaxed)) {
                return Err(CoreError::Invalid("Cancelled.".into()));
            }
            let Ok(ft) = e.file_type() else { continue };
            if ft.is_symlink() {
                continue;
            }
            if ft.is_dir() {
                on_subdir(e.file_name());
            } else {
                on_file(e.metadata().map(|m| m.len()).unwrap_or(0));
            }
        }
        Ok(())
    }
}

/// String-based wrapper over [`scan_dir_sizes_raw`].
#[allow(dead_code)]
pub(crate) fn scan_dir_sizes(
    path: &Path,
    cancel: Option<&std::sync::atomic::AtomicBool>,
    on_subdir: &mut dyn FnMut(String),
    on_file: &mut dyn FnMut(u64),
) -> Result<()> {
    scan_dir_sizes_raw(
        path,
        cancel,
        &mut |os_name| on_subdir(os_name.to_string_lossy().into_owned()),
        on_file,
    )
}

#[doc(hidden)]
pub fn list_dir_stdlib(path: &Path, show_hidden: bool) -> Result<Vec<FileEntry>> {
    let rd = fs::read_dir(path).map_err(|e| CoreError::io(path, e))?;
    let raw: Vec<fs::DirEntry> = rd.filter_map(|e| e.ok()).collect();

    let entries = if raw.len() >= PARALLEL_THRESHOLD {
        raw.par_iter().filter_map(|e| convert_entry(e, show_hidden)).collect()
    } else {
        raw.iter().filter_map(|e| convert_entry(e, show_hidden)).collect()
    };
    Ok(entries)
}

#[cfg(windows)]
fn filetime_to_unix_ms(lo: u32, hi: u32) -> Option<i64> {
    let ticks = ((hi as u64) << 32) | (lo as u64);
    const WINDOWS_TO_UNIX_EPOCH_100NS: u64 = 116_444_736_000_000_000;
    if ticks <= WINDOWS_TO_UNIX_EPOCH_100NS {
        return None;
    }
    Some(((ticks - WINDOWS_TO_UNIX_EPOCH_100NS) / 10_000) as i64)
}

#[cfg(windows)]
fn utf16_name_is_dot_or_dotdot(buf: &[u16]) -> bool {
    const DOT: u16 = b'.' as u16;
    (buf[0] == DOT && buf[1] == 0) || (buf[0] == DOT && buf[1] == DOT && buf[2] == 0)
}

#[cfg(windows)]
/// Microsoft "Name Surrogate" reparse bit (`IO_REPARSE_TAG_SYMLINK`, `IO_REPARSE_TAG_MOUNT_POINT`).
/// Cloud/OneDrive (`0x9000_xxxx`, `0x8000_0021`), WOF, and dedup reparse points do NOT have this bit
/// and must be traversed like ordinary directories rather than skipped as symlinks.
fn is_symlink_reparse(attrs: u32, reparse_tag: u32) -> bool {
    const FILE_ATTRIBUTE_REPARSE_POINT_BIT: u32 = 0x0400;
    const REPARSE_TAG_NAME_SURROGATE: u32 = 0x2000_0000;
    if attrs & FILE_ATTRIBUTE_REPARSE_POINT_BIT == 0 {
        return false;
    }
    reparse_tag == 0 || (reparse_tag & REPARSE_TAG_NAME_SURROGATE) != 0
}

#[cfg(windows)]
fn entry_from_find_data(data: &windows_sys::Win32::Storage::FileSystem::WIN32_FIND_DATAW, show_hidden: bool) -> Option<FileEntry> {
    use windows_sys::Win32::Storage::FileSystem::{
        FILE_ATTRIBUTE_DIRECTORY, FILE_ATTRIBUTE_HIDDEN,
    };
    if utf16_name_is_dot_or_dotdot(&data.cFileName) {
        return None;
    }
    let attrs = data.dwFileAttributes;
    let is_hidden = attrs & FILE_ATTRIBUTE_HIDDEN != 0;
    if is_hidden && !show_hidden {
        return None;
    }
    let is_dir = attrs & FILE_ATTRIBUTE_DIRECTORY != 0;
    let is_symlink = is_symlink_reparse(attrs, data.dwReserved0);
    let end = data.cFileName.iter().position(|&c| c == 0).unwrap_or(data.cFileName.len());
    let name = String::from_utf16_lossy(&data.cFileName[..end]);
    let size = if is_dir {
        0
    } else {
        ((data.nFileSizeHigh as u64) << 32) | (data.nFileSizeLow as u64)
    };
    let modified = filetime_to_unix_ms(data.ftLastWriteTime.dwLowDateTime, data.ftLastWriteTime.dwHighDateTime);
    let created = filetime_to_unix_ms(data.ftCreationTime.dwLowDateTime, data.ftCreationTime.dwHighDateTime);
    Some(FileEntry { name, is_dir, is_symlink, is_hidden, size, modified, created })
}

#[cfg(windows)]
fn open_find_ex(path: &Path) -> Result<Option<(windows_sys::Win32::Foundation::HANDLE, windows_sys::Win32::Storage::FileSystem::WIN32_FIND_DATAW)>> {
    use std::os::windows::ffi::OsStrExt;
    use windows_sys::Win32::Foundation::INVALID_HANDLE_VALUE;
    use windows_sys::Win32::Storage::FileSystem::{
        FindExInfoBasic, FindExSearchNameMatch, FindFirstFileExW, FIND_FIRST_EX_LARGE_FETCH, WIN32_FIND_DATAW,
    };
    let mut wide: Vec<u16> = path.as_os_str().encode_wide().collect();
    if wide.last().copied() != Some(b'\\' as u16) && wide.last().copied() != Some(b'/' as u16) {
        wide.push(b'\\' as u16);
    }
    wide.push(b'*' as u16);
    wide.push(0);

    let mut data: WIN32_FIND_DATAW = unsafe { std::mem::zeroed() };
    let handle = unsafe {
        FindFirstFileExW(
            wide.as_ptr(),
            FindExInfoBasic,
            &mut data as *mut _ as *mut _,
            FindExSearchNameMatch,
            std::ptr::null_mut(),
            FIND_FIRST_EX_LARGE_FETCH,
        )
    };
    if handle == INVALID_HANDLE_VALUE {
        let err = std::io::Error::last_os_error();
        if matches!(err.raw_os_error(), Some(2) | Some(18)) && path.is_dir() {
            return Ok(None);
        }
        return Err(CoreError::io(path, err));
    }
    Ok(Some((handle, data)))
}

#[cfg(windows)]
struct FindCloseGuard(windows_sys::Win32::Foundation::HANDLE);

#[cfg(windows)]
impl Drop for FindCloseGuard {
    fn drop(&mut self) {
        unsafe {
            windows_sys::Win32::Storage::FileSystem::FindClose(self.0);
        }
    }
}

#[cfg(windows)]
fn list_dir_win32(path: &Path, show_hidden: bool) -> Result<Vec<FileEntry>> {
    use windows_sys::Win32::Storage::FileSystem::FindNextFileW;
    let Some((handle, mut data)) = open_find_ex(path)? else {
        return Ok(Vec::new());
    };
    let _guard = FindCloseGuard(handle);
    let mut out = Vec::with_capacity(256);
    loop {
        if let Some(entry) = entry_from_find_data(&data, show_hidden) {
            out.push(entry);
        }
        if unsafe { FindNextFileW(handle, &mut data) } == 0 {
            break;
        }
    }
    Ok(out)
}

/// As [`list_dir`], but hands over what is ready as it goes: `sink` gets each batch of new
/// entries and the progress so far. The first batch is small so something can be shown at
/// once; later ones grow so a big folder is not slowed by the handing over. Stops with an
/// error when `cancel` is set. The result is the whole listing, as `list_dir` gives it.
pub fn list_dir_streaming(
    path: &Path,
    show_hidden: bool,
    cancel: &std::sync::atomic::AtomicBool,
    sink: &mut dyn FnMut(&[FileEntry], ListProgress),
) -> Result<Vec<FileEntry>> {
    list_dir_streaming_with(path, show_hidden, cancel, 2048, PARALLEL_THRESHOLD, sink)
}

/// Configurable streaming directory listing: reads `read_dir` incrementally in
/// growing batches so the first chunk reaches the UI immediately without waiting
/// for the whole folder to enumerate, and checks `cancel` between entries.
pub fn list_dir_streaming_with(
    path: &Path,
    show_hidden: bool,
    cancel: &std::sync::atomic::AtomicBool,
    max_chunk: usize,
    parallel_threshold: usize,
    sink: &mut dyn FnMut(&[FileEntry], ListProgress),
) -> Result<Vec<FileEntry>> {
    #[cfg(windows)]
    {
        let _ = parallel_threshold;
        list_dir_streaming_win32(path, show_hidden, cancel, max_chunk, sink)
    }
    #[cfg(not(windows))]
    {
        use std::sync::atomic::Ordering;
        let mut rd = fs::read_dir(path).map_err(|e| CoreError::io(path, e))?;
        let mut all: Vec<FileEntry> = Vec::new();
        let max_chunk = max_chunk.max(64);
        let parallel_threshold = parallel_threshold.max(32);
        let (mut done, mut chunk_limit) = (0usize, 64usize.min(max_chunk));
        let mut raw_batch: Vec<fs::DirEntry> = Vec::with_capacity(chunk_limit);

        loop {
            if cancel.load(Ordering::Relaxed) {
                return Err(CoreError::Invalid("Cancelled.".into()));
            }
            raw_batch.clear();
            for res in rd.by_ref() {
                if cancel.load(Ordering::Relaxed) {
                    return Err(CoreError::Invalid("Cancelled.".into()));
                }
                if let Ok(de) = res {
                    raw_batch.push(de);
                    if raw_batch.len() >= chunk_limit {
                        break;
                    }
                }
            }
            if raw_batch.is_empty() {
                break;
            }
            let mut converted: Vec<FileEntry> = if raw_batch.len() >= parallel_threshold {
                raw_batch.par_iter().filter_map(|e| convert_entry(e, show_hidden)).collect()
            } else {
                raw_batch.iter().filter_map(|e| convert_entry(e, show_hidden)).collect()
            };
            done += raw_batch.len();
            let start = all.len();
            all.append(&mut converted);
            sink(&all[start..], ListProgress { done, total: 0, restart: false });
            if raw_batch.len() < chunk_limit {
                break;
            }
            chunk_limit = (chunk_limit * 4).min(max_chunk);
        }
        Ok(all)
    }
}

#[cfg(windows)]
fn list_dir_streaming_win32(
    path: &Path,
    show_hidden: bool,
    cancel: &std::sync::atomic::AtomicBool,
    max_chunk: usize,
    sink: &mut dyn FnMut(&[FileEntry], ListProgress),
) -> Result<Vec<FileEntry>> {
    use std::sync::atomic::Ordering;
    use windows_sys::Win32::Storage::FileSystem::FindNextFileW;
    if cancel.load(Ordering::Relaxed) {
        return Err(CoreError::Invalid("Cancelled.".into()));
    }
    let Some((handle, mut data)) = open_find_ex(path)? else {
        return Ok(Vec::new());
    };
    let _guard = FindCloseGuard(handle);
    let max_chunk = max_chunk.max(64);
    let mut chunk_limit = 64usize.min(max_chunk);
    let mut chunk = Vec::with_capacity(chunk_limit);
    let mut all = Vec::with_capacity(64);
    let mut done = 0usize;
    let mut more = true;

    while more {
        chunk.clear();
        while chunk.len() < chunk_limit {
            if cancel.load(Ordering::Relaxed) {
                return Err(CoreError::Invalid("Cancelled.".into()));
            }
            let is_dot = utf16_name_is_dot_or_dotdot(&data.cFileName);
            if !is_dot {
                done += 1;
                if let Some(entry) = entry_from_find_data(&data, show_hidden) {
                    chunk.push(entry);
                }
            }
            if unsafe { FindNextFileW(handle, &mut data) } == 0 {
                more = false;
                break;
            }
        }
        if !chunk.is_empty() {
            let start = all.len();
            all.append(&mut chunk);
            sink(&all[start..], ListProgress { done, total: 0, restart: false });
        }
        chunk_limit = (chunk_limit * 4).min(max_chunk);
    }
    Ok(all)
}

fn convert_entry(e: &fs::DirEntry, show_hidden: bool) -> Option<FileEntry> {
    let name = e.file_name().to_string_lossy().into_owned();
    let ft = e.file_type().ok()?;
    let is_symlink = ft.is_symlink();
    // Never follow symlinks across mounts/offline shares during directory listing:
    // `DirEntry::metadata()` inspects the entry itself without blocking on remote targets.
    let meta = e.metadata().ok();
    let is_hidden = is_hidden(&name, meta.as_ref());
    if is_hidden && !show_hidden {
        return None;
    }
    let (is_dir, size, modified, created) = match &meta {
        Some(m) => (m.is_dir(), if m.is_dir() { 0 } else { m.len() }, to_millis(m.modified()), to_millis(m.created())),
        None => (ft.is_dir(), 0, None, None),
    };
    Some(FileEntry { name, is_dir, is_symlink, is_hidden, size, modified, created })
}

#[cfg(windows)]
pub(crate) fn is_hidden(name: &str, meta: Option<&fs::Metadata>) -> bool {
    use std::os::windows::fs::MetadataExt;
    const FILE_ATTRIBUTE_HIDDEN: u32 = 0x2;
    let _ = name;
    meta.map(|m| m.file_attributes() & FILE_ATTRIBUTE_HIDDEN != 0).unwrap_or(false)
}

#[cfg(not(windows))]
pub(crate) fn is_hidden(name: &str, _meta: Option<&fs::Metadata>) -> bool {
    name.starts_with('.')
}

/// Cheap order-independent fingerprint of a listing using inline zero-allocation hashing,
/// scaling cleanly across 100k-1M+ entries.
pub fn fingerprint(entries: &[FileEntry]) -> u64 {
    let mut total: u64 = entries.len() as u64;
    for e in entries {
        let mut h: u64 = 0xcbf29ce484222325 ^ e.size ^ (e.modified.unwrap_or(0) as u64);
        for &b in e.name.as_bytes() {
            h ^= b as u64;
            h = h.wrapping_mul(0x100000001b3);
        }
        h ^= h >> 33;
        h = h.wrapping_mul(0xff51afd7ed558ccd);
        h ^= h >> 33;
        total = total.wrapping_add(h);
    }
    total
}

pub fn create_dir(path: &Path) -> Result<()> {
    fs::create_dir(path).map_err(|e| CoreError::io(path, e))
}

pub fn create_file(path: &Path) -> Result<()> {
    fs::OpenOptions::new()
        .write(true)
        .create_new(true)
        .open(path)
        .map(|_| ())
        .map_err(|e| CoreError::io(path, e))
}

pub fn rename(path: &Path, new_name: &str) -> Result<std::path::PathBuf> {
    if new_name.is_empty() || new_name.contains(['/', '\\']) {
        return Err(CoreError::Invalid(format!("invalid name: {new_name:?}")));
    }
    let target = path
        .parent()
        .ok_or_else(|| CoreError::Invalid("cannot rename a root".into()))?
        .join(new_name);
    if target.exists() {
        return Err(CoreError::Invalid(format!("{new_name} already exists")));
    }
    fs::rename(path, &target).map_err(|e| CoreError::io(path, e))?;
    Ok(target)
}

/// Whether a failed rename is worth trying again as a copy: the server refused to rename a file that can
/// be read perfectly well (a pooled share that keeps the file on another disk than its folder, a file moved
/// behind the share's back), as opposed to a name clash or missing permission, which a copy would not fix.
pub fn rename_could_copy(path: &Path, error: &CoreError) -> bool {
    let refused = match error {
        CoreError::NotFound(_) => true,
        // "Not the same device": ERROR_NOT_SAME_DEVICE (17) on Windows, EXDEV (18) elsewhere.
        CoreError::Io { source, .. } => source.raw_os_error() == Some(if cfg!(windows) { 17 } else { 18 }),
        _ => false,
    };
    refused && fs::metadata(path).map(|m| m.is_file()).unwrap_or(false) && fs::File::open(path).is_ok()
}

/// Rename a file by writing a copy under the new name next to it and then removing the original. It is
/// what moving the file out, renaming it and putting it back does, in one step. Not atomic: if it stops
/// part-way, the half-written copy is removed and the original is left alone. `progress` gets bytes done
/// and the total; returns `Ok(false)` if cancelled.
pub fn rename_by_copy(path: &Path, new_name: &str, cancel: &std::sync::atomic::AtomicBool, progress: &mut dyn FnMut(u64, u64)) -> Result<Option<std::path::PathBuf>> {
    use std::io::{Read, Write};
    use std::sync::atomic::Ordering;
    if new_name.is_empty() || new_name.contains(['/', '\\']) {
        return Err(CoreError::Invalid(format!("invalid name: {new_name:?}")));
    }
    let target = path.parent().ok_or_else(|| CoreError::Invalid("cannot rename a root".into()))?.join(new_name);
    if target.exists() {
        return Err(CoreError::Invalid(format!("{new_name} already exists")));
    }
    let meta = fs::metadata(path).map_err(|e| CoreError::io(path, e))?;
    let mut input = fs::File::open(path).map_err(|e| CoreError::io(path, e))?;
    let mut output = fs::OpenOptions::new().write(true).create_new(true).open(&target).map_err(|e| CoreError::io(&target, e))?;
    let fail = |e: std::io::Error| {
        let _ = fs::remove_file(&target);
        CoreError::io(&target, e)
    };
    let mut buf = vec![0u8; 4 << 20];
    let mut done = 0u64;
    loop {
        if cancel.load(Ordering::Relaxed) {
            drop(output);
            let _ = fs::remove_file(&target);
            return Ok(None);
        }
        let n = input.read(&mut buf).map_err(fail)?;
        if n == 0 {
            break;
        }
        output.write_all(&buf[..n]).map_err(fail)?;
        done += n as u64;
        progress(done, meta.len().max(done));
    }
    output.flush().map_err(fail)?;
    if let Ok(t) = meta.modified() {
        let _ = output.set_modified(t);
    }
    drop(output);
    if done != meta.len() {
        let _ = fs::remove_file(&target);
        return Err(CoreError::Invalid(format!("the copy came out {done} bytes instead of {}; the original was kept", meta.len())));
    }
    drop(input);
    fs::remove_file(path).map_err(|e| CoreError::Invalid(format!("copied as {new_name} but the original could not be removed: {e}")))?;
    Ok(Some(target))
}

/// Permanently delete a file or a whole directory tree.
pub fn delete_permanently(path: &Path) -> Result<()> {
    let meta = fs::symlink_metadata(path).map_err(|e| CoreError::io(path, e))?;
    let r = if meta.is_dir() { fs::remove_dir_all(path) } else { fs::remove_file(path) };
    r.map_err(|e| CoreError::io(path, e))
}

#[cfg(test)]
mod streaming_tests {
    use super::*;
    use std::sync::atomic::AtomicBool;

    #[test]
    fn streaming_hands_over_everything_in_growing_batches() {
        let d = tempfile::tempdir().unwrap();
        for i in 0..500 {
            fs::write(d.path().join(format!("f{i:03}.txt")), b"x").unwrap();
        }
        fs::write(d.path().join(".hidden"), b"x").unwrap();
        // A leading dot hides a file everywhere except Windows, which hides by file attribute.
        let shown = if cfg!(windows) { 501 } else { 500 };
        let cancel = AtomicBool::new(false);
        let (mut batches, mut names) = (Vec::new(), Vec::new());
        let whole = list_dir_streaming(d.path(), false, &cancel, &mut |b, p| {
            batches.push(b.len());
            names.extend(b.iter().map(|e| e.name.clone()));
            assert_eq!(p.total, 0);
            assert!(p.done >= b.len());
        })
        .unwrap();
        assert_eq!(whole.len(), shown);
        assert_eq!(names.len(), shown);
        assert!(batches.len() > 1 && batches[0] <= 64, "{batches:?}");
        let mut plain: Vec<String> = list_dir(d.path(), false).unwrap().into_iter().map(|e| e.name).collect();
        names.sort();
        plain.sort();
        assert_eq!(names, plain);
        cancel.store(true, std::sync::atomic::Ordering::Relaxed);
        assert!(list_dir_streaming(d.path(), false, &cancel, &mut |_, _| {}).is_err());
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn lists_and_filters_hidden() {
        let d = tempfile::tempdir().unwrap();
        fs::write(d.path().join("a.txt"), b"hello").unwrap();
        fs::create_dir(d.path().join("sub")).unwrap();
        fs::write(d.path().join(".secret"), b"x").unwrap();
        let all = list_dir(d.path(), true).unwrap();
        assert_eq!(all.len(), 3);
        let a = all.iter().find(|e| e.name == "a.txt").unwrap();
        assert_eq!(a.size, 5);
        assert!(!a.is_dir);
        assert!(all.iter().find(|e| e.name == "sub").unwrap().is_dir);
        #[cfg(not(windows))]
        assert_eq!(list_dir(d.path(), false).unwrap().len(), 2);
    }

    #[test]
    fn renaming_by_copy_keeps_the_bytes_and_removes_the_original() {
        let d = tempfile::tempdir().unwrap();
        let a = d.path().join("a.bin");
        let data: Vec<u8> = (0..(9 << 20)).map(|i| (i % 251) as u8).collect();
        fs::write(&a, &data).unwrap();
        let mut last = 0;
        let got = rename_by_copy(&a, "b.bin", &std::sync::atomic::AtomicBool::new(false), &mut |done, total| {
            assert!(done >= last && done <= total);
            last = done;
        })
        .unwrap()
        .unwrap();
        assert_eq!(fs::read(&got).unwrap(), data);
        assert!(!a.exists());
        assert_eq!(last, data.len() as u64);
        assert!(rename_by_copy(&got, "x/y", &std::sync::atomic::AtomicBool::new(false), &mut |_, _| {}).is_err());
    }

    #[test]
    fn renaming_by_copy_can_be_cancelled_and_leaves_the_original() {
        let d = tempfile::tempdir().unwrap();
        let a = d.path().join("a.bin");
        fs::write(&a, vec![1u8; 1 << 20]).unwrap();
        let r = rename_by_copy(&a, "b.bin", &std::sync::atomic::AtomicBool::new(true), &mut |_, _| {}).unwrap();
        assert!(r.is_none());
        assert!(a.exists() && !d.path().join("b.bin").exists());
    }

    #[test]
    fn only_a_refused_rename_of_a_readable_file_is_worth_copying() {
        let d = tempfile::tempdir().unwrap();
        let a = d.path().join("a.txt");
        fs::write(&a, b"x").unwrap();
        assert!(rename_could_copy(&a, &CoreError::NotFound(a.clone())));
        assert!(!rename_could_copy(&a, &CoreError::PermissionDenied(a.clone())));
        assert!(!rename_could_copy(&d.path().join("gone.txt"), &CoreError::NotFound(d.path().join("gone.txt"))));
        assert!(!rename_could_copy(d.path(), &CoreError::NotFound(d.path().to_path_buf())), "folders are not copied");
    }

    #[test]
    fn rename_rejects_separators_and_collisions() {
        let d = tempfile::tempdir().unwrap();
        let a = d.path().join("a");
        fs::write(&a, b"").unwrap();
        fs::write(d.path().join("b"), b"").unwrap();
        assert!(rename(&a, "x/y").is_err());
        assert!(rename(&a, "b").is_err());
        assert!(rename(&a, "c").unwrap().ends_with("c"));
    }

    #[test]
    fn fingerprint_is_order_independent() {
        let e = |n: &str| FileEntry {
            name: n.into(), is_dir: false, is_symlink: false, is_hidden: false,
            size: 1, modified: Some(1), created: None,
        };
        assert_eq!(fingerprint(&[e("a"), e("b")]), fingerprint(&[e("b"), e("a")]));
        assert_ne!(fingerprint(&[e("a")]), fingerprint(&[e("b")]));
    }

    #[test]
    fn streaming_cancels_after_first_batch() {
        let d = tempfile::tempdir().unwrap();
        for i in 0..150 {
            fs::write(d.path().join(format!("f{i:03}.txt")), b"x").unwrap();
        }
        let cancel = std::sync::atomic::AtomicBool::new(false);
        let mut seen_batches = 0usize;
        let res = list_dir_streaming(d.path(), true, &cancel, &mut |batch, _| {
            seen_batches += 1;
            assert!(!batch.is_empty());
            cancel.store(true, std::sync::atomic::Ordering::Relaxed);
        });
        assert!(res.is_err());
        assert_eq!(seen_batches, 1);
    }

    #[cfg(windows)]
    #[test]
    fn reparse_classification_skips_only_name_surrogate_links() {
        const REPARSE: u32 = 0x0400;
        const SYMLINK_TAG: u32 = 0xA000_000C;
        const MOUNT_TAG: u32 = 0xA000_0003;
        const CLOUD_TAG: u32 = 0x9000_001A;
        const ONEDRIVE_TAG: u32 = 0x8000_0021;
        assert!(!is_symlink_reparse(0x10, 0));
        assert!(is_symlink_reparse(REPARSE, SYMLINK_TAG));
        assert!(is_symlink_reparse(REPARSE, MOUNT_TAG));
        assert!(!is_symlink_reparse(REPARSE, CLOUD_TAG));
        assert!(!is_symlink_reparse(REPARSE, ONEDRIVE_TAG));
    }

    #[cfg(unix)]
    #[test]
    fn broken_symlink_lists_without_error() {
        let d = tempfile::tempdir().unwrap();
        std::os::unix::fs::symlink(d.path().join("missing-target"), d.path().join("dangling")).unwrap();
        let list = list_dir(d.path(), true).unwrap();
        let sym = list.iter().find(|e| e.name == "dangling").unwrap();
        assert!(sym.is_symlink);
    }

    #[test]
    fn unicode_empty_missing_and_count_dir_parity_within_latency_budget() {
        let d = tempfile::tempdir().unwrap();
        let empty = d.path().join("empty");
        fs::create_dir(&empty).unwrap();
        assert!(crate::test_strict::strict_ok("entry.empty", list_dir(&empty, true)).is_empty());
        assert_eq!(crate::test_strict::strict_ok("entry.empty_count", count_dir(&empty)), 0);

        let missing = d.path().join("does-not-exist");
        let err = crate::test_strict::strict_err("entry.missing", list_dir(&missing, true));
        assert!(matches!(err, CoreError::NotFound(_)), "expected NotFound, got {err:?}");

        // Unicode / emoji / RTL names must survive roundtrip without truncation or panic.
        let uni = d.path().join("unicode");
        fs::create_dir(&uni).unwrap();
        let names = ["日本語_テスト.txt", "résumé_é\u{0301}.md", "🚀_rocket.bin"];
        for n in &names {
            fs::write(uni.join(n), b"data").unwrap();
        }
        let listed = crate::test_strict::strict_ok("entry.unicode", list_dir(&uni, true));
        assert_eq!(listed.len(), names.len());
        assert_eq!(count_dir(&uni).unwrap(), names.len() as u64);

        // Parallel threshold (>512 files) listing speed + count_dir parity.
        let perf = d.path().join("fast-2k");
        fs::create_dir(&perf).unwrap();
        for i in 0..1_200 {
            fs::write(perf.join(format!("item_{i:04}.dat")), b"12").unwrap();
        }
        let counted = crate::test_strict::strict_budget_ms("entry.count_1200", 250, || {
            crate::test_strict::strict_ok("entry.count_1200_res", count_dir(&perf))
        });
        assert_eq!(counted, 1_200);
        let listed_perf = crate::test_strict::strict_budget_ms("entry.list_1200", 500, || {
            crate::test_strict::strict_ok("entry.list_1200_res", list_dir(&perf, true))
        });
        assert_eq!(listed_perf.len(), 1_200);

        fs::create_dir(perf.join("nested_日本語")).unwrap();
        let mut raw_bytes = 0u64;
        let mut raw_files = 0u64;
        let mut raw_subdirs = Vec::new();
        crate::test_strict::strict_budget_ms("entry.scan_dir_sizes_raw_1200", 200, || {
            scan_dir_sizes_raw(
                &perf,
                None,
                &mut |name| raw_subdirs.push(name),
                &mut |sz| {
                    raw_files += 1;
                    raw_bytes += sz;
                },
            )
            .unwrap();
        });
        assert_eq!(raw_files, 1_200);
        assert_eq!(raw_bytes, 2_400);
        assert_eq!(raw_subdirs.len(), 1);
    }
}
