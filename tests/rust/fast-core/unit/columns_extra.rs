use super::*;
use std::io::Write;

fn keys(k: &[&str]) -> Box<dyn Fn(&str) -> bool> {
    let k: Vec<String> = k.iter().map(|s| s.to_string()).collect();
    Box::new(move |x: &str| k.iter().any(|y| y == x))
}

type ProbeFn = fn(&Path, &dyn Fn(&str) -> bool, &mut Out);

fn run(f: ProbeFn, path: &Path, k: &[&str]) -> Out {
    let mut out = Out::new();
    f(path, &*keys(k), &mut out);
    out
}

#[test]
fn modes_read_like_ls() {
    assert_eq!(mode_text(0o100644, false, false), "-rw-r--r--");
    assert_eq!(mode_text(0o40755, true, false), "drwxr-xr-x");
    assert_eq!(mode_text(0o104755, false, false), "-rwsr-xr-x");
    assert_eq!(mode_text(0o101777, false, false), "-rwxrwxrwt");
}

#[cfg(unix)]
#[test]
fn permissions_owner_and_folder_counts() {
    use std::os::unix::fs::PermissionsExt;
    let d = tempfile::tempdir().unwrap();
    let f = d.path().join("run.sh");
    fs::write(&f, "#!/usr/bin/env python3\nprint(1)\n").unwrap();
    fs::set_permissions(&f, fs::Permissions::from_mode(0o750)).unwrap();
    let v = run(file_system, &f, &["permsOctal", "permsText", "executable", "ownerName", "groupName", "inode", "links", "changed", "readOnly"]);
    assert_eq!(v["permsOctal"], "750");
    assert_eq!(v["permsText"], "-rwxr-x---");
    assert_eq!(v["executable"], "Yes");
    assert!(!v["ownerName"].is_empty() && !v["groupName"].is_empty());
    assert_eq!(v["links"], "1");
    assert!(v["inode"].parse::<u64>().is_ok() && v["changed"].parse::<i64>().is_ok());
    assert!(!v.contains_key("readOnly"));
    fs::create_dir(d.path().join("sub")).unwrap();
    fs::write(d.path().join(".hid"), "x").unwrap();
    let c = run(file_system, d.path(), &["filesInside", "foldersInside", "hiddenInside"]);
    assert_eq!((c["filesInside"].as_str(), c["foldersInside"].as_str(), c["hiddenInside"].as_str()), ("2", "1", "1"));
}

#[test]
fn content_is_recognised_by_its_bytes() {
    assert_eq!(detect(b"\x89PNG\r\n\x1a\nxxxx"), Some("PNG picture"));
    assert_eq!(detect(b"%PDF-1.7\n"), Some("PDF document"));
    assert_eq!(detect(b"RIFF\0\0\0\0WAVEfmt "), Some("WAV audio"));
    assert_eq!(detect(b"\0\0\0\x18ftypheic\0\0\0\0"), Some("HEIC picture"));
    assert_eq!(detect(b"\xCA\xFE\xBA\xBE\0\0\0\x34"), Some("Java class"));
    assert_eq!(detect(b"\xCA\xFE\xBA\xBE\0\0\0\x02"), Some("macOS universal program"));
    assert_eq!(detect(b"<!DOCTYPE html><html>"), Some("HTML document"));
    assert_eq!(detect(b"<?xml version='1.0'?><svg/>"), Some("SVG picture"));
    assert_eq!(detect(b"hello world\n"), Some("Plain text"));
    assert_eq!(detect(b"\x01\x02\0\x03"), Some("Binary data"));
    assert_eq!(detect(b""), None);
}

#[test]
fn text_facts() {
    let d = tempfile::tempdir().unwrap();
    let f = d.path().join("a.txt");
    fs::write(&f, "one two\r\nthree\r\nfour").unwrap();
    let v = run(content, &f, &["detected", "textOrBinary", "encoding", "lineEndings", "lines", "words"]);
    assert_eq!(v["detected"], "Plain text");
    assert_eq!(v["textOrBinary"], "Text");
    assert_eq!(v["encoding"], "ASCII");
    assert_eq!(v["lineEndings"], "Windows (CRLF)");
    assert_eq!(v["lines"], "3");
    assert_eq!(v["words"], "4");
    let s = d.path().join("run");
    fs::write(&s, "#!/usr/bin/env -S python3 -u\nx\n").unwrap();
    assert_eq!(run(content, &s, &["interpreter"])["interpreter"], "python3");
    fs::write(&f, "héllo\n").unwrap();
    assert_eq!(run(content, &f, &["encoding"])["encoding"], "UTF-8");
    fs::write(&f, b"\xEF\xBB\xBFhi").unwrap();
    assert_eq!(run(content, &f, &["encoding"])["encoding"], "UTF-8 with BOM");
    assert_eq!(line_endings(b"a\nb\r\nc"), Some("Mixed"));
    assert_eq!(line_endings(b"abc"), None);
    let b = d.path().join("b.bin");
    fs::write(&b, [0u8, 1, 2, 3]).unwrap();
    let v = run(content, &b, &["textOrBinary", "encoding", "lines"]);
    assert_eq!(v["textOrBinary"], "Binary");
    assert!(!v.contains_key("encoding") && !v.contains_key("lines"));
}

#[test]
fn checksums_match_known_values() {
    let d = tempfile::tempdir().unwrap();
    let f = d.path().join("abc");
    fs::write(&f, "abc").unwrap();
    let v = run(hashes, &f, &["sha256", "sha1", "md5", "crc32"]);
    assert_eq!(v["sha256"], "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad");
    assert_eq!(v["sha1"], "a9993e364706816aba3e25717850c26c9cd0d89d");
    assert_eq!(v["md5"], "900150983cd24fb0d6963f7d28e17f72");
    assert_eq!(v["crc32"], "352441c2");
    assert_eq!(run(hashes, &f, &["md5"]).len(), 1, "only what was asked for");
    assert!(run(hashes, d.path(), &["md5"]).is_empty(), "folders have none");
}

fn make_zip(path: &Path, files: &[(&str, &str)]) {
    let mut z = zip::ZipWriter::new(File::create(path).unwrap());
    let opts = zip::write::SimpleFileOptions::default().compression_method(zip::CompressionMethod::Deflated);
    for (n, c) in files {
        z.start_file(*n, opts).unwrap();
        z.write_all(c.as_bytes()).unwrap();
    }
    z.finish().unwrap();
}

#[test]
fn office_documents_give_their_properties() {
    let d = tempfile::tempdir().unwrap();
    let f = d.path().join("report.docx");
    make_zip(
        &f,
        &[
            ("docProps/core.xml", r#"<cp:coreProperties><dc:title>Q3 &amp; Q4</dc:title><dc:creator>Ada</dc:creator><cp:lastModifiedBy>Bob</cp:lastModifiedBy><dcterms:created xsi:type="dcterms:W3CDTF">2024-05-09T14:03:22Z</dcterms:created></cp:coreProperties>"#),
            ("docProps/app.xml", "<Properties><Application>Microsoft Office Word</Application><Pages>12</Pages><Words>3400</Words><Company>Acme</Company></Properties>"),
        ],
    );
    let v = run(documents, &f, &["docTitle", "docAuthor", "docLastBy", "docApp", "docPages", "docWords", "docCompany", "docCreated", "docSlides"]);
    assert_eq!(v["docTitle"], "Q3 & Q4");
    assert_eq!((v["docAuthor"].as_str(), v["docLastBy"].as_str()), ("Ada", "Bob"));
    assert_eq!((v["docApp"].as_str(), v["docPages"].as_str(), v["docWords"].as_str(), v["docCompany"].as_str()), ("Microsoft Office Word", "12", "3400", "Acme"));
    assert_eq!(v["docCreated"], "1715263402000");
    assert!(!v.contains_key("docSlides"));
}

#[test]
fn opendocument_and_pdf_properties() {
    let d = tempfile::tempdir().unwrap();
    let f = d.path().join("memo.odt");
    make_zip(&f, &[("meta.xml", r#"<office:meta><dc:title>Memo</dc:title><meta:initial-creator>Cy</meta:initial-creator><meta:document-statistic meta:page-count="3" meta:word-count="250"/></office:meta>"#)]);
    let v = run(documents, &f, &["docTitle", "docAuthor", "docPages", "docWords"]);
    assert_eq!((v["docTitle"].as_str(), v["docAuthor"].as_str(), v["docPages"].as_str(), v["docWords"].as_str()), ("Memo", "Cy", "3", "250"));

    let p = d.path().join("a.pdf");
    fs::write(
        &p,
        "%PDF-1.4\n1 0 obj<</Type/Catalog/Pages 2 0 R>>endobj\n2 0 obj<</Type /Pages/Count 2/Kids[3 0 R 4 0 R]>>endobj\n3 0 obj<</Type/Page/Parent 2 0 R>>endobj\n4 0 obj<</Type /Page /Parent 2 0 R>>endobj\n5 0 obj<</Title(A \\(b\\) \\101)/Author<FEFF00480069>/CreationDate(D:20240509140322+02'00')/Producer(LibreOffice)>>endobj\n%%EOF",
    )
    .unwrap();
    let v = run(documents, &p, &["docTitle", "docAuthor", "docPages", "docApp", "docCreated"]);
    assert_eq!(v["docTitle"], "A (b) A");
    assert_eq!(v["docAuthor"], "Hi");
    assert_eq!(v["docPages"], "2");
    assert_eq!(v["docApp"], "LibreOffice");
    assert_eq!(v["docCreated"], "1715256202000", "two hours ahead of UTC");
}

#[test]
fn zip_contents_and_compression() {
    let d = tempfile::tempdir().unwrap();
    let f = d.path().join("a.zip");
    make_zip(&f, &[("a.txt", &"x".repeat(10_000)), ("b.txt", &"y".repeat(10_000))]);
    let v = run(archive, &f, &["archiveItems", "archiveSize", "archiveRatio"]);
    assert_eq!(v["archiveItems"], "2");
    assert_eq!(v["archiveSize"], "20000");
    assert!(v["archiveRatio"].parse::<u32>().unwrap() < 5);
}

#[test]
fn programs_say_what_they_are() {
    let d = tempfile::tempdir().unwrap();
    // A tiny PE header for an x64 console program built in 2020.
    let mut pe = vec![0u8; 0x200];
    pe[..2].copy_from_slice(b"MZ");
    pe[0x3C..0x40].copy_from_slice(&0x80u32.to_le_bytes());
    pe[0x80..0x84].copy_from_slice(b"PE\0\0");
    pe[0x84..0x86].copy_from_slice(&0x8664u16.to_le_bytes());
    pe[0x88..0x8C].copy_from_slice(&1_600_000_000u32.to_le_bytes());
    pe[0x80 + 24 + 68..0x80 + 24 + 70].copy_from_slice(&3u16.to_le_bytes());
    for (key, val) in [("CompanyName", "Acme Ltd"), ("FileVersion", "1.2.3.4")] {
        pe.extend([0u8; 6]);
        pe.extend(key.encode_utf16().flat_map(|u| u.to_le_bytes()));
        pe.extend([0, 0, 0, 0]);
        pe.extend(val.encode_utf16().flat_map(|u| u.to_le_bytes()));
        pe.extend([0, 0]);
    }
    let f = d.path().join("tool.exe");
    fs::write(&f, &pe).unwrap();
    let v = run(programs, &f, &["exeArch", "exeType", "exeSubsystem", "exeCompiled", "exeCompany", "exeVersion", "exeProduct"]);
    assert_eq!(v["exeArch"], "x64 (64-bit)");
    assert_eq!(v["exeType"], "Windows program");
    assert_eq!(v["exeSubsystem"], "Console");
    assert_eq!(v["exeCompiled"], "1600000000000");
    assert_eq!((v["exeCompany"].as_str(), v["exeVersion"].as_str()), ("Acme Ltd", "1.2.3.4"));
    assert!(!v.contains_key("exeProduct"));

    let mut elf = vec![0u8; 64];
    elf[..4].copy_from_slice(b"\x7FELF");
    elf[4] = 2;
    elf[5] = 1;
    elf[16..18].copy_from_slice(&3u16.to_le_bytes());
    elf[18..20].copy_from_slice(&0xB7u16.to_le_bytes());
    let so = d.path().join("libx.so");
    fs::write(&so, &elf).unwrap();
    let v = run(programs, &so, &["exeArch", "exeType"]);
    assert_eq!((v["exeArch"].as_str(), v["exeType"].as_str()), ("ARM64 (64-bit)", "Linux shared library"));
    let plain = d.path().join("x.txt");
    fs::write(&plain, "hi").unwrap();
    assert!(run(programs, &plain, &["exeArch", "exeType"]).is_empty());
}
