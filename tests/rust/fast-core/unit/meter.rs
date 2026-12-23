use super::*;
use crate::history::History;
use crate::transfer::eta::EtaParams;

#[test]
fn measures_speed_and_settles_on_a_time_left() {
    let mut m = Meter::new(None);
    let mut last = JobStats::default();
    // 1000 items per second, 100 000 items in all.
    for i in 0..80 {
        let t = i as f64 * 0.1;
        last = m.update(t, (t * 1000.0) as u64, 100_000, 0, 0);
    }
    assert!((last.items_per_sec - 1000.0).abs() < 60.0, "{}", last.items_per_sec);
    let eta = last.eta_secs.unwrap();
    assert!((eta - 92.0).abs() < 10.0, "{eta}");
    assert!(last.eta_confidence > 0.5, "{}", last.eta_confidence);
    assert!(last.fraction > 0.07 && last.fraction < 0.09);
    assert!(last.peak_items_per_sec >= last.items_per_sec);
}

#[test]
fn progress_by_bytes_when_known_and_never_goes_back() {
    let mut m = Meter::new(None);
    let a = m.update(1.0, 10, 100, 50, 100);
    let b = m.update(2.0, 10, 100, 40, 100); // a count that dipped
    assert!(a.fraction >= 0.5 && b.fraction >= a.fraction);
    assert!(a.bytes_per_sec > 0.0 || b.bytes_per_sec >= 0.0);
}

#[test]
fn an_earlier_run_gives_a_first_guess_before_any_speed_is_known() {
    let p = Prediction { params: EtaParams { per_file_secs: 0.001, per_mb_secs: 0.0 }, typical_secs: 30.0, samples: 3, same_route: true, shape_match: 1.0 };
    let mut m = Meter::new(Some(p));
    let s = m.update(0.2, 0, 1000, 0, 0);
    assert_eq!(s.eta_secs.map(|e| e.round()), Some(30.0));
    assert_eq!((s.typical_secs, s.samples), (Some(30.0), 3));
}

#[test]
fn says_how_a_job_travels() {
    assert_eq!(server_method(&["sftp://nas/a", "/home/me"]), "SFTP (over SSH)");
    assert_eq!(server_method(&["/x", "ftp://h/y"]), "FTP");
    assert_eq!(server_method(&["sftp://a/x", "davs://b/y"]), "SFTP (over SSH) → WebDAV");
    assert_eq!(server_method(&["/x", "/y"]), "Server connection");
    assert_eq!(archive_method("/a/b.zip", true), "Built-in zip writer");
    assert_eq!(archive_method("archive:///a/b.tar.gz!/docs", false), "Built-in tar and gzip / bzip2 / xz reader");
    assert!(archive_method("/a/b.rar", false).starts_with("7-Zip"));
}

#[test]
fn deletes_teach_the_estimates_for_deletes_only() {
    let mut h = History::default();
    let route = Route { src: "C:\\".into(), dst: "<delete>".into(), src_media: Media::Ssd, dst_media: Media::Unknown, src_name: "C".into(), dst_name: "delete".into() };
    assert!(h.record_job(&route, true, 20_000, 0, 10.0, 0, 1_000_000, 50), "20 000 files in 10 s");
    assert!(!h.record_job(&route, true, 5, 0, 0.01, 0, 1_000_000, 50), "too short to time");
    let p = h.predict(&query_for(route.clone(), 40_000, 0), 1_000_000).unwrap();
    assert!((p.typical_secs - 20.0).abs() < 2.0, "{}", p.typical_secs);
    // A copy between the same kind of drives is not judged by it.
    let copy = Route { dst: "C:\\".into(), dst_media: Media::Ssd, ..route };
    assert!(h.predict(&Query { route: copy, files: 40_000, bytes: 0, is_move: false }, 1_000_000).is_none());
}
