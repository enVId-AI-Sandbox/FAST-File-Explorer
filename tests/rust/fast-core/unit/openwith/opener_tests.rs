use super::*;

#[test]
fn opener_words() {
    assert_eq!(Opener::of("app", "VLC media player", "vlc.desktop").text(), "VLC media player");
    assert_eq!(Opener::of("runs", "", "").text(), "Runs itself");
    assert_eq!(Opener::of("none", "", "").text(), "No program set");
    assert_eq!(Opener::of("missing", "Gone", "").text(), "Gone (missing)");
    assert_eq!(Opener::of("missing", "", "").text(), "Program missing");
}

#[cfg(unix)]
#[test]
fn a_runnable_file_without_an_extension_runs_itself() {
    use std::os::unix::fs::PermissionsExt;
    let dir = tempfile::tempdir().unwrap();
    let tool = dir.path().join("tool");
    std::fs::write(&tool, "#!/bin/sh\n").unwrap();
    std::fs::set_permissions(&tool, std::fs::Permissions::from_mode(0o755)).unwrap();
    assert_eq!(default_opener(&tool, false).kind, "runs");
    let plain = dir.path().join("notes");
    std::fs::write(&plain, "x").unwrap();
    assert_ne!(default_opener(&plain, false).kind, "runs");
}

#[cfg(all(unix, not(target_os = "macos"), not(target_os = "android"), not(target_os = "ios")))]
mod unix {
    use super::super::defaults::unix::*;

    const GLOBS: &str = "# comment\n50:text/plain:*.txt\n50:image/png:*.png\n50:application/gzip:*.gz\n50:application/x-compressed-tar:*.tar.gz\n10:text/x-makefile:Makefile\n50:text/markdown:*.md\n50:image/jpeg:*.jpg:cs\n20:application/x-foo:*.f?o\n";

    #[test]
    fn names_become_types() {
        let g = parse_globs(GLOBS);
        assert_eq!(mime_for_name(&g, "notes.TXT").as_deref(), Some("text/plain"));
        assert_eq!(mime_for_name(&g, "Makefile").as_deref(), Some("text/x-makefile"));
        assert_eq!(mime_for_name(&g, "photo.JPG").as_deref(), Some("image/jpeg"));
        // The longest pattern wins over a shorter one that also fits.
        assert_eq!(mime_for_name(&g, "src.tar.gz").as_deref(), Some("application/x-compressed-tar"));
        assert_eq!(mime_for_name(&g, "file.gz").as_deref(), Some("application/gzip"));
        // Patterns with wildcards inside are not guessed at; a bare ".txt" is a name, not an extension.
        assert_eq!(mime_for_name(&g, "x.foo"), None);
        assert_eq!(mime_for_name(&g, ".txt"), None);
        assert_eq!(mime_for_name(&g, "README"), None);
    }

    #[test]
    fn defaults_come_from_the_most_specific_list_that_names_an_installed_app() {
        let user = parse_associations("[Default Applications]\nimage/png=gone.desktop;viewer.desktop;\n[Removed Associations]\ntext/plain=bad.desktop;\n");
        let system = parse_associations("[Default Applications]\nimage/png=other.desktop;\ntext/plain=bad.desktop;edit.desktop;\n[Added Associations]\nimage/jpeg=viewer.desktop;\n");
        let cache = parse_associations("[MIME Cache]\nimage/gif=gif.desktop;\ntext/plain=bad.desktop;\n");
        let have = |id: &str| matches!(id, "viewer.desktop" | "other.desktop" | "edit.desktop" | "bad.desktop" | "gif.desktop");
        let files = [user, system];
        let caches = [cache];
        // The user's own first choice is gone, so their next one is used before the system's.
        assert_eq!(pick("image/png", &files, &caches, &have).as_deref(), Some("viewer.desktop"));
        // Removed for this type by the user: skipped everywhere.
        assert_eq!(pick("text/plain", &files, &caches, &have).as_deref(), Some("edit.desktop"));
        // Added, and what the cache lists, count when no default is named.
        assert_eq!(pick("image/jpeg", &files, &caches, &have).as_deref(), Some("viewer.desktop"));
        assert_eq!(pick("image/gif", &files, &caches, &have).as_deref(), Some("gif.desktop"));
        assert_eq!(pick("video/mp4", &files, &caches, &have), None);
    }

    #[test]
    fn association_lists_parse() {
        let a = parse_associations("[Default Applications]\na/b=x.desktop;y.desktop;\n\n[Other]\na/b=z.desktop\n[Removed Associations]\na/b=q.desktop\n");
        assert_eq!(a.default["a/b"], vec!["x.desktop", "y.desktop"]);
        assert_eq!(a.removed["a/b"], vec!["q.desktop"]);
        assert!(a.added.is_empty());
    }
}
