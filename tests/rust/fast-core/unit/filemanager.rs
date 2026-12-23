use super::*;

fn args(list: &[&str]) -> Vec<String> {
    std::iter::once("app").chain(list.iter().copied()).map(String::from).collect()
}

#[test]
fn a_folder_opens_and_a_file_is_highlighted_in_its_folder() {
    let dir = tempfile::tempdir().unwrap();
    let file = dir.path().join("report.pdf");
    std::fs::write(&file, b"x").unwrap();
    let d = text(dir.path());

    assert_eq!(parse_launch(&args(&[&d]), dir.path()), vec![Launch { folder: d.clone(), select: vec![] }]);
    assert_eq!(
        parse_launch(&args(&[&text(&file)]), dir.path()),
        vec![Launch { folder: d.clone(), select: vec![text(&file)] }]
    );
    // Relative to where the command was run.
    assert_eq!(
        parse_launch(&args(&["report.pdf"]), dir.path()),
        vec![Launch { folder: d.clone(), select: vec![text(&file)] }]
    );
}

#[test]
fn an_archive_opens_like_a_folder_unless_it_is_to_be_shown() {
    let dir = tempfile::tempdir().unwrap();
    let zip = dir.path().join("fast-file-explorer-build.zip");
    std::fs::write(&zip, b"x").unwrap();
    assert_eq!(
        parse_launch(&args(&[&text(&zip)]), dir.path()),
        vec![Launch { folder: format!("archive://{}!/", text(&zip)), select: vec![] }]
    );
    // "Show in folder" still shows where it is.
    assert_eq!(
        parse_launch(&args(&["--select", &text(&zip)]), dir.path()),
        vec![Launch { folder: text(dir.path()), select: vec![text(&zip)] }]
    );
    assert!(is_archive_name("a.TAR.GZ") && is_archive_name("b.7z") && !is_archive_name(".zip") && !is_archive_name("zip") && !is_archive_name("notes.txt"));
}

#[test]
fn select_highlights_a_folder_in_its_parent() {
    let dir = tempfile::tempdir().unwrap();
    let sub = dir.path().join("Photos");
    std::fs::create_dir(&sub).unwrap();
    let want = vec![Launch { folder: text(dir.path()), select: vec![text(&sub)] }];
    assert_eq!(parse_launch(&args(&["--select", &text(&sub)]), dir.path()), want);
    assert_eq!(parse_launch(&args(&[&format!("--select={}", text(&sub))]), dir.path()), want);
    assert_eq!(parse_launch(&args(&[&format!("/select,{}", text(&sub))]), dir.path()), want);
}

#[test]
fn several_items_in_one_folder_become_one_request() {
    let dir = tempfile::tempdir().unwrap();
    let (a, b) = (dir.path().join("a.txt"), dir.path().join("b.txt"));
    std::fs::write(&a, b"").unwrap();
    std::fs::write(&b, b"").unwrap();
    let got = parse_launch(&args(&[&text(&a), &text(&b), &text(&a)]), dir.path());
    assert_eq!(got, vec![Launch { folder: text(dir.path()), select: vec![text(&a), text(&b)] }]);
}

#[test]
fn unknown_options_and_missing_things_do_no_harm() {
    let dir = tempfile::tempdir().unwrap();
    let gone = dir.path().join("deleted.zip");
    // A file that no longer exists still opens the folder it was in.
    assert_eq!(
        parse_launch(&args(&["--flag", "-psn_0_123", &text(&gone)]), dir.path()),
        vec![Launch { folder: text(dir.path()), select: vec![] }]
    );
    assert!(parse_launch(&args(&["--job-b64", "https://example.com/x"]), dir.path()).len() <= 1);
    assert!(parse_launch(&args(&[]), dir.path()).is_empty());
    assert!(parse_launch(&args(&["/no/such/place/at/all/file.txt"]), dir.path()).is_empty());
}

#[cfg(unix)]
#[test]
fn addresses_are_decoded() {
    assert_eq!(path_from_uri("file:///home/me/My%20Files/a%23b.txt"), Some(PathBuf::from("/home/me/My Files/a#b.txt")));
    assert_eq!(path_from_uri("file://localhost/tmp/x"), Some(PathBuf::from("/tmp/x")));
    assert_eq!(path_from_uri("file:///tmp/caf%C3%A9"), Some(PathBuf::from("/tmp/café")));
    assert_eq!(path_from_uri("file://otherhost/tmp/x"), None);
    assert_eq!(path_from_uri("https://example.com/"), None);
    assert_eq!(path_from_uri("file:///tmp/100%"), Some(PathBuf::from("/tmp/100%")));

    let dir = tempfile::tempdir().unwrap();
    let spaced = dir.path().join("two words");
    std::fs::create_dir(&spaced).unwrap();
    let uri = format!("file://{}", text(&spaced).replace(' ', "%20"));
    assert_eq!(parse_launch(&args(&[&uri]), dir.path()), vec![Launch { folder: text(&spaced), select: vec![] }]);
}

#[cfg(target_os = "linux")]
#[test]
fn the_app_is_taken_out_of_a_mimeapps_list_without_touching_the_rest() {
    let entry = imp::ENTRY;
    let list = format!(
        "[Default Applications]\ninode/directory={entry}\ntext/plain=org.gnome.gedit.desktop\n\n[Added Associations]\ninode/directory={entry};org.gnome.Nautilus.desktop;\n"
    );
    assert_eq!(
        imp::without_entry(&list),
        "[Default Applications]\ntext/plain=org.gnome.gedit.desktop\n\n[Added Associations]\ninode/directory=org.gnome.Nautilus.desktop;\n"
    );
}

/// A private message bus, when the machine has `dbus-daemon`; the test is skipped without it.
#[cfg(target_os = "linux")]
fn private_bus() -> Option<(std::process::Child, String)> {
    use std::io::BufRead;
    let mut child = std::process::Command::new("dbus-daemon")
        .args(["--session", "--nofork", "--print-address"])
        .stdout(std::process::Stdio::piped())
        .spawn()
        .ok()?;
    let mut line = String::new();
    std::io::BufReader::new(child.stdout.take()?).read_line(&mut line).ok()?;
    Some((child, line.trim().to_string()))
}

#[cfg(target_os = "linux")]
#[test]
fn show_in_folder_requests_from_other_apps_arrive() {
    let Some((mut bus, address)) = private_bus() else { return };
    let dir = tempfile::tempdir().unwrap();
    let file = dir.path().join("my download.zip");
    std::fs::write(&file, b"x").unwrap();

    let (tx, rx) = std::sync::mpsc::channel();
    let served = service::serve(Some(&address), move |l| tx.send(l).unwrap()).unwrap();
    assert!(served.owner);

    // What a browser does for "Show in folder".
    let caller = zbus::blocking::connection::Builder::address(address.as_str()).unwrap().build().unwrap();
    let uri = format!("file://{}", text(&file).replace(' ', "%20"));
    let call = |method: &str, uri: &str| {
        caller
            .call_method(
                Some("org.freedesktop.FileManager1"),
                "/org/freedesktop/FileManager1",
                Some("org.freedesktop.FileManager1"),
                method,
                &(vec![uri.to_string()], ""),
            )
            .unwrap();
        rx.recv_timeout(std::time::Duration::from_secs(5)).unwrap()
    };
    assert_eq!(call("ShowItems", &uri), vec![Launch { folder: text(dir.path()), select: vec![text(&file)] }]);
    let folder_uri = format!("file://{}", text(dir.path()));
    assert_eq!(call("ShowFolders", &folder_uri), vec![Launch { folder: text(dir.path()), select: vec![] }]);

    // Giving the service up frees the name for the next file manager.
    drop(served);
    let free = caller.request_name_with_flags("org.freedesktop.FileManager1", zbus::fdo::RequestNameFlags::DoNotQueue.into()).unwrap();
    assert_eq!(free, zbus::fdo::RequestNameReply::PrimaryOwner);
    let _ = bus.kill();
    let _ = bus.wait();
}

/// Changes real settings, so it only runs when asked, with a throwaway home folder:
/// `HOME=/tmp/x XDG_CONFIG_HOME=/tmp/x/.config XDG_DATA_HOME=/tmp/x/.local/share cargo test -p fast-core becoming -- --ignored`
#[cfg(target_os = "linux")]
#[test]
#[ignore = "changes the default file manager of whoever runs it"]
fn becoming_the_default_and_giving_it_back() {
    let home = PathBuf::from(std::env::var_os("HOME").unwrap());
    assert!(home.starts_with("/tmp"), "run this with a throwaway HOME");
    let apps = home.join(".local/share/applications");
    std::fs::create_dir_all(&apps).unwrap();
    // A file manager that was the default before.
    std::fs::write(apps.join("old-fm.desktop"), "[Desktop Entry]\nType=Application\nName=Old\nExec=/bin/true %U\nMimeType=inode/directory;\n").unwrap();
    assert!(std::process::Command::new("xdg-mime").args(["default", "old-fm.desktop", "inode/directory"]).status().unwrap().success());

    let saved = home.join("note.json");
    let exe = std::env::var_os("FAST_EXE").map(PathBuf::from).unwrap_or_else(|| PathBuf::from("/bin/true"));
    assert!(!status(&saved).active);
    let on = set_default(&saved, &exe, "dev.envid.fastfileexplorer").unwrap();
    assert!(on.active);
    assert_eq!(on.previous.as_deref(), Some("old-fm.desktop"));
    assert!(apps.join(imp::ENTRY).is_file());
    assert!(home.join(".local/share/dbus-1/services/org.freedesktop.FileManager1.service").is_file());
    // Doing it twice keeps the note of what was there first.
    assert_eq!(set_default(&saved, &exe, "x").unwrap().previous.as_deref(), Some("old-fm.desktop"));

    if std::env::var_os("FAST_KEEP").is_some() {
        return;
    }
    let off = restore(&saved).unwrap();
    assert!(!off.active);
    assert!(!apps.join(imp::ENTRY).exists());
    assert!(!home.join(".local/share/dbus-1/services/org.freedesktop.FileManager1.service").exists());
    let out = std::process::Command::new("xdg-mime").args(["query", "default", "inode/directory"]).output().unwrap();
    assert_eq!(String::from_utf8_lossy(&out.stdout).trim(), "old-fm.desktop");
    let list = std::fs::read_to_string(home.join(".config/mimeapps.list")).unwrap();
    assert!(!list.contains(imp::ENTRY), "{list}");
}

#[cfg(target_os = "linux")]
#[test]
fn program_paths_with_spaces_are_quoted() {
    assert!(imp::entry_text(Path::new("/usr/bin/fast-file-explorer")).contains("Exec=/usr/bin/fast-file-explorer %U\n"));
    let exe = Path::new("/opt/FAST File Explorer/fast-file-explorer");
    assert!(imp::entry_text(exe).contains("Exec=\"/opt/FAST File Explorer/fast-file-explorer\" %U\n"));
    assert!(imp::entry_text(exe).contains("MimeType=inode/directory;\n"));
    assert!(imp::service_text(exe).contains("Name=org.freedesktop.FileManager1\nExec=\"/opt/FAST File Explorer/fast-file-explorer\"\n"));
}
