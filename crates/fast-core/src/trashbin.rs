//! The Recycle Bin (Windows) and the Trash (Linux, macOS) as a list the app can show, with
//! restore, delete-for-good and empty.
//!
//! Windows and Linux read it through the system's own trash (so every drive's bin is included and
//! items can be put back where they were). macOS has no way to list or restore from the Trash
//! programmatically, so its Trash folder is read directly and items cannot be put back from here.

use crate::error::{CoreError, Result};
use serde::Serialize;

#[derive(Serialize, Clone, Debug, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct BinItem {
    /// What the system calls the item; used to ask for it again.
    pub id: String,
    pub name: String,
    /// Where it was before it was deleted, when that is known.
    pub original_parent: Option<String>,
    /// Unix seconds.
    pub deleted: Option<i64>,
    pub size: Option<u64>,
    /// For a folder, how many things it holds, when that is known.
    pub entries: Option<u64>,
    pub is_dir: bool,
    /// Where the item really is on disk, when that is a place that can be opened.
    pub path: Option<String>,
}

#[derive(Serialize, Clone, Debug)]
#[serde(rename_all = "camelCase")]
pub struct Bin {
    pub items: Vec<BinItem>,
    /// Items can be put back where they came from.
    pub can_restore: bool,
    /// The name people know it by on this system.
    pub label: &'static str,
}

/// What a Windows `$I` file in a Recycle Bin says about the item it describes.
#[cfg(any(windows, test))]
#[derive(Debug, PartialEq)]
struct RecycleRecord {
    original: String,
    size: u64,
    /// Unix seconds.
    deleted: i64,
}

/// Reads a `$I` file: version 1 (Vista to 8) has a fixed 520-byte name, version 2 (10 and later) a length first.
#[cfg(any(windows, test))]
fn parse_recycle_record(b: &[u8]) -> Option<RecycleRecord> {
    let u64_at = |at: usize| b.get(at..at + 8).map(|s| u64::from_le_bytes(s.try_into().unwrap()));
    let version = u64_at(0)?;
    let size = u64_at(8)?;
    let filetime = u64_at(16)?;
    let name = match version {
        1 => b.get(24..24 + 520)?,
        2 => {
            let chars = u32::from_le_bytes(b.get(24..28)?.try_into().ok()?) as usize;
            let end = 28usize.checked_add(chars.checked_mul(2)?)?;
            b.get(28..end)?
        }
        _ => return None,
    };
    let units: Vec<u16> = name.as_chunks::<2>().0.iter().map(|&c| u16::from_le_bytes(c)).take_while(|u| *u != 0).collect();
    let original = String::from_utf16(&units).ok().filter(|s| !s.is_empty())?;
    // FILETIME counts 100 ns from 1601; Unix time from 1970 (11644473600 s later).
    let deleted = (filetime / 10_000_000) as i64 - 11_644_473_600;
    Some(RecycleRecord { original, size, deleted })
}

/// Which `$R` item holds the deleted thing: the one whose record names the same original path, nearest in time.
#[cfg(any(windows, test))]
fn match_record<'a, T>(records: &'a [(RecycleRecord, T)], parent: &str, name: &str, deleted: i64) -> Option<&'a T> {
    let want = format!("{}\\{}", parent.trim_end_matches(['\\', '/']), name).to_lowercase().replace('/', "\\");
    records
        .iter()
        .filter(|(r, _)| r.original.to_lowercase().replace('/', "\\") == want)
        .min_by_key(|(r, _)| (r.deleted - deleted).abs())
        .filter(|(r, _)| (r.deleted - deleted).abs() <= 5)
        .map(|(_, t)| t)
}

/// The account's security identifier from `whoami /user /fo csv /nh` output: `"PC\\me","S-1-5-21-…"`.
#[cfg(any(windows, test))]
fn sid_from_whoami(text: &str) -> Option<String> {
    text.split('"').map(str::trim).find(|p| p.starts_with("S-1-")).map(str::to_owned)
}

/// The newest first.
fn newest_first(items: &mut [BinItem]) {
    items.sort_by(|a, b| b.deleted.cmp(&a.deleted).then_with(|| a.name.to_lowercase().cmp(&b.name.to_lowercase())));
}

#[cfg(any(windows, all(unix, not(target_os = "macos"), not(target_os = "ios"), not(target_os = "android"))))]
mod imp {
    /// More than this many items are listed without sizes: asking the system for each one takes too long.
    const SIZE_LIMIT: usize = 3000;

    use super::*;
    use std::collections::HashSet;
    use trash::os_limited;
    use trash::TrashItemSize;

    pub const LABEL: &str = if cfg!(windows) { "Recycle Bin" } else { "Trash" };

    /// A freedesktop trash keeps `info/<n>.trashinfo` beside `files/<n>`; Windows hands over the item's own path.
    fn real_path(id: &std::ffi::OsStr) -> Option<std::path::PathBuf> {
        let id = std::path::Path::new(id);
        if cfg!(windows) {
            return id.exists().then(|| id.to_path_buf());
        }
        let stem = id.file_name()?.to_str()?.strip_suffix(".trashinfo")?;
        let file = id.parent()?.parent()?.join("files").join(stem);
        file.symlink_metadata().is_ok().then_some(file)
    }

    /// This account's security identifier: its items sit in the bin folder named after it.
    #[cfg(windows)]
    fn current_sid() -> Option<String> {
        static SID: std::sync::OnceLock<Option<String>> = std::sync::OnceLock::new();
        SID.get_or_init(|| {
            let mut cmd = std::process::Command::new("whoami");
            cmd.args(["/user", "/fo", "csv", "/nh"]);
            crate::proc::quiet(&mut cmd);
            sid_from_whoami(&String::from_utf8_lossy(&cmd.output().ok()?.stdout))
        })
        .clone()
    }

    /// The `$Recycle.Bin` folder of every local drive that is there (shares and drives that do not answer are left alone).
    #[cfg(windows)]
    fn bin_roots() -> Vec<std::path::PathBuf> {
        crate::drives::list_drives()
            .into_iter()
            .filter(|d| d.online && d.media != crate::drives::Media::Network)
            .filter_map(|d| {
                let m = d.mount.trim_end_matches(['\\', '/']).to_string();
                (m.len() == 2 && m.ends_with(':')).then(|| std::path::PathBuf::from(format!("{m}\\$Recycle.Bin")))
            })
            .collect()
    }

    /// Every `$I` record in this account's bins, with the `$R` item it describes.
    #[cfg(windows)]
    fn windows_records() -> Vec<(RecycleRecord, std::path::PathBuf)> {
        let sid = current_sid();
        let mut out = Vec::new();
        for bin in bin_roots() {
            let Ok(sids) = std::fs::read_dir(&bin) else { continue };
            for dir in sids.flatten() {
                // Only this account's own items are in the system's list; other accounts' folders are not readable anyway.
                if sid.as_deref().is_some_and(|s| !dir.file_name().to_string_lossy().eq_ignore_ascii_case(s)) {
                    continue;
                }
                let Ok(files) = std::fs::read_dir(dir.path()) else { continue };
                for f in files.flatten() {
                    let name = f.file_name().to_string_lossy().into_owned();
                    let Some(rest) = name.strip_prefix("$I") else { continue };
                    if rest.is_empty() {
                        continue;
                    }
                    let data = dir.path().join(format!("$R{rest}"));
                    // Ignore orphaned `$I` metadata whose `$R` payload has already been removed.
                    if data.symlink_metadata().is_err() {
                        continue;
                    }
                    if let Some(r) = std::fs::read(f.path()).ok().and_then(|b| parse_recycle_record(&b)) {
                        out.push((r, data));
                    }
                }
            }
        }
        out
    }

    /// True only when `path` is a direct `$R*` child inside this user's own `$Recycle.Bin\<SID>` folder.
    #[cfg(windows)]
    pub(super) fn is_safe_recycle_data_path(path: &std::path::Path, roots: &[std::path::PathBuf], sid: Option<&str>) -> bool {
        let Some(name) = path.file_name().and_then(|n| n.to_str()) else { return false };
        if name.len() <= 2 || !name.get(..2).is_some_and(|p| p.eq_ignore_ascii_case("$R")) {
            return false;
        }
        let Some(sid_dir) = path.parent() else { return false };
        let Some(sid_name) = sid_dir.file_name().and_then(|n| n.to_str()) else { return false };
        if !sid_name.get(..4).is_some_and(|p| p.eq_ignore_ascii_case("S-1-")) {
            return false;
        }
        if sid.is_some_and(|s| !sid_name.eq_ignore_ascii_case(s)) {
            return false;
        }
        let Some(bin_dir) = sid_dir.parent() else { return false };
        let bin_s = bin_dir.to_string_lossy().to_lowercase();
        roots.iter().any(|r| r.to_string_lossy().to_lowercase() == bin_s)
    }

    /// Clears read-only flags and removes a file or directory tree directly.
    #[cfg(any(windows, unix))]
    fn clear_readonly(path: &std::path::Path) {
        if let Ok(meta) = std::fs::symlink_metadata(path) {
            let mut perms = meta.permissions();
            #[cfg(windows)]
            #[allow(clippy::permissions_set_readonly_false)]
            if perms.readonly() {
                perms.set_readonly(false);
                let _ = std::fs::set_permissions(path, perms);
            }
            #[cfg(unix)]
            {
                use std::os::unix::fs::PermissionsExt;
                let mode = perms.mode();
                let extra = if meta.is_dir() { 0o700 } else { 0o200 };
                if mode & extra != extra {
                    perms.set_mode(mode | extra);
                    let _ = std::fs::set_permissions(path, perms);
                }
            }
        }
    }

    #[cfg(any(windows, unix))]
    pub(super) fn remove_entry_force(path: &std::path::Path) -> std::io::Result<()> {
        let meta = match std::fs::symlink_metadata(path) {
            Ok(m) => m,
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(()),
            Err(e) => return Err(e),
        };
        if meta.file_type().is_symlink() {
            clear_readonly(path);
            #[cfg(windows)]
            {
                if meta.is_dir() {
                    return std::fs::remove_dir(path);
                }
            }
            return std::fs::remove_file(path);
        }
        if meta.is_dir() {
            clear_readonly(path);
            if let Ok(rd) = std::fs::read_dir(path) {
                for entry in rd.flatten() {
                    let _ = remove_entry_force(&entry.path());
                }
            }
            match std::fs::remove_dir(path) {
                Ok(()) => Ok(()),
                Err(_) => {
                    clear_readonly(path);
                    std::fs::remove_dir_all(path)
                }
            }
        } else {
            clear_readonly(path);
            std::fs::remove_file(path)
        }
    }

    /// The list straight from the bin's own records: no question is put to the system for each item, so even a bin
    /// with thousands of items appears at once. None when it cannot be read this way.
    #[cfg(windows)]
    fn fast_list() -> Option<Vec<BinItem>> {
        let records = windows_records();
        if records.is_empty() {
            return os_limited::is_empty().ok()?.then(Vec::new);
        }
        Some(
            records
                .into_iter()
                .map(|(r, data)| {
                    let original = std::path::Path::new(&r.original);
                    let name = original.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_else(|| r.original.clone());
                    BinItem {
                        id: data.to_string_lossy().into_owned(),
                        name,
                        original_parent: original.parent().map(|p| p.to_string_lossy().into_owned()).filter(|p| !p.is_empty()),
                        deleted: Some(r.deleted),
                        size: Some(r.size),
                        entries: None,
                        is_dir: data.is_dir(),
                        path: data.symlink_metadata().is_ok().then(|| data.to_string_lossy().into_owned()),
                    }
                })
                .collect(),
        )
    }

    /// What the system itself lists, kept after the first time it is asked for: that is the slow question, so it is
    /// put once, in the background, while the person is still looking at the list, and acting on items is quick.
    /// `SHELL_GEN` prevents a stale background warm from overwriting a newer invalidation after purge/restore/empty.
    #[cfg(windows)]
    static SHELL: parking_lot::Mutex<Option<Vec<trash::TrashItem>>> = parking_lot::Mutex::new(None);
    #[cfg(windows)]
    static SHELL_GEN: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);

    #[cfg(windows)]
    fn warm_shell_items() {
        static WARMING: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);
        if WARMING.swap(true, std::sync::atomic::Ordering::AcqRel) {
            return; // already being asked
        }
        let gen = SHELL_GEN.load(std::sync::atomic::Ordering::Acquire);
        std::thread::spawn(move || {
            if let Ok(v) = os_limited::list() {
                if SHELL_GEN.load(std::sync::atomic::Ordering::Acquire) == gen {
                    *SHELL.lock() = Some(v);
                }
            }
            WARMING.store(false, std::sync::atomic::Ordering::Release);
        });
    }

    #[cfg(windows)]
    pub(super) fn clear_cache() {
        SHELL_GEN.fetch_add(1, std::sync::atomic::Ordering::AcqRel);
        *SHELL.lock() = None;
    }

    fn shell_items() -> Result<Vec<trash::TrashItem>> {
        #[cfg(windows)]
        {
            let gen = SHELL_GEN.load(std::sync::atomic::Ordering::Acquire);
            if let Some(v) = SHELL.lock().clone() {
                return Ok(v);
            }
            let v = os_limited::list().map_err(|e| CoreError::Invalid(format!("could not read the {}: {e}", LABEL)))?;
            if SHELL_GEN.load(std::sync::atomic::Ordering::Acquire) == gen {
                *SHELL.lock() = Some(v.clone());
            }
            Ok(v)
        }
        #[cfg(not(windows))]
        {
            os_limited::list().map_err(|e| CoreError::Invalid(format!("could not read the {}: {e}", LABEL)))
        }
    }

    /// What was listed is out of date once something is put back or deleted.
    fn forget_shell_items() {
        #[cfg(windows)]
        {
            SHELL_GEN.fetch_add(1, std::sync::atomic::Ordering::AcqRel);
            *SHELL.lock() = None;
        }
    }

    pub fn list() -> Result<Vec<BinItem>> {
        #[cfg(windows)]
        if let Some(mut out) = fast_list() {
            warm_shell_items();
            newest_first(&mut out);
            return Ok(out);
        }
        slow_list()
    }

    /// Asks the system about every item: right everywhere, but slow for a big bin on Windows.
    fn slow_list() -> Result<Vec<BinItem>> {
        #[cfg(windows)]
        let records = windows_records();
        let items = os_limited::list().map_err(|e| CoreError::Invalid(format!("could not read the {}: {e}", LABEL)))?;
        let sizes = items.len() <= SIZE_LIMIT;
        let mut out: Vec<BinItem> = items
            .iter()
            .map(|i| {
                let (size, entries, is_dir) = match sizes.then(|| os_limited::metadata(i).ok()).flatten().map(|m| m.size) {
                    Some(TrashItemSize::Bytes(b)) => (Some(b), None, false),
                    Some(TrashItemSize::Entries(n)) => (None, Some(n as u64), true),
                    None => (None, None, false),
                };
                let path = real_path(&i.id);
                // When the system's name for an item is not where it is kept, the bin's own records say where it is.
                #[cfg(windows)]
                let path = path.or_else(|| match_record(&records, &i.original_parent.to_string_lossy(), &i.name.to_string_lossy(), i.time_deleted).cloned());
                let is_dir = is_dir || path.as_ref().is_some_and(|p| p.is_dir());
                BinItem {
                    id: i.id.to_string_lossy().into_owned(),
                    name: i.name.to_string_lossy().into_owned(),
                    original_parent: Some(i.original_parent.to_string_lossy().into_owned()).filter(|p| !p.is_empty()),
                    deleted: Some(i.time_deleted),
                    size,
                    entries,
                    is_dir,
                    path: path.map(|p| p.to_string_lossy().into_owned()),
                }
            })
            .collect();
        newest_first(&mut out);
        Ok(out)
    }

    /// The system's own items for the ids asked about. Ids from the quick list are the `$R` paths: they are matched
    /// to the system's items by that path, or else by the original place and time of deletion.
    fn chosen(ids: &[String]) -> Result<Vec<trash::TrashItem>> {
        let found = pick(shell_items()?, ids);
        // What was kept may be older than the bin (another program put something in): look again before giving up.
        if found.len() < ids.len() {
            forget_shell_items();
            return Ok(pick(shell_items()?, ids));
        }
        Ok(found)
    }

    fn pick(all: Vec<trash::TrashItem>, ids: &[String]) -> Vec<trash::TrashItem> {
        // Windows paths do not care about capitals; the others' ids do.
        let norm = |s: &str| if cfg!(windows) { s.to_lowercase() } else { s.to_owned() };
        let want: HashSet<String> = ids.iter().map(|i| norm(i)).collect();
        #[cfg(windows)]
        let records = windows_records();
        let mut out = Vec::new();
        for i in all {
            let mine = want.contains(&norm(&i.id.to_string_lossy()));
            #[cfg(windows)]
            let mine = mine
                || match_record(&records, &i.original_parent.to_string_lossy(), &i.name.to_string_lossy(), i.time_deleted)
                    .is_some_and(|p| want.contains(&norm(&p.to_string_lossy())));
            if mine {
                out.push(i);
            }
        }
        out
    }

    pub fn restore(ids: &[String]) -> Result<usize> {
        let items = chosen(ids)?;
        let n = items.len();
        if n > 0 {
            let done = os_limited::restore_all(items).map_err(|e| CoreError::Invalid(format!("could not put the items back: {e}")));
            forget_shell_items();
            done?;
        }
        Ok(n)
    }

    pub fn purge(ids: &[String]) -> Result<usize> {
        let mut deleted = 0usize;
        let mut fallback: Vec<String> = Vec::new();
        let mut first_err: Option<CoreError> = None;

        #[cfg(windows)]
        {
            let roots = bin_roots();
            let sid = current_sid();
            for id in ids {
                let data = std::path::PathBuf::from(id);
                if !is_safe_recycle_data_path(&data, &roots, sid.as_deref()) {
                    fallback.push(id.clone());
                    continue;
                }
                let rest = data.file_name().and_then(|n| n.to_str()).and_then(|s| s.get(..2).is_some_and(|p| p.eq_ignore_ascii_case("$R")).then(|| &s[2..])).unwrap_or("");
                let info = data.parent().map(|p| p.join(format!("$I{rest}")));
                let had_data = data.symlink_metadata().is_ok();
                let had_info = info.as_ref().is_some_and(|p| p.symlink_metadata().is_ok());
                match remove_entry_force(&data) {
                    Ok(()) => {
                        if let Some(ref i) = info {
                            let _ = remove_entry_force(i);
                        }
                        if had_data || had_info {
                            deleted += 1;
                        }
                    }
                    Err(e) => {
                        if first_err.is_none() {
                            first_err = Some(CoreError::Invalid(format!("could not delete {}: {e}", data.display())));
                        }
                        fallback.push(id.clone());
                    }
                }
            }
        }

        #[cfg(not(windows))]
        {
            for id in ids {
                let info = std::path::PathBuf::from(id);
                let handled = (|| -> Option<std::io::Result<bool>> {
                    let name = info.file_name()?.to_str()?;
                    let stem = name.strip_suffix(".trashinfo")?;
                    if stem.is_empty() || stem.contains('/') || stem.contains('\\') || stem == "." || stem == ".." {
                        return None;
                    }
                    let info_dir = info.parent()?;
                    if info_dir.file_name()?.to_str()? != "info" {
                        return None;
                    }
                    let data = info_dir.parent()?.join("files").join(stem);
                    let had_data = data.symlink_metadata().is_ok();
                    let had_info = info.symlink_metadata().is_ok();
                    if let Err(e) = remove_entry_force(&data) {
                        return Some(Err(e));
                    }
                    if let Err(e) = remove_entry_force(&info) {
                        return Some(Err(e));
                    }
                    Some(Ok(had_data || had_info))
                })();
                match handled {
                    Some(Ok(true)) => deleted += 1,
                    Some(Ok(false)) => {}
                    Some(Err(e)) => {
                        if first_err.is_none() {
                            first_err = Some(CoreError::Invalid(format!("could not delete the item: {e}")));
                        }
                        fallback.push(id.clone());
                    }
                    None => fallback.push(id.clone()),
                }
            }
        }

        if !fallback.is_empty() {
            let items = chosen(&fallback)?;
            let n = items.len();
            if n > 0 {
                let done = os_limited::purge_all(items).map_err(|e| CoreError::Invalid(format!("could not delete the items: {e}")));
                forget_shell_items();
                done?;
                deleted += n;
            } else if deleted == 0 {
                if let Some(e) = first_err {
                    forget_shell_items();
                    return Err(e);
                }
            }
        }
        forget_shell_items();
        Ok(deleted)
    }

    pub fn empty() -> Result<usize> {
        // Windows empties every drive's bin in one call; then sweep any leftover `$R*`/`$I*` entries directly.
        #[cfg(windows)]
        {
            use windows_sys::Win32::UI::Shell::{SHEmptyRecycleBinW, SHERB_NOCONFIRMATION, SHERB_NOPROGRESSUI, SHERB_NOSOUND};
            let before = windows_records().len();
            // SAFETY: no window and no path are given; the flags only switch off questions and sounds.
            let hr = unsafe { SHEmptyRecycleBinW(std::ptr::null_mut(), std::ptr::null(), SHERB_NOCONFIRMATION | SHERB_NOPROGRESSUI | SHERB_NOSOUND) };
            // Sweep any remaining `$R*`/`$I*` entries directly in this user's own SID folders.
            let sid = current_sid();
            let mut sweep_err: Option<std::io::Error> = None;
            for bin in bin_roots() {
                let Ok(sids) = std::fs::read_dir(&bin) else { continue };
                for dir in sids.flatten() {
                    if sid.as_deref().is_some_and(|s| !dir.file_name().to_string_lossy().eq_ignore_ascii_case(s)) {
                        continue;
                    }
                    let Ok(files) = std::fs::read_dir(dir.path()) else { continue };
                    for f in files.flatten() {
                        let name = f.file_name().to_string_lossy().into_owned();
                        if name.starts_with("$R") || name.starts_with("$I") {
                            if let Err(e) = remove_entry_force(&f.path()) {
                                if sweep_err.is_none() {
                                    sweep_err = Some(e);
                                }
                            }
                        }
                    }
                }
            }
            forget_shell_items();
            let after = windows_records().len();
            // S_FALSE (1) is what SHEmptyRecycleBinW says when there was nothing to empty.
            if hr < 0 && after > 0 {
                return Err(CoreError::Invalid(format!("could not empty the {}: error {:#x}", LABEL, hr)));
            }
            if let Some(e) = sweep_err {
                if after > 0 {
                    return Err(CoreError::Invalid(format!("could not empty all items from the {}: {e}", LABEL)));
                }
            }
            Ok(before.saturating_sub(after))
        }
        #[cfg(not(windows))]
        {
            let items = os_limited::list().map_err(|e| CoreError::Invalid(format!("could not read the {}: {e}", LABEL)))?;
            let n = items.len();
            if n > 0 {
                let ids: Vec<String> = items.into_iter().map(|i| i.id.to_string_lossy().into_owned()).collect();
                return purge(&ids);
            }
            Ok(0)
        }
    }

    pub const CAN_RESTORE: bool = true;
}

#[cfg(not(any(windows, all(unix, not(target_os = "macos"), not(target_os = "ios"), not(target_os = "android")))))]
mod imp {
    use super::*;
    use std::path::PathBuf;

    pub const LABEL: &str = "Trash";
    pub const CAN_RESTORE: bool = false;

    fn folder() -> Option<PathBuf> {
        if cfg!(any(target_os = "ios", target_os = "android")) {
            return None;
        }
        crate::platform::home_dir().map(|h| h.join(".Trash"))
    }

    pub fn list() -> Result<Vec<BinItem>> {
        let Some(dir) = folder() else { return Ok(Vec::new()) };
        let mut out = Vec::new();
        let Ok(rd) = std::fs::read_dir(&dir) else { return Ok(out) };
        for e in rd.flatten() {
            let name = e.file_name().to_string_lossy().into_owned();
            if name == ".DS_Store" {
                continue;
            }
            let meta = e.metadata().ok();
            let is_dir = meta.as_ref().is_some_and(|m| m.is_dir());
            out.push(BinItem {
                id: e.path().to_string_lossy().into_owned(),
                name,
                original_parent: None,
                deleted: meta.as_ref().and_then(|m| m.modified().ok()).and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok()).map(|d| d.as_secs() as i64),
                size: meta.as_ref().filter(|m| !m.is_dir()).map(|m| m.len()),
                entries: None,
                is_dir,
                path: Some(e.path().to_string_lossy().into_owned()),
            });
        }
        newest_first(&mut out);
        Ok(out)
    }

    /// Only things inside the Trash folder may be removed through this.
    fn inside(id: &str) -> Option<PathBuf> {
        let dir = folder()?;
        let p = PathBuf::from(id);
        (p.parent() == Some(dir.as_path())).then_some(p)
    }

    pub fn restore(_ids: &[String]) -> Result<usize> {
        Err(CoreError::Invalid("Items cannot be put back from the Trash from here on this system. Drag them out of it, or use Put Back in Finder.".into()))
    }

    pub fn purge(ids: &[String]) -> Result<usize> {
        let mut n = 0;
        for id in ids {
            let Some(p) = inside(id) else { continue };
            let done = if p.is_dir() && !p.is_symlink() { std::fs::remove_dir_all(&p) } else { std::fs::remove_file(&p) };
            done.map_err(|e| CoreError::io(&p, e))?;
            n += 1;
        }
        Ok(n)
    }

    pub fn empty() -> Result<usize> {
        let ids: Vec<String> = list()?.into_iter().map(|i| i.id).collect();
        purge(&ids)
    }
}

/// Everything in the bin, newest first.
pub fn list() -> Result<Bin> {
    Ok(Bin { items: imp::list()?, can_restore: imp::CAN_RESTORE, label: imp::LABEL })
}

/// Put items back where they were deleted from; says how many were found.
pub fn restore(ids: &[String]) -> Result<usize> {
    imp::restore(ids)
}

/// Delete items for good; says how many were found.
pub fn purge(ids: &[String]) -> Result<usize> {
    imp::purge(ids)
}

/// Delete everything in the bin for good.
pub fn empty() -> Result<usize> {
    imp::empty()
}

/// Drop cached Recycle Bin listings during explicit memory compaction.
pub fn clear_cache() {
    #[cfg(windows)]
    imp::clear_cache();
}

#[cfg(test)]
#[path = "../../../tests/rust/fast-core/unit/trashbin.rs"]
mod tests;
