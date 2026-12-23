use super::*;
use crate::index::{tests::sample_tree, ScanOptions};

#[test]
fn builds_sorted_tree_and_largest_list() {
    let d = sample_tree();
    let idx = Index::scan(&[d.path().to_path_buf()], &ScanOptions::default());
    let a = analyze(&idx, 0, &TreeOptions { min_fraction: 0.0, ..Default::default() });
    assert_eq!(a.total_bytes, 28110);
    assert_eq!(a.file_count, 5);
    assert_eq!(a.tree.size, 28110);
    let names: Vec<&str> = a.tree.children.iter().map(|c| c.name.as_str()).collect();
    assert_eq!(names, vec!["photos", "docs", "notes.txt"]);
    // Every folder's size equals the sum of its children.
    fn check(n: &SizeNode) {
        if n.is_dir && !n.children.is_empty() {
            assert_eq!(n.size, n.children.iter().map(|c| c.size).sum::<u64>());
            n.children.iter().for_each(check);
        }
    }
    check(&a.tree);
    assert_eq!(a.largest[0].name, "Beach.JPG");
    assert_eq!(a.largest.len(), 5);
}

#[test]
fn prunes_small_and_excess_children_into_other() {
    let d = sample_tree();
    let idx = Index::scan(&[d.path().to_path_buf()], &ScanOptions::default());
    let a = analyze(&idx, 0, &TreeOptions { max_children: 1, max_depth: 1, min_fraction: 0.0, largest_files: 2 });
    assert_eq!(a.tree.children.len(), 2);
    assert_eq!(a.tree.children[1].name, "(other)");
    assert_eq!(a.tree.children[1].size, 8110);
    assert!(a.tree.children[0].children.is_empty());
    assert_eq!(a.largest.len(), 2);
}

#[test]
fn handles_zero_byte_trees_extreme_bounds_and_analyzes_1k_files_fast() {
    let empty = tempfile::tempdir().unwrap();
    let e_idx = Index::scan(&[empty.path().to_path_buf()], &ScanOptions::default());
    let zero = analyze(&e_idx, 0, &TreeOptions { max_depth: 0, max_children: 0, min_fraction: 1.0, largest_files: 0 });
    assert_eq!(zero.total_bytes, 0);
    assert!(zero.tree.children.is_empty());
    assert!(zero.largest.is_empty());

    let big = tempfile::tempdir().unwrap();
    for f in 0..20 {
        let sub = big.path().join(format!("dir_{f:02}"));
        std::fs::create_dir_all(&sub).unwrap();
        for j in 0..50 {
            std::fs::write(sub.join(format!("item_{j:02}.bin")), b"123456").unwrap();
        }
    }
    let idx = Index::scan(&[big.path().to_path_buf()], &ScanOptions { threads: 2, ..Default::default() });
    let analyzed = crate::test_strict::strict_budget_ms("treemap.analyze_1k", 80, || {
        analyze(&idx, 0, &TreeOptions::default())
    });
    assert_eq!(analyzed.file_count, 1_000);
    assert_eq!(analyzed.total_bytes, 6_000);
}
