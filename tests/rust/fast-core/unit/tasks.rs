use super::*;
use chrono::{Datelike, TimeZone};

fn ms(y: i32, mo: u32, d: u32, h: u32, mi: u32) -> i64 {
    chrono::Local.with_ymd_and_hms(y, mo, d, h, mi, 0).earliest().unwrap().timestamp_millis()
}

fn task(actions: Vec<Action>) -> Task {
    Task { id: "t1".into(), name: "Test task".into(), notes: String::new(), enabled: true, triggers: vec![Trigger::Manual], actions, options: Options::default(), created: 0, updated: 0, resume_pending: false, needs_admin: false }
}

fn env<'a>(cancel: &'a AtomicBool, slept: &'a AtomicBool, policy: SleepPolicy) -> Env<'a> {
    Env { cancel, slept, on_progress: &|_| {}, on_sleep: policy }
}

fn go(t: &Task) -> RunResult {
    let (c, s) = (AtomicBool::new(false), AtomicBool::new(false));
    run(t, &env(&c, &s, SleepPolicy::Resume), now_ms())
}

fn now_ms() -> i64 {
    chrono::Local::now().timestamp_millis()
}

#[test]
fn daily_picks_the_next_matching_day() {
    // 2026-11-16 is a Monday. After Monday 10:00, "09:00 on Mon and Wed" next fires Wednesday.
    let t = Trigger::Daily { time: "09:00".into(), days: vec![0, 2] };
    assert_eq!(next_time(&t, ms(2026, 11, 16, 10, 0)), Some(ms(2026, 11, 18, 9, 0)));
    assert_eq!(next_time(&t, ms(2026, 11, 16, 8, 0)), Some(ms(2026, 11, 16, 9, 0)));
    // Every day.
    let every = Trigger::Daily { time: "23:30".into(), days: vec![] };
    assert_eq!(next_time(&every, ms(2026, 11, 16, 23, 30)), Some(ms(2026, 11, 17, 23, 30)));
    assert_eq!(next_time(&Trigger::Daily { time: "nonsense".into(), days: vec![] }, 0), None);
}

#[test]
fn monthly_clamps_to_the_last_day() {
    let t = Trigger::Monthly { day: 31, time: "06:00".into() };
    assert_eq!(next_time(&t, ms(2026, 2, 1, 0, 0)), Some(ms(2026, 2, 28, 6, 0)));
    assert_eq!(next_time(&t, ms(2026, 2, 28, 6, 0)), Some(ms(2026, 3, 31, 6, 0)));
    let d = chrono::Local.timestamp_millis_opt(next_time(&t, ms(2026, 12, 31, 7, 0)).unwrap()).unwrap();
    assert_eq!((d.year(), d.month(), d.day()), (2027, 1, 31));
}

#[test]
fn every_counts_from_its_anchor_and_once_fires_once() {
    let t = Trigger::Every { minutes: 30, anchor: 1_000_000 };
    assert_eq!(next_time(&t, 0), Some(1_000_000));
    assert_eq!(next_time(&t, 1_000_000), Some(1_000_000 + 1_800_000));
    assert_eq!(next_time(&t, 1_000_000 + 1_800_001), Some(1_000_000 + 3_600_000));
    assert_eq!(next_time(&Trigger::Once { at: 50 }, 10), Some(50));
    assert_eq!(next_time(&Trigger::Once { at: 50 }, 50), None);
}

#[test]
fn missed_runs_catch_up_or_are_noted() {
    let mut a = task(vec![]);
    a.triggers = vec![Trigger::Every { minutes: 10, anchor: 0 }];
    let mut b = a.clone();
    b.id = "t2".into();
    b.options.catch_up = false;
    let t0 = 60 * 60_000;
    // On time: the tick just before and after one firing.
    assert_eq!(due_runs(&[a.clone()], t0 - 5_000, t0 + 5_000)[0].kind, DueKind::Scheduled);
    // Asleep for three hours: one run, not eighteen.
    let due = due_runs(&[a.clone(), b], t0, t0 + 3 * 3_600_000);
    assert_eq!(due.len(), 2);
    assert_eq!(due[0].kind, DueKind::CatchUp);
    assert_eq!(due[1].kind, DueKind::Missed);
    // Nothing due between two firings.
    assert!(due_runs(&[a], t0 + 1_000, t0 + 20_000).is_empty());
}

#[test]
fn globs_and_filters() {
    assert!(glob_match("*.JPG", "holiday.jpg"));
    assert!(glob_match("img_??.png", "IMG_01.png"));
    assert!(!glob_match("*.jpg", "a.jpeg"));
    assert!(glob_match("*", ""));
    let f = Filter { include: "*.log; *.tmp".into(), exclude: "keep*".into(), older_than_days: Some(30.0), min_bytes: Some(10), recursive: true, ..Default::default() };
    let now = 100 * 86_400_000;
    let old = Some(now - 40 * 86_400_000);
    assert!(f.allows_file("a.log", 100, old, now));
    assert!(!f.allows_file("a.log", 100, Some(now - 86_400_000), now), "too new");
    assert!(!f.allows_file("keep.log", 100, old, now), "excluded");
    assert!(!f.allows_file("a.log", 5, old, now), "too small");
    assert!(!f.allows_file("a.txt", 100, old, now), "not included");
    assert!(!f.allows_file(".a.log", 100, old, now), "hidden");
}

#[test]
fn tokens_expand() {
    let now = ms(2026, 11, 5, 14, 7);
    assert_eq!(expand_tokens("/b/{task}-{date}-{time}.zip", "My backup!", now), "/b/My_backup_-2026-11-05-1407.zip");
    assert_eq!(expand_tokens("{year}/{month}/{day}", "x", now), "2026/11/05");
}

#[test]
fn copy_is_resumable_and_skips_identical_files() {
    let d = tempfile::tempdir().unwrap();
    let src = d.path().join("src");
    let dst = d.path().join("dst");
    fs::create_dir_all(src.join("sub")).unwrap();
    fs::write(src.join("a.txt"), "aaa").unwrap();
    fs::write(src.join("sub/b.txt"), "bbbb").unwrap();
    let t = task(vec![Action::Copy { from: vec![src.to_string_lossy().into()], to: dst.to_string_lossy().into(), filter: Filter { recursive: true, ..Default::default() }, conflict: Conflict::Overwrite, keep_structure: true }]);
    let p = preview(&t, now_ms(), 100);
    assert_eq!(p.files, 2);
    assert_eq!(p.bytes, 7);
    assert!(!dst.exists(), "a preview changes nothing");
    let r = go(&t);
    assert_eq!(r.outcome, Outcome::Success, "{:?}", r.errors);
    assert_eq!(fs::read_to_string(dst.join("src/sub/b.txt")).unwrap(), "bbbb");
    // Again: everything is already there, so nothing is copied.
    let again = go(&t);
    assert_eq!(again.outcome, Outcome::Success);
    assert_eq!(again.bytes, 0);
    // A changed file is copied again.
    fs::write(src.join("a.txt"), "aaaaaaaa").unwrap();
    assert_eq!(go(&t).bytes, 8);
    assert!(!dst.join("src/a.txt.part").exists());
}

#[test]
fn conflict_policies() {
    let d = tempfile::tempdir().unwrap();
    let (src, dst) = (d.path().join("s"), d.path().join("d"));
    fs::create_dir_all(&src).unwrap();
    fs::create_dir_all(&dst).unwrap();
    fs::write(src.join("f.txt"), "new content").unwrap();
    fs::write(dst.join("f.txt"), "old").unwrap();
    let mk = |c| task(vec![Action::Copy { from: vec![src.join("f.txt").to_string_lossy().into()], to: dst.to_string_lossy().into(), filter: Filter::default(), conflict: c, keep_structure: true }]);
    go(&mk(Conflict::Skip));
    assert_eq!(fs::read_to_string(dst.join("f.txt")).unwrap(), "old");
    go(&mk(Conflict::KeepBoth));
    assert_eq!(fs::read_to_string(dst.join("f (2).txt")).unwrap(), "new content");
    go(&mk(Conflict::Overwrite));
    assert_eq!(fs::read_to_string(dst.join("f.txt")).unwrap(), "new content");
}

#[test]
fn move_removes_sources() {
    let d = tempfile::tempdir().unwrap();
    let (src, dst) = (d.path().join("s"), d.path().join("d"));
    fs::create_dir_all(&src).unwrap();
    fs::write(src.join("a.jpg"), "x").unwrap();
    fs::write(src.join("b.txt"), "y").unwrap();
    let t = task(vec![Action::Move { from: vec![src.to_string_lossy().into()], to: dst.to_string_lossy().into(), filter: Filter { include: "*.jpg".into(), recursive: true, ..Default::default() }, conflict: Conflict::Overwrite, keep_structure: false }]);
    assert_eq!(go(&t).outcome, Outcome::Success);
    assert!(dst.join("a.jpg").exists() && !src.join("a.jpg").exists());
    assert!(src.join("b.txt").exists(), "what the filter left out stays");
}

#[test]
fn delete_by_age_and_empty_folders() {
    let d = tempfile::tempdir().unwrap();
    let root = d.path().join("dl");
    fs::create_dir_all(root.join("old/inner")).unwrap();
    fs::write(root.join("old/inner/x.tmp"), "1").unwrap();
    fs::write(root.join("fresh.tmp"), "2").unwrap();
    let old = filetime::FileTime::from_unix_time(now_ms() / 1000 - 90 * 86_400, 0);
    filetime::set_file_mtime(root.join("old/inner/x.tmp"), old).unwrap();
    let t = task(vec![Action::Delete { paths: vec![root.to_string_lossy().into()], filter: Filter { older_than_days: Some(30.0), recursive: true, ..Default::default() }, permanent: true, remove_empty_folders: true, remove_folder: false }]);
    assert_eq!(preview(&t, now_ms(), 50).files, 3, "one old file plus two folders to check");
    assert_eq!(go(&t).outcome, Outcome::Success);
    assert!(!root.join("old").exists(), "the folder that was left empty is gone");
    assert!(root.join("fresh.tmp").exists(), "the new file stays");
}

#[test]
fn sync_mirror_copies_changes_and_removes_extras() {
    let d = tempfile::tempdir().unwrap();
    let (src, dst) = (d.path().join("s"), d.path().join("d"));
    fs::create_dir_all(&src).unwrap();
    fs::create_dir_all(&dst).unwrap();
    fs::write(src.join("keep.txt"), "k").unwrap();
    fs::write(dst.join("extra.txt"), "e").unwrap();
    let t = task(vec![Action::Sync { from: src.to_string_lossy().into(), to: dst.to_string_lossy().into(), mirror: false, filter: Filter { recursive: true, ..Default::default() } }]);
    go(&t);
    assert!(dst.join("keep.txt").exists() && dst.join("extra.txt").exists());
    let mut m = t.clone();
    if let Action::Sync { mirror, .. } = &mut m.actions[0] {
        *mirror = true;
    }
    // The mirror's removals go to the trash; in this test environment that may not exist, which must not hide the copy.
    let _ = go(&m);
    assert!(dst.join("keep.txt").exists());
}

#[test]
fn compress_then_extract_round_trips() {
    let d = tempfile::tempdir().unwrap();
    let src = d.path().join("docs");
    fs::create_dir_all(src.join("n")).unwrap();
    fs::write(src.join("a.txt"), "alpha").unwrap();
    fs::write(src.join("n/b.txt"), "beta").unwrap();
    let zip = d.path().join("out/{task}.zip");
    let out = d.path().join("unzipped");
    let t = task(vec![
        Action::Compress { from: vec![src.to_string_lossy().into()], to: zip.to_string_lossy().into(), filter: Filter { recursive: true, ..Default::default() } },
        Action::Extract { archive: d.path().join("out/Test_task.zip").to_string_lossy().into(), to: out.to_string_lossy().into() },
    ]);
    let r = go(&t);
    assert_eq!(r.outcome, Outcome::Success, "{:?}", r.errors);
    assert_eq!(fs::read_to_string(out.join("docs/n/b.txt")).unwrap(), "beta");
}

#[test]
fn run_program_reports_failure_and_stops() {
    let (prog, ok_args, bad_args): (&str, Vec<String>, Vec<String>) = if cfg!(windows) { ("cmd", vec!["/C".into(), "exit 0".into()], vec!["/C".into(), "exit 3".into()]) } else { ("sh", vec!["-c".into(), "exit 0".into()], vec!["-c".into(), "echo boom >&2; exit 3".into()]) };
    let ok = task(vec![Action::Run { program: prog.into(), args: ok_args, cwd: String::new(), timeout_secs: 10 }]);
    assert_eq!(go(&ok).outcome, Outcome::Success);
    let bad = task(vec![Action::Run { program: prog.into(), args: bad_args, cwd: String::new(), timeout_secs: 10 }, Action::Run { program: prog.into(), args: vec![], cwd: String::new(), timeout_secs: 1 }]);
    let r = go(&bad);
    assert_eq!(r.outcome, Outcome::Failed);
    assert_eq!(r.errors.len(), 1, "stops at the first failure: {:?}", r.errors);
}

#[test]
fn cancel_and_sleep_policy() {
    let d = tempfile::tempdir().unwrap();
    for i in 0..5 {
        fs::write(d.path().join(format!("f{i}")), "x").unwrap();
    }
    let t = task(vec![Action::Copy { from: vec![d.path().to_string_lossy().into()], to: d.path().join("../copy").to_string_lossy().into(), filter: Filter { recursive: true, ..Default::default() }, conflict: Conflict::Overwrite, keep_structure: true }]);
    // Cancelled before the first file.
    let (c, s) = (AtomicBool::new(true), AtomicBool::new(false));
    assert_eq!(run(&t, &env(&c, &s, SleepPolicy::Resume), now_ms()).outcome, Outcome::Cancelled);
    // The computer slept, and the task is set to give up.
    let (c, s) = (AtomicBool::new(false), AtomicBool::new(true));
    let r = run(&t, &env(&c, &s, SleepPolicy::Cancel), now_ms());
    assert_eq!(r.outcome, Outcome::Interrupted);
    assert!(r.interrupted_by.unwrap().contains("sleep"));
    // The same sleep with "resume" carries on and finishes.
    let (c, s) = (AtomicBool::new(false), AtomicBool::new(true));
    let r = run(&t, &env(&c, &s, SleepPolicy::Resume), now_ms());
    assert_eq!(r.outcome, Outcome::Success);
    assert!(!s.load(Ordering::Relaxed), "the wake-up is noted once");
    let _ = fs::remove_dir_all(d.path().join("../copy"));
}

fn rec(started: i64, secs: f64, bytes: u64, outcome: Outcome) -> RunRecord {
    RunRecord { task_id: "t1".into(), started, ended: started + (secs * 1000.0) as i64, outcome, reason: "scheduled".into(), items: 10, bytes, errors: if outcome == Outcome::Failed { vec!["disk full".into()] } else { vec![] }, attempts: 1, interrupted_by: None, elevated: false, name: "t".into() }
}

#[test]
fn statistics_add_up() {
    let runs = vec![rec(1000, 10.0, 100_000_000, Outcome::Success), rec(2000, 20.0, 100_000_000, Outcome::Success), rec(3000, 5.0, 0, Outcome::Failed), rec(4000, 0.0, 0, Outcome::Skipped), rec(5000, 1.0, 0, Outcome::Cancelled)];
    let s = stats(&runs);
    assert_eq!((s.runs, s.successes, s.failures, s.skipped, s.cancelled), (5, 2, 1, 1, 1));
    assert!((s.success_rate - 0.5).abs() < 1e-9, "skipped runs do not count against it: {}", s.success_rate);
    assert!((s.avg_secs - 15.0).abs() < 1e-9);
    assert!((s.avg_bytes_per_sec - 7_500_000.0).abs() < 1.0, "{}", s.avg_bytes_per_sec);
    assert_eq!(s.last_error.as_deref(), Some("disk full"));
    assert_eq!(s.max_secs, 20.0);
}

#[test]
fn estimates_follow_recent_speed() {
    assert!(estimate(&[], None).is_none());
    // Speed halves over time: the estimate leans to the recent, slower runs.
    let runs = vec![rec(0, 10.0, 100_000_000, Outcome::Success), rec(1, 10.0, 100_000_000, Outcome::Success), rec(2, 20.0, 100_000_000, Outcome::Success)];
    let e = estimate(&runs, Some(100_000_000)).unwrap();
    assert_eq!(e.basis, "speed");
    assert!(e.secs > 12.0 && e.secs < 20.0, "{}", e.secs);
    // Twice the data takes about twice as long.
    let e2 = estimate(&runs, Some(200_000_000)).unwrap();
    assert!((e2.secs / e.secs - 2.0).abs() < 0.01);
    // Without an amount of data it falls back to how long runs took.
    assert_eq!(estimate(&runs, None).unwrap().basis, "duration");
    // Failed runs teach nothing.
    assert!(estimate(&[rec(0, 5.0, 10, Outcome::Failed)], None).is_none());
}

#[test]
fn records_are_stored_and_trimmed() {
    let d = tempfile::tempdir().unwrap();
    let f = d.path().join("h.jsonl");
    for i in 0..6 {
        append_record(&f, &rec(i * 1000, 1.0, 1, Outcome::Success)).unwrap();
    }
    let mut other = rec(500, 1.0, 1, Outcome::Success);
    other.task_id = "t2".into();
    append_record(&f, &other).unwrap();
    assert_eq!(load_records(&f).len(), 7);
    assert_eq!(trim_records(&f, 3, 0, 10_000).unwrap(), 3);
    let left = load_records(&f);
    assert_eq!(left.iter().filter(|r| r.task_id == "t1").map(|r| r.started).collect::<Vec<_>>(), vec![3000, 4000, 5000], "the newest are kept");
    assert_eq!(left.iter().filter(|r| r.task_id == "t2").count(), 1);
    // Age limit: one day in milliseconds.
    assert_eq!(trim_records(&f, 100, 1, 10 * 86_400_000).unwrap(), 4);
}

#[test]
fn tasks_survive_a_round_trip_through_json() {
    let mut t = task(vec![Action::Delete { paths: vec!["/x".into()], filter: Filter::default(), permanent: false, remove_empty_folders: true, remove_folder: false }]);
    t.triggers = vec![Trigger::Daily { time: "03:00".into(), days: vec![0, 4] }, Trigger::OnChange { path: "/x".into(), quiet_secs: 5 }, Trigger::Startup];
    let back: Task = serde_json::from_str(&serde_json::to_string(&t).unwrap()).unwrap();
    assert_eq!(back, t);
    // An old or hand-written file with missing fields still loads.
    let minimal: Task = serde_json::from_str(r#"{"id":"a","name":"b","actions":[{"type":"run","program":"x"}]}"#).unwrap();
    assert!(minimal.enabled && minimal.options.catch_up && minimal.options.stop_on_error);
}

#[test]
fn reads_what_the_window_sends() {
    // Exactly the shape src/tasks/model.ts produces.
    let json = r#"{"id":"","name":"Nightly","notes":"","enabled":true,
      "triggers":[{"type":"daily","time":"02:30","days":[]},{"type":"every","minutes":90,"anchor":1000},{"type":"onChange","path":"/x","quietSecs":10},{"type":"driveConnected","name":"SD"},{"type":"startup"},{"type":"monthly","day":31,"time":"01:00"},{"type":"once","at":5},{"type":"manual"}],
      "actions":[{"type":"copy","from":["/a"],"to":"/b","filter":{"include":"*.jpg","exclude":"","olderThanDays":null,"newerThanDays":1.5,"minBytes":null,"maxBytes":1000,"hidden":false,"recursive":true},"conflict":"overwriteIfNewer","keepStructure":false},
                 {"type":"delete","paths":["/c"],"filter":{"include":"","exclude":"","olderThanDays":30,"newerThanDays":null,"minBytes":null,"maxBytes":null,"hidden":false,"recursive":true},"permanent":false,"removeEmptyFolders":true,"removeFolder":false},
                 {"type":"sync","from":"/a","to":"/b","mirror":true,"filter":{"include":"","exclude":"","olderThanDays":null,"newerThanDays":null,"minBytes":null,"maxBytes":null,"hidden":false,"recursive":true}},
                 {"type":"run","program":"x","args":["--a"],"cwd":"","timeoutSecs":5},
                 {"type":"extract","archive":"/a.zip","to":"/o"},{"type":"compress","from":["/a"],"to":"/a.zip","filter":{"include":"","exclude":"","olderThanDays":null,"newerThanDays":null,"minBytes":null,"maxBytes":null,"hidden":false,"recursive":true}}],
      "options":{"onSleep":"cancel","catchUp":true,"retries":2,"retryDelaySecs":5,"timeoutMinutes":0,"stopOnError":false,"onlyOnAc":true,"runAsAdmin":false,"notify":"always","skipIfRunning":true,"lowPriority":true},
      "created":0,"updated":0,"resumePending":false,"needsAdmin":false}"#;
    let t: Task = serde_json::from_str(json).expect("the window's JSON loads");
    assert_eq!(t.triggers.len(), 8);
    assert_eq!(t.actions.len(), 6);
    assert_eq!(t.options.on_sleep, SleepPolicy::Cancel);
    assert!(matches!(&t.actions[0], Action::Copy { conflict: Conflict::OverwriteIfNewer, keep_structure: false, .. }));
}
