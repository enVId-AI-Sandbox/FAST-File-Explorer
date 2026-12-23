use super::*;

#[test]
fn one_entry_per_family_sorted_with_fixed_width_only_if_every_face_is() {
    let list = families([
        ("Zed Mono".to_string(), true),
        ("Arial".to_string(), false),
        ("zed mono".to_string(), true),
        ("Mixed".to_string(), true),
        ("Mixed".to_string(), false),
        ("@Vertical".to_string(), false),
        ("  ".to_string(), false),
    ]);
    let names: Vec<_> = list.iter().map(|f| (f.name.as_str(), f.fixed_width)).collect();
    assert_eq!(names, vec![("Arial", false), ("Mixed", false), ("Zed Mono", true)]);
}

#[test]
fn listing_the_real_fonts_does_not_fail() {
    let list = installed();
    assert!(list.windows(2).all(|w| w[0].name.to_lowercase() < w[1].name.to_lowercase()));
}

#[test]
fn dedupes_5k_faces_within_strict_budget() {
    let faces: Vec<(String, bool)> = (0..5_000)
        .map(|i| (format!("  FontFamily_{}  ", i % 250), i % 3 == 0))
        .collect();
    crate::test_strict::strict_budget_ms("fonts.dedupe_5k", 80, || {
        let out = families(faces);
        assert_eq!(out.len(), 250);
        assert!(!out.iter().any(|f| f.name.starts_with('@') || f.name.is_empty()));
    });
}
