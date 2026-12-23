use super::*;

#[test]
fn helpers_preserve_nul_termination_unicode_keys_and_dotted_tar_filtering() {
    let w = wide("FAST\\日本語");
    assert_eq!(w.last().copied(), Some(0));
    assert_eq!(String::from_utf16_lossy(&w[..w.len() - 1]), "FAST\\日本語");

    assert_eq!(shell_key("Directory"), "Software\\Classes\\Directory\\shell");
    assert_eq!(ext_key("zip"), "Software\\Classes\\.zip");

    let exts: Vec<&str> = fast_exts().collect();
    assert!(exts.contains(&"zip"));
    assert!(!exts.iter().any(|e| e.contains('.')));

    // Read-only status query against HKCU must never panic or report unsupported on Windows.
    let st = crate::test_strict::strict_no_panic("fm_win.status", || status(&Saved::default()));
    assert!(st.supported);
    assert!(!st.limits.is_empty());
}
