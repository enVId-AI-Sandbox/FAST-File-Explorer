use super::*;
use crate::browse::{entries_in, extract_items, index};

fn tmp(name: &str) -> PathBuf {
    let mut id = [0u8; 4];
    let _ = getrandom::fill(&mut id);
    let p = std::env::temp_dir().join(format!("fast-edit-test-{name}-{}", id.iter().map(|b| format!("{b:02x}")).collect::<String>()));
    fs::create_dir_all(&p).unwrap();
    p
}
fn no() -> AtomicBool {
    AtomicBool::new(false)
}
fn names(archive: &Path, dir: &str) -> Vec<String> {
    entries_in(&index(archive).unwrap(), dir, true).into_iter().map(|e| e.name).collect()
}
fn read(archive: &Path, inner: &str) -> String {
    let out = tmp("read");
    extract_items(archive, &[inner.to_string()], &out, &no(), &mut |_, _, _| {}).unwrap();
    let s = fs::read_to_string(out.join(leaf(inner))).unwrap();
    let _ = fs::remove_dir_all(out);
    s
}

/// The same edits on every kind of archive that can be changed.
fn exercise(archive: &Path, work: &Path) {
    let src = work.join("new");
    fs::create_dir_all(src.join("pics")).unwrap();
    fs::write(src.join("hello.txt"), "hello").unwrap();
    fs::write(src.join("pics/p.txt"), "pic").unwrap();
    // add into the top, and into a folder
    add(archive, "", &[src.join("hello.txt"), src.join("pics")], &no(), &mut |_, _, _| {}).unwrap();
    assert!(names(archive, "").contains(&"hello.txt".to_string()) && names(archive, "").contains(&"pics".to_string()), "{:?}", names(archive, ""));
    assert_eq!(read(archive, "pics/p.txt"), "pic");
    // the old content is still intact
    assert_eq!(read(archive, "docs/a.txt"), "alpha");
    // adding the same name again keeps both
    add(archive, "docs", &[src.join("hello.txt")], &no(), &mut |_, _, _| {}).unwrap();
    add(archive, "docs", &[src.join("hello.txt")], &no(), &mut |_, _, _| {}).unwrap();
    assert!(names(archive, "docs").contains(&"hello (2).txt".to_string()), "{:?}", names(archive, "docs"));
    // move a folder inside, and refuse to move it into itself
    let moved = move_within(archive, &["pics".to_string()], "docs", &no(), &mut |_, _, _| {}).unwrap();
    assert_eq!(moved, vec!["docs/pics".to_string()]);
    assert_eq!(read(archive, "docs/pics/p.txt"), "pic");
    assert!(!names(archive, "").contains(&"pics".to_string()));
    assert!(move_within(archive, &["docs".to_string()], "docs/deep", &no(), &mut |_, _, _| {}).is_err());
    // rename a file and a folder
    assert_eq!(rename(archive, "docs/a.txt", "alpha.txt", &no()).unwrap(), "docs/alpha.txt");
    assert_eq!(rename(archive, "docs/pics", "images", &no()).unwrap(), "docs/images");
    assert_eq!(read(archive, "docs/images/p.txt"), "pic");
    assert!(rename(archive, "docs/alpha.txt", "images", &no()).is_err());
    // new folder, then delete a folder with things in it
    assert_eq!(create(archive, "", "fresh", true, &no()).unwrap(), "fresh");
    assert!(names(archive, "").contains(&"fresh".to_string()));
    delete(archive, &["docs/images".to_string(), "hello.txt".to_string()], &no()).unwrap();
    assert!(!names(archive, "docs").contains(&"images".to_string()));
    assert!(!names(archive, "").contains(&"hello.txt".to_string()));
    assert_eq!(read(archive, "docs/alpha.txt"), "alpha");
    // nothing was left behind
    let stray: Vec<_> = fs::read_dir(archive.parent().unwrap()).unwrap().flatten().filter(|e| e.file_name().to_string_lossy().ends_with(".fast-edit")).collect();
    assert!(stray.is_empty());
}

fn base_tree(root: &Path) {
    fs::create_dir_all(root.join("docs/deep")).unwrap();
    fs::write(root.join("docs/a.txt"), "alpha").unwrap();
    fs::write(root.join("docs/deep/b.txt"), "bravo").unwrap();
    fs::write(root.join("top.txt"), "top").unwrap();
}

#[test]
fn zip_can_be_changed() {
    let work = tmp("zip");
    let root = work.join("base");
    base_tree(&root);
    let archive = work.join("t.zip");
    crate::archive::compress(&[root.join("docs"), root.join("top.txt")], &archive, &no()).unwrap();
    exercise(&archive, &work);
    let _ = fs::remove_dir_all(work);
}

#[test]
fn every_kind_of_tar_can_be_changed() {
    let work = tmp("tar");
    let root = work.join("base");
    base_tree(&root);
    for name in ["t.tar", "t.tar.gz", "t.tar.bz2", "t.tar.xz", "t.tbz2", "t.txz"] {
        let archive = work.join(name);
        let f = std::io::BufWriter::new(File::create(&archive).unwrap());
        let sink = match name {
            "t.tar.gz" => Sink::Gz(flate2::write::GzEncoder::new(f, flate2::Compression::fast())),
            "t.tar.bz2" | "t.tbz2" => Sink::Bz(bzip2::write::BzEncoder::new(f, bzip2::Compression::fast())),
            "t.tar.xz" | "t.txz" => Sink::Xz(Box::new(lzma_rust2::XzWriter::new(f, lzma_rust2::XzOptions::with_preset(1)).unwrap())),
            _ => Sink::Plain(f),
        };
        let mut b = tar::Builder::new(sink);
        b.append_dir_all("docs", root.join("docs")).unwrap();
        b.append_path_with_name(root.join("top.txt"), "top.txt").unwrap();
        b.into_inner().unwrap().finish().unwrap();
        exercise(&archive, &work);
    }
    let _ = fs::remove_dir_all(work);
}

#[test]
fn seven_z_can_be_changed_when_seven_zip_is_installed() {
    if !matches!(find_tool(), Some((Tool::SevenZip, _))) {
        return;
    }
    let work = tmp("7z");
    let root = work.join("base");
    base_tree(&root);
    let archive = work.join("t.7z");
    let exe = find_tool().unwrap().1;
    let st = std::process::Command::new(exe).current_dir(&root).args(["a", "-y"]).arg(&archive).arg("*").output().unwrap();
    assert!(st.status.success());
    exercise(&archive, &work);
    let _ = fs::remove_dir_all(work);
}

#[test]
fn wim_can_be_changed_when_seven_zip_is_installed() {
    let Some(exe) = seven_zip() else { return };
    let work = tmp("wim");
    let root = work.join("base");
    base_tree(&root);
    let archive = work.join("t.wim");
    let st = std::process::Command::new(exe).current_dir(&root).args(["a", "-y", "-twim"]).arg(&archive).arg("*").output().unwrap();
    if !st.status.success() {
        return; // this build of 7-Zip cannot write wim
    }
    exercise(&archive, &work);
    let _ = fs::remove_dir_all(work);
}

#[test]
fn formats_nothing_can_write_say_they_are_read_only() {
    let work = tmp("ro");
    for name in ["a.cab", "a.gz", "a.deb", "a.arj", "a.zst"] {
        let p = work.join(name);
        fs::write(&p, b"x").unwrap();
        let e = delete(&p, &["x".into()], &no()).unwrap_err().to_string();
        assert!(e.contains("cannot be changed"), "{name}: {e}");
    }
    let _ = fs::remove_dir_all(work);
}

#[test]
fn a_cancelled_edit_leaves_the_archive_alone() {
    let work = tmp("cancel");
    let root = work.join("base");
    base_tree(&root);
    let archive = work.join("t.zip");
    crate::archive::compress(&[root.join("docs")], &archive, &no()).unwrap();
    let before = fs::read(&archive).unwrap();
    let cancel = AtomicBool::new(true);
    assert!(delete(&archive, &["docs/a.txt".into()], &cancel).is_err());
    assert_eq!(fs::read(&archive).unwrap(), before);
    assert_eq!(fs::read_dir(&work).unwrap().flatten().filter(|e| e.file_name().to_string_lossy().contains("fast-edit")).count(), 0);
    let _ = fs::remove_dir_all(work);
}

#[test]
fn rejects_traversal_names_and_leaves_archive_unchanged() {
    let work = tmp("guard");
    let root = work.join("base");
    base_tree(&root);
    let archive = work.join("t.zip");
    crate::archive::compress(&[root.join("docs")], &archive, &no()).unwrap();
    let snapshot = fs::read(&archive).unwrap();

    for bad_name in ["../escape.txt", "..\\escape.txt", "sub/nested", ""] {
        let r_rename = crate::test_strict::strict_no_panic("edit.bad_rename", || {
            rename(&archive, "docs/a.txt", bad_name, &no())
        });
        let _ = crate::test_strict::strict_err("edit.bad_rename_err", r_rename);
        let r_create = crate::test_strict::strict_no_panic("edit.bad_create", || {
            create(&archive, "docs", bad_name, false, &no())
        });
        let _ = crate::test_strict::strict_err("edit.bad_create_err", r_create);
    }

    assert_eq!(fs::read(&archive).unwrap(), snapshot);
    assert_eq!(
        fs::read_dir(&work)
            .unwrap()
            .flatten()
            .filter(|e| e.file_name().to_string_lossy().contains("fast-edit"))
            .count(),
        0
    );
    let _ = fs::remove_dir_all(work);
}
