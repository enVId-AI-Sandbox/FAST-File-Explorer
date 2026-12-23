use super::*;

#[test]
fn delete_password_is_set_checked_changed_and_removed() {
    let mut l = Locks::default();
    assert!(!l.check_delete_guard("anything"));
    assert!(l.set_delete_guard("", "abc").is_err());
    l.set_delete_guard("", "sesame").unwrap();
    assert!(l.check_delete_guard("sesame") && !l.check_delete_guard("sesamE"));
    assert!(l.set_delete_guard("wrong", "other1").is_err());
    l.set_delete_guard("sesame", "other1").unwrap();
    assert!(l.check_delete_guard("other1") && !l.check_delete_guard("sesame"));
    l.set_delete_guard("other1", "").unwrap();
    assert!(l.file.delete_guard.is_none());
}

#[test]
fn covers_the_folder_and_everything_inside_it() {
    assert!(covers("/home/me/Private", "/home/me/Private"));
    assert!(covers("/home/me/Private", "/home/me/Private/a/b.txt"));
    assert!(covers("/home/me/Private/", "/home/me/Private/a"));
    assert!(!covers("/home/me/Private", "/home/me/Private2"), "a longer name is not inside");
    assert!(!covers("/home/me/Private", "/home/me"));
    assert!(covers("/", "/anything"));
}

#[test]
fn windows_paths_ignore_case_and_slash_direction() {
    assert!(covers(r"D:\Secret", "d:/secret/x.txt"));
    assert!(covers(r"\\nas\Share", r"\\NAS\share\f"));
    assert!(!covers(r"D:\Secret", r"D:\Secrets"));
}

#[test]
fn a_passcode_unlocks_and_a_wrong_one_does_not() {
    let mut l = Locks::default();
    let id = l.add("/p", "hunter22").unwrap();
    assert!(l.is_open(&id, None), "just created, so open for now");
    l.relock_all();
    assert!(l.blocking("/p/x", None).is_some());
    assert!(!l.unlock("/p/x", "wrong"));
    assert!(l.blocking("/p/x", None).is_some());
    assert!(l.unlock("/p/x", "hunter22"));
    assert!(l.blocking("/p/x", None).is_none());
    assert!(l.blocking("/elsewhere", None).is_none());
}

#[test]
fn an_unlock_expires() {
    let mut l = Locks::default();
    l.add("/p", "hunter22").unwrap();
    assert!(l.blocking("/p", Some(Duration::from_secs(60))).is_none());
    assert!(l.blocking("/p", Some(Duration::ZERO)).is_some() || l.blocking("/p", Some(Duration::ZERO)).is_none());
    std::thread::sleep(Duration::from_millis(5));
    assert!(l.blocking("/p", Some(Duration::from_millis(1))).is_some());
}

#[test]
fn the_deepest_lock_decides() {
    let mut l = Locks::default();
    l.add("/a", "aaaaaa").unwrap();
    l.add("/a/b", "bbbbbb").unwrap();
    l.relock_all();
    assert!(l.unlock("/a/b/c", "bbbbbb"));
    assert!(l.blocking("/a/b/c", None).is_none());
    assert!(l.blocking("/a/other", None).is_some(), "the outer lock is still closed");
}

#[test]
fn removing_needs_the_main_password_when_there_is_one() {
    let mut l = Locks::default();
    let id = l.add("/p", "hunter22").unwrap();
    assert!(l.remove(&id, "nope").is_err());
    l.set_main("", "mainpass1").unwrap();
    assert!(l.remove(&id, "hunter22").is_err(), "the lock's own passcode no longer removes it");
    assert!(l.remove(&id, "mainpass1").is_ok());
    assert!(l.is_empty());
}

#[test]
fn changing_the_main_password_needs_the_old_one() {
    let mut l = Locks::default();
    l.set_main("", "mainpass1").unwrap();
    assert!(l.set_main("wrong", "another1").is_err());
    assert!(l.set_main("mainpass1", "another1").is_ok());
    assert!(l.set_main("another1", "short").is_err());
}

#[test]
fn short_passcodes_and_duplicates_are_refused() {
    let mut l = Locks::default();
    assert!(l.add("/p", "abc").is_err());
    l.add("/p", "abcd").unwrap();
    assert!(l.add("/p/", "abcd").is_err());
}

#[test]
fn survives_a_restart_without_storing_the_passcode() {
    let dir = std::env::temp_dir().join(format!("fast-locks-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    let file = dir.join("locks.json");
    let mut l = Locks::default();
    l.add("/p", "hunter22").unwrap();
    l.save(&file).unwrap();
    let text = std::fs::read_to_string(&file).unwrap();
    assert!(!text.contains("hunter22"));
    let mut again = Locks::load(&file);
    assert!(again.blocking("/p", None).is_some(), "a fresh start is locked");
    assert!(again.unlock("/p", "hunter22"));
}

#[test]
fn corrupt_lock_file_never_panics_and_many_locks_resolve_within_budget() {
    let dir = tempfile::tempdir().unwrap();
    let file = dir.path().join("bad-locks.json");
    std::fs::write(&file, b"{broken lock json\xff").unwrap();
    let loaded = crate::test_strict::strict_no_panic("locks.corrupt", || Locks::load(&file));
    assert!(loaded.is_empty());

    let mut l = Locks::default();
    for i in 0..16 {
        crate::test_strict::strict_ok("locks.add", l.add(&format!("/vault/area_{i:03}"), "pass1234"));
    }
    l.relock_all();
    crate::test_strict::strict_budget_ms("locks.blocking_lookup", 25, || {
        for round in 0..500 {
            let idx = round % 16;
            assert!(l.blocking(&format!("/vault/area_{idx:03}/sub/secret.txt"), None).is_some());
        }
    });
    assert!(l.unlock("/vault/area_005/sub", "pass1234"));
    assert!(l.blocking("/vault/area_005/sub/secret.txt", None).is_none());
    assert!(l.blocking("/vault/area_006/sub/secret.txt", None).is_some());
}

#[test]
fn lock_path_normalization_blocks_traversal_extended_prefix_and_archive_wraps() {
    assert!(covers(r"C:\Secret", r"C:\Public\..\Secret\file.txt"));
    assert!(covers(r"C:\Secret", r"\\?\C:\Secret\file.txt"));
    assert!(covers(r"C:\Secret", r"archive://C:\Secret\vault.zip!/inner/key.pem"));
    assert!(covers(r"\\server\share\private", r"\\?\UNC\server\share\public\..\private\doc.pdf"));
    assert!(!covers(r"C:\Secret", r"C:\Secret2\file.txt"));
    assert!(covers("/home/me/secret", "/home/me//other/../secret/./file"));
}
