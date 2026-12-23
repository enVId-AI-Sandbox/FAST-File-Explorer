use super::*;
use std::io::{Error, ErrorKind};

const HOME: &str = "/Users/ada";

#[test]
fn a_folder_allowed_one_by_one_is_open_to_everything_inside_it() {
    let home = Some(Path::new(HOME));
    let only_documents = |c: &str| c == "documents";
    let no = || false;
    assert!(background_ok_with(Path::new("/Users/ada/Documents"), &[], home, no, only_documents));
    assert!(background_ok_with(Path::new("/Users/ada/Documents/a/b/c/d.txt"), &[], home, no, only_documents));
    assert!(!background_ok_with(Path::new("/Users/ada/Desktop/x"), &[], home, no, only_documents));
    // switched off in Settings: stays out even though it was allowed
    assert!(!background_ok_with(Path::new("/Users/ada/Documents/a"), &["documents".to_string()], home, no, only_documents));
}

#[test]
fn answers_become_category_ids() {
    let a = |id: &'static str, granted| Asked { id, label: id, granted };
    let ids = granted_ids(&[a("desktop", true), a("documents", false), a("downloads", true), a("music", true), a("pictures", true), a("movies", false), a("icloud", true)]);
    assert_eq!(ids, vec!["desktop", "downloads", "icloud"]);
    let all = granted_ids(&[a("music", true), a("pictures", true), a("movies", true)]);
    assert_eq!(all, vec!["media"]);
}

#[test]
fn the_identity_is_read_from_the_requirement() {
    assert_eq!(classify_requirement("Executable=/x/y\ndesignated => cdhash H\"abc123\"\n"), Identity::PerBuild);
    assert_eq!(classify_requirement("designated => identifier \"dev.x\" and certificate leaf = H\"abc\""), Identity::Stable);
    assert_eq!(classify_requirement("designated => identifier \"dev.x\" and anchor apple generic and certificate leaf[subject.OU] = \"TEAM\""), Identity::Stable);
    assert_eq!(classify_requirement("/x/y: code object is not signed at all"), Identity::PerBuild);
    assert_eq!(classify_requirement("something unexpected"), Identity::Unknown);
}

#[test]
fn a_misplaced_app_is_named() {
    let home = Some(Path::new(HOME));
    assert!(location_problem(Path::new("/Applications/FAST File Explorer.app"), home).is_none());
    assert!(location_problem(Path::new("/Users/ada/Applications/FAST File Explorer.app"), home).is_none());
    assert!(location_problem(Path::new("/private/var/folders/x/AppTranslocation/ABC/d/FAST.app"), home).is_some());
    assert!(location_problem(Path::new("/Volumes/FAST File Explorer/FAST.app"), home).is_some());
    assert!(location_problem(Path::new("/Users/ada/Downloads/FAST.app"), home).is_some());
}

#[test]
fn asking_for_folders_lists_each_and_treats_missing_ones_as_fine() {
    let dir = tempfile::tempdir().unwrap();
    std::fs::create_dir(dir.path().join("Desktop")).unwrap();
    let got = ask_in(dir.path());
    assert_eq!(got.len(), 7);
    assert!(got.iter().all(|a| a.granted), "{got:?}");
    assert_eq!(got[0].id, "desktop");
    assert_eq!(got[6].id, "icloud");
}

fn cat(p: &str) -> Option<&'static str> {
    category_of(Path::new(p), Some(Path::new(HOME)))
}

#[test]
fn protected_places_are_named() {
    assert_eq!(cat("/Users/ada/Documents"), Some("documents"));
    assert_eq!(cat("/Users/ada/Documents/work/a.txt"), Some("documents"));
    assert_eq!(cat("/Users/ada/Desktop"), Some("desktop"));
    assert_eq!(cat("/Users/ada/Downloads/x.zip"), Some("downloads"));
    assert_eq!(cat("/Users/ada/Music/Music/Library"), Some("media"));
    assert_eq!(cat("/Users/ada/Pictures"), Some("media"));
    assert_eq!(cat("/Users/ada/Movies"), Some("media"));
    assert_eq!(cat("/Users/ada/Library/Mobile Documents/com~apple~CloudDocs"), Some("icloud"));
    assert_eq!(cat("/Users/ada/Library/Mail"), Some("library"));
    assert_eq!(cat("/Volumes/Backup/photos"), Some("volumes"));
}

#[test]
fn ordinary_places_are_not_protected() {
    assert_eq!(cat("/Users/ada"), None);
    assert_eq!(cat("/Users/ada/Projects/app"), None);
    assert_eq!(cat("/Users/ada/DocumentsOld"), None);
    assert_eq!(cat("/Applications"), None);
    assert_eq!(cat("/Volumes"), None);
    assert_eq!(cat("/tmp/x"), None);
}

#[test]
fn without_full_access_nothing_protected_is_entered_in_the_background() {
    let no = || false;
    assert!(!background_ok_with(Path::new("/Users/ada/Documents"), &[], Some(Path::new(HOME)), no, |_| false));
    assert!(!background_ok_with(Path::new("/Volumes/USB/a"), &[], Some(Path::new(HOME)), no, |_| false));
    assert!(background_ok_with(Path::new("/Users/ada/Projects"), &[], Some(Path::new(HOME)), no, |_| false));
}

#[test]
fn with_full_access_everything_is_allowed_except_what_the_person_switched_off() {
    let yes = || true;
    let off = vec!["downloads".to_string()];
    assert!(background_ok_with(Path::new("/Users/ada/Documents"), &off, Some(Path::new(HOME)), yes, |_| false));
    assert!(!background_ok_with(Path::new("/Users/ada/Downloads/a"), &off, Some(Path::new(HOME)), yes, |_| false));
}

#[test]
fn only_a_refusal_means_no_access() {
    let refused = || Err(Error::from(ErrorKind::PermissionDenied));
    let missing = || Err(Error::from(ErrorKind::NotFound));
    assert!(decide(Ok(()), refused));
    assert!(!decide(refused(), || Ok(())));
    assert!(decide(missing(), || Ok(())));
    assert!(!decide(missing(), refused));
    assert!(decide(missing(), missing), "nothing to judge by: assume access");
    assert!(decide_all(&[refused(), Ok(())]), "any open FDA location proves access");
    assert!(!decide_all(&[missing(), refused(), missing()]));
    assert!(decide_all(&[missing(), missing()]));
}

#[test]
fn panes_have_addresses() {
    assert_eq!(pane_url(Pane::FullDisk), "x-apple.systempreferences:com.apple.preference.security?Privacy_AllFiles");
    assert_eq!(Pane::parse("files"), Some(Pane::FilesAndFolders));
    assert_eq!(Pane::parse("nope"), None);
}

#[test]
fn other_systems_are_never_held_back() {
    if !applies() {
        assert!(full_access());
        assert!(background_ok(Path::new("/anything"), &[]));
        assert!(skip_list(&[]).is_empty());
        assert!(categories().is_empty());
    }
}
