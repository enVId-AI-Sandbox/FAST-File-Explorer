use super::*;

fn item(id: u32, label: &str, children: Vec<ShellItem>) -> ShellItem {
    ShellItem { id, label: label.into(), children, ..Default::default() }
}

#[test]
fn an_entry_is_found_again_by_its_name_even_when_ids_moved() {
    let menu = vec![item(1, "Open", vec![]), item(0, "Open with", vec![item(7, "Code", vec![]), item(8, "Notepad", vec![])])];
    assert_eq!(find_by_label(&menu, "Code", 99), Some(7));
    // the same name twice: the id that was asked for wins
    let twice = vec![item(2, "Edit", vec![]), item(5, "Edit", vec![])];
    assert_eq!(find_by_label(&twice, "Edit", 5), Some(5));
    assert_eq!(find_by_label(&twice, "Edit", 9), Some(2));
    assert_eq!(find_by_label(&menu, "Missing", 1), None);
    // a submenu's own heading is not an entry
    assert_eq!(find_by_label(&menu, "Open with", 0), None);
}

#[test]
fn selections_have_their_own_keys_and_a_folder_background_is_not_its_items() {
    let a = vec![PathBuf::from("/x/a"), PathBuf::from("/x/b")];
    let b = vec![PathBuf::from("/x/a/b")];
    assert_ne!(key_of(&a, false), key_of(&b, false));
    assert_ne!(key_of(&a, false), key_of(&a, true));
    assert_eq!(key_of(&a, false), key_of(&a, false));
}

#[test]
fn remembered_menus_are_capped_and_age() {
    let key = "test-key-age";
    remember(key, &[item(1, "One", vec![])]);
    assert!(age_of(key).unwrap() < Duration::from_secs(5));
    for n in 0..(KEEP + 10) {
        remember(&format!("test-key-{n}"), &[]);
    }
    let count = with_state(|s| s.menus.len());
    assert!(count <= KEEP, "{count}");
}

#[test]
fn background_prefetch_returns_immediately_when_busy_instead_of_queuing() {
    use std::sync::{Arc, atomic::{AtomicUsize, Ordering}};
    let circuit = Arc::new(ShellCircuit::new());
    let calls = Arc::new(AtomicUsize::new(0));
    let (tx, rx) = std::sync::mpsc::channel();

    let c_holder = circuit.clone();
    let calls_holder = calls.clone();
    let holder = std::thread::spawn(move || {
        let _ = c_holder.build_cached_with(vec![PathBuf::from("/x/held")], false, Duration::from_secs(10), move |_, _| {
            calls_holder.fetch_add(1, Ordering::Relaxed);
            let _ = tx.send(());
            std::thread::sleep(Duration::from_millis(250));
            Ok(vec![item(1, "Open", vec![])])
        });
    });

    rx.recv().unwrap();
    let t0 = Instant::now();
    let bg = circuit
        .build_cached_with(vec![PathBuf::from("/x/other")], true, Duration::from_secs(10), |_, _| {
            panic!("background prefetch must not run while circuit is busy");
        })
        .unwrap();
    assert!(bg.is_empty());
    assert!(t0.elapsed() < Duration::from_millis(50), "background prefetch blocked for {:?}", t0.elapsed());
    holder.join().unwrap();
    assert_eq!(calls.load(Ordering::Relaxed), 1);
}

#[test]
fn timeout_triggers_cooldown_then_success_clears_it() {
    use std::sync::{Arc, atomic::{AtomicUsize, Ordering}};
    let circuit = ShellCircuit::new();
    let calls = Arc::new(AtomicUsize::new(0));
    let calls_ref = calls.clone();

    let first = circuit.build_cached_with(vec![PathBuf::from("/x/a")], true, Duration::from_secs(10), move |_, _| {
        calls_ref.fetch_add(1, Ordering::Relaxed);
        Err(crate::error::CoreError::Invalid("the system menu took too long".into()))
    });
    assert!(first.is_err());
    assert!(circuit.is_cooling_down());

    let t0 = Instant::now();
    let skipped_bg = circuit
        .build_cached_with(vec![PathBuf::from("/x/b")], true, Duration::from_secs(10), |_, _| {
            panic!("runner must not execute during timeout cooldown");
        })
        .unwrap();
    assert!(skipped_bg.is_empty());
    assert!(t0.elapsed() < Duration::from_millis(20));

    let interactive_fail_fast = circuit.build_cached_with(vec![PathBuf::from("/x/c")], false, Duration::from_secs(10), |_, _| {
        panic!("runner must not execute while cooling down");
    });
    assert!(interactive_fail_fast.is_err());
    assert_eq!(calls.load(Ordering::Relaxed), 1);

    // Simulate cooldown elapsed and confirm a subsequent success clears cooldown cleanly.
    circuit.cooldown_until_ms.store(0, Ordering::Release);
    assert!(!circuit.is_cooling_down());
    let ok = circuit
        .build_cached_with(vec![PathBuf::from("/x/c")], false, Duration::from_secs(10), |_, _| {
            Ok(vec![item(4, "Recovered", vec![])])
        })
        .unwrap();
    assert_eq!(ok.len(), 1);
    assert!(!circuit.is_cooling_down());
}

#[test]
fn clear_cache_empties_remembered_menus() {
    let key = "test:clear_cache_empties_remembered_menus";
    remember(key, &[item(1, "Open", vec![])]);
    assert!(age_of(key).is_some());
    clear_cache();
    assert!(age_of(key).is_none());
}
