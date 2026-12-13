//! Release-mode benchmark suite comparing cold listing, indexing, directory switch,
//! startup hydration, and zero-bloat FASTIDX2 disk search.

use fast_core::entry::{list_dir, list_dir_stdlib};
use fast_core::foldercache::{FolderCache, SourceKind};
use fast_core::index::{Index, ScanOptions};
use fast_core::search::Query;
use fast_core::settings::Settings;
use std::fs;
use std::sync::atomic::AtomicBool;
use std::sync::Arc;
use std::time::Instant;

fn ms(d: std::time::Duration) -> f64 {
    d.as_secs_f64() * 1000.0
}

fn main() {
    let tmp = tempfile::tempdir().expect("tempdir");
    let root = tmp.path();

    // Build realistic multi-folder benchmark tree (10,000 files across 100 folders + one 2,000-entry flat folder).
    let flat_dir = root.join("flat_2000");
    fs::create_dir_all(&flat_dir).unwrap();
    for i in 0..2000 {
        fs::write(flat_dir.join(format!("document_{i:04}.txt")), b"fast").unwrap();
    }
    let tree = root.join("tree_10k");
    for d in 0..100 {
        let sub = tree.join(format!("folder_{d:03}"));
        fs::create_dir_all(&sub).unwrap();
        for f in 0..100 {
            let ext = if f % 10 == 0 { "pdf" } else if f % 3 == 0 { "rs" } else { "txt" };
            fs::write(sub.join(format!("asset_{d}_{f:03}.{ext}")), b"bench").unwrap();
        }
    }

    // 1. Cold directory listing: Win32 FindFirstFileExW (LARGE_FETCH + Basic) vs std::fs::read_dir baseline
    let t_std = Instant::now();
    let base_entries = list_dir_stdlib(&flat_dir, true).unwrap();
    let std_ms = ms(t_std.elapsed());

    let t_fast = Instant::now();
    let fast_entries = list_dir(&flat_dir, true).unwrap();
    let fast_ms = ms(t_fast.elapsed());
    assert_eq!(base_entries.len(), fast_entries.len());

    // 2. Tree indexing + FASTIDX2 save/load
    let t_scan = Instant::now();
    let idx = Index::scan(std::slice::from_ref(&tree), &ScanOptions::default());
    let scan_ms = ms(t_scan.elapsed());
    let entries_per_sec = (idx.len() as f64 / (scan_ms / 1000.0)).round() as u64;

    let idx_file = root.join("tree.bin");
    let t_save = Instant::now();
    idx.save(&idx_file).unwrap();
    let save_ms = ms(t_save.elapsed());

    let t_shallow = Instant::now();
    let shallow_idx = idx.shallow(1);
    let shallow_ms = ms(t_shallow.elapsed());

    let t_load = Instant::now();
    let loaded = Index::load(&idx_file).unwrap();
    let load_ms = ms(t_load.elapsed());
    assert_eq!(loaded.len(), idx.len());
    let loaded_ram_kb = loaded.memory_bytes() / 1024;
    let shallow_ram_kb = shallow_idx.memory_bytes() / 1024;
    drop(loaded);

    // 3. Hot directory switch latency (RAM FolderCache vs Index::direct_children vs Disk Tier 2)
    let fc_dir = root.join("fc");
    let mut fc = FolderCache::new(64, 600, Some(fc_dir), true, 64);
    let flat_str = flat_dir.to_string_lossy().into_owned();
    fc.put_with(&flat_str, Arc::new(fast_entries.clone()), true, SourceKind::Local, 1, false);

    let t_ram = Instant::now();
    let _ = fc.get_ram(&flat_dir, true, 1).unwrap();
    let ram_switch_us = t_ram.elapsed().as_secs_f64() * 1_000_000.0;

    let target_sub = tree.join("folder_042");
    let t_idx_child = Instant::now();
    let sub_items = idx.direct_children(&target_sub, true).unwrap();
    let idx_child_us = t_idx_child.elapsed().as_secs_f64() * 1_000_000.0;
    assert_eq!(sub_items.len(), 100);

    // 4. Low-RAM Drive Search: Streaming FASTIDX2 Disk Search (~2 MB peak buffer) vs full Index RAM Search
    let cancel = AtomicBool::new(false);
    let q = Query::parse("asset_42_050");
    let t_disk_q = Instant::now();
    let (disk_hits, _, _) = Index::search_disk(&idx_file, &q, None, true, 100, &cancel).unwrap();
    let disk_q_ms = ms(t_disk_q.elapsed());
    assert_eq!(disk_hits.len(), 1);

    let q_ext = Query::parse("ext:pdf");
    let t_disk_ext = Instant::now();
    let (disk_ext_hits, _, _) = Index::search_disk(&idx_file, &q_ext, None, true, 200, &cancel).unwrap();
    let disk_ext_ms = ms(t_disk_ext.elapsed());
    assert_eq!(disk_ext_hits.len(), 200);

    // 5. Cold Settings load baseline
    let cfg = root.join("settings.json");
    Settings::default().save(&cfg).unwrap();
    let t_cfg = Instant::now();
    let _ = Settings::load(&cfg);
    let cfg_ms = ms(t_cfg.elapsed());

    println!(
        "{}",
        serde_json::json!({
            "flatEntries": fast_entries.len(),
            "coldReadStdlibMs": (std_ms * 100.0).round() / 100.0,
            "coldReadFastWin32Ms": (fast_ms * 100.0).round() / 100.0,
            "indexedEntries": idx.len(),
            "indexScanMs": (scan_ms * 100.0).round() / 100.0,
            "indexThroughputPerSec": entries_per_sec,
            "indexSaveFastIdx2Ms": (save_ms * 100.0).round() / 100.0,
            "indexLoadFastIdx2Ms": (load_ms * 100.0).round() / 100.0,
            "shallowExtractMs": (shallow_ms * 100.0).round() / 100.0,
            "fullRamKb": loaded_ram_kb,
            "shallowRamKb": shallow_ram_kb,
            "ramSwitchUs": ram_switch_us.round() as u64,
            "indexChildUs": idx_child_us.round() as u64,
            "diskSearchAnchorMs": (disk_q_ms * 100.0).round() / 100.0,
            "diskSearchExtMs": (disk_ext_ms * 100.0).round() / 100.0,
            "settingsLoadMs": (cfg_ms * 100.0).round() / 100.0
        })
    );
}
