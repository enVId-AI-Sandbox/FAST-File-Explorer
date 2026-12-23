#[test]
fn a_silent_page_is_frozen_only_when_visible_and_after_the_first_beat() {
    use super::is_frozen;
    assert!(is_frozen(30_000, 10_000, true, true, 15_000));
    assert!(!is_frozen(30_000, 20_000, true, true, 15_000));
    assert!(!is_frozen(30_000, 10_000, false, true, 15_000));
    assert!(!is_frozen(30_000, 0, true, false, 15_000));
}

use super::*;

#[test]
fn stamps_are_utc_dates() {
    assert_eq!(stamp(0), "1970-01-01 00:00:00");
    assert_eq!(stamp(1_700_000_000), "2023-11-14 22:13:20");
}

#[test]
fn commands_without_an_end_are_the_ones_that_were_running() {
    let t: Vec<String> = ["00:00:01.000 -> a", "00:00:01.100 -> b", "00:00:01.200 <- a 100ms", "00:00:01.300 !! c boom"].iter().map(|s| s.to_string()).collect();
    let p = pending_commands(&t);
    assert_eq!(p.len(), 1);
    assert!(p[0].ends_with("-> b"));
}

#[test]
fn e_mail_addresses_do_not_get_into_a_log() {
    assert_eq!(redact("sent to me@example.com now"), "sent to <email> now");
}

#[test]
fn an_unclean_exit_leaves_a_report_and_a_clean_one_does_not() {
    let dir = std::env::temp_dir().join(format!("fast-crash-test-{}", now_ms()));
    std::fs::create_dir_all(&dir).unwrap();
    std::fs::write(dir.join("running.marker"), "1700000000").unwrap();
    std::fs::write(dir.join("last-events.log"), "00:00:01.000 -> copy_items\n").unwrap();
    let r = init(&dir, "0.0.0", "test").expect("a report");
    let text = std::fs::read_to_string(r).unwrap();
    assert!(text.contains("ended without closing properly"));
    assert!(text.contains("Last activity (UTC):"));
    assert!(text.contains("copy_items"));
    assert!(text.contains("Commands still running"));
    assert_eq!(list(&dir).len(), 1);
    assert_eq!(clear(&dir), 1);
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn delete_one_removes_only_chosen_log_and_rejects_traversal() {
    let dir = std::env::temp_dir().join(format!("fast-crash-del-{}", now_ms()));
    std::fs::create_dir_all(&dir).unwrap();
    let a = dir.join("crash-2026-01-01-00-00-01.txt");
    let b = dir.join("crash-2026-01-01-00-00-02.txt");
    std::fs::write(&a, "first").unwrap();
    std::fs::write(a.with_extension("sent"), "").unwrap();
    std::fs::write(&b, "second").unwrap();

    assert!(delete_one(&dir, "../evil.txt").is_err());
    assert!(delete_one(&dir, "other.txt").is_err());
    assert!(delete_one(&dir, "crash-2026-01-01-00-00-01.txt").unwrap());
    assert!(!a.exists());
    assert!(!a.with_extension("sent").exists());
    assert!(b.exists());
    assert_eq!(list(&dir).len(), 1);
    assert!(!delete_one(&dir, "crash-2026-01-01-00-00-99.txt").unwrap());
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn clock_skew_redaction_utf8_boundaries_and_log_cap_never_panic() {
    // Reversed timestamps (`ended_at < started`) must saturate cleanly rather than wrapping around.
    let report = crate::test_strict::strict_no_panic("crashlog.clock_skew", || {
        build_with_end(
            "Crash",
            "bad clock test from admin@example.com with 日本語",
            Some("src/main.rs:1:1"),
            1_700_000_500,
            Some(1_700_000_100),
            "44.10.0",
            "120",
            "tab=/é/テスト email=user@domain.org",
            vec!["00:00:01.000 -> open_dir".into()],
        )
    });
    assert!(report.contains("<email>"));
    assert!(!report.contains("admin@example.com"));
    assert!(!report.contains("user@domain.org"));
    assert!(report.contains("up 0 s"));

    // Prune enforces KEEP_LOGS ceiling so reports never grow unbounded.
    let dir = std::env::temp_dir().join(format!("fast-crash-prune-{}", now_ms()));
    std::fs::create_dir_all(&dir).unwrap();
    for i in 0..(KEEP_LOGS + 5) {
        std::fs::write(dir.join(format!("crash-2026-01-01-00-00-{i:02}.txt")), "entry").unwrap();
    }
    prune(&dir);
    assert_eq!(list(&dir).len(), KEEP_LOGS);
    assert!(delete_one(&dir, "crash-..\\evil.txt").is_err());
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn set_visible_false_suppresses_frozen_detection_while_hidden_in_tray() {
    heartbeat(true, false, 5);
    assert!(is_frozen(100_000, 1_000, VISIBLE.load(Ordering::Relaxed), true, 5_000));
    set_visible(false);
    assert!(!is_frozen(100_000, 1_000, VISIBLE.load(Ordering::Relaxed), true, 5_000));
    set_visible(true);
    assert!(VISIBLE.load(Ordering::Relaxed));
    assert!(!is_frozen(LAST_BEAT.load(Ordering::Relaxed) + 100, LAST_BEAT.load(Ordering::Relaxed), true, true, 5_000));
}

#[test]
fn redact_scrubs_url_credentials_and_delimited_emails() {
    let out = redact("failed connecting to sftp://alice:s3cr3t@host.example/path and (bob@company.org)\ncontact\tcarol@test.io");
    assert!(!out.contains("s3cr3t"), "{out}");
    assert!(!out.contains("alice:s3cr3t"), "{out}");
    assert!(out.contains("<credentials>@host.example"), "{out}");
    assert!(!out.contains("bob@company.org"), "{out}");
    assert!(!out.contains("carol@test.io"), "{out}");
}
