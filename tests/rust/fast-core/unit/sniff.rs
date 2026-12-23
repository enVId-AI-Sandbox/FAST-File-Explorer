use super::*;

fn stream(step: usize, lead: usize, packets: usize) -> Vec<u8> {
    let mut v = vec![0u8; lead + step * packets];
    for i in 0..packets {
        v[lead + i * step] = 0x47;
    }
    v
}

#[test]
fn transport_streams_are_video_by_either_packet_size() {
    assert_eq!(sniff_head("ts", &stream(188, 0, 6)), Some("ts:video"));
    assert_eq!(sniff_head("ts", &stream(192, 4, 6)), Some("ts:video"));
    assert_eq!(sniff_head("mts", &stream(192, 4, 6)), Some("mts:video"));
}

#[test]
fn typescript_is_not_taken_for_video() {
    let src = b"import { x } from './x';\nexport const G = 1;\n".repeat(40);
    assert_eq!(sniff_head("ts", &src), None);
    assert_eq!(sniff_head("mts", &src), None);
    // Starting with a G, as some source does, is not enough.
    assert_eq!(sniff_head("ts", b"Get the thing\n".repeat(60).as_slice()), None);
    assert_eq!(sniff_head("ts", b""), None);
    assert_eq!(sniff_head("ts", &[0x47; 50]), None);
}

#[test]
fn qt_translation_files_are_told_from_typescript() {
    assert_eq!(sniff_head("ts", b"<?xml version=\"1.0\"?><!DOCTYPE TS><TS version=\"2.1\">"), Some("ts:qt"));
    assert_eq!(sniff_head("ts", b"\xEF\xBB\xBF\n<!DOCTYPE TS>"), Some("ts:qt"));
}

#[test]
fn mod_files_are_video_music_or_neither() {
    assert_eq!(sniff_head("mod", &[0, 0, 1, 0xBA, 0x44]), Some("mod:video"));
    let mut tracker = vec![0u8; 1100];
    tracker[1080..1084].copy_from_slice(b"M.K.");
    assert_eq!(sniff_head("mod", &tracker), Some("mod:music"));
    tracker[1080..1084].copy_from_slice(b"8CHN");
    assert_eq!(sniff_head("mod", &tracker), Some("mod:music"));
    assert_eq!(sniff_head("mod", b"module example.com/x\n\ngo 1.22\n"), None);
}

#[test]
fn keys_and_old_office_files_are_told_apart() {
    assert_eq!(sniff_head("key", b"-----BEGIN OPENSSH PRIVATE KEY-----\n"), Some("key:private"));
    assert_eq!(sniff_head("key", b"PK\x03\x04rest of a zip"), None);
    assert_eq!(sniff_head("pub", &[0xD0, 0xCF, 0x11, 0xE0, 0, 0]), Some("pub:publisher"));
    assert_eq!(sniff_head("pub", b"ssh-ed25519 AAAA"), None);
    assert_eq!(sniff_head("db", &[0xD0, 0xCF, 0x11, 0xE0, 0, 0]), Some("db:thumbs"));
    assert_eq!(sniff_head("db", b"SQLite format 3\0"), None);
    assert_eq!(sniff_head("txt", &stream(188, 0, 4)), None);
}

#[test]
fn a_file_on_disk_is_read_and_remembered() {
    let dir = std::env::temp_dir().join(format!("fast-sniff-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let video = dir.join("clip.ts");
    std::fs::write(&video, stream(188, 0, 40)).unwrap();
    let code = dir.join("app.ts");
    std::fs::write(&code, "export const a = 1;\n".repeat(30)).unwrap();
    assert!(is_video(&video));
    assert!(is_video(&video));
    assert!(!is_video(&code));
    assert!(!is_video(&dir.join("missing.ts")));
    assert!(!is_video(&dir.join("x.mp4")));
    assert!(SEEN.lock().unwrap().as_ref().is_some_and(|m| !m.is_empty()));
    clear_cache();
    assert!(SEEN.lock().unwrap().is_none());
    let _ = std::fs::remove_dir_all(&dir);
}
