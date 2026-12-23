use super::*;
use std::collections::HashSet;

#[test]
fn paths_layout_has_distinct_locations_and_cache_activity_handles_races_and_clock_rewind() {
    let p = Paths::new(Path::new("/cfg"), Path::new("/cache"));
    let all = vec![
        &p.settings, &p.session, &p.predictor, &p.open_defaults, &p.history,
        &p.sizes, &p.hardware, &p.locks, &p.usage, &p.scratch, &p.index,
        &p.thumbs, &p.folder_stats_cache, &p.folder_cache, &p.known_hosts, &p.servers, &p.ssh_logins,
        &p.remote_tmp, &p.tasks, &p.task_history, &p.task_state, &p.update_dir,
        &p.update_state, &p.terminal, &p.crash, &p.activity, &p.icon_packs,
    ];
    let unique: HashSet<_> = all.iter().collect();
    assert_eq!(unique.len(), all.len(), "Paths fields must never alias one another");

    let act = Arc::new(CacheActivity::default());
    // Unknown slots must never record or panic.
    act.mark("nonexistent-bucket", 500);
    assert!(!act.is_recent("nonexistent-bucket", 500, 1000));
    assert_eq!(act.write_count("nonexistent-bucket"), 0);

    // Concurrent marks across 6 threads never lose counts or panic.
    let handles: Vec<_> = (0..6)
        .map(|t| {
            let a = act.clone();
            std::thread::spawn(move || {
                for step in 1..=50u64 {
                    a.mark("index", t * 100 + step);
                }
            })
        })
        .collect();
    for h in handles {
        h.join().expect("cache activity worker must not panic");
    }
    assert_eq!(act.write_count("index"), 300);

    // Clock rewind (`now_ms < last_ms`) saturates cleanly without panicking.
    act.mark("sizes", 10_000);
    assert!(act.is_recent("sizes", 5_000, 100));
}
