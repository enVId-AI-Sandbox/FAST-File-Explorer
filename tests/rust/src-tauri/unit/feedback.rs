use super::*;

#[test]
fn cooldown_enforces_one_per_day() {
    assert_eq!(cooldown_check(None, 10_000), (true, None));
    assert_eq!(cooldown_check(Some(10_000), 10_000 + 3600), (false, Some(10_000 + COOLDOWN_SECS)));
    assert_eq!(cooldown_check(Some(10_000), 10_000 + COOLDOWN_SECS), (true, None));
}

#[test]
fn payload_includes_only_non_excluded_metrics_when_opted_in() {
    let metrics = vec![
        TelemetryMetric { id: "appVersion".into(), label: "App".into(), value: "40.0".into() },
        TelemetryMetric { id: "cpu".into(), label: "CPU".into(), value: "Ryzen".into() },
        TelemetryMetric { id: "memory".into(), label: "Memory".into(), value: "32 GB".into() },
    ];
    let without = format_feature_payload("Add S3 sync", false, &metrics, &[]);
    assert!(!without.contains("Optional System Metrics"));

    let filtered = format_feature_payload("Add S3 sync", true, &metrics, &["cpu".into()]);
    assert!(filtered.contains("App: 40.0"));
    assert!(!filtered.contains("Ryzen"));
    assert!(filtered.contains("Memory: 32 GB"));
}
