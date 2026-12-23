use super::*;

fn net(mount: &str, remote: &str) -> Drive {
    Drive { name: mount.into(), mount: mount.into(), fs: "smb".into(), total: 0, available: 0, media: Media::Network, removable: false, read_only: false, online: true, remote: Some(remote.into()) }
}

#[test]
fn signing_in_again_lets_go_of_all_first_then_connects_each_with_the_new_login() {
    let drives = [net(r"S:\", r"\\nas\games"), net(r"T:\", r"\\nas\media")];
    let mut seen: Vec<Vec<String>> = Vec::new();
    let out = relogin(&drives, &[r"S:\".into(), r"T:\".into()], "me", "pw", &|_| false, &mut |a| {
        seen.push(a);
        Ok(String::new())
    });
    assert!(out.iter().all(|o| o.ok));
    let verbs: Vec<&str> = seen.iter().map(|a| a.get(2).map(String::as_str).unwrap_or("")).collect();
    assert_eq!(&verbs[..2], ["/delete", "/delete"], "both are let go of before any is connected: {seen:?}");
    assert_eq!(seen[2], ["use", "S:", r"\\nas\games", "pw", "/user:me", "/persistent:yes"]);
    assert_eq!(seen[3], ["use", "T:", r"\\nas\media", "pw", "/user:me", "/persistent:yes"]);
}

#[test]
fn a_refused_login_puts_the_drive_back_as_it_was() {
    let drives = [net(r"S:\", r"\\nas\games")];
    let mut calls = 0;
    let out = relogin(&drives, &[r"S:\".into()], "me", "wrong", &|_| false, &mut |a| {
        calls += 1;
        if a.iter().any(|x| x == "/user:me") { Err("System error 1326 has occurred.".into()) } else { Ok(String::new()) }
    });
    assert!(!out[0].ok);
    let e = out[0].error.as_deref().unwrap();
    assert!(e.contains("1326") && e.contains("earlier sign-in"), "{e}");
    assert_eq!(calls, 3, "delete, failed connect, restore");
}

#[test]
fn a_drive_that_is_busy_or_unknown_is_left_alone() {
    let drives = [net(r"S:\", r"\\nas\games")];
    let mut ran = 0;
    let out = relogin(&drives, &[r"S:\".into(), r"Q:\".into()], "me", "pw", &|m| m == r"S:\", &mut |_| {
        ran += 1;
        Ok(String::new())
    });
    assert_eq!(ran, 0);
    assert!(out.iter().all(|o| !o.ok));
    assert!(out[0].error.as_deref().unwrap().contains("copy is using"));
}

#[test]
fn connecting_puts_the_password_before_the_switches() {
    assert_eq!(net_use_connect(Some("Z:"), r"\\nas\media", Some(("me", "pw"))), ["use", "Z:", r"\\nas\media", "pw", "/user:me", "/persistent:yes"]);
    assert_eq!(net_use_connect(Some("*"), r"\\nas\media", None), ["use", "*", r"\\nas\media", "/persistent:yes"]);
    assert_eq!(net_use_connect(None, r"\\nas\media", Some(("D\\me", ""))), ["use", r"\\nas\media", "", r"/user:D\me", "/persistent:yes"]);
}

#[test]
fn disconnecting_names_the_letter_or_share() {
    assert_eq!(net_use_delete("Z:\\"), ["use", "Z:", "/delete", "/y"]);
    assert_eq!(net_use_delete(r"\\nas\media"), ["use", r"\\nas\media", "/delete", "/y"]);
}

#[test]
fn letters_and_servers_are_read_from_mounts_and_addresses() {
    assert_eq!(drive_letter_of(r"z:\"), Some("Z:".into()));
    assert_eq!(drive_letter_of(r"\\nas\media"), None);
    assert_eq!(unc_server(r"\\nas\media"), Some("nas"));
    assert_eq!(unc_server("nas:/export"), None);
}
