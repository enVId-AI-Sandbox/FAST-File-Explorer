use super::*;
use filetime::{set_file_times, FileTime};
use std::fs;

fn aged(path: &Path, days: i64) {
    let t = FileTime::from_unix_time(secs(Ok(SystemTime::now())) - days * DAY, 0);
    set_file_times(path, t, t).unwrap();
}

fn file(path: &Path, bytes: usize, days: i64) {
    fs::create_dir_all(path.parent().unwrap()).unwrap();
    fs::write(path, vec![7u8; bytes]).unwrap();
    aged(path, days);
}

fn run(places: &Places, opts: &Options) -> Report {
    scan(places, opts, &AtomicBool::new(false), &|_| {})
}

fn kinds(r: &Report) -> Vec<(Kind, String)> {
    let mut v: Vec<(Kind, String)> = r.items.iter().map(|i| (i.kind, i.name.clone())).collect();
    v.sort();
    v
}

#[test]
fn each_kind_of_leftover_is_found_and_ordinary_files_are_left_alone() {
    let d = tempfile::tempdir().unwrap();
    let home = d.path().join("home");
    // Temporary folder: old things go, today's stay.
    file(&d.path().join("tmp/old-session/a.bin"), 5000, 3);
    aged(&d.path().join("tmp/old-session"), 3);
    file(&d.path().join("tmp/just-now.bin"), 5000, 0);
    // One item per app's cache.
    file(&d.path().join("cache/browser/x/1"), 4000, 1);
    file(&d.path().join("cache/browser/x/2"), 4000, 1);
    file(&d.path().join("cache/thumbnails/large/t.png"), 3000, 1);
    // The Trash, Linux style.
    file(&d.path().join("Trash/files/gone.txt"), 2000, 9);
    file(&d.path().join("Trash/info/gone.txt.trashinfo"), 50, 9);
    // The person's files.
    file(&home.join("Documents/thesis.docx"), 9000, 400);
    file(&home.join("Documents/big-video.mkv"), 3 * MB as usize, 400);
    file(&home.join("Documents/recent-video.mkv"), 3 * MB as usize + 1, 5);
    file(&home.join("Downloads/setup.exe"), 8000, 60);
    file(&home.join("Downloads/new-setup.exe"), 8000, 2);
    file(&home.join("Downloads/manual.pdf"), 7000, 300);
    file(&home.join("Downloads/movie.mp4.crdownload"), 6000, 10);
    file(&home.join("Documents/~$draft.docx"), 160, 30);
    file(&home.join("Documents/app.log"), 2 * MB as usize, 90);
    file(&home.join("Documents/small.log"), 100, 90);
    file(&home.join(".config/app/Cache/data_0"), 5000, 1);
    file(&home.join(".config/app/settings-backup-very-old.json"), 3 * MB as usize + 2, 900);
    file(&home.join("Pictures/.thumbnails/1.jpg"), 2500, 50);

    let places = Places {
        temp: vec![d.path().join("tmp")],
        caches: vec![d.path().join("cache")],
        thumbnails: vec![d.path().join("cache/thumbnails")],
        trash: vec![d.path().join("Trash/files")],
        downloads: vec![home.join("Downloads")],
        walk: vec![home.clone()],
        skip: vec![],
    };
    let opts = Options { large_mb: 2, duplicates: false, ..Default::default() };
    let r = run(&places, &opts);
    assert_eq!(
        kinds(&r),
        vec![
            (Kind::Temp, "old-session".to_string()),
            (Kind::Temp, "~$draft.docx".to_string()),
            (Kind::Cache, "Cache".to_string()),
            (Kind::Cache, "browser".to_string()),
            (Kind::Thumbnails, ".thumbnails".to_string()),
            (Kind::Thumbnails, "thumbnails".to_string()),
            (Kind::Trash, "gone.txt".to_string()),
            (Kind::Partial, "movie.mp4.crdownload".to_string()),
            (Kind::Logs, "app.log".to_string()),
            (Kind::Installers, "setup.exe".to_string()),
            (Kind::OldDownloads, "manual.pdf".to_string()),
            (Kind::LargeOld, "big-video.mkv".to_string()),
        ]
    );
    // A cache folder counts everything in it, and the Trash takes its note along.
    let browser = r.items.iter().find(|i| i.name == "browser").unwrap();
    assert_eq!((browser.size, browser.is_dir), (8000, true));
    let gone = r.items.iter().find(|i| i.name == "gone.txt").unwrap();
    assert_eq!(gone.also.len(), 1);
    assert!(gone.also[0].ends_with("gone.txt.trashinfo"));
    // The totals add up to what the items say.
    let sum: u64 = r.items.iter().map(|i| i.size).sum();
    assert_eq!(r.totals.iter().map(|t| t.bytes).sum::<u64>(), sum);
    assert!(!r.cancelled);
}

#[test]
fn exact_copies_are_found_and_one_is_always_kept() {
    let d = tempfile::tempdir().unwrap();
    let home = d.path().to_path_buf();
    let body: Vec<u8> = (0..(MB as usize + 10)).map(|i| (i % 251) as u8).collect();
    for (name, days) in [("Photos/trip.raw", 100), ("Downloads/trip (1).raw", 20), ("Backup/trip.raw", 50)] {
        let p = home.join(name);
        fs::create_dir_all(p.parent().unwrap()).unwrap();
        fs::write(&p, &body).unwrap();
        aged(&p, days);
    }
    // Same size, different contents at the very end: not a copy.
    let mut other = body.clone();
    *other.last_mut().unwrap() ^= 1;
    fs::write(home.join("Photos/other.raw"), &other).unwrap();

    let places = Places { downloads: vec![home.join("Downloads")], walk: vec![home.clone()], ..Default::default() };
    let r = run(&places, &Options::default());
    let mut copies: Vec<&Item> = r.items.iter().filter(|i| i.kind == Kind::Duplicates).collect();
    copies.sort_by(|a, b| a.path.cmp(&b.path));
    assert_eq!(copies.len(), 2);
    // The oldest copy outside Downloads stays.
    assert!(copies.iter().all(|c| Path::new(&c.path) != home.join("Photos").join("trip.raw") && !c.path.contains("other.raw")));
    assert!(copies.iter().all(|c| c.note.ends_with("trip.raw") && c.group == copies[0].group));
    assert!(!r.items.iter().any(|i| i.path.contains("other.raw")));
}

#[test]
fn projects_left_alone_give_up_their_build_folders() {
    let d = tempfile::tempdir().unwrap();
    let home = d.path().to_path_buf();
    file(&home.join("old-site/node_modules/lib/index.js"), 9000, 400);
    file(&home.join("old-site/index.html"), 100, 400);
    aged(&home.join("old-site"), 400);
    file(&home.join("active-site/node_modules/lib/index.js"), 9000, 400);
    file(&home.join("active-site/index.html"), 100, 1);
    file(&home.join("crate/target/debug/app"), 9000, 400);
    file(&home.join("crate/Cargo.toml"), 10, 400);
    aged(&home.join("crate"), 400);
    // A folder that merely happens to be called "target".
    file(&home.join("archery/target/photo.jpg"), 9000, 400);
    aged(&home.join("archery"), 400);

    let places = Places { walk: vec![home.clone()], ..Default::default() };
    let r = run(&places, &Options { duplicates: false, ..Default::default() });
    let mut found: Vec<String> = r.items.iter().filter(|i| i.kind == Kind::BuildLeftovers).map(|i| i.path.clone()).collect();
    found.sort();
    assert_eq!(found, vec![text(&home.join("crate").join("target")), text(&home.join("old-site").join("node_modules"))]);
}

#[test]
fn skipped_folders_and_links_are_never_entered() {
    let d = tempfile::tempdir().unwrap();
    let home = d.path().join("home");
    file(&home.join("Downloads/a.iso"), 5000, 90);
    file(&home.join("system/Downloads/b.iso"), 5000, 90);
    file(&d.path().join("elsewhere/c.tmp"), 5000, 90);
    #[cfg(unix)]
    std::os::unix::fs::symlink(d.path().join("elsewhere"), home.join("link")).unwrap();

    let places = Places {
        downloads: vec![home.join("Downloads"), home.join("system/Downloads")],
        walk: vec![home.clone()],
        skip: vec![home.join("system")],
        ..Default::default()
    };
    let r = run(&places, &Options::default());
    assert_eq!(kinds(&r), vec![(Kind::Installers, "a.iso".to_string())]);
}

#[test]
fn long_lists_keep_the_largest_and_still_count_everything() {
    let d = tempfile::tempdir().unwrap();
    for i in 0..10 {
        file(&d.path().join(format!("Downloads/old-{i}.pdf")), 1000 + i * 100, 400);
    }
    let places = Places { downloads: vec![d.path().join("Downloads")], walk: vec![d.path().to_path_buf()], ..Default::default() };
    let r = run(&places, &Options { max_per_kind: 3, duplicates: false, ..Default::default() });
    assert_eq!(r.items.iter().map(|i| i.size).collect::<Vec<_>>(), vec![1900, 1800, 1700]);
    let t = &r.totals[0];
    assert_eq!((t.kind, t.count, t.listed, t.bytes), (Kind::OldDownloads, 10, 3, 14_500));
}

#[test]
fn stopping_ends_the_scan_early() {
    let d = tempfile::tempdir().unwrap();
    file(&d.path().join("Downloads/a.iso"), 5000, 90);
    let places = Places { walk: vec![d.path().to_path_buf()], ..Default::default() };
    let r = scan(&places, &Options::default(), &AtomicBool::new(true), &|_| {});
    assert!(r.cancelled && r.items.is_empty());
}

#[cfg(unix)]
#[test]
fn one_drive_only_looks_at_that_drive() {
    let mounts = vec![PathBuf::from("/"), PathBuf::from("/mnt/data")];
    let all = Places {
        temp: vec![PathBuf::from("/tmp")],
        caches: vec![PathBuf::from("/home/me/.cache")],
        trash: vec![PathBuf::from("/home/me/.local/share/Trash/files"), PathBuf::from("/mnt/data/.Trash-1000/files")],
        walk: vec![PathBuf::from("/home/me"), PathBuf::from("/mnt/data")],
        ..Default::default()
    };
    let data = scoped(all.clone(), Some(Path::new("/mnt/data")), &mounts);
    assert_eq!(data.walk, vec![PathBuf::from("/mnt/data")]);
    assert_eq!(data.trash, vec![PathBuf::from("/mnt/data/.Trash-1000/files")]);
    assert!(data.temp.is_empty() && data.caches.is_empty());
    let system = scoped(all.clone(), Some(Path::new("/")), &mounts);
    assert_eq!(system.walk, vec![PathBuf::from("/home/me")]);
    assert_eq!(system.temp, vec![PathBuf::from("/tmp")]);
    // Walking the system drive never wanders into the other one.
    assert!(system.skip.contains(&PathBuf::from("/mnt/data")));
    assert_eq!(scoped(all, None, &mounts).walk.len(), 2);
}
#[cfg(not(any(target_os = "android", target_os = "ios")))]
#[test]
fn this_machine_gets_sensible_places() {
    let Some(home) = dirs::home_dir() else { return };
    let mounts = vec![PathBuf::from(if cfg!(windows) { "C:\\" } else { "/" })];
    let own = vec![home.join("app-data")];
    let p = places_for(None, &mounts, &own);
    assert!(p.walk.contains(&home));
    // The system drive is never walked from its root, and the app's own data is left alone.
    assert!(!p.walk.contains(&mounts[0]) || home == mounts[0]);
    assert!(p.skip.contains(&own[0]));
    assert!(!p.temp.is_empty());
}

#[test]
fn empty_places_zero_byte_files_and_200_item_scan_meet_budget() {
    let empty_r = crate::test_strict::strict_no_panic("smartclear.empty", || {
        run(&Places::default(), &Options::default())
    });
    assert!(empty_r.items.is_empty());

    let d = tempfile::tempdir().unwrap();
    let dl = d.path().join("Downloads");
    for i in 0..200 {
        file(&dl.join(format!("item_{i:03}.tmp")), if i == 0 { 0 } else { 1024 }, 400);
    }
    let places = Places { downloads: vec![dl], walk: vec![d.path().to_path_buf()], ..Default::default() };
    let res = crate::test_strict::strict_budget_ms("smartclear.scan_200", 300, || {
        run(&places, &Options { duplicates: false, ..Default::default() })
    });
    assert!(!res.cancelled);
}
