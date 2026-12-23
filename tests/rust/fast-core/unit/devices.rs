use super::*;
#[cfg(not(windows))]
use std::fs;

fn usb(id: &str, maker: &str, product: &str, serial: &str, classes: &[u8]) -> Usb {
    Usb {
        id: id.into(), vendor_id: "18d1".into(), product_id: "4ee1".into(), maker: maker.into(), product: product.into(),
        serial: serial.into(), device_class: 0, interfaces: classes.iter().map(|c| (*c, String::new())).collect(),
    }
}

#[test]
fn windows_entries_are_paired_with_mtp_phones() {
    use crate::remote::mtp::Found;
    let f = |name: &str, serial: &str, v: u16, p: u16| Found { key: name.into(), name: name.into(), maker: String::new(), serial: serial.into(), vendor_id: v, product_id: p };
    let sh = |n: &str, p: &str| (n.to_string(), p.to_string());
    // By serial number.
    let found = vec![f("SAMSUNG_Android", "R5CW1234", 0x04e8, 0x6860)];
    assert_eq!(pair_with_shell(&found, &[sh("Other", "::{x}\\\\?\\usb#vid_1111&pid_2222#abc#{g}"), sh("Chau's S24+", "::{x}\\\\?\\usb#vid_04e8&pid_6860#r5cw1234#{g}")]), [Some(1)]);
    // By vendor and product when the serial is not in the path.
    assert_eq!(pair_with_shell(&found, &[sh("Chau's S24+", "::{x}\\\\?\\usb#vid_04e8&pid_6860#6&1&0#{g}")]), [Some(0)]);
    // The one phone and the one entry are the same even when nothing in the path says so.
    assert_eq!(pair_with_shell(&found, &[sh("Chau's S24+", "::{x}\\wpd-something")]), [Some(0)]);
    // Two phones, two entries, no way to tell: they are left apart rather than guessed.
    let two = vec![f("A", "", 1, 1), f("B", "", 2, 2)];
    assert_eq!(pair_with_shell(&two, &[sh("Phone", "x")]), [None, None]);
    assert_eq!(pair_with_shell(&[], &[sh("Phone", "x")]), Vec::<Option<usize>>::new());
}

#[test]
fn mtp_phones_are_matched_to_the_system_listing() {
    use crate::remote::mtp::Found;
    let mk = |id: &str, name: &str, kind| Device { id: id.into(), name: name.into(), maker: String::new(), kind, path: None, connectable: false, open: Some("OpenMTP".into()), note: String::new() };
    let mut list = vec![mk("usb:0x14100000:R5CW1234", "SAMSUNG_Android", DeviceKind::Phone), mk("usb:0x1:", "Keyboard", DeviceKind::Input)];
    let found = vec![
        Found { key: "aaaa".into(), name: "SAMSUNG_Android".into(), maker: "SAMSUNG".into(), serial: "r5cw1234".into(), vendor_id: 0x04e8, product_id: 0x6860 },
        Found { key: "bbbb".into(), name: "Pixel 8".into(), maker: "Google".into(), serial: String::new(), vendor_id: 0x18d1, product_id: 0x4ee1 },
    ];
    attach_mtp(&mut list, &found);
    assert_eq!(list.len(), 3);
    assert_eq!(list[0].path.as_deref(), Some("mtp://aaaa/"));
    assert_eq!(list[0].open.as_deref(), Some("OpenMTP"), "the helper app stays as a fallback");
    assert_eq!(list[1].path, None);
    assert_eq!((list[2].path.as_deref(), list[2].kind), (Some("mtp://bbbb/"), DeviceKind::Phone));
}

#[test]
#[cfg(not(windows))] // the folder names contain ':', which Windows forbids
fn reads_a_sysfs_tree() {
    let d = tempfile::tempdir().unwrap();
    let w = |p: &str, v: &str| {
        let f = d.path().join(p);
        fs::create_dir_all(f.parent().unwrap()).unwrap();
        fs::write(f, v).unwrap();
    };
    w("1-2/idVendor", "18d1\n");
    w("1-2/idProduct", "4ee1\n");
    w("1-2/manufacturer", "Google\n");
    w("1-2/product", "Pixel 8\n");
    w("1-2/serial", "ABC12345\n");
    w("1-2/bDeviceClass", "00\n");
    w("1-2:1.0/bInterfaceClass", "06\n");
    w("1-2:1.0/interface", "MTP\n");
    w("1-3/product", "USB Hub\n");
    w("1-3/bDeviceClass", "09\n");
    w("usb1/product", "xHCI Host Controller\n");
    let found = parse_usb(d.path());
    assert_eq!(found.len(), 2, "root hubs and interfaces are not devices: {found:?}");
    let phone = found.iter().find(|u| u.id == "1-2").unwrap();
    assert_eq!((phone.maker.as_str(), phone.product.as_str(), phone.serial.as_str()), ("Google", "Pixel 8", "ABC12345"));
    assert_eq!(phone.interfaces, vec![(6, "MTP".to_string())]);
    assert_eq!(classify_usb(phone), Some(DeviceKind::Phone));
    assert_eq!(classify_usb(found.iter().find(|u| u.id == "1-3").unwrap()), None);
}

#[test]
fn classifies_by_interface_and_name() {
    assert_eq!(classify_usb(&usb("1", "Canon", "EOS R6", "", &[6])), Some(DeviceKind::Camera));
    assert_eq!(classify_usb(&usb("1", "Kingston", "DataTraveler", "", &[8])), None);
    assert_eq!(classify_usb(&usb("1", "Logitech", "USB Receiver", "", &[3])), Some(DeviceKind::Input));
    assert_eq!(classify_usb(&usb("1", "HP", "LaserJet", "", &[7])), Some(DeviceKind::Printer));
    assert_eq!(classify_usb(&usb("1", "Samsung", "SAMSUNG_Android", "", &[0xff])), Some(DeviceKind::Phone));
    let mut apple = usb("1", "Apple Inc.", "iPhone", "", &[0xff]);
    apple.vendor_id = "05ac".into();
    assert_eq!(classify_usb(&apple), Some(DeviceKind::Phone));
    assert!(!is_main(DeviceKind::Input) && is_main(DeviceKind::Phone));
}

#[test]
#[cfg(not(windows))] // the folder names contain ':', which Windows forbids
fn finds_mounted_and_mountable_phones() {
    let d = tempfile::tempdir().unwrap();
    fs::create_dir(d.path().join("mtp:host=Google_Pixel_8_ABC12345")).unwrap();
    fs::create_dir(d.path().join("smb-share:server=nas,share=x")).unwrap();
    let mounts = gvfs_mounts(d.path());
    assert_eq!(mounts.len(), 1);
    assert_eq!(mounts[0].host, "Google_Pixel_8_ABC12345");

    let pixel = usb("1-2", "Google", "Pixel 8", "ABC12345", &[6]);
    let other = usb("1-4", "Sony", "Xperia 1", "ZZ998877", &[6]);
    let roots = vec![("mtp".to_string(), "Sony_Xperia_1_ZZ998877".to_string())];
    let list = build_linux(&[pixel, other], &mounts, &roots);
    let p = list.iter().find(|x| x.name == "Pixel 8").unwrap();
    assert_eq!(p.path.as_deref(), Some(mounts[0].path.as_str()));
    assert!(!p.connectable && p.note.is_empty());
    let x = list.iter().find(|x| x.name == "Xperia 1").unwrap();
    assert!(x.path.is_none() && x.connectable);
    assert!(x.note.contains("File transfer"));
}

#[test]
fn a_phone_with_no_gvfs_says_what_is_missing() {
    let list = build_linux(&[usb("1-2", "Google", "Pixel 8", "ABC12345", &[6])], &[], &[]);
    assert!(list[0].path.is_none() && !list[0].connectable);
    assert!(list[0].note.contains("gvfs"));
}

#[test]
fn parses_gio_output() {
    let text = "Drive(0): Pixel 8\n  Type: GProxyDrive (GProxyVolumeMonitorMTP)\n  Volume(0): Pixel 8\n    Type: GProxyVolume (GProxyVolumeMonitorMTP)\n    activation_root=mtp://Google_Pixel_8_ABC12345/\n    themed icons:  [phone]\nMount(0): x -> file:///x\n";
    assert_eq!(parse_gio_roots(text), vec![("mtp".to_string(), "Google_Pixel_8_ABC12345".to_string())]);
    assert!(parse_gio_roots("activation_root=file:///x/\n").is_empty());
}

#[test]
fn host_names_match_by_serial_then_by_name() {
    let with_serial = usb("1", "Google", "Pixel 8", "ABC12345", &[6]);
    assert!(host_matches("Google_Pixel_8_ABC12345", &with_serial));
    assert!(!host_matches("Google_Pixel_8_OTHER999", &with_serial));
    let no_serial = usb("1", "Google", "Pixel 8", "", &[6]);
    assert!(host_matches("Google_Pixel_8_XYZ", &no_serial));
    assert!(!host_matches("Sony_Xperia_1", &no_serial));
    assert_eq!(percent_decode("a%20b"), "a b");
    assert_eq!(percent_decode("100%"), "100%");
}

#[test]
fn reads_system_profiler_json() {
    let json = r#"{"SPUSBDataType":[{"_name":"USB31Bus","_items":[
      {"_name":"USB3.0 Hub","_items":[
         {"_name":"Pixel 8","manufacturer":"Google","serial_num":"ABC","location_id":"0x01100000 / 3","vendor_id":"0x18d1  (Google Inc.)"},
         {"_name":"iPhone","manufacturer":"Apple Inc.","serial_num":"0000","location_id":"0x01200000 / 4","vendor_id":"apple_vendor_id"},
         {"_name":"Magic Keyboard","manufacturer":"Apple Inc.","location_id":"0x01300000 / 5"},
         {"_name":"Flash Drive","Media":[{"_name":"x"}],"location_id":"0x01400000 / 6"}]}]}]}"#;
    let list = parse_system_profiler(json, |a| a == "Android File Transfer" || a == "Image Capture");
    let names: Vec<&str> = list.iter().map(|d| d.name.as_str()).collect();
    assert_eq!(names, ["Pixel 8", "iPhone", "Magic Keyboard"], "hubs and drives are left out");
    assert_eq!(list[0].kind, DeviceKind::Phone);
    assert_eq!(list[0].open.as_deref(), Some("Android File Transfer"));
    assert_eq!(list[1].open.as_deref(), Some("Image Capture"));
    assert_eq!(list[2].kind, DeviceKind::Input);
    let bare = parse_system_profiler(json, |_| false);
    assert!(bare[0].open.is_none() && bare[0].note.contains("install"));
    assert!(parse_system_profiler("not json", |_| true).is_empty());
}

#[test]
fn names_say_what_a_device_is() {
    assert_eq!(kind_from_name("Galaxy S24"), Some(DeviceKind::Phone));
    assert_eq!(kind_from_name("GoPro HERO12"), Some(DeviceKind::Camera));
    assert_eq!(kind_from_name("Desk Lamp"), None);
}

#[test]
fn listing_does_not_fail_here() {
    let _ = list_devices(true);
    let mut h = std::collections::hash_map::DefaultHasher::new();
    signature(&mut h);
}

#[test]
fn percent_decode_handles_stray_percent_before_multibyte_utf8() {
    assert_eq!(percent_decode("100%aé"), "100%aé");
    assert_eq!(percent_decode("hello%20world"), "hello world");
    assert_eq!(percent_decode("%"), "%");
}
