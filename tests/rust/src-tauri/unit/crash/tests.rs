use super::effective_heartbeat_visible;

#[test]
fn minimized_tray_or_hidden_windows_never_keep_watchdog_visible() {
    assert!(effective_heartbeat_visible(true, false, false, true));
    assert!(!effective_heartbeat_visible(true, false, true, true));
    assert!(!effective_heartbeat_visible(true, true, false, true));
    assert!(!effective_heartbeat_visible(true, false, false, false));
    assert!(!effective_heartbeat_visible(false, false, false, true));
}
