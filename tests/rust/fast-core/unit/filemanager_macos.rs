use super::*;

#[test]
fn unbundled_status_and_case_folding_guard_launch_services_safely() {
    assert!(same("com.apple.finder", "COM.APPLE.Finder"));
    assert!(!same(FINDER, "dev.envid.fastfileexplorer"));
    assert!(!bundled(), "cargo test runner is outside a .app bundle");

    let st = crate::test_strict::strict_no_panic("fm_mac.status", || status(&Saved::default()));
    assert!(!st.supported);
    assert!(!st.limits.is_empty());

    let mut saved = Saved::default();
    let err = crate::test_strict::strict_err(
        "fm_mac.unbundled_set",
        set_default(&mut saved, Path::new("/tmp/fast-test"), "dev.envid.fastfileexplorer"),
    );
    assert!(matches!(err, CoreError::Unsupported(_)), "expected Unsupported, got {err:?}");

    crate::test_strict::strict_ok("fm_mac.restore_empty", restore(&mut Saved::default()));
}
