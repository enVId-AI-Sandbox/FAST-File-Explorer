use super::EtaTracker;

#[test]
fn steady_estimate_becomes_trusted() {
    let mut t = EtaTracker::default();
    let mut conf = 0.0;
    for i in 0..60 {
        let copying = i as f64 * 0.1;
        (_, conf) = t.update(Some(60.0 - copying), 0.1, copying / 66.0, copying);
    }
    assert!(conf >= 0.85, "{conf}");
}

#[test]
fn jumpy_estimate_stays_untrusted() {
    let mut t = EtaTracker::default();
    let mut conf = 1.0;
    for i in 0..60 {
        let copying = i as f64 * 0.1;
        let raw = if i % 2 == 0 { 20.0 } else { 90.0 };
        (_, conf) = t.update(Some(raw), 0.1, 0.01, copying);
    }
    assert!(conf < 0.5, "{conf}");
}

#[test]
fn a_big_head_start_settles_fast() {
    let mut t = EtaTracker::default();
    let mut conf = 0.0;
    for i in 0..12 {
        let copying = i as f64 * 0.1;
        (_, conf) = t.update(Some(30.0 - copying), 0.1, 0.5, copying);
    }
    assert!(conf >= 0.85, "{conf}");
}

#[test]
fn smoothing_counts_down() {
    let mut t = EtaTracker::default();
    let (a, _) = t.update(Some(30.0), 0.1, 0.0, 0.0);
    let (b, _) = t.update(Some(40.0), 0.1, 0.0, 0.1);
    assert!(b.unwrap() < 40.0 && b.unwrap() > a.unwrap() - 0.1);
}
