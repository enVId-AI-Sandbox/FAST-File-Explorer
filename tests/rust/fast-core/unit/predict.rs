use super::*;

#[test]
fn learns_transitions_and_ranks_them_first() {
    let mut p = Predictor::default();
    let now = 1_700_000_000;
    for _ in 0..5 {
        p.record(Some("/home/u"), "/home/u/projects", now);
    }
    p.record(Some("/home/u"), "/home/u/Downloads", now);
    p.record(Some("/elsewhere"), "/home/u/Music", now);
    let top = p.predict("/home/u", 3, now);
    assert_eq!(top[0], "/home/u/projects");
    assert_eq!(top[1], "/home/u/Downloads");
    assert_eq!(top[2], "/home/u/Music"); // popular child, never opened from here
    assert!(p.predict("/nowhere", 3, now).is_empty());
}

#[test]
fn old_habits_fade() {
    let mut p = Predictor::default();
    let t0 = 1_700_000_000;
    for _ in 0..4 {
        p.record(Some("/a"), "/a/old", t0);
    }
    let later = t0 + (HALF_LIFE_SECS as i64) * 4;
    p.record(Some("/a"), "/a/new", later);
    assert_eq!(p.predict("/a", 1, later), vec!["/a/new"]);
}

#[test]
fn child_detection_handles_separators() {
    assert!(is_child("/a", "/a/b"));
    assert!(is_child("C:\\", "C:\\Users"));
    assert!(is_child("C:\\Users", "C:\\Users\\me"));
    assert!(!is_child("/a", "/a/b/c"));
    assert!(!is_child("/a", "/ab"));
    assert!(!is_child("/a", "/a"));
}

#[test]
fn stays_bounded() {
    let mut p = Predictor::default();
    for i in 0..(MAX_DIRS + 500) {
        p.record(Some("/root"), &format!("/root/d{i}"), 1_700_000_000 + i as i64);
    }
    assert!(p.visits.len() <= MAX_DIRS);
    assert!(p.transitions["/root"].len() <= MAX_TRANSITIONS_PER_DIR);
}

#[test]
fn frequently_used_counts_only_the_latest_navigations() {
    let mut p = Predictor::default();
    // An old habit, then a newer one.
    for i in 0..20 {
        p.record(None, "/old", 1000 + i);
    }
    for i in 0..10 {
        p.record(None, "/new", 2000 + i);
    }
    let all = FrequentPolicy { window: 0, time_weight: 0.0, min_visits: 1.0, recency_bias: 0.0 };
    assert_eq!(p.frequent_list(5, &all)[0], "/old");
    let recent = FrequentPolicy { window: 10, ..all };
    assert_eq!(p.frequent_list(5, &recent), vec!["/new"], "what fell out of the window is gone");
}

#[test]
fn time_open_can_outweigh_how_often() {
    let mut p = Predictor::default();
    let mut t = 0;
    let mut at: Option<&str> = None;
    let mut go = |p: &mut Predictor, to: &'static str, wait: i64| {
        p.record(at, to, t);
        at = Some(to);
        t += wait;
    };
    // /quick: opened 6 times for a second each. /long: opened 3 times for ten minutes each.
    for _ in 0..3 {
        go(&mut p, "/quick", 1);
        go(&mut p, "/other", 1);
        go(&mut p, "/quick", 1);
        go(&mut p, "/long", 600);
    }
    go(&mut p, "/end", 1);
    let by_count = FrequentPolicy { window: 0, time_weight: 0.0, min_visits: 1.0, recency_bias: 0.0 };
    let by_time = FrequentPolicy { time_weight: 100.0, ..by_count };
    assert_eq!(p.frequent_list(2, &by_count)[0], "/quick");
    assert_eq!(p.frequent_list(2, &by_time)[0], "/long");
}

#[test]
fn a_folder_needs_enough_visits_to_be_listed() {
    let mut p = Predictor::default();
    p.record(None, "/once", 1);
    p.record(None, "/twice", 2);
    p.record(None, "/twice", 3);
    let pol = FrequentPolicy { min_visits: 2.0, ..Default::default() };
    assert_eq!(p.frequent_list(5, &pol), vec!["/twice"]);
}

#[test]
fn dragged_in_folders_start_with_a_default_and_fade_if_unused() {
    let mut p = Predictor::default();
    p.seed(&["/b".into(), "/a".into()], 3.0);
    let pol = FrequentPolicy { window: 10, time_weight: 0.0, min_visits: 1.0, recency_bias: 0.0 };
    // Equal frequency: alphabetical.
    assert_eq!(p.frequent_list(5, &pol), vec!["/a", "/b"]);
    // Other navigations pass; the seeds fade away unless opened.
    for i in 0..6 {
        p.record(None, "/busy", i);
    }
    p.record(None, "/a", 7);
    let list = p.frequent_list(5, &FrequentPolicy { min_visits: 1.0, ..pol });
    assert_eq!(list[0], "/busy");
    assert!(list.contains(&"/a".to_string()), "opened, so it stays: {list:?}");
    for i in 0..12 {
        p.record(None, "/busy", 10 + i);
    }
    assert!(!p.frequent_list(5, &FrequentPolicy { min_visits: 1.0, ..pol }).contains(&"/b".to_string()), "never opened, so it faded out");
}

#[test]
fn a_removed_folder_returns_when_opened() {
    let mut p = Predictor::default();
    for i in 0..3 {
        p.record(None, "/x", i);
    }
    let pol = FrequentPolicy { min_visits: 1.0, ..Default::default() };
    p.forget_frequent("/x");
    assert!(p.frequent_list(5, &pol).is_empty());
    p.record(None, "/x", 10);
    assert_eq!(p.frequent_list(5, &pol), vec!["/x"]);
}

fn mk_file(name: &str, modified: Option<i64>) -> crate::entry::FileEntry {
    crate::entry::FileEntry {
        name: name.into(),
        is_dir: false,
        is_symlink: false,
        is_hidden: false,
        size: 1024,
        modified,
        created: None,
    }
}

#[test]
fn predicts_files_by_history_and_when_deviating_via_extension_habit() {
    let mut p = Predictor::default();
    let now = 1_700_000_000;
    for i in 0..6 {
        p.record(Some("C:\\Work"), "C:\\Work\\Rust", now + i);
        p.record_file_open("C:\\Work\\Rust\\main.rs", Some("C:\\Work\\Rust"), now + i);
        p.record_file_open("C:\\Work\\Rust\\lib.rs", Some("C:\\Work\\Rust"), now + i);
    }
    // User deviates to an unfamiliar folder.
    assert!(p.is_deviation(Some("C:\\Work"), "D:\\Random\\Other", now + 20));
    assert!(!p.is_deviation(Some("C:\\Work"), "C:\\Work\\Rust", now + 20));

    let cold_entries = vec![
        mk_file("notes.txt", Some(now - 90 * 86_400)),
        mk_file("prototype.rs", Some(now - 60)),
        mk_file("archive.zip", Some(now - 90 * 86_400)),
    ];
    let pred = p.predict_files("D:\\Random\\Other", &cold_entries, true, 3, now + 20);
    assert_eq!(pred[0].name, "prototype.rs");
    assert!(pred[0].reason.contains(".rs"));
}

#[test]
fn folder_priority_profile_summary_and_clear_work() {
    let mut p = Predictor::default();
    let now = 1_700_000_000;
    for i in 0..4 {
        p.record(Some("/home"), "/home/projects", now + i);
        p.record_file_open("/home/projects/app.rs", Some("/home/projects"), now + i);
    }
    p.record(Some("/home"), "/home/tmp", now + 10);
    assert!(p.folder_priority("/home/projects", Some("/home"), now + 10) > p.folder_priority("/home/tmp", Some("/home"), now + 10));

    let summary = p.profile_summary(now + 10);
    assert_eq!(summary.total_folder_visits, 5);
    assert_eq!(summary.total_file_opens, 4);
    assert_eq!(summary.top_folders[0].path, "/home/projects");
    assert_eq!(summary.top_files[0].path, "/home/projects/app.rs");
    assert_eq!(summary.top_extensions[0].ext, "rs");
    assert!(p.item_count() > 0 && p.memory_bytes() > 0);

    p.clear();
    assert_eq!(p.item_count(), 0);
    let cleared = p.profile_summary(now + 10);
    assert_eq!(cleared.total_folder_visits, 0);
    assert_eq!(cleared.total_file_opens, 0);
}

#[test]
fn corrupt_predictor_loads_empty_and_1k_visits_meet_latency_and_cap_budgets() {
    let dir = tempfile::tempdir().unwrap();
    let file = dir.path().join("bad-pred.json");
    std::fs::write(&file, b"{broken\xff\xfejson").unwrap();
    let recovered = crate::test_strict::strict_no_panic("predict.load_corrupt", || Predictor::load(&file));
    assert_eq!(recovered.item_count(), 0);

    let mut p = Predictor::default();
    let now = 1_700_000_000i64;
    crate::test_strict::strict_budget_ms("predict.1k_visits_and_queries", 120, || {
        for i in 0..1_000i64 {
            let from = format!("/home/proj_{}", i % 25);
            let to = format!("/home/proj_{}", (i + 1) % 25);
            p.record(Some(&from), &to, now + i);
            p.record_file_open(&format!("{to}/file_{}.rs", i % 10), Some(&to), now + i);
        }
        let freq = p.frequent_list(10, &FrequentPolicy::default());
        assert!(!freq.is_empty() && freq.len() <= 10);
        assert!(p.folder_priority("/home/proj_1", Some("/home/proj_0"), now + 1001) > 0.0);
    });
}
