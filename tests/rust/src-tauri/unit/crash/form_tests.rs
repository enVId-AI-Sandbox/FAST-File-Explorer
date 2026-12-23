    use super::*;

    #[test]
    fn a_report_is_sent_only_once() {
        let dir = std::env::temp_dir().join(format!("fast-claim-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let log = dir.join("crash-1.txt");
        std::fs::write(&log, "x").unwrap();
        let first = Claim::take(&log).unwrap();
        assert!(Claim::take(&log).err().unwrap().contains("being sent"));
        drop(first);
        let again = Claim::take(&log).unwrap();
        drop(again);
        crashlog::mark_sent(&log);
        assert!(Claim::take(&log).err().unwrap().contains("already sent"));
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn the_report_goes_into_the_one_field() {
        let b = form_body("Kind: Crash\nline two & more=");
        assert_eq!(b, "entry.1859183185=Kind%3A%20Crash%0Aline%20two%20%26%20more%3D");
    }

    #[test]
    fn a_long_report_keeps_its_start_and_its_end() {
        let text: String = (0..100_000).map(|i| char::from(b'a' + (i % 26) as u8)).collect();
        let s = shorten(&text, 1000);
        assert!(s.chars().count() < 1100);
        assert!(s.starts_with(&text[..300]));
        assert!(s.ends_with(&text[text.len() - 700..]));
        assert!(s.contains("[... shortened ...]"));
        assert_eq!(shorten("short", 1000), "short");
    }

    #[test]
    fn google_answers_are_read() {
        assert!(outcome(200, None).is_ok());
        assert!(outcome(302, Some("https://accounts.google.com/ServiceLogin?x=1")).unwrap_err().contains("sign-in"));
        assert!(outcome(401, None).unwrap_err().contains("sign-in"));
        assert!(outcome(302, Some("https://docs.google.com/forms/x")).unwrap_err().contains("redirected"));
        assert!(outcome(400, None).unwrap_err().contains("did not accept"));
        assert!(outcome(429, None).unwrap_err().contains("too many"));
        assert!(outcome(500, None).unwrap_err().contains("500"));
    }

    #[test]
    fn filter_crash_report_strips_excluded_telemetry_metrics() {
        let raw = "\
=== FAST File Explorer crash report ===
Kind: Panic

--- Problem ---
index out of bounds

--- Computer ---
App:        FAST File Explorer 40.0.0
OS:         Windows 11
CPU:        Ryzen 9 (16 logical cores)
Memory:     64.0 GB total, 40.0 GB free
WebView:    132.0

--- Window state (last known) ---
tab: C:\\Work

--- What happened last (oldest first, last 1 events) ---
12:00:00 -> open
=== end ===
";
        let filtered = filter_crash_report(raw, true, &["cpu".into(), "context".into()]);
        assert!(filtered.contains("index out of bounds"));
        assert!(filtered.contains("OS:         Windows 11"));
        assert!(!filtered.contains("Ryzen 9"));
        assert!(!filtered.contains("Window state"));
        assert!(filtered.contains("What happened last"));

        let stripped_all = filter_crash_report(raw, false, &[]);
        assert!(stripped_all.contains("index out of bounds"));
        assert!(!stripped_all.contains("Windows 11"));
        assert!(!stripped_all.contains("What happened last"));
    }
