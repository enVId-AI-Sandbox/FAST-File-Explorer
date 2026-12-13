//! macOS privacy protection ("TCC"): which folders ask the person for permission, and whether the app has been
//! given access to everything at once (Full Disk Access).
//!
//! Without that one permission macOS asks separately for Desktop, Documents, Downloads, Music, Photos, iCloud Drive,
//! every removable and network volume, and other apps' data, each time something *opens* them. A file manager that
//! indexes the disk, sizes folders and watches them in the background would trigger a prompt for each. So:
//!
//! * background work (search index, disk usage, folder sizes, listing preload, folder watching) never enters a
//!   protected folder unless the app has full access; [`background_ok`] answers that;
//! * what the person opens themselves still works, and macOS asks at most once per kind of folder;
//! * the app asks for the one permission itself, once (first run, or the first launch after this was added), and
//!   Settings keeps the buttons for later.
//!
//! On every other system nothing is protected and every function says "yes".

use serde::Serialize;
use std::path::{Path, PathBuf};
use std::sync::Mutex;
use std::time::{Duration, Instant};

/// A group of protected places the person can switch on or off for background work in Settings.
#[derive(Serialize, Debug, Clone, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct Category {
    pub id: &'static str,
    pub label: &'static str,
    /// Where it lives, for the settings page ("~/Documents").
    #[serde(rename = "where")]
    pub where_: String,
}

/// The categories, in the order the settings page lists them. Empty where nothing is protected.
pub fn categories() -> Vec<Category> {
    if !applies() {
        return Vec::new();
    }
    let c = |id, label, where_: &str| Category { id, label, where_: where_.to_string() };
    vec![
        c("desktop", "Desktop", "~/Desktop"),
        c("documents", "Documents", "~/Documents"),
        c("downloads", "Downloads", "~/Downloads"),
        c("media", "Music, Pictures and Movies", "~/Music, ~/Pictures, ~/Movies"),
        c("icloud", "iCloud Drive", "~/Library/Mobile Documents"),
        c("library", "Other apps' data", "~/Library"),
        c("volumes", "External and network drives", "/Volumes"),
    ]
}

/// The home folder, from the environment, which is how macOS sets it for a program started from Finder. (The `dirs`
/// crate is not built for phones and tablets, where this file must still compile and says "nothing is protected".)
fn home() -> Option<PathBuf> {
    std::env::var_os("HOME").filter(|h| !h.is_empty()).map(PathBuf::from)
}

/// True where this system protects folders the way macOS does.
pub fn applies() -> bool {
    cfg!(target_os = "macos")
}

/// Which category a path belongs to, or None when it is not protected. `home` is passed in so this can be tested.
pub fn category_of(path: &Path, home: Option<&Path>) -> Option<&'static str> {
    if let Ok(rest) = path.strip_prefix("/Volumes") {
        // /Volumes itself and the boot volume's link are fine to list; what is inside any other volume is protected.
        return if rest.as_os_str().is_empty() { None } else { Some("volumes") };
    }
    let home = home?;
    let rest = path.strip_prefix(home).ok()?;
    let mut parts = rest.components();
    let first = parts.next()?.as_os_str().to_str()?;
    match first {
        "Desktop" => Some("desktop"),
        "Documents" => Some("documents"),
        "Downloads" => Some("downloads"),
        "Music" | "Pictures" | "Movies" => Some("media"),
        "Library" => {
            let second = parts.next().and_then(|c| c.as_os_str().to_str());
            Some(if second == Some("Mobile Documents") { "icloud" } else { "library" })
        }
        _ => None,
    }
}

/// What the app can see of the protected places. Cached for a few seconds: asked on every listing, it must be cheap.
static PROBE: Mutex<Option<(Instant, bool)>> = Mutex::new(None);
const PROBE_FOR: Duration = Duration::from_secs(4);

/// Whether the app has been given access to everything. Always true where nothing is protected.
pub fn full_access() -> bool {
    if !applies() {
        return true;
    }
    let mut slot = PROBE.lock().unwrap_or_else(|e| e.into_inner());
    if let Some((at, v)) = *slot {
        if at.elapsed() < PROBE_FOR {
            return v;
        }
    }
    let v = probe();
    *slot = Some((Instant::now(), v));
    v
}

/// Forget the cached answer, so the next check looks again (after the person came back from System Settings).
pub fn recheck() -> bool {
    *PROBE.lock().unwrap_or_else(|e| e.into_inner()) = None;
    full_access()
}

/// Places readable ONLY with Full Disk Access, checked without ever showing a system prompt.
/// If any readable FDA-protected location opens cleanly, the process has Full Disk Access.
/// Only returns false when at least one location returned PermissionDenied and none opened.
fn probe() -> bool {
    let Some(home) = home() else { return true };
    let results = [
        std::fs::read_dir(home.join("Library/Safari")).map(|_| ()),
        std::fs::read_dir(home.join("Library/Mail")).map(|_| ()),
        std::fs::read_dir(home.join("Library/Messages")).map(|_| ()),
        std::fs::File::open("/Library/Application Support/com.apple.TCC/TCC.db").map(|_| ()),
    ];
    decide_all(&results)
}

fn decide_all(results: &[std::io::Result<()>]) -> bool {
    if results.iter().any(|r| r.is_ok()) {
        return true;
    }
    !results.iter().any(|r| matches!(r, Err(e) if e.kind() == std::io::ErrorKind::PermissionDenied))
}

#[cfg_attr(not(test), allow(dead_code))]
fn decide(first: std::io::Result<()>, second: impl FnOnce() -> std::io::Result<()>) -> bool {
    match first {
        Ok(()) => true,
        Err(e) if e.kind() == std::io::ErrorKind::PermissionDenied => false,
        Err(_) => match second() {
            Ok(()) => true,
            Err(e) => e.kind() != std::io::ErrorKind::PermissionDenied,
        },
    }
}

/// The result of asking for one kind of folder.
#[derive(Serialize, Debug, Clone, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct Asked {
    pub id: &'static str,
    pub label: &'static str,
    /// macOS said yes (or there was nothing to ask about).
    pub granted: bool,
}

/// The folders that ask on their own, one by one, in the order a person expects them.
const ASKED: [(&str, &str, &str); 6] = [
    ("desktop", "Desktop", "Desktop"),
    ("documents", "Documents", "Documents"),
    ("downloads", "Downloads", "Downloads"),
    ("music", "Music", "Music"),
    ("pictures", "Pictures", "Pictures"),
    ("movies", "Movies", "Movies"),
];

/// Without Full Disk Access: open each of the usual folders once, right now, so macOS shows all of its questions
/// together instead of scattering them over the next days. The answers are remembered by macOS. Nothing is read
/// from the folders; one listing is enough to make the question appear. External and network drives are not
/// included, because those ask per drive, and only when one is used.
pub fn ask_for_folders() -> Vec<Asked> {
    if !applies() {
        return Vec::new();
    }
    match home() {
        Some(home) => ask_in(&home),
        None => Vec::new(),
    }
}

fn ask_in(home: &Path) -> Vec<Asked> {
    let mut out: Vec<Asked> = ASKED
        .iter()
        .map(|&(id, label, dir)| {
            let found = std::fs::read_dir(home.join(dir)).map(|_| ());
            // A folder that is not there is not a refusal.
            Asked { id, label, granted: !matches!(&found, Err(e) if e.kind() == std::io::ErrorKind::PermissionDenied) }
        })
        .collect();
    let icloud = std::fs::read_dir(home.join("Library/Mobile Documents")).map(|_| ());
    out.push(Asked { id: "icloud", label: "iCloud Drive", granted: !matches!(&icloud, Err(e) if e.kind() == std::io::ErrorKind::PermissionDenied) });
    out
}

/// May background work look inside `path`? `off` holds the category ids the person switched off in Settings.
pub fn background_ok(path: &Path, off: &[String]) -> bool {
    if !applies() {
        return true;
    }
    background_ok_with(path, off, home().as_deref(), full_access, granted)
}

/// A category is open to background work when the person has not switched it off and the app can really open it: through
/// Full Disk Access, or because that folder was allowed (which macOS applies to everything inside it, to any depth).
fn background_ok_with(path: &Path, off: &[String], home: Option<&Path>, full: impl Fn() -> bool, was_granted: impl Fn(&str) -> bool) -> bool {
    match category_of(path, home) {
        None => true,
        Some(cat) => !off.iter().any(|o| o == cat) && (full() || was_granted(cat)),
    }
}

/// The folders background work must stay out of, as absolute paths (for a scan's skip list).
pub fn skip_list(off: &[String]) -> Vec<PathBuf> {
    if !applies() {
        return Vec::new();
    }
    let Some(home) = home() else { return Vec::new() };
    let all = [
        ("desktop", home.join("Desktop")),
        ("documents", home.join("Documents")),
        ("downloads", home.join("Downloads")),
        ("media", home.join("Music")),
        ("media", home.join("Pictures")),
        ("media", home.join("Movies")),
        ("icloud", home.join("Library/Mobile Documents")),
        ("library", home.join("Library")),
    ];
    let full = full_access();
    all.into_iter().filter(|(cat, _)| off.iter().any(|o| o == cat) || !(full || granted(cat))).map(|(_, p)| p).collect()
}

/// Mounted volumes background work must stay out of (everything under /Volumes except the system disk's link).
pub fn blocked_volumes(off: &[String]) -> bool {
    applies() && !(full_access() && !off.iter().any(|o| o == "volumes"))
}

/// The panes of System Settings the app can open.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Pane {
    FullDisk,
    FilesAndFolders,
    Photos,
    Media,
}

impl Pane {
    pub fn parse(s: &str) -> Option<Pane> {
        match s {
            "fullDisk" => Some(Pane::FullDisk),
            "files" => Some(Pane::FilesAndFolders),
            "photos" => Some(Pane::Photos),
            "media" => Some(Pane::Media),
            _ => None,
        }
    }

    fn anchor(self) -> &'static str {
        match self {
            Pane::FullDisk => "Privacy_AllFiles",
            Pane::FilesAndFolders => "Privacy_FilesAndFolders",
            Pane::Photos => "Privacy_Photos",
            Pane::Media => "Privacy_Media",
        }
    }
}

/// The address `open` is given for a pane.
pub fn pane_url(pane: Pane) -> String {
    format!("x-apple.systempreferences:com.apple.preference.security?{}", pane.anchor())
}

/// Open a pane of System Settings. Does nothing, and says so, on other systems.
pub fn open_pane(pane: Pane) -> crate::Result<()> {
    if !applies() {
        return Err(crate::CoreError::Invalid("this system has no such settings".into()));
    }
    // Looking at what the app is allowed also makes the app appear in the list for the person to switch on.
    let _ = recheck();
    std::process::Command::new("open").arg(pane_url(pane)).spawn().map(|_| ()).map_err(|e| crate::CoreError::Invalid(e.to_string()))
}

/// The app's own bundle ("…/FAST File Explorer.app"), found from the running program, so the person can drag it into
/// the Full Disk Access list when it is not there yet.
pub fn app_bundle() -> Option<PathBuf> {
    let exe = std::env::current_exe().ok()?;
    exe.ancestors().find(|p| p.extension().is_some_and(|e| e == "app")).map(|p| p.to_path_buf())
}

/// Why a permission given to this copy of the app would not count, when that can be told from where it runs. macOS keys
/// every permission to the app's identity and place: a copy run straight from a disk image or a download is moved to a
/// random place first ("App Translocation"), so switching it on in System Settings never matches the running app.
pub fn location_problem(app: &Path, home: Option<&Path>) -> Option<&'static str> {
    let s = app.to_string_lossy();
    if s.contains("/AppTranslocation/") {
        return Some("The app is running from a temporary place macOS made for it, because it was opened straight from the download. Quit it, drag FAST File Explorer into the Applications folder, and open it from there. Permissions only stick for an app that lives in Applications.");
    }
    if s.starts_with("/Volumes/") {
        return Some("The app is running from a disk image or an external drive. Drag it into the Applications folder, eject the disk image, and open it from Applications. Permissions only stick for an app that lives there.");
    }
    if let Some(home) = home {
        if app.starts_with(home.join("Downloads")) {
            return Some("The app is running from the Downloads folder. Drag it into the Applications folder and open it from there. Permissions only stick for an app that stays in one place.");
        }
    }
    None
}

/// How steady the app's identity is, which decides whether a permission given once survives an update.
#[derive(Serialize, Debug, Clone, Copy, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub enum Identity {
    /// Signed with a certificate: the same app after every update.
    Stable,
    /// No developer signature: macOS knows this exact build and nothing else, so a permission is forgotten at the next update
    /// (and a switch that looks on in System Settings can belong to an earlier build).
    PerBuild,
    /// Could not be told.
    Unknown,
}

/// What a designated requirement says about the identity (the text `codesign -dr -` prints).
pub fn classify_requirement(text: &str) -> Identity {
    let t = text.trim();
    if t.is_empty() || t.contains("not signed") {
        return Identity::PerBuild;
    }
    if !t.contains("designated =>") {
        return Identity::Unknown;
    }
    if t.contains("cdhash") && !t.contains("certificate") && !t.contains("anchor") {
        Identity::PerBuild
    } else {
        Identity::Stable
    }
}

/// The text of the running app's designated requirement (what macOS remembers a permission against), looked up once.
/// Empty where there is none to read.
fn requirement() -> &'static str {
    static TEXT: std::sync::OnceLock<String> = std::sync::OnceLock::new();
    TEXT.get_or_init(|| {
        let Some(app) = app_bundle().filter(|_| applies()) else { return String::new() };
        match std::process::Command::new("/usr/bin/codesign").args(["-d", "-r", "-"]).arg(&app).output() {
            // The requirement is printed on stdout; "not signed" goes to stderr.
            Ok(o) => format!("{}{}", String::from_utf8_lossy(&o.stdout), String::from_utf8_lossy(&o.stderr)),
            Err(_) => String::new(),
        }
    })
}

/// The running app's identity kind.
pub fn identity() -> Identity {
    if !applies() {
        return Identity::Stable;
    }
    if app_bundle().is_none() {
        return Identity::Unknown;
    }
    classify_requirement(requirement())
}

/// A short name for who macOS thinks this app is. It is the same after an update when the app is signed with a
/// certificate and different for every build when it is not, which is exactly when macOS forgets permissions, so what
/// the app remembers about them is trusted only while this is unchanged.
pub fn identity_token() -> String {
    requirement().lines().find(|l| l.contains("designated =>")).unwrap_or("").trim().to_string()
}

/// The kinds of folder the person allowed one by one (ids from [`categories`]), as far as is remembered.
static GRANTED: Mutex<Vec<String>> = Mutex::new(Vec::new());

/// Load what was remembered. Ignored (and forgotten) when it was remembered for a different build of the app, because
/// macOS has forgotten it too then.
pub fn set_granted_from(ids: &[String], token: &str) {
    let mut slot = GRANTED.lock().unwrap_or_else(|e| e.into_inner());
    if ids.is_empty() || !applies() {
        slot.clear();
        return;
    }
    *slot = if !token.is_empty() && token == identity_token() { ids.to_vec() } else { Vec::new() };
}

fn granted(cat: &str) -> bool {
    GRANTED.lock().unwrap_or_else(|e| e.into_inner()).iter().any(|g| g == cat)
}

/// The category ids that were allowed, from the answers to [`ask_for_folders`]. Music, Pictures and Movies are one
/// category and count only when all three were allowed.
pub fn granted_ids(asked: &[Asked]) -> Vec<String> {
    let ok = |id: &str| asked.iter().find(|a| a.id == id).is_some_and(|a| a.granted);
    let mut out: Vec<String> = ["desktop", "documents", "downloads", "icloud"].iter().filter(|id| ok(id)).map(|s| s.to_string()).collect();
    if ok("music") && ok("pictures") && ok("movies") {
        out.push("media".into());
    }
    out
}

/// The problem with where the running app is, if any (see [`location_problem`]).
pub fn running_location_problem() -> Option<&'static str> {
    if !applies() {
        return None;
    }
    location_problem(&app_bundle()?, home().as_deref())
}

/// Forget the Full Disk Access entry macOS holds for this app, so it can be switched on again from scratch. An entry that
/// shows as on but belongs to an earlier build of the app (builds without a developer signature get a new identity
/// each time) is switched on and still does nothing; removing it is the fix.
/// When `interactive` is true and unprivileged `tccutil` fails (or cannot remove a system-wide FDA row), prompts for
/// administrator permission via AppleScript so the stale `/Library/Application Support/com.apple.TCC` entry is cleared.
pub fn reset_grant(app_id: &str) -> crate::Result<()> {
    reset_grant_with(app_id, false)
}

pub fn reset_grant_with(app_id: &str, interactive: bool) -> crate::Result<()> {
    if !applies() {
        return Err(crate::CoreError::Invalid("this system has no such settings".into()));
    }
    if app_id.is_empty() || !app_id.chars().all(|c| c.is_ascii_alphanumeric() || c == '.' || c == '-') {
        return Err(crate::CoreError::Invalid("the app has no usable identifier".into()));
    }
    let out = std::process::Command::new("tccutil")
        .args(["reset", "SystemPolicyAllFiles", app_id])
        .output()
        .map_err(|e| crate::CoreError::Invalid(format!("could not run tccutil: {e}")))?;
    if out.status.success() && !interactive {
        let _ = recheck();
        return Ok(());
    }
    if interactive {
        // System-wide Full Disk Access rows on modern macOS often require admin privileges to clear cleanly.
        let script = format!("do shell script \"/usr/bin/tccutil reset SystemPolicyAllFiles {app_id}\" with administrator privileges");
        let admin = std::process::Command::new("osascript").args(["-e", &script]).output();
        let _ = recheck();
        if admin.as_ref().is_ok_and(|o| o.status.success()) || out.status.success() {
            return Ok(());
        }
        if let Ok(o) = admin {
            let msg = String::from_utf8_lossy(&o.stderr).trim().to_string();
            if !msg.is_empty() {
                return Err(crate::CoreError::Invalid(msg));
            }
        }
    }
    let _ = recheck();
    if out.status.success() {
        Ok(())
    } else {
        Err(crate::CoreError::Invalid(format!("macOS did not reset it: {}", String::from_utf8_lossy(&out.stderr).trim())))
    }
}

/// Start the app again through Launch Services, the way a double-click does. A copy started directly by the old process
/// (what a plain re-exec does) can be judged by macOS as a stranger's child, and not get the permissions just given.
/// False when this is not a bundled app, so the caller restarts the usual way.
pub fn relaunch() -> bool {
    let Some(app) = app_bundle().filter(|_| applies()) else { return false };
    // After the old process is gone: `open -n` would otherwise find it still running.
    std::process::Command::new("/bin/sh")
        .arg("-c")
        .arg("sleep 1; exec /usr/bin/open -n \"$0\"")
        .arg(app)
        .spawn()
        .is_ok()
}

/// Show the app in Finder, selected.
pub fn reveal_app() -> crate::Result<()> {
    let Some(app) = app_bundle() else { return Err(crate::CoreError::Invalid("the app is not running from an application bundle".into())) };
    std::process::Command::new("open").arg("-R").arg(app).spawn().map(|_| ()).map_err(|e| crate::CoreError::Invalid(e.to_string()))
}

#[cfg(test)]
mod tests {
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
}
