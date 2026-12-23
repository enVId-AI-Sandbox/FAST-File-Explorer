use super::*;

static TURN: Mutex<()> = Mutex::new(());

#[test]
fn skips_recording_when_inactive_and_records_when_active() {
    let _lock = TURN.lock().unwrap_or_else(|e| e.into_inner());
    set_active(false);
    assert!(begin("list_dir", || "should_not_eval").is_none());
    record_op("list_dir", "inactive", Duration::from_millis(25), true);
    assert!(snapshot().operations.is_empty());

    set_active(true);
    record_op("list_dir", "C:\\Work", Duration::from_millis(10), true);
    record_op("list_dir", "D:\\Slow", Duration::from_millis(50), false);
    let snap = snapshot();
    assert_eq!(snap.operations.len(), 1);
    let op = &snap.operations[0];
    assert_eq!(op.count, 2);
    assert_eq!(op.errors, 1);
    assert!(op.avg_ms >= 29.0 && op.avg_ms <= 31.0);
    assert!(op.expected_ms >= 20.0);
    assert_eq!(snap.recent.len(), 2);

    set_active(false);
    assert!(snapshot().operations.is_empty());
}

#[test]
fn concurrent_recording_respects_ring_caps_and_budget() {
    let _lock = TURN.lock().unwrap_or_else(|e| e.into_inner());
    set_active(true);
    reset();
    crate::test_strict::strict_concurrent("telemetry.concurrent_record", 6, |tid| {
        for i in 0..300u64 {
            record_op("stat_batch", "concurrent", Duration::from_micros(100 + i + tid as u64), i % 5 != 0);
            record_remote_io(1024, 512);
        }
    });
    let snap = snapshot();
    assert_eq!(snap.operations[0].count, 1800);
    assert!(snap.operations[0].samples_ms.len() <= MAX_OP_SAMPLES);
    assert!(snap.recent.len() <= MAX_RECENT_OPS);
    let (r, w) = remote_io_totals();
    assert_eq!(r, 1800 * 1024);
    assert_eq!(w, 1800 * 512);

    crate::test_strict::strict_budget_ms("telemetry.record_10k", 150, || {
        for i in 0..10_000u64 {
            record_op("dir_read", "fast", Duration::from_micros(i % 250), true);
        }
    });
    set_active(false);
}
