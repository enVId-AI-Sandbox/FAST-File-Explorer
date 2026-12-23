use super::*;
use crate::index::{tests::sample_tree, ScanOptions};

#[test]
fn forgets_a_drive_or_just_a_folders_contents() {
    let (a, b) = (sample_tree(), sample_tree());
    let set = IndexSet::default().with_part(part(&a)).with_part(part(&b));
    let total = set.len();
    // A whole drive goes.
    let (no_a, gone) = no_under(&set, a.path());
    assert_eq!(no_a.parts().len(), 1);
    assert_eq!(gone, total / 2);
    // A folder inside a drive loses its contents but stays listed.
    let (less, gone) = set.without_under(&b.path().join("docs"));
    assert!(gone > 0);
    assert!(less.covers(&b.path().join("docs")));
    assert!(less.search(&Query::parse("report"), Some(b.path()), true, 50).len() < 3);
    // Something nobody indexed changes nothing.
    let (same, gone) = set.without_under(Path::new("/nowhere/at/all"));
    assert_eq!((gone, same.len()), (0, total));
}
fn no_under(s: &IndexSet, p: &Path) -> (IndexSet, usize) {
    s.without_under(p)
}

fn part(d: &tempfile::TempDir) -> Arc<Index> {
    Arc::new(Index::scan(&[d.path().to_path_buf()], &ScanOptions::default()))
}

#[test]
fn searches_every_part_and_merges_by_relevance() {
    let (a, b) = (sample_tree(), sample_tree());
    let set = IndexSet::default().with_part(part(&a)).with_part(part(&b));
    assert_eq!(set.parts().len(), 2);
    let hits = set.search(&Query::parse("report"), None, true, 50);
    assert_eq!(hits.len(), 6); // 3 per drive
    assert!(hits.windows(2).all(|w| rank(&w[0], &w[1]) != std::cmp::Ordering::Greater));
    // A scope picks just its own drive.
    let scoped = set.search(&Query::parse("report"), Some(a.path()), true, 50);
    assert_eq!(scoped.len(), 3);
    assert!(scoped.iter().all(|h| h.path.starts_with(a.path().to_str().unwrap())));
}

#[test]
fn replacing_a_part_does_not_duplicate_it_and_roots_can_go() {
    let a = sample_tree();
    let set = IndexSet::default().with_part(part(&a)).with_part(part(&a));
    assert_eq!(set.parts().len(), 1);
    assert!(set.covers(&a.path().join("docs")));
    assert!(set.folder_stats(&a.path().join("docs")).is_some());
    assert!(set.direct_children(&a.path().join("docs"), true).is_some());
    // Shallow(1) sets must return None rather than empty/0-byte partial stats for frontier directories.
    let shallow_set = set.shallow(1);
    assert!(shallow_set.folder_stats(&a.path().join("docs")).is_none());
    assert!(shallow_set.direct_children(&a.path().join("docs"), true).is_none());
    assert!(!set.covers(&a.path().join("missing")));
    assert!(set.has_root_for(&a.path().join("missing")));
    assert!(set.retain_roots(&[]).is_empty());
}

#[test]
fn concurrent_rwlock_swaps_and_parallel_searches_meet_latency_budget() {
    let (a, b) = (sample_tree(), sample_tree());
    let lock = Arc::new(parking_lot::RwLock::new(Arc::new(
        IndexSet::default().with_part(part(&a)).with_part(part(&b)),
    )));
    let q = Query::parse("report");

    crate::test_strict::strict_budget_ms("indexset.concurrent_search_and_swap", 350, || {
        let l2 = lock.clone();
        let q2 = q.clone();
        let pa = a.path().to_path_buf();
        crate::test_strict::strict_concurrent("indexset.workers", 6, move |tid| {
            for step in 0..20 {
                if tid == 0 && step % 5 == 0 {
                    let next = Arc::new((*l2.read()).with_part(Arc::new(Index::scan(std::slice::from_ref(&pa), &ScanOptions::default()))));
                    *l2.write() = next;
                } else {
                    let snap = l2.read().clone();
                    let hits = snap.search(&q2, None, true, 50);
                    assert_eq!(hits.len(), 6);
                    assert!(snap.folder_stats(&pa).is_some());
                }
            }
        });
    });
}
