use super::*;

#[test]
fn connection_errors_get_a_plain_explanation() {
    let code = if cfg!(windows) { 121 } else { 110 };
    let e = CoreError::io("//srv/share/x", std::io::Error::from_raw_os_error(code));
    assert!(e.hint().unwrap().contains("stopped answering"));
    assert!(CoreError::io("x", std::io::Error::from_raw_os_error(if cfg!(windows) { 5 } else { 13 })).hint().is_none());
    if cfg!(windows) {
        assert!(CoreError::io("x", std::io::Error::from_raw_os_error(32)).hint().unwrap().contains("Another program"));
    }
    assert!(CoreError::Invalid("bad".into()).hint().is_none());
}

#[test]
fn maps_io_kinds_elevation_flags_and_all_platform_connection_codes() {
    let pd = CoreError::io("C:/secret", std::io::Error::new(std::io::ErrorKind::PermissionDenied, "denied"));
    assert!(matches!(pd, CoreError::PermissionDenied(_)));
    assert!(pd.needs_elevation());
    assert!(pd.hint().is_none());

    let nf = CoreError::io("/missing/file", std::io::Error::new(std::io::ErrorKind::NotFound, "missing"));
    assert!(matches!(nf, CoreError::NotFound(_)));
    assert!(!nf.needs_elevation());

    let unsup = CoreError::Unsupported("feature");
    assert!(!unsup.needs_elevation());
    let json = crate::test_strict::strict_ok("error.serialize", serde_json::to_string(&pd));
    assert!(json.contains("permission denied"));

    let codes = if cfg!(windows) {
        vec![53, 67, 32, 33, 59, 64, 121, 1117, 1231, 1236, 1359, 1450, 1460]
    } else {
        vec![110, 113, 100, 104, 116]
    };
    for c in codes {
        assert!(
            connection_hint(c).is_some(),
            "expected plain-word hint for OS connection error code {c}"
        );
    }
    assert!(connection_hint(-1).is_none());
}
