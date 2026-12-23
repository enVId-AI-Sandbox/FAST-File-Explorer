use super::*;

fn p(v: u8) -> Arc<AtomicU8> {
    Arc::new(AtomicU8::new(v))
}
fn f() -> Arc<AtomicBool> {
    Arc::new(AtomicBool::new(false))
}

#[test]
fn limiter_spaces_out_bytes_without_banking_credit() {
    let l = Limiter::new(1_000_000);
    assert_eq!(l.reserve(500_000), Duration::ZERO, "the first chunk goes at once");
    let w = l.reserve(500_000);
    assert!(w > Duration::from_millis(400) && w <= Duration::from_millis(500), "{w:?}");
    l.set_rate(0);
    assert_eq!(l.reserve(1 << 30), Duration::ZERO);
    let idle = Limiter::new(1_000);
    assert_eq!(idle.reserve(1), Duration::ZERO);
    std::thread::sleep(Duration::from_millis(20));
    assert_eq!(idle.reserve(1), Duration::ZERO, "time passed, so no wait, and no stored-up burst either");
}

#[test]
fn gate_runs_the_most_important_first() {
    let g = Gate::default();
    g.set_max(1);
    let (low, high, normal) = (p(LOW), p(HIGH), p(NORMAL));
    g.join(1, normal.clone(), f());
    assert!(g.try_enter(1));
    g.join(2, low.clone(), f());
    g.join(3, high.clone(), f());
    g.join(4, normal.clone(), f());
    assert!(!g.try_enter(2) && !g.try_enter(3), "one at a time");
    assert_eq!(g.ahead_of(2), 2);
    g.leave(1);
    assert!(!g.try_enter(2) && !g.try_enter(4), "the high one is first");
    assert!(g.try_enter(3));
    g.leave(3);
    assert!(!g.try_enter(2), "normal before low");
    assert!(g.try_enter(4));
    g.leave(4);
    // A priority changed while waiting counts at once.
    low.store(HIGH, Ordering::Relaxed);
    assert!(g.try_enter(2));
}

#[test]
fn gate_unlimited_start_now_and_withdraw() {
    let g = Gate::default();
    g.join(1, p(NORMAL), f());
    g.join(2, p(NORMAL), f());
    assert!(g.try_enter(1) && g.try_enter(2), "0 = no limit");
    g.set_max(1);
    let now = f();
    g.join(3, p(LOW), now.clone());
    assert!(!g.try_enter(3));
    now.store(true, Ordering::Relaxed);
    assert!(g.try_enter(3), "start now ignores the limit");
    g.join(4, p(NORMAL), f());
    g.withdraw(4);
    assert!(g.try_enter(4), "not waiting any more, nothing to hold");
}

fn hdd(names: &[&str]) -> Vec<String> {
    names.iter().map(|n| n.to_string()).collect()
}

#[test]
fn transfers_on_the_same_hard_disk_take_turns_but_others_run_together() {
    let g = Gate::default();
    g.join_on(1, p(NORMAL), f(), hdd(&["d:\\"]));
    assert!(g.try_enter(1));
    // Another copy on the same hard disk waits; one on an SSD, or on another hard disk, does not.
    g.join_on(2, p(NORMAL), f(), hdd(&["d:\\", "e:\\"]));
    g.join_on(3, p(NORMAL), f(), Vec::new());
    g.join_on(4, p(NORMAL), f(), hdd(&["f:\\"]));
    assert!(!g.try_enter(2));
    assert_eq!(g.waiting_for_disk(2).as_deref(), Some("d:\\"));
    assert!(g.try_enter(3) && g.try_enter(4));
    // Those that wait for the same disk keep their order.
    g.join_on(5, p(NORMAL), f(), hdd(&["d:\\"]));
    g.leave(1);
    assert!(!g.try_enter(5), "2 was first");
    assert!(g.try_enter(2));
    assert!(!g.try_enter(5), "2 is working on it now");
    g.leave(2);
    assert!(g.try_enter(5));
}

#[test]
fn the_same_hard_disk_can_be_shared_when_asked_for_or_when_started_by_hand() {
    let g = Gate::default();
    g.join_on(1, p(NORMAL), f(), hdd(&["d:\\"]));
    assert!(g.try_enter(1));
    let now = f();
    g.join_on(2, p(NORMAL), now.clone(), hdd(&["d:\\"]));
    assert!(!g.try_enter(2));
    now.store(true, Ordering::Relaxed);
    assert!(g.try_enter(2), "start now does not wait for the disk");
    g.set_disk_turns(false);
    g.join_on(3, p(NORMAL), f(), hdd(&["d:\\"]));
    assert!(g.try_enter(3), "turned off: they work together");
    assert_eq!(g.waiting_for_disk(3), None);
}

#[test]
fn a_disk_wait_does_not_hold_up_a_transfer_that_could_go_with_a_limit_of_one_more() {
    let g = Gate::default();
    g.set_max(2);
    g.join_on(1, p(NORMAL), f(), hdd(&["d:\\"]));
    assert!(g.try_enter(1));
    g.join_on(2, p(NORMAL), f(), hdd(&["d:\\"])); // held back by the disk
    g.join_on(3, p(NORMAL), f(), Vec::new()); // free, and there is room
    assert!(!g.try_enter(2));
    assert!(g.try_enter(3), "the one behind it is not stuck behind a disk wait");
}

#[test]
fn window_budget_enforces_rolling_cap_and_expires_old_usage() {
    let b = WindowBudget::default();
    let t0 = Instant::now();
    b.configure(1_000, 60, true);
    assert_eq!(b.reserve_at(600, t0), WindowDecision::Allow);
    assert_eq!(b.reserve_at(400, t0 + Duration::from_secs(10)), WindowDecision::Allow);
    assert_eq!(b.reserve_at(100, t0 + Duration::from_secs(20)), WindowDecision::Exhausted);

    let snap = b.snapshot_at(t0 + Duration::from_secs(20));
    assert_eq!(snap.used_bytes, 1_000);
    assert_eq!(snap.remaining_bytes, 0);

    // Once the first 600-byte bucket ages out after 60 seconds, capacity frees up.
    assert_eq!(b.reserve_at(500, t0 + Duration::from_secs(61)), WindowDecision::Allow);
    assert_eq!(b.snapshot_at(t0 + Duration::from_secs(61)).used_bytes, 900);

    // Pace mode returns a Wait duration rather than Exhausted.
    b.configure(1_000, 60, false);
    match b.reserve_at(200, t0 + Duration::from_secs(62)) {
        WindowDecision::Wait(d) => assert!(d >= Duration::from_secs(8) && d <= Duration::from_secs(9), "{d:?}"),
        other => panic!("expected Wait, got {other:?}"),
    }

    b.reset();
    assert_eq!(b.snapshot_at(t0 + Duration::from_secs(62)).used_bytes, 0);
}

#[test]
fn background_read_limiter_tracks_and_reserves_bytes() {
    let l = Limiter::new(10_000);
    assert_eq!(l.reserve(5_000), Duration::ZERO);
    let wait = l.reserve(5_000);
    assert!(wait > Duration::from_millis(400) && wait <= Duration::from_millis(500), "{wait:?}");
}
