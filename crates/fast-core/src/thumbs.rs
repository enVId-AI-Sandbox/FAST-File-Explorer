//! Thumbnail generation with an on-disk cache.
//!
//! The UI only asks for thumbnails of rows on or near the screen, and only
//! after a row has been visible for a moment, so fast scrolling never queues
//! work. Results are cached on disk keyed by path, size and modification
//! time, so each file is rendered once.
//!
//! Pictures are decoded here. Documents and videos are rendered by what the
//! system already has: the Windows shell's own thumbnail handlers (the ones
//! Explorer uses), macOS Quick Look, and on Linux `pdftoppm` for PDFs and
//! `ffmpegthumbnailer` or `ffmpeg` for videos when they are installed. A file
//! the system cannot render simply has no thumbnail and keeps its icon.

use crate::{CoreError, Result};
use std::fs;
use std::hash::{Hash, Hasher};
use std::path::{Path, PathBuf};
use std::sync::OnceLock;

pub const IMAGES: &[&str] = &["jpg", "jpeg", "png", "gif", "webp", "bmp"];
pub const DOCUMENTS: &[&str] = &["pdf", "docx", "doc", "xlsx", "xls", "pptx", "ppt", "odt", "ods", "odp", "rtf", "epub", "svg"];
pub const VIDEOS: &[&str] = &["mp4", "m4v", "mov", "mkv", "avi", "webm", "wmv", "flv", "mpg", "mpeg", "3gp", "m2ts", "3g2", "ogv", "vob", "asf", "divx", "f4v", "m2t", "m2v", "rm", "rmvb", "mxf", "ogm", "tod"];
/// Extensions that are a video only when the file's first bytes say so (`.ts` is also TypeScript, `.mod` a music
/// module…): see `sniff`. They are listed as supported, and `kind_of` looks into the file.
pub const VIDEOS_BY_CONTENT: &[&str] = &["ts", "mts", "mod"];

/// What kind of preview a file gets.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Kind {
    Image,
    Document,
    Video,
}

pub fn kind_of(path: &Path) -> Option<Kind> {
    let ext = path.extension()?.to_string_lossy().to_lowercase();
    let ext = ext.as_str();
    if IMAGES.contains(&ext) {
        Some(Kind::Image)
    } else if DOCUMENTS.contains(&ext) {
        Some(Kind::Document)
    } else if VIDEOS.contains(&ext) || (VIDEOS_BY_CONTENT.contains(&ext) && crate::sniff::is_video(path)) {
        Some(Kind::Video)
    } else {
        None
    }
}

/// Is `name` on the system's PATH (and so usable as a program)?
fn have(name: &str) -> bool {
    let exe = if cfg!(windows) { format!("{name}.exe") } else { name.to_string() };
    std::env::var_os("PATH").is_some_and(|p| std::env::split_paths(&p).any(|d| d.join(&exe).is_file()))
}

/// The file extensions this computer can make thumbnails for: always the
/// pictures, plus whatever documents and videos the system can render.
pub fn supported_extensions() -> &'static [&'static str] {
    static LIST: OnceLock<Vec<&'static str>> = OnceLock::new();
    LIST.get_or_init(|| {
        let mut v: Vec<&'static str> = IMAGES.to_vec();
        if cfg!(any(windows, target_os = "macos")) {
            v.extend(DOCUMENTS.iter().filter(|e| **e != "svg"));
            v.extend(VIDEOS);
            v.extend(VIDEOS_BY_CONTENT);
        } else {
            if have("pdftoppm") {
                v.push("pdf");
            }
            if have("ffmpegthumbnailer") || have("ffmpeg") {
                v.extend(VIDEOS);
                v.extend(VIDEOS_BY_CONTENT);
            }
        }
        v
    })
}

/// How a thumbnail is made, beyond its size.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Options {
    /// Skip pictures larger than this many bytes (0 = no limit beyond the decoder's own).
    pub max_image_bytes: u64,
    /// Which frame of a video to show, as a percentage of its length.
    pub video_percent: u8,
}

impl Default for Options {
    fn default() -> Self {
        Options { max_image_bytes: MAX_SOURCE_BYTES, video_percent: 10 }
    }
}

/// Decoder memory ceiling; protects against decompression bombs.
const MAX_DECODE_BYTES: u64 = 96 * 1024 * 1024;
/// Higher ceiling when no source file size limit is imposed (still bounded to stop multi-GB spikes).
const UNLOCKED_DECODE_BYTES: u64 = 256 * 1024 * 1024;
/// Skip very large sources: decoding them costs more than the preview is worth.
const MAX_SOURCE_BYTES: u64 = 64 * 1024 * 1024;
/// How long an outside program may take to render one thumbnail.
const RENDER_TIMEOUT: std::time::Duration = std::time::Duration::from_secs(20);

pub fn is_supported(path: &Path) -> bool {
    path.extension()
        .map(|e| supported_extensions().contains(&e.to_string_lossy().to_lowercase().as_str()))
        .unwrap_or(false)
        // A name shared with other kinds of file (.ts) counts only when the file really is a video.
        && kind_of(path).is_some()
}

/// Return `(file_len, mtime_millis)` for RAM cache version checks.
pub fn file_stamp(path: &Path) -> Option<(u64, i64)> {
    let meta = fs::metadata(path).ok()?;
    Some((meta.len(), crate::to_millis(meta.modified()).unwrap_or(0)))
}

fn cache_file(cache_dir: &Path, path: &Path, len: u64, mtime: i64, px: u32, variant: u32) -> PathBuf {
    let mut h = std::collections::hash_map::DefaultHasher::new();
    path.hash(&mut h);
    len.hash(&mut h);
    mtime.hash(&mut h);
    px.hash(&mut h);
    variant.hash(&mut h);
    cache_dir.join(format!("{:016x}.png", h.finish()))
}

pub fn bucket_px(px: u32) -> u32 {
    bucket(px.clamp(16, 512))
}

fn uri_cache_file(cache_dir: &Path, uri: &str, px: u32, variant: u32) -> PathBuf {
    let mut h = std::collections::hash_map::DefaultHasher::new();
    "uri".hash(&mut h);
    uri.hash(&mut h);
    bucket_px(px).hash(&mut h);
    variant.hash(&mut h);
    cache_dir.join(format!("uri-{:016x}.png", h.finish()))
}

/// Read a persistently cached thumbnail for a remote/network/device URI (or its larger bucket).
pub fn read_cached_uri(cache_dir: &Path, uri: &str, px: u32, variant: u32) -> Option<Vec<u8>> {
    let target = bucket_px(px);
    for cand in [target, 256, 512].into_iter().filter(|&c| c >= target) {
        if let Ok(bytes) = fs::read(uri_cache_file(cache_dir, uri, cand, variant)) {
            if cand == px || target == px {
                return Some(bytes);
            }
            if let Ok(fitted) = fit(&bytes, px) {
                return Some(fitted);
            }
        }
    }
    None
}

/// Persist a thumbnail generated for a remote/network/device URI into the shared thumbnail disk cache.
pub fn write_cached_uri(cache_dir: &Path, uri: &str, px: u32, variant: u32, png: &[u8]) {
    let file = uri_cache_file(cache_dir, uri, px, variant);
    if fs::create_dir_all(cache_dir).is_ok() && fs::write(&file, png).is_ok() {
        note(cache_dir, &file, Path::new(uri));
    }
}

/// PNG bytes of a thumbnail at most `px` pixels on its longest side.
pub fn thumbnail(path: &Path, px: u32, cache_dir: &Path) -> Result<Vec<u8>> {
    thumbnail_cached(path, px, Some(cache_dir))
}

/// Like [`thumbnail`], but with `None` nothing is read from or written to disk.
pub fn thumbnail_cached(path: &Path, px: u32, cache_dir: Option<&Path>) -> Result<Vec<u8>> {
    thumbnail_with(path, px, cache_dir, &Options::default())
}

pub fn thumbnail_with(path: &Path, px: u32, cache_dir: Option<&Path>, opts: &Options) -> Result<Vec<u8>> {
    let kind = kind_of(path).ok_or(CoreError::Unsupported("thumbnail for this file type"))?;
    let meta = fs::metadata(path).map_err(|e| CoreError::io(path, e))?;
    if kind == Kind::Image && opts.max_image_bytes > 0 && meta.len() > opts.max_image_bytes {
        return Err(CoreError::Invalid("file too large for a thumbnail".into()));
    }
    let px = px.clamp(16, 512);
    let mtime = crate::to_millis(meta.modified()).unwrap_or(0);
    // Images: 1000 marks thumbnails turned by their camera's orientation tag (older ones were not).
    let variant = match kind {
        Kind::Video => opts.video_percent as u32 + 1,
        Kind::Image => 1000,
        Kind::Document => 0,
    };
    // Bucket ALL thumbnail kinds (including images) when caching on disk so prewarming and
    // multiple zoom/view sizes hit the exact same cached PNG without re-decoding the original.
    let render_px = if cache_dir.is_some() { bucket(px) } else { px };
    let cached = cache_dir.map(|d| cache_file(d, path, meta.len(), mtime, render_px, variant));
    let fit_to = |bytes: Vec<u8>| if render_px == px { Ok(bytes) } else { fit(&bytes, px) };
    if let Some(Ok(bytes)) = cached.as_ref().map(fs::read) {
        return fit_to(bytes);
    }
    // Two requests for the same file make it once.
    let _once = cached.as_ref().map(|f| LockGuard::take(f));
    if let Some(Ok(bytes)) = cached.as_ref().map(fs::read) {
        return fit_to(bytes);
    }

    let bytes = match kind {
        Kind::Image => {
            use std::io::Seek;
            let mut file = fs::File::open(path).map_err(|e| CoreError::io(path, e))?;
            let (orient, fast_thumb) = exif_thumb_and_orientation(&mut file, render_px);
            if let Some(exif_bytes) = fast_thumb {
                crate::transfer::throttle::pace_background_read(exif_bytes.len() as u64);
                exif_bytes
            } else {
                crate::transfer::throttle::pace_background_read(meta.len());
                let _ = file.seek(std::io::SeekFrom::Start(0));
                let mut reader = image::ImageReader::new(std::io::BufReader::new(file))
                    .with_guessed_format()
                    .map_err(|e| CoreError::io(path, e))?;
                // Refuse images that would need an absurd buffer, scaling ceiling up when file-size limit is off.
                let mut limits = image::Limits::default();
                limits.max_alloc = Some(if opts.max_image_bytes == 0 { UNLOCKED_DECODE_BYTES } else { MAX_DECODE_BYTES });
                reader.limits(limits);
                let img = reader
                    .decode()
                    .map_err(|e| CoreError::Invalid(format!("cannot decode image: {e}")))?;
                // Shrink first (cheap), then turn the small picture the way up the camera meant it.
                encode(upright(img.thumbnail(render_px, render_px), orient))?
            }
        }
        Kind::Document | Kind::Video => {
            crate::transfer::throttle::pace_background_read(meta.len().min(64 * 1024 * 1024));
            fit(&render::render(path, render_px, kind, opts)?, render_px)?
        }
    };

    // Best effort: a failed cache write only costs a re-render next time.
    if let (Some(dir), Some(file)) = (cache_dir, cached) {
        if fs::create_dir_all(dir).is_ok() && fs::write(&file, &bytes).is_ok() {
            note(dir, &file, path);
        }
    }
    fit_to(bytes)
}

/// Standard resolution buckets shared by disk cache entries (`64 | 128 | 256 | 512`).
fn bucket(px: u32) -> u32 {
    match px {
        0..=64 => 64,
        65..=128 => 128,
        129..=256 => 256,
        _ => 512,
    }
}

/// Leak-free coordination guard so two concurrent requests for the same uncached file render it once.
struct LockGuard {
    key: PathBuf,
}
static IN_FLIGHT: std::sync::LazyLock<(parking_lot::Mutex<std::collections::HashSet<PathBuf>>, parking_lot::Condvar)> =
    std::sync::LazyLock::new(Default::default);
impl LockGuard {
    fn take(key: &Path) -> LockGuard {
        let (lock, cv) = &*IN_FLIGHT;
        let mut set = lock.lock();
        while set.contains(key) {
            cv.wait(&mut set);
        }
        set.insert(key.to_path_buf());
        LockGuard { key: key.to_path_buf() }
    }
}
impl Drop for LockGuard {
    fn drop(&mut self) {
        let (lock, cv) = &*IN_FLIGHT;
        lock.lock().remove(&self.key);
        cv.notify_all();
    }
}

#[cfg(test)]
fn orientation_from_reader<R: std::io::Read + std::io::Seek>(reader: &mut R) -> u32 {
    exif_thumb_and_orientation(reader, 0).0
}

/// Extract EXIF orientation and, when `render_px > 0`, any embedded IFD1 JPEG preview
/// large enough for `render_px` (Samsung/phone gallery instant low-RAM path).
fn exif_thumb_and_orientation<R: std::io::Read + std::io::Seek>(reader: &mut R, render_px: u32) -> (u32, Option<Vec<u8>>) {
    let Ok(exif) = exif::Reader::new().read_from_container(&mut std::io::BufReader::new(reader)) else {
        return (1, None);
    };
    let orient = exif
        .get_field(exif::Tag::Orientation, exif::In::PRIMARY)
        .and_then(|f| f.value.get_uint(0))
        .filter(|o| (1..=8).contains(o))
        .unwrap_or(1);
    if render_px == 0 || render_px > 256 {
        return (orient, None);
    }
    let Some(off) = exif.get_field(exif::Tag::JPEGInterchangeFormat, exif::In::THUMBNAIL).and_then(|f| f.value.get_uint(0)) else {
        return (orient, None);
    };
    let Some(len) = exif.get_field(exif::Tag::JPEGInterchangeFormatLength, exif::In::THUMBNAIL).and_then(|f| f.value.get_uint(0)) else {
        return (orient, None);
    };
    let (start, end) = (off as usize, off.saturating_add(len) as usize);
    let buf = exif.buf();
    if end <= start || end > buf.len() || !(128..=512 * 1024).contains(&len) {
        return (orient, None);
    }
    let slice = &buf[start..end];
    if !slice.starts_with(&[0xFF, 0xD8]) {
        return (orient, None);
    }
    let Ok(dims) = image::ImageReader::with_format(std::io::Cursor::new(slice), image::ImageFormat::Jpeg).into_dimensions() else {
        return (orient, None);
    };
    let longest = dims.0.max(dims.1);
    if longest < 80 {
        return (orient, None);
    }
    let thumb_orient = exif
        .get_field(exif::Tag::Orientation, exif::In::THUMBNAIL)
        .and_then(|f| f.value.get_uint(0))
        .filter(|o| (1..=8).contains(o))
        .unwrap_or(orient);
    // Zero-decode fast path when the embedded EXIF preview already matches target orientation and size budget.
    if thumb_orient == 1 && longest <= render_px {
        return (orient, Some(slice.to_vec()));
    }
    let Ok(decoded) = image::load_from_memory_with_format(slice, image::ImageFormat::Jpeg) else {
        return (orient, None);
    };
    let scaled = if longest > render_px { decoded.thumbnail(render_px, render_px) } else { decoded };
    let Ok(encoded) = encode(upright(scaled, thumb_orient)) else {
        return (orient, None);
    };
    (orient, Some(encoded))
}

#[cfg(test)]
fn orientation(path: &Path) -> u32 {
    let Ok(mut file) = fs::File::open(path) else { return 1 };
    orientation_from_reader(&mut file)
}

/// Turn a picture the way up its EXIF orientation says (what Explorer and Finder do).
fn upright(img: image::DynamicImage, orientation: u32) -> image::DynamicImage {
    match orientation {
        2 => img.fliph(),
        3 => img.rotate180(),
        4 => img.flipv(),
        5 => img.rotate90().fliph(),
        6 => img.rotate90(),
        7 => img.rotate270().fliph(),
        8 => img.rotate270(),
        _ => img,
    }
}

pub(crate) fn encode(img: image::DynamicImage) -> Result<Vec<u8>> {
    use image::codecs::jpeg::JpegEncoder;
    use image::codecs::png::{CompressionType, FilterType, PngEncoder};
    use image::ImageEncoder;
    let mut bytes = Vec::new();
    // Opaque thumbnails >= 48px encode cleanly as fast JPEG (smaller IPC + hardware WebView decode);
    // keep lossless PNG for alpha graphics and tiny icons.
    if !img.color().has_alpha() && img.width().max(img.height()) >= 48 {
        let rgb = img.to_rgb8();
        let (w, h) = rgb.dimensions();
        JpegEncoder::new_with_quality(&mut bytes, 84)
            .write_image(rgb.as_raw(), w, h, image::ExtendedColorType::Rgb8)
            .map_err(|e| CoreError::Invalid(format!("cannot encode thumbnail: {e}")))?;
        return Ok(bytes);
    }
    let rgba = img.to_rgba8();
    let (w, h) = rgba.dimensions();
    PngEncoder::new_with_quality(&mut bytes, CompressionType::Fast, FilterType::NoFilter)
        .write_image(rgba.as_raw(), w, h, image::ExtendedColorType::Rgba8)
        .map_err(|e| CoreError::Invalid(format!("cannot encode thumbnail: {e}")))?;
    Ok(bytes)
}

fn decode_limited(raw: &[u8], what: &str) -> Result<image::DynamicImage> {
    let mut reader = image::ImageReader::new(std::io::Cursor::new(raw))
        .with_guessed_format()
        .map_err(|e| CoreError::Invalid(format!("{what}: {e}")))?;
    let mut limits = image::Limits::default();
    limits.max_alloc = Some(MAX_DECODE_BYTES);
    reader.limits(limits);
    reader.decode().map_err(|e| CoreError::Invalid(format!("{what}: {e}")))
}

/// Scale an image another program made down to at most `px` on its longest side, as PNG.
pub fn fit(png: &[u8], px: u32) -> Result<Vec<u8>> {
    let img = decode_limited(png, "cannot read the rendered preview")?;
    if img.width().max(img.height()) <= px {
        return Ok(png.to_vec());
    }
    encode(img.thumbnail(px, px))
}

/// Make a thumbnail from a copy of the file kept on this computer. Windows and some other
/// systems refuse to preview videos and documents straight from a network location, but do
/// it for a local file. Only the first `head_bytes` are copied at first (enough when the
/// video's index is at the front); if that is not enough and the file is no bigger than
/// `max_bytes`, the whole file is copied and tried again.
pub fn via_local_copy(path: &Path, px: u32, opts: &Options, head_bytes: u64, max_bytes: u64) -> Result<Vec<u8>> {
    use std::io::{Read, Write};
    let ext = path.extension().map(|e| e.to_string_lossy().into_owned()).unwrap_or_default();
    let size = fs::metadata(path).map_err(|e| CoreError::io(path, e))?.len();
    let dir = std::env::temp_dir().join(format!("fast-netthumb-{}-{:x}", std::process::id(), size ^ (px as u64) << 40));
    fs::create_dir_all(&dir).map_err(|e| CoreError::io(&dir, e))?;
    let copy = dir.join(format!("t.{ext}"));
    let result = (|| {
        let copy_bytes = |limit: u64| -> Result<()> {
            crate::transfer::throttle::pace_background_read(limit.min(size));
            let mut src = fs::File::open(path).map_err(|e| CoreError::io(path, e))?.take(limit);
            let mut dst = fs::File::create(&copy).map_err(|e| CoreError::io(&copy, e))?;
            std::io::copy(&mut src, &mut dst).map_err(|e| CoreError::io(path, e))?;
            dst.flush().map_err(|e| CoreError::io(&copy, e))
        };
        let first = head_bytes.min(max_bytes).max(1);
        copy_bytes(first)?;
        match thumbnail_with(&copy, px, None, opts) {
            Ok(b) => Ok(b),
            Err(e) if size > first && size <= max_bytes => {
                copy_bytes(size)?;
                thumbnail_with(&copy, px, None, opts).map_err(|_| e)
            }
            Err(e) => Err(e),
        }
    })();
    let _ = fs::remove_dir_all(&dir);
    result
}

/// A device's own preview picture (JPEG, usually), shrunk to `px` and made into a PNG.
pub fn from_device(raw: &[u8], px: u32) -> Result<Vec<u8>> {
    let img = decode_limited(raw, "cannot read the device's preview")?;
    let px = px.clamp(16, 512);
    if img.width().max(img.height()) <= px {
        return encode(img);
    }
    encode(img.thumbnail(px, px))
}

/// Rendering documents and videos with what the system provides.
mod render {
    use super::RENDER_TIMEOUT;
    use super::{Kind, Options};
    use crate::{CoreError, Result};
    use std::path::Path;

    /// PNG bytes of a preview of `path`, at about `px` pixels.
    pub fn render(path: &Path, px: u32, kind: Kind, opts: &Options) -> Result<Vec<u8>> {
        let _ = (kind, opts);
        platform(path, px, kind, opts)
    }

    #[cfg(windows)]
    fn platform(path: &Path, px: u32, kind: Kind, opts: &Options) -> Result<Vec<u8>> {
        match windows_shell(path, px) {
            // No handler for this video (codec pack missing, or the shell refuses the location): ffmpeg, if the person has it.
            Err(shell_error) if kind == Kind::Video && super::have("ffmpeg") => ffmpeg_frame(path, px, opts).map_err(|_| shell_error),
            other => other,
        }
    }

    #[cfg(windows)]
    fn ffmpeg_frame(path: &Path, px: u32, opts: &Options) -> Result<Vec<u8>> {
        let out = scratch_dir()?;
        let png = out.join("t.png");
        let result = (|| {
            let mut seeks: Vec<String> = Vec::new();
            if let Some(secs) = crate::mediaprobe::video_duration_secs(path) {
                if secs.is_finite() && secs > 0.2 {
                    let pct = f64::from(opts.video_percent.min(95)) / 100.0;
                    seeks.push(format!("{:.2}", (secs * pct).clamp(0.0, (secs - 0.1).max(0.0))));
                }
            }
            seeks.push("2".into());
            seeks.push("0".into());
            for seek in seeks {
                let mut c = std::process::Command::new("ffmpeg");
                c.args(["-v", "error", "-y", "-ss", &seek, "-i"]).arg(path).args(["-frames:v", "1", "-vf"]).arg(format!("scale={px}:{px}:force_original_aspect_ratio=decrease")).arg(&png);
                if run(c).is_ok() {
                    if let Ok(b) = std::fs::read(&png) {
                        if !b.is_empty() {
                            return Ok(b);
                        }
                    }
                }
            }
            Err(CoreError::Invalid("ffmpeg made no preview".into()))
        })();
        let _ = std::fs::remove_dir_all(&out);
        result
    }

    #[cfg(target_os = "macos")]
    fn platform(path: &Path, px: u32, _kind: Kind, _opts: &Options) -> Result<Vec<u8>> {
        let out = scratch_dir()?;
        let result = (|| {
            let mut cmd = std::process::Command::new("qlmanage");
            cmd.arg("-t").arg("-s").arg(px.to_string()).arg("-o").arg(&out).arg(path);
            run(cmd)?;
            let name = format!("{}.png", path.file_name().unwrap_or_default().to_string_lossy());
            std::fs::read(out.join(name)).map_err(|_| CoreError::Invalid("Quick Look made no preview".into()))
        })();
        let _ = std::fs::remove_dir_all(&out);
        result
    }

    #[cfg(not(any(windows, target_os = "macos")))]
    fn platform(path: &Path, px: u32, kind: Kind, opts: &Options) -> Result<Vec<u8>> {
        let ext = path.extension().map(|e| e.to_string_lossy().to_lowercase()).unwrap_or_default();
        let out = scratch_dir()?;
        let png = out.join("t.png");
        let result = (|| {
            let cmd = match (kind, ext.as_str()) {
                (Kind::Document, "pdf") => {
                    let mut c = std::process::Command::new("pdftoppm");
                    c.args(["-png", "-singlefile", "-f", "1", "-l", "1", "-scale-to", &px.to_string()]).arg(path).arg(out.join("t"));
                    c
                }
                (Kind::Video, _) if super::have("ffmpegthumbnailer") => {
                    let mut c = std::process::Command::new("ffmpegthumbnailer");
                    c.arg("-i").arg(path).arg("-o").arg(&png).arg("-s").arg(px.to_string()).arg("-t").arg(format!("{}%", opts.video_percent.min(95)));
                    c
                }
                (Kind::Video, _) => {
                    let mut c = std::process::Command::new("ffmpeg");
                    let seek = crate::mediaprobe::video_duration_secs(path)
                        .filter(|s| s.is_finite() && *s > 0.2)
                        .map(|s| format!("{:.2}", (s * f64::from(opts.video_percent.min(95)) / 100.0).clamp(0.0, (s - 0.1).max(0.0))))
                        .unwrap_or_else(|| "2".into());
                    c.args(["-v", "error", "-y", "-ss", &seek, "-i"]).arg(path).args(["-frames:v", "1", "-vf"]).arg(format!("scale={px}:{px}:force_original_aspect_ratio=decrease")).arg(&png);
                    c
                }
                _ => return Err(CoreError::Unsupported("preview for this file type")),
            };
            run(cmd)?;
            match std::fs::read(&png) {
                Ok(b) if !b.is_empty() => Ok(b),
                // A video shorter than two seconds has nothing at that time: ask for its first frame.
                _ if kind == Kind::Video && !super::have("ffmpegthumbnailer") => {
                    let mut c = std::process::Command::new("ffmpeg");
                    c.args(["-v", "error", "-y", "-i"]).arg(path).args(["-frames:v", "1", "-vf"]).arg(format!("scale={px}:{px}:force_original_aspect_ratio=decrease")).arg(&png);
                    run(c)?;
                    std::fs::read(&png).map_err(|_| CoreError::Invalid("no preview was made".into()))
                }
                _ => Err(CoreError::Invalid("no preview was made".into())),
            }
        })();
        let _ = std::fs::remove_dir_all(&out);
        result
    }

    /// A fresh empty folder for one render's output.
    fn scratch_dir() -> Result<std::path::PathBuf> {
        use std::sync::atomic::{AtomicU64, Ordering};
        static N: AtomicU64 = AtomicU64::new(0);
        let dir = std::env::temp_dir().join(format!("fast-thumb-{}-{}", std::process::id(), N.fetch_add(1, Ordering::Relaxed)));
        std::fs::create_dir_all(&dir).map_err(|e| CoreError::io(&dir, e))?;
        Ok(dir)
    }

    /// Run a program to the end, but not forever.
    fn run(mut cmd: std::process::Command) -> Result<()> {
        use std::process::Stdio;
        crate::proc::quiet(&mut cmd);
        let mut child = cmd
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .spawn()
            .map_err(|e| CoreError::Invalid(format!("cannot start the preview program: {e}")))?;
        let started = std::time::Instant::now();
        loop {
            match child.try_wait() {
                Ok(Some(status)) if status.success() => return Ok(()),
                Ok(Some(_)) => return Err(CoreError::Invalid("the preview program failed".into())),
                Ok(None) if started.elapsed() > RENDER_TIMEOUT => {
                    let _ = child.kill();
                    let _ = child.wait();
                    return Err(CoreError::Invalid("the preview took too long".into()));
                }
                Ok(None) => std::thread::sleep(std::time::Duration::from_millis(15)),
                Err(e) => return Err(CoreError::Invalid(format!("the preview program failed: {e}"))),
            }
        }
    }

    /// The thumbnail Windows Explorer would show: whatever handler the system has for the file type.
    #[cfg(windows)]
    fn windows_shell(path: &Path, px: u32) -> Result<Vec<u8>> {
        use std::os::windows::ffi::OsStrExt;
        use windows::core::PCWSTR;
        use windows::Win32::Foundation::SIZE;
        use windows::Win32::Graphics::Gdi::{DeleteObject, GetDC, GetDIBits, GetObjectW, ReleaseDC, BITMAP, BITMAPINFO, BITMAPINFOHEADER, BI_RGB, DIB_RGB_COLORS};
        use windows::Win32::System::Com::{CoInitializeEx, CoUninitialize, COINIT_APARTMENTTHREADED};
        use windows::Win32::UI::Shell::{IShellItemImageFactory, SHCreateItemFromParsingName, SIIGBF_BIGGERSIZEOK, SIIGBF_THUMBNAILONLY};

        let fail = |what: &str, e: windows::core::Error| CoreError::Invalid(format!("{what}: {e}"));
        // SAFETY: plain calls into the shell with buffers sized from what Windows reports for the bitmap.
        unsafe {
            let inited = CoInitializeEx(None, COINIT_APARTMENTTHREADED).is_ok();
            let result = (|| {
                let wide: Vec<u16> = path.as_os_str().encode_wide().chain(std::iter::once(0)).collect();
                let factory: IShellItemImageFactory = SHCreateItemFromParsingName(PCWSTR(wide.as_ptr()), None).map_err(|e| fail("the shell cannot open the file", e))?;
                // THUMBNAILONLY: no generic icon when the system has no preview for this kind of file.
                let hbmp = factory
                    .GetImage(SIZE { cx: px as i32, cy: px as i32 }, SIIGBF_THUMBNAILONLY | SIIGBF_BIGGERSIZEOK)
                    .map_err(|e| fail("no preview available", e))?;
                let mut bmp = BITMAP::default();
                GetObjectW(hbmp.into(), std::mem::size_of::<BITMAP>() as i32, Some(&mut bmp as *mut BITMAP as *mut _));
                let (w, h) = (bmp.bmWidth.max(1), bmp.bmHeight.max(1));
                let mut info = BITMAPINFO {
                    bmiHeader: BITMAPINFOHEADER {
                        biSize: std::mem::size_of::<BITMAPINFOHEADER>() as u32,
                        biWidth: w,
                        biHeight: -h, // top-down rows
                        biPlanes: 1,
                        biBitCount: 32,
                        biCompression: BI_RGB.0,
                        ..Default::default()
                    },
                    ..Default::default()
                };
                let mut pixels = vec![0u8; (w as usize) * (h as usize) * 4];
                let dc = GetDC(None);
                let lines = GetDIBits(dc, hbmp, 0, h as u32, Some(pixels.as_mut_ptr() as *mut _), &mut info, DIB_RGB_COLORS);
                ReleaseDC(None, dc);
                let _ = DeleteObject(hbmp.into());
                if lines == 0 {
                    return Err(CoreError::Invalid("could not read the preview".into()));
                }
                // Windows hands back BGRA; PNG wants RGBA.
                for px4 in pixels.as_chunks_mut::<4>().0 {
                    px4.swap(0, 2);
                }
                let img = image::RgbaImage::from_raw(w as u32, h as u32, pixels).ok_or_else(|| CoreError::Invalid("unexpected preview size".into()))?;
                super::encode(image::DynamicImage::ImageRgba8(img))
            })();
            if inited {
                CoUninitialize();
            }
            result
        }
    }
}

const MANIFEST: &str = "sources.tsv";
static MANIFEST_LOCK: parking_lot::Mutex<()> = parking_lot::Mutex::new(());
static PENDING_NOTES: std::sync::LazyLock<parking_lot::Mutex<std::collections::HashMap<PathBuf, Vec<String>>>> =
    std::sync::LazyLock::new(Default::default);

/// Flush any buffered manifest entries into `sources.tsv` on disk.
pub fn flush_manifest_notes() {
    use std::io::Write;
    let drained: Vec<(PathBuf, Vec<String>)> = {
        let mut q = PENDING_NOTES.lock();
        q.drain().collect()
    };
    if drained.is_empty() {
        return;
    }
    let _g = MANIFEST_LOCK.lock();
    for (dir, lines) in drained {
        if let Ok(mut f) = fs::OpenOptions::new().create(true).append(true).open(dir.join(MANIFEST)) {
            for l in lines {
                let _ = writeln!(f, "{l}");
            }
        }
    }
}

/// Remember which source file a cached thumbnail came from, batched off the hot thumbnail decode path.
fn note(dir: &Path, file: &Path, source: &Path) {
    let name = file.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
    let src = source.to_string_lossy();
    if src.contains(['\t', '\n']) {
        return; // cannot be recorded on one line; trim_cache will age it out
    }
    let line = format!("{name}\t{src}");
    let should_flush = {
        let mut q = PENDING_NOTES.lock();
        let vec = q.entry(dir.to_path_buf()).or_default();
        vec.push(line);
        vec.len() >= 64
    };
    if should_flush {
        flush_manifest_notes();
    }
}

/// Count cached thumbnail manifest entries under `root` vs total manifest entries without
/// per-file stat calls so directory storage profiles stay near-instant.
pub fn stats_under(cache_dir: &Path, root: &Path) -> (usize, usize) {
    let manifest = cache_dir.join(MANIFEST);
    let Ok(text) = fs::read_to_string(&manifest) else {
        return (0, 0);
    };
    let rule = root.to_string_lossy().into_owned();
    let (mut dir_items, mut total_items) = (0usize, 0usize);
    for line in text.lines() {
        let Some((_name, src)) = line.split_once('\t') else { continue };
        total_items += 1;
        if crate::cachepolicy::is_under(Path::new(src), &rule) {
            dir_items += 1;
        }
    }
    (dir_items, total_items)
}

/// Delete the cached thumbnails of every picture inside `root` (the folder
/// itself, everything below it). Returns how many files and bytes went.
pub fn clear_under(cache_dir: &Path, root: &Path) -> (usize, u64) {
    flush_manifest_notes();
    let _g = MANIFEST_LOCK.lock();
    let rule = root.to_string_lossy().into_owned();
    let manifest = cache_dir.join(MANIFEST);
    let Ok(text) = fs::read_to_string(&manifest) else { return (0, 0) };
    let (mut kept, mut files, mut bytes) = (String::new(), 0usize, 0u64);
    for line in text.lines() {
        let Some((name, src)) = line.split_once('\t') else { continue };
        if crate::cachepolicy::is_under(Path::new(src), &rule) {
            let f = cache_dir.join(name);
            if let Ok(m) = fs::metadata(&f) {
                if fs::remove_file(&f).is_ok() {
                    files += 1;
                    bytes += m.len();
                }
            }
        } else if cache_dir.join(name).exists() {
            kept.push_str(line);
            kept.push('\n');
        }
    }
    let _ = fs::write(&manifest, kept);
    (files, bytes)
}

/// Delete cached thumbnails, oldest first, until the cache fits `max_bytes`.
pub fn trim_cache(cache_dir: &Path, max_bytes: u64) -> u64 {
    let Ok(rd) = fs::read_dir(cache_dir) else { return 0 };
    let mut files: Vec<(std::time::SystemTime, u64, PathBuf)> = rd
        .filter_map(|e| e.ok())
        .filter(|e| e.path().extension().is_some_and(|x| x == "png"))
        .filter_map(|e| {
            let m = e.metadata().ok()?;
            Some((m.modified().ok()?, m.len(), e.path()))
        })
        .collect();
    let mut total: u64 = files.iter().map(|f| f.1).sum();
    files.sort();
    let mut freed = 0;
    for (_, len, path) in files {
        if total <= max_bytes {
            break;
        }
        if fs::remove_file(path).is_ok() {
            total -= len;
            freed += len;
        }
    }
    freed
}

// ---------------------------------------------------------------------------
// Smart bounded LRU in-memory thumbnail cache
// ---------------------------------------------------------------------------

#[derive(Clone, Debug, PartialEq, Eq, Hash)]
struct ThumbMemKey {
    norm_path: String,
    px: u32,
    variant: u32,
    len: u64,
    mtime: i64,
}

struct ThumbMemEntry {
    raw_path: String,
    bytes: std::sync::Arc<Vec<u8>>,
    seq: u64,
}

/// Bounded LRU RAM cache for decoded thumbnail bytes.
///
/// Serves hot thumbnails without disk I/O, supports larger-bucket reuse (`cached_px >= px`),
/// enforces an adaptive byte + entry cap, and cleans up entries on directory cache purges or
/// memory trim requests.
pub struct ThumbMemoryCache {
    by_key: std::collections::HashMap<ThumbMemKey, ThumbMemEntry>,
    sizes_by_file: std::collections::HashMap<(String, u32, u64, i64), Vec<u32>>,
    lru: std::collections::BTreeMap<u64, ThumbMemKey>,
    next_seq: u64,
    total_bytes: u64,
    max_bytes: u64,
    max_items: usize,
}

impl Default for ThumbMemoryCache {
    fn default() -> Self {
        Self::new(32 * 1024 * 1024, 2_000)
    }
}

impl ThumbMemoryCache {
    pub fn new(max_bytes: u64, max_items: usize) -> Self {
        Self {
            by_key: std::collections::HashMap::new(),
            sizes_by_file: std::collections::HashMap::new(),
            lru: std::collections::BTreeMap::new(),
            next_seq: 1,
            total_bytes: 0,
            max_bytes,
            max_items,
        }
    }

    fn norm(path: &str) -> String {
        let p = path.trim().replace('\\', "/");
        if cfg!(windows) { p.to_lowercase() } else { p }
    }

    /// Adaptive RAM budget in bytes from the active resource tier and user thumbnail settings.
    pub fn budget_bytes(
        budget_cache_mb: usize,
        thumbnails_enabled: bool,
        intensity: u8,
        everything_in_memory: bool,
        memory_depth: u32,
    ) -> u64 {
        if !thumbnails_enabled || budget_cache_mb == 0 {
            return 0;
        }
        let ceiling = (budget_cache_mb as u64).saturating_mul(1024 * 1024);
        if intensity <= 15 {
            return (8 * 1024 * 1024).min(ceiling / 2);
        }
        let depth = memory_depth.clamp(1, 8) as u64;
        let desired = if everything_in_memory {
            (ceiling / 3).min(512 * 1024 * 1024)
        } else {
            24u64
                .saturating_mul(depth)
                .saturating_mul(1024 * 1024)
                .min((ceiling / 3).max(16 * 1024 * 1024))
                .min(256 * 1024 * 1024)
        };
        desired.min(ceiling)
    }

    pub fn set_limits(&mut self, max_bytes: u64, max_items: usize) {
        self.max_bytes = max_bytes;
        self.max_items = max_items;
        self.evict_excess();
    }

    pub fn len(&self) -> usize {
        self.by_key.len()
    }

    pub fn is_empty(&self) -> bool {
        self.by_key.is_empty()
    }

    pub fn memory_bytes(&self) -> u64 {
        self.total_bytes
    }

    pub fn max_bytes(&self) -> u64 {
        self.max_bytes
    }

    /// Look up an exact match or a larger cached resolution (`cached_px >= px`) for the same file version.
    /// Returns `(cached_px, bytes)`.
    pub fn get(&mut self, path: &str, px: u32, variant: u32, len: u64, mtime: i64) -> Option<(u32, std::sync::Arc<Vec<u8>>)> {
        if self.max_bytes == 0 || self.max_items == 0 {
            return None;
        }
        let norm_path = Self::norm(path);
        let exact_key = ThumbMemKey {
            norm_path: norm_path.clone(),
            px,
            variant,
            len,
            mtime,
        };
        let chosen_key = if self.by_key.contains_key(&exact_key) {
            exact_key
        } else {
            let group = (norm_path, variant, len, mtime);
            let best_px = self
                .sizes_by_file
                .get(&group)?
                .iter()
                .copied()
                .filter(|&p| p >= px)
                .min()?;
            ThumbMemKey {
                norm_path: group.0,
                px: best_px,
                variant,
                len,
                mtime,
            }
        };
        let out_px = chosen_key.px;
        let seq = self.next_seq;
        self.next_seq += 1;
        let entry = self.by_key.get_mut(&chosen_key)?;
        self.lru.remove(&entry.seq);
        entry.seq = seq;
        self.lru.insert(seq, chosen_key);
        Some((out_px, std::sync::Arc::clone(&entry.bytes)))
    }

    /// Insert or refresh a decoded thumbnail buffer, evicting oldest entries when over budget.
    pub fn put(&mut self, path: &str, px: u32, variant: u32, len: u64, mtime: i64, bytes: std::sync::Arc<Vec<u8>>) {
        if self.max_bytes == 0 || self.max_items == 0 {
            return;
        }
        let byte_len = bytes.len() as u64;
        if byte_len == 0 || byte_len > self.max_bytes {
            return;
        }
        let norm_path = Self::norm(path);
        let key = ThumbMemKey {
            norm_path: norm_path.clone(),
            px,
            variant,
            len,
            mtime,
        };
        if let Some(old) = self.by_key.remove(&key) {
            self.lru.remove(&old.seq);
            self.total_bytes = self.total_bytes.saturating_sub(old.bytes.len() as u64);
        } else {
            let sizes = self
                .sizes_by_file
                .entry((norm_path, variant, len, mtime))
                .or_default();
            if !sizes.contains(&px) {
                sizes.push(px);
            }
        }
        let seq = self.next_seq;
        self.next_seq += 1;
        self.total_bytes = self.total_bytes.saturating_add(byte_len);
        self.lru.insert(seq, key.clone());
        self.by_key.insert(
            key,
            ThumbMemEntry {
                raw_path: path.to_string(),
                bytes,
                seq,
            },
        );
        self.evict_excess();
    }

    fn remove_key(&mut self, key: &ThumbMemKey) {
        if let Some(removed) = self.by_key.remove(key) {
            self.lru.remove(&removed.seq);
            self.total_bytes = self.total_bytes.saturating_sub(removed.bytes.len() as u64);
            let group = (key.norm_path.clone(), key.variant, key.len, key.mtime);
            if let Some(sizes) = self.sizes_by_file.get_mut(&group) {
                sizes.retain(|&p| p != key.px);
                if sizes.is_empty() {
                    self.sizes_by_file.remove(&group);
                }
            }
        }
    }

    fn evict_excess(&mut self) {
        while self.total_bytes > self.max_bytes || self.by_key.len() > self.max_items {
            let Some((_seq, oldest_key)) = self.lru.pop_first() else {
                break;
            };
            self.remove_key(&oldest_key);
        }
    }

    pub fn clear(&mut self) {
        self.by_key.clear();
        self.by_key.shrink_to_fit();
        self.sizes_by_file.clear();
        self.sizes_by_file.shrink_to_fit();
        self.lru.clear();
        self.total_bytes = 0;
    }

    /// Shrink RAM usage down to at most `keep_bytes` (evicting least recently used first).
    pub fn trim_to_bytes(&mut self, keep_bytes: u64) -> usize {
        let mut evicted = 0usize;
        while self.total_bytes > keep_bytes {
            let Some((_seq, oldest_key)) = self.lru.pop_first() else {
                break;
            };
            self.remove_key(&oldest_key);
            evicted += 1;
        }
        evicted
    }

    /// Remove cached RAM thumbnails whose source file lies under `root`.
    pub fn remove_under(&mut self, root: &Path) -> usize {
        let rule = root.to_string_lossy().into_owned();
        let victims: Vec<ThumbMemKey> = self
            .by_key
            .iter()
            .filter(|(_, e)| crate::cachepolicy::is_under(Path::new(&e.raw_path), &rule))
            .map(|(k, _)| k.clone())
            .collect();
        let n = victims.len();
        for k in victims {
            self.remove_key(&k);
        }
        n
    }

    /// Count cached RAM thumbnails and bytes under `root`.
    pub fn stats_under(&self, root: &Path) -> (usize, u64) {
        let rule = root.to_string_lossy().into_owned();
        let (mut count, mut bytes) = (0usize, 0u64);
        for e in self.by_key.values() {
            if crate::cachepolicy::is_under(Path::new(&e.raw_path), &rule) {
                count += 1;
                bytes = bytes.saturating_add(e.bytes.len() as u64);
            }
        }
        (count, bytes)
    }
}

#[cfg(test)]
#[path = "../../../tests/rust/fast-core/unit/thumbs.rs"]
mod tests;
