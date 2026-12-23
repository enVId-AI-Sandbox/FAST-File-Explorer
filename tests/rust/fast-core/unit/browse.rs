use super::*;
use std::sync::atomic::AtomicBool;

fn tmp(name: &str) -> PathBuf {
    let mut id = [0u8; 4];
    let _ = getrandom::fill(&mut id);
    let p = std::env::temp_dir().join(format!("fast-browse-{name}-{}", id.iter().map(|b| format!("{b:02x}")).collect::<String>()));
    fs::create_dir_all(&p).unwrap();
    p
}

fn item(path: &str, is_dir: bool, size: u64) -> Item {
    Item { path: path.into(), is_dir, size, modified: Some(1000) }
}

#[test]
fn locations_round_trip_and_climb() {
    let l = Loc::parse("archive:///home/me/a.tar.gz!/x/y").unwrap();
    assert_eq!(l.archive, PathBuf::from("/home/me/a.tar.gz"));
    assert_eq!(l.inner, "x/y");
    assert_eq!(l.url(), "archive:///home/me/a.tar.gz!/x/y");
    assert_eq!(l.parent().unwrap(), "archive:///home/me/a.tar.gz!/x");
    let top = Loc::parse("archive:///home/me/a.tar.gz!/").unwrap();
    assert_eq!(top.parent().unwrap(), "/home/me");
    assert_eq!(top.name(), "a.tar.gz");
    // A bang in a folder name does not confuse it.
    let odd = Loc::parse("archive:///home/me/wow!/a.zip!/in!side/f").unwrap();
    assert_eq!(odd.archive, PathBuf::from("/home/me/wow!/a.zip"));
    assert_eq!(odd.inner, "in!side/f");
    assert!(Loc::parse("archive:///home/me/notes.txt!/a").is_none());
}

#[test]
fn known_kinds() {
    assert_eq!(kind_of(Path::new("a.TAR.GZ")), Some(Kind::TarGz));
    assert_eq!(kind_of(Path::new("a.tgz")), Some(Kind::TarGz));
    assert_eq!(kind_of(Path::new("a.rar")), Some(Kind::External));
    assert_eq!(kind_of(Path::new("a.7z")), Some(Kind::SevenZ));
    assert_eq!(kind_of(Path::new("a.txt")), None);
    assert_eq!(kind_of(Path::new(".zip")), None);
}

#[test]
fn listing_makes_folders_that_only_appear_in_paths() {
    let items = vec![item("a/b/c.txt", false, 3), item("a/d.txt", false, 4), item("top.txt", false, 5), item(".hidden", false, 1)];
    let top = entries_in(&items, "", false);
    assert_eq!(top.iter().map(|e| (e.name.as_str(), e.is_dir)).collect::<Vec<_>>(), vec![("a", true), ("top.txt", false)]);
    let a = entries_in(&items, "a", false);
    assert_eq!(a.iter().map(|e| (e.name.as_str(), e.is_dir)).collect::<Vec<_>>(), vec![("b", true), ("d.txt", false)]);
    assert_eq!(entries_in(&items, "", true).len(), 3);
    assert_eq!(size_under(&items, "a"), (7, 2));
    assert!(find(&items, "a/b").unwrap().is_dir);
    assert!(find(&items, "nope").is_none());
}

#[test]
fn wanted_items_land_by_their_own_name() {
    let w = Wanted::new(&["a/b".to_string()]);
    assert_eq!(w.target("a/b/c.txt").as_deref(), Some("b/c.txt"));
    assert_eq!(w.target("a/b").as_deref(), Some("b"));
    assert_eq!(w.target("a/bc/c.txt"), None);
    assert_eq!(Wanted::new(&[String::new()]).target("x/y").as_deref(), Some("x/y"));
}

fn make_tree(root: &Path) {
    fs::create_dir_all(root.join("docs/deep")).unwrap();
    fs::write(root.join("docs/a.txt"), "alpha").unwrap();
    fs::write(root.join("docs/deep/b.txt"), "bravo bravo").unwrap();
    fs::write(root.join("top.txt"), "top").unwrap();
}

fn check_archive(archive: &Path) {
    let items = index(archive).unwrap();
    let top: Vec<_> = entries_in(&items, "", false).into_iter().map(|e| e.name).collect();
    assert!(top.contains(&"docs".to_string()) && top.contains(&"top.txt".to_string()), "{top:?}");
    let docs = entries_in(&items, "docs", false);
    assert!(docs.iter().any(|e| e.name == "a.txt" && e.size == 5));
    let cancel = AtomicBool::new(false);
    let dest = tmp("out");
    let out = extract_items(archive, &["docs".to_string()], &dest, &cancel, &mut |_, _, _| {}).unwrap();
    assert_eq!(fs::read_to_string(dest.join("docs/deep/b.txt")).unwrap(), "bravo bravo");
    assert_eq!(out.files, 2);
    // A second time leaves what is there alone.
    let again = extract_items(archive, &["docs".to_string()], &dest, &cancel, &mut |_, _, _| {}).unwrap();
    assert_eq!((again.files, again.existing), (0, 2));
    // Replace: the files already there are written over.
    fs::write(dest.join("docs/a.txt"), "old").unwrap();
    let mut asked = Vec::new();
    let swapped = extract_items_with(archive, &["docs".to_string()], &dest, &cancel, &mut |_, _, _| {}, &mut |c| {
        asked.push((c.name.clone(), c.dst_size));
        Some(Choice::Replace)
    })
    .unwrap();
    assert_eq!((swapped.files, swapped.replaced, swapped.existing), (2, 2, 0));
    assert_eq!(asked.len(), 2);
    assert!(asked.contains(&("a.txt".to_string(), 3)));
    assert_eq!(fs::read_to_string(dest.join("docs/a.txt")).unwrap(), "alpha");
    // Keep both: the new one gets a free name and the old one is untouched.
    fs::write(dest.join("docs/a.txt"), "mine").unwrap();
    let both = extract_items_with(archive, &["docs".to_string()], &dest, &cancel, &mut |_, _, _| {}, &mut |_| Some(Choice::KeepBoth)).unwrap();
    assert_eq!((both.files, both.kept_both), (2, 2));
    assert_eq!(fs::read_to_string(dest.join("docs/a.txt")).unwrap(), "mine");
    assert_eq!(fs::read_to_string(dest.join("docs/a (2).txt")).unwrap(), "alpha");
    assert_eq!(fs::read_to_string(dest.join("docs/deep/b (2).txt")).unwrap(), "bravo bravo");
    // Cancelling the question stops, and leaves the original as it was.
    assert!(extract_items_with(archive, &["docs".to_string()], &dest, &cancel, &mut |_, _, _| {}, &mut |_| None).is_err());
    assert_eq!(fs::read_to_string(dest.join("docs/a.txt")).unwrap(), "mine");
    assert!(!fs::read_dir(dest.join("docs")).unwrap().flatten().any(|e| e.file_name().to_string_lossy().ends_with(".fast-part")));
    let one = tmp("one");
    extract_items(archive, &["docs/deep/b.txt".to_string()], &one, &cancel, &mut |_, _, _| {}).unwrap();
    assert_eq!(fs::read_to_string(one.join("b.txt")).unwrap(), "bravo bravo");
    for d in [dest, one] {
        let _ = fs::remove_dir_all(d);
    }
}

#[test]
fn zip_and_tar_families_open_like_folders() {
    let root = tmp("src");
    make_tree(&root);
    let work = tmp("work");
    // zip, made by this crate
    let zip = work.join("t.zip");
    crate::archive::compress(&[root.join("docs"), root.join("top.txt")], &zip, &AtomicBool::new(false)).unwrap();
    check_archive(&zip);
    // tar and tar.gz by the tar crate
    for (name, gz) in [("t.tar", false), ("t.tar.gz", true)] {
        let p = work.join(name);
        let f = File::create(&p).unwrap();
        let w: Box<dyn Write> = if gz { Box::new(flate2::write::GzEncoder::new(f, flate2::Compression::fast())) } else { Box::new(f) };
        let mut b = tar::Builder::new(w);
        b.append_dir_all("docs", root.join("docs")).unwrap();
        b.append_path_with_name(root.join("top.txt"), "top.txt").unwrap();
        b.into_inner().unwrap().flush().unwrap();
        check_archive(&p);
    }
    let _ = fs::remove_dir_all(root);
    let _ = fs::remove_dir_all(work);
}

/// Archives made by other programs (py7zr and Python's tarfile), kept in tests/fixtures.
#[test]
fn seven_z_bzip2_and_xz_made_elsewhere_open() {
    let dir = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../tests/rust/fast-core/fixtures");
    for name in ["sample.7z", "sample.tar.bz2", "sample.tar.xz"] {
        let work = tmp("fx");
        let copy = work.join(name);
        fs::copy(dir.join(name), &copy).unwrap();
        check_archive(&copy);
        let _ = fs::remove_dir_all(work);
    }
}

/// Formats read through the installed 7-Zip (a .wim stands in for .rar, which cannot be made here).
#[test]
fn formats_read_by_seven_zip_open_when_it_is_installed() {
    if find_tool().is_none() {
        return;
    }
    let dir = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../tests/rust/fast-core/fixtures");
    let work = tmp("wim");
    let copy = work.join("sample.wim");
    fs::copy(dir.join("sample.wim"), &copy).unwrap();
    if find_tool().map(|(t, _)| t) == Some(Tool::SevenZip) {
        check_archive(&copy);
    }
    let _ = fs::remove_dir_all(work);
}

#[test]
fn single_gz_shows_one_file() {
    let work = tmp("gz");
    let p = work.join("note.txt.gz");
    let mut enc = flate2::write::GzEncoder::new(File::create(&p).unwrap(), flate2::Compression::fast());
    enc.write_all(b"hello gzip").unwrap();
    enc.finish().unwrap();
    let items = index(&p).unwrap();
    assert_eq!(items.len(), 1);
    assert_eq!((items[0].path.as_str(), items[0].size), ("note.txt", 10));
    let dest = tmp("gzout");
    extract_items(&p, &[String::new()], &dest, &AtomicBool::new(false), &mut |_, _, _| {}).unwrap();
    assert_eq!(fs::read_to_string(dest.join("note.txt")).unwrap(), "hello gzip");
    let _ = fs::remove_dir_all(work);
    let _ = fs::remove_dir_all(dest);
}

#[test]
fn names_that_climb_out_are_never_written() {
    let work = tmp("evil");
    let p = work.join("evil.tar");
    // Hand-write a tar header whose name is "../escape.txt".
    let mut header = [0u8; 512];
    let name = b"../escape.txt";
    header[..name.len()].copy_from_slice(name);
    header[100..107].copy_from_slice(b"0000644");
    header[108..115].copy_from_slice(b"0000000");
    header[116..123].copy_from_slice(b"0000000");
    header[124..135].copy_from_slice(b"00000000004");
    header[136..147].copy_from_slice(b"00000000000");
    header[156] = b'0';
    header[257..262].copy_from_slice(b"ustar");
    header[148..156].copy_from_slice(b"        ");
    let sum: u32 = header.iter().map(|b| *b as u32).sum();
    header[148..155].copy_from_slice(format!("{sum:06o}\0").as_bytes());
    let mut bytes = header.to_vec();
    bytes.extend_from_slice(b"evil");
    bytes.resize(1024, 0);
    bytes.extend_from_slice(&[0u8; 1024]);
    fs::write(&p, bytes).unwrap();
    let dest = work.join("dest");
    let out = extract_items(&p, &[String::new()], &dest, &AtomicBool::new(false), &mut |_, _, _| {}).unwrap();
    assert_eq!(out.files, 0);
    assert!(!work.join("escape.txt").exists());
    let _ = fs::remove_dir_all(work);
}

#[test]
fn rar_without_a_tool_says_what_to_install() {
    // Only meaningful where no tool is installed; otherwise the call may fail for another reason.
    if find_tool().is_none() {
        let work = tmp("rar");
        let p = work.join("a.rar");
        fs::write(&p, b"Rar!").unwrap();
        let err = index(&p).unwrap_err().to_string();
        assert!(err.contains("7-Zip"), "{err}");
        let _ = fs::remove_dir_all(work);
    }
}

#[test]
fn corrupt_archives_adversarial_urls_backslash_traversal_and_concurrent_indexing() {
    // 1. Adversarial Loc::parse cases (exclamation marks in path, uppercase extensions, invalid shapes).
    let with_bang = Loc::parse("archive:///Users/wow!folder/bundle.ZIP!/sub/file.txt").unwrap();
    assert_eq!(with_bang.archive, PathBuf::from("/Users/wow!folder/bundle.ZIP"));
    assert_eq!(with_bang.inner, "sub/file.txt");
    assert!(Loc::parse("archive:///tmp/notanarchive!/x").is_none());
    assert!(Loc::parse("/plain/path/a.zip").is_none());

    // 2. Corrupt zip/tar.gz payloads never panic and always return Err.
    let work = tmp("corrupt");
    for (name, bytes) in [
        ("broken.zip", b"PK\x03\x04corrupt_zip_payload".as_slice()),
        ("broken.tar.gz", b"\x1f\x8b\x08\x00not_valid_gzip".as_slice()),
        ("empty.zip", b"".as_slice()),
    ] {
        let p = work.join(name);
        fs::write(&p, bytes).unwrap();
        let res = crate::test_strict::strict_no_panic("browse.corrupt", || index(&p));
        let _ = crate::test_strict::strict_err("browse.corrupt_err", res);
    }

    // 3. Backslash and Windows drive-letter traversal entries must be neutralized when unpacking.
    let escape_tar = work.join("win_escape.tar");
    let mut tar_buf = Vec::new();
    for bad_name in [b"..\\..\\win_pwn.txt".as_slice(), b"C:\\abs_pwn.txt".as_slice()] {
        let mut hdr = [0u8; 512];
        hdr[..bad_name.len()].copy_from_slice(bad_name);
        hdr[100..107].copy_from_slice(b"0000644");
        hdr[108..115].copy_from_slice(b"0000000");
        hdr[116..123].copy_from_slice(b"0000000");
        hdr[124..135].copy_from_slice(b"00000000003");
        hdr[136..147].copy_from_slice(b"00000000000");
        hdr[156] = b'0';
        hdr[257..262].copy_from_slice(b"ustar");
        hdr[148..156].copy_from_slice(b"        ");
        let sum: u32 = hdr.iter().map(|b| *b as u32).sum();
        hdr[148..155].copy_from_slice(format!("{sum:06o}\0").as_bytes());
        tar_buf.extend_from_slice(&hdr);
        let mut body = [0u8; 512];
        body[..3].copy_from_slice(b"bad");
        tar_buf.extend_from_slice(&body);
    }
    tar_buf.extend_from_slice(&[0u8; 1024]);
    fs::write(&escape_tar, tar_buf).unwrap();
    let dest = work.join("safe-out");
    let out = crate::test_strict::strict_ok(
        "browse.win_traversal_extract",
        extract_items(&escape_tar, &[String::new()], &dest, &AtomicBool::new(false), &mut |_, _, _| {}),
    );
    assert_eq!(out.files, 0);
    assert!(!work.join("win_pwn.txt").exists());
    assert!(!dest.join("win_pwn.txt").exists());

    // 4. Build a 250-entry zip archive and hammer index() concurrently within strict latency budget.
    let src_tree = work.join("many");
    fs::create_dir_all(&src_tree).unwrap();
    for i in 0..250 {
        fs::write(src_tree.join(format!("item_{i:03}.txt")), b"payload").unwrap();
    }
    let fast_zip = work.join("many.zip");
    crate::archive::compress(&[src_tree], &fast_zip, &AtomicBool::new(false)).unwrap();
    clear_cache();
    let z_arc = Arc::new(fast_zip);
    crate::test_strict::strict_budget_ms("browse.concurrent_zip_index", 500, || {
        let z2 = z_arc.clone();
        crate::test_strict::strict_concurrent("browse.index_workers", 4, move |_| {
            let items = crate::test_strict::strict_ok("browse.index", index(&z2));
            assert!(items.len() >= 250);
            let entries = entries_in(&items, "many", true);
            assert_eq!(entries.len(), 250);
        });
    });

    let _ = fs::remove_dir_all(work);
}
