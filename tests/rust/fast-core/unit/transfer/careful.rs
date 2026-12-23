use super::*;

#[test]
fn call_limit_grows_with_size_and_network_reads_wait_longer() {
    assert_eq!(call_limit(0), Duration::from_secs(45));
    assert!(call_limit(1 << 30) > call_limit(1 << 20));
    assert!(NETWORK_READ_STALL > READ_STALL);
}

#[test]
fn reader_with_longer_stall_reads_the_same_bytes() {
    use std::io::Read;
    let dir = std::env::temp_dir().join(format!("fast-stall-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let path = dir.join("a.bin");
    let data: Vec<u8> = (0..300_000u32).map(|i| (i % 251) as u8).collect();
    std::fs::write(&path, &data).unwrap();
    let mut r = SourceReader::with_stall(&path, std::fs::File::open(&path).unwrap(), NETWORK_READ_STALL);
    let mut got = Vec::new();
    r.read_to_end(&mut got).unwrap();
    assert_eq!(got, data);
    let _ = std::fs::remove_dir_all(&dir);
}

use std::io::Write;

fn pattern(len: usize) -> Vec<u8> {
    (0..len).map(|i| (i * 31 % 251) as u8).collect()
}

#[test]
fn reads_get_smaller_and_more_careful_step_by_step_and_then_stop() {
    assert_eq!(Tier::Normal.next(), Some(Tier::Small));
    assert_eq!(Tier::Small.next(), Some(Tier::Unbuffered));
    assert_eq!(Tier::Unbuffered.next(), None);
    assert_eq!(Tier::Normal.chunk(8 << 20), 8 << 20);
    assert_eq!(Tier::Small.chunk(8 << 20), 64 * 1024);
    assert_eq!(Tier::Small.chunk(10_000), 10_000);
    assert_eq!(Tier::Unbuffered.chunk(8 << 20), 32 * 1024);
    assert_eq!(Tier::Unbuffered.chunk(10_000), 8192, "whole sectors only");
    assert_eq!(Tier::Unbuffered.chunk(100), SECTOR);
}

fn read_all(r: &mut SourceReader, buf_len: usize) -> Vec<u8> {
    let mut out = Vec::new();
    let mut buf = vec![0u8; buf_len];
    loop {
        match r.read(&mut buf).unwrap() {
            0 => return out,
            n => out.extend_from_slice(&buf[..n]),
        }
    }
}

#[test]
fn the_whole_file_comes_through_however_often_the_way_of_reading_changes() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("clip.bin");
    let data = pattern(3 * 1024 * 1024 + 777);
    std::fs::File::create(&path).unwrap().write_all(&data).unwrap();
    for stop_at in [0usize, 1, 4095, 4096, 10_001, 1_000_000, data.len() - 5] {
        let mut r = SourceReader::new(&path, File::open(&path).unwrap());
        let mut got = Vec::new();
        let mut buf = vec![0u8; 200_000];
        // Read up to the place where the drive "stalls", change the way of reading, and carry on.
        while got.len() < stop_at {
            let want = (stop_at - got.len()).min(buf.len());
            let n = r.read(&mut buf[..want]).unwrap();
            got.extend_from_slice(&buf[..n]);
        }
        r.recover().unwrap();
        assert_eq!(r.tier(), Tier::Small);
        let more = read_all(&mut r, 300_000);
        got.extend_from_slice(&more);
        assert_eq!(got.len(), data.len(), "stalled at {stop_at}");
        assert!(got == data, "bytes differ after a change at {stop_at}");
    }
}

#[test]
fn the_most_careful_way_starts_in_the_middle_of_a_sector_and_loses_nothing() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("a.bin");
    let data = pattern(200_000);
    std::fs::write(&path, &data).unwrap();
    for stop_at in [1usize, 4097, 12_345, 99_999] {
        let mut r = SourceReader::new(&path, File::open(&path).unwrap());
        let mut got = vec![0u8; stop_at];
        r.read_exact(&mut got).unwrap();
        r.recover().unwrap();
        r.recover().unwrap();
        assert_eq!(r.tier(), Tier::Unbuffered);
        // Small buffers too: they are served from what the sector read gave.
        let more = read_all(&mut r, 1000);
        got.extend_from_slice(&more);
        assert!(got == data, "bytes differ with a stall at {stop_at}");
    }
}

#[test]
fn when_every_way_has_been_tried_the_error_says_what_to_do() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("a.bin");
    std::fs::write(&path, pattern(5000)).unwrap();
    let mut r = SourceReader::new(&path, File::open(&path).unwrap());
    r.recover().unwrap();
    r.recover().unwrap();
    let e = r.recover().unwrap_err();
    assert_eq!(e.kind(), io::ErrorKind::TimedOut);
    assert!(e.to_string().contains("copy this file again"));
}

#[test]
fn a_folder_is_listed_in_batches_with_what_could_not_be_read_marked() {
    let dir = tempfile::tempdir().unwrap();
    for i in 0..700 {
        std::fs::write(dir.path().join(format!("f{i}.txt")), "x").unwrap();
    }
    std::fs::create_dir(dir.path().join("sub")).unwrap();
    let stalled = AtomicU64::new(0);
    let (mut files, mut dirs, mut batches) = (0, 0, 0);
    list_dir(dir.path(), Duration::from_secs(5), &|| false, &|| false, &stalled, &mut |v| {
        batches += 1;
        for l in v {
            assert!(l.error.is_none());
            if l.is_dir {
                dirs += 1;
            } else {
                files += 1;
                assert_eq!(l.size, 1);
            }
        }
    })
    .unwrap();
    assert_eq!((files, dirs), (700, 1));
    assert!(batches >= 3, "big folders arrive in batches");
    assert_eq!(stalled.load(Ordering::Relaxed), 0);
}

#[test]
fn a_folder_that_is_not_there_gives_the_system_s_own_error() {
    let stalled = AtomicU64::new(0);
    let e = list_dir(Path::new("/definitely/not/here"), Duration::from_secs(5), &|| false, &|| false, &stalled, &mut |_| {}).unwrap_err();
    assert_eq!(e.kind(), io::ErrorKind::NotFound);
}

#[test]
fn staging_is_chosen_by_the_setting_and_skips_failures_a_second_route_cannot_fix() {
    assert_eq!(stage_from_setting("always"), Stage::Always);
    assert_eq!(stage_from_setting("never"), Stage::Never);
    assert_eq!(stage_from_setting("auto"), Stage::Auto);
    assert_eq!(stage_from_setting("anything"), Stage::Auto);
    assert!(worth_staging(&io::Error::new(io::ErrorKind::TimedOut, "x")));
    assert!(worth_staging(&io::Error::other("x")));
    assert!(!worth_staging(&io::Error::new(io::ErrorKind::PermissionDenied, "x")));
    assert!(!worth_staging(&io::Error::new(io::ErrorKind::NotFound, "x")));
    let a = stage_path(std::ffi::OsStr::new("a.bin"));
    let b = stage_path(std::ffi::OsStr::new("a.bin"));
    assert_ne!(a, b);
    assert!(a.parent().unwrap().exists());
    let _ = fs::remove_dir_all(a.parent().unwrap());
}

#[test]
fn a_call_can_be_skipped_by_the_person_and_says_it_is_waiting() {
    use std::sync::atomic::AtomicBool;
    let wish = Arc::new(AtomicBool::new(false));
    let stalled = Arc::new(AtomicU64::new(0));
    let (w2, s2) = (wish.clone(), stalled.clone());
    let t = std::thread::spawn(move || {
        bounded_io(Duration::from_secs(60), "test", &|| w2.load(Ordering::Relaxed), &|| false, &s2, || -> io::Result<()> {
            std::thread::sleep(Duration::from_secs(10));
            Ok(())
        })
    });
    std::thread::sleep(Duration::from_millis(5600));
    assert_eq!(stalled.load(Ordering::Relaxed), 1, "after a few seconds the job is told");
    wish.store(true, Ordering::Relaxed);
    let e = t.join().unwrap().unwrap_err();
    assert_eq!(e.kind(), io::ErrorKind::Interrupted);
    assert_eq!(stalled.load(Ordering::Relaxed), 0);
}

#[test]
fn a_guarded_write_passes_results_and_errors_through_when_nothing_stalls() {
    assert_eq!(guarded_write(true, "test", || Ok(5)).unwrap(), 5);
    let e = guarded_write(true, "test", || -> io::Result<()> { Err(io::Error::new(io::ErrorKind::BrokenPipe, "gone")) }).unwrap_err();
    assert_eq!(e.kind(), io::ErrorKind::BrokenPipe);
    assert_eq!(guarded_write(false, "test", || Ok(1)).unwrap(), 1);
}

#[test]
fn a_call_that_never_returns_is_given_up_on() {
    let t = Instant::now();
    let e = bounded(Duration::from_millis(200), "test", || -> io::Result<()> {
        std::thread::sleep(Duration::from_secs(3));
        Ok(())
    })
    .unwrap_err();
    assert_eq!(e.kind(), io::ErrorKind::TimedOut);
    assert!(t.elapsed() < Duration::from_secs(2));
    assert_eq!(bounded(Duration::from_secs(5), "test", || Ok(7)).unwrap(), 7);
}

#[test]
fn concurrent_stalled_calls_recover_independently_within_timeout() {
    let t = Instant::now();
    let handles: Vec<_> = (0..4)
        .map(|i| {
            std::thread::spawn(move || {
                bounded(Duration::from_millis(120), &format!("stall-{i}"), || -> io::Result<()> {
                    std::thread::sleep(Duration::from_secs(2));
                    Ok(())
                })
            })
        })
        .collect();
    for h in handles {
        let err = h.join().unwrap().unwrap_err();
        assert_eq!(err.kind(), io::ErrorKind::TimedOut);
    }
    assert!(t.elapsed() < Duration::from_secs(1));
}
