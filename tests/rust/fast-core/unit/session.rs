use super::*;

#[test]
fn first_run_seeds_pins_and_roundtrips() {
    let d = tempfile::tempdir().unwrap();
    let f = d.path().join("session.json");
    let mut s = Session::load(&f);
    assert!(s.pins.is_some());
    s.tabs.push(Tab {
        id: "t1".into(), location: "/tmp".into(), group_id: None,
        history: (0..80).map(|i| format!("/p{i}")).collect(), history_index: 79,
    });
    s.pins = Some(vec![]); // user removed every pin: must stay empty
    s.normalize();
    assert_eq!(s.tabs[0].history.len(), 50);
    assert_eq!(s.tabs[0].history_index, 49);
    s.save(&f).unwrap();
    let back = Session::load(&f);
    assert_eq!(back, s);
    assert_eq!(back.pins, Some(vec![]));
}

#[test]
fn corrupt_files_never_panic_and_normalize_saturates_history_bounds() {
    let d = tempfile::tempdir().unwrap();
    let corrupt = d.path().join("corrupt.json");
    for payload in [b"{broken json".as_slice(), b"\xff\x00\xfe\x80", b"{\"tabs\":123}"] {
        std::fs::write(&corrupt, payload).unwrap();
        let loaded = crate::test_strict::strict_no_panic("session.load_corrupt", || Session::load(&corrupt));
        assert!(loaded.tabs.is_empty());
        assert!(loaded.pins.is_some());
    }

    let mut s = Session {
        recent: (0..250)
            .map(|i| Recent { path: format!("/r/{i}"), is_dir: false, at: i })
            .collect(),
        tabs: vec![Tab {
            id: "t-early".into(),
            location: "/".into(),
            group_id: None,
            history: (0..80).map(|i| format!("/p{i}")).collect(),
            history_index: 5, // smaller than cut=30: must saturate at 0 without underflow
        }],
        ..Default::default()
    };
    s.normalize();
    assert_eq!(s.recent.len(), MAX_RECENT);
    assert_eq!(s.tabs[0].history.len(), 50);
    assert_eq!(s.tabs[0].history_index, 0);
}

#[test]
fn concurrent_session_saves_leave_valid_json() {
    let d = tempfile::tempdir().unwrap();
    let file = std::sync::Arc::new(d.path().join("race-session.json"));
    let f_clone = file.clone();
    crate::test_strict::strict_concurrent("session.concurrent_save", 4, move |tid| {
        let mut s = Session {
            pins: Some(vec![Pin {
                path: format!("/worker/{tid}"),
                label: format!("W{tid}"),
                builtin: false,
                is_file: false,
            }]),
            ..Default::default()
        };
        s.tabs.push(Tab {
            id: format!("tab-{tid}"),
            location: format!("/worker/{tid}"),
            group_id: None,
            history: vec![format!("/worker/{tid}")],
            history_index: 0,
        });
        crate::test_strict::strict_ok("session.save", s.save(&f_clone));
    });
    let final_state = Session::load(&file);
    assert_eq!(final_state.tabs.len(), 1);
}
