use super::*;

pub fn sample_tree() -> tempfile::TempDir {
    let d = tempfile::tempdir().unwrap();
    let p = d.path();
    fs::create_dir_all(p.join("docs/reports")).unwrap();
    fs::create_dir_all(p.join("photos")).unwrap();
    fs::write(p.join("docs/readme.md"), vec![0u8; 100]).unwrap();
    fs::write(p.join("docs/reports/Q1-Report.pdf"), vec![0u8; 3000]).unwrap();
    fs::write(p.join("docs/reports/q2-report.pdf"), vec![0u8; 5000]).unwrap();
    fs::write(p.join("photos/Beach.JPG"), vec![0u8; 20000]).unwrap();
    fs::write(p.join("notes.txt"), vec![0u8; 10]).unwrap();
    d
}

#[test]
fn scan_builds_preorder_tree_with_paths() {
    let d = sample_tree();
    let progress = AtomicUsize::new(0);
    let progress_bytes = std::sync::atomic::AtomicU64::new(0);
    let idx = Index::scan(
        &[d.path().to_path_buf()],
        &ScanOptions { progress: Some(&progress), progress_bytes: Some(&progress_bytes), ..Default::default() },
    );
    assert_eq!(idx.len(), 9); // root + 3 dirs + 5 files
    assert_eq!(progress.load(Ordering::Relaxed), 8); // 3 dirs + 5 files below root
    assert!(progress_bytes.load(Ordering::Relaxed) > 256);
    assert!(!idx.truncated);
    for (i, n) in idx.nodes.iter().enumerate() {
        assert!(n.parent == NO_PARENT || (n.parent as usize) < i);
    }
    let id = idx.find_path(&d.path().join("docs/reports/q2-report.pdf")).unwrap();
    assert_eq!(idx.node(id).size, 5000);
    assert_eq!(idx.path_of(id), d.path().join("docs/reports/q2-report.pdf"));
    assert!(idx.find_path(&d.path().join("nope")).is_none());
}

/// The refreshed index must be indistinguishable from scanning again.
fn same_as_fresh_scan(refreshed: &Index, root: &Path) {
    let fresh = Index::scan(&[root.to_path_buf()], &ScanOptions { threads: 1, ..Default::default() });
    let listing = |i: &Index| {
        let mut v: Vec<(String, u64, bool)> = (0..i.len() as u32).map(|id| (i.path_of(id).to_string_lossy().into_owned(), i.node(id).size, i.node(id).is_dir())).collect();
        v.sort();
        v
    };
    assert_eq!(listing(refreshed), listing(&fresh));
    for (i, n) in refreshed.nodes.iter().enumerate() {
        assert!(n.parent == NO_PARENT || (n.parent as usize) < i, "parents come first");
    }
    // The arenas must stay in node order for search to map matches back.
    let offs: Vec<u32> = refreshed.nodes.iter().map(|n| n.lower_off).collect();
    assert!(offs.windows(2).all(|w| w[0] < w[1]));
    // And lookups by lower-case offset must land on the right node.
    for id in 0..refreshed.len() as u32 {
        let off = refreshed.node(id).lower_off as usize;
        assert_eq!(refreshed.node_at_lower_offset(off), id);
        assert_eq!(refreshed.lower_name(id), refreshed.name(id).to_lowercase().as_bytes());
    }
}

#[test]
fn refreshing_a_folder_matches_a_fresh_scan() {
    let d = sample_tree();
    let p = d.path();
    let idx = Index::scan(&[p.to_path_buf()], &ScanOptions { threads: 1, ..Default::default() });

    // New file, new folder with content, a removed file and a removed folder.
    fs::write(p.join("docs/new-file.txt"), b"12345").unwrap();
    fs::create_dir_all(p.join("docs/Fresh/inner")).unwrap();
    fs::write(p.join("docs/Fresh/inner/deep.txt"), b"x").unwrap();
    fs::remove_file(p.join("docs/readme.md")).unwrap();
    let once = idx.refreshed_dir(&p.join("docs"), &[]).unwrap();
    same_as_fresh_scan(&once, p);
    assert!(once.find_path(&p.join("docs/Fresh/inner/deep.txt")).is_some());
    assert!(once.find_path(&p.join("docs/readme.md")).is_none());
    // The subfolder that did not change was kept, with its files.
    assert!(once.find_path(&p.join("docs/reports/q2-report.pdf")).is_some());

    fs::remove_dir_all(p.join("docs/reports")).unwrap();
    let twice = once.refreshed_dir(&p.join("docs"), &[]).unwrap();
    same_as_fresh_scan(&twice, p);
    assert!(twice.find_path(&p.join("docs/reports")).is_none());
}

#[test]
fn refreshing_the_root_the_last_folder_and_an_empty_folder_work() {
    let d = sample_tree();
    let p = d.path();
    let idx = Index::scan(&[p.to_path_buf()], &ScanOptions { threads: 1, ..Default::default() });
    fs::write(p.join("zzz.txt"), b"z").unwrap();
    let a = idx.refreshed_dir(p, &[]).unwrap();
    same_as_fresh_scan(&a, p);
    // `photos` sorts after `docs`, so changes there shift nothing after it but the tail.
    fs::write(p.join("photos/more.jpg"), b"jj").unwrap();
    let b = a.refreshed_dir(&p.join("photos"), &[]).unwrap();
    same_as_fresh_scan(&b, p);
    fs::create_dir(p.join("emptydir")).unwrap();
    let c = b.refreshed_dir(p, &[]).unwrap();
    fs::write(p.join("emptydir/now-full.txt"), b"1").unwrap();
    let d2 = c.refreshed_dir(&p.join("emptydir"), &[]).unwrap();
    same_as_fresh_scan(&d2, p);
}

#[test]
fn many_random_changes_always_match_a_fresh_scan() {
    // A small deterministic generator, so a failure can be reproduced.
    let mut state = 0x2545_F491_4F6C_DD1Du64;
    let mut next = move |n: usize| {
        state ^= state << 13;
        state ^= state >> 7;
        state ^= state << 17;
        (state % n as u64) as usize
    };
    let d = sample_tree();
    let p = d.path();
    let mut idx = Index::scan(&[p.to_path_buf()], &ScanOptions { threads: 1, ..Default::default() });
    let mut dirs: Vec<PathBuf> = vec![p.to_path_buf(), p.join("docs"), p.join("docs/reports"), p.join("photos")];
    for step in 0..120 {
        let dir = dirs[next(dirs.len())].clone();
        if !dir.is_dir() {
            dirs.retain(|d| d != &dir);
            continue;
        }
        match next(5) {
            0 | 1 => {
                let _ = fs::write(dir.join(format!("f{step}-{}.txt", next(9))), vec![1u8; next(500)]);
            }
            2 => {
                let sub = dir.join(format!("d{step}"));
                if fs::create_dir_all(sub.join("x")).is_ok() {
                    let _ = fs::write(sub.join("x/y.bin"), b"y");
                    dirs.push(sub);
                }
            }
            3 => {
                if let Some(e) = fs::read_dir(&dir).unwrap().filter_map(|e| e.ok()).find(|e| e.path().is_file()) {
                    let _ = fs::remove_file(e.path());
                }
            }
            _ => {
                if let Some(e) = fs::read_dir(&dir).unwrap().filter_map(|e| e.ok()).filter(|e| e.path().is_dir()).nth(next(2)) {
                    let gone = e.path();
                    let _ = fs::remove_dir_all(&gone);
                    dirs.retain(|d| !d.starts_with(&gone));
                }
            }
        }
        idx = idx.refreshed_dir(&dir, &[]).expect("the folder is indexed and exists");
        same_as_fresh_scan(&idx, p);
    }
}

#[test]
fn forgetting_a_folders_contents_matches_scanning_without_them() {
    let d = sample_tree();
    let p = d.path();
    let idx = Index::scan(&[p.to_path_buf()], &ScanOptions::default());
    let cut = idx.without_contents(&p.join("docs")).unwrap();
    let mut opts = ScanOptions { threads: 1, ..Default::default() };
    opts.skip.push(p.join("docs"));
    let expect = Index::scan(&[p.to_path_buf()], &opts);
    let listing = |i: &Index| {
        let mut v: Vec<(String, u64, bool)> = (0..i.len() as u32).map(|id| (i.path_of(id).to_string_lossy().into_owned(), i.node(id).size, i.node(id).is_dir())).collect();
        v.sort();
        v
    };
    assert_eq!(listing(&cut), listing(&expect));
    assert!(cut.find_path(&p.join("docs")).is_some(), "the folder itself stays listed");
    assert!(cut.find_path(&p.join("docs/readme.md")).is_none());
    assert!(cut.find_path(&p.join("photos/Beach.JPG")).is_some(), "other folders are untouched");
    for (i, n) in cut.nodes.iter().enumerate() {
        assert!(n.parent == NO_PARENT || (n.parent as usize) < i, "parents come first");
    }
    assert!(idx.without_contents(&p.join("notes.txt")).is_none(), "a file has no contents");
}

#[test]
fn refreshing_unknown_or_missing_folders_gives_nothing() {
    let d = sample_tree();
    let p = d.path();
    let idx = Index::scan(&[p.to_path_buf()], &ScanOptions::default());
    assert!(idx.refreshed_dir(&p.join("nope"), &[]).is_none());
    assert!(idx.refreshed_dir(&p.join("notes.txt"), &[]).is_none(), "a file is not a folder");
    fs::remove_dir_all(p.join("photos")).unwrap();
    assert!(idx.refreshed_dir(&p.join("photos"), &[]).is_none(), "gone from disk");
}

#[test]
fn search_finds_files_added_by_a_refresh() {
    use crate::search::Query;
    let d = sample_tree();
    let p = d.path();
    let idx = Index::scan(&[p.to_path_buf()], &ScanOptions::default());
    fs::write(p.join("photos/Sunset-Photo.png"), b"p").unwrap();
    let idx = idx.refreshed_dir(&p.join("photos"), &[]).unwrap();
    let hits = idx.search(&Query::parse("sunset"), None, true, 10);
    assert_eq!(hits.len(), 1);
    assert_eq!(std::path::Path::new(&hits[0].path), p.join("photos/Sunset-Photo.png"));
    // Older entries are still found, and by the right path.
    let hits = idx.search(&Query::parse("q2-report"), None, true, 10);
    assert_eq!(std::path::Path::new(&hits[0].path), p.join("docs/reports/q2-report.pdf"));
}

#[test]
fn subtree_sizes_aggregate() {
    let d = sample_tree();
    let idx = Index::scan(&[d.path().to_path_buf()], &ScanOptions::default());
    let sizes = idx.subtree_sizes();
    assert_eq!(sizes[idx.roots[0] as usize], 28110);
    let docs = idx.find_path(&d.path().join("docs")).unwrap();
    assert_eq!(sizes[docs as usize], 8100);
    let end = idx.subtree_end(docs);
    assert_eq!(end - docs, 5); // docs, readme, reports, 2 pdfs
}

#[test]
fn save_load_roundtrip_and_entry_cap() {
    let d = sample_tree();
    let idx = Index::scan(&[d.path().to_path_buf()], &ScanOptions::default());
    let f = d.path().join("cache/index.bin");
    idx.save(&f).unwrap();
    let back = Index::load(&f).unwrap();
    assert_eq!(back.len(), idx.len());
    assert_eq!(back.path_of(5), idx.path_of(5));

    let capped = Index::scan(
        &[d.path().to_path_buf()],
        &ScanOptions { max_entries: 2, threads: 1, ..Default::default() },
    );
    assert!(capped.truncated);
    assert!(capped.len() < 10);
}

#[test]
fn direct_children_lists_immediate_items_only() {
    let d = sample_tree();
    let p = d.path();
    let idx = Index::scan(&[p.to_path_buf()], &ScanOptions { threads: 1, ..Default::default() });
    let children = idx.direct_children(&p.join("docs"), true).unwrap();
    let names: Vec<&str> = children.iter().map(|c| c.name.as_str()).collect();
    assert_eq!(names.len(), 2);
    assert!(names.contains(&"readme.md"));
    assert!(names.contains(&"reports"));
    assert!(idx.direct_children(&p.join("notes.txt"), true).is_none());
}

#[test]
fn shallow_keeps_only_nodes_within_max_depth() {
    let d = sample_tree();
    let p = d.path();
    let idx = Index::scan(&[p.to_path_buf()], &ScanOptions { threads: 1, ..Default::default() });

    let s0 = idx.shallow(0);
    assert_eq!(s0.len(), 1);
    assert!(s0.find_path(p).is_some());
    assert!(s0.find_path(&p.join("docs")).is_none());

    let s1 = idx.shallow(1);
    assert_eq!(s1.len(), 4); // root + docs + photos + notes.txt
    assert!(s1.find_path(&p.join("docs")).is_some());
    assert!(s1.find_path(&p.join("notes.txt")).is_some());
    assert!(s1.find_path(&p.join("docs/readme.md")).is_none());
    // Root's direct children at depth 0 < 1 are complete, while frontier folder `docs` at depth 1 >= 1 returns None.
    assert_eq!(s1.direct_children(p, true).unwrap().len(), 3);
    assert!(s1.direct_children(&p.join("docs"), true).is_none());

    let s2 = idx.shallow(2);
    assert!(s2.find_path(&p.join("docs/readme.md")).is_some());
    assert!(s2.find_path(&p.join("docs/reports")).is_some());
    assert!(s2.find_path(&p.join("docs/reports/q2-report.pdf")).is_none());
    same_as_shallow_offsets(&s2);
}

fn same_as_shallow_offsets(idx: &Index) {
    for id in 0..idx.len() as u32 {
        let off = idx.node(id).lower_off as usize;
        assert_eq!(idx.node_at_lower_offset(off), id);
    }
}

#[test]
fn disk_index_reader_paged_names_and_cancel() {
    let d = sample_tree();
    let p = d.path();
    let idx = Index::scan(&[p.to_path_buf()], &ScanOptions { threads: 1, ..Default::default() });
    let f = p.join("paged.fastidx2");
    idx.save(&f).unwrap();
    let mut reader = DiskIndexReader::open(&f).unwrap().unwrap();
    assert!(reader.find_path_cancel_with(&p.join("docs/reports"), None, None).is_some());
    let cancel = AtomicBool::new(true);
    assert!(reader.find_path_cancel_with(&p.join("docs/reports"), Some(&cancel), None).is_none());
}

#[test]
fn corrupt_fastidx2_headers_never_panic_and_utf8_search_hits_strict_latency_budget() {
    let d = tempfile::tempdir().unwrap();
    let bad = d.path().join("corrupt.fastidx2");

    // 1. Truncated FASTIDX2 header and invalid UTF-8 / truncated payloads must return Err, never panic.
    for payload in [
        b"FASTIDX2\x00\x01".as_slice(),
        b"NOTMAGIC_AND_NOT_BINCODE_PAYLOAD".as_slice(),
        b"".as_slice(),
    ] {
        fs::write(&bad, payload).unwrap();
        let loaded = crate::test_strict::strict_no_panic("index.load_corrupt", || Index::load(&bad).map(|idx| idx.len()));
        let _ = crate::test_strict::strict_err("index.corrupt_err", loaded);
    }

    // Valid FASTIDX2 header pointing at truncated / invalid UTF-8 names bytes must fail safely.
    let mut bad_utf8 = Vec::new();
    bad_utf8.extend_from_slice(FASTIDX_MAGIC);
    bad_utf8.extend_from_slice(&0i64.to_le_bytes()); // built_at
    bad_utf8.push(0); // truncated
    bad_utf8.extend_from_slice(&1u32.to_le_bytes()); // roots_len
    bad_utf8.extend_from_slice(&1u64.to_le_bytes()); // nodes_len
    bad_utf8.extend_from_slice(&3u64.to_le_bytes()); // names_len
    bad_utf8.extend_from_slice(&3u64.to_le_bytes()); // lower_len
    bad_utf8.extend_from_slice(&0u32.to_le_bytes()); // root id
    bad_utf8.extend_from_slice(b"abc"); // lower
    bad_utf8.extend_from_slice(&[0xff, 0xfe, 0xfd]); // invalid UTF-8
    bad_utf8.extend_from_slice(&[0u8; DISK_NODE_BYTES]);
    fs::write(&bad, bad_utf8).unwrap();
    let _ = crate::test_strict::strict_err("index.bad_utf8_err", Index::load(&bad).map(|idx| idx.len()));

    // 2. Scan 600 Unicode + nested files and run 50 searches within tight latency ceiling.
    let root = d.path().join("corpus");
    for b in 0..20 {
        let sub = root.join(format!("branch_{b:02}_résumé"));
        fs::create_dir_all(&sub).unwrap();
        for j in 0..30 {
            fs::write(sub.join(format!("note_{j:02}_日.txt")), b"hi").unwrap();
        }
    }
    let idx = Index::scan(&[root], &ScanOptions { threads: 2, ..Default::default() });
    assert!(idx.len() >= 620);
    crate::test_strict::strict_budget_ms("index.50_searches", 120, || {
        let q = crate::search::Query::parse("résumé");
        let q_ext = crate::search::Query::parse("note_15 ext:txt");
        for _ in 0..25 {
            assert_eq!(idx.search(&q, None, true, 50).len(), 20);
            assert_eq!(idx.search(&q_ext, None, true, 50).len(), 20);
        }
    });
}
