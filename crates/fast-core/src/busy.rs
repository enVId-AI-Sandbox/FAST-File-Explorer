//! Drives that a copy, move or delete is working on right now.
//!
//! A memory card or a network share answers one request at a time, quickly or not at all. While a transfer is
//! reading from or writing to one, the app's own background reading of it (thumbnails of the videos on it, folder
//! sizes, previews) competes with the transfer and can make either stall. Those wait while the drive is in this list.

use std::path::{Path, PathBuf};
use std::sync::Mutex;

static BUSY: Mutex<Vec<(u64, PathBuf)>> = Mutex::new(Vec::new());

/// The drives are free again when this is dropped.
pub struct Hold(u64);

impl Drop for Hold {
    fn drop(&mut self) {
        if let Ok(mut l) = BUSY.lock() {
            l.retain(|(id, _)| *id != self.0);
        }
    }
}

/// Mark these places (a drive's root, or a folder on a share) as in use by transfer `id`.
pub fn hold(id: u64, places: impl IntoIterator<Item = PathBuf>) -> Hold {
    if let Ok(mut l) = BUSY.lock() {
        l.extend(places.into_iter().map(|p| (id, p)));
    }
    Hold(id)
}

/// Is `path` on a drive a transfer is using?
pub fn is_busy(path: &Path) -> bool {
    BUSY.lock().map(|l| l.iter().any(|(_, p)| path.starts_with(p))).unwrap_or(false)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_drive_is_busy_only_while_a_transfer_holds_it() {
        let h = hold(990_001, [PathBuf::from("/mnt/card-test-a")]);
        assert!(is_busy(Path::new("/mnt/card-test-a/videos/clip.ts")));
        assert!(!is_busy(Path::new("/mnt/card-test-b/clip.ts")));
        drop(h);
        assert!(!is_busy(Path::new("/mnt/card-test-a/videos/clip.ts")));
    }

    #[test]
    fn overlapping_holds_and_unwinds_release_cleanly_under_concurrency() {
        let base_id = 991_000u64;
        let place = PathBuf::from("/mnt/race-card-shared");
        let h_long = hold(base_id, [place.clone()]);
        assert!(is_busy(&place.join("a.bin")));

        // Panic inside a nested scope must still release the inner Hold via Drop without breaking h_long.
        let unwound = std::panic::catch_unwind(|| {
            let _h_inner = hold(base_id + 1, [place.clone()]);
            panic!("simulated worker unwind");
        });
        assert!(unwound.is_err());
        assert!(is_busy(&place.join("a.bin")), "long hold must stay active across sibling Drop/unwind");

        crate::test_strict::strict_concurrent("busy.concurrent_holds", 8, move |tid| {
            let sub = PathBuf::from(format!("/mnt/race-card-worker-{tid}"));
            for iter in 0..50u64 {
                let h = hold(base_id + 100 + (tid as u64) * 100 + iter, [sub.clone()]);
                assert!(is_busy(&sub.join("file.tmp")));
                drop(h);
                assert!(!is_busy(&sub.join("file.tmp")));
            }
        });

        drop(h_long);
        assert!(!is_busy(&place.join("a.bin")));
    }
}
