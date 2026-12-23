use super::*;

#[test]
fn parses_robocopy_lines() {
    let started = |size: u64, name: &str| Event::Started { size, name: name.into() };
    assert_eq!(parse(Method::Robocopy, "\t    New File  \t\t  1048576\tbig.bin"), started(1048576, "big.bin"));
    assert_eq!(parse(Method::Robocopy, "\t    Newer     \t\t      12\tC:\\src\\sub\\a.txt"), started(12, "C:\\src\\sub\\a.txt"));
    assert_eq!(parse(Method::Robocopy, "\t    same      \t\t      12\ta.txt"), Event::Nothing);
    assert_eq!(parse(Method::Robocopy, "\t  *EXTRA File \t\t      12\ta.txt"), Event::Nothing);
    assert_eq!(parse(Method::Robocopy, ""), Event::Nothing);
}

#[test]
fn finds_the_file_robocopy_could_not_copy() {
    let f = robocopy_failure("2024/11/21 18:00:01 ERROR 32 (0x00000020) Copying File C:\\src\\survival lol\\region\\r.0.0.mca").unwrap();
    assert_eq!(f, RobocopyFailure { code: 32, path: "C:\\src\\survival lol\\region\\r.0.0.mca".into() });
    // Another language puts other words around the same number.
    let de = robocopy_failure("2024/11/21 18:00:01 FEHLER 5 (0x00000005) Zieldatei kopieren \\\\nas\\share\\a.txt").unwrap();
    assert_eq!((de.code, de.path.as_str()), (5, "\\\\nas\\share\\a.txt"));
    assert_eq!(robocopy_failure("\t    New File  \t\t  1048576\tbig.bin"), None);
    assert_eq!(robocopy_failure("The process cannot access the file because it is being used by another process."), None);
    assert_eq!(robocopy_failure("ERROR 5 (0x00000005) with no path"), None);
}

#[test]
fn parses_rsync_lines() {
    assert_eq!(parse(Method::Rsync, "1048576\tdir/big.bin"), Event::Done(1048576));
    assert_eq!(parse(Method::Rsync, "4096\tdir/"), Event::Nothing);
    assert_eq!(parse(Method::Rsync, "  1,234,567  12%   10.5MB/s    0:00:05"), Event::Partial(1234567));
    assert_eq!(parse(Method::Rsync, "sending incremental file list"), Event::Nothing);
}

#[test]
fn parses_rclone_statistics() {
    let l = r#"{"level":"notice","msg":"\nTransferred: 1 MiB","stats":{"bytes":1048576,"transfers":3,"errors":0},"source":"accounting/stats.go:526"}"#;
    assert_eq!(parse(Method::Rclone, l), Event::Total { bytes: 1048576, files: 3 });
    assert_eq!(parse(Method::Rclone, r#"{"level":"notice","msg":"hello"}"#), Event::Nothing);
    assert_eq!(parse(Method::Rclone, "not json"), Event::Nothing);
    assert!(succeeded(Method::Rclone, 0) && !succeeded(Method::Rclone, 1));
}

fn args(c: &Command) -> Vec<String> {
    c.get_args().map(|s| s.to_string_lossy().into_owned()).collect()
}

#[test]
fn rclone_command() {
    let d = Top { src: "/a/photos".into(), dst: "/b/photos".into(), is_dir: true };
    let a = args(&command(Method::Rclone, &d, Conflict::Skip, true, 8));
    assert_eq!(&a[..3], ["copy", "/a/photos", "/b/photos"]);
    assert!(a.contains(&"--ignore-existing".to_string()) && a.contains(&"--use-json-log".to_string()));
    let f = Top { src: "/a/x.iso".into(), dst: "/b/x.iso".into(), is_dir: false };
    let a = args(&command(Method::Rclone, &f, Conflict::Overwrite, false, 8));
    assert_eq!(a[0], "copyto");
    assert!(a.contains(&"--ignore-times".to_string()) && a.contains(&"--no-update-modtime".to_string()));
}

#[test]
fn network_methods_are_tuned() {
    let d = Top { src: "/a/photos".into(), dst: "/mnt/nas/photos".into(), is_dir: true };
    let a = args(&command(Method::Nfs, &d, Conflict::Overwrite, true, 4));
    assert!(a.contains(&"--whole-file".to_string()) && a[0] == "-rlDt");
    assert!(!args(&command(Method::Rsync, &d, Conflict::Overwrite, true, 4)).contains(&"--whole-file".to_string()));
    let w = Top { src: "C:\\a".into(), dst: "\\\\nas\\a".into(), is_dir: true };
    let a = args(&command(Method::Robocopy, &w, Conflict::Overwrite, true, 4));
    assert!(!a.contains(&"/COMPRESS".to_string()));
    if cfg!(windows) {
        assert!(args(&command(Method::Smb, &w, Conflict::Overwrite, true, 4)).contains(&"/COMPRESS".to_string()));
    }
}

#[test]
fn file_system_names_map_to_kinds() {
    assert_eq!(kind_of_fs("nfs4"), Some(NetKind::Nfs));
    assert_eq!(kind_of_fs("CIFS"), Some(NetKind::Smb));
    assert_eq!(kind_of_fs("smbfs"), Some(NetKind::Smb));
    assert_eq!(kind_of_fs("fuse.rclone"), Some(NetKind::Other));
    assert_eq!(kind_of_fs("ext4"), None);
}

#[test]
fn exit_codes() {
    assert!(succeeded(Method::Robocopy, 1) && succeeded(Method::Robocopy, 3) && !succeeded(Method::Robocopy, 8));
    assert!(succeeded(Method::Rsync, 0) && !succeeded(Method::Rsync, 23));
}

#[test]
fn renamed_items_stay_with_the_engine() {
    let t = Top { src: "/a/x.txt".into(), dst: "/b/x.txt".into(), is_dir: false };
    assert!(can_run(&t));
    let t = Top { src: "/a/x.txt".into(), dst: "/a/x (2).txt".into(), is_dir: false };
    assert!(!can_run(&t));
}

#[test]
fn robocopy_command_for_a_folder_and_a_file() {
    let t = Top { src: "C:\\data\\photos\\".into(), dst: "D:\\backup\\photos".into(), is_dir: true };
    let c = command(Method::Robocopy, &t, Conflict::Skip, true, 16);
    let a: Vec<_> = c.get_args().map(|s| s.to_string_lossy().into_owned()).collect();
    assert_eq!(&a[..3], ["C:\\data\\photos", "D:\\backup\\photos", "/E"]);
    assert!(a.contains(&"/MT:16".to_string()) && a.contains(&"/XC".to_string()));
    assert!(a.contains(&"/FP".to_string()), "full paths, so the file being written can be found");
    let f = Top { src: "/d/a.iso".into(), dst: "/b/a.iso".into(), is_dir: false };
    let a: Vec<_> = command(Method::Robocopy, &f, Conflict::Overwrite, true, 4).get_args().map(|s| s.to_string_lossy().into_owned()).collect();
    assert_eq!(&a[..3], ["/d", "/b", "a.iso"]);
    assert!(!a.contains(&"/XC".to_string()));
}
