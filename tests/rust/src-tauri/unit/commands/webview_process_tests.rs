use super::*;

#[test]
fn classifies_webview2_subprocesses_by_cmdline() {
    assert_eq!(classify_webview_role("msedgewebview2.exe", &[]), "WebView2 Manager");
    assert_eq!(
        classify_webview_role("msedgewebview2.exe", &["--type=gpu-process".into()]),
        "WebView2 GPU Process"
    );
    assert_eq!(
        classify_webview_role("msedgewebview2.exe", &["--type=renderer".into()]),
        "WebView2: FAST File Explorer"
    );
    assert_eq!(
        classify_webview_role(
            "msedgewebview2.exe",
            &["--type=utility".into(), "--utility-sub-type=network.mojom.NetworkService".into()],
        ),
        "WebView2 Utility: Network Service"
    );
    assert_eq!(
        classify_webview_role(
            "msedgewebview2.exe",
            &["--type=utility".into(), "--utility-sub-type=storage.mojom.StorageService".into()],
        ),
        "WebView2 Utility: Storage Service"
    );
    assert_eq!(
        classify_webview_role("msedgewebview2.exe", &["--type=crashpad-handler".into()]),
        "Crashpad"
    );
    assert!(is_webview_process("msedgewebview2.exe", &[]));
    assert!(!is_webview_process("pwsh.exe", &[]));
}

#[test]
fn detects_winget_already_installed_without_false_positives() {
    assert!(is_winget_already_installed(Some(-1978335189), ""));
    assert!(is_winget_already_installed(Some(1), "No newer package versions are available from the configured sources."));
    assert!(is_winget_already_installed(None, "Found an existing package already installed."));
    assert!(!is_winget_already_installed(Some(-1978335212), "No package found matching input criteria."));
}
