use super::*;
use serde_json::json;

fn art(id: u64, name: &str, branch: &str, sha: &str, created: &str, expired: bool) -> Value {
    json!({"id": id, "name": name, "size_in_bytes": 1000 + id, "archive_download_url": format!("https://api.github.com/x/{id}/zip"), "expired": expired, "created_at": created, "digest": "sha256:ABCD", "workflow_run": {"id": 70 + id, "head_branch": branch, "head_sha": sha}})
}

#[test]
fn picks_the_newest_build_for_this_branch() {
    let n = "fast-file-explorer-build-windows-x64";
    let list = json!({"artifacts": [
        art(1, n, "main", "aaa", "2026-11-14T10:00:00Z", false),
        art(2, n, "feature", "bbb", "2026-11-15T10:00:00Z", false),
        art(3, "other", "main", "ccc", "2026-11-15T11:00:00Z", false),
        art(4, n, "main", "ddd", "2026-11-15T09:00:00Z", false),
        art(5, n, "main", "eee", "2026-11-15T12:00:00Z", true),
    ]});
    let l = pick_latest(&list, n, "main").unwrap();
    assert_eq!((l.sha.as_str(), l.artifact_id, l.run_id), ("ddd", 4, 74), "newest unexpired build of that name on that branch");
    assert_eq!(l.digest.as_deref(), Some("sha256:ABCD"));
    assert!(pick_latest(&list, n, "nope").is_none());
    assert!(pick_latest(&json!({"message": "Not Found"}), n, "main").is_none());
}

fn release(tag: &str, commit: &str, at: &str, files: &[&str]) -> Value {
    json!({"tag_name": tag, "target_commitish": commit, "draft": false, "prerelease": false, "published_at": at,
        "assets": files.iter().enumerate().map(|(i, f)| json!({"id": i + 1, "name": f, "size": 5000, "digest": "sha256:AB", "browser_download_url": format!("https://github.com/o/r/releases/download/{tag}/{f}")})).collect::<Vec<_>>()})
}
const FILES: &[&str] = &["FAST.File.Explorer_0.3.0_x64-setup.exe", "FAST.File.Explorer_0.3.0_x64_en-US.msi", "FAST.File.Explorer_0.3.0_arm64-setup.exe", "FAST.File.Explorer_0.3.0_amd64.AppImage", "FAST.File.Explorer_0.3.0_amd64.deb", "FAST.File.Explorer-0.3.0-1.x86_64.rpm", "FAST.File.Explorer_0.3.0_aarch64.AppImage", "FAST.File.Explorer_0.3.0_universal.dmg", "notes.txt"];

#[test]
fn picks_the_right_file_of_a_release() {
    let assets = release("v0.3.0", "main", "2026-11-15T10:00:00Z", FILES)["assets"].as_array().unwrap().clone();
    let name = |t: Target| pick_asset(&assets, t).unwrap()["name"].as_str().unwrap().to_string();
    assert_eq!(name(Target { os: "windows", arm: false, appimage: false }), "FAST.File.Explorer_0.3.0_x64-setup.exe");
    assert_eq!(name(Target { os: "windows", arm: true, appimage: false }), "FAST.File.Explorer_0.3.0_arm64-setup.exe");
    assert_eq!(name(Target { os: "linux", arm: false, appimage: true }), "FAST.File.Explorer_0.3.0_amd64.AppImage");
    assert_eq!(name(Target { os: "linux", arm: false, appimage: false }), "FAST.File.Explorer_0.3.0_amd64.deb");
    assert_eq!(name(Target { os: "linux", arm: true, appimage: true }), "FAST.File.Explorer_0.3.0_aarch64.AppImage");
    assert_eq!(name(Target { os: "macos", arm: true, appimage: false }), "FAST.File.Explorer_0.3.0_universal.dmg");
    let split_mac = [
        json!({"id": 1, "name": "FAST.File.Explorer_42.3.0_aarch64.dmg", "size": 5000, "browser_download_url": "https://github.com/o/r/releases/download/v42.3/arm.dmg"}),
        json!({"id": 2, "name": "FAST.File.Explorer_42.3.0_x64.dmg", "size": 5000, "browser_download_url": "https://github.com/o/r/releases/download/v42.3/x64.dmg"}),
    ];
    assert_eq!(pick_asset(&split_mac, Target { os: "macos", arm: true, appimage: false }).unwrap()["name"], "FAST.File.Explorer_42.3.0_aarch64.dmg");
    assert_eq!(pick_asset(&split_mac, Target { os: "macos", arm: false, appimage: false }).unwrap()["name"], "FAST.File.Explorer_42.3.0_x64.dmg");
    assert!(pick_asset(&assets[8..], Target { os: "windows", arm: false, appimage: false }).is_none());
}

#[test]
fn picks_the_newest_published_release() {
    let sha = "0123456789abcdef0123456789abcdef01234567";
    let list = json!([
        {"tag_name": "v0.9.0", "draft": true, "prerelease": false, "assets": release("v0.9.0", "main", "2026-11-16T00:00:00Z", FILES)["assets"]},
        {"tag_name": "v0.8.0", "draft": false, "prerelease": true, "published_at": "2026-11-16T00:00:00Z", "assets": release("v0.8.0", "main", "x", FILES)["assets"]},
        release("v0.3.0", sha, "2026-11-15T10:00:00Z", FILES),
        release("v0.2.0", "main", "2026-11-10T10:00:00Z", FILES),
        release("v0.4.0", "main", "2026-11-17T10:00:00Z", &["only-a-source.zip"]),
    ]);
    let t = Target { os: "windows", arm: false, appimage: false };
    let l = pick_release(&list, t).unwrap();
    assert_eq!((l.source, l.version.as_deref(), l.sha.as_str()), (Source::Release, Some("0.3.0"), sha), "no drafts, pre-releases or releases without an installer");
    assert!(l.download_url.ends_with("x64-setup.exe") && l.name.ends_with("x64-setup.exe"));
    assert_eq!(pick_release(&json!([release("v0.2.0", "main", "t", FILES)]), t).unwrap().sha, "", "a branch name is not a commit");
    assert!(pick_release(&json!({"message": "Not Found"}), t).is_none());
}

#[test]
fn chooses_among_the_places_it_looked() {
    let sha_a = "a".repeat(40);
    let sha_b = "b".repeat(40);
    let rel = |ver: &str, sha: &str, at: &str| Latest { source: Source::Release, version: Some(ver.into()), run_id: 0, artifact_id: 1, sha: sha.into(), branch: "main".into(), created_at: at.into(), size: 1, name: "x".into(), download_url: "u".into(), digest: None };
    let act = |sha: &str, at: &str| Latest { source: Source::Actions, version: None, ..rel("", sha, at) };
    // By commit id when both sides have one.
    assert_eq!(newer_than_running(Some(&sha_a), "0.2.0", None, &rel("0.2.0", &sha_a, "t")), Newer::No);
    assert_eq!(newer_than_running(Some(&sha_a), "0.2.0", None, &rel("0.2.1", &sha_b, "t")), Newer::Yes);
    // By version when this build does not know its commit, or the release does not name one.
    assert_eq!(newer_than_running(None, "0.2.0", None, &rel("0.2.1", "", "t")), Newer::Yes);
    assert_eq!(newer_than_running(None, "0.2.1", None, &rel("0.2.1", &sha_b, "t")), Newer::No);
    assert_eq!(newer_than_running(None, "0.2.1", None, &act(&sha_b, "t")), Newer::Unknown);
    // An older release is never an update, whatever its commit id (it used to be, and caused an update loop).
    assert_eq!(newer_than_running(Some(&sha_a), "0.10.3", None, &rel("0.10.1", &sha_b, "t")), Newer::No);
    assert_eq!(newer_than_running(Some(&sha_a), "0.10.3", None, &rel("0.10.4", &sha_b, "t")), Newer::Yes);
    // The date counts: a different build that is older than the running one is not an update; a newer one is.
    let built = 1_763_240_000; // 2025-11-15T21:33:20Z
    assert_eq!(newer_than_running(Some(&sha_a), "0.2.0", Some(built), &act(&sha_b, "2025-11-15T20:00:00Z")), Newer::No);
    assert_eq!(newer_than_running(Some(&sha_a), "0.2.0", Some(built), &act(&sha_b, "2025-11-15T22:00:00Z")), Newer::Yes);
    assert_eq!(newer_than_running(Some(&sha_a), "0.2.0", Some(built), &rel("0.2.1", &sha_b, "2025-11-15T20:00:00Z")), Newer::No);
    assert!(made_before("2025-11-15T20:00:00Z", Some(built)) && !made_before("2025-11-15T22:00:00Z", Some(built)) && !made_before("2025-11-15T20:00:00Z", None));
    // The newer of the two places wins; on a tie, the release.
    let (l, n) = best_of(vec![rel("0.3.0", &sha_b, "2026-11-15T10:00:00Z"), act(&"c".repeat(40), "2026-11-15T11:00:00Z")], Some(&sha_a), "0.2.0", None).unwrap();
    assert_eq!((l.source, n), (Source::Actions, Newer::Yes));
    let (l, _) = best_of(vec![act(&sha_b, "2026-11-15T10:00:00Z"), rel("0.3.0", &sha_b, "2026-11-15T10:00:00Z")], Some(&sha_a), "0.2.0", None).unwrap();
    assert_eq!(l.source, Source::Release);
    // Nothing newer: still reports the newest, as "not newer".
    let (l, n) = best_of(vec![rel("0.2.0", &sha_a, "2026-11-15T10:00:00Z")], Some(&sha_a), "0.2.0", None).unwrap();
    assert_eq!((l.version.as_deref(), n), (Some("0.2.0"), Newer::No));
    assert!(best_of(vec![], None, "0.2.0", None).is_none());
}

#[test]
fn compares_builds() {
    assert_eq!(is_newer(Some("abc"), "abc"), Newer::No);
    assert_eq!(is_newer(Some("ABC"), "abc"), Newer::No);
    assert_eq!(is_newer(Some("abc"), "def"), Newer::Yes);
    assert_eq!(is_newer(None, "def"), Newer::Unknown);
    assert_eq!(is_newer(Some(" "), "def"), Newer::Unknown);
    assert!(version_newer("0.2.0", "0.1.9") && version_newer("v1.0.0", "0.9.9") && !version_newer("0.2.0", "0.2.0") && !version_newer("x", "0.1.0"));
    assert!(version_newer("0.10.0", "0.9.0"), "numbers, not text");
    assert!(version_newer("37.13.0", "0.37.12") && version_newer("37.14", "37.13.0") && !version_newer("37.13", "37.13.0"));
}

#[test]
fn finds_the_installer_that_needs_no_questions() {
    let d = tempfile::tempdir().unwrap();
    std::fs::create_dir_all(d.path().join("nsis")).unwrap();
    std::fs::create_dir_all(d.path().join("msi")).unwrap();
    std::fs::write(d.path().join("msi/fast-file-explorer_0.2.0_x64_en-US.msi"), b"m").unwrap();
    std::fs::write(d.path().join("nsis/fast-file-explorer_0.2.0_x64-setup.exe"), b"e").unwrap();
    std::fs::write(d.path().join("readme.txt"), b"x").unwrap();
    let (p, k) = find_installer(d.path()).unwrap();
    assert_eq!(k, InstallerKind::Nsis);
    assert!(p.ends_with("fast-file-explorer_0.2.0_x64-setup.exe"));
    std::fs::remove_file(&p).unwrap();
    assert_eq!(find_installer(d.path()).unwrap().1, InstallerKind::Msi);
    let e = tempfile::tempdir().unwrap();
    assert!(find_installer(e.path()).is_none());
}

#[test]
fn reads_the_version_out_of_an_installer_name() {
    assert_eq!(version_in_name("fast-file-explorer_0.2.0_x64-setup.exe").as_deref(), Some("0.2.0"));
    assert_eq!(version_in_name("FAST_File_Explorer_1.10.3_amd64.AppImage").as_deref(), Some("1.10.3"));
    assert_eq!(version_in_name("setup.exe"), None);
}

#[test]
fn scripts_install_then_start_the_app() {
    let s = windows_script(Path::new(r"C:\tmp\fast setup.exe"), InstallerKind::Nsis, Path::new(r"C:\Apps\FAST\fast.exe"), Path::new(r"C:\tmp\result.txt"));
    assert!(s.contains(">\"C:\\tmp\\result.txt\" echo %errorlevel%"), "{s}");
    assert!(s.find("/S").unwrap() < s.find("echo %errorlevel%").unwrap() && s.find("echo %errorlevel%").unwrap() < s.find("start \"\"").unwrap());
    assert!(s.contains("\"C:\\tmp\\fast setup.exe\" /S") && s.contains("start \"\" \"C:\\Apps\\FAST\\fast.exe\""), "{s}");
    assert!(s.find("/S").unwrap() < s.find("start \"\"").unwrap());
    assert!(windows_script(Path::new("a.msi"), InstallerKind::Msi, Path::new("x.exe"), Path::new("r.txt")).contains("msiexec /i"));
    let m = macos_script(Path::new("/tmp/it's.dmg"), Path::new("/Applications/FAST File Explorer.app"), Path::new("/tmp/r.txt"));
    assert!(m.contains("'/tmp/it'\\''s.dmg'"), "{m}");
    assert!(m.contains("mv '/Applications/FAST File Explorer.app' '/Applications/FAST File Explorer.app.old'"), "{m}");
    assert!(m.contains("exec /usr/bin/open -n '/Applications/FAST File Explorer.app'"), "{m}");
    assert!(m.find("ditto").unwrap() < m.find(".app.old'").unwrap(), "the new copy is made before the old one is touched");
    let a = appimage_script(Path::new("/tmp/it's new.AppImage"), Path::new("/home/me/FAST.AppImage"));
    assert!(a.contains("'/tmp/it'\\''s new.AppImage'") && a.contains("exec '/home/me/FAST.AppImage'"), "{a}");
}

#[test]
fn unpacks_a_build_and_refuses_escaping_names() {
    use std::io::Write;
    let d = tempfile::tempdir().unwrap();
    let zip_path = d.path().join("build.zip");
    {
        let mut w = zip::ZipWriter::new(std::fs::File::create(&zip_path).unwrap());
        let o = zip::write::SimpleFileOptions::default();
        w.start_file("bundle/nsis/app-setup.exe", o).unwrap();
        w.write_all(b"installer").unwrap();
        w.finish().unwrap();
    }
    let out = d.path().join("out");
    unzip(&zip_path, &out).unwrap();
    assert_eq!(std::fs::read(out.join("bundle/nsis/app-setup.exe")).unwrap(), b"installer");
    assert_eq!(find_installer(&out).unwrap().1, InstallerKind::Nsis);
    let evil = d.path().join("evil.zip");
    {
        let mut w = zip::ZipWriter::new(std::fs::File::create(&evil).unwrap());
        w.start_file("../escape.txt", zip::write::SimpleFileOptions::default()).unwrap();
        w.write_all(b"x").unwrap();
        w.finish().unwrap();
    }
    assert!(unzip(&evil, &d.path().join("out2")).is_err());
    assert!(!d.path().join("escape.txt").exists());
}

#[test]
fn digests() {
    assert!(!digest_matches(None, "ff"));
    assert!(!digest_matches(Some(""), "ff"));
    assert!(!digest_matches(Some("sha256:"), "ff"));
    assert!(digest_matches(Some("sha256:FF"), "ff"));
    assert!(!digest_matches(Some("sha256:aa"), "ff"));
}

#[test]
fn detects_and_selects_mobile_release_packages() {
    assert_eq!(kind_of_name("FAST-File-Explorer-android.apk"), Some(InstallerKind::Apk));
    assert_eq!(kind_of_name("FAST-File-Explorer.IPA"), Some(InstallerKind::Ipa));
    let listing = serde_json::json!([
        {
            "tag_name": "v42.0.0",
            "draft": false,
            "prerelease": false,
            "published_at": "2026-12-06T00:00:00Z",
            "assets": [
                { "id": 10, "name": "FAST-File-Explorer-android.apk", "size": 25_000_000, "browser_download_url": "https://example.com/app.apk" },
                { "id": 11, "name": "FAST-File-Explorer-ios.ipa", "size": 22_000_000, "browser_download_url": "https://example.com/app.ipa" }
            ]
        }
    ]);
    let android = pick_release(&listing, Target { os: "android", arm: true, appimage: false }).unwrap();
    assert_eq!(android.version.as_deref(), Some("42.0.0"));
    assert_eq!(android.download_url, "https://example.com/app.apk");
    let ios = pick_release(&listing, Target { os: "ios", arm: true, appimage: false }).unwrap();
    assert_eq!(ios.download_url, "https://example.com/app.ipa");
}

#[test]
fn windows_update_script_clears_inherited_webview2_args_before_launch() {
    let script = windows_script(
        Path::new("C:\\tmp\\setup.exe"),
        InstallerKind::Nsis,
        Path::new("C:\\app\\fast.exe"),
        Path::new("C:\\tmp\\result.txt"),
    );
    assert!(script.contains("set \"WEBVIEW2_ADDITIONAL_BROWSER_ARGUMENTS=\""));
    let clear_pos = script.find("set \"WEBVIEW2_ADDITIONAL_BROWSER_ARGUMENTS=\"").unwrap();
    let start_pos = script.find("start \"\" \"C:\\app\\fast.exe\"").unwrap();
    assert!(clear_pos < start_pos);
}

#[test]
fn windows_script_doubles_percent_and_strips_quotes_and_newlines() {
    let s = windows_script(
        Path::new("C:\\tmp\\%PATH%\"evil\r\n.exe"),
        InstallerKind::Nsis,
        Path::new("C:\\app\\fast.exe"),
        Path::new("C:\\tmp\\result.txt"),
    );
    assert!(s.contains("%%PATH%%evil.exe"), "{s}");
    assert!(!s.contains("\"%PATH%\""), "{s}");
}
