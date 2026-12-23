use super::*;

#[test]
fn measures_and_cleans_up() {
    let src = tempfile::tempdir().unwrap();
    let dst = tempfile::tempdir().unwrap();
    let big = src.path().join("big.bin");
    fs::write(&big, vec![1u8; 3 << 20]).unwrap();
    let m = run(Some(&big), dst.path()).expect("probe runs");
    assert!(m.read_secs_per_mb.unwrap() > 0.0);
    assert!(m.write_secs_per_mb > 0.0 && m.per_file_secs > 0.0);
    assert!(m.took < Duration::from_secs(5));
    // Nothing left behind.
    assert_eq!(fs::read_dir(dst.path()).unwrap().count(), 0);
    let p = m.params(4, true);
    assert!(p.per_mb_secs > m.params(4, false).per_mb_secs);
}

#[test]
fn a_bounded_test_gives_up_when_cancelled() {
    let dst = tempfile::tempdir().unwrap();
    let t = Instant::now();
    assert!(run_bounded(None, dst.path(), Duration::from_secs(5), || true).is_none());
    assert!(t.elapsed() < Duration::from_secs(1));
    // It still cleans up after itself.
    std::thread::sleep(Duration::from_millis(1500));
    assert_eq!(fs::read_dir(dst.path()).unwrap().count(), 0);
}

#[test]
fn a_bounded_test_returns_the_measurement_when_quick() {
    let dst = tempfile::tempdir().unwrap();
    assert!(run_bounded(None, dst.path(), Duration::from_secs(10), || false).is_some());
}

#[test]
fn unwritable_destination_is_not_an_error() {
    assert!(run(None, Path::new("/definitely/not/here")).is_none());
}
