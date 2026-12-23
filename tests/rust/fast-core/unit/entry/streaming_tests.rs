use super::*;
use std::sync::atomic::AtomicBool;

#[test]
fn streaming_hands_over_everything_in_growing_batches() {
    let d = tempfile::tempdir().unwrap();
    for i in 0..500 {
        fs::write(d.path().join(format!("f{i:03}.txt")), b"x").unwrap();
    }
    fs::write(d.path().join(".hidden"), b"x").unwrap();
    // A leading dot hides a file everywhere except Windows, which hides by file attribute.
    let shown = if cfg!(windows) { 501 } else { 500 };
    let cancel = AtomicBool::new(false);
    let (mut batches, mut names) = (Vec::new(), Vec::new());
    let whole = list_dir_streaming(d.path(), false, &cancel, &mut |b, p| {
        batches.push(b.len());
        names.extend(b.iter().map(|e| e.name.clone()));
        assert_eq!(p.total, 0);
        assert!(p.done >= b.len());
    })
    .unwrap();
    assert_eq!(whole.len(), shown);
    assert_eq!(names.len(), shown);
    assert!(batches.len() > 1 && batches[0] <= 64, "{batches:?}");
    let mut plain: Vec<String> = list_dir(d.path(), false).unwrap().into_iter().map(|e| e.name).collect();
    names.sort();
    plain.sort();
    assert_eq!(names, plain);
    cancel.store(true, std::sync::atomic::Ordering::Relaxed);
    assert!(list_dir_streaming(d.path(), false, &cancel, &mut |_, _| {}).is_err());
}
