use super::*;

#[test]
fn newest_comes_first_then_by_name() {
    let item = |name: &str, t: i64| BinItem { id: name.into(), name: name.into(), original_parent: None, deleted: Some(t), size: None, entries: None, is_dir: false, path: None };
    let mut v = vec![item("b", 1), item("a", 5), item("C", 5)];
    newest_first(&mut v);
    assert_eq!(v.iter().map(|i| i.name.as_str()).collect::<Vec<_>>(), ["a", "C", "b"]);
}


#[test]
fn a_recycle_record_of_either_version_is_read() {
    let name: Vec<u16> = "C:\\Users\\me\\Videos\\clip.mp4".encode_utf16().collect();
    let filetime = (1_700_000_000u64 + 11_644_473_600) * 10_000_000;
    let mut v1 = Vec::new();
    v1.extend(1u64.to_le_bytes());
    v1.extend(4096u64.to_le_bytes());
    v1.extend(filetime.to_le_bytes());
    let mut field = vec![0u8; 520];
    for (i, u) in name.iter().enumerate() {
        field[i * 2..i * 2 + 2].copy_from_slice(&u.to_le_bytes());
    }
    v1.extend(&field);
    let want = RecycleRecord { original: "C:\\Users\\me\\Videos\\clip.mp4".into(), size: 4096, deleted: 1_700_000_000 };
    assert_eq!(parse_recycle_record(&v1), Some(want));

    let mut v2 = Vec::new();
    v2.extend(2u64.to_le_bytes());
    v2.extend(4096u64.to_le_bytes());
    v2.extend(filetime.to_le_bytes());
    v2.extend(((name.len() + 1) as u32).to_le_bytes());
    for u in name.iter().chain(std::iter::once(&0u16)) {
        v2.extend(u.to_le_bytes());
    }
    assert_eq!(parse_recycle_record(&v2).unwrap().original, "C:\\Users\\me\\Videos\\clip.mp4");
    // Damaged or unknown ones are skipped, not guessed at.
    assert!(parse_recycle_record(&v2[..20]).is_none());
    let mut v3 = v2.clone();
    v3[0] = 9;
    assert!(parse_recycle_record(&v3).is_none());
}

#[test]
fn an_item_is_matched_to_its_record_by_path_and_time() {
    let rec = |p: &str, t: i64| RecycleRecord { original: p.into(), size: 1, deleted: t };
    let records = vec![
        (rec("C:\\Users\\me\\a.txt", 100), "old"),
        (rec("C:\\Users\\me\\a.txt", 5000), "new"),
        (rec("C:\\Users\\me\\b.txt", 5000), "other"),
    ];
    assert_eq!(match_record(&records, "c:/users/me/", "a.txt", 5001), Some(&"new"));
    assert_eq!(match_record(&records, "C:\\Users\\me", "a.txt", 99), Some(&"old"));
    assert_eq!(match_record(&records, "C:\\Users\\me", "a.txt", 3000), None, "nothing close in time");
    assert_eq!(match_record(&records, "C:\\Users\\you", "a.txt", 5000), None);
}

#[cfg(all(unix, not(target_os = "macos")))]
#[test]
fn the_linux_trash_is_listed_and_emptied_for_real() {
    // Uses the real trash of this user, but only touches what the test put there itself.
    let dir = tempfile::tempdir_in(std::env::var("HOME").map(std::path::PathBuf::from).unwrap_or_else(|_| std::env::temp_dir())).unwrap();
    let f = dir.path().join("fast-trashbin-test-file.txt");
    std::fs::write(&f, b"hello").unwrap();
    if crate::platform::trash(std::slice::from_ref(&f)).is_err() {
        return; // no usable trash here
    }
    let bin = list().unwrap();
    let mine: Vec<_> = bin.items.iter().filter(|i| i.name == "fast-trashbin-test-file.txt").collect();
    assert!(!mine.is_empty(), "the trashed file is listed");
    let item = mine[0].clone();
    assert_eq!(item.original_parent.as_deref(), dir.path().to_str());
    assert_eq!(item.size, Some(5));
    assert!(item.path.as_deref().is_some_and(|p| std::path::Path::new(p).exists()), "{item:?}");
    // Put back.
    assert_eq!(restore(std::slice::from_ref(&item.id)).unwrap(), 1);
    assert_eq!(std::fs::read(&f).unwrap(), b"hello");
    // Trash again and delete for good.
    crate::platform::trash(std::slice::from_ref(&f)).unwrap();
    let id = list().unwrap().items.into_iter().find(|i| i.name == "fast-trashbin-test-file.txt").unwrap().id;
    assert_eq!(purge(&[id]).unwrap(), 1);
    assert!(!f.exists());
}

#[test]
fn finds_the_account_id_in_whoami_output() {
    assert_eq!(sid_from_whoami("\"DESKTOP-1\\me\",\"S-1-5-21-111-222-333-1001\"\r\n").as_deref(), Some("S-1-5-21-111-222-333-1001"));
    assert_eq!(sid_from_whoami("nothing"), None);
}

#[cfg(windows)]
#[test]
fn recycle_data_path_validation_rejects_unsafe_paths() {
    let roots = vec![std::path::PathBuf::from(r"C:\$Recycle.Bin")];
    let sid = Some("S-1-5-21-111-222-333-1001");
    assert!(imp::is_safe_recycle_data_path(std::path::Path::new(r"C:\$Recycle.Bin\S-1-5-21-111-222-333-1001\$RABC123.pub"), &roots, sid));
    // Case-insensitive match on Windows
    assert!(imp::is_safe_recycle_data_path(std::path::Path::new(r"c:\$recycle.bin\s-1-5-21-111-222-333-1001\$Rxyz"), &roots, sid));
    // Rejects wrong prefix, metadata file, empty rest, wrong SID, nested child, foreign root
    assert!(!imp::is_safe_recycle_data_path(std::path::Path::new(r"C:\$Recycle.Bin\S-1-5-21-111-222-333-1001\$IABC123.pub"), &roots, sid));
    assert!(!imp::is_safe_recycle_data_path(std::path::Path::new(r"C:\$Recycle.Bin\S-1-5-21-111-222-333-1001\$R"), &roots, sid));
    assert!(!imp::is_safe_recycle_data_path(std::path::Path::new(r"C:\$Recycle.Bin\S-1-5-21-999\$RABC123.pub"), &roots, sid));
    assert!(!imp::is_safe_recycle_data_path(std::path::Path::new(r"C:\$Recycle.Bin\S-1-5-21-111-222-333-1001\$RDIR\child"), &roots, sid));
    assert!(!imp::is_safe_recycle_data_path(std::path::Path::new(r"C:\Users\me\secret.txt"), &roots, sid));
    assert!(!imp::is_safe_recycle_data_path(std::path::Path::new(r"D:\$Recycle.Bin\S-1-5-21-111-222-333-1001\$RABC.txt"), &roots, sid));
}

#[cfg(any(windows, all(unix, not(target_os = "macos"), not(target_os = "ios"), not(target_os = "android"))))]
#[test]
fn force_remove_handles_readonly_files_nested_dirs_and_missing_paths() {
    let dir = tempfile::tempdir().unwrap();
    let nested = dir.path().join("folder/sub");
    std::fs::create_dir_all(&nested).unwrap();
    let ro = nested.join("readonly.txt");
    std::fs::write(&ro, b"locked").unwrap();
    let mut perms = std::fs::metadata(&ro).unwrap().permissions();
    perms.set_readonly(true);
    std::fs::set_permissions(&ro, perms).unwrap();

    let target = dir.path().join("folder");
    let start = std::time::Instant::now();
    imp::remove_entry_force(&target).unwrap();
    assert!(!target.exists());
    assert!(start.elapsed().as_millis() < 1000, "direct removal should be near-instant");
    // Missing path is a clean no-op.
    imp::remove_entry_force(&target).unwrap();
}
