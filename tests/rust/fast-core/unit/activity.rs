use super::*;

fn quiet_log() -> Log {
    let mut l = Log::new();
    l.to_file = false;
    l
}

#[test]
fn quick_actions_that_went_well_are_left_out_unless_everything_is_on() {
    let mut l = quiet_log();
    let a = l.begin("command", "list_dir", "", false, Duration::ZERO);
    l.end(a, None);
    assert!(l.events.is_empty());
    let b = l.begin("command", "create_item", "", true, Duration::ZERO);
    l.end(b, None);
    assert_eq!(l.events.len(), 1, "what the person asked for is always kept");
    let c = l.begin("command", "list_dir", "", false, Duration::ZERO);
    l.end(c, Some("access denied"));
    assert_eq!(l.events.back().unwrap().level, Level::Error);
    l.everything = true;
    let d = l.begin("command", "list_dir", "", false, Duration::ZERO);
    l.end(d, None);
    assert_eq!(l.events.len(), 3);
}

#[test]
fn an_action_with_no_progress_is_flagged_hung_then_again_less_often_and_says_how_it_ended() {
    let mut l = quiet_log();
    let id = l.begin("transfer", "copy #4", "reading folder event", false, Duration::ZERO);
    let start = Instant::now();
    l.check_hung(start + Duration::from_secs(5));
    assert!(l.events.is_empty(), "not yet");
    l.check_hung(start + Duration::from_secs(16));
    assert_eq!(l.events.len(), 1);
    assert_eq!(l.events[0].level, Level::Hung);
    assert!(l.events[0].detail.contains("reading folder event"));
    l.check_hung(start + Duration::from_secs(20));
    assert_eq!(l.events.len(), 1, "once, not every second");
    l.check_hung(start + Duration::from_secs(50));
    assert_eq!(l.events.len(), 2);
    assert!(l.snapshot(0, start + Duration::from_secs(50)).active[0].hung);
    l.end(id, None);
    let last = l.events.back().unwrap();
    assert_eq!(last.level, Level::Warn);
    assert!(last.what.contains("finished after being stuck"));
}

#[test]
fn progress_and_waiting_on_purpose_are_not_hung() {
    let mut l = quiet_log();
    let busy = l.begin("transfer", "copy #1", "", false, Duration::ZERO);
    let queued = l.begin("transfer", "copy #2", "", false, Duration::ZERO);
    l.set_waiting(queued, true);
    let later = Instant::now() + Duration::from_secs(20);
    l.beat(busy);
    l.check_hung(Instant::now() + Duration::from_secs(5));
    assert!(l.events.is_empty());
    l.check_hung(later);
    // Only the one that was not waiting is flagged.
    assert_eq!(l.events.len(), 1);
    assert!(l.events[0].what.contains("copy #1"));
}

#[test]
fn only_the_newest_events_are_kept_and_asking_after_a_number_gives_what_is_newer() {
    let mut l = quiet_log();
    for i in 0..(KEEP + 10) {
        l.push(Level::Info, "x", "e", &i.to_string(), None);
    }
    assert_eq!(l.events.len(), KEEP);
    let snap = l.snapshot((KEEP + 5) as u64, Instant::now());
    assert_eq!(snap.events.len(), 5);
    assert_eq!(snap.last_seq, (KEEP + 10) as u64);
}

#[test]
fn the_file_is_written_as_things_happen_and_rolled_over_when_big() {
    let dir = tempfile::tempdir().unwrap();
    let mut l = Log::new();
    l.folder = Some(dir.path().to_path_buf());
    l.push(Level::Warn, "read", "stalled", "E:\\clip.ts", None);
    let text = std::fs::read_to_string(dir.path().join("activity.log")).unwrap();
    assert!(text.contains("WARN") && text.contains("stalled") && text.contains("E:\\clip.ts"));
    // A file already over the limit is moved aside.
    let big = "x".repeat(FILE_LIMIT as usize + 10);
    l.sink = None;
    std::fs::write(dir.path().join("activity.log"), big).unwrap();
    l.push(Level::Info, "app", "next", "", None);
    assert!(dir.path().join("activity.old.log").exists());
    let fresh = std::fs::read_to_string(dir.path().join("activity.log")).unwrap();
    assert!(fresh.contains("next") && fresh.len() < 1000);
}

#[test]
fn names_come_from_the_closure_type_and_actions_are_told_from_lookups() {
    assert_eq!(command_name("app_lib::commands::open_item::{{closure}}::{{closure}}"), "open_item");
    assert_eq!(command_name("plain"), "plain");
    assert!(is_action("create_item") && is_action("open_item") && is_action("delete_start"));
    assert!(!is_action("list_dir") && !is_action("get_details"));
}

#[test]
fn a_line_reads_well() {
    let e = Event { seq: 1, at_ms: 1_700_000_000_250, level: Level::Hung, area: "command".into(), what: "open_item is not responding".into(), detail: "D:\\a.ts".into(), took_ms: Some(15000) };
    let line = format_line(&e);
    assert!(line.starts_with("2023-11-14 22:13:20.250 UTC HUNG "), "{line}");
    assert!(line.contains("open_item is not responding — D:\\a.ts (15000 ms)"));
}
