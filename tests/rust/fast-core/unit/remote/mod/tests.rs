use super::*;

#[test]
fn free_names_skip_taken_ones() {
    let taken = ["a.txt", "a (2).txt", "dir", ".hidden"];
    let t = |n: &str| taken.contains(&n);
    assert_eq!(free_name("b.txt", t), "b.txt");
    assert_eq!(free_name("a.txt", t), "a (3).txt");
    assert_eq!(free_name("dir", t), "dir (2)");
    assert_eq!(free_name(".hidden", t), ".hidden (2)");
}

#[test]
fn parses_server_addresses() {
    let l = Location::parse("sftp://anna@example.com:2222/home/anna/My Docs").unwrap();
    assert_eq!((l.protocol, l.user.as_str(), l.host.as_str(), l.port, l.path.as_str()), (Protocol::Sftp, "anna", "example.com", 2222, "/home/anna/My Docs"));
    let l = Location::parse("ftp://files.example.com").unwrap();
    assert_eq!((l.port, l.path.as_str(), l.user.as_str()), (21, "/", ""));
    let l = Location::parse("davs://u@cloud.example.com/remote.php/dav/files/u/").unwrap();
    assert_eq!((l.protocol, l.tls, l.port, l.path.as_str()), (Protocol::Dav, true, 443, "/remote.php/dav/files/u"));
    let l = Location::parse("smb://alice@nas.local/Media/Photos/").unwrap();
    assert_eq!((l.protocol, l.user.as_str(), l.host.as_str(), l.port, l.path.as_str()), (Protocol::Smb, "alice", "nas.local", 445, "/Media/Photos"));
    assert!(Location::parse("http://example.com").is_err());
    assert!(Location::parse("sftp://").is_err());
    assert!(Location::parse("/just/a/path").is_err());
}

#[test]
fn names_with_url_characters_survive() {
    let l = Location::parse("ftp://h/a").unwrap().child("100% #1?.txt");
    assert_eq!(l.url(), "ftp://h/a/100% #1?.txt");
    assert_eq!(Location::parse(&l.url()).unwrap().name(), "100% #1?.txt");
}

#[test]
fn urls_round_trip_and_navigate() {
    let l = Location::parse("sftp://u@h:2200/a/b/c").unwrap();
    assert_eq!(l.url(), "sftp://u@h:2200/a/b/c");
    assert_eq!(l.parent().unwrap().url(), "sftp://u@h:2200/a/b");
    assert_eq!(Location::parse("sftp://u@h/a").unwrap().parent().unwrap().url(), "sftp://u@h/");
    assert!(Location::parse("sftp://u@h/").unwrap().parent().is_none());
    assert_eq!(l.child("d").url(), "sftp://u@h:2200/a/b/c/d");
    assert_eq!(l.key(), "sftp://u@h:2200");
    assert_eq!(l.key(), Location::parse("sftp://u@h:2200/other").unwrap().key());
}

#[test]
fn paths_are_normalised() {
    assert_eq!(normalize("/a//b/./c/../d/"), "/a/b/d");
    assert_eq!(normalize(""), "/");
    assert_eq!(normalize("/../.."), "/");
}

#[test]
fn recognizes_server_addresses_only() {
    assert!(is_remote("sftp://h/x"));
    assert!(is_remote("ssh://u@h/x"));
    assert!(is_remote("smb://nas/share"));
    assert!(is_remote("FTP://h"));
    assert!(!is_remote("/home/x"));
    assert!(!is_remote("C:\\x"));
    assert!(!is_remote("https://h"));
    let s = Location::parse("ssh://me@example.com:2222/var/www").unwrap();
    assert_eq!((s.protocol, s.port, s.path.as_str()), (Protocol::Ssh, 2222, "/var/www"));
}

#[test]
fn server_names_cannot_escape_the_target_folder() {
    assert_eq!(safe_name("../../etc/passwd"), PathBuf::from(".._.._etc_passwd"));
    assert_eq!(safe_name(".."), PathBuf::from("_"));
    assert_eq!(safe_name("a\\b"), PathBuf::from("a_b"));
    assert_eq!(safe_name("fine name.txt"), PathBuf::from("fine name.txt"));
}

#[test]
fn trusted_hosts_are_remembered_and_replaced() {
    let tmp = tempfile::tempdir().unwrap();
    let f = tmp.path().join("sub/known_hosts");
    assert_eq!(known_host(&f, "h", 22), None);
    remember_host(&f, "h", 22, "SHA256:aaa");
    remember_host(&f, "other", 22, "SHA256:bbb");
    assert_eq!(known_host(&f, "h", 22).as_deref(), Some("SHA256:aaa"));
    remember_host(&f, "h", 22, "SHA256:ccc");
    assert_eq!(known_host(&f, "h", 22).as_deref(), Some("SHA256:ccc"));
    assert_eq!(known_host(&f, "other", 22).as_deref(), Some("SHA256:bbb"));
    assert_eq!(known_host(&f, "h", 2222), None);
}

// ---- straight through from one server to another ----

use std::collections::BTreeMap;
use std::sync::{Arc, Mutex};

/// A server held in memory. `cut_after` makes reading a file stop with an error after that many bytes.
#[derive(Clone, Default)]
struct Memory {
    files: Arc<Mutex<BTreeMap<String, Vec<u8>>>>,
    dirs: Arc<Mutex<Vec<String>>>,
    cut_after: Option<usize>,
    /// The most that was ever waiting between the two ends.
    reads: Arc<Mutex<Vec<usize>>>,
}

impl Session for Memory {
    fn home(&mut self) -> Result<String> {
        Ok("/".into())
    }
    fn list(&mut self, path: &str) -> Result<Vec<Entry>> {
        let base = format!("{}/", path.trim_end_matches('/'));
        let mut out = Vec::new();
        for (k, v) in self.files.lock().unwrap().iter() {
            if let Some(rest) = k.strip_prefix(&base) {
                if !rest.contains('/') {
                    out.push(Entry { name: rest.into(), is_dir: false, size: v.len() as u64, modified: None });
                }
            }
        }
        for d in self.dirs.lock().unwrap().iter() {
            if let Some(rest) = d.strip_prefix(&base) {
                if !rest.contains('/') {
                    out.push(Entry { name: rest.into(), is_dir: true, size: 0, modified: None });
                }
            }
        }
        Ok(out)
    }
    fn download(&mut self, _: &str, _: &Path, _: &Control) -> Result<u64> {
        Err(fail("not used"))
    }
    fn upload(&mut self, _: &Path, _: &str, _: &Control) -> Result<u64> {
        Err(fail("not used"))
    }
    fn streams(&self) -> bool {
        true
    }
    fn read_stream(&mut self, remote: &str, sink: &mut dyn FnMut(&[u8]) -> Result<()>, ctl: &Control) -> Result<u64> {
        let data = self.files.lock().unwrap().get(remote).cloned().ok_or_else(|| fail("missing"))?;
        let mut sent = 0;
        for piece in data.chunks(100_000) {
            ctl.check()?;
            if self.cut_after.is_some_and(|c| sent >= c) {
                return Err(fail("The connection dropped."));
            }
            sink(piece)?;
            sent += piece.len();
        }
        self.reads.lock().unwrap().push(sent);
        Ok(sent as u64)
    }
    fn write_stream(&mut self, source: &mut (dyn std::io::Read + Send), _size: u64, remote: &str, ctl: &Control) -> Result<u64> {
        let mut data = Vec::new();
        let result = pump(source, &mut data, ctl);
        match result {
            Ok(n) => {
                self.files.lock().unwrap().insert(remote.into(), data);
                Ok(n)
            }
            Err(e) => Err(e),
        }
    }
    fn mkdir(&mut self, path: &str) -> Result<()> {
        self.dirs.lock().unwrap().push(path.into());
        Ok(())
    }
    fn remove(&mut self, _: &str, _: bool) -> Result<()> {
        Ok(())
    }
    fn rename(&mut self, _: &str, _: &str) -> Result<()> {
        Ok(())
    }
}

fn bytes(n: usize) -> Vec<u8> {
    (0..n).map(|i| (i * 31 % 251) as u8).collect()
}

fn with_control<T>(f: impl FnOnce(&Control, &std::sync::atomic::AtomicU64) -> T) -> T {
    let cancel = AtomicBool::new(false);
    let counted = std::sync::atomic::AtomicU64::new(0);
    let on_bytes = |n: u64| {
        counted.fetch_add(n, Ordering::Relaxed);
    };
    let ctl = Control { cancel: &cancel, on_bytes: &on_bytes };
    f(&ctl, &counted)
}

#[test]
fn a_file_passes_straight_through_and_is_counted_once() {
    let mut a = Memory::default();
    let mut b = Memory::default();
    // Bigger than everything that can wait between the ends, so the two really do work at the same time.
    let data = bytes(40 * (1 << 20) + 123);
    a.files.lock().unwrap().insert("/src/big.bin".into(), data.clone());
    with_control(|ctl, counted| {
        let n = relay_file(&mut a, "/src/big.bin", &mut b, "/dst/big.bin", data.len() as u64, ctl).unwrap();
        assert_eq!(n, data.len() as u64);
        assert_eq!(counted.load(Ordering::Relaxed), data.len() as u64, "moved once, not twice");
    });
    assert!(b.files.lock().unwrap().get("/dst/big.bin").unwrap() == &data);
}

#[test]
fn a_source_that_stops_halfway_never_leaves_a_short_file() {
    let mut a = Memory { cut_after: Some(300_000), ..Default::default() };
    let mut b = Memory::default();
    a.files.lock().unwrap().insert("/f".into(), bytes(1_000_000));
    with_control(|ctl, _| {
        let e = relay_file(&mut a, "/f", &mut b, "/g", 1_000_000, ctl).unwrap_err();
        assert!(e.to_string().contains("connection dropped"), "{e}");
    });
    assert!(b.files.lock().unwrap().is_empty());
}

#[test]
fn cancelling_stops_both_ends() {
    let mut a = Memory::default();
    let mut b = Memory::default();
    a.files.lock().unwrap().insert("/f".into(), bytes(5_000_000));
    let cancel = AtomicBool::new(true);
    let on_bytes = |_: u64| {};
    let ctl = Control { cancel: &cancel, on_bytes: &on_bytes };
    assert!(relay_file(&mut a, "/f", &mut b, "/g", 5_000_000, &ctl).is_err());
    assert!(b.files.lock().unwrap().is_empty());
}

#[test]
fn folders_are_copied_whole_and_existing_files_are_kept() {
    let mut a = Memory::default();
    let mut b = Memory::default();
    {
        let mut f = a.files.lock().unwrap();
        f.insert("/pics/one.jpg".into(), bytes(10));
        f.insert("/pics/sub/two.jpg".into(), bytes(20));
    }
    a.dirs.lock().unwrap().push("/pics/sub".into());
    b.files.lock().unwrap().insert("/out/pics/one.jpg".into(), vec![9; 3]);
    b.dirs.lock().unwrap().push("/out/pics".into());
    with_control(|ctl, counted| {
        let mut tally = Tally::default();
        relay_tree_as(&mut a, "/pics", true, 0, &mut b, "/out", "pics", false, ctl, &mut tally).unwrap();
        assert!(tally.failed.is_empty());
        assert_eq!(tally.files, 1, "only the file that was not there yet");
        assert_eq!(counted.load(Ordering::Relaxed), 20);
    });
    let files = b.files.lock().unwrap();
    assert_eq!(files["/out/pics/one.jpg"], vec![9; 3]);
    assert_eq!(files["/out/pics/sub/two.jpg"], bytes(20));
}

#[test]
fn a_listing_goes_out_in_batches_and_all_of_it_arrives() {
    let mut got: Vec<(usize, crate::entry::ListProgress)> = Vec::new();
    {
        let mut sink = |b: &[Entry], p: crate::entry::ListProgress| got.push((b.len(), p));
        let mut batches = Batches::new(&mut sink, 7);
        for i in 0..5 {
            let hidden = i == 2;
            batches.add((!hidden).then(|| Entry { name: format!("f{i}"), is_dir: false, size: 1, modified: None }));
            if i == 3 {
                std::thread::sleep(Batches::EVERY + std::time::Duration::from_millis(20));
            }
        }
        batches.finish();
    }
    // The first item at once; then the next ones when the interval had passed; then the rest.
    assert_eq!(got.iter().map(|g| g.0).sum::<usize>(), 4);
    assert_eq!(got[0].0, 1);
    assert!(got.len() >= 3, "{got:?}");
    assert_eq!(got.last().unwrap().1.done, 5);
    assert_eq!(got[0].1.total, 7);
    assert!(got.iter().all(|g| !g.1.restart));
}

#[test]
fn scheme_checks_and_session_exists_handle_utf8_and_roots() {
    use super::{is_device, is_remote, Session};
    assert!(!is_remote("éé://host"));
    assert!(!is_remote("🦀ftp://host"));
    assert!(is_remote("SFTP://user@host/dir"));
    assert!(!is_device("éé://dev"));
    assert!(is_device("MTP://phone"));

    let mut mem = Memory::default();
    mem.dirs.lock().unwrap().push("/é".into());
    mem.files.lock().unwrap().insert("/é/f.txt".into(), vec![1]);
    assert!(mem.exists("").unwrap());
    assert!(mem.exists("/").unwrap());
    assert!(mem.exists("/é").unwrap());
    assert!(mem.exists("/é/f.txt").unwrap());
    assert!(!mem.exists("/é/missing.txt").unwrap());
}
