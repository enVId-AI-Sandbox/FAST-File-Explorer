//! Updating the app from the builds its repository's workflow publishes. This file holds what
//! needs no network and no window: which build belongs to this computer, whether a build is newer
//! than the one running, where the installer is inside a downloaded build, and the little script that
//! swaps the files and starts the app again. The shell (src-tauri/src/update.rs) does the downloading.

use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::path::{Path, PathBuf};

pub const DEFAULT_REPO: &str = "enVIdPluginSuite/file-explorer";
pub const DEFAULT_BRANCH: &str = "main";

/// The name the workflow gives the build for this kind of computer (see `.github/workflows/build.yml`).
pub fn artifact_name() -> Option<&'static str> {
    if cfg!(target_os = "windows") {
        Some(if cfg!(target_arch = "aarch64") { "fast-file-explorer-build-windows-arm64" } else { "fast-file-explorer-build-windows-x64" })
    } else if cfg!(target_os = "macos") {
        Some(if cfg!(target_arch = "aarch64") { "fast-file-explorer-build-macos-arm64" } else { "fast-file-explorer-build-macos-x64" })
    } else if cfg!(target_os = "android") {
        Some("fast-file-explorer-android")
    } else if cfg!(target_os = "ios") {
        Some("fast-file-explorer-ios-unsigned")
    } else if cfg!(target_os = "linux") {
        Some(if cfg!(target_arch = "aarch64") { "fast-file-explorer-build-linux-arm64" } else { "fast-file-explorer-build-linux-x64" })
    } else {
        None
    }
}

impl Latest {
    /// Names this build: its commit when known (the same build found in two places has one name),
    /// otherwise its release version.
    pub fn key(&self) -> String {
        if !self.sha.is_empty() { self.sha.clone() } else { format!("release-{}", self.version.as_deref().unwrap_or("?")) }
    }
}

/// Where a build was found.
#[derive(Serialize, Deserialize, Clone, Copy, Debug, PartialEq, Eq, Default)]
#[serde(rename_all = "camelCase")]
pub enum Source {
    /// An artifact of the workflow run (downloading needs a token or nightly.link).
    #[default]
    Actions,
    /// An installer attached to a published release (public, no token).
    Release,
}

#[derive(Serialize, Deserialize, Clone, Debug, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct Latest {
    pub source: Source,
    /// "0.2.1" for a release.
    pub version: Option<String>,
    pub run_id: u64,
    pub artifact_id: u64,
    pub sha: String,
    pub branch: String,
    pub created_at: String,
    pub size: u64,
    pub name: String,
    /// Needs a token to fetch, even for a public repository.
    pub download_url: String,
    /// "sha256:..." when GitHub reports it.
    pub digest: Option<String>,
}

/// The newest unexpired build called `name` that was made from `branch`, out of the answer to
/// `GET /repos/{repo}/actions/artifacts?name={name}`. GitHub lists newest first; this does not rely on it.
pub fn pick_latest(listing: &Value, name: &str, branch: &str) -> Option<Latest> {
    let mut best: Option<Latest> = None;
    for a in listing.get("artifacts")?.as_array()? {
        if a.get("name").and_then(Value::as_str) != Some(name) || a.get("expired").and_then(Value::as_bool).unwrap_or(false) {
            continue;
        }
        let run = a.get("workflow_run")?;
        if run.get("head_branch").and_then(Value::as_str) != Some(branch) {
            continue;
        }
        let created = a.get("created_at").and_then(Value::as_str).unwrap_or("").to_string();
        let item = Latest {
            source: Source::Actions,
            version: None,
            run_id: run.get("id").and_then(Value::as_u64).unwrap_or(0),
            artifact_id: a.get("id").and_then(Value::as_u64)?,
            sha: run.get("head_sha").and_then(Value::as_str)?.to_string(),
            branch: branch.to_string(),
            created_at: created.clone(),
            size: a.get("size_in_bytes").and_then(Value::as_u64).unwrap_or(0),
            name: name.to_string(),
            download_url: a.get("archive_download_url").and_then(Value::as_str)?.to_string(),
            digest: a.get("digest").and_then(Value::as_str).map(str::to_string),
        };
        // ISO 8601 timestamps in one format sort as text.
        if best.as_ref().is_none_or(|b| created > b.created_at) {
            best = Some(item);
        }
    }
    best
}

#[derive(Serialize, Clone, Copy, Debug, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub enum Newer {
    Yes,
    No,
    /// This build does not know which commit it was made from (a build made by hand).
    Unknown,
}

pub fn is_newer(current_sha: Option<&str>, latest_sha: &str) -> Newer {
    match current_sha.map(str::trim).filter(|s| !s.is_empty()) {
        None => Newer::Unknown,
        Some(c) if c.eq_ignore_ascii_case(latest_sha.trim()) => Newer::No,
        Some(_) => Newer::Yes,
    }
}

#[derive(Serialize, Deserialize, Clone, Copy, Debug, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub enum InstallerKind {
    /// Windows setup program: installs without asking when given `/S`.
    Nsis,
    Msi,
    AppImage,
    Deb,
    Rpm,
    Dmg,
    Apk,
    Ipa,
}

/// What kind of installer a file is, by its name.
pub fn kind_of_name(name: &str) -> Option<InstallerKind> {
    let name = name.to_lowercase();
    Some(if name.ends_with(".exe") && (name.contains("setup") || name.contains("install")) {
        InstallerKind::Nsis
    } else if name.ends_with(".msi") {
        InstallerKind::Msi
    } else if name.ends_with(".appimage") {
        InstallerKind::AppImage
    } else if name.ends_with(".deb") {
        InstallerKind::Deb
    } else if name.ends_with(".rpm") {
        InstallerKind::Rpm
    } else if name.ends_with(".dmg") {
        InstallerKind::Dmg
    } else if name.ends_with(".apk") {
        InstallerKind::Apk
    } else if name.ends_with(".ipa") {
        InstallerKind::Ipa
    } else {
        return None;
    })
}

/// What this computer is, for choosing among the files of a release.
#[derive(Clone, Copy, Debug)]
pub struct Target {
    pub os: &'static str,
    pub arm: bool,
    /// Running from an AppImage: that kind can replace itself, the others need the system installer.
    pub appimage: bool,
}

impl Target {
    pub fn here() -> Target {
        Target {
            os: if cfg!(windows) {
                "windows"
            } else if cfg!(target_os = "macos") {
                "macos"
            } else if cfg!(target_os = "android") {
                "android"
            } else if cfg!(target_os = "ios") {
                "ios"
            } else {
                "linux"
            },
            arm: cfg!(target_arch = "aarch64"),
            appimage: std::env::var_os("APPIMAGE").is_some(),
        }
    }
}

/// Does this file name belong to this kind of processor? Names say "x64", "amd64" or "x86_64" for
/// Intel and AMD, "arm64" or "aarch64" for ARM, "universal" for both (macOS).
fn fits_arch(name: &str, arm: bool) -> bool {
    let n = name.to_lowercase();
    if n.contains("universal") {
        return true;
    }
    let is_arm = n.contains("arm64") || n.contains("aarch64");
    let is_x64 = n.contains("x64") || n.contains("amd64") || n.contains("x86_64");
    if arm { is_arm || !is_x64 } else { is_x64 || !is_arm }
}

/// The best installer among a release's files for this computer: the kind that installs without
/// questions first.
pub fn pick_asset(assets: &[Value], t: Target) -> Option<&Value> {
    let rank = |k: InstallerKind| -> Option<u8> {
        match (t.os, k) {
            ("windows", InstallerKind::Nsis) => Some(0),
            ("windows", InstallerKind::Msi) => Some(1),
            ("linux", InstallerKind::AppImage) => Some(if t.appimage { 0 } else { 2 }),
            ("linux", InstallerKind::Deb) => Some(1),
            ("linux", InstallerKind::Rpm) => Some(3),
            ("macos", InstallerKind::Dmg) => Some(0),
            ("android", InstallerKind::Apk) => Some(0),
            ("ios", InstallerKind::Ipa) => Some(0),
            _ => None,
        }
    };
    assets
        .iter()
        .filter_map(|a| {
            let name = a.get("name")?.as_str()?;
            let r = rank(kind_of_name(name)?)?;
            fits_arch(name, t.arm).then_some((r, a))
        })
        .min_by_key(|(r, _)| *r)
        .map(|(_, a)| a)
}

/// The newest published release (not a draft or pre-release) that has an installer for this computer, out of
/// the answer to `GET /repos/{repo}/releases`.
pub fn pick_release(listing: &Value, t: Target) -> Option<Latest> {
    let mut best: Option<Latest> = None;
    for r in listing.as_array()? {
        if r.get("draft").and_then(Value::as_bool).unwrap_or(false) || r.get("prerelease").and_then(Value::as_bool).unwrap_or(false) {
            continue;
        }
        let Some(assets) = r.get("assets").and_then(Value::as_array) else { continue };
        let Some(asset) = pick_asset(assets, t) else { continue };
        let tag = r.get("tag_name").and_then(Value::as_str).unwrap_or("");
        let commit = r.get("target_commitish").and_then(Value::as_str).unwrap_or("");
        let created = r.get("published_at").or_else(|| r.get("created_at")).and_then(Value::as_str).unwrap_or("").to_string();
        let item = Latest {
            source: Source::Release,
            version: Some(tag.trim_start_matches('v').to_string()).filter(|v| !v.is_empty()),
            run_id: 0,
            artifact_id: asset.get("id").and_then(Value::as_u64).unwrap_or(0),
            // Only a full commit id says which commit it was; a branch name does not.
            sha: if commit.len() == 40 && commit.chars().all(|c| c.is_ascii_hexdigit()) { commit.to_string() } else { String::new() },
            branch: commit.to_string(),
            created_at: created.clone(),
            size: asset.get("size").and_then(Value::as_u64).unwrap_or(0),
            name: asset.get("name").and_then(Value::as_str)?.to_string(),
            download_url: asset.get("browser_download_url").and_then(Value::as_str)?.to_string(),
            digest: asset.get("digest").and_then(Value::as_str).map(str::to_string),
        };
        if best.as_ref().is_none_or(|b| created > b.created_at) {
            best = Some(item);
        }
    }
    best
}

/// Is `latest` newer than the build that is running? A commit id decides when both sides have one;
/// otherwise a release is compared by its version number.
pub fn newer_than_running(current_sha: Option<&str>, current_version: &str, built_at: Option<u64>, latest: &Latest) -> Newer {
    // A release has a version number, and a version has an order. A commit id only says "same or different",
    // so using it here offered an older release as an update to a newer running build, which then updated
    // itself back up from the newer build, over and over.
    if let (Source::Release, Some(v)) = (&latest.source, &latest.version) {
        if version_parses(v) && version_parses(current_version) {
            // A newer version number published before this build was even made is a mislabelled old one.
            return if version_newer(v, current_version) && !made_before(&latest.created_at, built_at) { Newer::Yes } else { Newer::No };
        }
    }
    if !latest.sha.is_empty() {
        let by_sha = is_newer(current_sha, &latest.sha);
        if by_sha == Newer::Yes && made_before(&latest.created_at, built_at) {
            // A different build, but older than this one (an old workflow run that is still kept).
            return Newer::No;
        }
        if by_sha != Newer::Unknown {
            return by_sha;
        }
    }
    match (&latest.source, &latest.version) {
        (Source::Release, Some(v)) => {
            if version_newer(v, current_version) {
                Newer::Yes
            } else {
                Newer::No
            }
        }
        _ => Newer::Unknown,
    }
}

/// The build to offer out of everything found: the newest one that is newer than the running build,
/// and if none is, the newest one at all (to show what the newest is). On a tie a release wins,
/// because it can be downloaded without a token.
pub fn best_of(found: Vec<Latest>, current_sha: Option<&str>, current_version: &str, built_at: Option<u64>) -> Option<(Latest, Newer)> {
    let mut judged: Vec<(Latest, Newer)> = found.into_iter().map(|l| { let n = newer_than_running(current_sha, current_version, built_at, &l); (l, n) }).collect();
    let key = |(l, n): &(Latest, Newer)| (matches!(n, Newer::Yes | Newer::Unknown), l.created_at.clone(), l.source == Source::Release);
    judged.sort_by_key(|j| key(j));
    judged.pop()
}

/// The installer inside a downloaded build, preferring the kind that can be applied without questions.
pub fn find_installer(dir: &Path) -> Option<(PathBuf, InstallerKind)> {
    let mut found: Vec<(PathBuf, InstallerKind)> = Vec::new();
    fn walk(dir: &Path, out: &mut Vec<(PathBuf, InstallerKind)>, depth: usize) {
        let Ok(rd) = std::fs::read_dir(dir) else { return };
        for e in rd.filter_map(|e| e.ok()) {
            let p = e.path();
            if p.is_dir() && depth < 4 {
                walk(&p, out, depth + 1);
                continue;
            }
            let Some(kind) = kind_of_name(&p.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default()) else { continue };
            out.push((p, kind));
        }
    }
    walk(dir, &mut found, 0);
    let rank = |k: InstallerKind| match k {
        InstallerKind::Nsis => 0,
        InstallerKind::AppImage => 1,
        InstallerKind::Dmg => 2,
        InstallerKind::Msi => 3,
        InstallerKind::Deb => 4,
        InstallerKind::Rpm => 5,
        InstallerKind::Apk => 6,
        InstallerKind::Ipa => 7,
    };
    found.sort_by_key(|(p, k)| (rank(*k), p.clone()));
    found.into_iter().next()
}

/// "0.2.0" out of `fast-file-explorer_0.2.0_x64-setup.exe` and similar names.
pub fn version_in_name(name: &str) -> Option<String> {
    name.split(['_', '-']).find(|part| {
        let mut dots = part.split('.');
        let (a, b, c) = (dots.next(), dots.next(), dots.next());
        matches!((a, b, c), (Some(a), Some(b), Some(c)) if [a, b, c.trim_end_matches(|ch: char| !ch.is_ascii_digit())].iter().all(|x| !x.is_empty() && x.chars().all(|ch| ch.is_ascii_digit())))
    }).map(|s| s.trim_end_matches(|ch: char| !ch.is_ascii_digit() && ch != '.').to_string())
}

/// Was something published (RFC 3339, UTC, like `2026-11-15T20:39:00Z`) before the running build was made
/// (seconds since 1970)? False when either date is not known.
pub fn made_before(created_at: &str, built_at: Option<u64>) -> bool {
    let Some(built) = built_at else { return false };
    let c = created_at.trim();
    if c.len() < 19 || !c.is_char_boundary(19) {
        return false;
    }
    let b = crate::crashlog::stamp(built).replacen(' ', "T", 1);
    c[..19] < *b.as_str()
}

fn version_parses(v: &str) -> bool {
    v.trim_start_matches('v').split('.').all(|p| p.split(['-', '+']).next().unwrap_or("").parse::<u64>().is_ok())
}

/// Is `a` a newer version than `b`? Trailing `.0` segments are ignored so "37.13" matches "37.13.0".
pub fn version_newer(a: &str, b: &str) -> bool {
    let parse = |v: &str| -> Option<Vec<u64>> {
        let mut parts: Vec<u64> = v
            .trim_start_matches('v')
            .split('.')
            .map(|p| p.split(['-', '+']).next().unwrap_or("").parse().ok())
            .collect::<Option<Vec<_>>>()?;
        while parts.len() > 2 && parts.last() == Some(&0) {
            parts.pop();
        }
        Some(parts)
    };
    match (parse(a), parse(b)) {
        (Some(a), Some(b)) => a > b,
        _ => false,
    }
}

#[cfg(any(windows, test))]
fn escape_batch_path(p: &Path) -> String {
    // Double `%` so cmd.exe never expands environment variables inside quoted paths, and strip CR/LF.
    p.display()
        .to_string()
        .replace(['\r', '\n', '"'], "")
        .replace('%', "%%")
}

/// The text of the script that finishes an update after the app has closed: install, then start the
/// app again. Windows: a batch file that runs the setup program silently.
#[cfg(any(windows, test))]
pub fn windows_script(installer: &Path, kind: InstallerKind, app_exe: &Path, result_file: &Path) -> String {
    let inst = escape_batch_path(installer);
    let app = escape_batch_path(app_exe);
    let result = escape_batch_path(result_file);
    let install = match kind {
        InstallerKind::Msi => format!("msiexec /i \"{inst}\" /passive /norestart"),
        _ => format!("\"{inst}\" /S"),
    };
    // The installer's exit code is written down (the redirection comes first: "echo 1> file" would redirect handle 1),
    // so that the app can say what happened if it comes back as the same build. The wait lets the old app finish closing.
    format!(
        "@echo off\r\nrem Finishes an update of FAST File Explorer.\r\nset \"WEBVIEW2_ADDITIONAL_BROWSER_ARGUMENTS=\"\r\nping -n 7 127.0.0.1 >nul\r\n{install}\r\n>\"{result}\" echo %errorlevel%\r\nstart \"\" \"{app}\"\r\ndel \"%~f0\"\r\n"
    )
}

/// POSIX shell text that swaps a running AppImage for the new one and starts it again.
pub fn appimage_script(new_file: &Path, target: &Path) -> String {
    let q = |p: &Path| format!("'{}'", p.to_string_lossy().replace('\'', "'\\''"));
    format!(
        "sleep 1\ncp -f {new} {tmp} && chmod +x {tmp} && mv -f {tmp} {target}\nexec {target}\n",
        new = q(new_file),
        tmp = q(&PathBuf::from(format!("{}.new", target.display()))),
        target = q(target)
    )
}

/// POSIX shell text that replaces a Mac app with the one inside a downloaded disk image and starts it again. It runs
/// after the app has quit. Nothing is left half done: the old app is moved aside and put back if the copy fails, and
/// whatever happens the person ends up with an app that opens (the old one, and the disk image shown for a manual
/// install). The result is written to `result_file` ("0" for success).
pub fn macos_script(dmg: &Path, app: &Path, result_file: &Path) -> String {
    let q = |p: &Path| format!("'{}'", p.to_string_lossy().replace('\'', "'\\''"));
    let (dmg_q, app_q, result_q) = (q(dmg), q(app), q(result_file));
    let new_q = q(&PathBuf::from(format!("{}.new", app.display())));
    let old_q = q(&PathBuf::from(format!("{}.old", app.display())));
    format!(
        r#"sleep 1
RESULT={result_q}
MNT=$(mktemp -d /tmp/fast-update.XXXXXX)
finish() {{
  hdiutil detach "$MNT" -force >/dev/null 2>&1
  rmdir "$MNT" 2>/dev/null
}}
fail() {{
  echo "$1" > "$RESULT"
  finish
  rm -rf {new_q}
  /usr/bin/open -n {app_q}
  /usr/bin/open {dmg_q}
  exit 1
}}
hdiutil attach -nobrowse -noautoopen -readonly -mountpoint "$MNT" {dmg_q} >/dev/null 2>&1 || fail 2
NEW=$(ls -d "$MNT"/*.app 2>/dev/null | head -n 1)
[ -n "$NEW" ] || fail 3
rm -rf {new_q}
ditto "$NEW" {new_q} || fail 4
xattr -dr com.apple.quarantine {new_q} >/dev/null 2>&1
rm -rf {old_q}
if [ -e {app_q} ]; then
  mv {app_q} {old_q} || fail 5
fi
if ! mv {new_q} {app_q}; then
  [ -e {old_q} ] && mv {old_q} {app_q}
  fail 6
fi
rm -rf {old_q}
echo 0 > "$RESULT"
finish
exec /usr/bin/open -n {app_q}
"#
    )
}

/// Unpack a downloaded build into `into`. Names that would land outside it are refused.
pub fn unzip(zip_file: &Path, into: &Path) -> std::io::Result<()> {
    let mut archive = zip::ZipArchive::new(std::fs::File::open(zip_file)?).map_err(std::io::Error::other)?;
    // Local headers must agree with the central directory, so what is checked is what is written.
    archive.validate_header_consistency().map_err(std::io::Error::other)?;
    std::fs::create_dir_all(into)?;
    for i in 0..archive.len() {
        let mut entry = archive.by_index_with_options(i, crate::archive::zip_read_options()).map_err(std::io::Error::other)?;
        let Some(rel) = entry.enclosed_name() else {
            return Err(std::io::Error::new(std::io::ErrorKind::InvalidData, "the build contains a path outside its folder"));
        };
        let out = into.join(rel);
        if entry.is_dir() {
            std::fs::create_dir_all(&out)?;
            continue;
        }
        if let Some(parent) = out.parent() {
            std::fs::create_dir_all(parent)?;
        }
        std::io::copy(&mut entry, &mut std::fs::File::create(&out)?)?;
    }
    Ok(())
}

/// "sha256:ab12..." against a computed hash, ignoring case. Fails closed when no digest is provided.
pub fn digest_matches(digest: Option<&str>, actual_hex: &str) -> bool {
    match digest {
        None => false,
        Some(d) => {
            let trimmed = d.strip_prefix("sha256:").unwrap_or(d).trim();
            !trimmed.is_empty() && trimmed.eq_ignore_ascii_case(actual_hex)
        }
    }
}

#[cfg(test)]
#[path = "../../../tests/rust/fast-core/unit/update.rs"]
mod tests;
