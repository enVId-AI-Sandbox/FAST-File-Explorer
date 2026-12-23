use super::*;
use std::fs;

#[test]
fn tells_empty_from_folders_only_from_files() {
    let d = tempfile::tempdir().unwrap();
    let r = d.path();
    fs::create_dir_all(r.join("empty")).unwrap();
    fs::create_dir_all(r.join("nest/a/b")).unwrap();
    fs::create_dir_all(r.join("deep/a/b")).unwrap();
    fs::write(r.join("deep/a/b/file.txt"), "x").unwrap();
    fs::create_dir_all(r.join("junk")).unwrap();
    fs::write(r.join("junk/desktop.ini"), "x").unwrap();
    fs::create_dir_all(r.join("top")).unwrap();
    fs::write(r.join("top/f"), "x").unwrap();
    assert_eq!(probe(&r.join("empty"), 8, 1000), Fill::Empty);
    assert_eq!(probe(&r.join("nest"), 8, 1000), Fill::OnlyFolders);
    assert_eq!(probe(&r.join("deep"), 8, 1000), Fill::Files);
    assert_eq!(probe(&r.join("junk"), 8, 1000), Fill::Empty);
    assert_eq!(probe(&r.join("top"), 8, 1000), Fill::Files);
    assert_eq!(probe(&r.join("missing"), 8, 1000), Fill::Files);
    // Too deep to see the bottom: assume there is something.
    assert_eq!(probe(&r.join("nest"), 2, 1000), Fill::Files);
}

#[test]
fn enforces_budgets_ignores_os_junk_and_avoids_symlink_loops_within_latency_budget() {
    let d = tempfile::tempdir().unwrap();
    let r = d.path();

    // Case-insensitive ignored OS metadata files across all major platforms.
    let os_junk = r.join("os-junk");
    fs::create_dir_all(&os_junk).unwrap();
    for name in ["Desktop.INI", "Thumbs.db", ".DS_Store", "$RECYCLE.BIN", ".directory"] {
        fs::write(os_junk.join(name), b"meta").unwrap();
    }
    assert_eq!(probe(&os_junk, 8, 100), Fill::Empty);

    // Zero budget falls back safely to Fill::Files once any real entry is encountered.
    let one = r.join("one");
    fs::create_dir_all(one.join("sub")).unwrap();
    assert_eq!(probe(&one, 8, 0), Fill::Files);
    assert_eq!(probe(&one, 0, 100), Fill::Files);

    // Symlink cycle must not loop indefinitely.
    #[cfg(unix)]
    {
        let loop_dir = r.join("symlink-loop");
        fs::create_dir_all(&loop_dir).unwrap();
        crate::test_strict::strict_ok(
            "fill.unix_symlink",
            std::os::unix::fs::symlink(&loop_dir, loop_dir.join("self")),
        );
        assert_eq!(probe(&loop_dir, 16, 1000), Fill::Files);
    }

    // 400 nested empty sibling folders must finish strictly inside a 100ms budget.
    let wide = r.join("wide");
    for i in 0..400 {
        fs::create_dir_all(wide.join(format!("d_{i:03}"))).unwrap();
    }
    let ans = crate::test_strict::strict_budget_ms("fill.wide_scan", 200, || probe(&wide, 8, 500));
    assert_eq!(ans, Fill::OnlyFolders);
}
