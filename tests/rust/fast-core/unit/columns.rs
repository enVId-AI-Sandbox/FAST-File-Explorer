use super::*;

fn png(w: u32, h: u32) -> Vec<u8> {
    let mut b = vec![0x89, b'P', b'N', b'G', 0x0D, 0x0A, 0x1A, 0x0A, 0, 0, 0, 13, b'I', b'H', b'D', b'R'];
    b.extend(w.to_be_bytes());
    b.extend(h.to_be_bytes());
    b.extend([8, 6, 0, 0, 0, 0, 0, 0, 0]);
    b
}

fn keys(k: &[&str]) -> Vec<String> {
    k.iter().map(|s| s.to_string()).collect()
}

#[test]
fn reads_only_what_was_asked_for() {
    let d = tempfile::tempdir().unwrap();
    let f = d.path().join("pic.png");
    std::fs::write(&f, png(640, 480)).unwrap();
    let v = values(&f, &keys(&["dimensions", "mime", "accessed", "artist"]));
    assert_eq!(v.get("dimensions").map(String::as_str), Some("640 × 480"));
    assert_eq!(v.get("mime").map(String::as_str), Some("image/png"));
    assert!(v.get("accessed").is_some_and(|t| t.parse::<i64>().is_ok()));
    assert!(!v.contains_key("artist"), "a picture has no artist: left out");
    assert!(values(&f, &keys(&["mime"])).len() == 1);
    assert!(values(&f, &keys(&["bogus"])).is_empty());
}

#[test]
fn counts_the_items_in_a_folder() {
    let d = tempfile::tempdir().unwrap();
    std::fs::write(d.path().join("a"), b"x").unwrap();
    std::fs::create_dir(d.path().join("b")).unwrap();
    let v = values(d.path(), &keys(&["items", "dimensions"]));
    assert_eq!(v.get("items").map(String::as_str), Some("2"));
    assert!(!v.contains_key("dimensions"));
}

#[test]
fn picture_shape_and_clock_lengths() {
    let d = tempfile::tempdir().unwrap();
    let f = d.path().join("pic.png");
    std::fs::write(&f, png(4000, 3000)).unwrap();
    let v = values(&f, &keys(&["width", "height", "megapixels", "aspect", "shape"]));
    assert_eq!((v["width"].as_str(), v["height"].as_str(), v["megapixels"].as_str(), v["aspect"].as_str(), v["shape"].as_str()), ("4000", "3000", "12.0", "4:3", "Landscape"));
    std::fs::write(&f, png(1080, 1920)).unwrap();
    let v = values(&f, &keys(&["aspect", "shape"]));
    assert_eq!((v["aspect"].as_str(), v["shape"].as_str()), ("9:16", "Portrait"));
    assert_eq!(aspect(1366, 768), "16:9");
    assert_eq!(aspect(1000, 1371), "0.73:1");
    assert_eq!(clock_seconds("1:02:05"), Some(3725));
    assert_eq!(clock_seconds("3:45"), Some(225));
    assert_eq!(clock_seconds("x"), None);
}

#[test]
fn a_missing_file_gives_nothing() {
    assert!(values(Path::new("/definitely/not/here"), &keys(&["accessed"])).is_empty());
}

#[test]
fn frame_size_populates_for_images_and_videos() {
    let d = tempfile::tempdir().unwrap();
    let img = d.path().join("frame.png");
    std::fs::write(&img, png(1920, 1080)).unwrap();
    let v = values(&img, &keys(&["frameSize", "dimensions"]));
    assert_eq!(v.get("frameSize").map(String::as_str), Some("1920 × 1080"));
    assert_eq!(v.get("dimensions").map(String::as_str), Some("1920 × 1080"));

    let mkv = d.path().join("clip.mkv");
    let mut mkv_bytes = vec![0x1A, 0x45, 0xDF, 0xA3];
    mkv_bytes.resize(32, 0);
    mkv_bytes.extend_from_slice(&[0xE0, 0x8A, 0xB0, 0x82, 0x05, 0x00, 0xBA, 0x82, 0x02, 0xD0]);
    std::fs::write(&mkv, mkv_bytes).unwrap();
    let vm = values(&mkv, &keys(&["frameSize", "dimensions"]));
    assert_eq!(vm.get("frameSize").map(String::as_str), Some("1280 × 720"));
    assert_eq!(vm.get("dimensions").map(String::as_str), Some("1280 × 720"));
}
