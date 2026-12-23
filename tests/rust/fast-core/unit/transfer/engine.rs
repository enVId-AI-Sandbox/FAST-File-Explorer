use super::*;
use std::sync::Mutex as StdMutex;

fn spec(sources: Vec<PathBuf>, dest: &Path, op: Op, conflict: Conflict) -> TransferSpec {
    TransferSpec {
        sources, dest_dir: dest.to_path_buf(), op, conflict,
        preserve_times: true, large_threshold: 64 * 1024, max_parallel: 0, method: MethodPref::Native, skip_identical: true, active_files: 0, speed_test: false, early_start_ms: 0,
    }
}

fn run_job(s: TransferSpec) -> Progress {
    let last = Arc::new(StdMutex::new(None));
    let l2 = last.clone();
    let budget = Budget { io_threads: 4, ..Budget::minimal() };
    let h = start(1, s, budget, Vec::new(), None, move |p| *l2.lock().unwrap() = Some(p));
    h.wait();
    let p = last.lock().unwrap().clone().unwrap();
    p
}

#[test]
fn a_robocopy_failure_names_the_file_and_where_it_was_going() {
    let shared = test_shared();
    let top = method::Top { src: PathBuf::from("C:\\src\\survival lol"), dst: PathBuf::from("D:\\copy\\survival lol"), is_dir: true };
    let f = |code, path: &str| method::RobocopyFailure { code, path: path.into() };
    report_robocopy_failures(
        &shared,
        &top,
        vec![
            (f(32, "C:\\src\\Survival Lol\\region\\r.0.0.mca"), "in use".into()),
            (f(32, "C:\\src\\survival lol\\region\\r.0.0.mca"), "still in use".into()), // the retry of the same file
            (f(5, "D:\\copy\\survival lol\\data"), String::new()),
        ],
        9,
    );
    let errs = shared.errors.lock();
    assert_eq!(shared.error_count.load(Ordering::Relaxed), 2);
    assert_eq!(errs[0].path.replace('/', "\\"), "C:\\src\\survival lol\\region\\r.0.0.mca");
    assert_eq!(errs[0].dest.as_deref().unwrap().replace('/', "\\"), "D:\\copy\\survival lol\\region\\r.0.0.mca");
    assert_eq!(errs[0].message, "still in use");
    assert!(!errs[0].needs_elevation);
    assert_eq!(errs[1].path.replace('/', "\\"), "C:\\src\\survival lol\\data");
    assert!(errs[1].needs_elevation);
    assert!(errs[1].message.contains("error 5"));
}

#[test]
fn a_tool_file_is_followed_by_its_size_on_disk() {
    let d = tempfile::tempdir().unwrap();
    let top = method::Top { src: PathBuf::from("/src/photos"), dst: d.path().join("photos"), is_dir: true };
    std::fs::create_dir_all(top.dst.join("sub")).unwrap();
    // The folder is named as written in the command, so the sub-folder is kept.
    assert_eq!(flight_destination(&top, "/src/photos/sub/a.bin"), Some(top.dst.join("sub/a.bin")));
    // Another spelling of the folder: a file name alone still finds it directly inside.
    assert_eq!(flight_destination(&top, "/SRC/Photos/a.bin"), Some(top.dst.join("a.bin")));
    let single = method::Top { src: "/a/x.iso".into(), dst: "/b/x.iso".into(), is_dir: false };
    assert_eq!(flight_destination(&single, "x.iso"), Some(PathBuf::from("/b/x.iso")));

    let shared = test_shared();
    let target = top.dst.join("sub/a.bin");
    let mut flights = vec![Flight { dst: Some(target.clone()), size: 1000, credited: 0, born: Instant::now() }];
    Flight::settle(&mut flights, &shared, false);
    assert_eq!((shared.bytes_done.load(Ordering::Relaxed), flights.len()), (0, 1), "nothing written yet: nothing counted");
    std::fs::write(&target, vec![0u8; 400]).unwrap();
    Flight::settle(&mut flights, &shared, false);
    assert_eq!(shared.bytes_done.load(Ordering::Relaxed), 400, "counted as it is written, not all at the start");
    assert_eq!(shared.files_done.load(Ordering::Relaxed), 0);
    std::fs::write(&target, vec![0u8; 1000]).unwrap();
    Flight::settle(&mut flights, &shared, false);
    assert_eq!((shared.bytes_done.load(Ordering::Relaxed), shared.files_done.load(Ordering::Relaxed), flights.len()), (1000, 1, 0));
}

#[test]
fn a_tool_file_that_cannot_be_followed_is_counted_when_the_tool_ends() {
    let shared = test_shared();
    let mut flights = vec![Flight { dst: None, size: 500, credited: 0, born: Instant::now() }];
    Flight::settle(&mut flights, &shared, false);
    assert_eq!(flights.len(), 1);
    Flight::settle(&mut flights, &shared, true);
    assert_eq!((shared.bytes_done.load(Ordering::Relaxed), shared.files_done.load(Ordering::Relaxed), flights.len()), (500, 1, 0));
}

fn test_shared() -> Shared {
    Shared {
        control: AtomicU8::new(ST_RUN),
        files_done: AtomicU64::new(0),
        bytes_done: AtomicU64::new(0),
        skipped: AtomicU64::new(0),
        error_count: AtomicU64::new(0),
        active: AtomicUsize::new(0),
        clone_ok: AtomicBool::new(true),
        errors: Mutex::new(Vec::new()),
        current: Mutex::new(String::new()),
        model: Mutex::new(EtaModel::new(None)),
        ask_gate: Mutex::new(()),
        asker: Mutex::new(Asker::default()),
        priority: Arc::new(AtomicU8::new(throttle::NORMAL)),
        start_now: Arc::new(AtomicBool::new(false)),
        limiter: throttle::Limiter::new(0),
        max_secs: AtomicU64::new(0),
        stop_on_timeout: AtomicBool::new(true),
        timed_out: AtomicBool::new(false),
        run_started: Mutex::new(None),
        scanned: AtomicU64::new(0),
        scan_bytes: AtomicU64::new(0),
        scan_abort: AtomicBool::new(false),
        scan_done: AtomicBool::new(false),
        total_files: AtomicU64::new(0),
        total_bytes: AtomicU64::new(0),
        moved_dirs: Mutex::new(Vec::new()),
        lazy_dirs: AtomicBool::new(false),
        made_dirs: Mutex::new(Default::default()),
        gate_released: AtomicBool::new(false),
        slots: Mutex::new(Vec::new()),
        reading: Mutex::new((String::new(), Instant::now())),
        slow_source: false,
        removable_source: false,
        network_source: false,
        network_dest: false,
        removable_dest: false,
        stage_room: u64::MAX,
        skip_gen: AtomicU64::new(0),
        stalled_lists: AtomicU64::new(0),
        data_us: AtomicU64::new(0),
        meta_dirs_us: AtomicU64::new(0),
        meta_open_close_us: AtomicU64::new(0),
        meta_attrs_us: AtomicU64::new(0),
    }
}

#[test]
fn the_count_says_where_a_slow_drive_is_making_it_wait() {
    let s = test_shared();
    assert_eq!(s.counting_text(), "Reading the folders…");
    s.scanned.store(3, Ordering::Relaxed);
    s.reading_now(Path::new("/media/usb/DCIM"));
    assert_eq!(s.counting_text(), "Counting files… 3 so far (in \u{201c}DCIM\u{201d})");
    *s.reading.lock() = ("DCIM".into(), Instant::now() - Duration::from_secs(6));
    let text = s.counting_text();
    assert!(text.contains("slow to answer") && text.contains("DCIM"), "{text}");
    assert!(!text.contains('/') && !text.contains('\\'), "the card shows only what follows the last separator: {text}");
}

#[test]
fn workers_report_what_they_are_copying_only_when_asked() {
    let s = test_shared();
    let item = Item { src: PathBuf::from("/a/b.bin"), dst: PathBuf::from("/c/b.bin"), size: 5 };
    s.set_slot(0, Some(&item));
    assert!(s.slots.lock().is_empty(), "nothing is tracked unless the spec asked for it");
    *s.slots.lock() = vec![None; 2];
    s.set_slot(1, Some(&item));
    s.set_slot(5, Some(&item));
    assert_eq!(s.slots.lock().iter().flatten().cloned().collect::<Vec<_>>(), vec![ActiveFile { path: "/a/b.bin".into(), size: 5 }]);
    s.set_slot(1, None);
    assert!(s.slots.lock().iter().flatten().next().is_none());
}

#[test]
fn a_speed_limit_holds_a_copy_back_and_stays_exact() {
    let dir = tempfile::tempdir().unwrap();
    let data: Vec<u8> = (0..1_000_000usize).map(|i| (i * 7 % 253) as u8).collect();
    let (a, b) = (dir.path().join("a"), dir.path().join("b"));
    fs::write(&a, &data).unwrap();
    let shared = test_shared();
    shared.limiter.set_rate(1_000_000);
    let plan = strategy::choose(&JobProfile { file_count: 1, total_bytes: 1_000_000, large_bytes: 0, large_count: 0, same_volume: false, is_move: false, src: crate::drives::Media::Ssd, dst: crate::drives::Media::Ssd }, &Budget::minimal(), 64 * 1024 * 1024, 0);
    let spec = TransferSpec { sources: vec![], dest_dir: dir.path().to_path_buf(), op: Op::Copy, conflict: Conflict::Overwrite, preserve_times: false, large_threshold: 0, max_parallel: 0, method: MethodPref::Native, skip_identical: true, active_files: 0, speed_test: false, early_start_ms: 0 };
    shared.clone_ok.store(false, Ordering::Relaxed);
    let t = Instant::now();
    assert!(copy_one(&a, &b, 1_000_000, &plan, &spec, &shared).unwrap());
    assert!(t.elapsed() >= Duration::from_millis(700), "1 MB at 1 MB/s took {:?}", t.elapsed());
    assert_eq!(fs::read(&b).unwrap(), data);
    assert_eq!(shared.bytes_done.load(Ordering::Relaxed), 1_000_000);
}

#[test]
fn a_file_from_a_card_to_a_network_drive_goes_by_way_of_this_computer_and_is_counted_once() {
    let dir = tempfile::tempdir().unwrap();
    let data: Vec<u8> = (0..3_000_000usize).map(|i| (i * 13 % 251) as u8).collect();
    let (a, b) = (dir.path().join("a"), dir.path().join("b"));
    fs::write(&a, &data).unwrap();
    let mut shared = test_shared();
    shared.removable_source = true;
    shared.network_dest = true;
    shared.clone_ok.store(false, Ordering::Relaxed);
    let plan = strategy::choose(&JobProfile { file_count: 1, total_bytes: 3_000_000, large_bytes: 0, large_count: 0, same_volume: false, is_move: false, src: crate::drives::Media::Removable, dst: crate::drives::Media::Network }, &Budget::minimal(), 64 * 1024 * 1024, 0);
    let spec = TransferSpec { sources: vec![], dest_dir: dir.path().to_path_buf(), op: Op::Copy, conflict: Conflict::Overwrite, preserve_times: false, large_threshold: 1_000_000, max_parallel: 0, method: MethodPref::Native, skip_identical: true, active_files: 0, speed_test: false, early_start_ms: 0 };
    assert!(copy_one(&a, &b, 3_000_000, &plan, &spec, &shared).unwrap());
    assert_eq!(fs::read(&b).unwrap(), data);
    assert_eq!(shared.bytes_done.load(Ordering::Relaxed), 3_000_000, "the temporary step is not counted");
    // Nothing is left behind in the temporary folder.
    let left = fs::read_dir(std::env::temp_dir().join(format!("fast-stage-{}", std::process::id()))).map(|r| r.count()).unwrap_or(0);
    assert_eq!(left, 0);
}

#[test]
fn files_per_second_is_the_pace_over_a_few_seconds_not_a_blip_when_one_big_file_ends() {
    let mut r = FileRate::new();
    // A file every 25 seconds: the rate is about 0.04, never 0 for long and never a spike.
    let mut seen = Vec::new();
    for i in 0..=200u64 {
        let at = i as f64 * 0.5;
        let files = (at / 25.0) as u64;
        seen.push(r.observe(at, files));
    }
    let late = &seen[60..];
    assert!(late.iter().all(|&v| v <= 0.2), "no spikes: {late:?}");
    assert!(late.iter().any(|&v| v > 0.0));
    // Many small files: the plain rate.
    let mut r = FileRate::new();
    let mut v = 0.0;
    for i in 0..=40u64 {
        v = r.observe(i as f64 * 0.5, i * 50);
    }
    assert!((v - 100.0).abs() < 1.0, "{v}");
}

#[test]
fn a_big_file_to_a_network_drive_is_pushed_out_as_it_goes_and_arrives_whole() {
    let dir = tempfile::tempdir().unwrap();
    let data: Vec<u8> = (0..70_000_000usize).map(|i| (i * 7 % 251) as u8).collect();
    let (a, b) = (dir.path().join("a"), dir.path().join("b"));
    fs::write(&a, &data).unwrap();
    let mut shared = test_shared();
    shared.network_dest = true;
    shared.clone_ok.store(false, Ordering::Relaxed);
    assert_eq!(shared.flush_every(), 32 * 1024 * 1024);
    let plan = strategy::choose(&JobProfile { file_count: 1, total_bytes: 70_000_000, large_bytes: 70_000_000, large_count: 1, same_volume: false, is_move: false, src: crate::drives::Media::Ssd, dst: crate::drives::Media::Network }, &Budget::minimal(), 64 * 1024 * 1024, 0);
    let spec = TransferSpec { sources: vec![], dest_dir: dir.path().to_path_buf(), op: Op::Copy, conflict: Conflict::Overwrite, preserve_times: false, large_threshold: 1_000_000, max_parallel: 0, method: MethodPref::Native, skip_identical: true, active_files: 0, speed_test: false, early_start_ms: 0 };
    assert!(copy_one(&a, &b, 70_000_000, &plan, &spec, &shared).unwrap());
    assert!(fs::read(&b).unwrap() == data);
    assert_eq!(shared.bytes_done.load(Ordering::Relaxed), 70_000_000);
}

#[test]
fn the_time_limit_stops_or_pauses() {
    let s = test_shared();
    *s.run_started.lock() = Some(Instant::now() - Duration::from_secs(10));
    s.max_secs.store(5, Ordering::Relaxed);
    assert!(!s.checkpoint(), "stopped");
    assert!(s.timed_out.load(Ordering::Relaxed));
    let p = test_shared();
    *p.run_started.lock() = Some(Instant::now() - Duration::from_secs(10));
    p.max_secs.store(5, Ordering::Relaxed);
    p.stop_on_timeout.store(false, Ordering::Relaxed);
    p.check_deadline();
    assert_eq!(p.control.load(Ordering::Relaxed), ST_PAUSE, "paused, ready to resume");
    assert!(p.timed_out.load(Ordering::Relaxed) && p.max_secs.load(Ordering::Relaxed) == 5);
}

#[test]
fn overlapped_copy_is_exact_for_odd_sizes() {
    let dir = tempfile::tempdir().unwrap();
    for len in [0usize, 1, 4095, 4096, 4097, 3 * 65536, 3 * 65536 + 17, 1_000_003] {
        let data: Vec<u8> = (0..len).map(|i| (i * 31 % 251) as u8).collect();
        let (a, b) = (dir.path().join("a"), dir.path().join("b"));
        fs::write(&a, &data).unwrap();
        let shared = test_shared();
        let mut input = fs::File::open(&a).unwrap();
        let mut output = fs::File::create(&b).unwrap();
        let mut t = Instant::now();
        assert!(pipelined_copy(&mut input, &mut output, 65536, &shared, &mut t).unwrap());
        drop(output);
        assert_eq!(fs::read(&b).unwrap(), data, "length {len}");
        assert_eq!(shared.bytes_done.load(Ordering::Relaxed), len as u64);
    }
}

#[test]
fn overlapped_copy_stops_when_cancelled() {
    let dir = tempfile::tempdir().unwrap();
    let a = dir.path().join("a");
    fs::write(&a, vec![1u8; 2_000_000]).unwrap();
    let shared = test_shared();
    shared.control.store(ST_CANCEL, Ordering::Relaxed);
    let mut input = fs::File::open(&a).unwrap();
    let mut output = fs::File::create(dir.path().join("b")).unwrap();
    let mut t = Instant::now();
    // Returns instead of hanging on its reader thread.
    assert!(!pipelined_copy(&mut input, &mut output, 65536, &shared, &mut t).unwrap());
}

#[test]
fn scan_finds_everything_in_walk_order() {
    let src = tempfile::tempdir().unwrap();
    make_tree(src.path());
    let shared = test_shared();
    let (tx, rx) = chan::unbounded();
    let moved = parking_lot::Mutex::new(Vec::new());
    scan(src.path(), Path::new("/dst"), &shared, &tx, &moved);
    drop(tx);
    let (mut items, mut dirs): (Vec<Item>, Vec<PathBuf>) = (Vec::new(), Vec::new());
    for f in rx.iter() {
        match f {
            Found::Items(v) => items.extend(v),
            Found::Dirs(v) => dirs.extend(v),
            _ => {}
        }
    }
    let moved = moved.into_inner();
    assert_eq!(items.len(), 40 + 1 + 1);
    assert_eq!(dirs.len(), 4); // root, a, a/b, empty
    assert_eq!(dirs[0], Path::new("/dst"));
    assert_eq!(moved[0], src.path());
    assert!(items.iter().all(|i| i.dst.starts_with("/dst")));
}

#[test]
fn copying_the_same_files_again_keeps_and_skips_them() {
    let src = tempfile::tempdir().unwrap();
    let dst = tempfile::tempdir().unwrap();
    make_tree(src.path());
    let first = run_job(spec(vec![src.path().to_path_buf()], dst.path(), Op::Copy, Conflict::KeepBoth));
    assert_eq!(first.error_count, 0);
    // Same again with "keep both": nothing new is made, nothing is asked, nothing fails.
    let second = run_job(spec(vec![src.path().to_path_buf()], dst.path(), Op::Copy, Conflict::KeepBoth));
    assert_eq!((second.error_count, second.phase), (0, Phase::Done));
    assert_eq!(second.skipped, 42, "every file was already there");
    let names: Vec<_> = fs::read_dir(dst.path().join(src.path().file_name().unwrap())).unwrap().map(|e| e.unwrap().file_name().to_string_lossy().into_owned()).collect();
    assert!(!names.iter().any(|n| n.contains("(2)")), "{names:?}");
    // A file that changed is not the same file.
    fs::write(src.path().join("top.txt"), b"changed!").unwrap();
    let third = run_job(spec(vec![src.path().to_path_buf()], dst.path(), Op::Copy, Conflict::Overwrite));
    assert_eq!(third.skipped, 41);
}

fn make_tree(root: &Path) {
    fs::create_dir_all(root.join("a/b")).unwrap();
    fs::create_dir_all(root.join("empty")).unwrap();
    for i in 0..40 {
        fs::write(root.join(format!("a/small{i}.txt")), format!("file {i}")).unwrap();
    }
    fs::write(root.join("a/b/big.bin"), vec![7u8; 300 * 1024]).unwrap();
    fs::write(root.join("top.txt"), b"top").unwrap();
}

#[test]
fn progress_only_moves_forward_and_reports_plan_and_prediction() {
    use crate::history::Prediction;
    let src = tempfile::tempdir().unwrap();
    let dst = tempfile::tempdir().unwrap();
    make_tree(src.path());
    let seen: Arc<StdMutex<Vec<Progress>>> = Arc::new(StdMutex::new(Vec::new()));
    let sink = seen.clone();
    let asked = Arc::new(StdMutex::new(None));
    let asked2 = asked.clone();
    let predict: Predictor = Box::new(move |q| {
        *asked2.lock().unwrap() = Some((q.files, q.bytes));
        Some(Prediction {
            params: EtaParams { per_file_secs: 0.001, per_mb_secs: 0.01 },
            typical_secs: 4.0,
            samples: 3,
            same_route: true,
            shape_match: 1.0,
        })
    });
    let budget = Budget { io_threads: 4, ..Budget::minimal() };
    let s = spec(vec![src.path().join("a"), src.path().join("top.txt")], dst.path(), Op::Copy, Conflict::KeepBoth);
    start(1, s, budget, Vec::new(), Some(predict), move |p| sink.lock().unwrap().push(p)).wait();

    let seen = seen.lock().unwrap();
    let fractions: Vec<f64> = seen.iter().map(|p| p.fraction).collect();
    assert!(fractions.windows(2).all(|w| w[1] >= w[0]), "fraction went backwards: {fractions:?}");
    let last = seen.last().unwrap();
    assert_eq!(last.phase, Phase::Done);
    assert_eq!(last.fraction, 1.0);
    assert!(seen.iter().filter(|p| p.phase != Phase::Done).all(|p| p.fraction < 1.0));

    // 40 small files + big.bin + top.txt, asked about once, after scanning.
    assert_eq!(*asked.lock().unwrap(), Some((42, 300 * 1024 + 3 + (0..40).map(|i| format!("file {i}").len() as u64).sum::<u64>())));
    // A job this small can finish before the first "running" update, so the
    // final report carries the plan, route and prediction too.
    assert_eq!(last.prediction.unwrap().samples, 3);
    assert!(last.plan.is_some() && last.route.is_some());
    assert!(last.avg_files_per_sec > 0.0 && last.peak_files_per_sec >= last.avg_files_per_sec);
}

#[test]
fn nothing_is_predicted_for_an_instant_rename() {
    let src = tempfile::tempdir().unwrap();
    make_tree(src.path());
    let dst = src.path().join("moved-here");
    fs::create_dir(&dst).unwrap();
    let called = Arc::new(StdMutex::new(false));
    let c2 = called.clone();
    let predict: Predictor = Box::new(move |_| {
        *c2.lock().unwrap() = true;
        None
    });
    let last = Arc::new(StdMutex::new(None));
    let l2 = last.clone();
    let budget = Budget { io_threads: 4, ..Budget::minimal() };
    let s = spec(vec![src.path().join("a")], &dst, Op::Move, Conflict::KeepBoth);
    start(1, s, budget, Vec::new(), Some(predict), move |p| *l2.lock().unwrap() = Some(p)).wait();
    let p = last.lock().unwrap().clone().unwrap();
    assert_eq!(p.phase, Phase::Done);
    assert_eq!(p.fraction, 1.0);
    assert!(!*called.lock().unwrap());
    assert!(p.prediction.is_none());
}

#[test]
fn copies_a_tree_with_mixed_sizes() {
    let d = tempfile::tempdir().unwrap();
    let src = d.path().join("src");
    let dest = d.path().join("dest");
    make_tree(&src);
    fs::create_dir(&dest).unwrap();
    let old = filetime::FileTime::from_unix_time(1_000_000_000, 0);
    filetime::set_file_mtime(src.join("top.txt"), old).unwrap();

    let p = run_job(spec(vec![src.clone()], &dest, Op::Copy, Conflict::Overwrite));
    assert_eq!(p.phase, Phase::Done);
    assert_eq!(p.files_total, 42);
    assert_eq!(p.files_done, 42);
    assert_eq!(p.error_count, 0);
    assert_eq!(p.bytes_done, p.bytes_total);
    assert_eq!(p.strategy, Some(Strategy::LargeSequential)); // one big file holds >90% of the bytes
    assert!(p.learned.is_some());
    assert_eq!(fs::read(dest.join("src/a/b/big.bin")).unwrap(), vec![7u8; 300 * 1024]);
    assert_eq!(fs::read_to_string(dest.join("src/a/small7.txt")).unwrap(), "file 7");
    assert!(dest.join("src/empty").is_dir());
    let m = fs::metadata(dest.join("src/top.txt")).unwrap();
    assert_eq!(filetime::FileTime::from_last_modification_time(&m), old);
    assert!(src.join("top.txt").exists());
}

#[test]
fn move_within_a_volume_is_a_rename() {
    let d = tempfile::tempdir().unwrap();
    let src = d.path().join("src");
    let dest = d.path().join("dest");
    make_tree(&src);
    fs::create_dir(&dest).unwrap();
    let p = run_job(spec(vec![src.clone()], &dest, Op::Move, Conflict::Overwrite));
    assert_eq!(p.phase, Phase::Done);
    assert_eq!(p.strategy, Some(Strategy::Rename));
    assert!(!src.exists());
    assert!(dest.join("src/a/b/big.bin").exists());
    // Its numbers are real, so the graph and history have something to show.
    assert_eq!(p.files_done, 1);
    assert!(p.avg_files_per_sec > 0.0 && p.peak_files_per_sec >= p.avg_files_per_sec);
}

#[test]
fn move_into_existing_folder_merges_and_cleans_up() {
    let d = tempfile::tempdir().unwrap();
    let src = d.path().join("src");
    let dest = d.path().join("dest");
    make_tree(&src);
    fs::create_dir_all(dest.join("src/a")).unwrap();
    fs::write(dest.join("src/a/keep.txt"), b"keep").unwrap();
    let p = run_job(spec(vec![src.clone()], &dest, Op::Move, Conflict::Overwrite));
    assert_eq!(p.phase, Phase::Done);
    assert_eq!(p.error_count, 0);
    assert!(!src.exists(), "source tree should be removed after a merged move");
    assert!(dest.join("src/a/keep.txt").exists());
    assert!(dest.join("src/a/small0.txt").exists());
}

/// Run an "ask" job and answer each question with `decide(file name, question number)`.
fn run_asking(s: TransferSpec, decide: impl Fn(&str, u64) -> (Resolution, bool)) -> (Progress, Vec<String>) {
    let last = Arc::new(StdMutex::new(None::<Progress>));
    let l2 = last.clone();
    let budget = Budget { io_threads: 4, ..Budget::minimal() };
    let h = start(1, s, budget, Vec::new(), None, move |p| *l2.lock().unwrap() = Some(p));
    let mut asked = Vec::new();
    let t0 = Instant::now();
    while !h.is_finished() && t0.elapsed() < Duration::from_secs(20) {
        let c = last.lock().unwrap().as_ref().and_then(|p| p.conflict.clone());
        match c {
            Some(c) if !asked.contains(&c.name) => {
                asked.push(c.name.clone());
                let (r, all) = decide(&c.name, c.number);
                h.resolve(r, all);
            }
            _ => std::thread::sleep(Duration::from_millis(5)),
        }
    }
    h.wait();
    let p = last.lock().unwrap().clone().unwrap();
    (p, asked)
}

fn conflict_tree(src: &Path, dst: &Path) {
    for n in ["a.txt", "b.txt", "c.txt"] {
        fs::create_dir_all(src.join("dir")).unwrap();
        fs::create_dir_all(dst.join("dir")).unwrap();
        fs::write(src.join("dir").join(n), "new").unwrap();
        fs::write(dst.join("dir").join(n), "old").unwrap();
    }
    fs::write(src.join("dir/d.txt"), "fresh").unwrap();
}

#[test]
fn ask_decides_file_by_file() {
    let (src, dst) = (tempfile::tempdir().unwrap(), tempfile::tempdir().unwrap());
    conflict_tree(src.path(), dst.path());
    let (p, asked) = run_asking(spec(vec![src.path().join("dir")], dst.path(), Op::Copy, Conflict::Ask), |name, _| {
        (if name == "b.txt" { Resolution::Skip } else { Resolution::Replace }, false)
    });
    assert_eq!(asked.len(), 3, "one question per clashing file, none for d.txt");
    let read = |n: &str| fs::read_to_string(dst.path().join("dir").join(n)).unwrap();
    assert_eq!((read("a.txt").as_str(), read("b.txt").as_str(), read("c.txt").as_str(), read("d.txt").as_str()), ("new", "old", "new", "fresh"));
    assert_eq!(p.skipped, 1);
    assert!(p.conflict.is_none());
}

#[test]
fn ask_with_apply_to_all_asks_once() {
    for (choice, expect) in [(Resolution::Skip, "old"), (Resolution::Replace, "new")] {
        let (src, dst) = (tempfile::tempdir().unwrap(), tempfile::tempdir().unwrap());
        conflict_tree(src.path(), dst.path());
        let (p, asked) = run_asking(spec(vec![src.path().join("dir")], dst.path(), Op::Copy, Conflict::Ask), move |_, _| (choice, true));
        assert_eq!(asked.len(), 1);
        for n in ["a.txt", "b.txt", "c.txt"] {
            assert_eq!(fs::read_to_string(dst.path().join("dir").join(n)).unwrap(), expect);
        }
        assert_eq!(fs::read_to_string(dst.path().join("dir/d.txt")).unwrap(), "fresh");
        assert_eq!(p.skipped, if choice == Resolution::Skip { 3 } else { 0 });
    }
}

#[test]
fn ask_on_a_top_level_file_and_keep_both() {
    let (src, dst) = (tempfile::tempdir().unwrap(), tempfile::tempdir().unwrap());
    fs::write(src.path().join("x.txt"), "new").unwrap();
    fs::write(dst.path().join("x.txt"), "old").unwrap();
    let (_, asked) = run_asking(spec(vec![src.path().join("x.txt")], dst.path(), Op::Copy, Conflict::Ask), |_, _| (Resolution::KeepBoth, false));
    assert_eq!(asked, ["x.txt"]);
    assert_eq!(fs::read_to_string(dst.path().join("x.txt")).unwrap(), "old");
    let mut names: Vec<String> = fs::read_dir(dst.path()).unwrap().map(|e| e.unwrap().file_name().to_string_lossy().into_owned()).collect();
    names.sort();
    assert_eq!(names.len(), 2, "the copy arrived under another name: {names:?}");
}

#[test]
fn cancelling_while_a_question_is_open_ends_the_job() {
    let (src, dst) = (tempfile::tempdir().unwrap(), tempfile::tempdir().unwrap());
    fs::write(src.path().join("x.txt"), "new").unwrap();
    fs::write(dst.path().join("x.txt"), "old").unwrap();
    let last = Arc::new(StdMutex::new(None::<Progress>));
    let l2 = last.clone();
    let h = start(1, spec(vec![src.path().join("x.txt")], dst.path(), Op::Copy, Conflict::Ask), Budget { io_threads: 2, ..Budget::minimal() }, Vec::new(), None, move |p| *l2.lock().unwrap() = Some(p));
    let t0 = Instant::now();
    while last.lock().unwrap().as_ref().is_none_or(|p| p.conflict.is_none()) && t0.elapsed() < Duration::from_secs(10) {
        std::thread::sleep(Duration::from_millis(5));
    }
    h.cancel();
    h.wait();
    assert_eq!(fs::read_to_string(dst.path().join("x.txt")).unwrap(), "old");
}

#[test]
fn conflict_policies() {
    let d = tempfile::tempdir().unwrap();
    let dest = d.path().join("dest");
    fs::create_dir(&dest).unwrap();
    let f = d.path().join("doc.txt");
    fs::write(&f, b"new").unwrap();
    fs::write(dest.join("doc.txt"), b"old").unwrap();

    let p = run_job(spec(vec![f.clone()], &dest, Op::Copy, Conflict::Skip));
    assert_eq!(p.skipped, 1);
    assert_eq!(fs::read(dest.join("doc.txt")).unwrap(), b"old");

    run_job(spec(vec![f.clone()], &dest, Op::Copy, Conflict::KeepBoth));
    assert_eq!(fs::read(dest.join("doc.txt")).unwrap(), b"old");
    assert_eq!(fs::read(dest.join("doc (2).txt")).unwrap(), b"new");

    run_job(spec(vec![f.clone()], &dest, Op::Copy, Conflict::Overwrite));
    assert_eq!(fs::read(dest.join("doc.txt")).unwrap(), b"new");

    // Copying into the folder the file already lives in duplicates it.
    run_job(spec(vec![f.clone()], d.path(), Op::Copy, Conflict::Overwrite));
    assert!(d.path().join("doc (2).txt").exists());
}

#[test]
fn rejects_copying_a_folder_into_itself_and_reports_missing_sources() {
    let d = tempfile::tempdir().unwrap();
    let src = d.path().join("src");
    fs::create_dir_all(src.join("inner")).unwrap();
    let p = run_job(spec(vec![src.clone()], &src.join("inner"), Op::Copy, Conflict::Overwrite));
    assert_eq!(p.error_count, 1);
    assert_eq!(p.phase, Phase::Failed);

    let p = run_job(spec(vec![d.path().join("missing")], d.path(), Op::Copy, Conflict::Overwrite));
    assert_eq!(p.error_count, 1);
}

/// A tree whose folders are slow to read (the name makes the test walk wait), with files at several depths.
fn slow_tree(root: &Path, folders: usize) -> (PathBuf, usize) {
    let src = root.join("slowscan");
    let mut n = 0;
    for i in 0..folders {
        let d = src.join(format!("f{i}"));
        fs::create_dir_all(d.join("deep")).unwrap();
        for j in 0..3 {
            fs::write(d.join(format!("a{j}.txt")), format!("{i}-{j}")).unwrap();
            fs::write(d.join("deep").join(format!("b{j}.txt")), format!("{i}-{j}-deep")).unwrap();
            n += 2;
        }
    }
    fs::create_dir_all(src.join("empty")).unwrap();
    (src, n)
}

#[test]
fn copying_begins_before_the_count_is_over_and_ends_exactly() {
    let d = tempfile::tempdir().unwrap();
    let (src, n) = slow_tree(d.path(), 12);
    let dest = d.path().join("dest");
    fs::create_dir(&dest).unwrap();
    let mut s = spec(vec![src.clone()], &dest, Op::Copy, Conflict::Overwrite);
    s.early_start_ms = 60;
    let seen = Arc::new(StdMutex::new(Vec::<Progress>::new()));
    let s2 = seen.clone();
    let budget = Budget { io_threads: 4, progress_ms: 50, ..Budget::minimal() };
    let h = start(7, s, budget, Vec::new(), None, move |p| s2.lock().unwrap().push(p));
    h.wait();
    let seen = seen.lock().unwrap();
    let last = seen.last().unwrap();
    assert_eq!(last.phase, Phase::Done, "{last:?}");
    assert_eq!((last.files_done, last.files_total), (n as u64, n as u64), "{last:?}");
    assert!(!last.counting);
    assert!(seen.iter().any(|p| p.counting && p.files_done > 0), "files were copied while the count was still going");
    assert!(seen.iter().filter(|p| p.counting).all(|p| p.eta_secs.is_none()), "no estimate while counting");
    // Every file, every folder (also the empty one), with its content.
    assert!(dest.join("slowscan/empty").is_dir());
    for i in 0..12 {
        assert_eq!(fs::read(dest.join(format!("slowscan/f{i}/deep/b2.txt"))).unwrap(), format!("{i}-2-deep").into_bytes());
    }
}

#[test]
fn a_small_job_never_goes_early() {
    let d = tempfile::tempdir().unwrap();
    let src = d.path().join("src");
    fs::create_dir_all(&src).unwrap();
    for i in 0..5 {
        fs::write(src.join(format!("{i}.txt")), b"x").unwrap();
    }
    let dest = d.path().join("dest");
    fs::create_dir(&dest).unwrap();
    let mut s = spec(vec![src], &dest, Op::Copy, Conflict::Overwrite);
    s.early_start_ms = 500;
    let seen = Arc::new(StdMutex::new(Vec::<Progress>::new()));
    let s2 = seen.clone();
    let h = start(8, s, Budget { io_threads: 4, ..Budget::minimal() }, Vec::new(), None, move |p| s2.lock().unwrap().push(p));
    h.wait();
    let seen = seen.lock().unwrap();
    assert!(seen.iter().all(|p| !p.counting));
    assert_eq!(seen.last().unwrap().files_done, 5);
}

#[test]
fn cancelling_during_the_count_stops_at_once() {
    let d = tempfile::tempdir().unwrap();
    let (src, n) = slow_tree(d.path(), 40);
    let dest = d.path().join("dest");
    fs::create_dir(&dest).unwrap();
    let mut s = spec(vec![src], &dest, Op::Copy, Conflict::Overwrite);
    s.early_start_ms = 40;
    let last = Arc::new(StdMutex::new(None::<Progress>));
    let l2 = last.clone();
    let h = start(9, s, Budget { io_threads: 4, ..Budget::minimal() }, Vec::new(), None, move |p| *l2.lock().unwrap() = Some(p));
    std::thread::sleep(Duration::from_millis(500));
    let t = Instant::now();
    h.cancel();
    h.wait();
    assert!(t.elapsed() < Duration::from_secs(2), "took {:?}", t.elapsed());
    let p = last.lock().unwrap().clone().unwrap();
    assert_eq!(p.phase, Phase::Cancelled);
    assert!(p.files_done < n as u64);
}

#[test]
fn a_move_that_began_early_removes_its_source_folders_when_done() {
    let d = tempfile::tempdir().unwrap();
    let (src, n) = slow_tree(d.path(), 8);
    let dest_root = d.path().join("elsewhere");
    fs::create_dir(&dest_root).unwrap();
    // A rename would finish the move instantly: ask for a copy-based one by making the destination exist.
    let dest = dest_root.clone();
    fs::create_dir_all(dest.join("slowscan")).unwrap();
    let mut s = spec(vec![src.clone()], &dest, Op::Move, Conflict::Overwrite);
    s.early_start_ms = 60;
    let p = run_job(s);
    assert_eq!(p.phase, Phase::Done, "{p:?}");
    assert_eq!(p.files_done, n as u64);
    assert!(!src.exists(), "the emptied source folders are gone");
    assert!(dest.join("slowscan/f3/a1.txt").exists());
}

#[test]
fn cancel_leaves_no_partial_file() {
    let d = tempfile::tempdir().unwrap();
    let dest = d.path().join("dest");
    fs::create_dir(&dest).unwrap();
    let big = d.path().join("big.bin");
    fs::write(&big, vec![1u8; 8 * 1024 * 1024]).unwrap();
    let mut s = spec(vec![big], &dest, Op::Copy, Conflict::Overwrite);
    s.large_threshold = 1024;
    let budget = Budget { io_threads: 1, ..Budget::minimal() };
    let h = start(2, s, budget, Vec::new(), None, |_| {});
    h.pause();
    h.cancel();
    h.wait();
    let leftover = dest.join("big.bin");
    assert!(!leftover.exists() || fs::metadata(&leftover).unwrap().len() == 8 * 1024 * 1024);
}

#[test]
fn unique_names_count_up() {
    let d = tempfile::tempdir().unwrap();
    let f = d.path().join("a.tar.gz");
    assert_eq!(unique_name(&f), f);
    fs::write(&f, b"").unwrap();
    assert_eq!(unique_name(&f), d.path().join("a.tar (2).gz"));
    fs::write(d.path().join("a.tar (2).gz"), b"").unwrap();
    assert_eq!(unique_name(&f), d.path().join("a.tar (3).gz"));
}

#[cfg(unix)]
#[test]
fn rsync_copies_a_tree_and_reports_progress() {
    if !method::installed().contains(&Method::Rsync) {
        return; // rsync is not installed here
    }
    let (src, dst) = (tempfile::tempdir().unwrap(), tempfile::tempdir().unwrap());
    make_tree(src.path());
    let mut sp = spec(vec![src.path().join("a")], dst.path(), Op::Copy, Conflict::Overwrite);
    sp.method = MethodPref::Rsync;
    let p = run_job(sp);
    assert_eq!(p.method, Some(Method::Rsync));
    assert_eq!(p.phase, Phase::Done, "{:?}", p.errors);
    assert!(dst.path().join("a/small7.txt").exists());
    assert_eq!(fs::read(dst.path().join("a/b/big.bin")).unwrap().len(), 300 * 1024);
    assert_eq!(p.files_done, p.files_total, "{p:?}");
    assert!(p.bytes_done >= p.bytes_total);
    // Skip leaves an existing file untouched.
    fs::write(dst.path().join("a/small7.txt"), "mine").unwrap();
    let mut sp = spec(vec![src.path().join("a")], dst.path(), Op::Copy, Conflict::Skip);
    sp.method = MethodPref::Rsync;
    run_job(sp);
    assert_eq!(fs::read_to_string(dst.path().join("a/small7.txt")).unwrap(), "mine");
}

#[test]
fn moves_and_keep_both_stay_with_the_engine() {
    let (src, dst) = (tempfile::tempdir().unwrap(), tempfile::tempdir().unwrap());
    make_tree(src.path());
    let mut sp = spec(vec![src.path().join("a")], dst.path(), Op::Copy, Conflict::KeepBoth);
    sp.method = MethodPref::Rsync;
    assert_eq!(run_job(sp).method, Some(Method::Native));
}

#[test]
fn speed_test_before_a_big_copy_leaves_nothing_behind() {
    let (src, dst) = (tempfile::tempdir().unwrap(), tempfile::tempdir().unwrap());
    fs::write(src.path().join("big.bin"), vec![3u8; 50 << 20]).unwrap();
    let mut s = spec(vec![src.path().join("big.bin")], dst.path(), Op::Copy, Conflict::Overwrite);
    s.speed_test = true;
    let p = run_job(s);
    assert_eq!(p.phase, Phase::Done);
    let names: Vec<_> = fs::read_dir(dst.path()).unwrap().map(|e| e.unwrap().file_name().to_string_lossy().into_owned()).collect();
    assert_eq!(names, ["big.bin"]);
}

#[test]
fn concurrent_overlapping_transfers_finish_without_interference() {
    let mut jobs = Vec::new();
    let mut dirs = Vec::new();
    for j in 0..3 {
        let src = tempfile::tempdir().unwrap();
        let dst = tempfile::tempdir().unwrap();
        for f in 0..10 {
            fs::write(src.path().join(format!("f_{j}_{f}.txt")), format!("payload-{j}-{f}")).unwrap();
        }
        let files: Vec<PathBuf> = (0..10).map(|f| src.path().join(format!("f_{j}_{f}.txt"))).collect();
        let prog = Arc::new(StdMutex::new(None::<Progress>));
        let p2 = prog.clone();
        let sp = spec(files, dst.path(), if j == 2 { Op::Move } else { Op::Copy }, Conflict::Overwrite);
        let h = start(100 + j as u64, sp, Budget { io_threads: 2, ..Budget::minimal() }, Vec::new(), None, move |p| {
            *p2.lock().unwrap() = Some(p);
        });
        jobs.push((j, h, prog));
        dirs.push((src, dst));
    }

    for (j, h, prog) in jobs {
        h.wait();
        let final_p = prog.lock().unwrap().clone().unwrap();
        assert_eq!(final_p.phase, Phase::Done, "job {j} failed: {:?}", final_p.errors);
        assert_eq!(final_p.files_done, 10);
    }
    for (j, (src, dst)) in dirs.iter().enumerate() {
        for f in 0..10 {
            assert_eq!(
                fs::read_to_string(dst.path().join(format!("f_{j}_{f}.txt"))).unwrap(),
                format!("payload-{j}-{f}")
            );
        }
        if j == 2 {
            assert!(!src.path().join("f_2_0.txt").exists());
        }
    }
}

#[test]
fn pause_and_resume_large_file_preserves_exact_bytes() {
    let (src, dst) = (tempfile::tempdir().unwrap(), tempfile::tempdir().unwrap());
    let data: Vec<u8> = (0..(4 * 1024 * 1024)).map(|i| ((i * 31) & 0xFF) as u8).collect();
    let file = src.path().join("chunked.bin");
    fs::write(&file, &data).unwrap();
    let mut sp = spec(vec![file], dst.path(), Op::Copy, Conflict::Overwrite);
    sp.large_threshold = 4096;
    let prog = Arc::new(StdMutex::new(None::<Progress>));
    let p2 = prog.clone();
    let h = start(200, sp, Budget { io_threads: 2, ..Budget::minimal() }, Vec::new(), None, move |p| {
        *p2.lock().unwrap() = Some(p);
    });
    h.pause();
    std::thread::sleep(Duration::from_millis(60));
    h.resume();
    h.wait();
    let last = prog.lock().unwrap().clone().unwrap();
    assert_eq!(last.phase, Phase::Done, "{:?}", last.errors);
    assert_eq!(fs::read(dst.path().join("chunked.bin")).unwrap(), data);
}

#[test]
fn conflict_keep_both_skip_and_overwrite_behave_cleanly() {
    let (src, dst) = (tempfile::tempdir().unwrap(), tempfile::tempdir().unwrap());
    let src_file = src.path().join("doc.txt");
    let dst_file = dst.path().join("doc.txt");
    fs::write(&src_file, "new-content").unwrap();
    fs::write(&dst_file, "old-content").unwrap();

    let p_skip = run_job(spec(vec![src_file.clone()], dst.path(), Op::Copy, Conflict::Skip));
    assert_eq!(p_skip.phase, Phase::Done);
    assert_eq!(fs::read_to_string(&dst_file).unwrap(), "old-content");

    let p_keep = run_job(spec(vec![src_file.clone()], dst.path(), Op::Copy, Conflict::KeepBoth));
    assert_eq!(p_keep.phase, Phase::Done);
    assert_eq!(fs::read_to_string(dst.path().join("doc (2).txt")).unwrap(), "new-content");

    let p_over = run_job(spec(vec![src_file], dst.path(), Op::Copy, Conflict::Overwrite));
    assert_eq!(p_over.phase, Phase::Done);
    assert_eq!(fs::read_to_string(&dst_file).unwrap(), "new-content");
}

#[test]
fn measured_time_split_distinguishes_many_small_files_from_large_payload() {
    let (small_src, small_dst) = (tempfile::tempdir().unwrap(), tempfile::tempdir().unwrap());
    let nested = small_src.path().join("batch/sub");
    fs::create_dir_all(&nested).unwrap();
    let mut srcs = Vec::new();
    for i in 0..80 {
        let p = nested.join(format!("tiny-{i}.txt"));
        fs::write(&p, format!("hi-{i}")).unwrap();
        srcs.push(p);
    }
    let p_small = run_job(spec(vec![small_src.path().join("batch")], small_dst.path(), Op::Copy, Conflict::Overwrite));
    assert_eq!(p_small.phase, Phase::Done);
    assert!(p_small.time_split_measured);
    assert!(p_small.meta_secs > p_small.data_secs, "80 tiny files should be metadata-bound: meta={} data={}", p_small.meta_secs, p_small.data_secs);
    assert!(p_small.overhead_share > 0.65);

    let (big_src, big_dst) = (tempfile::tempdir().unwrap(), tempfile::tempdir().unwrap());
    let big_file = big_src.path().join("payload.bin");
    fs::write(&big_file, vec![0xABu8; 32 * 1024 * 1024]).unwrap();
    let mut big_spec = spec(vec![big_file], big_dst.path(), Op::Copy, Conflict::Overwrite);
    big_spec.large_threshold = 1024 * 1024;
    let p_big = run_job(big_spec);
    assert_eq!(p_big.phase, Phase::Done);
    assert!(p_big.time_split_measured);
    assert!(p_big.data_secs > p_big.meta_secs, "32 MiB payload should be data-bound: data={} meta={}", p_big.data_secs, p_big.meta_secs);
    assert!(p_big.overhead_share < p_small.overhead_share);
}

#[test]
fn zero_byte_empty_tree_missing_source_error_and_concurrent_cancel_leave_no_temp_parts() {
    let (src, dst) = (tempfile::tempdir().unwrap(), tempfile::tempdir().unwrap());
    let zero = src.path().join("empty.bin");
    let empty_dir = src.path().join("hollow_dir");
    fs::write(&zero, b"").unwrap();
    fs::create_dir_all(&empty_dir).unwrap();

    let ok = run_job(spec(vec![zero, empty_dir], dst.path(), Op::Copy, Conflict::Overwrite));
    assert_eq!(ok.phase, Phase::Done, "{:?}", ok.errors);
    assert!(dst.path().join("empty.bin").exists());
    assert_eq!(fs::metadata(dst.path().join("empty.bin")).unwrap().len(), 0);
    assert!(dst.path().join("hollow_dir").is_dir());

    // Missing source must explicitly record a non-success failure (never silent Done with 0 errors).
    let missing = run_job(spec(vec![src.path().join("does-not-exist.bin")], dst.path(), Op::Copy, Conflict::Overwrite));
    assert!(
        !missing.errors.is_empty() || missing.phase == Phase::Failed,
        "missing source must report error or Failed phase: {missing:?}"
    );

    // Concurrent cancel storm on 6 simultaneous jobs leaves zero orphaned .fast-part files.
    let storm_dst = tempfile::tempdir().unwrap();
    let storm_src = tempfile::tempdir().unwrap();
    for i in 0..6 {
        fs::write(storm_src.path().join(format!("s_{i}.bin")), vec![i as u8; 512 * 1024]).unwrap();
    }
    let s_dir = storm_src.path().to_path_buf();
    let d_dir = storm_dst.path().to_path_buf();
    crate::test_strict::strict_concurrent("transfer.cancel_storm", 6, move |tid| {
        let sp = spec(vec![s_dir.join(format!("s_{tid}.bin"))], &d_dir, Op::Copy, Conflict::Overwrite);
        let h = start(9_000 + tid as u64, sp, Budget::minimal(), Vec::new(), None, |_| {});
        h.cancel();
        h.wait();
    });
    let stray_parts: Vec<_> = fs::read_dir(storm_dst.path())
        .unwrap()
        .flatten()
        .filter(|e| e.file_name().to_string_lossy().contains(".fast-part"))
        .collect();
    assert!(stray_parts.is_empty(), "leftover .fast-part files after cancel storm: {stray_parts:?}");
}
