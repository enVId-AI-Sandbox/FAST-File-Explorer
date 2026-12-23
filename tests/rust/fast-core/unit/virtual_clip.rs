use super::*;

#[test]
fn names_from_other_programs_stay_inside_the_folder() {
    assert_eq!(safe_relative(r"photos\2024\a.jpg"), Some(PathBuf::from("photos").join("2024").join("a.jpg")));
    assert_eq!(safe_relative("dir/sub/file.txt"), Some(PathBuf::from("dir").join("sub").join("file.txt")));
    assert_eq!(safe_relative(r"..\..\windows\evil.dll"), Some(PathBuf::from("windows").join("evil.dll")));
    assert_eq!(safe_relative(r"C:\Windows\x.txt"), Some(PathBuf::from("Windows").join("x.txt")));
    assert_eq!(safe_relative("a<b>.txt"), Some(PathBuf::from("a_b_.txt")));
    assert_eq!(safe_relative(".."), None);
    assert_eq!(safe_relative(""), None);
}

#[test]
#[cfg(not(windows))]
fn nothing_virtual_elsewhere() {
    assert!(!has_virtual_files());
    assert!(extract_virtual_files(&std::env::temp_dir().join("fast-virtual-test")).is_err());
    let _ = std::fs::remove_dir_all(std::env::temp_dir().join("fast-virtual-test"));
}

#[test]
fn neutralizes_nul_trailing_dots_colons_and_scales_fast() {
    assert_eq!(safe_relative("..."), None);
    assert_eq!(safe_relative("///   /.."), None);
    assert_eq!(safe_relative("C:"), None);
    assert_eq!(
        safe_relative("sub/file\0*?name.txt  ."),
        Some(PathBuf::from("sub").join("file___name.txt"))
    );
    assert_eq!(
        safe_relative("sub/has:colon/résumé.pdf"),
        Some(PathBuf::from("sub").join("résumé.pdf"))
    );

    crate::test_strict::strict_budget_ms("virtual_clip.2k_safe_rel", 80, || {
        for i in 0..2_000 {
            assert!(safe_relative(&format!("branch_{i}/child/file*_{i}.txt")).is_some());
        }
    });
}
