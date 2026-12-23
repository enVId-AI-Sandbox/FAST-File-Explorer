//! Zip files: make one from files and folders, and unpack zip, tar and
//! tar.gz archives. Nothing here shells out, so it behaves the same on every
//! system and does not need 7-Zip or `tar` to be installed.
//!
//! Unpacking never writes outside the folder it was given: names that climb
//! out (`../x`, absolute paths, drive letters) are refused.

use crate::error::{CoreError, Result};
use std::fs::{self, File};
use std::io::{BufReader, BufWriter, Read, Write};
use std::path::{Component, Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Format {
    Zip,
    Tar,
    TarGz,
}

/// Which archive format a file name says it is.
pub fn format_of(path: &Path) -> Option<Format> {
    let name = path.file_name()?.to_string_lossy().to_lowercase();
    if name.ends_with(".zip") {
        Some(Format::Zip)
    } else if name.ends_with(".tar.gz") || name.ends_with(".tgz") {
        Some(Format::TarGz)
    } else if name.ends_with(".tar") {
        Some(Format::Tar)
    } else {
        None
    }
}

/// The name without its archive extension: `photos.tar.gz` -> `photos`.
pub fn stem_of(path: &Path) -> String {
    let name = path.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
    let lower = name.to_lowercase();
    for ext in [".tar.gz", ".tar.bz2", ".tar.xz", ".tar.zst", ".tgz", ".tbz2", ".tbz", ".txz", ".tar", ".zip", ".7z", ".rar", ".gz", ".bz2", ".xz", ".cab", ".iso", ".wim"] {
        if lower.ends_with(ext) && name.len() > ext.len() {
            return name[..name.len() - ext.len()].to_string();
        }
    }
    name
}

pub(crate) fn cancelled() -> CoreError {
    CoreError::Invalid("Cancelled.".into())
}

fn unique(path: PathBuf) -> PathBuf {
    crate::transfer::engine::unique_name(&path)
}

/// Where `compress` puts the archive for these sources: `name.zip` for one
/// item, `Archive.zip` for several, next to the first one and never over an
/// existing file.
pub fn default_zip_path(sources: &[PathBuf]) -> Option<PathBuf> {
    let first = sources.first()?;
    let dir = first.parent()?;
    let name = if sources.len() == 1 {
        let n = first.file_name()?.to_string_lossy().into_owned();
        // report.txt -> report.zip, but a folder named v1.2 -> v1.2.zip
        match (first.is_dir(), first.file_stem()) {
            (false, Some(stem)) => stem.to_string_lossy().into_owned(),
            _ => n,
        }
    } else {
        "Archive".to_string()
    };
    Some(unique(dir.join(format!("{name}.zip"))))
}

/// A zip stores the wall-clock time of the machine that made it, not UTC, so
/// the time is converted to local time first.
fn zip_time(t: std::time::SystemTime) -> Option<zip::DateTime> {
    use chrono::{Datelike, Local, Timelike};
    let local: chrono::DateTime<Local> = t.into();
    zip::DateTime::from_date_and_time(
        u16::try_from(local.year()).ok()?,
        local.month() as u8,
        local.day() as u8,
        local.hour() as u8,
        local.minute() as u8,
        local.second() as u8,
    )
    .ok()
}

/// Progress: how many of how many, and what is being worked on. For tar
/// archives the units are bytes of the archive read so far.
pub type Report<'a> = &'a mut dyn FnMut(u64, u64, &str);

pub(crate) fn count_files(path: &Path) -> u64 {
    match fs::symlink_metadata(path) {
        Ok(m) if m.is_dir() => fs::read_dir(path).map(|rd| rd.filter_map(|e| e.ok()).map(|e| count_files(&e.path())).sum()).unwrap_or(0),
        Ok(m) if m.is_file() => 1,
        _ => 0,
    }
}

#[allow(clippy::too_many_arguments)]
pub(crate) fn add_tree(
    zip: &mut zip::ZipWriter<BufWriter<File>>,
    path: &Path,
    name_in_zip: &str,
    cancel: &AtomicBool,
    skipped: &mut u32,
    files: &mut u64,
    total: u64,
    report: Report,
) -> Result<()> {
    if cancel.load(Ordering::Relaxed) {
        return Err(cancelled());
    }
    let meta = fs::symlink_metadata(path).map_err(|e| CoreError::io(path, e))?;
    let mut options = zip::write::SimpleFileOptions::default().compression_method(zip::CompressionMethod::Deflated).large_file(meta.len() >= 0xFFFF_FFFF);
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        options = options.unix_permissions(meta.permissions().mode() & 0o7777);
    }
    if let Some(z) = meta.modified().ok().and_then(zip_time) {
        options = options.last_modified_time(z);
    }
    if meta.file_type().is_symlink() {
        // Links are left out rather than followed: following one could pull a
        // whole other part of the disk (or loop forever) into the archive.
        *skipped += 1;
    } else if meta.is_dir() {
        zip.add_directory(format!("{name_in_zip}/"), options).map_err(zip_err(path))?;
        let mut children: Vec<_> = fs::read_dir(path).map_err(|e| CoreError::io(path, e))?.filter_map(|e| e.ok()).collect();
        children.sort_by_key(|c| c.file_name());
        for child in children {
            let child_name = format!("{name_in_zip}/{}", child.file_name().to_string_lossy());
            add_tree(zip, &child.path(), &child_name, cancel, skipped, files, total, report)?;
        }
    } else if meta.is_file() {
        zip.start_file(name_in_zip, options).map_err(zip_err(path))?;
        let mut src = BufReader::with_capacity(256 * 1024, File::open(path).map_err(|e| CoreError::io(path, e))?);
        let mut buf = vec![0u8; 256 * 1024];
        loop {
            if cancel.load(Ordering::Relaxed) {
                return Err(cancelled());
            }
            let n = src.read(&mut buf).map_err(|e| CoreError::io(path, e))?;
            if n == 0 {
                break;
            }
            zip.write_all(&buf[..n]).map_err(|e| CoreError::io(path, e))?;
        }
        *files += 1;
        report(*files, total, name_in_zip);
    }
    Ok(())
}

/// How entries are read when they are about to be written to disk: each one's local header must match the central
/// directory the names were judged from.
pub(crate) fn zip_read_options() -> zip::read::ZipReadOptions<'static> {
    zip::read::ZipReadOptions::new().enforce_header_consistency(true)
}

pub(crate) fn zip_err(path: &Path) -> impl Fn(zip::result::ZipError) -> CoreError + '_ {
    move |e| match e {
        zip::result::ZipError::Io(io) => CoreError::io(path, io),
        other => CoreError::Invalid(format!("zip: {other}")),
    }
}

/// What `compress` made.
#[derive(Debug)]
pub struct Made {
    pub path: PathBuf,
    pub files: u64,
    /// Symbolic links that were left out.
    pub skipped_links: u32,
}

/// Put `sources` (files and folders, kept by name) into a new zip at `dest`.
/// A cancelled or failed run removes the half-written file.
pub fn compress(sources: &[PathBuf], dest: &Path, cancel: &AtomicBool) -> Result<Made> {
    compress_with(sources, dest, cancel, &mut |_, _, _| {})
}

/// `compress`, reporting progress after every file.
pub fn compress_with(sources: &[PathBuf], dest: &Path, cancel: &AtomicBool, report: Report) -> Result<Made> {
    if sources.is_empty() {
        return Err(CoreError::Invalid("Nothing to compress.".into()));
    }
    for s in sources {
        if dest.starts_with(s) {
            return Err(CoreError::Invalid(format!("\"{}\" cannot be compressed into itself.", s.file_name().unwrap_or_default().to_string_lossy())));
        }
    }
    let file = File::create(dest).map_err(|e| CoreError::io(dest, e))?;
    let mut zip = zip::ZipWriter::new(BufWriter::with_capacity(256 * 1024, file));
    let (mut skipped, mut files) = (0u32, 0u64);
    let total: u64 = sources.iter().map(|s| count_files(s)).sum();
    report(0, total, "");
    let result = (|| -> Result<()> {
        for s in sources {
            let name = s.file_name().ok_or_else(|| CoreError::Invalid("A name is missing.".into()))?.to_string_lossy().into_owned();
            add_tree(&mut zip, s, &name, cancel, &mut skipped, &mut files, total, report)?;
        }
        let mut out = zip.finish().map_err(zip_err(dest))?;
        out.flush().map_err(|e| CoreError::io(dest, e))
    })();
    match result {
        Ok(()) => Ok(Made { path: dest.to_path_buf(), files, skipped_links: skipped }),
        Err(e) => {
            let _ = fs::remove_file(dest);
            Err(e)
        }
    }
}

/// A path inside an archive made safe to join onto the output folder, or
/// `None` when it tries to leave it.
pub fn safe_relative(name: &str) -> Option<PathBuf> {
    // Archives made on Windows use backslashes.
    let name = name.replace('\\', "/");
    let mut out = PathBuf::new();
    for part in name.split('/') {
        match part {
            "" | "." => {}
            ".." => return None,
            p if p.contains(':') && p.len() >= 2 && p.as_bytes()[1] == b':' => return None,
            p => out.push(p),
        }
    }
    if out.components().any(|c| !matches!(c, Component::Normal(_))) || out.as_os_str().is_empty() {
        return None;
    }
    Some(out)
}

/// What `extract` made.
#[derive(Debug)]
pub struct Unpacked {
    /// The folder the files went into.
    pub folder: PathBuf,
    pub files: u64,
    /// Entries that were refused for trying to leave the folder.
    pub refused: u32,
}

/// Unpack `archive` into `into`, which is created when it does not exist.
/// Existing files are never replaced: they keep their place and the
/// archive's copy is skipped, which is the safe default for "extract here".
pub fn extract(archive: &Path, into: &Path, cancel: &AtomicBool) -> Result<Unpacked> {
    extract_with(archive, into, cancel, &mut |_, _, _| {})
}

/// Counts the bytes read from the file under a tar so progress can be shown.
struct CountingRead<R> {
    inner: R,
    count: std::sync::Arc<std::sync::atomic::AtomicU64>,
}
impl<R: Read> Read for CountingRead<R> {
    fn read(&mut self, buf: &mut [u8]) -> std::io::Result<usize> {
        let n = self.inner.read(buf)?;
        self.count.fetch_add(n as u64, Ordering::Relaxed);
        Ok(n)
    }
}

/// `extract`, reporting progress: entries for zip, bytes of the archive for tar.
pub fn extract_with(archive: &Path, into: &Path, cancel: &AtomicBool, report: Report) -> Result<Unpacked> {
    let Some(format) = format_of(archive) else {
        // 7z, rar, bzip2, xz and the rest go through the reader that also browses them.
        if crate::browse::kind_of(archive).is_none() {
            return Err(CoreError::Invalid("This kind of archive is not supported.".into()));
        }
        let out = crate::browse::extract_items(archive, &[String::new()], into, cancel, report)?;
        return Ok(Unpacked { folder: into.to_path_buf(), files: out.files, refused: out.refused as u32 });
    };
    fs::create_dir_all(into).map_err(|e| CoreError::io(into, e))?;
    let mut files = 0u64;
    let mut refused = 0u32;
    match format {
        Format::Zip => {
            let mut zip = zip::ZipArchive::new(BufReader::new(File::open(archive).map_err(|e| CoreError::io(archive, e))?)).map_err(zip_err(archive))?;
            // What was listed is what gets written: the local headers must agree with the central directory, with
            // nothing hidden from it ("zip cloaking").
            zip.validate_header_consistency().map_err(zip_err(archive))?;
            let count = zip.len() as u64;
            report(0, count, "");
            for i in 0..zip.len() {
                if cancel.load(Ordering::Relaxed) {
                    return Err(cancelled());
                }
                let mut entry = zip.by_index_with_options(i, zip_read_options()).map_err(zip_err(archive))?;
                let name = entry.name().map(|n| n.into_owned()).unwrap_or_default();
                report(i as u64, count, &name);
                let Some(rel) = safe_relative(&name) else {
                    refused += 1;
                    continue;
                };
                let target = into.join(&rel);
                if entry.is_dir() {
                    fs::create_dir_all(&target).map_err(|e| CoreError::io(&target, e))?;
                    continue;
                }
                if entry.is_symlink() {
                    refused += 1;
                    continue;
                }
                if let Some(parent) = target.parent() {
                    fs::create_dir_all(parent).map_err(|e| CoreError::io(parent, e))?;
                }
                if target.exists() {
                    continue;
                }
                let mut out = BufWriter::new(File::create(&target).map_err(|e| CoreError::io(&target, e))?);
                copy_cancellable(&mut entry, &mut out, cancel, &target)?;
                out.flush().map_err(|e| CoreError::io(&target, e))?;
                drop(out);
                #[cfg(unix)]
                if let Some(mode) = entry.unix_mode() {
                    use std::os::unix::fs::PermissionsExt;
                    // Keep the executable bit and the like, but never setuid/setgid.
                    let _ = fs::set_permissions(&target, fs::Permissions::from_mode(mode & 0o777));
                }
                files += 1;
            }
        }
        Format::Tar | Format::TarGz => {
            let size = fs::metadata(archive).map(|m| m.len()).unwrap_or(0);
            let read = std::sync::Arc::new(std::sync::atomic::AtomicU64::new(0));
            let raw = BufReader::new(CountingRead { inner: File::open(archive).map_err(|e| CoreError::io(archive, e))?, count: read.clone() });
            report(0, size, "");
            let reader: Box<dyn Read> = if format == Format::TarGz { Box::new(flate2::read::GzDecoder::new(raw)) } else { Box::new(raw) };
            let mut tar = tar::Archive::new(reader);
            tar.set_preserve_permissions(false);
            tar.set_unpack_xattrs(false);
            for entry in tar.entries().map_err(|e| CoreError::io(archive, e))? {
                if cancel.load(Ordering::Relaxed) {
                    return Err(cancelled());
                }
                let mut entry = entry.map_err(|e| CoreError::io(archive, e))?;
                let kind = entry.header().entry_type();
                let path = entry.path().map_err(|e| CoreError::io(archive, e))?.to_string_lossy().into_owned();
                report(read.load(Ordering::Relaxed), size, &path);
                let Some(rel) = safe_relative(&path) else {
                    refused += 1;
                    continue;
                };
                let target = into.join(&rel);
                if kind.is_dir() {
                    fs::create_dir_all(&target).map_err(|e| CoreError::io(&target, e))?;
                } else if kind.is_file() {
                    if let Some(parent) = target.parent() {
                        fs::create_dir_all(parent).map_err(|e| CoreError::io(parent, e))?;
                    }
                    if target.exists() {
                        continue;
                    }
                    let mut out = BufWriter::new(File::create(&target).map_err(|e| CoreError::io(&target, e))?);
                    copy_cancellable(&mut entry, &mut out, cancel, &target)?;
                    out.flush().map_err(|e| CoreError::io(&target, e))?;
                    drop(out);
                    #[cfg(unix)]
                    if let Ok(mode) = entry.header().mode() {
                        use std::os::unix::fs::PermissionsExt;
                        let _ = fs::set_permissions(&target, fs::Permissions::from_mode(mode & 0o777));
                    }
                    files += 1;
                } else {
                    // Links, devices and the like are not unpacked.
                    refused += 1;
                }
            }
        }
    }
    Ok(Unpacked { folder: into.to_path_buf(), files, refused })
}

fn copy_cancellable(from: &mut impl Read, to: &mut impl Write, cancel: &AtomicBool, target: &Path) -> Result<()> {
    let mut buf = vec![0u8; 256 * 1024];
    loop {
        if cancel.load(Ordering::Relaxed) {
            return Err(cancelled());
        }
        let n = from.read(&mut buf).map_err(|e| CoreError::io(target, e))?;
        if n == 0 {
            return Ok(());
        }
        to.write_all(&buf[..n]).map_err(|e| CoreError::io(target, e))?;
    }
}

/// Where "Extract to folder" puts things: a new folder named after the
/// archive, next to it.
pub fn default_folder(archive: &Path) -> Option<PathBuf> {
    let dir = archive.parent()?;
    let stem = stem_of(archive);
    if stem.is_empty() {
        return None;
    }
    Some(unique(dir.join(stem)))
}

#[cfg(test)]
#[path = "../../../tests/rust/fast-core/unit/archive.rs"]
mod tests;
