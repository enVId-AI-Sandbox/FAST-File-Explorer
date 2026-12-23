use super::*;
use crate::index::{tests::sample_tree, ScanOptions};

fn names(hits: &[Hit]) -> Vec<&str> {
    hits.iter().map(|h| h.name.as_str()).collect()
}

#[test]
fn parses_query_syntax() {
    let q = Query::parse("Report *.PDF ext:.pdf type:file size:>1.5kb size:<1gb");
    assert_eq!(q.terms, vec!["report"]);
    assert_eq!(q.globs, vec!["*.pdf"]);
    assert_eq!(q.ext.as_deref(), Some("pdf"));
    assert_eq!(q.want_dir, Some(false));
    assert_eq!(q.min_size, Some(1536));
    assert_eq!(q.max_size, Some(1 << 30));
    assert!(Query::parse("   ").is_empty());
}

#[test]
fn glob_matching() {
    assert!(glob_match(b"*.pdf", b"q1-report.pdf"));
    assert!(glob_match(b"q?-*", b"q1-report.pdf"));
    assert!(!glob_match(b"*.pdf", b"readme.md"));
    assert!(glob_match(b"*", b""));
    assert!(!glob_match(b"?", b""));
    assert!(glob_match(b"a*b*c", b"aXXbYYc"));
}

#[test]
fn substring_search_is_case_insensitive_and_ranked() {
    let d = sample_tree();
    let idx = Index::scan(&[d.path().to_path_buf()], &ScanOptions::default());
    let hits = idx.search(&Query::parse("REPORT"), None, true, 50);
    // "reports" (prefix) outranks "q1-report.pdf" (word start).
    assert_eq!(names(&hits), vec!["reports", "Q1-Report.pdf", "q2-report.pdf"]);
    assert!(hits[1].path.ends_with("Q1-Report.pdf"));
}

#[test]
fn filters_and_scope() {
    let d = sample_tree();
    let idx = Index::scan(&[d.path().to_path_buf()], &ScanOptions::default());
    assert_eq!(names(&idx.search(&Query::parse("ext:jpg"), None, true, 50)), vec!["Beach.JPG"]);
    assert_eq!(idx.search(&Query::parse("type:folder"), None, true, 50).len(), 3);
    assert_eq!(names(&idx.search(&Query::parse("size:>4kb type:file"), None, true, 50)).len(), 2);
    assert_eq!(idx.search(&Query::parse("report q2"), None, true, 50).len(), 1);
    let scope = d.path().join("photos");
    assert!(idx.search(&Query::parse("report"), Some(&scope), true, 50).is_empty());
    assert_eq!(idx.search(&Query::parse("*"), Some(&scope), true, 50).len(), 1);
    assert_eq!(idx.search(&Query::parse("e"), None, true, 2).len(), 2);
}

#[test]
fn live_search_streams_matches_and_respects_cancel() {
    let d = sample_tree();
    let cancel = std::sync::atomic::AtomicBool::new(false);
    let opts = LiveOptions { threads: 2, include_hidden: true, cancel: &cancel, skip: vec![] };
    let mut got: Vec<Hit> = Vec::new();
    let mut batches = 0;
    let seen = live_search(d.path(), &Query::parse("REPORT"), &opts, |hits, _| {
        if !hits.is_empty() {
            batches += 1;
        }
        got.extend(hits);
    });
    let mut names: Vec<_> = got.iter().map(|h| h.name.clone()).collect();
    names.sort();
    assert_eq!(names, vec!["Q1-Report.pdf", "q2-report.pdf", "reports"]);
    assert!(batches >= 1);
    assert_eq!(seen, 8); // everything under the root
    // Filters work the same as in the index.
    let mut pdfs = Vec::new();
    live_search(d.path(), &Query::parse("ext:pdf size:>4000"), &opts, |h, _| pdfs.extend(h));
    assert_eq!(pdfs.len(), 1);
    assert_eq!(pdfs[0].name, "q2-report.pdf");
    // A cancelled search stops at once.
    cancel.store(true, std::sync::atomic::Ordering::Relaxed);
    assert_eq!(live_search(d.path(), &Query::parse("report"), &opts, |_, _| panic!("no results after cancel")), 0);
}

#[test]
fn fastidx2_disk_search_matches_ram_search() {
    let d = sample_tree();
    let store = tempfile::tempdir().unwrap();
    let file = store.path().join("idx.bin");
    let idx = Index::scan(&[d.path().to_path_buf()], &ScanOptions::default());
    idx.save(&file).unwrap();

    let cancel = std::sync::atomic::AtomicBool::new(false);
    let q1 = Query::parse("REPORT");
    let (disk_hits, n, covered) = Index::search_disk(&file, &q1, None, true, 50, &cancel).unwrap();
    assert!(covered);
    assert_eq!(n, idx.len());
    assert_eq!(names(&disk_hits), names(&idx.search(&q1, None, true, 50)));

    let q2 = Query::parse("ext:pdf size:>4000");
    let (disk_ext, _, _) = Index::search_disk(&file, &q2, None, true, 50, &cancel).unwrap();
    assert_eq!(names(&disk_ext), vec!["q2-report.pdf"]);

    let scope = d.path().join("photos");
    let (scoped, _, cov_scope) = Index::search_disk(&file, &Query::parse("*.JPG"), Some(&scope), true, 50, &cancel).unwrap();
    assert!(cov_scope);
    assert_eq!(names(&scoped), vec!["Beach.JPG"]);

    let q_single = Query::parse("e");
    let (disk_single, _, _) = Index::search_disk(&file, &q_single, None, true, 3, &cancel).unwrap();
    assert_eq!(names(&disk_single), names(&idx.search(&q_single, None, true, 3)));
}

#[test]
fn pathological_globs_edge_sizes_and_unicode_ranking_stay_fast_and_safe() {
    // Adversarial multi-wildcard pattern must finish in linear/polynomial sub-ms time (zero ReDoS).
    let haystack = vec![b'a'; 512];
    let mut pat = b"a*a*a*a*a*a*a*a*".to_vec();
    pat.push(b'b');
    crate::test_strict::strict_budget_ms("search.anti_redos_glob", 20, || {
        for _ in 0..500 {
            assert!(!glob_match(&pat, &haystack));
        }
    });

    // parse_size & query edge cases never panic on malformed or overflowing inputs.
    assert_eq!(parse_size(""), None);
    assert_eq!(parse_size("..."), None);
    assert_eq!(parse_size("12xb"), None);
    let _ = crate::test_strict::strict_no_panic("search.huge_size", || parse_size("999999999999999999999tb"));

    let q = crate::test_strict::strict_no_panic("search.unicode_query", || {
        Query::parse("résumé size:>bad type:invalid")
    });
    assert_eq!(q.terms, vec!["résumé"]);
    assert_eq!(q.want_dir, None);
    assert_eq!(q.min_size, None);
}
