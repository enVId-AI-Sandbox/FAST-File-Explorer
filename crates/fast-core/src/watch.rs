//! Live folder watching: tells the app when a folder it is showing changed
//! on disk (another program saved a file, a download finished, a USB stick
//! was emptied), so the listing can refresh without pressing F5.
//!
//! Only the folders that are open are watched, and not recursively, so the
//! cost stays tiny however large the drive is. Bursts of events (a build
//! writing thousands of files) are merged: the callback gets each folder
//! once per quiet moment, never once per file.

use std::path::PathBuf;

/// How long a folder must stay quiet before it is reported.
pub const QUIET: std::time::Duration = std::time::Duration::from_millis(150);
/// A folder that never goes quiet is still reported this often.
pub const AT_MOST: std::time::Duration = std::time::Duration::from_millis(1200);
/// More watches than this are not worth their kernel resources.
pub const MAX_DIRS: usize = 48;
/// Cap per-debounce file list so massive compile bursts never flood IPC memory.
pub const MAX_BATCH_FILES: usize = 128;

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct WatchBatch {
    pub dirs: Vec<PathBuf>,
    pub files: Vec<PathBuf>,
}

#[cfg(not(any(target_os = "android", target_os = "ios")))]
mod imp {
    use super::*;
    use notify::event::{MetadataKind, ModifyKind};
    use notify::{Event, EventKind, RecommendedWatcher, RecursiveMode, Watcher as _};
    use parking_lot::Mutex;
    use std::collections::{HashMap, HashSet};
    use std::sync::{mpsc, Arc};

    pub(super) fn watch_key(path: &std::path::Path) -> String {
        let s = path.to_string_lossy();
        let cleaned = if let Some(rest) = s.strip_prefix(r"\\?\UNC\") {
            format!(r"\\{rest}")
        } else if let Some(rest) = s.strip_prefix(r"\\?\") {
            rest.to_string()
        } else {
            s.into_owned()
        };
        crate::foldercache::norm_key(&cleaned)
    }

    pub struct Watcher {
        /// The folders being watched keyed by normalized path; the event callback reads this too.
        watched: Arc<Mutex<HashMap<String, PathBuf>>>,
        os: Mutex<Option<RecommendedWatcher>>,
    }

    /// The watched folder an event belongs to: the folder itself, or the
    /// folder holding the changed item.
    pub(super) fn owner(path: &std::path::Path, dirs: &HashMap<String, PathBuf>) -> Option<PathBuf> {
        let k = watch_key(path);
        if let Some(reg) = dirs.get(&k) {
            return Some(reg.clone());
        }
        if let Some(p) = path.parent().and_then(|p| dirs.get(&watch_key(p))) {
            return Some(p.clone());
        }
        if let Some((parent_k, _)) = k.rsplit_once('/') {
            if let Some(reg) = dirs.get(parent_k) {
                return Some(reg.clone());
            }
        }
        None
    }

    impl Watcher {
        /// `on_change` runs on a helper thread with the folders and modified file paths that changed.
        pub fn new(on_change: impl Fn(WatchBatch) + Send + 'static) -> Watcher {
            let (tx, rx) = mpsc::channel::<(PathBuf, Option<PathBuf>)>();
            let watched = Arc::new(Mutex::new(HashMap::<String, PathBuf>::new()));
            let for_events = watched.clone();
            let os = notify::recommended_watcher(move |res: notify::Result<Event>| {
                let Ok(event) = res else { return };
                // Merely reading a file or non-content metadata touches (e.g. thumbnail handlers updating access time)
                // is not a folder change and would loop with the app's own listing/previews.
                if matches!(event.kind, EventKind::Access(_) | EventKind::Other) {
                    return;
                }
                if let EventKind::Modify(ModifyKind::Metadata(md)) = event.kind {
                    if !matches!(md, MetadataKind::WriteTime | MetadataKind::Any | MetadataKind::Other) {
                        return;
                    }
                }
                let is_remove = matches!(event.kind, EventKind::Remove(_));
                let dirs = for_events.lock();
                for p in &event.paths {
                    if let Some(d) = owner(p, &dirs) {
                        let same_dir = watch_key(p) == watch_key(&d);
                        let file = (!is_remove && !same_dir).then(|| p.clone());
                        let _ = tx.send((d, file));
                    }
                }
            })
            .ok();

            let spawned = std::thread::Builder::new().name("watch-debounce".into()).spawn(move || {
                // Ends when the OS watcher (and with it the sender) is dropped.
                while let Ok(first) = rx.recv() {
                    let mut pending_dirs: HashSet<PathBuf> = HashSet::from([first.0]);
                    let mut seen_files: HashSet<PathBuf> = HashSet::new();
                    let mut pending_files: Vec<PathBuf> = Vec::new();
                    if let Some(f) = first.1 {
                        if seen_files.insert(f.clone()) {
                            pending_files.push(f);
                        }
                    }
                    let began = std::time::Instant::now();
                    loop {
                        let left = AT_MOST.saturating_sub(began.elapsed());
                        if left.is_zero() {
                            break;
                        }
                        match rx.recv_timeout(QUIET.min(left)) {
                            Ok((d, f)) => {
                                pending_dirs.insert(d);
                                if let Some(f) = f {
                                    if pending_files.len() < MAX_BATCH_FILES && seen_files.insert(f.clone()) {
                                        pending_files.push(f);
                                    }
                                }
                            }
                            Err(mpsc::RecvTimeoutError::Timeout) => break,
                            Err(mpsc::RecvTimeoutError::Disconnected) => return,
                        }
                    }
                    on_change(WatchBatch { dirs: pending_dirs.into_iter().collect(), files: pending_files });
                }
            });
            // Without the helper thread nothing could be reported.
            Watcher { watched, os: Mutex::new(if spawned.is_ok() { os } else { None }) }
        }

        /// Watch exactly these folders (at most `MAX_DIRS`) and stop watching
        /// any others. Folders that cannot be watched are skipped quietly:
        /// the app then simply does not refresh them by itself.
        pub fn set_dirs(&self, wanted: Vec<PathBuf>) {
            let mut wanted_map: HashMap<String, PathBuf> = HashMap::new();
            for p in wanted {
                if wanted_map.len() >= MAX_DIRS {
                    break;
                }
                let k = watch_key(&p);
                if !k.is_empty() {
                    wanted_map.entry(k).or_insert(p);
                }
            }
            type WatchTargetList = Vec<(String, PathBuf)>;
            let (to_unwatch, to_watch): (WatchTargetList, WatchTargetList) = {
                let watched = self.watched.lock();
                let gone = watched
                    .iter()
                    .filter(|(k, _)| !wanted_map.contains_key(*k))
                    .map(|(k, v)| (k.clone(), v.clone()))
                    .collect();
                let added = wanted_map
                    .iter()
                    .filter(|(k, _)| !watched.contains_key(*k))
                    .map(|(k, v)| (k.clone(), v.clone()))
                    .collect();
                (gone, added)
            };
            let mut os = self.os.lock();
            let Some(os) = os.as_mut() else { return };
            let mut unwatched = Vec::new();
            for (k, gone) in to_unwatch {
                let _ = os.unwatch(&gone);
                unwatched.push(k);
            }
            let mut added = Vec::new();
            for (k, new) in to_watch {
                if os.watch(&new, RecursiveMode::NonRecursive).is_ok() {
                    added.push((k, new));
                }
            }
            let mut watched = self.watched.lock();
            for k in unwatched {
                watched.remove(&k);
            }
            for (k, new) in added {
                watched.insert(k, new);
            }
        }

        pub fn watching(&self) -> usize {
            self.watched.lock().len()
        }
    }
}

#[cfg(any(target_os = "android", target_os = "ios"))]
mod imp {
    use super::*;
    pub struct Watcher;
    impl Watcher {
        pub fn new(_on_change: impl Fn(WatchBatch) + Send + 'static) -> Watcher {
            Watcher
        }
        pub fn set_dirs(&self, _wanted: Vec<PathBuf>) {}
        pub fn watching(&self) -> usize {
            0
        }
    }
}

pub use imp::Watcher;

#[cfg(all(test, not(any(target_os = "android", target_os = "ios"))))]
mod tests {
    use super::*;
    use std::sync::mpsc;
    use std::time::Duration;

    fn watcher() -> (Watcher, mpsc::Receiver<WatchBatch>) {
        let (tx, rx) = mpsc::channel();
        let w = Watcher::new(move |batch| {
            let _ = tx.send(batch);
        });
        (w, rx)
    }

    #[test]
    fn reports_a_new_file_in_a_watched_folder() {
        let tmp = tempfile::tempdir().unwrap();
        let dir = tmp.path().canonicalize().unwrap();
        let (w, rx) = watcher();
        w.set_dirs(vec![dir.clone()]);
        assert_eq!(w.watching(), 1);
        let f = dir.join("new.txt");
        std::fs::write(&f, b"x").unwrap();
        let got = rx.recv_timeout(Duration::from_secs(5)).expect("a change is reported");
        assert_eq!(got.dirs, vec![dir]);
        assert!(got.files.contains(&f));
    }

    #[test]
    fn a_burst_of_files_is_reported_once() {
        let tmp = tempfile::tempdir().unwrap();
        let dir = tmp.path().canonicalize().unwrap();
        let (w, rx) = watcher();
        w.set_dirs(vec![dir.clone()]);
        for i in 0..200 {
            std::fs::write(dir.join(format!("f{i}.txt")), b"x").unwrap();
        }
        let first = rx.recv_timeout(Duration::from_secs(5)).expect("reported");
        assert_eq!(first.dirs, vec![dir]);
        assert!(!first.files.is_empty());
        assert!(first.files.len() <= MAX_BATCH_FILES);
        // The burst is merged into a few reports, not one per file, and then it goes quiet. (On a slow
        // disk the writes can outlast one debounce window, so a late second report is allowed.)
        let mut more = 0;
        while rx.recv_timeout(Duration::from_millis(900)).is_ok() {
            more += 1;
            assert!(more <= 5, "the burst was reported {more} more times");
        }
    }

    #[test]
    fn folders_that_are_no_longer_open_are_not_reported() {
        let tmp = tempfile::tempdir().unwrap();
        let dir = tmp.path().canonicalize().unwrap();
        let (w, rx) = watcher();
        w.set_dirs(vec![dir.clone()]);
        w.set_dirs(vec![]);
        assert_eq!(w.watching(), 0);
        std::fs::write(dir.join("late.txt"), b"x").unwrap();
        assert!(rx.recv_timeout(Duration::from_millis(800)).is_err());
    }

    #[test]
    fn missing_folders_are_skipped_without_failing() {
        let (w, _rx) = watcher();
        w.set_dirs(vec![PathBuf::from("/definitely/not/here")]);
        assert_eq!(w.watching(), 0);
    }

    #[test]
    fn the_cap_limits_how_many_folders_are_watched() {
        let tmp = tempfile::tempdir().unwrap();
        let dirs: Vec<PathBuf> = (0..MAX_DIRS + 10)
            .map(|i| {
                let d = tmp.path().join(format!("d{i}"));
                std::fs::create_dir(&d).unwrap();
                d
            })
            .collect();
        let (w, _rx) = watcher();
        w.set_dirs(dirs);
        assert!(w.watching() <= MAX_DIRS);
    }

    #[test]
    fn owner_matches_verbatim_prefix_and_slash_variants() {
        let mut dirs = std::collections::HashMap::new();
        if cfg!(windows) {
            let canonical = PathBuf::from(r"A:\Work\Sub");
            dirs.insert(imp::watch_key(&canonical), canonical.clone());
            let child_verbatim = PathBuf::from(r"\\?\a:/work/sub/DeletedFolder");
            assert_eq!(imp::owner(&child_verbatim, &dirs), Some(canonical.clone()));
            assert_eq!(imp::owner(std::path::Path::new(r"\\?\A:\Work\Sub"), &dirs), Some(canonical));
            assert_eq!(imp::owner(std::path::Path::new(r"A:\Other\item"), &dirs), None);
        } else {
            let canonical = PathBuf::from("/work/sub");
            dirs.insert(imp::watch_key(&canonical), canonical.clone());
            let child = PathBuf::from("/work/sub/DeletedFolder");
            assert_eq!(imp::owner(&child, &dirs), Some(canonical.clone()));
            assert_eq!(imp::owner(std::path::Path::new("/work/sub/"), &dirs), Some(canonical));
            assert_eq!(imp::owner(std::path::Path::new("/other/item"), &dirs), None);
        }
    }

    #[test]
    fn rapid_concurrent_set_dirs_and_drop_never_deadlock_or_panic() {
        let tmp = tempfile::tempdir().unwrap();
        let d1 = tmp.path().join("w1");
        let d2 = tmp.path().join("w2");
        std::fs::create_dir_all(&d1).unwrap();
        std::fs::create_dir_all(&d2).unwrap();

        let (tx, _rx) = mpsc::channel();
        let watcher = std::sync::Arc::new(Watcher::new(move |batch| {
            let _ = tx.send(batch);
        }));

        crate::test_strict::strict_budget_ms("watch.set_dirs_race", 5_000, || {
            let w_clone = watcher.clone();
            let p1 = d1.clone();
            let p2 = d2.clone();
            crate::test_strict::strict_concurrent("watch.concurrent_retarget", 4, move |tid| {
                for step in 0..10 {
                    if (tid + step) % 3 == 0 {
                        w_clone.set_dirs(vec![]);
                    } else {
                        w_clone.set_dirs(vec![p1.clone(), p2.clone()]);
                    }
                    let _ = std::fs::write(p1.join(format!("race_{tid}_{step}.tmp")), b"ok");
                }
            });
            watcher.set_dirs(vec![]);
            assert_eq!(watcher.watching(), 0);
        });
    }
}
