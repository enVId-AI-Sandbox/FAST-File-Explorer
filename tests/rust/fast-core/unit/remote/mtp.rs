use super::*;

#[test]
fn keys_are_short_stable_and_case_blind() {
    let a = device_key(r"\\?\usb#vid_04e8&pid_6860#r5cw#{6ac27878-a6fa-4155-ba85-f98f491d4f33}");
    let b = device_key(r"\\?\USB#VID_04E8&PID_6860#R5CW#{6AC27878-A6FA-4155-BA85-F98F491D4F33}");
    assert_eq!(a, b);
    assert_eq!(a.len(), 16);
    assert!(a.bytes().all(|c| c.is_ascii_hexdigit()));
    assert_ne!(a, device_key("other"));
    assert_eq!(device_url("x"), format!("mtp://{}/", device_key("x")));
}

#[test]
fn duplicate_names_get_numbers() {
    let mut n: Vec<String> = ["a.jpg", "A.jpg", "b", "a.jpg", "b", "x/y", ""].iter().map(|s| s.to_string()).collect();
    unique_names(&mut n);
    assert_eq!(n, ["a.jpg", "A (2).jpg", "b", "a (3).jpg", "b (2)", "x_y", "_"]);
}

// ---- the whole engine, against a pretend phone ---------------------------

use mtp_rs::virtual_device::{VirtualDeviceConfig, VirtualStorageConfig};
use std::sync::atomic::AtomicBool;

fn phone(dirs: &[&Path]) -> Box<dyn Session> {
    static NEXT: std::sync::atomic::AtomicU32 = std::sync::atomic::AtomicU32::new(1);
    let n = NEXT.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
    phone_with_serial(dirs, &format!("virtual-{n:03}"))
}

/// The serial names the pretend phone, which is how a test reaches it from outside.
fn phone_with_serial(dirs: &[&Path], serial: &str) -> Box<dyn Session> {
    let rt = runtime().unwrap();
    let cfg = VirtualDeviceConfig {
        manufacturer: "Test".into(),
        model: "Pretend Phone".into(),
        serial: serial.into(),
        storages: dirs
            .iter()
            .enumerate()
            .map(|(i, d)| VirtualStorageConfig { description: if i == 0 { "Internal storage".into() } else { "SD card".into() }, capacity: 1 << 30, backing_dir: d.to_path_buf(), read_only: false })
            .collect(),
        supports_rename: true,
        // The pretend phone normally watches its folder for outside changes. Those
        // notices arrive late and in batches on macOS and Windows, and can re-key a
        // file between a listing and the next step. These tests change the folder
        // only through the phone, so they have nothing to learn from the watcher.
        watch_backing_dirs: false,
        ..Default::default()
    };
    let device = rt.block_on(MtpDevice::builder().open_virtual(cfg)).expect("the virtual phone opens");
    Mtp::new(rt, device).unwrap()
}

#[test]
fn browses_copies_renames_and_deletes_on_a_pretend_phone() {
    let internal = tempfile::tempdir().unwrap();
    let card = tempfile::tempdir().unwrap();
    std::fs::create_dir_all(internal.path().join("DCIM/Camera")).unwrap();
    std::fs::write(internal.path().join("DCIM/Camera/IMG_1.jpg"), b"photo one").unwrap();
    std::fs::write(card.path().join("notes.txt"), b"hello").unwrap();
    let mut s = phone(&[internal.path(), card.path()]);

    assert_eq!(s.home().unwrap(), "/");
    let top: Vec<String> = s.list("/").unwrap().into_iter().map(|e| e.name).collect();
    assert_eq!(top, ["Internal storage", "SD card"]);
    let dcim = s.list("/Internal storage").unwrap();
    assert!(dcim.iter().any(|e| e.name == "DCIM" && e.is_dir), "{dcim:?}");
    let cam = s.list("/Internal storage/DCIM/Camera").unwrap();
    assert_eq!(cam.len(), 1);
    assert_eq!((cam[0].name.as_str(), cam[0].is_dir, cam[0].size), ("IMG_1.jpg", false, 9));
    assert!(s.exists("/SD card/notes.txt").unwrap());
    assert!(s.list("/Nope").is_err());

    let cancel = AtomicBool::new(false);
    let seen = std::sync::atomic::AtomicU64::new(0);
    let on_bytes = |n: u64| {
        seen.fetch_add(n, std::sync::atomic::Ordering::Relaxed);
    };
    let ctl = Control { cancel: &cancel, on_bytes: &on_bytes };

    // Phone to computer.
    let out = tempfile::tempdir().unwrap();
    let n = s.download("/Internal storage/DCIM/Camera/IMG_1.jpg", &out.path().join("got.jpg"), &ctl).unwrap();
    assert_eq!(n, 9);
    assert_eq!(std::fs::read(out.path().join("got.jpg")).unwrap(), b"photo one");
    assert_eq!(seen.load(std::sync::atomic::Ordering::Relaxed), 9);

    // Computer to phone, into a new folder; sending again replaces rather than duplicates.
    std::fs::write(out.path().join("up.bin"), vec![7u8; 1_300_000]).unwrap();
    s.mkdir("/SD card/Backup").unwrap();
    assert_eq!(s.upload(&out.path().join("up.bin"), "/SD card/Backup/up.bin", &ctl).unwrap(), 1_300_000);
    assert_eq!(s.upload(&out.path().join("up.bin"), "/SD card/Backup/up.bin", &ctl).unwrap(), 1_300_000);
    let backup = s.list("/SD card/Backup").unwrap();
    assert_eq!(backup.len(), 1, "{backup:?}");
    assert_eq!(backup[0].size, 1_300_000);

    // Rename, then move to another folder.
    s.rename("/SD card/Backup/up.bin", "/SD card/Backup/big.bin").unwrap();
    assert!(s.exists("/SD card/Backup/big.bin").unwrap());
    assert!(!s.exists("/SD card/Backup/up.bin").unwrap());
    s.rename("/SD card/Backup/big.bin", "/SD card/big.bin").unwrap();
    assert!(s.exists("/SD card/big.bin").unwrap());
    assert!(s.rename("/SD card/big.bin", "/Internal storage/big.bin").is_err(), "no moving between storages");

    // Delete a file, then the emptied folder.
    s.remove("/SD card/big.bin", false).unwrap();
    s.remove("/SD card/Backup", true).unwrap();
    let left: Vec<String> = s.list("/SD card").unwrap().into_iter().map(|e| e.name).collect();
    assert_eq!(left, ["notes.txt"]);
    assert!(s.upload(&out.path().join("up.bin"), "/up.bin", &ctl).is_err(), "files go inside a storage");
}

#[test]
fn a_streamed_listing_hands_over_everything_once_and_matches_the_plain_one() {
    let internal = tempfile::tempdir().unwrap();
    let dir = internal.path().join("DCIM");
    std::fs::create_dir_all(&dir).unwrap();
    for i in 0..300 {
        std::fs::write(dir.join(format!("IMG_{i:04}.jpg")), vec![1u8; i + 1]).unwrap();
    }
    let mut s = phone(&[internal.path()]);
    let cancel = AtomicBool::new(false);
    let mut got: Vec<String> = Vec::new();
    let mut last = ListProgress::default();
    let whole = s
        .list_streaming("/Internal storage/DCIM", &cancel, &mut |batch, p| {
            got.extend(batch.iter().map(|e| e.name.clone()));
            last = p;
        })
        .unwrap();
    assert_eq!(whole.len(), 300);
    assert_eq!(got.len(), 300, "every item is handed over exactly once");
    assert_eq!(last.done, 300);
    let plain: Vec<String> = s.list("/Internal storage/DCIM").unwrap().into_iter().map(|e| e.name).collect();
    let mut a = got.clone();
    let mut b = plain;
    a.sort();
    b.sort();
    assert_eq!(a, b);
    // Items listed this way can be used straight away.
    assert!(s.exists("/Internal storage/DCIM/IMG_0007.jpg").unwrap());
    // A cancelled listing stops with an error.
    cancel.store(true, std::sync::atomic::Ordering::Relaxed);
    assert!(s.list_streaming("/Internal storage/DCIM", &cancel, &mut |_, _| {}).is_err());
}

#[test]
fn items_the_device_renumbered_are_looked_up_again() {
    use mtp_rs::virtual_device::rekey_virtual_object;
    let internal = tempfile::tempdir().unwrap();
    std::fs::create_dir_all(internal.path().join("Pictures")).unwrap();
    std::fs::write(internal.path().join("Pictures/a.jpg"), b"aaa").unwrap();
    std::fs::write(internal.path().join("Pictures/b.jpg"), b"bbbb").unwrap();
    std::fs::write(internal.path().join("note.txt"), b"hello").unwrap();
    let serial = "virtual-rekey-test";
    let mut s = phone_with_serial(&[internal.path()], serial);
    let cancel = AtomicBool::new(false);
    let on_bytes = |_n: u64| {};
    let ctl = Control { cancel: &cancel, on_bytes: &on_bytes };
    let out = tempfile::tempdir().unwrap();
    let renumber = |p: &str| {
        assert!(rekey_virtual_object(serial, Path::new(p)).is_some(), "{p} was listed, so it can be renumbered");
    };

    // Listing a folder whose number changed since it was last opened.
    s.list("/Internal storage").unwrap();
    s.list("/Internal storage/Pictures").unwrap();
    renumber("Pictures");
    let mut names: Vec<String> = s.list("/Internal storage/Pictures").unwrap().into_iter().map(|e| e.name).collect();
    names.sort();
    assert_eq!(names, ["a.jpg", "b.jpg"]);

    // Reading, renaming, moving, and deleting an item that was renumbered.
    renumber("Pictures/a.jpg");
    assert_eq!(s.download("/Internal storage/Pictures/a.jpg", &out.path().join("a.jpg"), &ctl).unwrap(), 3);
    s.list("/Internal storage/Pictures").unwrap();
    renumber("Pictures/a.jpg");
    s.rename("/Internal storage/Pictures/a.jpg", "/Internal storage/Pictures/c.jpg").unwrap();
    assert!(s.exists("/Internal storage/Pictures/c.jpg").unwrap());
    s.list("/Internal storage/Pictures").unwrap();
    renumber("Pictures/c.jpg");
    s.rename("/Internal storage/Pictures/c.jpg", "/Internal storage/d.jpg").unwrap();
    assert!(s.exists("/Internal storage/d.jpg").unwrap());
    assert!(!s.exists("/Internal storage/Pictures/c.jpg").unwrap());
    s.list("/Internal storage").unwrap();
    renumber("d.jpg");
    s.remove("/Internal storage/d.jpg", false).unwrap();
    assert!(!s.exists("/Internal storage/d.jpg").unwrap());

    // Putting something into, and making a folder inside, a folder that was renumbered.
    s.list("/Internal storage/Pictures").unwrap();
    renumber("Pictures");
    std::fs::write(out.path().join("new.bin"), b"12345").unwrap();
    assert_eq!(s.upload(&out.path().join("new.bin"), "/Internal storage/Pictures/new.bin", &ctl).unwrap(), 5);
    s.list("/Internal storage/Pictures").unwrap();
    renumber("Pictures");
    s.mkdir("/Internal storage/Pictures/Trips").unwrap();
    let mut names: Vec<String> = s.list("/Internal storage/Pictures").unwrap().into_iter().map(|e| e.name).collect();
    names.sort();
    assert_eq!(names, ["Trips", "b.jpg", "new.bin"]);
    assert_eq!(std::fs::read(internal.path().join("Pictures/new.bin")).unwrap(), b"12345");

    // An item that really is gone is still reported, not retried forever.
    assert!(s.remove("/Internal storage/nothing.txt", false).is_err());
}

#[test]
fn a_file_goes_from_one_phone_to_another_without_a_copy_on_this_computer() {
    let from = tempfile::tempdir().unwrap();
    let to = tempfile::tempdir().unwrap();
    let data: Vec<u8> = (0..3_000_017u32).map(|i| (i % 253) as u8).collect();
    std::fs::write(from.path().join("clip.mp4"), &data).unwrap();
    let mut a = phone(&[from.path()]);
    let mut b = phone(&[to.path()]);
    assert!(a.streams() && b.streams());
    let cancel = AtomicBool::new(false);
    let counted = std::sync::atomic::AtomicU64::new(0);
    let on_bytes = |n: u64| {
        counted.fetch_add(n, std::sync::atomic::Ordering::Relaxed);
    };
    let ctl = Control { cancel: &cancel, on_bytes: &on_bytes };
    let n = crate::remote::relay_file(a.as_mut(), "/Internal storage/clip.mp4", b.as_mut(), "/Internal storage/clip.mp4", data.len() as u64, &ctl).unwrap();
    assert_eq!(n, data.len() as u64);
    assert_eq!(counted.load(std::sync::atomic::Ordering::Relaxed), data.len() as u64);
    assert_eq!(std::fs::read(to.path().join("clip.mp4")).unwrap(), data);
    // A size that does not match what arrives is an error, and the device keeps nothing.
    let e = crate::remote::relay_file(a.as_mut(), "/Internal storage/clip.mp4", b.as_mut(), "/Internal storage/short.mp4", data.len() as u64 + 10, &ctl);
    assert!(e.is_err());
    assert!(!to.path().join("short.mp4").exists());
}

#[test]
fn a_cancelled_upload_leaves_nothing_behind() {
    let internal = tempfile::tempdir().unwrap();
    let mut s = phone(&[internal.path()]);
    let src = tempfile::tempdir().unwrap();
    std::fs::write(src.path().join("a.bin"), vec![1u8; 3_000_000]).unwrap();
    let cancel = AtomicBool::new(true);
    let on_bytes = |_n: u64| {};
    let ctl = Control { cancel: &cancel, on_bytes: &on_bytes };
    assert!(s.upload(&src.path().join("a.bin"), "/Internal storage/a.bin", &ctl).is_err());
    assert!(s.list("/Internal storage").unwrap().is_empty());
    // A cancelled download keeps no half file.
    std::fs::write(internal.path().join("b.bin"), b"data").unwrap();
    let mut s = phone(&[internal.path()]);
    assert!(s.download("/Internal storage/b.bin", &src.path().join("b.bin"), &ctl).is_err());
    assert!(!src.path().join("b.bin").exists());
}
