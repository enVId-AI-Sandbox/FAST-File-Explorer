#[test]
fn windows_installer_template_skips_welcome_and_reinstall_prompts() {
    let conf = include_str!("../../../../src-tauri/tauri.conf.json");
    assert!(conf.contains("\"template\": \"windows/installer.nsi\""));
    assert!(conf.contains("\"installerHooks\": \"windows/hooks.nsh\""));

    let nsi = include_str!("../../../../src-tauri/windows/installer.nsi");
    assert!(!nsi.starts_with('\u{feff}'), "NSIS script must not have a UTF-8 BOM");
    assert!(nsi.contains("Win\\RestartManager.nsh"), "must include RestartManager for CheckIfAppIsRunning");
    assert!(nsi.contains("MUI_PAGE_DIRECTORY"), "must allow choosing directory");
    assert!(nsi.contains("MUI_PAGE_INSTFILES"), "must include install progress");
    assert!(nsi.contains("MUI_PAGE_FINISH"), "must include finish page to launch app");
    assert!(nsi.contains("RunMainBinary"), "finish page must allow opening the app");
    assert!(!nsi.contains("MUI_PAGE_WELCOME"), "streamlined installer must skip welcome page");
    assert!(!nsi.contains("PageReinstall"), "must skip Already Installed prompt");
    assert!(!nsi.contains("MUI_FINISHPAGE_NOAUTOCLOSE"), "must auto-advance to finish page");
}
