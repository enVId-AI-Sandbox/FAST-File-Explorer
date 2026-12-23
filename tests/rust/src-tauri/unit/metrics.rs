use super::*;

#[test]
fn saves_and_appends_metrics_logs_in_chosen_folder() {
    let dir = tempfile::tempdir().unwrap();
    let path = save_metrics_file_sync(&dir.path().to_string_lossy(), "session.jsonl", "{\"a\":1}\n", true).unwrap();
    save_metrics_file_sync(&dir.path().to_string_lossy(), "../session.jsonl", "{\"a\":2}\n", true).unwrap();
    let body = std::fs::read_to_string(&path).unwrap();
    assert!(body.contains("{\"a\":1}"));
    assert!(body.contains("{\"a\":2}"));
    assert_eq!(Path::new(&path).parent().unwrap(), dir.path());
}

#[cfg(not(any(target_os = "android", target_os = "ios")))]
#[test]
fn sampler_only_tracks_current_process_and_clears_on_close() {
    set_active("test-mem", true);
    {
        let mut g = sampler().lock();
        let hw = sample_hardware(&mut g, Instant::now(), 0.1).unwrap();
        #[cfg(unix)]
        assert_eq!(g.hw.sys.as_ref().unwrap().processes().len(), 1);
        assert!(hw.app_memory_bytes > 0);
        assert!(hw.app_memory_bytes < 150 * 1024 * 1024, "unexpectedly high test process RSS: {}", hw.app_memory_bytes);
    }
    set_active("test-mem", false);
    #[cfg(windows)]
    assert!(sampler().lock().hw.win.is_none());
    #[cfg(unix)]
    assert!(sampler().lock().hw.sys.is_none());
}

#[test]
fn run_helper_routes_admin_metrics_flag_and_writes_json() {
    let dir = tempfile::tempdir().unwrap();
    let out = dir.path().join("admin-test.json");
    let code = crate::run_helper(&[
        "fast-file-explorer".into(),
        "--admin-metrics".into(),
        out.to_string_lossy().into_owned(),
    ]);
    assert_eq!(code, 0);
    let raw = std::fs::read_to_string(&out).unwrap();
    let parsed: PrivilegedMetrics = serde_json::from_str(&raw).unwrap();
    assert!(parsed.collected_at_ms > 0);
}

#[test]
fn metrics_file_sync_rejects_empty_and_dot_filenames_and_flattens_traversal() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path().to_string_lossy().into_owned();
    for bad in ["", ".", "..", "///"] {
        assert!(
            save_metrics_file_sync(&root, bad, "x", false).is_err(),
            "must reject invalid metrics filename {bad:?}"
        );
    }
    let saved = save_metrics_file_sync(&root, "../../../outside/report.jsonl", "line1\n", false).unwrap();
    assert_eq!(Path::new(&saved).parent().unwrap(), dir.path());
    assert_eq!(std::fs::read_to_string(&saved).unwrap(), "line1\n");
}
