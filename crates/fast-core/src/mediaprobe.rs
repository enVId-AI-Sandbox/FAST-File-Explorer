//! Optional external media probing (`ffprobe`, `mediainfo`, or `ffmpeg`).
//!
//! When installed on `PATH`, these tools extract rich header-only video metadata
//! (codec, profile, HDR/color space, pixel format, bit depth, exact frame rate,
//! multi-track audio languages, subtitle tracks, chapters, container, rotation)
//! across far more containers than the pure-Rust header parsers, and enable
//! accurate percentage thumbnail seeking and single-frame PNG extraction.

use crate::media::{duration, Fact};
use crate::{CoreError, Result};
use parking_lot::RwLock;
use serde::Serialize;
use serde_json::Value;
use std::collections::HashMap;
use std::io::Read;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::Mutex;
use std::time::{Duration, Instant};

const MIN_PROBE_BYTES: u64 = 1024;
const MAX_CACHE_ENTRIES: usize = 2048;
const PROBE_TIMEOUT: Duration = Duration::from_secs(4);
const FRAME_TIMEOUT: Duration = Duration::from_secs(20);

/// Additional video container extensions supported when an external probe tool is present.
pub const EXTENDED_VIDEO_EXTS: &[&str] = &[
    "mp4", "m4v", "mov", "mkv", "webm", "avi", "wmv", "flv", "f4v", "mpg", "mpeg", "mpe", "vob",
    "ogv", "3gp", "3g2", "asf", "rm", "rmvb", "mxf", "m2ts", "mts", "ts", "divx", "dv", "wtv",
];

#[derive(Serialize, Clone, Debug, Default, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct MediaTools {
    pub ffprobe: bool,
    pub ffmpeg: bool,
    pub mediainfo: bool,
    pub preferred: Option<String>,
}

#[derive(Clone, Debug)]
struct DetectedPaths {
    ffprobe: Option<PathBuf>,
    ffmpeg: Option<PathBuf>,
    mediainfo: Option<PathBuf>,
}

#[derive(Clone, Debug)]
pub struct ProbeResult {
    pub facts: Vec<Fact>,
    pub duration_secs: Option<f64>,
    pub engine: &'static str,
}

type CacheKey = (PathBuf, u64, i64);
static PROBE_CACHE: Mutex<Option<HashMap<CacheKey, Option<ProbeResult>>>> = Mutex::new(None);
static TOOLS_CACHE: RwLock<Option<DetectedPaths>> = RwLock::new(None);

fn extra_tool_dirs() -> Vec<PathBuf> {
    let mut dirs = Vec::new();
    #[cfg(windows)]
    {
        let local = std::env::var_os("LOCALAPPDATA")
            .map(PathBuf::from)
            .or_else(dirs::data_local_dir);
        if let Some(local) = local {
            dirs.push(local.join(r"Microsoft\WinGet\Links"));
            dirs.push(local.join(r"Programs\ffmpeg\bin"));
        }
        if let Ok(profile) = std::env::var("USERPROFILE") {
            dirs.push(PathBuf::from(profile).join(r"scoop\shims"));
        }
        if let Ok(pd) = std::env::var("ProgramData") {
            dirs.push(PathBuf::from(pd).join(r"chocolatey\bin"));
        }
        dirs.push(PathBuf::from(r"C:\Program Files\MediaInfo"));
        dirs.push(PathBuf::from(r"C:\Program Files\ffmpeg\bin"));
    }
    #[cfg(target_os = "macos")]
    {
        dirs.push(PathBuf::from("/opt/homebrew/bin"));
        dirs.push(PathBuf::from("/usr/local/bin"));
    }
    #[cfg(all(unix, not(target_os = "macos"), not(target_os = "android"), not(target_os = "ios")))]
    {
        dirs.push(PathBuf::from("/usr/bin"));
        dirs.push(PathBuf::from("/usr/local/bin"));
    }
    dirs
}

#[cfg(windows)]
fn find_in_winget_packages(exe_lower: &str) -> Option<PathBuf> {
    let local = std::env::var_os("LOCALAPPDATA")
        .map(PathBuf::from)
        .or_else(dirs::data_local_dir)?;
    let pkgs = local.join(r"Microsoft\WinGet\Packages");
    let entries = std::fs::read_dir(&pkgs).ok()?;
    let mut stack: Vec<(PathBuf, usize)> = entries
        .filter_map(|e| e.ok())
        .map(|e| (e.path(), 0))
        .filter(|(p, _)| {
            let n = p.file_name().and_then(|s| s.to_str()).unwrap_or("").to_lowercase();
            (exe_lower.starts_with("ff") && n.contains("ffmpeg"))
                || (exe_lower.starts_with("mediainfo") && n.contains("mediainfo"))
        })
        .collect();
    while let Some((dir, depth)) = stack.pop() {
        let Ok(rd) = std::fs::read_dir(&dir) else { continue };
        for entry in rd.filter_map(|e| e.ok()) {
            let p = entry.path();
            if p.is_file() {
                if let Some(name) = p.file_name().and_then(|s| s.to_str()) {
                    if name.eq_ignore_ascii_case(exe_lower) {
                        return Some(p);
                    }
                }
            } else if p.is_dir() && depth < 3 {
                stack.push((p, depth + 1));
            }
        }
    }
    None
}

fn find_on_path(name: &str) -> Option<PathBuf> {
    let exe = if cfg!(windows) { format!("{name}.exe") } else { name.to_string() };
    if let Some(path_var) = std::env::var_os("PATH") {
        for dir in std::env::split_paths(&path_var) {
            let candidate = dir.join(&exe);
            if candidate.is_file() {
                return Some(candidate);
            }
        }
    }
    for dir in extra_tool_dirs() {
        let candidate = dir.join(&exe);
        if candidate.is_file() {
            return Some(candidate);
        }
    }
    #[cfg(windows)]
    if let Some(found) = find_in_winget_packages(&exe.to_lowercase()) {
        return Some(found);
    }
    None
}

fn scan_tools() -> DetectedPaths {
    DetectedPaths {
        ffprobe: find_on_path("ffprobe"),
        ffmpeg: find_on_path("ffmpeg"),
        mediainfo: find_on_path("mediainfo"),
    }
}

fn tool_paths() -> DetectedPaths {
    if let Some(cached) = TOOLS_CACHE.read().clone() {
        return cached;
    }
    let found = scan_tools();
    *TOOLS_CACHE.write() = Some(found.clone());
    found
}

fn status_from(t: &DetectedPaths) -> MediaTools {
    let preferred = if t.ffprobe.is_some() {
        Some("ffprobe".to_string())
    } else if t.mediainfo.is_some() {
        Some("mediainfo".to_string())
    } else if t.ffmpeg.is_some() {
        Some("ffmpeg".to_string())
    } else {
        None
    };
    MediaTools {
        ffprobe: t.ffprobe.is_some(),
        ffmpeg: t.ffmpeg.is_some(),
        mediainfo: t.mediainfo.is_some(),
        preferred,
    }
}

/// Report which external media inspection/frame tools are installed on `PATH` or standard folders.
pub fn detect_tools() -> MediaTools {
    status_from(&tool_paths())
}

/// Re-scan for installed media tools (e.g. right after installing one in-app) and clear stale probe entries.
pub fn refresh_tools() -> MediaTools {
    let found = scan_tools();
    *TOOLS_CACHE.write() = Some(found.clone());
    clear_cache();
    status_from(&found)
}

/// True when any external video metadata tool (`ffprobe`, `mediainfo`, or `ffmpeg`) is installed.
pub fn has_probe_tool() -> bool {
    let t = tool_paths();
    t.ffprobe.is_some() || t.mediainfo.is_some() || t.ffmpeg.is_some()
}

/// True when `ext` (lowercase, without leading dot) is a recognized extended video container.
pub fn is_extended_video_ext(ext: &str) -> bool {
    EXTENDED_VIDEO_EXTS.contains(&ext)
}

/// Drop all cached media probe results and release backing map memory.
pub fn clear_cache() {
    if let Ok(mut guard) = PROBE_CACHE.lock() {
        *guard = None;
    }
}

fn run_capture(mut cmd: Command, timeout: Duration) -> Option<(bool, Vec<u8>, Vec<u8>)> {
    crate::proc::quiet(&mut cmd);
    cmd.stdin(Stdio::null()).stdout(Stdio::piped()).stderr(Stdio::piped());
    let mut child = cmd.spawn().ok()?;
    let stdout = child.stdout.take();
    let stderr = child.stderr.take();
    let out_handle = std::thread::spawn(move || {
        let mut buf = Vec::new();
        if let Some(r) = stdout {
            let _ = r.take(2 * 1024 * 1024).read_to_end(&mut buf);
        }
        buf
    });
    let err_handle = std::thread::spawn(move || {
        let mut buf = Vec::new();
        if let Some(r) = stderr {
            let _ = r.take(512 * 1024).read_to_end(&mut buf);
        }
        buf
    });
    let deadline = Instant::now() + timeout;
    let status = loop {
        match child.try_wait() {
            Ok(Some(s)) => break Some(s),
            Ok(None) if Instant::now() < deadline => std::thread::sleep(Duration::from_millis(10)),
            _ => {
                let _ = child.kill();
                let _ = child.wait();
                break None;
            }
        }
    };
    let out = out_handle.join().unwrap_or_default();
    let err = err_handle.join().unwrap_or_default();
    status.map(|s| (s.success(), out, err))
}

fn push_fact(out: &mut Vec<Fact>, label: &str, value: impl Into<String>) {
    let v = value.into();
    let v = v.trim().trim_matches('"').trim().to_string();
    if !v.is_empty() && !out.iter().any(|f| f.label == label && f.value == v) {
        out.push(Fact { label: label.to_string(), value: v });
    }
}

fn format_bitrate(bps: u64) -> String {
    if bps == 0 {
        return String::new();
    }
    let kbps = bps / 1000;
    if kbps == 0 {
        return String::new();
    }
    if kbps >= 10_000 {
        format!("{:.1} Mbps", bps as f64 / 1_000_000.0)
    } else {
        format!("{kbps} kbps")
    }
}

fn parse_ratio(s: &str) -> Option<f64> {
    let s = s.trim();
    if let Some((a, b)) = s.split_once('/') {
        let num: f64 = a.trim().parse().ok()?;
        let den: f64 = b.trim().parse().ok()?;
        if den > 0.0 && num > 0.0 {
            let v = num / den;
            return (v.is_finite() && v > 0.0 && v <= 1000.0).then_some(v);
        }
        None
    } else {
        let v: f64 = s.parse().ok()?;
        (v.is_finite() && v > 0.0 && v <= 1000.0).then_some(v)
    }
}

fn friendly_container(raw: &str, ext: &str) -> String {
    let r = raw.to_lowercase();
    if r.contains("matroska") {
        if ext == "webm" || r == "webm" {
            "WebM".into()
        } else {
            "Matroska (MKV)".into()
        }
    } else if r.contains("mov,mp4") {
        match ext {
            "mov" => "QuickTime (MOV)".into(),
            "m4v" => "M4V".into(),
            "3gp" => "3GP".into(),
            "3g2" => "3G2".into(),
            _ => "MP4".into(),
        }
    } else if r.contains("mpegts") {
        "MPEG-TS".into()
    } else if r == "avi" {
        "AVI".into()
    } else if r == "flv" {
        "FLV".into()
    } else if r == "asf" {
        "WMV / ASF".into()
    } else if r == "ogg" {
        "Ogg".into()
    } else if r == "mxf" {
        "MXF".into()
    } else if r.contains("mpeg") {
        "MPEG".into()
    } else {
        raw.split(',').next().unwrap_or(raw).trim().to_uppercase()
    }
}

fn channels_label(ch: u64) -> String {
    match ch {
        0 => String::new(),
        1 => "Mono".into(),
        2 => "Stereo".into(),
        6 => "5.1".into(),
        8 => "7.1".into(),
        n => format!("{n} channels"),
    }
}

fn bit_depth_from(stream: &Value, pix_fmt: &str) -> Option<String> {
    if let Some(bits) = stream.get("bits_per_raw_sample").and_then(|v| {
        v.as_u64().or_else(|| v.as_str().and_then(|s| s.parse().ok()))
    }) {
        if matches!(bits, 8 | 10 | 12 | 14 | 16) {
            return Some(format!("{bits}-bit"));
        }
    }
    let pf = pix_fmt.to_lowercase();
    if pf.contains("16le") || pf.contains("16be") {
        Some("16-bit".into())
    } else if pf.contains("12le") || pf.contains("12be") {
        Some("12-bit".into())
    } else if pf.contains("10le") || pf.contains("10be") {
        Some("10-bit".into())
    } else if !pf.is_empty() && (pf.starts_with("yuv") || pf.starts_with("nv12")) {
        Some("8-bit".into())
    } else {
        None
    }
}

fn hdr_label(stream: &Value) -> Option<String> {
    let has_dovi = stream
        .get("side_data_list")
        .and_then(Value::as_array)
        .is_some_and(|list| {
            list.iter().any(|sd| {
                sd.get("side_data_type")
                    .and_then(Value::as_str)
                    .is_some_and(|t| t.to_lowercase().contains("dovi") || t.to_lowercase().contains("dolby vision"))
            })
        });
    let transfer = stream.get("color_transfer").and_then(Value::as_str).unwrap_or("").to_lowercase();
    let primaries = stream.get("color_primaries").and_then(Value::as_str).unwrap_or("").to_lowercase();
    let space = stream.get("color_space").and_then(Value::as_str).unwrap_or("").to_lowercase();

    if has_dovi {
        return Some(if transfer == "smpte2084" { "Dolby Vision / HDR10".into() } else { "Dolby Vision".into() });
    }
    if transfer == "smpte2084" {
        return Some("HDR10".into());
    }
    if transfer == "arib-std-b67" {
        return Some("HLG".into());
    }
    if primaries == "bt2020" || space.starts_with("bt2020") {
        return Some("BT.2020".into());
    }
    if !space.is_empty() && space != "unknown" {
        return Some(space);
    }
    None
}

fn rotation_deg(stream: &Value) -> Option<i64> {
    if let Some(rot) = stream
        .get("tags")
        .and_then(|t| t.get("rotate"))
        .and_then(|v| v.as_str().and_then(|s| s.parse::<i64>().ok()).or_else(|| v.as_i64()))
    {
        let norm = rot.rem_euclid(360);
        if norm != 0 {
            return Some(norm);
        }
    }
    if let Some(list) = stream.get("side_data_list").and_then(Value::as_array) {
        for sd in list {
            if let Some(rot) = sd.get("rotation").and_then(Value::as_f64) {
                let r = (rot.round() as i64).rem_euclid(360);
                if r != 0 {
                    return Some(r);
                }
            }
        }
    }
    None
}

/// Parse structured JSON emitted by `ffprobe -v quiet -print_format json -show_format -show_streams -show_chapters`.
pub fn parse_ffprobe_json(json: &str, ext: &str) -> Option<ProbeResult> {
    let root: Value = serde_json::from_str(json).ok()?;
    let format = root.get("format");
    let streams = root.get("streams").and_then(Value::as_array);
    let chapters = root.get("chapters").and_then(Value::as_array);

    let mut out = Vec::new();
    let mut duration_secs = format
        .and_then(|f| f.get("duration"))
        .and_then(|v| v.as_str().and_then(|s| s.parse::<f64>().ok()).or_else(|| v.as_f64()))
        .filter(|d| d.is_finite() && *d > 0.0);

    if let Some(secs) = duration_secs {
        push_fact(&mut out, "Length", duration(secs));
    }

    if let Some(fmt_name) = format.and_then(|f| f.get("format_name")).and_then(Value::as_str) {
        push_fact(&mut out, "Container", friendly_container(fmt_name, ext));
    }

    let mut audio_codecs: Vec<String> = Vec::new();
    let mut audio_langs: Vec<String> = Vec::new();
    let mut primary_audio_done = false;
    let mut primary_video_done = false;
    let mut sub_count = 0usize;
    let mut sub_langs: Vec<String> = Vec::new();

    if let Some(streams) = streams {
        for s in streams {
            let kind = s.get("codec_type").and_then(Value::as_str).unwrap_or("");
            match kind {
                "video" => {
                    // Ignore embedded cover art streams inside video containers.
                    let attached_pic = s
                        .get("disposition")
                        .and_then(|d| d.get("attached_pic"))
                        .and_then(Value::as_u64)
                        .unwrap_or(0)
                        == 1;
                    if primary_video_done || attached_pic {
                        continue;
                    }
                    primary_video_done = true;

                    if duration_secs.is_none() {
                        if let Some(secs) = s
                            .get("duration")
                            .and_then(|v| v.as_str().and_then(|t| t.parse::<f64>().ok()).or_else(|| v.as_f64()))
                            .filter(|d| d.is_finite() && *d > 0.0)
                        {
                            duration_secs = Some(secs);
                            push_fact(&mut out, "Length", duration(secs));
                        }
                    }

                    let w = s.get("width").and_then(Value::as_u64).unwrap_or(0);
                    let h = s.get("height").and_then(Value::as_u64).unwrap_or(0);
                    if w > 0 && h > 0 {
                        push_fact(&mut out, "Frame size", format!("{w} × {h}"));
                    }

                    let fps = s
                        .get("avg_frame_rate")
                        .and_then(Value::as_str)
                        .and_then(parse_ratio)
                        .or_else(|| s.get("r_frame_rate").and_then(Value::as_str).and_then(parse_ratio));
                    if let Some(fps) = fps {
                        push_fact(&mut out, "Frame rate", format!("{fps:.2} fps"));
                    }

                    if let Some(codec) = s.get("codec_name").and_then(Value::as_str) {
                        push_fact(&mut out, "Video codec", codec.to_lowercase());
                    }
                    if let Some(profile) = s.get("profile").and_then(Value::as_str) {
                        if !profile.eq_ignore_ascii_case("unknown") {
                            push_fact(&mut out, "Video profile", profile);
                        }
                    }
                    if let Some(vbr) = s
                        .get("bit_rate")
                        .and_then(|v| v.as_str().and_then(|t| t.parse::<u64>().ok()).or_else(|| v.as_u64()))
                    {
                        push_fact(&mut out, "Video bit rate", format_bitrate(vbr));
                    }
                    let pix_fmt = s.get("pix_fmt").and_then(Value::as_str).unwrap_or("");
                    if !pix_fmt.is_empty() {
                        push_fact(&mut out, "Pixel format", pix_fmt);
                    }
                    if let Some(bd) = bit_depth_from(s, pix_fmt) {
                        push_fact(&mut out, "Bit depth", bd);
                    }
                    if let Some(hdr) = hdr_label(s) {
                        push_fact(&mut out, "Color / HDR", hdr);
                    }
                    if let Some(rot) = rotation_deg(s) {
                        push_fact(&mut out, "Rotation", format!("{rot}°"));
                    }
                }
                "audio" => {
                    if let Some(codec) = s.get("codec_name").and_then(Value::as_str) {
                        let lc = codec.trim().to_lowercase();
                        if !lc.is_empty() && !audio_codecs.contains(&lc) {
                            audio_codecs.push(lc);
                        }
                    }
                    if let Some(lang) = s.get("tags").and_then(|t| t.get("language")).and_then(Value::as_str) {
                        let l = lang.trim().to_lowercase();
                        if !l.is_empty() && l != "und" && !audio_langs.contains(&l) {
                            audio_langs.push(l);
                        }
                    }
                    if !primary_audio_done {
                        primary_audio_done = true;
                        if let Some(sr) = s
                            .get("sample_rate")
                            .and_then(|v| v.as_str().and_then(|t| t.parse::<u64>().ok()).or_else(|| v.as_u64()))
                        {
                            if sr > 0 {
                                push_fact(&mut out, "Sample rate", format!("{:.1} kHz", sr as f64 / 1000.0));
                            }
                        }
                        if let Some(ch) = s.get("channels").and_then(Value::as_u64) {
                            push_fact(&mut out, "Channels", channels_label(ch));
                        }
                    }
                }
                "subtitle" => {
                    sub_count += 1;
                    if let Some(lang) = s.get("tags").and_then(|t| t.get("language")).and_then(Value::as_str) {
                        let l = lang.trim().to_lowercase();
                        if !l.is_empty() && l != "und" && !sub_langs.contains(&l) {
                            sub_langs.push(l);
                        }
                    }
                }
                _ => {}
            }
        }
    }

    if !audio_codecs.is_empty() {
        push_fact(&mut out, "Audio codec", audio_codecs.join(", "));
    }
    if !audio_langs.is_empty() {
        push_fact(&mut out, "Audio languages", audio_langs.join(", "));
    }
    if let Some(bps) = format
        .and_then(|f| f.get("bit_rate"))
        .and_then(|v| v.as_str().and_then(|t| t.parse::<u64>().ok()).or_else(|| v.as_u64()))
    {
        push_fact(&mut out, "Bit rate", format_bitrate(bps));
    }
    if sub_count > 0 {
        let desc = if sub_langs.is_empty() {
            if sub_count == 1 { "1 track".into() } else { format!("{sub_count} tracks") }
        } else {
            format!("{sub_count} ({})", sub_langs.join(", "))
        };
        push_fact(&mut out, "Subtitles", desc);
    }
    if let Some(ch) = chapters {
        if !ch.is_empty() {
            push_fact(&mut out, "Chapters", if ch.len() == 1 { "1 chapter".into() } else { format!("{} chapters", ch.len()) });
        }
    }

    if let Some(tags) = format.and_then(|f| f.get("tags")).and_then(Value::as_object) {
        let tag_ci = |k: &str| {
            tags.iter().find(|(tk, _)| tk.eq_ignore_ascii_case(k)).and_then(|(_, v)| v.as_str()).map(str::to_string)
        };
        if let Some(title) = tag_ci("title") {
            push_fact(&mut out, "Title", title);
        }
        if let Some(artist) = tag_ci("artist") {
            push_fact(&mut out, "Artist", artist);
        }
        if let Some(encoder) = tag_ci("encoder") {
            push_fact(&mut out, "Software", encoder);
        }
        if let Some(comment) = tag_ci("comment") {
            push_fact(&mut out, "Comment", comment);
        }
    }

    if out.is_empty() && duration_secs.is_none() {
        return None;
    }
    push_fact(&mut out, "Metadata engine", "ffprobe");
    Some(ProbeResult { facts: out, duration_secs, engine: "ffprobe" })
}

/// Parse structured JSON emitted by `mediainfo --Output=JSON <file>`.
pub fn parse_mediainfo_json(json: &str) -> Option<ProbeResult> {
    let root: Value = serde_json::from_str(json).ok()?;
    let tracks = root.get("media")?.get("track")?.as_array()?;
    let mut out = Vec::new();
    let mut duration_secs = None;
    let mut audio_codecs: Vec<String> = Vec::new();
    let mut sub_count = 0usize;

    for t in tracks {
        let kind = t.get("@type").and_then(Value::as_str).unwrap_or("");
        match kind {
            "General" => {
                if let Some(fmt) = t.get("Format").and_then(Value::as_str) {
                    push_fact(&mut out, "Container", fmt);
                }
                if let Some(d) = t.get("Duration").and_then(|v| v.as_str().and_then(|s| s.parse::<f64>().ok()).or_else(|| v.as_f64())) {
                    if d.is_finite() && d > 0.0 {
                        duration_secs = Some(d);
                        push_fact(&mut out, "Length", duration(d));
                    }
                }
                if let Some(br) = t.get("OverallBitRate").and_then(|v| v.as_str().and_then(|s| s.parse::<u64>().ok()).or_else(|| v.as_u64())) {
                    push_fact(&mut out, "Bit rate", format_bitrate(br));
                }
            }
            "Video" => {
                let w = t.get("Width").and_then(|v| v.as_str().and_then(|s| s.parse::<u64>().ok()).or_else(|| v.as_u64())).unwrap_or(0);
                let h = t.get("Height").and_then(|v| v.as_str().and_then(|s| s.parse::<u64>().ok()).or_else(|| v.as_u64())).unwrap_or(0);
                if w > 0 && h > 0 {
                    push_fact(&mut out, "Frame size", format!("{w} × {h}"));
                }
                if let Some(fps) = t.get("FrameRate").and_then(|v| v.as_str().and_then(|s| s.parse::<f64>().ok()).or_else(|| v.as_f64())) {
                    if fps.is_finite() && fps > 0.0 {
                        push_fact(&mut out, "Frame rate", format!("{fps:.2} fps"));
                    }
                }
                if let Some(fmt) = t.get("Format").and_then(Value::as_str) {
                    let lc = match fmt.to_lowercase().as_str() {
                        "avc" => "h264".into(),
                        "hevc" => "hevc".into(),
                        other => other.to_string(),
                    };
                    push_fact(&mut out, "Video codec", lc);
                }
                if let Some(prof) = t.get("Format_Profile").and_then(Value::as_str) {
                    push_fact(&mut out, "Video profile", prof);
                }
                if let Some(br) = t.get("BitRate").and_then(|v| v.as_str().and_then(|s| s.parse::<u64>().ok()).or_else(|| v.as_u64())) {
                    push_fact(&mut out, "Video bit rate", format_bitrate(br));
                }
                if let Some(bd) = t.get("BitDepth").and_then(|v| v.as_str().and_then(|s| s.parse::<u64>().ok()).or_else(|| v.as_u64())) {
                    push_fact(&mut out, "Bit depth", format!("{bd}-bit"));
                }
                if let Some(hdr) = t.get("HDR_Format").and_then(Value::as_str) {
                    push_fact(&mut out, "Color / HDR", hdr);
                }
            }
            "Audio" => {
                if let Some(fmt) = t.get("Format").and_then(Value::as_str) {
                    let lc = fmt.to_lowercase();
                    if !audio_codecs.contains(&lc) {
                        audio_codecs.push(lc);
                    }
                }
                if let Some(sr) = t.get("SamplingRate").and_then(|v| v.as_str().and_then(|s| s.parse::<u64>().ok()).or_else(|| v.as_u64())) {
                    push_fact(&mut out, "Sample rate", format!("{:.1} kHz", sr as f64 / 1000.0));
                }
                if let Some(ch) = t.get("Channels").and_then(|v| v.as_str().and_then(|s| s.parse::<u64>().ok()).or_else(|| v.as_u64())) {
                    push_fact(&mut out, "Channels", channels_label(ch));
                }
            }
            "Text" => {
                sub_count += 1;
            }
            _ => {}
        }
    }
    if !audio_codecs.is_empty() {
        push_fact(&mut out, "Audio codec", audio_codecs.join(", "));
    }
    if sub_count > 0 {
        push_fact(&mut out, "Subtitles", if sub_count == 1 { "1 track".into() } else { format!("{sub_count} tracks") });
    }
    if out.is_empty() && duration_secs.is_none() {
        return None;
    }
    push_fact(&mut out, "Metadata engine", "mediainfo");
    Some(ProbeResult { facts: out, duration_secs, engine: "mediainfo" })
}

/// Fallback parser for `ffmpeg -hide_banner -i <file>` stderr output when only `ffmpeg` is installed.
pub fn parse_ffmpeg_stderr(stderr: &str) -> Option<ProbeResult> {
    let mut out = Vec::new();
    let mut duration_secs = None;
    let mut audio_codecs: Vec<String> = Vec::new();

    for raw_line in stderr.lines() {
        let line = raw_line.trim();
        if let Some(rest) = line.strip_prefix("Duration:") {
            if let Some(time_part) = rest.split(',').next() {
                let parts: Vec<&str> = time_part.trim().split(':').collect();
                if parts.len() == 3 {
                    if let (Ok(h), Ok(m), Ok(s)) = (parts[0].parse::<f64>(), parts[1].parse::<f64>(), parts[2].parse::<f64>()) {
                        let secs = h * 3600.0 + m * 60.0 + s;
                        if secs.is_finite() && secs > 0.0 {
                            duration_secs = Some(secs);
                            push_fact(&mut out, "Length", duration(secs));
                        }
                    }
                }
            }
            if let Some(br_idx) = rest.find("bitrate:") {
                let br_text = rest[br_idx + 8..].trim();
                if !br_text.starts_with("N/A") {
                    push_fact(&mut out, "Bit rate", br_text);
                }
            }
        } else if line.contains("Video:") {
            let after = line.split("Video:").nth(1).unwrap_or("").trim();
            let parts: Vec<&str> = after.split(',').map(str::trim).collect();
            if let Some(codec_part) = parts.first() {
                let codec = codec_part.split_whitespace().next().unwrap_or("").to_lowercase();
                if !codec.is_empty() {
                    push_fact(&mut out, "Video codec", codec);
                }
            }
            for p in &parts {
                let tok = p.split_whitespace().next().unwrap_or("");
                if let Some((ws, hs)) = tok.split_once('x') {
                    if let (Ok(w), Ok(h)) = (ws.parse::<u32>(), hs.parse::<u32>()) {
                        if w >= 16 && h >= 16 {
                            push_fact(&mut out, "Frame size", format!("{w} × {h}"));
                        }
                    }
                }
                if let Some(fps_str) = p.strip_suffix("fps") {
                    if let Ok(fps) = fps_str.trim().parse::<f64>() {
                        if fps.is_finite() && fps > 0.0 && fps <= 1000.0 {
                            push_fact(&mut out, "Frame rate", format!("{fps:.2} fps"));
                        }
                    }
                }
            }
        } else if line.contains("Audio:") {
            let after = line.split("Audio:").nth(1).unwrap_or("").trim();
            let parts: Vec<&str> = after.split(',').map(str::trim).collect();
            if let Some(codec_part) = parts.first() {
                let codec = codec_part.split_whitespace().next().unwrap_or("").to_lowercase();
                if !codec.is_empty() && !audio_codecs.contains(&codec) {
                    audio_codecs.push(codec);
                }
            }
            for p in &parts {
                if let Some(hz_str) = p.strip_suffix("Hz") {
                    if let Ok(hz) = hz_str.trim().parse::<u64>() {
                        if hz > 0 {
                            push_fact(&mut out, "Sample rate", format!("{:.1} kHz", hz as f64 / 1000.0));
                        }
                    }
                }
                if p.eq_ignore_ascii_case("mono") {
                    push_fact(&mut out, "Channels", "Mono");
                } else if p.eq_ignore_ascii_case("stereo") {
                    push_fact(&mut out, "Channels", "Stereo");
                }
            }
        }
    }
    if !audio_codecs.is_empty() {
        push_fact(&mut out, "Audio codec", audio_codecs.join(", "));
    }
    if out.is_empty() && duration_secs.is_none() {
        return None;
    }
    push_fact(&mut out, "Metadata engine", "ffmpeg");
    Some(ProbeResult { facts: out, duration_secs, engine: "ffmpeg" })
}

/// Probe a video file using the best installed tool (`ffprobe` → `mediainfo` → `ffmpeg`).
/// Skips files smaller than 1 KB (test stubs / empty files) and caches results by `(path, len, mtime)`.
pub fn probe_video(path: &Path) -> Option<ProbeResult> {
    if !has_probe_tool() {
        return None;
    }
    let meta = std::fs::metadata(path).ok()?;
    if !meta.is_file() || meta.len() < MIN_PROBE_BYTES {
        return None;
    }
    let mtime = crate::to_millis(meta.modified()).unwrap_or(0);
    let key = (path.to_path_buf(), meta.len(), mtime);
    if let Ok(guard) = PROBE_CACHE.lock() {
        if let Some(hit) = guard.as_ref().and_then(|m| m.get(&key)) {
            return hit.clone();
        }
    }

    let ext = path.extension().map(|e| e.to_string_lossy().to_lowercase()).unwrap_or_default();
    let tools = tool_paths();
    let result = tools
        .ffprobe
        .as_ref()
        .and_then(|bin| {
            let mut cmd = Command::new(bin);
            cmd.args([
                "-v",
                "quiet",
                "-print_format",
                "json",
                "-show_format",
                "-show_streams",
                "-show_chapters",
                "-probesize",
                "524288",
                "-analyzeduration",
                "1000000",
            ])
            .arg(path);
            let (ok, stdout, _) = run_capture(cmd, PROBE_TIMEOUT)?;
            if !ok || stdout.is_empty() {
                return None;
            }
            parse_ffprobe_json(&String::from_utf8_lossy(&stdout), &ext)
        })
        .or_else(|| {
            tools.mediainfo.as_ref().and_then(|bin| {
                let mut cmd = Command::new(bin);
                cmd.args(["--Output=JSON"]).arg(path);
                let (ok, stdout, _) = run_capture(cmd, PROBE_TIMEOUT)?;
                if !ok || stdout.is_empty() {
                    return None;
                }
                parse_mediainfo_json(&String::from_utf8_lossy(&stdout))
            })
        })
        .or_else(|| {
            tools.ffmpeg.as_ref().and_then(|bin| {
                let mut cmd = Command::new(bin);
                cmd.args(["-hide_banner", "-i"]).arg(path);
                let (_, _, stderr) = run_capture(cmd, PROBE_TIMEOUT)?;
                parse_ffmpeg_stderr(&String::from_utf8_lossy(&stderr))
            })
        });

    if let Ok(mut guard) = PROBE_CACHE.lock() {
        let map = guard.get_or_insert_with(HashMap::new);
        if map.len() >= MAX_CACHE_ENTRIES {
            map.clear();
        }
        map.insert(key, result.clone());
    }
    result
}

/// Fast cached lookup of a video's duration in seconds (used for accurate thumbnail percentage seeking).
pub fn video_duration_secs(path: &Path) -> Option<f64> {
    probe_video(path).and_then(|r| r.duration_secs)
}

/// Choose a non-overwriting sibling PNG path (`clip_frame.png`, `clip_frame (2).png`, …).
pub fn next_frame_path(video: &Path) -> Result<PathBuf> {
    let parent = video.parent().ok_or_else(|| CoreError::Invalid("cannot determine parent folder".into()))?;
    let stem = video.file_stem().map(|s| s.to_string_lossy().into_owned()).unwrap_or_else(|| "frame".into());
    let first = parent.join(format!("{stem}_frame.png"));
    if !first.exists() {
        return Ok(first);
    }
    for i in 2..=9999 {
        let candidate = parent.join(format!("{stem}_frame ({i}).png"));
        if !candidate.exists() {
            return Ok(candidate);
        }
    }
    Err(CoreError::Invalid("too many frame files in this folder".into()))
}

/// Extract a single full-resolution PNG frame at `percent` (0..=95) of the video's duration using `ffmpeg`.
pub fn extract_frame(path: &Path, out_path: Option<&Path>, percent: u8) -> Result<PathBuf> {
    let tools = tool_paths();
    let Some(ffmpeg) = tools.ffmpeg.as_ref() else {
        return Err(CoreError::Unsupported("ffmpeg is not installed"));
    };
    let dest = match out_path {
        Some(p) => p.to_path_buf(),
        None => next_frame_path(path)?,
    };
    let pct = f64::from(percent.min(95)) / 100.0;
    let mut seeks: Vec<String> = Vec::new();
    if let Some(secs) = video_duration_secs(path) {
        if secs.is_finite() && secs > 0.2 {
            seeks.push(format!("{:.2}", (secs * pct).clamp(0.0, (secs - 0.1).max(0.0))));
        }
    }
    seeks.push("2".into());
    seeks.push("0".into());

    for seek in seeks {
        let mut cmd = Command::new(ffmpeg);
        cmd.args(["-v", "error", "-y", "-ss", &seek, "-i"]).arg(path).args(["-frames:v", "1"]).arg(&dest);
        if let Some((ok, _, _)) = run_capture(cmd, FRAME_TIMEOUT) {
            if ok && std::fs::metadata(&dest).is_ok_and(|m| m.len() > 0) {
                return Ok(dest);
            }
        }
    }
    let _ = std::fs::remove_file(&dest);
    Err(CoreError::Invalid("ffmpeg could not extract a frame from this video".into()))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_rich_ffprobe_json_with_hdr_audio_subtitles_and_chapters() {
        let sample = r#"{
            "streams": [
                {
                    "codec_type": "video",
                    "codec_name": "hevc",
                    "profile": "Main 10",
                    "width": 3840,
                    "height": 2160,
                    "pix_fmt": "yuv420p10le",
                    "color_space": "bt2020nc",
                    "color_transfer": "smpte2084",
                    "color_primaries": "bt2020",
                    "avg_frame_rate": "24000/1001",
                    "bit_rate": "25000000",
                    "side_data_list": [{ "side_data_type": "DOVI configuration record" }]
                },
                {
                    "codec_type": "audio",
                    "codec_name": "eac3",
                    "sample_rate": "48000",
                    "channels": 6,
                    "tags": { "language": "eng" }
                },
                {
                    "codec_type": "audio",
                    "codec_name": "aac",
                    "sample_rate": "48000",
                    "channels": 2,
                    "tags": { "language": "jpn" }
                },
                {
                    "codec_type": "subtitle",
                    "codec_name": "subrip",
                    "tags": { "language": "eng" }
                },
                {
                    "codec_type": "subtitle",
                    "codec_name": "subrip",
                    "tags": { "language": "spa" }
                }
            ],
            "chapters": [{ "id": 0 }, { "id": 1 }, { "id": 2 }],
            "format": {
                "format_name": "matroska,webm",
                "duration": "125.4",
                "bit_rate": "26500000",
                "tags": { "title": "Sample HDR", "encoder": "Lavf60" }
            }
        }"#;

        let res = parse_ffprobe_json(sample, "mkv").expect("valid ffprobe json");
        let get = |l: &str| res.facts.iter().find(|f| f.label == l).map(|f| f.value.as_str());
        assert_eq!(res.engine, "ffprobe");
        assert_eq!(get("Container"), Some("Matroska (MKV)"));
        assert_eq!(get("Length"), Some("2:05"));
        assert_eq!(get("Frame size"), Some("3840 × 2160"));
        assert_eq!(get("Frame rate"), Some("23.98 fps"));
        assert_eq!(get("Video codec"), Some("hevc"));
        assert_eq!(get("Video profile"), Some("Main 10"));
        assert_eq!(get("Pixel format"), Some("yuv420p10le"));
        assert_eq!(get("Bit depth"), Some("10-bit"));
        assert_eq!(get("Color / HDR"), Some("Dolby Vision / HDR10"));
        assert_eq!(get("Audio codec"), Some("eac3, aac"));
        assert_eq!(get("Audio languages"), Some("eng, jpn"));
        assert_eq!(get("Channels"), Some("5.1"));
        assert_eq!(get("Sample rate"), Some("48.0 kHz"));
        assert_eq!(get("Subtitles"), Some("2 (eng, spa)"));
        assert_eq!(get("Chapters"), Some("3 chapters"));
        assert_eq!(get("Bit rate"), Some("26.5 Mbps"));
        assert_eq!(get("Title"), Some("Sample HDR"));
        assert_eq!(get("Metadata engine"), Some("ffprobe"));
    }

    #[test]
    fn parses_mediainfo_json() {
        let sample = r#"{
            "media": {
                "track": [
                    { "@type": "General", "Format": "MPEG-4", "Duration": "75.2", "OverallBitRate": "4500000" },
                    { "@type": "Video", "Format": "AVC", "Format_Profile": "High@L4.1", "Width": "1920", "Height": "1080", "FrameRate": "60.000", "BitDepth": "8" },
                    { "@type": "Audio", "Format": "AAC", "SamplingRate": "48000", "Channels": "2" },
                    { "@type": "Text" }
                ]
            }
        }"#;
        let res = parse_mediainfo_json(sample).expect("valid mediainfo json");
        let get = |l: &str| res.facts.iter().find(|f| f.label == l).map(|f| f.value.as_str());
        assert_eq!(get("Container"), Some("MPEG-4"));
        assert_eq!(get("Length"), Some("1:15"));
        assert_eq!(get("Video codec"), Some("h264"));
        assert_eq!(get("Video profile"), Some("High@L4.1"));
        assert_eq!(get("Frame size"), Some("1920 × 1080"));
        assert_eq!(get("Frame rate"), Some("60.00 fps"));
        assert_eq!(get("Audio codec"), Some("aac"));
        assert_eq!(get("Subtitles"), Some("1 track"));
    }

    #[test]
    fn parses_ffmpeg_stderr_fallback() {
        let sample = "\
Input #0, matroska,webm, from 'clip.mkv':
  Duration: 00:01:30.50, start: 0.000000, bitrate: 3200 kb/s
  Stream #0:0: Video: vp9 (Profile 0), yuv420p(tv), 1280x720, 30 fps, 30 tbr
  Stream #0:1(eng): Audio: opus, 48000 Hz, stereo, fltp
";
        let res = parse_ffmpeg_stderr(sample).expect("valid ffmpeg stderr");
        let get = |l: &str| res.facts.iter().find(|f| f.label == l).map(|f| f.value.as_str());
        assert_eq!(get("Length"), Some("1:31"));
        assert_eq!(get("Video codec"), Some("vp9"));
        assert_eq!(get("Frame size"), Some("1280 × 720"));
        assert_eq!(get("Frame rate"), Some("30.00 fps"));
        assert_eq!(get("Audio codec"), Some("opus"));
        assert_eq!(get("Sample rate"), Some("48.0 kHz"));
        assert_eq!(get("Channels"), Some("Stereo"));
        assert_eq!(get("Metadata engine"), Some("ffmpeg"));
    }

    #[test]
    fn probe_and_extract_frame_work_when_ffmpeg_is_installed() {
        let tools = detect_tools();
        if !tools.ffmpeg {
            eprintln!("ffmpeg not installed; skipping");
            return;
        }
        let tmp = tempfile::tempdir().unwrap();
        let mkv = tmp.path().join("sample.mkv");
        let mut make = Command::new("ffmpeg");
        make.args(["-y", "-loglevel", "error", "-f", "lavfi", "-i", "testsrc=size=320x240:rate=25:duration=2", "-f", "lavfi", "-i", "sine=frequency=440:duration=2", "-c:v", "libx264", "-pix_fmt", "yuv420p", "-c:a", "aac"]).arg(&mkv);
        crate::proc::quiet(&mut make);
        if !make.status().is_ok_and(|s| s.success()) {
            return;
        }
        let res = probe_video(&mkv).expect("probe result");
        let get = |l: &str| res.facts.iter().find(|f| f.label == l).map(|f| f.value.as_str());
        assert_eq!(get("Frame size"), Some("320 × 240"));
        assert_eq!(get("Video codec"), Some("h264"));
        assert_eq!(get("Audio codec"), Some("aac"));
        assert!(res.duration_secs.is_some_and(|d| (d - 2.0).abs() < 0.3));

        let png = extract_frame(&mkv, None, 50).expect("extracted png");
        assert!(png.exists() && std::fs::metadata(&png).unwrap().len() > 0);
        clear_cache();
        assert!(PROBE_CACHE.lock().unwrap().is_none());
    }
}
