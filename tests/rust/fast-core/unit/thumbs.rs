use super::*;

#[test]
fn a_local_copy_makes_the_same_thumbnail_and_cleans_up() {
    let d = tempfile::tempdir().unwrap();
    let file = d.path().join("pic.png");
    image::DynamicImage::ImageRgb8(image::RgbImage::from_pixel(80, 60, image::Rgb([200, 30, 30]))).save(&file).unwrap();
    let opts = Options { max_image_bytes: 0, video_percent: 10 };
    // Whole file inside the first chunk.
    let a = via_local_copy(&file, 32, &opts, 1 << 20, 1 << 20).unwrap();
    assert_eq!(image::load_from_memory(&a).unwrap().width(), 32);
    // Too little copied at first: the whole file is copied on the second try.
    let b = via_local_copy(&file, 32, &opts, 40, 1 << 20).unwrap();
    assert_eq!(image::load_from_memory(&b).unwrap().width(), 32);
    // And with no room for the whole file, it fails rather than guessing.
    assert!(via_local_copy(&file, 32, &opts, 40, 40).is_err());
    assert!(!std::env::temp_dir().read_dir().unwrap().flatten().any(|e| e.file_name().to_string_lossy().starts_with(&format!("fast-netthumb-{}", std::process::id()))));
}

#[test]
fn kinds_are_told_apart() {
    assert_eq!(kind_of(Path::new("a.JPG")), Some(Kind::Image));
    assert_eq!(kind_of(Path::new("a.pdf")), Some(Kind::Document));
    assert_eq!(kind_of(Path::new("a.MKV")), Some(Kind::Video));
    assert_eq!(kind_of(Path::new("a.txt")), None);
    assert_eq!(kind_of(Path::new("noext")), None);
    assert!(supported_extensions().contains(&"png"));
}

/// A 4x2 JPEG (wide) with an EXIF orientation tag spliced in after the start marker.
fn jpeg_with_orientation(o: u16) -> Vec<u8> {
    let img = image::RgbImage::from_fn(4, 2, |x, _| if x < 2 { image::Rgb([255, 0, 0]) } else { image::Rgb([0, 0, 255]) });
    let mut jpeg = Vec::new();
    image::DynamicImage::ImageRgb8(img).write_to(&mut std::io::Cursor::new(&mut jpeg), image::ImageFormat::Jpeg).unwrap();
    // APP1 "Exif\0\0", big-endian TIFF header, one IFD0 entry: Orientation (0x0112), SHORT, 1 value.
    let mut tiff = b"MM\0\x2a\0\0\0\x08\0\x01\x01\x12\0\x03\0\0\0\x01".to_vec();
    tiff.extend_from_slice(&o.to_be_bytes());
    tiff.extend_from_slice(&[0, 0, 0, 0, 0, 0]);
    let mut seg = b"Exif\0\0".to_vec();
    seg.extend_from_slice(&tiff);
    let mut out = vec![0xFF, 0xD8, 0xFF, 0xE1];
    out.extend_from_slice(&((seg.len() + 2) as u16).to_be_bytes());
    out.extend_from_slice(&seg);
    out.extend_from_slice(&jpeg[2..]);
    out
}

#[test]
fn photos_are_turned_the_way_up_their_camera_meant() {
    let d = tempfile::tempdir().unwrap();
    for (tag, wide) in [(1u16, true), (6, false), (8, false), (3, true)] {
        let f = d.path().join(format!("p{tag}.jpg"));
        fs::write(&f, jpeg_with_orientation(tag)).unwrap();
        assert_eq!(orientation(&f), tag as u32);
        let png = thumbnail_cached(&f, 64, None).unwrap();
        let img = image::load_from_memory(&png).unwrap();
        assert_eq!(img.width() > img.height(), wide, "orientation {tag}");
    }
    // Turned a quarter clockwise, the red left half ends up on top.
    let f = d.path().join("p6.jpg");
    let img = image::load_from_memory(&thumbnail_cached(&f, 64, None).unwrap()).unwrap().to_rgb8();
    assert!(img.get_pixel(0, 0)[0] > 150 && img.get_pixel(0, img.height() - 1)[2] > 150);
    // No tag, or a picture without EXIF, is left as it is.
    let plain = d.path().join("plain.png");
    image::RgbImage::new(4, 2).save(&plain).unwrap();
    assert_eq!(orientation(&plain), 1);
}

#[cfg(all(unix, not(target_os = "macos")))]
#[test]
fn renders_a_video_frame_when_ffmpeg_is_installed() {
    if !have("ffmpeg") {
        return;
    }
    let d = tempfile::tempdir().unwrap();
    let video = d.path().join("clip.mp4");
    let made = std::process::Command::new("ffmpeg")
        .args(["-v", "error", "-y", "-f", "lavfi", "-i", "testsrc=duration=3:size=320x180:rate=10", "-pix_fmt", "yuv420p"])
        .arg(&video)
        .status();
    if !made.map(|s| s.success()).unwrap_or(false) {
        return; // this ffmpeg cannot encode H.264 here
    }
    assert!(is_supported(&video));
    let bytes = thumbnail_cached(&video, 96, None).unwrap();
    let img = image::load_from_memory(&bytes).unwrap();
    assert!(img.width() <= 96 && img.height() <= 96 && img.width() >= 90, "{}x{}", img.width(), img.height());
    assert!(img.width() > img.height(), "keeps the 16:9 shape");
}

#[cfg(all(unix, not(target_os = "macos")))]
#[test]
fn renders_the_first_page_of_a_pdf_when_pdftoppm_is_installed() {
    if !have("pdftoppm") {
        return;
    }
    let d = tempfile::tempdir().unwrap();
    let pdf = d.path().join("a.pdf");
    // The smallest valid one-page PDF.
    let body = "%PDF-1.1\n1 0 obj<</Type/Catalog/Pages 2 0 R>>endobj\n2 0 obj<</Type/Pages/Kids[3 0 R]/Count 1>>endobj\n3 0 obj<</Type/Page/Parent 2 0 R/MediaBox[0 0 200 300]>>endobj\n";
    let xref_at = body.len();
    let pdf_text = format!("{body}xref\n0 4\n0000000000 65535 f \n0000000009 00000 n \n0000000052 00000 n \n0000000101 00000 n \ntrailer<</Size 4/Root 1 0 R>>\nstartxref\n{xref_at}\n%%EOF\n");
    fs::write(&pdf, pdf_text).unwrap();
    let bytes = thumbnail_cached(&pdf, 100, None).unwrap();
    let img = image::load_from_memory(&bytes).unwrap();
    assert!(img.height() > img.width(), "a portrait page: {}x{}", img.width(), img.height());
    assert!(img.height() <= 100);
}

#[test]
fn unsupported_files_are_refused_not_attempted() {
    let d = tempfile::tempdir().unwrap();
    let f = d.path().join("notes.txt");
    fs::write(&f, "hi").unwrap();
    assert!(thumbnail_cached(&f, 64, None).is_err());
}

#[test]
fn clears_the_thumbnails_of_one_folder_only() {
    let d = tempfile::tempdir().unwrap();
    let cache = tempfile::tempdir().unwrap();
    for dir in ["a", "a/sub", "ab", "b"] {
        fs::create_dir_all(d.path().join(dir)).unwrap();
        image::RgbImage::new(40, 40).save(d.path().join(dir).join("p.png")).unwrap();
        thumbnail(&d.path().join(dir).join("p.png"), 32, cache.path()).unwrap();
    }
    let count = || fs::read_dir(cache.path()).unwrap().filter(|e| e.as_ref().unwrap().path().extension().is_some_and(|x| x == "png")).count();
    assert_eq!(count(), 4);
    let (files, bytes) = clear_under(cache.path(), &d.path().join("a"));
    assert_eq!(files, 2, "a and a/sub");
    assert!(bytes > 0);
    assert_eq!(count(), 2, "ab and b stay");
    assert_eq!(clear_under(cache.path(), &d.path().join("a")).0, 0);
    assert_eq!(clear_under(cache.path(), d.path()).0, 2);
    assert_eq!(count(), 0);
}

#[test]
fn makes_caches_and_trims_thumbnails() {
    let d = tempfile::tempdir().unwrap();
    let src = d.path().join("pic.png");
    let cache = d.path().join("cache");
    image::RgbImage::from_pixel(400, 200, image::Rgb([200, 30, 30])).save(&src).unwrap();

    let bytes = thumbnail(&src, 64, &cache).unwrap();
    let thumb = image::load_from_memory(&bytes).unwrap();
    assert_eq!((thumb.width(), thumb.height()), (64, 32));
    let pngs = || fs::read_dir(&cache).unwrap().filter(|e| e.as_ref().unwrap().path().extension().is_some_and(|x| x == "png")).count();
    assert_eq!(pngs(), 1);
    // Second call is served from the cache.
    assert_eq!(thumbnail(&src, 64, &cache).unwrap(), bytes);

    assert!(thumbnail(&d.path().join("notes.txt"), 64, &cache).is_err());
    assert!(trim_cache(&cache, 0) > 0);
    assert_eq!(pngs(), 0);
}

#[test]
fn image_buckets_reuse_cached_entry_and_uris_persist() {
    let d = tempfile::tempdir().unwrap();
    let src = d.path().join("wide.png");
    let cache = d.path().join("cache");
    image::RgbImage::from_pixel(400, 200, image::Rgb([30, 120, 220])).save(&src).unwrap();

    // Warm 128px bucket and verify 96px reuses the single bucket file on disk without extra file creation.
    let b128 = thumbnail(&src, 128, &cache).unwrap();
    assert_eq!(image::load_from_memory(&b128).unwrap().width(), 128);
    let b96 = thumbnail(&src, 96, &cache).unwrap();
    assert_eq!(image::load_from_memory(&b96).unwrap().width(), 96);
    let pngs = fs::read_dir(&cache).unwrap().filter(|e| e.as_ref().unwrap().path().extension().is_some_and(|x| x == "png")).count();
    assert_eq!(pngs, 1);

    // URI cache persists MTP/remote thumbnails.
    let uri = "sftp://host/pic.png";
    write_cached_uri(&cache, uri, 256, 1000, &b128);
    assert!(read_cached_uri(&cache, uri, 96, 1000).is_some());
}

fn jpeg_with_ifd1_thumbnail(main_rgb: [u8; 3], thumb_rgb: [u8; 3], thumb_w: u32, thumb_h: u32, thumb_off_override: Option<u32>) -> Vec<u8> {
    let mut main_jpeg = Vec::new();
    image::DynamicImage::ImageRgb8(image::RgbImage::from_pixel(64, 48, image::Rgb(main_rgb)))
        .write_to(&mut std::io::Cursor::new(&mut main_jpeg), image::ImageFormat::Jpeg)
        .unwrap();
    let mut thumb_jpeg = Vec::new();
    image::DynamicImage::ImageRgb8(image::RgbImage::from_pixel(thumb_w, thumb_h, image::Rgb(thumb_rgb)))
        .write_to(&mut std::io::Cursor::new(&mut thumb_jpeg), image::ImageFormat::Jpeg)
        .unwrap();

    // Big-endian TIFF: header(8) + IFD0(2 + 12 + 4 = 18) -> IFD1 at offset 26;
    // IFD1(2 + 2*12 + 4 = 30) -> embedded JPEG starts at offset 56.
    let thumb_off = thumb_off_override.unwrap_or(56);
    let thumb_len = thumb_jpeg.len() as u32;
    let mut tiff = Vec::new();
    tiff.extend_from_slice(b"MM\0\x2a");
    tiff.extend_from_slice(&8u32.to_be_bytes());
    // IFD0
    tiff.extend_from_slice(&1u16.to_be_bytes());
    tiff.extend_from_slice(&[0x01, 0x12, 0x00, 0x03, 0x00, 0x00, 0x00, 0x01, 0x00, 0x01, 0x00, 0x00]); // Orientation = 1
    tiff.extend_from_slice(&26u32.to_be_bytes()); // IFD1 offset
    // IFD1 (tags sorted ascending: 0x0201, 0x0202)
    tiff.extend_from_slice(&2u16.to_be_bytes());
    tiff.extend_from_slice(&[0x02, 0x01, 0x00, 0x04, 0x00, 0x00, 0x00, 0x01]);
    tiff.extend_from_slice(&thumb_off.to_be_bytes());
    tiff.extend_from_slice(&[0x02, 0x02, 0x00, 0x04, 0x00, 0x00, 0x00, 0x01]);
    tiff.extend_from_slice(&thumb_len.to_be_bytes());
    tiff.extend_from_slice(&0u32.to_be_bytes());
    tiff.extend_from_slice(&thumb_jpeg);

    let mut seg = b"Exif\0\0".to_vec();
    seg.extend_from_slice(&tiff);
    let mut out = vec![0xFF, 0xD8, 0xFF, 0xE1];
    out.extend_from_slice(&((seg.len() + 2) as u16).to_be_bytes());
    out.extend_from_slice(&seg);
    out.extend_from_slice(&main_jpeg[2..]);
    out
}

#[test]
fn exif_ifd1_thumbnail_uses_fast_path_for_small_views_and_falls_back_gracefully() {
    let d = tempfile::tempdir().unwrap();
    let file = d.path().join("camera.jpg");
    // Blue main image, red 160x120 embedded EXIF IFD1 thumbnail
    fs::write(&file, jpeg_with_ifd1_thumbnail([10, 40, 230], [235, 30, 20], 160, 120, None)).unwrap();

    // Mobile size <= 256 uses embedded red EXIF thumbnail instantaneously
    let small = thumbnail_cached(&file, 128, None).unwrap();
    let img = image::load_from_memory(&small).unwrap().to_rgb8();
    assert!(img.get_pixel(8, 8)[0] > 180 && img.get_pixel(8, 8)[2] < 80, "expected red EXIF IFD1 preview");

    // Large size > 256 bypasses small IFD1 thumbnail and decodes primary image
    let large = thumbnail_cached(&file, 320, None).unwrap();
    let large_img = image::load_from_memory(&large).unwrap().to_rgb8();
    assert!(large_img.get_pixel(8, 8)[2] > 180, "expected primary blue image at large render size");

    // Out-of-bounds IFD1 offset falls back cleanly to primary image instead of erroring
    let bad_ifd1 = d.path().join("bad_ifd1.jpg");
    fs::write(&bad_ifd1, jpeg_with_ifd1_thumbnail([10, 40, 230], [235, 30, 20], 160, 120, Some(99_999))).unwrap();
    let fallback = thumbnail_cached(&bad_ifd1, 128, None).unwrap();
    let fb_img = image::load_from_memory(&fallback).unwrap().to_rgb8();
    assert!(fb_img.get_pixel(8, 8)[2] > 180, "corrupt IFD1 offset must fall back cleanly");
}

#[test]
fn opaque_thumbnails_use_fast_jpeg_while_alpha_keeps_png() {
    let d = tempfile::tempdir().unwrap();
    let opaque = d.path().join("opaque.png");
    image::RgbImage::from_pixel(120, 90, image::Rgb([40, 180, 90])).save(&opaque).unwrap();
    let out_opaque = thumbnail_cached(&opaque, 96, None).unwrap();
    assert!(out_opaque.starts_with(&[0xFF, 0xD8]), "expected compact JPEG bytes for opaque >= 48px thumbnail");

    let alpha = d.path().join("alpha.png");
    image::RgbaImage::from_pixel(120, 90, image::Rgba([40, 180, 90, 100])).save(&alpha).unwrap();
    let out_alpha = thumbnail_cached(&alpha, 96, None).unwrap();
    assert!(out_alpha.starts_with(&[0x89, 0x50, 0x4E, 0x47]), "expected PNG bytes when alpha channel present");
    let rgba = image::load_from_memory(&out_alpha).unwrap().to_rgba8();
    assert!(rgba.get_pixel(5, 5)[3] < 200, "alpha transparency must be preserved");
}

#[test]
fn smart_ram_cache_reuses_buckets_evicts_lru_and_scopes_directory_purges() {
    let mut cache = ThumbMemoryCache::new(100, 10);
    let a_big = std::sync::Arc::new(vec![1u8; 40]);
    let b_mid = std::sync::Arc::new(vec![2u8; 40]);
    let c_dir = std::sync::Arc::new(vec![3u8; 40]);

    cache.put(r"C:\Photos\a.png", 256, 1000, 500, 10, a_big.clone());
    cache.put(r"C:\Photos\b.png", 128, 1000, 500, 20, b_mid.clone());
    assert_eq!(cache.len(), 2);
    assert_eq!(cache.memory_bytes(), 80);

    // Smaller size request (96px <= 256px) hits larger cached bucket in RAM and bumps LRU seq.
    let (hit_px, hit_bytes) = cache.get(r"C:\Photos\a.png", 96, 1000, 500, 10).unwrap();
    assert_eq!(hit_px, 256);
    assert_eq!(hit_bytes.len(), 40);

    // Modified mtime/len misses stale RAM entry automatically.
    assert!(cache.get(r"C:\Photos\a.png", 96, 1000, 501, 10).is_none());

    // Inserting c_dir (40B -> 120B > 100B cap) evicts least-recently-used b.png, keeping a.png.
    cache.put(r"C:\Other\c.png", 128, 1000, 500, 30, c_dir);
    assert_eq!(cache.memory_bytes(), 80);
    assert!(cache.get(r"C:\Photos\a.png", 256, 1000, 500, 10).is_some());
    assert!(cache.get(r"C:\Photos\b.png", 128, 1000, 500, 20).is_none());

    // Directory-scoped stats & clear work selectively without touching sibling branches.
    let (cnt, bytes) = cache.stats_under(Path::new(r"C:\Photos"));
    assert_eq!((cnt, bytes), (1, 40));
    assert_eq!(cache.remove_under(Path::new(r"C:\Photos")), 1);
    assert_eq!(cache.len(), 1);
    assert!(cache.get(r"C:\Other\c.png", 128, 1000, 500, 30).is_some());

    // Budget calculation respects disabled/feather/everythingInMemory flags.
    assert_eq!(ThumbMemoryCache::budget_bytes(512, false, 90, true, 4), 0);
    assert!(ThumbMemoryCache::budget_bytes(1024, true, 10, false, 1) <= 8 * 1024 * 1024);
    assert!(
        ThumbMemoryCache::budget_bytes(2048, true, 90, true, 4)
            >= ThumbMemoryCache::budget_bytes(512, true, 50, false, 1)
    );
}
