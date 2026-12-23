use super::*;

#[test]
fn the_longest_matching_mount_wins() {
    let mounts: Vec<PathBuf> = ["/", "/home", "/home/me/data", "/mnt/x"].iter().map(PathBuf::from).collect();
    assert_eq!(pick_mount(&mounts, Path::new("/home/me/data/photos")), Some(2));
    assert_eq!(pick_mount(&mounts, Path::new("/home/other")), Some(1));
    assert_eq!(pick_mount(&mounts, Path::new("/etc")), Some(0));
    assert_eq!(pick_mount(&mounts, Path::new("/mnt/xy")), Some(0), "xy is not inside /mnt/x");
    assert_eq!(pick_mount(&[], Path::new("/a")), None);
}

#[test]
fn a_sampler_for_this_machine_reports_something_sane() {
    let Some(mut s) = Sampler::new(Path::new("/")) else { return };
    std::thread::sleep(std::time::Duration::from_millis(50));
    let a = s.sample();
    assert!(a.read_bps >= 0.0 && a.write_bps >= 0.0 && a.read_bps.is_finite());
}

#[test]
fn pick_mount_handles_nested_and_10k_lookups_fast() {
    #[cfg(windows)]
    let (mounts, deep, expected) = (
        [r"C:\", r"C:\Work", r"C:\Work\Sub", r"\\nas\share", r"\\nas\share\fast"]
            .iter()
            .map(PathBuf::from)
            .collect::<Vec<_>>(),
        PathBuf::from(r"C:\Work\Sub\deep\file.bin"),
        Some(2),
    );
    #[cfg(not(windows))]
    let (mounts, deep, expected) = (
        ["/", "/mnt", "/mnt/nas/share", "/home/user/data"]
            .iter()
            .map(PathBuf::from)
            .collect::<Vec<_>>(),
        PathBuf::from("/mnt/nas/share/deep/file.bin"),
        Some(2),
    );
    assert_eq!(pick_mount(&mounts, &deep), expected);

    crate::test_strict::strict_budget_ms("driveio.pick_mount_10k", 80, || {
        for _ in 0..10_000 {
            assert_eq!(pick_mount(&mounts, &deep), expected);
        }
    });
}
