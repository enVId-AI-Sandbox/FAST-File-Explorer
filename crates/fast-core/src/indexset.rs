//! One [`Index`] per drive, searched together.
//!
//! Each drive is scanned, saved and swapped in on its own, so search works on
//! the first drive the moment it finishes instead of waiting for the slowest
//! one, and refreshing one drive never rebuilds the others. Drives are
//! searched in parallel and their results merged by relevance.

use crate::index::Index;
use crate::search::{rank, Hit, Query};
use rayon::prelude::*;
use std::path::Path;
use std::sync::Arc;

#[derive(Default, Clone)]
pub struct IndexSet {
    parts: Vec<Arc<Index>>,
}

/// Stable identity of a part: the full path of its root.
fn key(i: &Index) -> String {
    i.roots.first().map(|&r| i.name(r).to_string()).unwrap_or_default()
}

impl IndexSet {
    pub fn parts(&self) -> &[Arc<Index>] {
        &self.parts
    }

    /// A new set with `part` added, or replacing the part for the same root.
    pub fn with_part(&self, part: Arc<Index>) -> IndexSet {
        let k = key(&part);
        let mut parts: Vec<Arc<Index>> = self.parts.iter().filter(|p| key(p) != k).cloned().collect();
        parts.push(part);
        parts.sort_by_key(|p| key(p));
        IndexSet { parts }
    }

    /// Keep only parts whose root is in `roots` (a drive that went away).
    pub fn retain_roots(&self, roots: &[String]) -> IndexSet {
        IndexSet { parts: self.parts.iter().filter(|p| roots.contains(&key(p))).cloned().collect() }
    }

    /// A set that no longer knows anything under `path`: drives inside it go
    /// away, and where it lies inside a drive the folder stays listed but its
    /// contents are dropped. Returns the new set and how many entries went.
    pub fn without_under(&self, path: &Path) -> (IndexSet, usize) {
        let rule = path.to_string_lossy().into_owned();
        let before = self.len();
        let mut parts = Vec::new();
        for p in &self.parts {
            if crate::cachepolicy::is_under(Path::new(&key(p)), &rule) {
                continue;
            }
            match p.covers(path).then(|| p.without_contents(path)).flatten() {
                Some(trimmed) => parts.push(Arc::new(trimmed)),
                None => parts.push(p.clone()),
            }
        }
        let set = IndexSet { parts };
        let gone = before.saturating_sub(set.len());
        (set, gone)
    }

    pub fn len(&self) -> usize {
        self.parts.iter().map(|p| p.len()).sum()
    }
    pub fn is_empty(&self) -> bool {
        self.parts.iter().all(|p| p.is_empty())
    }
    pub fn shallow(&self, max_depth: usize) -> IndexSet {
        IndexSet { parts: self.parts.iter().map(|p| Arc::new(p.shallow(max_depth))).collect() }
    }
    pub fn memory_bytes(&self) -> usize {
        self.parts.iter().map(|p| p.memory_bytes()).sum()
    }
    pub fn truncated(&self) -> bool {
        self.parts.iter().any(|p| p.truncated)
    }
    pub fn built_at(&self) -> i64 {
        self.parts.iter().map(|p| p.built_at).max().unwrap_or(0)
    }
    pub fn root_names(&self) -> Vec<String> {
        self.parts.iter().map(|p| key(p)).collect()
    }

    /// Whether the index holds this path (its drive is indexed and the folder was seen).
    pub fn covers(&self, path: &Path) -> bool {
        self.parts.iter().any(|p| p.covers(path) && p.find_path(path).is_some())
    }

    /// Whether some part's root contains `path`, even if the folder itself was not seen.
    pub fn has_root_for(&self, path: &Path) -> bool {
        self.parts.iter().any(|p| p.covers(path))
    }

    /// Number of indexed entries and estimated RAM bytes at or below `dir`.
    pub fn stats_under(&self, dir: &Path) -> (usize, u64) {
        let (mut items, mut bytes) = (0usize, 0u64);
        for part in self.parts.iter().filter(|p| p.covers(dir)) {
            if let Some(n) = part.count_under(dir) {
                items += n;
                let total = part.len().max(1);
                bytes += ((part.memory_bytes() as u128 * n as u128) / total as u128) as u64;
            }
        }
        (items, bytes)
    }

    /// Reconstruct immediate folder entries from whichever drive index covers `dir`.
    pub fn direct_children(&self, dir: &Path, show_hidden: bool) -> Option<Vec<crate::entry::FileEntry>> {
        self.parts.iter().filter(|p| p.covers(dir)).find_map(|p| p.direct_children(dir, show_hidden))
    }

    /// Compute full folder statistics (bytes, files, subfolders, breakdown by type, largest files)
    /// instantaneously from the in-memory index when `path` is fully indexed in RAM.
    /// Returns `None` for shallow or truncated RAM indexes so partial caches never report 0 B.
    pub fn folder_stats(&self, path: &Path) -> Option<crate::details::FolderStats> {
        for p in self.parts.iter().filter(|p| p.shallow_depth.is_none() && !p.truncated && p.covers(path)) {
            if let Some(id) = p.find_path(path) {
                if p.node(id).is_dir() {
                    return Some(crate::details::stats_from_index(p, id));
                }
            }
        }
        None
    }

    pub fn search(&self, q: &Query, scope: Option<&Path>, include_hidden: bool, limit: usize) -> Vec<Hit> {
        if q.is_empty() {
            return Vec::new();
        }
        if let Some(s) = scope {
            return match self.parts.iter().find(|p| p.covers(s) && p.find_path(s).is_some()) {
                Some(p) => p.search(q, Some(s), include_hidden, limit),
                None => Vec::new(),
            };
        }
        if self.parts.len() == 1 {
            return self.parts[0].search(q, None, include_hidden, limit);
        }
        let mut hits: Vec<Hit> = self.parts.par_iter().flat_map(|p| p.search(q, None, include_hidden, limit)).collect();
        hits.sort_by(rank);
        hits.truncate(limit);
        hits
    }
}

#[cfg(test)]
mod tests {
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
}
