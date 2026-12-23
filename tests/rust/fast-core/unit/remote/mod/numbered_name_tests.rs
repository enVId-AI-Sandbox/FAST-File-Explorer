use super::{numbered_name, Location};

#[test]
fn the_number_goes_before_the_extension() {
    assert_eq!(numbered_name("New file.txt", 2), "New file (2).txt");
    assert_eq!(numbered_name("New folder", 3), "New folder (3)");
    assert_eq!(numbered_name(".hidden", 2), ".hidden (2)");
    assert_eq!(numbered_name("a.tar.gz", 2), "a.tar (2).gz");
}

#[test]
fn parses_adversarial_urls_prevents_root_escape_and_scales_fast() {
    for bad in [
        "",
        "http://example.com/a",
        "ftp://",
        "sftp://user@",
        "sftp://host:99999/dir",
        "dav://:80/dir",
    ] {
        let res = crate::test_strict::strict_no_panic("remote.parse_bad", || Location::parse(bad));
        let _ = crate::test_strict::strict_err("remote.parse_bad_err", res);
    }

    // `..` beyond root must clamp safely at `/` and strip `.` / duplicate slashes.
    assert_eq!(super::normalize("/../../../../etc/passwd"), "/etc/passwd");
    assert_eq!(super::normalize("//a/./b//../c/"), "/a/c");

    // Usernames containing `@` split at the rightmost `@`.
    let at_user = crate::test_strict::strict_ok(
        "remote.at_user",
        Location::parse("sftp://anna@corp@files.example.com:2222/team/../docs/"),
    );
    assert_eq!(at_user.user, "anna@corp");
    assert_eq!(at_user.host, "files.example.com");
    assert_eq!(at_user.port, 2222);
    assert_eq!(at_user.path, "/docs");
    assert!(at_user.server().password.is_empty());

    crate::test_strict::strict_budget_ms("remote.2k_parse", 80, || {
        for i in 0..2_000 {
            let loc = Location::parse(&format!("davs://u@host.local:8443/root/sub_{i}/item.txt")).unwrap();
            assert_eq!(loc.name(), "item.txt");
        }
    });
}
