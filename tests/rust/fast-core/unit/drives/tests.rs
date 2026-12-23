use super::*;

fn drive(mount: &str, media: Media) -> Drive {
    Drive {
        name: mount.into(), mount: mount.into(), fs: "ext4".into(), total: 100, available: 50,
        media, removable: false, read_only: false, online: true, remote: None,
    }
}

#[test]
fn a_server_that_answers_is_reachable_and_one_that_does_not_is_not() {
    let l = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let port = l.local_addr().unwrap().port();
    assert!(can_connect("127.0.0.1", &[port], std::time::Duration::from_millis(1000)));
    drop(l);
    // Use a dedicated ephemeral port that had no queued connection and retry if a concurrent test rebinds it.
    let closed_ok = (0..5).any(|_| {
        let probe = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let closed_port = probe.local_addr().unwrap().port();
        drop(probe);
        !can_connect("127.0.0.1", &[closed_port], std::time::Duration::from_millis(500))
    });
    assert!(closed_ok);
    assert_eq!(service_ports(r"\\nas\photos"), &[445, 139]);
    assert_eq!(service_ports("nas:/export"), &[2049, 111]);
}

#[test]
fn parses_network_locations() {
    let s = parse_remote(r"\\nas\photos\2024").unwrap();
    assert_eq!((s.server.as_str(), s.share.as_str()), ("nas", "photos"));
    assert_eq!(s.remote, r"\\nas\photos");
    let s = parse_remote("//user@fileserver/backup").unwrap();
    assert_eq!((s.server.as_str(), s.share.as_str()), ("fileserver", "backup"));
    let s = parse_remote("nas.local:/export/media").unwrap();
    assert_eq!((s.server.as_str(), s.share.as_str()), ("nas.local", "media"));
    let s = parse_remote("me@host:docs").unwrap();
    assert_eq!((s.server.as_str(), s.share.as_str()), ("host", "docs"));
    assert!(parse_remote("C:").is_none());
    assert!(parse_remote("/dev/sda1").is_none());
    assert!(parse_remote("").is_none());
}

#[test]
fn picks_longest_mount_prefix() {
    let drives = vec![drive("/", Media::Ssd), drive("/mnt/nas", Media::Network)];
    assert_eq!(volume_for(Path::new("/mnt/nas/a/b"), &drives).unwrap().mount, "/mnt/nas");
    assert_eq!(volume_for(Path::new("/home/x"), &drives).unwrap().mount, "/");
    assert_eq!(media_for(Path::new("/mnt/nas/a"), &drives), Media::Network);
    assert_eq!(media_for(Path::new(r"\\server\share\x"), &drives), Media::Network);
}

#[test]
fn reports_what_was_connected_and_removed() {
    let before = vec![drive("/", Media::Ssd), drive("/media/old", Media::Removable)];
    let after = vec![drive("/", Media::Ssd), drive("/media/usb", Media::Removable)];
    let (added, removed) = changes(&before, &after);
    assert_eq!(added.iter().map(|d| d.mount.as_str()).collect::<Vec<_>>(), ["/media/usb"]);
    assert_eq!(removed.iter().map(|d| d.mount.as_str()).collect::<Vec<_>>(), ["/media/old"]);
    let (a, r) = changes(&after, &after);
    assert!(a.is_empty() && r.is_empty());
}

#[test]
fn signature_is_steady_while_nothing_changes() {
    assert_eq!(signature(), signature());
}

#[test]
fn lists_at_least_one_volume_here() {
    let drives = list_drives();
    assert!(!drives.is_empty());
    assert!(drives.iter().all(|d| d.available <= d.total));
}

#[test]
fn hides_macos_app_installer_volume_and_normalizes_network_remotes() {
    assert!(is_hidden_unix_mount("/Volumes/FAST File Explorer", "hfs", true, true, || true));
    assert!(is_hidden_unix_mount("/Volumes/FAST File Explorer 1", "apfs", true, true, || false));
    assert!(is_hidden_unix_mount("/Volumes/CustomName", "hfs", true, true, || true));
    assert!(!is_hidden_unix_mount("/Volumes/Backup", "apfs", false, true, || false));
    assert!(!is_hidden_unix_mount("/Volumes/media", "smbfs", false, true, || false));
    assert_eq!(normalize_mac_remote("//user@nas/media").as_deref(), Some("//user@nas/media"));
    assert_eq!(normalize_mac_remote("smb://user@nas/media").as_deref(), Some("//user@nas/media"));
    assert_eq!(normalize_mac_remote("https://dav.example.com/files"), None);
}
