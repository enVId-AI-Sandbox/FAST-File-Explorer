use super::*;
use std::process::Command;

#[test]
fn durations_read_naturally() {
    assert_eq!(duration(75.0), "1:15");
    assert_eq!(duration(3725.0), "1:02:05");
    assert_eq!(duration(0.0), "");
    assert_eq!(duration(f64::NAN), "");
    assert_eq!(duration(59.6), "1:00");
}

#[test]
fn exif_dates_are_made_readable() {
    assert_eq!(nice_date("2024:05:09 14:03:22"), "2024-05-09 14:03:22");
    assert_eq!(nice_date("unknown"), "unknown");
}

#[test]
fn unknown_and_unreadable_files_give_nothing() {
    let tmp = tempfile::tempdir().unwrap();
    let txt = tmp.path().join("a.txt");
    std::fs::write(&txt, b"hello").unwrap();
    assert!(read(&txt).is_empty());
    let fake = tmp.path().join("fake.jpg");
    std::fs::write(&fake, b"not a jpeg").unwrap();
    assert!(read(&fake).is_empty());
    let fake = tmp.path().join("fake.mp3");
    std::fs::write(&fake, b"not an mp3").unwrap();
    assert!(read(&fake).is_empty());
    assert!(read(&tmp.path().join("missing.mp4")).is_empty());
}

/// A tiny TIFF with Make, Model and a GPS position, the layout every EXIF block uses.
fn tiff_with_camera() -> Vec<u8> {
    fn entry(tag: u16, kind: u16, count: u32, value: u32) -> Vec<u8> {
        let mut e = Vec::new();
        e.extend(tag.to_le_bytes());
        e.extend(kind.to_le_bytes());
        e.extend(count.to_le_bytes());
        e.extend(value.to_le_bytes());
        e
    }
    let make = b"Canon\0";
    let model = b"Canon EOS R5\0";
    // Layout: header (8) + IFD0 (2 + 3*12 + 4) + data
    let ifd0_len = 2 + 3 * 12 + 4;
    let data_start = 8 + ifd0_len as u32;
    let model_at = data_start + make.len() as u32;
    let gps_ifd_at = model_at + model.len() as u32;
    let mut t = Vec::new();
    t.extend(b"II*\0");
    t.extend(8u32.to_le_bytes());
    t.extend(3u16.to_le_bytes());
    t.extend(entry(0x010F, 2, make.len() as u32, data_start));
    t.extend(entry(0x0110, 2, model.len() as u32, model_at));
    t.extend(entry(0x8825, 4, 1, gps_ifd_at));
    t.extend(0u32.to_le_bytes());
    t.extend(make);
    t.extend(model);
    // GPS IFD: LatitudeRef "N", Latitude 47/1 36/1 22/1, LongitudeRef "W", Longitude 122/1 19/1 59/1
    let gps_len = 2 + 4 * 12 + 4;
    let rationals_at = gps_ifd_at + gps_len as u32;
    t.extend(4u16.to_le_bytes());
    t.extend(entry(0x0001, 2, 2, u32::from_le_bytes([b'N', 0, 0, 0])));
    t.extend(entry(0x0002, 5, 3, rationals_at));
    t.extend(entry(0x0003, 2, 2, u32::from_le_bytes([b'W', 0, 0, 0])));
    t.extend(entry(0x0004, 5, 3, rationals_at + 24));
    t.extend(0u32.to_le_bytes());
    for (n, d) in [(47u32, 1u32), (36, 1), (22, 1), (122, 1), (19, 1), (59, 1)] {
        t.extend(n.to_le_bytes());
        t.extend(d.to_le_bytes());
    }
    t
}

#[test]
fn photo_camera_and_position_are_read() {
    let tmp = tempfile::tempdir().unwrap();
    let path = tmp.path().join("photo.tif");
    std::fs::write(&path, tiff_with_camera()).unwrap();
    let facts = read(&path);
    let get = |l: &str| facts.iter().find(|f| f.label == l).map(|f| f.value.clone());
    assert_eq!(get("Camera").as_deref(), Some("Canon EOS R5"), "the maker is not repeated: {facts:?}");
    let loc = get("Location").expect("a location");
    assert!(loc.starts_with("47.60611° N, 122.33306° W"), "{loc}");
}

fn ffmpeg(args: &[&str]) -> bool {
    Command::new("ffmpeg").args(["-y", "-loglevel", "error"]).args(args).status().map(|s| s.success()).unwrap_or(false)
}

#[test]
fn audio_tags_and_length_are_read() {
    let tmp = tempfile::tempdir().unwrap();
    let path = tmp.path().join("song.mp3");
    if !ffmpeg(&["-f", "lavfi", "-i", "sine=frequency=440:duration=3", "-metadata", "title=Test Tone", "-metadata", "artist=Nobody", "-metadata", "album=Beeps", "-metadata", "track=2/9", "-metadata", "date=2021", path.to_str().unwrap()]) {
        eprintln!("ffmpeg not available; skipping");
        return;
    }
    let facts = read(&path);
    let get = |l: &str| facts.iter().find(|f| f.label == l).map(|f| f.value.clone());
    assert_eq!(get("Title").as_deref(), Some("Test Tone"));
    assert_eq!(get("Artist").as_deref(), Some("Nobody"));
    assert_eq!(get("Album").as_deref(), Some("Beeps"));
    assert_eq!(get("Track").as_deref(), Some("2 of 9"));
    assert_eq!(get("Year").as_deref(), Some("2021"));
    assert_eq!(get("Length").as_deref(), Some("0:03"));
}

#[test]
fn video_size_rate_and_length_are_read() {
    let tmp = tempfile::tempdir().unwrap();
    let path = tmp.path().join("clip.mp4");
    if !ffmpeg(&["-f", "lavfi", "-i", "testsrc=size=320x240:rate=25:duration=2", "-pix_fmt", "yuv420p", path.to_str().unwrap()]) {
        eprintln!("ffmpeg not available; skipping");
        return;
    }
    let facts = read(&path);
    let get = |l: &str| facts.iter().find(|f| f.label == l).map(|f| f.value.clone());
    assert_eq!(get("Frame size").as_deref(), Some("320 × 240"));
    assert_eq!(get("Frame rate").as_deref(), Some("25.00 fps"));
    assert_eq!(get("Length").as_deref(), Some("0:02"));
}

#[test]
fn dedupe_facts_collapses_duplicate_label_value_pairs() {
    let out = dedupe_facts([
        fact("Length", "4:43"),
        fact("Audio codec", "aac"),
        fact("Audio codec", "aac"),
        fact("Audio codec", "aac"),
        fact("Audio codec", "opus"),
    ]);
    assert_eq!(
        out,
        vec![
            Fact { label: "Length".into(), value: "4:43".into() },
            Fact { label: "Audio codec".into(), value: "aac".into() },
            Fact { label: "Audio codec".into(), value: "opus".into() },
        ]
    );
}

#[test]
fn multi_track_mp4_reports_single_audio_codec_row() {
    let tmp = tempfile::tempdir().unwrap();
    let path = tmp.path().join("multi-audio.mp4");
    if !ffmpeg(&[
        "-f", "lavfi", "-i", "testsrc=size=160x120:rate=25:duration=1",
        "-f", "lavfi", "-i", "sine=frequency=440:duration=1",
        "-f", "lavfi", "-i", "sine=frequency=880:duration=1",
        "-map", "0:v", "-map", "1:a", "-map", "2:a",
        "-c:v", "libx264", "-pix_fmt", "yuv420p", "-c:a", "aac",
        path.to_str().unwrap(),
    ]) {
        eprintln!("ffmpeg not available; skipping");
        return;
    }
    let facts = read(&path);
    let audio_rows: Vec<&Fact> = facts.iter().filter(|f| f.label == "Audio codec").collect();
    assert_eq!(audio_rows.len(), 1, "expected 1 Audio codec row, got {audio_rows:?}");
    assert_eq!(audio_rows[0].value, "aac");
}

#[test]
fn avi_and_mkv_frame_size_headers_are_read() {
    let tmp = tempfile::tempdir().unwrap();
    let avi_path = tmp.path().join("clip.avi");
    let mut avi = vec![0u8; 128];
    avi[0..4].copy_from_slice(b"RIFF");
    avi[8..12].copy_from_slice(b"AVI ");
    avi[16..20].copy_from_slice(b"avih");
    avi[24..28].copy_from_slice(&40000u32.to_le_bytes()); // 25.00 fps
    avi[40..44].copy_from_slice(&50u32.to_le_bytes()); // 50 frames -> 2s
    avi[56..60].copy_from_slice(&1280u32.to_le_bytes());
    avi[60..64].copy_from_slice(&720u32.to_le_bytes());
    std::fs::write(&avi_path, avi).unwrap();
    let af = read(&avi_path);
    assert_eq!(af.iter().find(|f| f.label == "Frame size").map(|f| f.value.as_str()), Some("1280 × 720"));
    assert_eq!(af.iter().find(|f| f.label == "Frame rate").map(|f| f.value.as_str()), Some("25.00 fps"));

    let mkv_path = tmp.path().join("clip.mkv");
    let mut mkv = vec![0x1A, 0x45, 0xDF, 0xA3, 0x9F, 0x42, 0x86, 0x81, 0x01];
    mkv.resize(40, 0);
    // Video element 0xE0 size 0x8A containing PixelWidth (1920) & PixelHeight (1080)
    mkv.extend_from_slice(&[0xE0, 0x8A, 0xB0, 0x82, 0x07, 0x80, 0xBA, 0x82, 0x04, 0x38]);
    std::fs::write(&mkv_path, mkv).unwrap();
    let mf = read(&mkv_path);
    assert_eq!(mf.iter().find(|f| f.label == "Frame size").map(|f| f.value.as_str()), Some("1920 × 1080"));
}

#[test]
fn corrupt_zero_division_and_truncated_media_never_panic_within_budget() {
    let tmp = tempfile::tempdir().unwrap();
    let payloads: &[(&str, &[u8])] = &[
        ("empty.mp4", b""),
        ("trunc.mp4", b"\x00\x00\x00\x18ftypmp42\x00\x00\x00\x00"),
        ("huge_atom.mp4", b"\xff\xff\xff\xffmoov\xff\xff\xff\xffmvhd"),
        ("zero_dim.avi", b"RIFF\x40\x00\x00\x00AVI avih\x00\x00\x00\x00"),
        ("bad_ebml.mkv", &[0x1A, 0x45, 0xDF, 0xA3, 0xFF, 0xFF, 0xFF, 0xFF]),
        ("bad.jpg", b"\xff\xd8\xff\xe1\xff\xffgarbage"),
        ("bad.mp3", b"ID3\x04\x00\x00\x7f\x7f\x7f\x7f"),
    ];
    for (name, data) in payloads {
        let p = tmp.path().join(name);
        std::fs::write(&p, data).unwrap();
        let _ = crate::test_strict::strict_no_panic("media.corrupt_read", || read(&p));
    }

    // Batch header probe across 100 files finishes well below 150ms.
    let batch_dir = tmp.path().join("batch");
    std::fs::create_dir_all(&batch_dir).unwrap();
    for i in 0..100 {
        std::fs::write(batch_dir.join(format!("clip_{i:02}.mkv")), [0x1A, 0x45, 0xDF, 0xA3, 0x00]).unwrap();
    }
    crate::test_strict::strict_budget_ms("media.read_100_headers", 150, || {
        for i in 0..100 {
            let _ = read(&batch_dir.join(format!("clip_{i:02}.mkv")));
        }
    });
}
