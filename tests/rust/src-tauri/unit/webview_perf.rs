use super::BACKGROUND_UNLOADED;
use std::sync::atomic::Ordering;

#[test]
fn background_unloaded_flag_tracks_unload_and_clears_on_wake() {
    BACKGROUND_UNLOADED.store(false, Ordering::Release);
    assert!(!BACKGROUND_UNLOADED.swap(false, Ordering::AcqRel));
    BACKGROUND_UNLOADED.store(true, Ordering::Release);
    assert!(BACKGROUND_UNLOADED.swap(false, Ordering::AcqRel));
    assert!(!BACKGROUND_UNLOADED.load(Ordering::Acquire));
}
