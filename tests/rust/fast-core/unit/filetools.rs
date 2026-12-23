#[test]
fn a_zip_is_compared_like_a_folder_with_the_dates_it_holds() {
    use std::io::Write;
    let base = std::env::temp_dir().join(format!("fast-zipcmp-{}", std::process::id()));
    let _ = fs::remove_dir_all(&base);
    let left = base.join("left");
    fs::create_dir_all(&left).unwrap();
    fs::write(left.join("same.txt"), "same").unwrap();
    fs::write(left.join("only-left.txt"), "x").unwrap();
    // The zip: same.txt (identical, dated 2001), only-zip.txt.
    let zip_path = base.join("a.zip");
    {
        let mut z = zip::ZipWriter::new(File::create(&zip_path).unwrap());
        let o = zip::write::SimpleFileOptions::default().last_modified_time(zip::DateTime::from_date_and_time(2001, 2, 3, 4, 5, 6).unwrap());
        z.start_file("same.txt", o).unwrap();
        z.write_all(b"same").unwrap();
        z.start_file("sub/only-zip.txt", o).unwrap();
        z.write_all(b"zip").unwrap();
        z.finish().unwrap();
    }
    let cancel = AtomicBool::new(false);
    let staged = base.join("staged");
    assert!(stage_archive(&zip_path, &staged, &cancel, &|_, _, _| {}).unwrap());
    let age = fs::metadata(staged.join("same.txt")).unwrap().modified().unwrap();
    let year: chrono::DateTime<chrono::Local> = age.into();
    assert_eq!(chrono::Datelike::year(&year), 2001);
    let r = compare_dirs(&left, &staged, &DirOpts { recursive: true, by_content: true, include_hidden: false }, &cancel, &|_, _, _| {}).unwrap();
    let rels: Vec<(&str, &str)> = r.entries.iter().map(|e| (e.rel.as_str(), e.status.as_str())).collect();
    assert!(rels.contains(&("only-left.txt", "leftOnly")), "{rels:?}");
    assert!(rels.contains(&("sub/only-zip.txt", "rightOnly")) || rels.contains(&("sub\\only-zip.txt", "rightOnly")), "{rels:?}");
    assert!(!rels.iter().any(|(n, _)| *n == "same.txt"), "identical content is the same: {rels:?}");
    let _ = fs::remove_dir_all(&base);
}

use super::*;

fn no() -> AtomicBool {
    AtomicBool::new(false)
}
fn quiet(_: u64, _: u64, _: &str) {}

#[test]
fn wildcards() {
    assert!(wild("*.txt", "Notes.TXT"));
    assert!(wild("a?c*", "abcdef"));
    assert!(!wild("*.txt", "notes.txt.bak"));
    assert!(wild("*", ""));
    assert!(wild_any("*.md; *.txt", "x.txt"));
    assert!(wild_any("", "anything"));
    assert!(!wild_any("*.md|*.rs", "x.txt"));
}

#[test]
fn split_and_join_round_trip_with_check() {
    let d = tempfile::tempdir().unwrap();
    let src = d.path().join("big.bin");
    let data: Vec<u8> = (0..10_000u32).map(|i| (i % 251) as u8).collect();
    fs::write(&src, &data).unwrap();
    let parts = split_file(&src, &d.path().join("parts"), 3000, &no(), &quiet).unwrap();
    assert_eq!(parts.len(), 4);
    assert_eq!(fs::metadata(&parts[3]).unwrap().len(), 1000);
    assert!(d.path().join("parts/big.bin.crc").is_file());
    let (out, ok) = join_files(&parts[0], &d.path().join("joined"), &no(), &quiet).unwrap();
    assert_eq!(fs::read(&out).unwrap(), data);
    assert_eq!(ok, Some(true));
    // A damaged part is noticed.
    fs::write(&parts[1], vec![0u8; 3000]).unwrap();
    let (_, ok) = join_files(&parts[0], &d.path().join("joined2"), &no(), &quiet).unwrap();
    assert_eq!(ok, Some(false));
    assert!(join_files(&src, d.path(), &no(), &quiet).is_err());
}

#[test]
fn uue_xxe_and_mime_round_trip() {
    let d = tempfile::tempdir().unwrap();
    let src = d.path().join("data.bin");
    let data: Vec<u8> = (0..1000u32).map(|i| (i * 7 % 256) as u8).chain(*b"\0\0end").collect();
    fs::write(&src, &data).unwrap();
    for (kind, ext) in [("uue", "uue"), ("xxe", "xxe"), ("base64", "b64")] {
        let enc = encode_file(&src, &d.path().join(kind), kind).unwrap();
        assert!(enc.to_string_lossy().ends_with(ext));
        let out = decode_file(&enc, &d.path().join(format!("out-{kind}"))).unwrap();
        assert_eq!(out.len(), 1, "{kind}");
        assert_eq!(fs::read(&out[0]).unwrap(), data, "{kind}");
        assert_eq!(file_name(&out[0]), "data.bin");
    }
    let text = fs::read_to_string(d.path().join("uue/data.bin.uue")).unwrap();
    assert!(text.starts_with("begin 644 data.bin\n") && text.trim_end().ends_with("end"));
    // The classic example from the uuencode manual page.
    fs::write(d.path().join("cat.uue"), "begin 644 cat.txt\n#0V%T\n`\nend\n").unwrap();
    let out = decode_file(&d.path().join("cat.uue"), d.path()).unwrap();
    assert_eq!(fs::read(&out[0]).unwrap(), b"Cat");
    fs::write(d.path().join("junk.txt"), "hello world").unwrap();
    assert!(decode_file(&d.path().join("junk.txt"), d.path()).is_err());
}

#[test]
fn mime_with_several_parts_and_hostile_names() {
    let d = tempfile::tempdir().unwrap();
    let mail = "From: a\nContent-Type: multipart/mixed; boundary=\"XX\"\n\n--XX\nContent-Type: text/plain\n\nhello\n--XX\nContent-Type: application/octet-stream; name=\"../../evil.txt\"\nContent-Transfer-Encoding: base64\n\naGVsbG8gdGhlcmU=\n--XX--\n";
    fs::write(d.path().join("m.eml"), mail).unwrap();
    let out = decode_file(&d.path().join("m.eml"), &d.path().join("o")).unwrap();
    assert_eq!(out.len(), 1);
    assert_eq!(out[0], d.path().join("o/evil.txt"), "only the file name is used, never a path");
    assert_eq!(fs::read(&out[0]).unwrap(), b"hello there");
}

#[test]
fn compares_text_with_aligned_rows_and_binary_by_offset() {
    let d = tempfile::tempdir().unwrap();
    let (a, b) = (d.path().join("a.txt"), d.path().join("b.txt"));
    fs::write(&a, "one\ntwo\nthree\nfour\n").unwrap();
    fs::write(&b, "one\n2\nthree\nfour\nfive\n").unwrap();
    let FileCompare::Text { rows, changed, added, removed, .. } = compare_files(&a, &b, &CompareOpts::default(), &no()).unwrap() else { panic!("text") };
    assert_eq!((changed, added, removed), (1, 1, 0));
    assert_eq!(rows[1].kind, "changed");
    assert_eq!((rows[1].a.as_str(), rows[1].b.as_str()), ("two", "2"));
    assert_eq!(rows.last().unwrap().kind, "added");
    fs::write(&b, "ONE\n  two  \nthree\nfour\n").unwrap();
    assert!(matches!(compare_files(&a, &b, &CompareOpts { ignore_whitespace: true, ignore_case: true }, &no()).unwrap(), FileCompare::Identical { .. }));
    assert!(matches!(compare_files(&a, &a, &CompareOpts::default(), &no()).unwrap(), FileCompare::Identical { .. }));
    let (x, y) = (d.path().join("x.bin"), d.path().join("y.bin"));
    fs::write(&x, [1u8, 2, 0, 4]).unwrap();
    fs::write(&y, [1u8, 2, 0, 9, 9]).unwrap();
    let FileCompare::Binary { first_diff, a_size, b_size } = compare_files(&x, &y, &CompareOpts::default(), &no()).unwrap() else { panic!("binary") };
    assert_eq!((first_diff, a_size, b_size), (Some(3), 4, 5));
}

fn put(p: &Path, s: &str, secs_ago: u64) {
    fs::create_dir_all(p.parent().unwrap()).unwrap();
    fs::write(p, s).unwrap();
    let t = std::time::SystemTime::now() - std::time::Duration::from_secs(secs_ago);
    filetime::set_file_mtime(p, filetime::FileTime::from_system_time(t)).unwrap();
}

#[test]
fn folder_comparison_says_who_has_what() {
    let d = tempfile::tempdir().unwrap();
    let (l, r) = (d.path().join("l"), d.path().join("r"));
    put(&l.join("same.txt"), "x", 5000);
    put(&r.join("same.txt"), "x", 5000);
    put(&l.join("only-left.txt"), "a", 100);
    put(&r.join("only-right/deep.txt"), "b", 100);
    put(&l.join("newer-left.txt"), "new!", 10);
    put(&r.join("newer-left.txt"), "old", 9000);
    put(&l.join("sub/newer-right.txt"), "old", 9000);
    put(&r.join("sub/newer-right.txt"), "new!", 10);
    put(&l.join("pair.txt"), "aaaa", 777);
    put(&r.join("pair.txt"), "bbbb", 777);
    let c = compare_dirs(&l, &r, &DirOpts::default(), &no(), &quiet).unwrap();
    let st = |rel: &str| c.entries.iter().find(|e| e.rel == rel).map(|e| e.status.as_str());
    assert_eq!(st("only-left.txt"), Some("leftOnly"));
    assert_eq!(st("only-right"), Some("rightOnly"));
    assert_eq!(st("only-right/deep.txt"), Some("rightOnly"));
    assert_eq!(st("newer-left.txt"), Some("leftNewer"));
    assert_eq!(st("sub/newer-right.txt"), Some("rightNewer"));
    assert_eq!(st("same.txt"), None);
    assert_eq!(st("pair.txt"), None, "same size and date: taken as the same by default");
    assert_eq!(c.same, 2);
    let c = compare_dirs(&l, &r, &DirOpts { by_content: true, ..DirOpts::default() }, &no(), &quiet).unwrap();
    assert_eq!(c.entries.iter().find(|e| e.rel == "pair.txt").map(|e| e.status.as_str()), Some("different"));
    let flat = compare_dirs(&l, &r, &DirOpts { recursive: false, ..DirOpts::default() }, &no(), &quiet).unwrap();
    assert!(flat.entries.iter().all(|e| !e.rel.contains('/')));
}

#[test]
fn duplicates_are_found_by_content_not_by_name() {
    let d = tempfile::tempdir().unwrap();
    put(&d.path().join("a/photo.jpg"), "same bytes here", 10);
    put(&d.path().join("b/copy of photo.jpg"), "same bytes here", 5);
    put(&d.path().join("b/other.jpg"), "same size!!!!!!", 5);
    put(&d.path().join("c/unique.txt"), "nothing alike but longer", 5);
    put(&d.path().join("c/empty"), "", 5);
    put(&d.path().join("c/empty2"), "", 5);
    let g = find_duplicates(&[d.path().to_path_buf()], &DupOpts::default(), &no(), &quiet).unwrap();
    assert_eq!(g.len(), 1);
    assert_eq!(g[0].files.len(), 2);
    assert!(g[0].files.iter().all(|f| f.path.contains("photo.jpg")));
    let by_size = find_duplicates(&[d.path().to_path_buf()], &DupOpts { by: "size".into(), ..DupOpts::default() }, &no(), &quiet).unwrap();
    assert_eq!(by_size[0].files.len(), 3, "photo, copy and other.jpg are all 15 bytes");
    let with_empty = find_duplicates(&[d.path().to_path_buf()], &DupOpts { min_size: 0, ..DupOpts::default() }, &no(), &quiet).unwrap();
    assert_eq!(with_empty.len(), 2);
    let c = AtomicBool::new(true);
    assert!(find_duplicates(&[d.path().to_path_buf()], &DupOpts::default(), &c, &quiet).is_err());
}

fn make_zip(path: &Path, files: &[(&str, &[u8])]) {
    let mut z = zip::ZipWriter::new(File::create(path).unwrap());
    let opts = zip::write::SimpleFileOptions::default();
    for (n, c) in files {
        z.start_file(*n, opts).unwrap();
        z.write_all(c).unwrap();
    }
    z.finish().unwrap();
}

#[test]
fn content_search_finds_lines_in_files_and_zips() {
    let d = tempfile::tempdir().unwrap();
    put(&d.path().join("a.txt"), "first\nThe Needle is here\nlast", 1);
    put(&d.path().join("b.log"), "needle but a log", 1);
    put(&d.path().join("c.txt"), "nothing", 1);
    fs::write(d.path().join("bin.dat"), b"needle\0\0binary").unwrap();
    make_zip(&d.path().join("pack.zip"), &[("inside/notes.md", b"a line\nanother NEEDLE line\n")]);
    let roots = [d.path().to_path_buf()];
    let run = |o: GrepOpts| {
        let mut hits = Vec::new();
        let s = grep(&roots, &o, &no(), &mut |h| hits.extend(h), &quiet).unwrap();
        (hits, s)
    };
    let (hits, s) = run(GrepOpts { pattern: "needle".into(), ..GrepOpts::default() });
    let at = |p: &str| hits.iter().filter(|h| h.path.ends_with(p)).collect::<Vec<_>>();
    assert_eq!(at("a.txt")[0].line, 2);
    assert_eq!(at("b.log").len(), 1);
    assert_eq!(at("pack.zip")[0].entry.as_deref(), Some("inside/notes.md"));
    assert_eq!(at("pack.zip")[0].line, 2);
    assert!(at("bin.dat").is_empty(), "binary files are skipped");
    assert_eq!(s.hits, 3);
    let (hits, _) = run(GrepOpts { pattern: "needle".into(), masks: "*.txt".into(), include_archives: false, ..GrepOpts::default() });
    assert_eq!(hits.len(), 1);
    let (hits, _) = run(GrepOpts { pattern: "Needle".into(), case_sensitive: true, include_archives: false, ..GrepOpts::default() });
    assert_eq!(hits.len(), 1);
    let (hits, _) = run(GrepOpts { pattern: r"^n\w+dle".into(), regex: true, include_archives: false, ..GrepOpts::default() });
    assert_eq!(hits.len(), 1);
    let (hits, _) = run(GrepOpts { pattern: "need".into(), whole_word: true, ..GrepOpts::default() });
    assert!(hits.is_empty());
    let (_, s) = run(GrepOpts { pattern: "needle".into(), max_hits: 1, ..GrepOpts::default() });
    assert!(s.truncated && s.hits == 1);
    assert!(build_regex(&GrepOpts { pattern: "(".into(), regex: true, ..GrepOpts::default() }).is_err());
    assert!(build_regex(&GrepOpts::default()).is_err());
}

#[test]
fn pictures_are_converted_and_resized() {
    let d = tempfile::tempdir().unwrap();
    let src = d.path().join("pic.png");
    image::RgbaImage::from_fn(200, 100, |x, y| image::Rgba([(x % 256) as u8, (y % 256) as u8, 90, 255])).save(&src).unwrap();
    let o = ConvertOpts { format: "jpeg".into(), max_width: Some(100), suffix: "-small".into(), ..ConvertOpts::default() };
    let r = convert_images(&[src.clone(), d.path().join("missing.png")], &o, &no(), &quiet).unwrap();
    let out = PathBuf::from(r[0].out.clone().unwrap());
    assert!(out.ends_with("pic-small.jpg"));
    let img = image::open(&out).unwrap();
    assert_eq!((img.width(), img.height()), (100, 50));
    assert!(r[1].error.is_some());
    // The same again does not overwrite.
    let r = convert_images(std::slice::from_ref(&src), &o, &no(), &quiet).unwrap();
    assert!(r[0].out.as_ref().unwrap().ends_with("pic-small (2).jpg"));
    let half = convert_images(std::slice::from_ref(&src), &ConvertOpts { format: "bmp".into(), percent: Some(50), out_dir: Some(d.path().join("half")), ..ConvertOpts::default() }, &no(), &quiet).unwrap();
    let img = image::open(half[0].out.as_ref().unwrap()).unwrap();
    assert_eq!((img.width(), img.height()), (100, 50));
    // Converting a picture to its own format in its own folder with no suffix would replace it.
    let same = convert_images(std::slice::from_ref(&src), &ConvertOpts { format: "png".into(), ..ConvertOpts::default() }, &no(), &quiet).unwrap();
    assert!(same[0].error.is_some());
    let webp = convert_images(&[src], &ConvertOpts { format: "webp".into(), ..ConvertOpts::default() }, &no(), &quiet).unwrap();
    assert!(webp[0].error.is_none(), "{:?}", webp[0].error);
}

#[test]
fn viewer_reads_and_finds_both_ways() {
    let d = tempfile::tempdir().unwrap();
    let f = d.path().join("big.txt");
    let mut data = vec![b'a'; 3 * 1024 * 1024];
    data[1_500_000..1_500_006].copy_from_slice(b"Needle");
    data[2_900_000..2_900_006].copy_from_slice(b"needle");
    fs::write(&f, &data).unwrap();
    assert_eq!(view_read(&f, 1_500_000, 6).unwrap(), b"Needle");
    assert_eq!(view_read(&f, 3 * 1024 * 1024 - 2, 100).unwrap().len(), 2);
    assert_eq!(view_find(&f, b"needle", 0, false, false, &no()).unwrap(), Some(2_900_000));
    assert_eq!(view_find(&f, b"needle", 0, false, true, &no()).unwrap(), Some(1_500_000));
    assert_eq!(view_find(&f, b"needle", 3 * 1024 * 1024, true, true, &no()).unwrap(), Some(2_900_000));
    assert_eq!(view_find(&f, b"needle", 2_900_000, true, true, &no()).unwrap(), Some(1_500_000));
    assert_eq!(view_find(&f, b"needle", 1_500_000, true, true, &no()).unwrap(), None);
    assert_eq!(view_find(&f, b"nope", 0, false, true, &no()).unwrap(), None);
    // A match that straddles the 1 MB reading window.
    let g = d.path().join("edge.bin");
    let mut e = vec![0u8; 2 * 1024 * 1024];
    e[(1 << 20) - 3..(1 << 20) + 3].copy_from_slice(b"abcdef");
    fs::write(&g, &e).unwrap();
    assert_eq!(view_find(&g, b"abcdef", 0, false, false, &no()).unwrap(), Some((1 << 20) - 3));
    assert_eq!(view_find(&g, b"abcdef", 2 << 20, true, false, &no()).unwrap(), Some((1 << 20) - 3));
}

#[test]
fn view_read_past_eof_zero_needle_and_300_file_dedupe_meet_budget() {
    let d = tempfile::tempdir().unwrap();
    let small = d.path().join("small.txt");
    fs::write(&small, b"hello").unwrap();
    assert!(crate::test_strict::strict_ok("ft.past_eof", view_read(&small, 10_000, 64)).is_empty());
    assert_eq!(crate::test_strict::strict_ok("ft.empty_needle", view_find(&small, b"", 0, false, false, &no())), None);

    let corpus = d.path().join("dedupe");
    fs::create_dir_all(&corpus).unwrap();
    for i in 0..300 {
        let body = format!("payload-group-{}", i % 30);
        fs::write(corpus.join(format!("item_{i:03}.dat")), body).unwrap();
    }
    let groups = crate::test_strict::strict_budget_ms("ft.dedupe_300", 400, || {
        crate::test_strict::strict_ok(
            "ft.dedupe_300_run",
            find_duplicates(&[corpus], &DupOpts { min_size: 1, ..DupOpts::default() }, &no(), &quiet),
        )
    });
    assert_eq!(groups.len(), 30);
}
