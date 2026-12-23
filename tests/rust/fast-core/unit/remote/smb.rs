use super::*;

#[test]
fn splits_smb_paths_cleanly() {
    assert_eq!(split_smb_path("/"), (String::new(), String::new()));
    assert_eq!(split_smb_path("/Media"), ("Media".into(), String::new()));
    assert_eq!(
        split_smb_path("/Media/Photos/2026"),
        ("Media".into(), "Photos\\2026".into())
    );
    // Dot-segments and redundant slashes normalize before backslash conversion.
    assert_eq!(split_smb_path("/../../Media/./Photos/../2026/"), ("Media".into(), "2026".into()));
    assert_eq!(split_smb_path("///Docs///"), ("Docs".into(), String::new()));
}
