use super::*;

#[test]
fn saving_the_same_file_at_once_never_fails() {
    let d = tempfile::tempdir().unwrap();
    let file = d.path().join("cfg/settings.json");
    let handles: Vec<_> = (0..16)
        .map(|i| {
            let f = file.clone();
            std::thread::spawn(move || {
                for j in 0..20 {
                    let mut s = Settings::default();
                    s.general.show_hidden = (i + j) % 2 == 0;
                    s.save(&f).expect("a save must not fail because another save ran at the same moment");
                }
            })
        })
        .collect();
    for h in handles {
        h.join().unwrap();
    }
    let _ = Settings::load(&file);
    let leftovers = std::fs::read_dir(file.parent().unwrap()).unwrap().filter(|e| e.as_ref().unwrap().file_name().to_string_lossy().ends_with(".tmp")).count();
    assert_eq!(leftovers, 0);
}

#[test]
fn partial_files_fill_in_defaults() {
    let s: Settings = serde_json::from_str(r#"{"general":{"showHidden":true},"unknown":1}"#).unwrap();
    assert!(s.general.show_hidden);
    assert!(s.general.delete_to_trash);
    assert_eq!(s.performance.max_cache_mb, 256);
}

#[test]
fn old_settings_files_still_load() {
    // A file from before view_level / history_limit / native_properties existed.
    let s: Settings = serde_json::from_str(
        r#"{"appearance":{"theme":"light","defaultView":"grid"},"transfer":{"conflict":"skip"}}"#,
    )
    .unwrap();
    assert_eq!(s.appearance.theme, "light");
    assert_eq!(s.appearance.view_level, 0);
    assert_eq!(s.transfer.conflict, "skip");
    assert_eq!(s.transfer.history_limit, 300);
    assert!(s.general.native_properties);
}

#[test]
fn roundtrip() {
    let d = tempfile::tempdir().unwrap();
    let f = d.path().join("cfg/settings.json");
    let mut s = Settings::default();
    s.appearance.custom_css = ".x{color:red}".into();
    s.save(&f).unwrap();
    assert_eq!(Settings::load(&f), s);
    assert_eq!(Settings::load(&d.path().join("missing.json")), Settings::default());
}

#[test]
fn keep_running_in_background_defaults_false() {
    assert!(!Performance::default().keep_running_in_background);
    let parsed: Settings = serde_json::from_str("{}").unwrap();
    assert!(!parsed.performance.keep_running_in_background);
}

#[test]
fn notification_advanced_settings_roundtrip() {
    let d = tempfile::tempdir().unwrap();
    let f = d.path().join("settings.json");
    let mut s = Settings::default();
    s.advanced.insert("notify.seconds".into(), serde_json::json!(4));
    s.advanced.insert("notify.maxPopups".into(), serde_json::json!(2));
    s.advanced.insert("notify.showBadge".into(), serde_json::json!(false));
    s.save(&f).unwrap();
    let loaded = Settings::load(&f);
    assert_eq!(loaded.advanced.get("notify.seconds"), Some(&serde_json::json!(4)));
    assert_eq!(loaded.advanced.get("notify.maxPopups"), Some(&serde_json::json!(2)));
    assert_eq!(loaded.advanced.get("notify.showBadge"), Some(&serde_json::json!(false)));
}
