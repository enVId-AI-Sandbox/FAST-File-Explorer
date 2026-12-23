//! What a photo, song or video says about itself: camera and exposure for
//! pictures, tags and length for audio, size and length for video. Only the
//! file's header is read, never the whole file, so it is cheap enough to run
//! every time a file is selected.

use serde::{Deserialize, Serialize};
use std::fs::File;
use std::io::{BufReader, Read};
use std::path::Path;

#[derive(Serialize, Deserialize, Clone, Debug, PartialEq, Eq)]
pub struct Fact {
    pub label: String,
    pub value: String,
}

fn fact(label: &str, value: impl Into<String>) -> Option<Fact> {
    let value = value.into();
    let value = value.trim().trim_matches('"').trim().to_string();
    (!value.is_empty()).then(|| Fact { label: label.into(), value })
}

const IMAGE: &[&str] = &["jpg", "jpeg", "tif", "tiff", "png", "webp", "heic", "heif", "avif"];
const AUDIO: &[&str] = &["mp3", "flac", "ogg", "oga", "opus", "m4a", "aac", "wav", "wv", "ape", "aiff", "aif", "mpc"];
const VIDEO: &[&str] = &["mp4", "m4v", "mov", "mkv", "webm", "avi"];

fn dedupe_facts(facts: impl IntoIterator<Item = Option<Fact>>) -> Vec<Fact> {
    let mut out: Vec<Fact> = Vec::new();
    for item in facts.into_iter().flatten() {
        if !out.iter().any(|existing| existing.label == item.label && existing.value == item.value) {
            out.push(item);
        }
    }
    out
}

/// The facts a file holds about itself, in the order worth showing. Empty for
/// anything that is not a recognized media file or that cannot be read.
pub fn read(path: &Path) -> Vec<Fact> {
    let ext = path.extension().map(|e| e.to_string_lossy().to_lowercase()).unwrap_or_default();
    let facts = if IMAGE.contains(&ext.as_str()) {
        exif_facts(path)
    } else if AUDIO.contains(&ext.as_str()) {
        audio_facts(path)
    } else if VIDEO.contains(&ext.as_str())
        || (crate::mediaprobe::has_probe_tool()
            && crate::mediaprobe::is_extended_video_ext(&ext)
            && (!matches!(ext.as_str(), "ts" | "mts") || crate::sniff::is_video(path)))
    {
        video_facts(path)
    } else {
        Vec::new()
    };
    dedupe_facts(facts)
}

fn exif_facts(path: &Path) -> Vec<Option<Fact>> {
    use exif::{In, Reader, Tag, Value};
    let Ok(file) = File::open(path) else { return Vec::new() };
    let Ok(exif) = Reader::new().read_from_container(&mut BufReader::new(file)) else { return Vec::new() };
    let text = |tag: Tag| exif.get_field(tag, In::PRIMARY).map(|f| f.display_value().with_unit(&exif).to_string());
    let ascii = |tag: Tag| {
        exif.get_field(tag, In::PRIMARY).and_then(|f| match &f.value {
            Value::Ascii(v) => v.first().map(|b| String::from_utf8_lossy(b).trim_end_matches('\0').to_string()),
            _ => None,
        })
    };

    let make = ascii(Tag::Make).unwrap_or_default();
    let model = ascii(Tag::Model).unwrap_or_default();
    // Many cameras repeat the maker in the model ("Canon" + "Canon EOS R5").
    let camera = if !make.is_empty() && model.to_lowercase().starts_with(&make.to_lowercase()) { model.clone() } else { format!("{make} {model}") };

    let taken = ascii(Tag::DateTimeOriginal).or_else(|| ascii(Tag::DateTime)).map(|d| nice_date(&d));
    let exposure = text(Tag::ExposureTime);
    let aperture = text(Tag::FNumber);
    let iso = text(Tag::PhotographicSensitivity);
    let focal = text(Tag::FocalLength);

    vec![
        fact("Camera", camera),
        fact("Camera maker", make.clone()),
        fact("Lens", ascii(Tag::LensModel).unwrap_or_default()),
        fact("Taken", taken.unwrap_or_default()),
        fact("Exposure", exposure.unwrap_or_default()),
        fact("Aperture", aperture.unwrap_or_default()),
        fact("ISO", iso.unwrap_or_default()),
        fact("Focal length", focal.unwrap_or_default()),
        fact("Flash", text(Tag::Flash).unwrap_or_default()),
        fact("Orientation", text(Tag::Orientation).filter(|o| !o.contains("row 0 at top")).unwrap_or_default()),
        fact("Software", ascii(Tag::Software).unwrap_or_default()),
        fact("Location", gps(&exif).unwrap_or_default()),
        fact("Altitude", text(Tag::GPSAltitude).unwrap_or_default()),
        fact("White balance", text(Tag::WhiteBalance).unwrap_or_default()),
        fact("Metering", text(Tag::MeteringMode).unwrap_or_default()),
        fact("Exposure program", text(Tag::ExposureProgram).unwrap_or_default()),
        fact("Exposure bias", text(Tag::ExposureBiasValue).unwrap_or_default()),
        fact("Color space", text(Tag::ColorSpace).unwrap_or_default()),
        fact("Resolution", text(Tag::XResolution).unwrap_or_default()),
        fact("Photographer", ascii(Tag::Artist).unwrap_or_default()),
        fact("Copyright", ascii(Tag::Copyright).unwrap_or_default()),
        fact("Description", ascii(Tag::ImageDescription).unwrap_or_default()),
    ]
}

/// "2024:05:09 14:03:22" -> "2024-05-09 14:03:22"
fn nice_date(raw: &str) -> String {
    let raw = raw.trim().trim_end_matches('\0');
    match raw.split_once(' ') {
        Some((d, t)) if d.len() == 10 => format!("{} {}", d.replace(':', "-"), t),
        _ => raw.to_string(),
    }
}

fn gps(exif: &exif::Exif) -> Option<String> {
    use exif::{In, Tag, Value};
    let degrees = |tag: Tag, reference: Tag| -> Option<f64> {
        let f = exif.get_field(tag, In::PRIMARY)?;
        let Value::Rational(v) = &f.value else { return None };
        if v.len() < 3 || v.iter().any(|r| r.denom == 0) {
            return None;
        }
        let value = v[0].to_f64() + v[1].to_f64() / 60.0 + v[2].to_f64() / 3600.0;
        let r = exif.get_field(reference, In::PRIMARY).map(|f| f.display_value().to_string()).unwrap_or_default();
        Some(if r.contains('S') || r.contains('W') { -value } else { value })
    };
    let lat = degrees(Tag::GPSLatitude, Tag::GPSLatitudeRef)?;
    let lon = degrees(Tag::GPSLongitude, Tag::GPSLongitudeRef)?;
    Some(format!("{:.5}° {}, {:.5}° {}", lat.abs(), if lat < 0.0 { "S" } else { "N" }, lon.abs(), if lon < 0.0 { "W" } else { "E" }))
}

fn audio_facts(path: &Path) -> Vec<Option<Fact>> {
    use lofty::file::{AudioFile, TaggedFileExt};
    use lofty::prelude::*;
    let Ok(tagged) = lofty::read_from_path(path) else { return Vec::new() };
    let props = tagged.properties();
    let mut out = Vec::new();
    if let Some(tag) = tagged.primary_tag().or_else(|| tagged.first_tag()) {
        out.push(fact("Title", tag.title().map(|s| s.to_string()).unwrap_or_default()));
        out.push(fact("Artist", tag.artist().map(|s| s.to_string()).unwrap_or_default()));
        out.push(fact("Album", tag.album().map(|s| s.to_string()).unwrap_or_default()));
        out.push(fact("Year", tag.date().map(|d| d.year.to_string()).unwrap_or_default()));
        out.push(fact(
            "Track",
            match (tag.track(), tag.track_total()) {
                (Some(n), Some(t)) => format!("{n} of {t}"),
                (Some(n), None) => n.to_string(),
                _ => String::new(),
            },
        ));
        out.push(fact("Genre", tag.genre().map(|s| s.to_string()).unwrap_or_default()));
        out.push(fact("Album artist", tag.get_string(ItemKey::AlbumArtist).unwrap_or_default()));
        out.push(fact("Composer", tag.get_string(ItemKey::Composer).unwrap_or_default()));
        out.push(fact(
            "Disc",
            match (tag.disk(), tag.disk_total()) {
                (Some(n), Some(t)) => format!("{n} of {t}"),
                (Some(n), None) => n.to_string(),
                _ => String::new(),
            },
        ));
        out.push(fact("BPM", tag.get_string(ItemKey::IntegerBpm).or_else(|| tag.get_string(ItemKey::Bpm)).unwrap_or_default()));
        out.push(fact("Publisher", tag.get_string(ItemKey::Publisher).unwrap_or_default()));
        out.push(fact("Copyright", tag.get_string(ItemKey::CopyrightMessage).unwrap_or_default()));
        out.push(fact("Comment", tag.comment().map(|s| s.to_string()).unwrap_or_default()));
    }
    out.push(fact("Length", duration(props.duration().as_secs_f64())));
    out.push(fact("Bit rate", props.audio_bitrate().map(|b| format!("{b} kbps")).unwrap_or_default()));
    out.push(fact("Sample rate", props.sample_rate().map(|r| format!("{:.1} kHz", r as f64 / 1000.0)).unwrap_or_default()));
    out.push(fact("Bit depth", props.bit_depth().map(|b| format!("{b}-bit")).unwrap_or_default()));
    out.push(fact(
        "Channels",
        match props.channels() {
            Some(1) => "Mono".to_string(),
            Some(2) => "Stereo".to_string(),
            Some(n) => format!("{n} channels"),
            None => String::new(),
        },
    ));
    out
}

fn video_facts(path: &Path) -> Vec<Option<Fact>> {
    if let Some(probed) = crate::mediaprobe::probe_video(path) {
        let mut out: Vec<Option<Fact>> = probed.facts.into_iter().map(Some).collect();
        // Keep native fallback facts only for labels the external probe didn't supply.
        let need_fallback = !["Frame size", "Length", "Video codec"]
            .iter()
            .all(|l| out.iter().flatten().any(|f| f.label == *l));
        if need_fallback {
            for f in native_video_facts(path).into_iter().flatten() {
                if !out.iter().flatten().any(|e| e.label == f.label) {
                    out.push(Some(f));
                }
            }
        }
        return out;
    }
    native_video_facts(path)
}

fn native_video_facts(path: &Path) -> Vec<Option<Fact>> {
    let ext = path.extension().map(|e| e.to_string_lossy().to_lowercase()).unwrap_or_default();
    if ext == "mkv" || ext == "webm" {
        return mkv_facts(path);
    }
    if ext == "avi" {
        return avi_facts(path);
    }
    let Ok(file) = File::open(path) else { return Vec::new() };
    let Ok(size) = file.metadata().map(|m| m.len()) else { return Vec::new() };
    let Ok(mp4) = mp4::Mp4Reader::read_header(BufReader::new(file), size) else { return Vec::new() };
    let mut out = vec![fact("Length", duration(mp4.duration().as_secs_f64()))];
    let mut audio_codecs: Vec<String> = Vec::new();
    for track in mp4.tracks().values() {
        match track.track_type() {
            Ok(mp4::TrackType::Video) => {
                out.push(fact("Frame size", format!("{} × {}", track.width(), track.height())));
                out.push(fact("Frame rate", format!("{:.2} fps", track.frame_rate())));
                out.push(fact("Video codec", track.media_type().map(|m| m.to_string()).unwrap_or_default()));
                out.push(fact("Video bit rate", format!("{} kbps", track.bitrate() / 1000)).filter(|f| f.value != "0 kbps"));
            }
            Ok(mp4::TrackType::Audio) => {
                if let Ok(mt) = track.media_type() {
                    let codec = mt.to_string().trim().to_string();
                    if !codec.is_empty() && !audio_codecs.contains(&codec) {
                        audio_codecs.push(codec);
                    }
                }
            }
            _ => {}
        }
    }
    if !audio_codecs.is_empty() {
        out.push(fact("Audio codec", audio_codecs.join(", ")));
    }
    out
}

/// Reads video pixel dimensions from an AVI `avih` main header without scanning frames.
fn avi_facts(path: &Path) -> Vec<Option<Fact>> {
    let Ok(mut file) = File::open(path) else { return Vec::new() };
    let mut buf = vec![0u8; 4096];
    let n = file.read(&mut buf).unwrap_or(0);
    let buf = &buf[..n];
    if buf.len() < 64 || &buf[0..4] != b"RIFF" || &buf[8..12] != b"AVI " {
        return Vec::new();
    }
    let Some(pos) = buf.windows(4).position(|w| w == b"avih") else {
        return Vec::new();
    };
    // `avih` header: 4-byte id, 4-byte chunk size, then microsecPerFrame(0), ..., width(32), height(36).
    let d = pos + 8;
    if d + 40 > buf.len() {
        return Vec::new();
    }
    let us_per_frame = u32::from_le_bytes(buf[d..d + 4].try_into().unwrap_or([0; 4]));
    let total_frames = u32::from_le_bytes(buf[d + 16..d + 20].try_into().unwrap_or([0; 4]));
    let w = u32::from_le_bytes(buf[d + 32..d + 36].try_into().unwrap_or([0; 4]));
    let h = u32::from_le_bytes(buf[d + 36..d + 40].try_into().unwrap_or([0; 4]));
    let mut out = Vec::new();
    if us_per_frame > 0 {
        let fps = 1_000_000.0 / f64::from(us_per_frame);
        out.push(fact("Frame rate", format!("{fps:.2} fps")));
        if total_frames > 0 {
            out.push(fact("Length", duration(f64::from(total_frames) / fps)));
        }
    }
    if w > 0 && h > 0 {
        out.push(fact("Frame size", format!("{w} × {h}")));
    }
    out
}

/// Reads video pixel dimensions (`PixelWidth` 0xB0, `PixelHeight` 0xBA) from a Matroska/WebM header.
fn mkv_facts(path: &Path) -> Vec<Option<Fact>> {
    let Ok(mut file) = File::open(path) else { return Vec::new() };
    let mut buf = vec![0u8; 64 * 1024];
    let n = file.read(&mut buf).unwrap_or(0);
    let buf = &buf[..n];
    // EBML header magic 0x1A 0x45 0xDF 0xA3
    if buf.len() < 32 || buf[0..4] != [0x1A, 0x45, 0xDF, 0xA3] {
        return Vec::new();
    }
    fn read_ebml_uint_tag(buf: &[u8], tag: u8) -> Option<u32> {
        // Tracks Video element (`0xE0`): child uint elements `tag` followed by EBML VINT length (0x81..0x84).
        let video_pos = buf.windows(2).position(|w| w[0] == 0xE0 && (w[1] & 0x80) != 0)?;
        let search = &buf[video_pos..buf.len().min(video_pos + 128)];
        for i in 0..search.len().saturating_sub(2) {
            if search[i] == tag {
                let sz = search[i + 1];
                if (0x81..=0x84).contains(&sz) {
                    let len = (sz & 0x7f) as usize;
                    if i + 2 + len <= search.len() {
                        let mut val = 0u32;
                        for &b in &search[i + 2..i + 2 + len] {
                            val = (val << 8) | u32::from(b);
                        }
                        if val > 0 && val <= 32768 {
                            return Some(val);
                        }
                    }
                }
            }
        }
        None
    }
    match (read_ebml_uint_tag(buf, 0xB0), read_ebml_uint_tag(buf, 0xBA)) {
        (Some(w), Some(h)) => vec![fact("Frame size", format!("{w} × {h}"))],
        _ => Vec::new(),
    }
}

/// 3725 s -> "1:02:05", 75 s -> "1:15", 0 -> nothing.
pub fn duration(seconds: f64) -> String {
    if !seconds.is_finite() || seconds < 0.5 {
        return String::new();
    }
    let total = seconds.round() as u64;
    let (h, m, s) = (total / 3600, (total / 60) % 60, total % 60);
    if h > 0 {
        format!("{h}:{m:02}:{s:02}")
    } else {
        format!("{m}:{s:02}")
    }
}

#[cfg(test)]
#[path = "../../../tests/rust/fast-core/unit/media.rs"]
mod tests;
