use super::*;

#[test]
fn android_lists_built_in_storage_then_cards() {
    let t = tempfile::tempdir().unwrap();
    std::fs::create_dir_all(t.path().join("emulated/0/Download")).unwrap();
    std::fs::create_dir_all(t.path().join("self/primary")).unwrap();
    std::fs::create_dir_all(t.path().join("1A2B-3C4D")).unwrap();
    let roots = android_roots(t.path(), None);
    assert_eq!(roots.len(), 2);
    assert_eq!((roots[0].name.as_str(), roots[0].removable), ("Internal storage", false));
    assert!(roots[0].path.ends_with("emulated/0"));
    assert_eq!((roots[1].name.as_str(), roots[1].removable), ("SD card", true));

    std::fs::create_dir_all(t.path().join("9F00-0001")).unwrap();
    let names: Vec<String> = android_roots(t.path(), None).into_iter().map(|r| r.name).collect();
    assert_eq!(names, ["Internal storage", "SD card (1A2B-3C4D)", "SD card (9F00-0001)"]);
}

#[test]
fn android_falls_back_to_the_folder_the_system_names() {
    let t = tempfile::tempdir().unwrap();
    let elsewhere = tempfile::tempdir().unwrap();
    let roots = android_roots(t.path(), Some(elsewhere.path()));
    assert_eq!(roots.len(), 1);
    assert_eq!(roots[0].path, elsewhere.path());
    assert!(android_roots(t.path(), Some(Path::new("/no/such/place"))).is_empty());
}

#[test]
fn ios_makes_and_lists_the_documents_folder() {
    let t = tempfile::tempdir().unwrap();
    let roots = ios_roots(t.path());
    assert_eq!(roots.len(), 1);
    assert!(t.path().join("Documents").is_dir());
    assert_eq!(roots[0].path, t.path().join("Documents"));
}

#[test]
fn only_folders_that_exist_are_offered() {
    let t = tempfile::tempdir().unwrap();
    std::fs::create_dir_all(t.path().join("Download")).unwrap();
    std::fs::create_dir_all(t.path().join("Pictures/Screenshots")).unwrap();
    let labels: Vec<&str> = folders_in(t.path()).into_iter().map(|(l, _)| l).collect();
    assert_eq!(labels, ["Home", "Downloads", "Pictures", "Screenshots"]);
}

#[test]
fn memory_is_read_from_meminfo() {
    let text = "MemTotal:        7654321 kB\nMemFree:          123456 kB\nMemAvailable:    2345678 kB\n";
    assert_eq!(meminfo(text), Some((7474, 2290)));
    assert_eq!(meminfo("MemTotal: 2048000 kB\nMemFree: 512000 kB\n"), Some((2000, 500)));
    assert_eq!(meminfo("nothing useful"), None);
}

#[test]
fn battery_is_read_when_the_system_shows_it() {
    let t = tempfile::tempdir().unwrap();
    assert_eq!(battery_in(t.path()), (true, None));
    std::fs::create_dir_all(t.path().join("battery")).unwrap();
    std::fs::write(t.path().join("battery/capacity"), "83\n").unwrap();
    std::fs::write(t.path().join("battery/status"), "Discharging\n").unwrap();
    assert_eq!(battery_in(t.path()), (true, Some(83.0)));
    std::fs::write(t.path().join("battery/status"), "Charging\n").unwrap();
    assert_eq!(battery_in(t.path()), (false, Some(83.0)));
}

#[cfg(unix)]
#[test]
fn space_of_a_real_folder_is_known() {
    let t = tempfile::tempdir().unwrap();
    let (total, free) = space(t.path()).unwrap();
    assert!(total > 0 && free <= total);
    assert!(space(Path::new("/no/such/place/at/all")).is_none());
}
