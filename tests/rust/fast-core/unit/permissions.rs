use super::*;

#[test]
fn reads_file_and_folder_permissions() {
    let d = tempfile::tempdir().unwrap();
    let file = d.path().join("sample.txt");
    fs::write(&file, b"hello").unwrap();

    let dir_perms = permissions(d.path()).unwrap();
    assert!(dir_perms.is_dir);
    assert_eq!(dir_perms.path, d.path().to_string_lossy());

    let file_perms = permissions(&file).unwrap();
    assert!(!file_perms.is_dir);
    assert_eq!(file_perms.name, "sample.txt");

    #[cfg(windows)]
    {
        assert_eq!(file_perms.kind, "windows");
        assert!(file_perms.owner.is_some());
        let win = file_perms.windows.as_ref().expect("windows ACL expected on NTFS");
        assert!(!win.entries.is_empty());
    }
    #[cfg(unix)]
    {
        assert_eq!(file_perms.kind, "unix");
        let u = file_perms.unix.as_ref().unwrap();
        assert_eq!(u.mode_text.len(), 10);
        assert!(!u.octal.is_empty());
    }
}

#[test]
fn missing_path_errors() {
    let d = tempfile::tempdir().unwrap();
    let err = crate::test_strict::strict_err("permissions.missing", permissions(&d.path().join("does-not-exist")));
    assert!(!err.to_string().is_empty());
}

#[test]
fn parallel_permissions_reads_are_race_free_and_fast() {
    let d = tempfile::tempdir().unwrap();
    let file = d.path().join("concurrent.txt");
    fs::write(&file, b"perm-check").unwrap();
    let p = std::sync::Arc::new(file);

    crate::test_strict::strict_budget_ms("permissions.concurrent_24_reads", 800, || {
        crate::test_strict::strict_concurrent("permissions.read", 6, move |_| {
            for _ in 0..4 {
                let info = crate::test_strict::strict_ok("permissions.read", permissions(&p));
                assert!(!info.is_dir);
            }
        });
    });
}

#[test]
fn set_readonly_and_attributes_modify_metadata_cleanly() {
    let d = tempfile::tempdir().unwrap();
    let file = d.path().join("attr_edit.txt");
    fs::write(&file, b"editable").unwrap();

    set_readonly(&file, true).unwrap();
    assert!(permissions(&file).unwrap().readonly);

    set_attributes(&file, Some(false), Some(true), Some(true)).unwrap();
    assert!(!permissions(&file).unwrap().readonly);

    #[cfg(windows)]
    {
        let det = crate::details::details(&file, &[]).unwrap();
        assert!(det.attributes.iter().any(|a| a == "Hidden"), "expected Hidden attribute in {:?}", det.attributes);
        assert!(det.attributes.iter().any(|a| a == "Archive"), "expected Archive attribute in {:?}", det.attributes);
        set_attributes(&file, Some(false), Some(false), Some(false)).unwrap();
    }
    #[cfg(unix)]
    {
        set_unix_mode(&file, 0o640).unwrap();
        assert_eq!(permissions(&file).unwrap().unix.unwrap().octal, "640");
    }
}

#[test]
fn validates_windows_acl_args_strictly() {
    assert_eq!(
        icacls_args(Path::new("C:\\test.txt"), "Users", "allow", "Modify").unwrap(),
        vec![std::ffi::OsString::from("C:\\test.txt"), "/grant".into(), "Users:(M)".into()]
    );
    assert_eq!(
        icacls_args(Path::new("C:\\test.txt"), "Everyone", "deny", "Write").unwrap(),
        vec![std::ffi::OsString::from("C:\\test.txt"), "/deny".into(), "Everyone:(W)".into()]
    );
    assert_eq!(
        icacls_args(Path::new("C:\\test.txt"), "Users", "remove", "").unwrap(),
        vec![std::ffi::OsString::from("C:\\test.txt"), "/remove".into(), "Users".into()]
    );
    assert!(icacls_args(Path::new("C:\\test.txt"), "", "allow", "R").is_err());
    assert!(icacls_args(Path::new("C:\\test.txt"), "/grant", "allow", "R").is_err());
    assert!(icacls_args(Path::new("C:\\test.txt"), "Users", "bogus", "R").is_err());
}
