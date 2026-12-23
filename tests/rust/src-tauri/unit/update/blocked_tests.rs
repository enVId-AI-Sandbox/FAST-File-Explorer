use super::explain_blocked;

#[test]
fn antivirus_refusals_are_explained() {
    let raw = "C:\\x\\setup.exe: Operation did not complete successfully because the file contains a virus or potentially unwanted software. (os error 225)";
    assert!(explain_blocked(raw.into()).starts_with("Windows Security blocked"));
    assert!(explain_blocked("The system cannot find (os error 226)".into()).starts_with("Windows Security blocked"));
}

#[test]
fn other_errors_pass_through() {
    assert_eq!(explain_blocked("the download stopped".into()), "the download stopped");
    assert_eq!(explain_blocked("Access denied (os error 5)".into()), "Access denied (os error 5)");
}

#[test]
fn mobile_data_blocks_checks_and_downloads_by_default() {
    use super::check_blocked_by_mobile_data;
    assert!(!fast_core::settings::Updates::default().allow_mobile_data);
    assert!(check_blocked_by_mobile_data(false, true));
    assert!(!check_blocked_by_mobile_data(true, true));
    assert!(!check_blocked_by_mobile_data(false, false));
}
