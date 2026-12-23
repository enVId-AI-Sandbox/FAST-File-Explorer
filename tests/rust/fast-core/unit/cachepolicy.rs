use super::*;

#[test]
fn touching_goes_both_ways() {
    let r = vec!["/d/private".to_string()];
    assert!(touches(&r, Path::new("/d/private/x")), "inside a rule");
    assert!(touches(&r, Path::new("/d")), "a rule inside it");
    assert!(!touches(&r, Path::new("/e")));
    assert!(!touches(&r, Path::new("/d/public")));
}

#[test]
fn a_rule_covers_the_folder_and_what_is_below_it() {
    assert!(is_under(Path::new("/data/photos"), "/data/photos"));
    assert!(is_under(Path::new("/data/photos/2024/a.jpg"), "/data/photos"));
    assert!(is_under(Path::new("/data/photos/"), "/data/photos/"));
    assert!(!is_under(Path::new("/data/photos-old"), "/data/photos"), "a sibling with the same start is not inside");
    assert!(!is_under(Path::new("/data"), "/data/photos"), "the parent is not covered");
    assert!(is_under(Path::new("/anything"), "/"), "the root covers everything");
    assert!(!is_under(Path::new("/x"), ""));
}

#[test]
fn drive_roots_cover_their_contents() {
    if cfg!(windows) {
        assert!(is_under(Path::new(r"D:\Games\x"), r"D:\"));
        assert!(is_under(Path::new(r"d:\games"), r"D:"));
        assert!(!is_under(Path::new(r"E:\Games"), r"D:\"));
    }
}

#[test]
fn reads_the_rules_from_settings() {
    let mut s = Settings::default();
    assert!(rules(&s).is_empty());
    s.advanced.insert(KEY.into(), serde_json::json!(["/a", "", 5, "/b"]));
    assert_eq!(rules(&s), vec!["/a".to_string(), "/b".to_string()]);
    assert!(excluded(&rules(&s), Path::new("/b/c")));
    assert!(!excluded(&rules(&s), Path::new("/c")));
}

#[test]
fn handles_unicode_case_edge_cases_across_platforms_within_strict_budget() {
    let mut s = Settings::default();
    s.advanced.insert(
        KEY.into(),
        serde_json::json!(["/secure/İstan", "   ", null, 42, "/data/v1"]),
    );
    let parsed = rules(&s);
    assert_eq!(parsed, vec!["/secure/İstan".to_string(), "/data/v1".to_string()]);
    assert!(!excluded(&parsed, Path::new("/data/v10/file")));
    assert!(excluded(&parsed, Path::new("/data/v1/file")));

    // Verify case-folding rules match Windows/macOS vs Linux semantics cleanly without slicing panics.
    let mixed_case = is_under(Path::new("/DATA/V1/sub"), "/data/v1");
    assert_eq!(mixed_case, cfg!(any(windows, target_os = "macos")));
    let turkish_upper_i = is_under(Path::new("/secure/İstan/doc.txt"), "/secure/İstan");
    assert!(turkish_upper_i);
    assert!(!crate::test_strict::strict_no_panic("cachepolicy.empty_path", || is_under(Path::new(""), "")));

    let bench_rules: Vec<String> = (0..50).map(|i| format!("/excluded/branch_{i}")).collect();
    let hits = crate::test_strict::strict_budget_ms("cachepolicy.10k_excluded", 100, || {
        (0..5_000)
            .filter(|i| excluded(&bench_rules, Path::new(&format!("/excluded/branch_{}/sub/{i}", i % 100))))
            .count()
    });
    assert_eq!(hits, 2_500);
}
