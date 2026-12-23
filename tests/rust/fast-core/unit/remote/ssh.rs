use super::*;

#[test]
fn quotes_paths_with_spaces_and_single_quotes() {
    assert_eq!(shell_quote("/home/me/My Folder"), "'/home/me/My Folder'");
    assert_eq!(shell_quote("/tmp/it's here"), "'/tmp/it'\\''s here'");
}

#[test]
fn parses_pure_ssh_tab_listing() {
    let entries = parse_listing("D\t0\t.\nD\t0\t..\nD\t0\tsub folder\nF\t128\tnotes.txt\n");
    assert_eq!(entries.len(), 2);
    assert_eq!((entries[0].name.as_str(), entries[0].is_dir, entries[0].size), ("sub folder", true, 0));
    assert_eq!((entries[1].name.as_str(), entries[1].is_dir, entries[1].size), ("notes.txt", false, 128));
}

#[test]
fn adversarial_quoting_and_10k_listing_parse_budget() {
    let nasty = "a; rm -rf / && $(whoami) `id` 'x' \"y\"\nline2";
    let q = shell_quote(nasty);
    assert!(q.starts_with('\'') && q.ends_with('\''));
    assert!(q.contains("'\\''x'\\''"));

    assert!(parse_listing("\n\nbad_line_without_tabs\nF\tnot_num\trecovered.txt\nD\t999\tdir\nD\t0\t\n").len() == 2);

    let mut big = String::with_capacity(200_000);
    for i in 0..10_000 {
        use std::fmt::Write;
        let _ = writeln!(big, "F\t{}\tfile_{i}.dat", i * 17);
    }
    crate::test_strict::strict_budget_ms("ssh.parse_listing_10k", 80, || {
        let parsed = parse_listing(&big);
        assert_eq!(parsed.len(), 10_000);
        assert_eq!(parsed[9999].size, 9999 * 17);
    });
}
