use super::*;

fn no() -> AtomicBool {
    AtomicBool::new(false)
}

fn tree(root: &Path) {
    fs::create_dir_all(root.join("docs/deep")).unwrap();
    fs::write(root.join("a.txt"), b"alpha").unwrap();
    fs::write(root.join("docs/b.txt"), b"bravo").unwrap();
    fs::write(root.join("docs/deep/c.bin"), vec![7u8; 600_000]).unwrap();
    fs::create_dir(root.join("empty")).unwrap();
}

#[test]
fn recognizes_archive_names() {
    assert_eq!(format_of(Path::new("x.ZIP")), Some(Format::Zip));
    assert_eq!(format_of(Path::new("x.tar.gz")), Some(Format::TarGz));
    assert_eq!(format_of(Path::new("x.tgz")), Some(Format::TarGz));
    assert_eq!(format_of(Path::new("x.tar")), Some(Format::Tar));
    assert_eq!(format_of(Path::new("x.txt")), None);
    assert_eq!(stem_of(Path::new("/a/photos.tar.gz")), "photos");
    assert_eq!(stem_of(Path::new("/a/v1.2.zip")), "v1.2");
}

#[test]
fn zip_round_trip_keeps_files_folders_and_empty_folders() {
    let tmp = tempfile::tempdir().unwrap();
    let src = tmp.path().join("project");
    tree(&src);
    let zip = tmp.path().join("project.zip");
    let made = compress(std::slice::from_ref(&src), &zip, &no()).unwrap();
    assert_eq!(made.files, 3);
    assert!(fs::metadata(&zip).unwrap().len() < 100_000, "the repeated bytes compress");

    let out = tmp.path().join("out");
    let done = extract(&zip, &out, &no()).unwrap();
    assert_eq!(done.files, 3);
    assert_eq!(fs::read(out.join("project/a.txt")).unwrap(), b"alpha");
    assert_eq!(fs::read(out.join("project/docs/deep/c.bin")).unwrap().len(), 600_000);
    assert!(out.join("project/empty").is_dir());
}

#[test]
fn several_sources_go_in_by_name() {
    let tmp = tempfile::tempdir().unwrap();
    fs::write(tmp.path().join("one.txt"), b"1").unwrap();
    fs::write(tmp.path().join("two.txt"), b"2").unwrap();
    let sources = vec![tmp.path().join("one.txt"), tmp.path().join("two.txt")];
    let dest = default_zip_path(&sources).unwrap();
    assert_eq!(dest.file_name().unwrap(), "Archive.zip");
    compress(&sources, &dest, &no()).unwrap();
    let out = tmp.path().join("out");
    extract(&dest, &out, &no()).unwrap();
    assert_eq!(fs::read(out.join("two.txt")).unwrap(), b"2");
}

#[test]
fn default_names_do_not_overwrite() {
    let tmp = tempfile::tempdir().unwrap();
    let file = tmp.path().join("report.txt");
    fs::write(&file, b"x").unwrap();
    assert_eq!(default_zip_path(std::slice::from_ref(&file)).unwrap().file_name().unwrap(), "report.zip");
    fs::write(tmp.path().join("report.zip"), b"taken").unwrap();
    assert_eq!(default_zip_path(std::slice::from_ref(&file)).unwrap().file_name().unwrap(), "report (2).zip");
    let zip = tmp.path().join("pack.zip");
    assert_eq!(default_folder(&zip).unwrap().file_name().unwrap(), "pack");
    fs::create_dir(tmp.path().join("pack")).unwrap();
    assert_eq!(default_folder(&zip).unwrap().file_name().unwrap(), "pack (2)");
}

#[test]
fn cannot_compress_a_folder_into_itself() {
    let tmp = tempfile::tempdir().unwrap();
    let dir = tmp.path().join("d");
    fs::create_dir(&dir).unwrap();
    let err = compress(std::slice::from_ref(&dir), &dir.join("d.zip"), &no()).unwrap_err();
    assert!(err.to_string().contains("itself"));
}

#[test]
fn cancelling_leaves_no_half_written_file() {
    let tmp = tempfile::tempdir().unwrap();
    let src = tmp.path().join("project");
    tree(&src);
    let zip = tmp.path().join("project.zip");
    let stop = AtomicBool::new(true);
    assert!(compress(&[src], &zip, &stop).is_err());
    assert!(!zip.exists());
}

#[test]
fn progress_is_reported_and_ends_complete() {
    let tmp = tempfile::tempdir().unwrap();
    let src = tmp.path().join("project");
    tree(&src);
    let zip = tmp.path().join("project.zip");
    let mut seen = Vec::new();
    compress_with(&[src], &zip, &no(), &mut |done, total, name| seen.push((done, total, name.to_string()))).unwrap();
    assert_eq!(seen.first().map(|s| (s.0, s.1)), Some((0, 3)));
    assert_eq!(seen.last().map(|s| (s.0, s.1)), Some((3, 3)));
    assert!(seen.windows(2).all(|w| w[0].0 <= w[1].0), "never goes backwards");

    let mut entries = 0;
    extract_with(&zip, &tmp.path().join("out"), &no(), &mut |_, total, _| entries = total).unwrap();
    assert!(entries >= 3);
}

#[test]
fn zip_times_are_local_wall_clock() {
    // A file changed "now" must not come out hours away from now.
    let z = zip_time(std::time::SystemTime::now()).unwrap();
    let local = chrono::Local::now();
    use chrono::Timelike;
    assert_eq!(z.hour() as u32, local.hour());
}

#[test]
fn paths_that_climb_out_are_refused() {
    assert_eq!(safe_relative("a/b.txt"), Some(PathBuf::from("a/b.txt")));
    assert_eq!(safe_relative("./a//b"), Some(PathBuf::from("a/b")));
    assert_eq!(safe_relative("a\\b.txt"), Some(PathBuf::from("a/b.txt")));
    assert_eq!(safe_relative("../evil"), None);
    assert_eq!(safe_relative("a/../../evil"), None);
    assert_eq!(safe_relative("/etc/passwd"), Some(PathBuf::from("etc/passwd")));
    assert_eq!(safe_relative("C:\\Windows\\x"), None);
    assert_eq!(safe_relative(""), None);
    assert_eq!(safe_relative("/"), None);
}

#[test]
fn a_zip_that_tries_to_escape_is_contained() {
    let tmp = tempfile::tempdir().unwrap();
    let path = tmp.path().join("evil.zip");
    {
        let mut z = zip::ZipWriter::new(File::create(&path).unwrap());
        let o = zip::write::SimpleFileOptions::default();
        z.start_file("../escaped.txt", o).unwrap();
        z.write_all(b"bad").unwrap();
        z.start_file("fine.txt", o).unwrap();
        z.write_all(b"ok").unwrap();
        z.finish().unwrap();
    }
    let out = tmp.path().join("out");
    let done = extract(&path, &out, &no()).unwrap();
    assert_eq!(done.refused, 1);
    assert_eq!(done.files, 1);
    assert!(!tmp.path().join("escaped.txt").exists());
    assert_eq!(fs::read(out.join("fine.txt")).unwrap(), b"ok");
}

#[test]
fn a_cloaked_zip_whose_two_headers_disagree_is_refused() {
    // The central directory (what is listed and checked) says one name; the local header (what a streaming
    // reader writes) says another. Nothing may be written.
    let tmp = tempfile::tempdir().unwrap();
    let path = tmp.path().join("cloaked.zip");
    {
        let mut z = zip::ZipWriter::new(File::create(&path).unwrap());
        z.start_file("report.pdf", zip::write::SimpleFileOptions::default()).unwrap();
        z.write_all(b"payload").unwrap();
        z.finish().unwrap();
    }
    let mut bytes = fs::read(&path).unwrap();
    let name = b"report.pdf";
    let last = bytes.windows(name.len()).rposition(|w| w == name).unwrap();
    bytes[last..last + name.len()].copy_from_slice(b"run_job.sh");
    fs::write(&path, &bytes).unwrap();
    let out = tmp.path().join("out");
    assert!(extract(&path, &out, &no()).is_err());
    assert!(!out.join("run_job.sh").exists() && !out.join("report.pdf").exists());
    // The same archive made properly still extracts.
    let good = tmp.path().join("good.zip");
    {
        let mut z = zip::ZipWriter::new(File::create(&good).unwrap());
        z.start_file("report.pdf", zip::write::SimpleFileOptions::default()).unwrap();
        z.write_all(b"payload").unwrap();
        z.finish().unwrap();
    }
    assert_eq!(extract(&good, &tmp.path().join("ok"), &no()).unwrap().files, 1);
}

#[test]
fn existing_files_are_not_replaced() {
    let tmp = tempfile::tempdir().unwrap();
    let src = tmp.path().join("p");
    fs::create_dir(&src).unwrap();
    fs::write(src.join("a.txt"), b"from the archive").unwrap();
    let zip = tmp.path().join("p.zip");
    compress(&[src], &zip, &no()).unwrap();
    let out = tmp.path().join("out");
    fs::create_dir_all(out.join("p")).unwrap();
    fs::write(out.join("p/a.txt"), b"mine").unwrap();
    extract(&zip, &out, &no()).unwrap();
    assert_eq!(fs::read(out.join("p/a.txt")).unwrap(), b"mine");
}

fn make_tar(path: &Path, gz: bool, entries: &[(&str, &[u8])]) {
    let file = File::create(path).unwrap();
    let writer: Box<dyn Write> = if gz { Box::new(flate2::write::GzEncoder::new(file, flate2::Compression::fast())) } else { Box::new(file) };
    let mut b = tar::Builder::new(writer);
    for (name, data) in entries {
        let mut h = tar::Header::new_gnu();
        h.set_size(data.len() as u64);
        h.set_mode(0o644);
        h.set_cksum();
        b.append_data(&mut h, name, *data).unwrap();
    }
    b.into_inner().unwrap().flush().unwrap();
}

#[test]
fn unpacks_tar_and_tar_gz() {
    let tmp = tempfile::tempdir().unwrap();
    for (file, gz) in [("a.tar", false), ("b.tar.gz", true)] {
        let archive = tmp.path().join(file);
        make_tar(&archive, gz, &[("dir/one.txt", b"1"), ("two.txt", b"22")]);
        let out = tmp.path().join(format!("out-{file}"));
        let done = extract(&archive, &out, &no()).unwrap();
        assert_eq!(done.files, 2, "{file}");
        assert_eq!(fs::read(out.join("dir/one.txt")).unwrap(), b"1");
        assert_eq!(fs::read(out.join("two.txt")).unwrap(), b"22");
    }
}

#[test]
fn unsupported_and_corrupt_archives_fail_cleanly() {
    let tmp = tempfile::tempdir().unwrap();
    let rar = tmp.path().join("x.rar");
    fs::write(&rar, b"x").unwrap();
    // A rar goes through 7-Zip when it is installed, so it may say either thing, but never succeed.
    let msg = extract(&rar, &tmp.path().join("o1"), &no()).unwrap_err().to_string();
    assert!(msg.contains("7-Zip") || msg.contains("could not be"), "{msg}");
    let odd = tmp.path().join("x.xyz");
    fs::write(&odd, b"x").unwrap();
    assert!(extract(&odd, &tmp.path().join("o3"), &no()).unwrap_err().to_string().contains("not supported"));
    let bad = tmp.path().join("bad.zip");
    fs::write(&bad, b"this is not a zip file").unwrap();
    assert!(extract(&bad, &tmp.path().join("o2"), &no()).is_err());
}

#[cfg(unix)]
#[test]
fn symlinks_are_left_out_and_permissions_survive() {
    use std::os::unix::fs::{symlink, PermissionsExt};
    let tmp = tempfile::tempdir().unwrap();
    let src = tmp.path().join("p");
    fs::create_dir(&src).unwrap();
    fs::write(src.join("run.sh"), b"#!/bin/sh").unwrap();
    fs::set_permissions(src.join("run.sh"), fs::Permissions::from_mode(0o755)).unwrap();
    symlink("/etc", src.join("link")).unwrap();
    let zip = tmp.path().join("p.zip");
    let made = compress(&[src], &zip, &no()).unwrap();
    assert_eq!(made.skipped_links, 1);
    let out = tmp.path().join("out");
    extract(&zip, &out, &no()).unwrap();
    assert!(!out.join("p/link").exists());
    assert_eq!(fs::metadata(out.join("p/run.sh")).unwrap().permissions().mode() & 0o777, 0o755);
}

#[test]
fn safe_relative_rejects_ntfs_ads_and_drive_colons() {
    assert!(safe_relative("foo.txt:evilstream").is_none());
    assert!(safe_relative("dir/sub:ads/a.txt").is_none());
    assert!(safe_relative("C:relative.txt").is_none());
    assert!(safe_relative("dir/clean-file.txt").is_some());
}
