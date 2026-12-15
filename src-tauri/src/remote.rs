//! Servers (FTP, SFTP, WebDAV): connections, browsing, and transfer jobs.
//!
//! A location on a server is written as a URL (`sftp://anna@host/docs`) and
//! travels through the app like any path. Passwords are only ever held in
//! memory, for the servers logged in to during this run.

use crate::commands::{CmdResult, Listing};
use crate::state::Shared;
use fast_core::entry::FileEntry;
use fast_core::ops::{DeletePhase, DeleteProgress};
use fast_core::remote::{self, Control, Location, Protocol, Server, Session, Tally};
use fast_core::transfer::engine::TransferError;
use serde::{Deserialize, Serialize};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::Arc;
use std::time::{Duration, Instant};
use tauri::{AppHandle, Emitter, State};

/// The error text that asks the interface to show the login dialog.
const NEEDS_LOGIN: &str = "needs-login:";
const MAX_IDLE: usize = 4;

struct IdleSession {
    session: Box<dyn Session>,
    returned_at: Instant,
}

/// A server logged in to during this run, and connections ready for reuse.
pub struct Remote {
    server: Server,
    idle: Vec<IdleSession>,
}

impl Remote {
    pub(crate) fn summary(&self) -> (String, String, u16, usize) {
        (self.server.base_url(), self.server.host.clone(), self.server.port, self.idle.len())
    }
}

fn err<E: ToString>(e: E) -> String {
    e.to_string()
}

fn rclone_installed() -> bool {
    static AVAILABLE: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    *AVAILABLE.get_or_init(|| {
        let mut c = std::process::Command::new("rclone");
        c.arg("version")
            .stdin(std::process::Stdio::null())
            .stdout(std::process::Stdio::null())
            .stderr(std::process::Stdio::null());
        fast_core::transfer::method::no_window(&mut c);
        c.status().is_ok_and(|s| s.success())
    })
}

fn rclone_obscure(raw: &str) -> Option<String> {
    if raw.is_empty() {
        return None;
    }
    let mut c = std::process::Command::new("rclone");
    c.args(["obscure", "-"])
        .stdin(std::process::Stdio::piped())
        .stdout(std::process::Stdio::piped())
        .stderr(std::process::Stdio::null());
    fast_core::transfer::method::no_window(&mut c);
    let mut child = c.spawn().ok()?;
    if let Some(mut stdin) = child.stdin.take() {
        use std::io::Write;
        let _ = stdin.write_all(raw.as_bytes());
    }
    let out = child.wait_with_output().ok()?;
    if !out.status.success() {
        return None;
    }
    let text = String::from_utf8_lossy(&out.stdout).trim().to_string();
    (!text.is_empty()).then_some(text)
}

/// Build process-scoped `RCLONE_CONFIG_<NAME>_*` environment entries for a connected server.
/// Keeps credentials out of CLI arguments and off disk. Returns `(remote_prefix, env_vars)`.
pub(crate) fn rclone_env_spec(remote_name: &str, srv: &Server, obscured_pass: Option<&str>) -> Option<(String, Vec<(String, String)>)> {
    let prefix = remote_name.to_ascii_uppercase();
    let base = format!("RCLONE_CONFIG_{prefix}_");
    let mut env = Vec::new();
    match srv.protocol {
        Protocol::Sftp => {
            env.push((format!("{base}TYPE"), "sftp".into()));
            env.push((format!("{base}HOST"), srv.host.clone()));
            env.push((format!("{base}PORT"), srv.port.to_string()));
            if !srv.user.is_empty() {
                env.push((format!("{base}USER"), srv.user.clone()));
            }
            if let Some(key) = srv.key_file.as_ref().filter(|s| !s.is_empty()) {
                env.push((format!("{base}KEY_FILE"), key.clone()));
                if let Some(p) = obscured_pass {
                    env.push((format!("{base}KEY_FILE_PASS"), p.to_string()));
                }
            } else if let Some(p) = obscured_pass {
                env.push((format!("{base}PASS"), p.to_string()));
            } else if !srv.password.is_empty() {
                return None;
            }
        }
        Protocol::Ftp => {
            env.push((format!("{base}TYPE"), "ftp".into()));
            env.push((format!("{base}HOST"), srv.host.clone()));
            env.push((format!("{base}PORT"), srv.port.to_string()));
            if !srv.user.is_empty() {
                env.push((format!("{base}USER"), srv.user.clone()));
            }
            if srv.tls {
                env.push((format!("{base}EXPLICIT_TLS"), "true".into()));
            }
            if let Some(p) = obscured_pass {
                env.push((format!("{base}PASS"), p.to_string()));
            } else if !srv.password.is_empty() {
                return None;
            }
        }
        Protocol::Dav => {
            env.push((format!("{base}TYPE"), "webdav".into()));
            let scheme = if srv.tls { "https" } else { "http" };
            env.push((format!("{base}URL"), format!("{scheme}://{}:{}", srv.host, srv.port)));
            if !srv.user.is_empty() {
                env.push((format!("{base}USER"), srv.user.clone()));
            }
            if let Some(p) = obscured_pass {
                env.push((format!("{base}PASS"), p.to_string()));
            } else if !srv.password.is_empty() {
                return None;
            }
        }
        Protocol::Ssh | Protocol::Smb | Protocol::Mtp => return None,
    }
    Some((format!("{remote_name}:"), env))
}

fn try_rclone_transfer(
    st: &Shared,
    cancel: &AtomicBool,
    src_local: Option<&Path>,
    remote_loc: &Location,
    dst_local: Option<&Path>,
) -> bool {
    if !rclone_installed() {
        return false;
    }
    let server = {
        let remotes = st.remotes.lock();
        remotes.get(&remote_loc.key()).map(|r| r.server.clone())
    };
    let Some(srv) = server else { return false };
    let obscured = if !srv.password.is_empty() {
        rclone_obscure(&srv.password)
    } else {
        None
    };
    let Some((remote_prefix, env_vars)) = rclone_env_spec("fastremote", &srv, obscured.as_deref()) else {
        return false;
    };
    let remote_arg = format!("{remote_prefix}{}", remote_loc.path.trim_start_matches('/'));
    let (src_arg, dst_arg, is_dir) = match (src_local, dst_local) {
        (Some(local), None) => (local.to_string_lossy().into_owned(), remote_arg, local.is_dir()),
        (None, Some(local)) => (remote_arg, local.to_string_lossy().into_owned(), local.is_dir()),
        _ => return false,
    };
    let mut c = std::process::Command::new("rclone");
    c.arg(if is_dir { "copy" } else { "copyto" })
        .arg(src_arg)
        .arg(dst_arg)
        .args(["--transfers", "8", "--checkers", "8", "--ignore-existing"])
        .stdin(std::process::Stdio::null())
        .stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::null());
    for (k, v) in env_vars {
        c.env(k, v);
    }
    fast_core::transfer::method::no_window(&mut c);
    let Ok(mut child) = c.spawn() else { return false };
    loop {
        if cancel.load(Ordering::Relaxed) {
            let _ = child.kill();
            let _ = child.wait();
            return false;
        }
        match child.try_wait() {
            Ok(Some(status)) => return status.success(),
            Ok(None) => std::thread::sleep(Duration::from_millis(80)),
            Err(_) => return false,
        }
    }
}

async fn blocking<T: Send + 'static>(f: impl FnOnce() -> CmdResult<T> + Send + 'static) -> CmdResult<T> {
    tauri::async_runtime::spawn_blocking(f).await.map_err(|e| e.to_string())?
}

fn is_disconnect_err(msg: &str) -> bool {
    let low = msg.to_ascii_lowercase();
    low.contains("disconnected") || low.contains("not connected") || low.contains("no longer connected") || low.contains("was unplugged")
}

/// Drop pooled idle connections for the remote/device holding `url_or_key`.
pub(crate) fn clear_idle_remote(st: &Shared, url_or_key: &str) {
    let key = Location::parse(url_or_key).map(|l| l.key()).unwrap_or_else(|_| url_or_key.to_string());
    if let Some(r) = st.remotes.lock().get_mut(&key) {
        r.idle.clear();
    }
}

/// Remove cached `mtp://` sessions for devices that disconnected (or drop idle handles on device change).
pub(crate) fn purge_stale_mtp(st: &Shared, connected_devices: &[fast_core::devices::Device]) -> Vec<String> {
    let connected_keys: std::collections::HashSet<String> = connected_devices
        .iter()
        .filter_map(|d| d.path.as_deref())
        .filter_map(|p| Location::parse(p).ok().map(|l| l.key().to_ascii_lowercase()))
        .collect();
    let mut removed = Vec::new();
    let mut remotes = st.remotes.lock();
    remotes.retain(|k, r| {
        let low = k.to_ascii_lowercase();
        if !low.starts_with("mtp://") {
            return true;
        }
        // Always drop idle USB handles when the device bus changes so stale handles aren't reused on reconnect.
        r.idle.clear();
        if connected_keys.contains(&low) {
            true
        } else {
            removed.push(k.clone());
            false
        }
    });
    removed
}

fn device_entry_for<'a>(devices: &'a [fast_core::devices::Device], url_or_key: &str) -> Option<&'a fast_core::devices::Device> {
    let key = Location::parse(url_or_key).ok()?.key().to_ascii_lowercase();
    devices.iter().find(|d| {
        d.path
            .as_deref()
            .and_then(|p| Location::parse(p).ok())
            .is_some_and(|l| l.key().to_ascii_lowercase() == key)
    })
}

fn device_label(st: &Shared, url_or_key: &str) -> String {
    if let Ok(loc) = Location::parse(url_or_key) {
        if loc.protocol == Protocol::Mtp {
            let devs = st.devices.read();
            if let Some(d) = device_entry_for(&devs, url_or_key) {
                if !d.name.is_empty() {
                    return d.name.clone();
                }
            }
            return "mobile device".to_string();
        }
        return loc.host;
    }
    url_or_key.to_string()
}

/// A connection borrowed from the pool; it goes back when dropped, unless it broke.
struct Lease {
    st: Shared,
    key: String,
    session: Option<Box<dyn Session>>,
    from_pool: bool,
    broken: bool,
}

impl Lease {
    fn new(st: &Shared, key: &str, fresh: bool) -> Result<Lease, String> {
        let mut from_saved = false;
        let preloaded_saved = {
            let need_lookup = !st.remotes.lock().contains_key(key);
            if need_lookup && matches!(Location::parse(key), Ok(ref loc) if matches!(loc.protocol, Protocol::Ssh | Protocol::Sftp)) {
                saved_ssh_server(st, key)
            } else {
                None
            }
        };
        let (server, idle) = {
            let mut remotes = st.remotes.lock();
            if !remotes.contains_key(key) {
                // A plugged-in device has no login: opening its address is enough.
                match Location::parse(key) {
                    Ok(loc) if loc.protocol == Protocol::Mtp => {
                        remotes.insert(key.to_string(), Remote { server: loc.server(), idle: Vec::new() });
                    }
                    Ok(loc) if matches!(loc.protocol, Protocol::Ssh | Protocol::Sftp) => {
                        if let Some(saved) = preloaded_saved {
                            from_saved = true;
                            remotes.insert(key.to_string(), Remote { server: saved, idle: Vec::new() });
                        }
                    }
                    _ => {}
                }
            }
            let is_mtp = key.to_ascii_lowercase().starts_with("mtp://");
            let r = remotes.get_mut(key).ok_or_else(|| format!("{NEEDS_LOGIN}{key}"))?;
            // Phones allow only one active USB/MTP handle at a time; drop any idle handle before opening fresh.
            if fresh && is_mtp {
                r.idle.clear();
            }
            (r.server.clone(), if fresh { None } else { r.idle.pop() })
        };
        let from_pool = idle.is_some();
        let session = match idle {
            Some(mut i) => {
                if i.returned_at.elapsed() > Duration::from_secs(30) && i.session.home().is_err() {
                    apply_proxy(st);
                    remote::connect(&server, &st.paths.known_hosts).map_err(err)?
                } else {
                    i.session
                }
            }
            None => {
                apply_proxy(st);
                match remote::connect(&server, &st.paths.known_hosts) {
                    Ok(s) => s,
                    Err(e) => {
                        let msg = err(e);
                        if from_saved {
                            st.remotes.lock().remove(key);
                            if server.password.is_empty() && (msg.contains("key file") || msg.contains("did not accept the login")) {
                                return Err(format!("{NEEDS_LOGIN}{key}"));
                            }
                            return Err(msg);
                        }
                        if is_disconnect_err(&msg) {
                            st.remotes.lock().remove(key);
                        }
                        return Err(msg);
                    }
                }
            }
        };
        Ok(Lease { st: st.clone(), key: key.to_string(), session: Some(session), from_pool, broken: false })
    }

    fn get(&mut self) -> &mut dyn Session {
        self.session.as_deref_mut().expect("lease is open")
    }
}

impl Drop for Lease {
    fn drop(&mut self) {
        let Some(session) = self.session.take() else { return };
        if self.broken {
            return;
        }
        if let Some(r) = self.st.remotes.lock().get_mut(&self.key) {
            if r.idle.len() < MAX_IDLE {
                r.idle.push(IdleSession { session, returned_at: Instant::now() });
            }
        }
    }
}

/// Run one short operation on a pooled connection. A connection the server
/// closed in the meantime is replaced, and the operation tried once more.
fn with_session<T>(st: &Shared, key: &str, mut f: impl FnMut(&mut dyn Session) -> fast_core::Result<T>) -> CmdResult<T> {
    let mut lease = Lease::new(st, key, false)?;
    match f(lease.get()) {
        Ok(v) => Ok(v),
        Err(first) => {
            let first_msg = err(first);
            if is_disconnect_err(&first_msg) {
                lease.broken = true;
                drop(lease);
                st.remotes.lock().remove(key);
                return Err(first_msg);
            }
            if lease.from_pool && lease.get().home().is_err() {
                lease.broken = true;
                drop(lease);
                let mut fresh = Lease::new(st, key, true)?;
                return f(fresh.get()).map_err(err);
            }
            Err(first_msg)
        }
    }
}

// ---------------------------------------------------------------------------
// Connecting and browsing
// ---------------------------------------------------------------------------

/// Use the proxy from the settings (Settings > Advanced > Transfers) for the connections made from now on.
fn apply_proxy(st: &Shared) {
    let url = st.settings.read().advanced.get("servers.proxy").and_then(|v| v.as_str()).unwrap_or("").to_string();
    if let Err(e) = remote::proxy::set(&url) {
        eprintln!("servers.proxy: {e}");
        let _ = remote::proxy::set("");
    }
}

/// Log in to a server. Returns the address of `path`, or of the server's
/// starting folder when `path` is empty.
#[tauri::command]
pub async fn remote_connect(
    state: State<'_, Shared>,
    server: Server,
    path: Option<String>,
    save_login: Option<bool>,
    save_passphrase: Option<bool>,
) -> CmdResult<String> {
    let st = state.inner().clone();
    blocking(move || {
        apply_proxy(&st);
        let mut session = remote::connect(&server, &st.paths.known_hosts).map_err(err)?;
        let start = match path.as_deref().map(str::trim).filter(|p| !p.is_empty()) {
            Some(p) => remote::normalize(p),
            None => session.home().map_err(err)?,
        };
        let loc = Location { protocol: server.protocol, tls: server.tls, user: server.user.clone(), host: server.host.clone(), port: server.port, path: start };
        // Prove the folder opens before reporting success.
        session.list(&loc.path).map_err(err)?;
        let key = loc.key();
        let mut remembered = server;
        remembered.trust = None;
        if matches!(loc.protocol, Protocol::Ssh | Protocol::Sftp) {
            let (allow_login, allow_pass) = {
                let s = st.settings.read();
                (s.remember_ssh_logins, s.remember_ssh_passphrase)
            };
            let persist_login = allow_login && save_login.unwrap_or(true);
            let persist_pass = persist_login && allow_pass && save_passphrase.unwrap_or(true);
            if persist_login {
                upsert_credential(
                    &st.paths.ssh_logins,
                    SavedCredential {
                        key: key.clone(),
                        protocol: remembered.protocol,
                        host: remembered.host.clone(),
                        port: remembered.port,
                        user: remembered.user.clone(),
                        key_file: remembered.key_file.clone().filter(|k| !k.trim().is_empty()),
                        passphrase: if persist_pass { remembered.password.clone() } else { String::new() },
                    },
                )?;
            } else if save_login == Some(false) {
                let _ = remove_credential(&st.paths.ssh_logins, &key);
            }
        }
        st.remotes.lock().insert(key, Remote { server: remembered, idle: vec![IdleSession { session, returned_at: Instant::now() }] });
        Ok(loc.url())
    })
    .await
}

/// Forget a server's login and close its connections.
#[tauri::command]
pub async fn remote_disconnect(state: State<'_, Shared>, location: String) -> CmdResult<()> {
    let key = Location::parse(&location).map_err(err)?.key();
    let st = state.inner().clone();
    blocking(move || {
        // Drop the removed idle sessions outside the mutex lock and off the async executor.
        let removed = st.remotes.lock().remove(&key);
        drop(removed);
        Ok(())
    })
    .await
}

/// Whether a login for this server is held in memory.
#[tauri::command]
pub async fn remote_is_connected(state: State<'_, Shared>, location: String) -> CmdResult<bool> {
    let key = Location::parse(&location).map_err(err)?.key();
    Ok(state.remotes.lock().contains_key(&key))
}

/// Server credentials/options for a connected or opted-in saved SSH key (`ssh://user@host`).
#[cfg(desktop)]
pub fn server_for(st: &Shared, key: &str) -> Option<Server> {
    if let Some(s) = st.remotes.lock().get(key).map(|r| r.server.clone()) {
        return Some(s);
    }
    saved_ssh_server(st, key)
}

pub fn list(st: &Shared, url: &str) -> CmdResult<Listing> {
    let loc = Location::parse(url).map_err(err)?;
    let show_hidden = st.settings.read().general.show_hidden;
    let entries = with_session(st, &loc.key(), |s| s.list(&loc.path))?;
    let entries: Vec<FileEntry> = entries
        .into_iter()
        .map(|e| FileEntry { is_hidden: e.name.starts_with('.'), name: e.name, is_dir: e.is_dir, is_symlink: false, size: e.size, modified: e.modified.map(|s| s * 1000), created: None })
        .filter(|e| show_hidden || !e.is_hidden)
        .collect();
    Ok(Listing { path: loc.url(), parent: loc.parent().map(|p| p.url()), entries: Arc::new(entries), cached: false, streamed: false })
}

fn file_entry(e: remote::Entry) -> FileEntry {
    FileEntry { is_hidden: e.name.starts_with('.'), name: e.name, is_dir: e.is_dir, is_symlink: false, size: e.size, modified: e.modified.map(|s| s * 1000), created: None }
}

/// As `list`, handing over batches while the device is still answering.
pub fn list_streaming(
    st: &Shared,
    url: &str,
    cancel: &AtomicBool,
    sink: &mut dyn FnMut(Vec<FileEntry>, fast_core::entry::ListProgress),
) -> CmdResult<Listing> {
    let loc = Location::parse(url).map_err(err)?;
    let show_hidden = st.settings.read().general.show_hidden;
    let entries = with_session(st, &loc.key(), |s| {
        s.list_streaming(&loc.path, cancel, &mut |batch, p| {
            let shown: Vec<FileEntry> = batch.iter().cloned().map(file_entry).filter(|e| show_hidden || !e.is_hidden).collect();
            sink(shown, p);
        })
    })?;
    let entries: Vec<FileEntry> = entries.into_iter().map(file_entry).filter(|e| show_hidden || !e.is_hidden).collect();
    Ok(Listing { path: loc.url(), parent: loc.parent().map(|p| p.url()), entries: Arc::new(entries), cached: false, streamed: false })
}

/// Walk a remote server or consented mobile device to build a Disk Usage analysis snapshot.
pub fn analyze_remote(
    st: &Shared,
    url: &str,
    opts: &fast_core::usage::UsageOptions,
) -> Option<fast_core::treemap::Analysis> {
    let loc = Location::parse(url).ok()?;
    let key = loc.key();
    let remote_path = loc.path.clone();
    let base_url = loc.url();
    let mut lease = Lease::new(st, &key, false).ok()?;
    let res = fast_core::usage::scan_remote_with(
        &base_url,
        &remote_path,
        |rp| lease.get().list(rp),
        opts,
    );
    if res.is_none() && opts.cancel.is_some_and(|c| !c.load(Ordering::Relaxed)) {
        lease.broken = true;
    }
    res
}

/// Measure full folder statistics (bytes, files, folders, and content distribution by type) on
/// a remote server or connected mobile device (`sftp://`, `ftp://`, `dav://`, `mtp://`).
pub fn folder_stats(
    st: &Shared,
    url: &str,
    cancel: Option<&AtomicBool>,
    on_progress: Option<&dyn Fn(&fast_core::details::FolderStats)>,
) -> CmdResult<fast_core::details::FolderStats> {
    let loc = Location::parse(url).map_err(err)?;
    with_session(st, &loc.key(), |s| {
        fast_core::details::folder_stats_remote_with(
            &loc.url(),
            &loc.path,
            |rp| s.list(rp),
            cancel,
            on_progress,
        )
    })
}

/// Build normalized multi-selection items for remote server or mobile URLs from cached listings,
/// cached folder statistics, size hints, and optional live subfolder measurement.
pub fn multi_selection_items(
    st: &Shared,
    urls: &[String],
    size_hints: &std::collections::HashMap<PathBuf, fast_core::sizecache::SizeEntry>,
    cached_stats: &std::collections::HashMap<PathBuf, fast_core::details::FolderStats>,
    measure_uncached: bool,
    force_live: bool,
    cancel: Option<&AtomicBool>,
) -> Vec<fast_core::details::MultiItem> {
    use fast_core::details::{FolderStats, MultiItem};
    let show_hidden = st.settings.read().general.show_hidden;
    let mut parent_entries: std::collections::HashMap<String, Vec<FileEntry>> = std::collections::HashMap::new();
    let mut out = Vec::with_capacity(urls.len());

    for raw in urls {
        if cancel.is_some_and(|c| c.load(Ordering::Relaxed)) {
            break;
        }
        let Ok(loc) = Location::parse(raw) else { continue };
        let url = loc.url();
        let parent_url = loc.parent().map(|p| p.url());
        let name = if loc.path == "/" { device_label(st, &url) } else { loc.name().to_string() };
        let entry_opt = if loc.path == "/" {
            Some(FileEntry { name: name.clone(), is_dir: true, is_symlink: false, size: 0, modified: None, created: None, is_hidden: false })
        } else if let Some(parent_loc) = loc.parent() {
            let p_url = parent_loc.url();
            let list_vec = if let Some(v) = parent_entries.get(&p_url) {
                v
            } else {
                let from_cache = st.listings.lock().get(Path::new(&p_url), show_hidden).map(|a| (*a).clone());
                let fetched = from_cache.or_else(|| {
                    with_session(st, &loc.key(), |s| s.list(&parent_loc.path))
                        .ok()
                        .map(|raw_entries| raw_entries.into_iter().map(file_entry).filter(|e| show_hidden || !e.is_hidden).collect())
                });
                if let Some(entries) = fetched {
                    parent_entries.insert(p_url.clone(), entries);
                    parent_entries.get(&p_url).expect("just inserted")
                } else {
                    continue;
                }
            };
            list_vec.iter().find(|e| e.name == name).cloned()
        } else {
            None
        };

        let Some(entry) = entry_opt else { continue };
        if entry.is_dir {
            let key_pb = PathBuf::from(&url);
            let (stats, from_cache) = if !force_live {
                if let Some(cached) = cached_stats.get(&key_pb) {
                    (Some(cached.clone()), true)
                } else if measure_uncached {
                    (folder_stats(st, &url, cancel, None).ok(), false)
                } else if let Some(hint) = size_hints.get(&key_pb) {
                    (
                        Some(FolderStats {
                            files: hint.files,
                            folders: 0,
                            total_bytes: hint.bytes,
                            max_depth: 0,
                            largest: Vec::new(),
                            by_type: Vec::new(),
                            newest: None,
                            oldest: None,
                            empty_folders: 0,
                            complete: true,
                        }),
                        true,
                    )
                } else {
                    (None, false)
                }
            } else {
                (folder_stats(st, &url, cancel, None).ok(), false)
            };
            out.push(MultiItem::Dir {
                path: url,
                parent: parent_url,
                modified: entry.modified,
                created: entry.created,
                hidden: entry.is_hidden,
                readonly: false,
                symlink: entry.is_symlink,
                attrs: Vec::new(),
                stats,
                from_cache,
            });
        } else {
            let ext = match entry.name.rfind('.') {
                Some(i) if i > 0 && i + 1 < entry.name.len() => entry.name[i + 1..].to_ascii_lowercase(),
                _ => "(none)".to_string(),
            };
            out.push(MultiItem::File {
                path: url,
                parent: parent_url,
                ext,
                size: entry.size,
                on_disk: entry.size,
                modified: entry.modified,
                created: entry.created,
                hidden: entry.is_hidden,
                readonly: false,
                symlink: entry.is_symlink,
                attrs: Vec::new(),
            });
        }
    }
    out
}

/// Copy a file from a server into a scratch file, for making a thumbnail. Stops (and removes
/// the partial copy) once more than `max_bytes` have arrived.
pub fn fetch_for_thumbnail(st: &Shared, url: &str, max_bytes: u64) -> CmdResult<PathBuf> {
    let loc = Location::parse(url).map_err(err)?;
    std::fs::create_dir_all(&st.paths.scratch).map_err(err)?;
    let ext = Path::new(&loc.path).extension().map(|e| e.to_string_lossy().into_owned()).unwrap_or_default();
    let local = st.paths.scratch.join(format!("thumb-{}.{ext}", st.next_id.fetch_add(1, Ordering::Relaxed)));
    let result = with_session(st, &loc.key(), |s| {
        let cancel = AtomicBool::new(false);
        let got = AtomicU64::new(0);
        let on_bytes = |n: u64| {
            if got.fetch_add(n, Ordering::Relaxed) + n > max_bytes {
                cancel.store(true, Ordering::Relaxed);
            }
        };
        s.download(&loc.path, &local, &Control { cancel: &cancel, on_bytes: &on_bytes }).map(|_| ())
    });
    match result {
        Ok(()) => Ok(local),
        Err(e) => {
            let _ = std::fs::remove_file(&local);
            Err(if e.contains("ancel") { "too big for a thumbnail".to_string() } else { e })
        }
    }
}

/// A device's own preview picture for a file, if it keeps one.
pub fn device_thumbnail(st: &Shared, url: &str) -> CmdResult<Option<Vec<u8>>> {
    let loc = Location::parse(url).map_err(err)?;
    with_session(st, &loc.key(), |s| s.thumbnail(&loc.path))
}

/// What the server or mobile device says about one item, for the details pane.
pub fn details(st: &Shared, url: &str) -> CmdResult<fast_core::details::Details> {
    let loc = Location::parse(url).map_err(err)?;
    let is_root = loc.path == "/";
    let name = if is_root { device_label(st, url) } else { loc.name().to_string() };
    let show_hidden = st.settings.read().general.show_hidden;

    // Look up cached parent/self listings first so selecting items or opening a phone folder's details
    // pane doesn't stall or collide with an active MTP listing/thumbnail stream.
    let cached_self = st.listings.lock().get(Path::new(&loc.url()), show_hidden);
    let cached_from_parent = loc.parent().and_then(|parent| {
        st.listings
            .lock()
            .get(Path::new(&parent.url()), show_hidden)
            .and_then(|list| list.iter().find(|e| e.name == name).cloned())
    });

    let (is_dir, size, modified) = if is_root {
        (true, 0, None)
    } else if let Some(e) = cached_from_parent {
        (e.is_dir, e.size, e.modified)
    } else if cached_self.is_some() {
        (true, 0, None)
    } else {
        let entry = match loc.parent() {
            Some(parent) => with_session(st, &loc.key(), |s| s.list(&parent.path))?.into_iter().find(|e| e.name == name),
            None => None,
        };
        entry.map(|e| (e.is_dir, e.size, e.modified.map(|s| s * 1000))).unwrap_or((true, 0, None))
    };

    let (item_count, dir_size) = if is_dir {
        let entries = cached_self.or_else(|| {
            list(st, &loc.url()).ok().map(|l| l.entries)
        });
        match entries {
            Some(list) => {
                let bytes: u64 = list.iter().filter(|e| !e.is_dir).map(|e| e.size).sum();
                (Some(list.len() as u64), bytes)
            }
            None => (None, 0),
        }
    } else {
        (None, 0)
    };

    let mut media: Vec<fast_core::media::Fact> = Vec::new();
    if loc.protocol == Protocol::Mtp {
        let devs = st.devices.read();
        if let Some(d) = device_entry_for(&devs, url) {
            media.push(fast_core::media::Fact { label: "Device".into(), value: d.name.clone() });
            if !d.maker.is_empty() {
                media.push(fast_core::media::Fact { label: "Manufacturer".into(), value: d.maker.clone() });
            }
        }
    }

    Ok(fast_core::details::Details {
        extension: (!is_dir).then(|| name.rsplit_once('.').map(|(_, e)| e.to_lowercase())).flatten(),
        name,
        path: loc.url(),
        parent: loc.parent().map(|p| p.url()),
        kind: if is_dir { "folder" } else { "file" }.to_string(),
        size: if is_dir { dir_size } else { size },
        size_on_disk: None,
        created: None,
        modified,
        accessed: None,
        readonly: false,
        hidden: false,
        mime: None,
        symlink_target: None,
        unix: None,
        attributes: Vec::new(),
        image: None,
        item_count,
        volume: None,
        media,
    })
}

/// A name for something new in `dir` that nothing there has yet: the one asked for, or the same with " (2)", " (3)"...
fn free_child(s: &mut dyn Session, dir: &Location, name: &str) -> Location {
    let name = remote::safe_name(name).to_string_lossy().into_owned();
    let taken = |s: &mut dyn Session, loc: &Location| s.exists(&loc.path).unwrap_or(false);
    let first = dir.child(&name);
    if !taken(s, &first) {
        return first;
    }
    for n in 2..1000 {
        let next = dir.child(&remote::numbered_name(&name, n));
        if !taken(s, &next) {
            return next;
        }
    }
    first
}

fn notify_remote_dirs(app: &AppHandle, st: &Shared, dirs: Vec<String>) {
    if dirs.is_empty() {
        return;
    }
    let mut seen = std::collections::HashSet::new();
    let unique: Vec<String> = dirs.into_iter().filter(|d| seen.insert(d.clone())).collect();
    {
        let mut cache = st.listings.lock();
        for d in &unique {
            cache.invalidate(Path::new(d));
        }
    }
    crate::commands::fs_changed(app, st, unique.into_iter().map(PathBuf::from).collect());
}

#[tauri::command]
pub async fn remote_mkdir(app: AppHandle, state: State<'_, Shared>, parent: String, name: String) -> CmdResult<String> {
    let st = state.inner().clone();
    blocking(move || {
        let dir = Location::parse(&parent).map_err(err)?;
        let made = with_session(&st, &dir.key(), |s| {
            let made = free_child(s, &dir, &name);
            s.mkdir(&made.path)?;
            Ok(made)
        })?;
        notify_remote_dirs(&app, &st, vec![dir.url()]);
        Ok(made.url())
    })
    .await
}

/// An empty file on a server: an upload of nothing, under a name nothing there has.
#[tauri::command]
pub async fn remote_create_file(app: AppHandle, state: State<'_, Shared>, parent: String, name: String) -> CmdResult<String> {
    let st = state.inner().clone();
    blocking(move || {
        let dir = Location::parse(&parent).map_err(err)?;
        let empty = std::env::temp_dir().join(format!("fast-empty-{}-{}", std::process::id(), st.next_id.fetch_add(1, std::sync::atomic::Ordering::Relaxed)));
        std::fs::File::create(&empty).map_err(err)?;
        let result = with_session(&st, &dir.key(), |s| {
            let made = free_child(s, &dir, &name);
            let cancel = std::sync::atomic::AtomicBool::new(false);
            s.upload(&empty, &made.path, &Control { cancel: &cancel, on_bytes: &|_| {} })?;
            Ok(made)
        });
        let _ = std::fs::remove_file(&empty);
        let url = result?.url();
        notify_remote_dirs(&app, &st, vec![dir.url()]);
        Ok(url)
    })
    .await
}

#[tauri::command]
pub async fn remote_rename(app: AppHandle, state: State<'_, Shared>, from: String, new_name: String) -> CmdResult<String> {
    let st = state.inner().clone();
    blocking(move || {
        let src = Location::parse(&from).map_err(err)?;
        let parent = src.parent().ok_or("This folder cannot be renamed.")?;
        let dest = parent.child(remote::safe_name(&new_name).to_string_lossy().as_ref());
        with_session(&st, &src.key(), |s| s.rename(&src.path, &dest.path))?;
        notify_remote_dirs(&app, &st, vec![parent.url()]);
        Ok(dest.url())
    })
    .await
}

// ---------------------------------------------------------------------------
// Saved servers (addresses only)
// ---------------------------------------------------------------------------

#[derive(Serialize, Deserialize, Clone, Debug)]
#[serde(rename_all = "camelCase")]
pub struct SavedServer {
    pub name: String,
    pub protocol: Protocol,
    pub host: String,
    pub port: u16,
    pub user: String,
    #[serde(default)]
    pub tls: bool,
    #[serde(default)]
    pub key_file: Option<String>,
    /// The folder to open.
    #[serde(default)]
    pub path: String,
}

fn load_saved(path: &Path) -> Vec<SavedServer> {
    std::fs::read_to_string(path).ok().and_then(|t| serde_json::from_str(&t).ok()).unwrap_or_default()
}

fn store_saved(path: &Path, list: &[SavedServer]) -> CmdResult<()> {
    if let Some(dir) = path.parent() {
        let _ = std::fs::create_dir_all(dir);
    }
    std::fs::write(path, serde_json::to_string_pretty(list).map_err(err)?).map_err(err)
}

#[tauri::command]
pub async fn servers_list(state: State<'_, Shared>) -> CmdResult<Vec<SavedServer>> {
    let file = state.paths.servers.clone();
    blocking(move || Ok(load_saved(&file))).await
}

#[tauri::command]
pub async fn servers_save(state: State<'_, Shared>, mut entry: SavedServer, previous_name: Option<String>) -> CmdResult<Vec<SavedServer>> {
    let st = state.inner().clone();
    blocking(move || {
        // Only keep SSH key file locations between sessions when explicitly enabled.
        if !st.settings.read().remember_ssh_logins && matches!(entry.protocol, Protocol::Ssh | Protocol::Sftp) {
            entry.key_file = None;
        }
        let mut list = load_saved(&st.paths.servers);
        let prev = previous_name.as_deref().map(str::trim).filter(|n| !n.is_empty());
        list.retain(|s| s.name != entry.name && prev.is_none_or(|p| s.name != p));
        list.push(entry);
        list.sort_by_key(|s| s.name.to_lowercase());
        store_saved(&st.paths.servers, &list)?;
        Ok(list)
    })
    .await
}

#[tauri::command]
pub async fn servers_rename(state: State<'_, Shared>, old_name: String, new_name: String) -> CmdResult<Vec<SavedServer>> {
    let file = state.paths.servers.clone();
    blocking(move || {
        let trimmed = new_name.trim().to_string();
        if trimmed.is_empty() {
            return Err("Enter a name for the server.".into());
        }
        let mut list = load_saved(&file);
        if old_name == trimmed {
            return Ok(list);
        }
        if list.iter().any(|s| s.name != old_name && s.name.eq_ignore_ascii_case(&trimmed)) {
            return Err(format!("There is already a server called \"{trimmed}\"."));
        }
        let Some(entry) = list.iter_mut().find(|s| s.name == old_name) else {
            return Err(format!("Server \"{old_name}\" was not found."));
        };
        entry.name = trimmed;
        list.sort_by_key(|s| s.name.to_lowercase());
        store_saved(&file, &list)?;
        Ok(list)
    })
    .await
}

#[tauri::command]
pub async fn servers_remove(state: State<'_, Shared>, name: String) -> CmdResult<Vec<SavedServer>> {
    let file = state.paths.servers.clone();
    blocking(move || {
        let mut list = load_saved(&file);
        list.retain(|s| s.name != name);
        store_saved(&file, &list)?;
        Ok(list)
    })
    .await
}

/// Forget the fingerprint of a server (when its key legitimately changed).
#[tauri::command]
pub async fn servers_forget_host(state: State<'_, Shared>, host: String, port: u16) -> CmdResult<()> {
    let file = state.paths.known_hosts.clone();
    blocking(move || {
        let wanted = format!("{host}:{port} ");
        let text = std::fs::read_to_string(&file).unwrap_or_default();
        let kept: Vec<&str> = text.lines().filter(|l| !l.starts_with(&wanted)).collect();
        std::fs::write(&file, kept.join("\n") + if kept.is_empty() { "" } else { "\n" }).map_err(err)
    })
    .await
}

// ---------------------------------------------------------------------------
// Saved SSH keys, logins and consented passphrases (opt-in only)
// ---------------------------------------------------------------------------

#[derive(Serialize, Deserialize, Clone, Debug, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct SavedCredential {
    pub key: String,
    pub protocol: Protocol,
    pub host: String,
    pub port: u16,
    pub user: String,
    #[serde(default)]
    pub key_file: Option<String>,
    /// Saved ONLY when `remember_ssh_passphrase` consent is enabled.
    #[serde(default)]
    pub passphrase: String,
}

#[derive(Serialize, Clone, Debug)]
#[serde(rename_all = "camelCase")]
pub struct SshCredentialStatus {
    pub count: usize,
    pub with_passphrase: usize,
}

#[derive(Serialize, Clone, Debug)]
#[serde(rename_all = "camelCase")]
pub struct SshCredentialLookup {
    pub host: String,
    pub port: u16,
    pub user: String,
    pub key_file: Option<String>,
    pub has_passphrase: bool,
}

fn load_credentials(path: &Path) -> Vec<SavedCredential> {
    std::fs::read_to_string(path).ok().and_then(|t| serde_json::from_str(&t).ok()).unwrap_or_default()
}

fn store_credentials(path: &Path, list: &[SavedCredential]) -> CmdResult<()> {
    if list.is_empty() {
        let _ = std::fs::remove_file(path);
        return Ok(());
    }
    if let Some(dir) = path.parent() {
        let _ = std::fs::create_dir_all(dir);
    }
    let body = serde_json::to_string_pretty(list).map_err(err)?;
    std::fs::write(path, body).map_err(err)?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let _ = std::fs::set_permissions(path, std::fs::Permissions::from_mode(0o600));
    }
    Ok(())
}

fn upsert_credential(path: &Path, entry: SavedCredential) -> CmdResult<()> {
    let mut list = load_credentials(path);
    list.retain(|c| c.key != entry.key);
    list.push(entry);
    store_credentials(path, &list)
}

fn remove_credential(path: &Path, key: &str) -> CmdResult<()> {
    let mut list = load_credentials(path);
    list.retain(|c| c.key != key);
    store_credentials(path, &list)
}

fn strip_passphrases(path: &Path) -> CmdResult<()> {
    let mut list = load_credentials(path);
    for c in &mut list {
        c.passphrase.clear();
    }
    store_credentials(path, &list)
}

fn saved_ssh_server(st: &Shared, key: &str) -> Option<Server> {
    let (allow_login, allow_pass) = {
        let s = st.settings.read();
        (s.remember_ssh_logins, s.remember_ssh_passphrase)
    };
    if !allow_login {
        return None;
    }
    let cred = load_credentials(&st.paths.ssh_logins).into_iter().find(|c| c.key == key)?;
    Some(Server {
        protocol: cred.protocol,
        host: cred.host,
        port: cred.port,
        user: cred.user,
        password: if allow_pass { cred.passphrase } else { String::new() },
        key_file: cred.key_file,
        tls: false,
        trust: None,
    })
}

#[tauri::command]
pub async fn ssh_credentials_status(state: State<'_, Shared>) -> CmdResult<SshCredentialStatus> {
    let st = state.inner().clone();
    blocking(move || {
        if !st.settings.read().remember_ssh_logins {
            return Ok(SshCredentialStatus { count: 0, with_passphrase: 0 });
        }
        let list = load_credentials(&st.paths.ssh_logins);
        let with_passphrase = if st.settings.read().remember_ssh_passphrase {
            list.iter().filter(|c| !c.passphrase.is_empty()).count()
        } else {
            0
        };
        Ok(SshCredentialStatus { count: list.len(), with_passphrase })
    })
    .await
}

#[tauri::command]
pub async fn ssh_credentials_lookup(state: State<'_, Shared>, location: String) -> CmdResult<Option<SshCredentialLookup>> {
    let st = state.inner().clone();
    blocking(move || {
        if !st.settings.read().remember_ssh_logins {
            return Ok(None);
        }
        let Ok(loc) = Location::parse(&location) else { return Ok(None) };
        let key = loc.key();
        let allow_pass = st.settings.read().remember_ssh_passphrase;
        Ok(load_credentials(&st.paths.ssh_logins).into_iter().find(|c| c.key == key).map(|c| SshCredentialLookup {
            host: c.host,
            port: c.port,
            user: c.user,
            key_file: c.key_file,
            has_passphrase: allow_pass && !c.passphrase.is_empty(),
        }))
    })
    .await
}

#[tauri::command]
pub async fn ssh_credentials_clear(state: State<'_, Shared>, clear_keys: bool) -> CmdResult<Vec<SavedServer>> {
    let st = state.inner().clone();
    blocking(move || {
        if clear_keys {
            let _ = std::fs::remove_file(&st.paths.ssh_logins);
            let mut servers = load_saved(&st.paths.servers);
            let mut changed = false;
            for s in &mut servers {
                if matches!(s.protocol, Protocol::Ssh | Protocol::Sftp) && s.key_file.is_some() {
                    s.key_file = None;
                    changed = true;
                }
            }
            if changed {
                store_saved(&st.paths.servers, &servers)?;
            }
            return Ok(servers);
        }
        strip_passphrases(&st.paths.ssh_logins)?;
        Ok(load_saved(&st.paths.servers))
    })
    .await
}

// ---------------------------------------------------------------------------
// Jobs
// ---------------------------------------------------------------------------

/// Reports a job's progress on the transfers card (the same card deletes use).
struct Reporter {
    app: AppHandle,
    id: u64,
    action: &'static str,
    selected: u64,
    first_name: String,
    started: Instant,
    cancel: Arc<AtomicBool>,
    last: parking_lot::Mutex<Instant>,
    ask: Arc<crate::state::JobAsk>,
    /// Files left alone so far (shown as "skipped", not as failures).
    skipped: AtomicU64,
    /// Speed and time left, measured like a transfer's.
    meter: parking_lot::Mutex<fast_core::meter::Meter>,
    /// How the job travels, shown in Settings > Advanced > Transfers.
    method: String,
    /// Active while preparing/connecting/measuring before copying starts; keeps `elapsedSecs` ticking.
    prep_active: Arc<AtomicBool>,
    /// Current preparation count + human description shown on the progress card.
    prep_step: Arc<parking_lot::Mutex<(u64, String)>>,
}

impl Reporter {
    fn emit(&self, phase: DeletePhase, items: (u64, u64), bytes: (u64, u64), current: &str, result: &str, errors: &[(String, String)]) {
        self.emit_with(phase, items, bytes, current, result, errors, None);
    }

    #[allow(clippy::too_many_arguments)]
    fn emit_with(&self, phase: DeletePhase, items: (u64, u64), bytes: (u64, u64), current: &str, result: &str, errors: &[(String, String)], conflict: Option<fast_core::transfer::ConflictInfo>) {
        if phase != DeletePhase::Scanning {
            self.prep_active.store(false, Ordering::Relaxed);
        }
        let stats = (phase != DeletePhase::Scanning).then(|| {
            self.meter.lock().update(self.started.elapsed().as_secs_f64(), items.0, items.1, bytes.0, bytes.1).finish(phase == DeletePhase::Done)
        });
        let _ = self.app.emit(
            "delete-progress",
            DeleteProgress {
                id: self.id,
                phase,
                permanent: false,
                selected: self.selected,
                items_total: items.1,
                items_done: items.0,
                current: current.to_string(),
                errors: errors.iter().take(50).map(|(p, m)| TransferError { path: p.clone(), message: m.clone(), needs_elevation: false, dest: None }).collect(),
                error_count: errors.len() as u64,
                elapsed_secs: self.started.elapsed().as_secs_f64(),
                first_name: self.first_name.clone(),
                action: self.action.to_string(),
                result: result.to_string(),
                bytes_done: bytes.0,
                bytes_total: bytes.1,
                skipped: self.skipped.load(Ordering::Relaxed),
                conflict,
                stats,
                method: self.method.clone(),
            },
        );
    }

    /// What to do about a file that is already there: the setting says, or (with "ask") the
    /// person is asked and this waits for the answer. `None` means the job was cancelled.
    fn decide(&self, policy: fast_core::transfer::Conflict, sticky: &mut Option<fast_core::browse::Choice>, asked: &mut u64, c: &fast_core::browse::Clash, done: u64, total: u64) -> Option<fast_core::browse::Choice> {
        use fast_core::browse::Choice;
        use fast_core::transfer::{Conflict, Resolution};
        let from = |c: Conflict| match c {
            Conflict::Skip => Choice::Skip,
            Conflict::Overwrite => Choice::Replace,
            Conflict::KeepBoth | Conflict::Ask => Choice::KeepBoth,
        };
        let chosen = if policy != Conflict::Ask {
            Some(from(policy))
        } else if let Some(c) = *sticky {
            Some(c)
        } else {
            *asked += 1;
            let info = fast_core::transfer::ConflictInfo {
                name: c.name.clone(),
                src: c.src.clone(),
                dst: c.dst.to_string_lossy().into_owned(),
                src_size: c.src_size,
                dst_size: c.dst_size,
                src_modified: None,
                dst_modified: c.dst_modified,
                number: *asked,
            };
            *self.ask.answer.lock() = None;
            let mut last_sent: Option<Instant> = None;
            loop {
                if self.cancelled() {
                    return None;
                }
                if let Some((r, all)) = self.ask.answer.lock().take() {
                    let choice = match r {
                        Resolution::Skip => Choice::Skip,
                        Resolution::Replace => Choice::Replace,
                        Resolution::KeepBoth => Choice::KeepBoth,
                    };
                    if all {
                        *sticky = Some(choice);
                    }
                    break Some(choice);
                }
                // Say it again now and then: the app only shows one question at a time and retries.
                if last_sent.is_none_or(|t| t.elapsed() >= Duration::from_millis(300)) {
                    last_sent = Some(Instant::now());
                    self.emit_with(DeletePhase::Running, (done, total), (0, 0), &c.name, "", &[], Some(info.clone()));
                }
                std::thread::sleep(Duration::from_millis(25));
            }
        };
        if chosen == Some(Choice::Skip) {
            self.skipped.fetch_add(1, Ordering::Relaxed);
        }
        chosen
    }

    fn scanning(&self, found: u64) {
        let detail = self.prep_step.lock().1.clone();
        self.prep_step.lock().0 = found;
        self.emit(DeletePhase::Scanning, (0, found), (0, 0), &detail, "", &[]);
    }

    fn scanning_step(&self, found: u64, detail: impl Into<String>) {
        let detail = detail.into();
        *self.prep_step.lock() = (found, detail.clone());
        self.emit(DeletePhase::Scanning, (0, found), (0, 0), &detail, "", &[]);
    }

    /// At most ten updates a second.
    fn running(&self, items: (u64, u64), bytes: (u64, u64), current: &str) {
        let mut last = self.last.lock();
        if last.elapsed() >= Duration::from_millis(100) {
            *last = Instant::now();
            drop(last);
            self.emit(DeletePhase::Running, items, bytes, current, "", &[]);
        }
    }

    fn cancelled(&self) -> bool {
        self.cancel.load(Ordering::Relaxed)
    }
}

/// Ensure an `open` staging job produced an actual local file without errors, cleaning up on failure.
fn finalize_staged_open(stage_dir: Option<&Path>, target: &Path, failed: &[(String, String)], items_done: u64) -> CmdResult<()> {
    let err_msg = if let Some((_, why)) = failed.first() {
        Some(why.clone())
    } else if target.as_os_str().is_empty() || !target.exists() {
        let _ = items_done;
        Some("The file could not be fetched to open.".to_string())
    } else {
        None
    };
    if let Some(why) = err_msg {
        if let Some(dir) = stage_dir {
            let _ = std::fs::remove_dir_all(dir);
        }
        return Err(why);
    }
    Ok(())
}

#[derive(Default)]
struct Outcome {
    /// What was made (for "open": the downloaded file).
    result: String,
    items: u64,
    bytes: u64,
    failed: Vec<(String, String)>,
    /// Local folders whose listing changed.
    local_dirs: Vec<PathBuf>,
    /// Remote or mobile (`mtp://`) folders whose listing changed.
    remote_dirs: Vec<String>,
}

fn spawn_job(app: AppHandle, st: Shared, action: &'static str, method: String, selected: u64, first_name: String, body: impl FnOnce(&Reporter) -> CmdResult<Outcome> + Send + 'static) -> CmdResult<u64> {
    let id = st.next_id.fetch_add(1, Ordering::Relaxed);
    let cancel = Arc::new(AtomicBool::new(false));
    st.deletes.lock().insert(id, cancel.clone());
    let ask = Arc::new(crate::state::JobAsk::default());
    st.job_asks.lock().insert(id, ask.clone());
    let prep_active = Arc::new(AtomicBool::new(true));
    let prep_step = Arc::new(parking_lot::Mutex::new((0u64, "Getting ready…".to_string())));
    let reporter = Arc::new(Reporter {
        app: app.clone(),
        id,
        action,
        selected,
        first_name,
        started: Instant::now(),
        cancel: cancel.clone(),
        last: parking_lot::Mutex::new(Instant::now() - Duration::from_secs(1)),
        ask,
        skipped: AtomicU64::new(0),
        method,
        meter: parking_lot::Mutex::new(fast_core::meter::Meter::new(None)),
        prep_active: prep_active.clone(),
        prep_step: prep_step.clone(),
    });
    let beat_rep = reporter.clone();
    std::thread::Builder::new()
        .name(format!("remote-{id}"))
        .spawn(move || {
            // Keep elapsed_secs moving while connecting to a device or measuring large folders.
            let _beat = std::thread::Builder::new().name(format!("remote-{id}-prep")).spawn(move || {
                while prep_active.load(Ordering::Relaxed) && !beat_rep.cancelled() {
                    std::thread::sleep(Duration::from_millis(500));
                    if !prep_active.load(Ordering::Relaxed) || beat_rep.cancelled() {
                        break;
                    }
                    let (found, detail) = beat_rep.prep_step.lock().clone();
                    beat_rep.emit(DeletePhase::Scanning, (0, found), (0, 0), &detail, "", &[]);
                }
            });
            reporter.scanning(0);
            let outcome = body(&reporter);
            reporter.prep_active.store(false, Ordering::Relaxed);
            let cancelled = reporter.cancelled();
            if let Ok(ref o) = outcome {
                if !o.local_dirs.is_empty() {
                    crate::commands::fs_changed(&app, &st, o.local_dirs.clone());
                }
                if !o.remote_dirs.is_empty() {
                    notify_remote_dirs(&app, &st, o.remote_dirs.clone());
                }
            }
            match outcome {
                Ok(o) => {
                    let phase = if cancelled { DeletePhase::Cancelled } else { DeletePhase::Done };
                    reporter.emit(phase, (o.items, o.items), (o.bytes, o.bytes), "", &o.result, &o.failed);
                }
                Err(_) if cancelled => reporter.emit(DeletePhase::Cancelled, (0, 0), (0, 0), "", "", &[]),
                Err(e) => reporter.emit(DeletePhase::Failed, (0, 0), (0, 0), "", "", &[(String::new(), e)]),
            }
            st.deletes.lock().remove(&id);
            st.job_asks.lock().remove(&id);
            crate::commands::release_job(&st, id);
        })
        .map_err(err)?;
    Ok(id)
}

fn base_name(url_or_path: &str) -> String {
    url_or_path.trim_end_matches('/').rsplit('/').next().unwrap_or("").to_string()
}

/// Whether something is at `dir/name` on the server.
fn remote_taken(s: &mut dyn Session, dir: &str, name: &str) -> bool {
    s.exists(&format!("{}/{}", dir.trim_end_matches('/'), name)).unwrap_or(false)
}

/// Find out whether a remote item is a folder, and its size, by listing its parent.
fn stat_remote(s: &mut dyn Session, loc: &Location) -> fast_core::Result<(bool, u64)> {
    let Some(parent) = loc.parent() else { return Ok((true, 0)) };
    let name = loc.name().to_string();
    Ok(s.list(&parent.path)?.into_iter().find(|e| e.name == name).map(|e| (e.is_dir, e.size)).unwrap_or((false, 0)))
}

/// Copy or move between this computer and servers, or between servers.
/// With `open`, one file is fetched to a temporary place and `result` names it.
#[tauri::command]
pub async fn remote_copy_start(app: AppHandle, state: State<'_, Shared>, sources: Vec<String>, dest: String, mv: bool, open: bool) -> CmdResult<u64> {
    let st = state.inner().clone();
    if sources.is_empty() {
        return Err("Nothing to copy.".into());
    }
    let src_remote = remote::is_remote(&sources[0]);
    if sources.iter().any(|s| remote::is_remote(s) != src_remote) {
        return Err("Items from this computer and from a server cannot be copied together.".into());
    }
    let dest_remote = remote::is_remote(&dest);
    let action: &'static str = if open { "open" } else if dest_remote { "upload" } else { "download" };
    let first = base_name(&sources[0]);
    let n = sources.len() as u64;
    let st2 = st.clone();
    let method = fast_core::meter::server_method(&[sources[0].as_str(), dest.as_str()]);
    spawn_job(app, st, action, method, n, first, move |rep| {
        let st = st2;
        let done = AtomicU64::new(0);
        let total = AtomicU64::new(0);
        let items = AtomicU64::new(0);
        let current = parking_lot::Mutex::new(String::new());
        let on_bytes = |n: u64| {
            fast_core::telemetry::record_remote_io(if !dest_remote { n } else { 0 }, if dest_remote { n } else { 0 });
            let d = done.fetch_add(n, Ordering::Relaxed) + n;
            rep.running((items.load(Ordering::Relaxed), 0), (d, total.load(Ordering::Relaxed)), &current.lock());
        };
        let ctl = Control { cancel: &rep.cancel, on_bytes: &on_bytes };
        let mut out = Outcome::default();
        let mut tally = Tally::default();

        // Where files from a server land first when they have to pass through this computer.
        let stage: Option<PathBuf> = if open || (src_remote && dest_remote) {
            let d = st.paths.remote_tmp.join(format!("job-{}", rep.id));
            std::fs::create_dir_all(&d).map_err(err)?;
            Some(d)
        } else {
            None
        };

        let result = (|| -> CmdResult<()> {
            match (src_remote, dest_remote) {
                // This computer -> server
                (false, true) => {
                    let dloc = Location::parse(&dest).map_err(err)?;
                    let dest_name = device_label(&st, &dest);
                    rep.scanning_step(0, format!("Connecting to {dest_name}…"));
                    let mut lease = Lease::new(&st, &dloc.key(), true)?;
                    let paths: Vec<PathBuf> = sources.iter().map(PathBuf::from).collect();
                    let (mut files, mut bytes) = (0, 0);
                    for p in &paths {
                        let name = p.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_else(|| p.display().to_string());
                        rep.scanning_step(files, format!("Counting files in \"{name}\"…"));
                        let (f, b) = remote::measure_local(p);
                        files += f;
                        bytes += b;
                        rep.scanning(files);
                    }
                    total.store(bytes, Ordering::Relaxed);
                    for p in &paths {
                        let name = p.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
                        *current.lock() = name.clone();
                        rep.scanning_step(files, format!("Checking \"{name}\" in {dest_name}…"));
                        let unique = remote::free_name(&name, |n| remote_taken(lease.get(), &dloc.path, n));
                        let before = tally.failed.len();
                        let used_rclone = !mv
                            && tally.failed.is_empty()
                            && files >= 16
                            && bytes >= 4 * 1024 * 1024
                            && try_rclone_transfer(&st, &rep.cancel, Some(p), &dloc.child(&unique), None);
                        if used_rclone {
                            tally.files += files;
                            let total_b = total.load(Ordering::Relaxed);
                            done.store(total_b, Ordering::Relaxed);
                            items.store(files, Ordering::Relaxed);
                            rep.running((files, files), (total_b, total_b), &name);
                        } else {
                            remote::upload_tree_as(lease.get(), p, &dloc.path, &unique, false, &ctl, &mut tally).map_err(err)?;
                        }
                        if mv && tally.failed.len() == before {
                            let _ = if p.is_dir() { std::fs::remove_dir_all(p) } else { std::fs::remove_file(p) };
                            if let Some(parent) = p.parent() {
                                out.local_dirs.push(parent.to_path_buf());
                            }
                        }
                    }
                    out.remote_dirs.push(dloc.url());
                    out.result = dloc.url();
                }
                // Server -> this computer (or a temporary place, to open)
                (true, false) => {
                    let into: PathBuf = stage.clone().unwrap_or_else(|| PathBuf::from(&dest));
                    download_all(&st, rep, &sources, &into, mv, &ctl, &total, &current, &mut tally, &mut out)?;
                    if open {
                        let first = remote::safe_name(&base_name(&sources[0]));
                        out.result = into.join(first).to_string_lossy().into_owned();
                    } else {
                        out.result = dest.clone();
                        out.local_dirs.push(PathBuf::from(&dest));
                    }
                }
                // Server -> server
                (true, true) => {
                    let dloc = Location::parse(&dest).map_err(err)?;
                    let same = Location::parse(&sources[0]).map_err(err)?.key() == dloc.key();
                    if mv && same && sources.iter().all(|s| Location::parse(s).map(|l| l.key() == dloc.key()).unwrap_or(false)) {
                        // On one server a move is just a rename.
                        let mut lease = Lease::new(&st, &dloc.key(), false)?;
                        for s in &sources {
                            let sloc = Location::parse(s).map_err(err)?;
                            let name = sloc.name().to_string();
                            let unique = remote::free_name(&name, |n| remote_taken(lease.get(), &dloc.path, n));
                            if let Err(e) = lease.get().rename(&sloc.path, &format!("{}/{}", dloc.path.trim_end_matches('/'), unique)) {
                                tally.failed.push((s.clone(), e.to_string()));
                            } else {
                                tally.files += 1;
                                if let Some(parent) = sloc.parent() {
                                    out.remote_dirs.push(parent.url());
                                }
                            }
                        }
                        out.remote_dirs.push(dloc.url());
                        out.result = dloc.url();
                    } else if let Some((mut src, mut dst)) = direct_pair(&st, &sources, &dloc)? {
                        // Both ends can pass files straight through: they are read and written at the same time, and
                        // nothing is kept on this computer, so a big file is moved once, not twice.
                        let mut items: Vec<(Location, bool, u64)> = Vec::new();
                        for s in &sources {
                            let sloc = Location::parse(s).map_err(err)?;
                            let (is_dir, size) = stat_remote(src.get(), &sloc).map_err(err)?;
                            items.push((sloc, is_dir, size));
                        }
                        let (mut files, mut bytes) = (0, 0);
                        for (sloc, is_dir, size) in &items {
                            let (f, b) = remote::measure_tree(src.get(), &sloc.path, *is_dir, *size, &ctl).map_err(err)?;
                            files += f;
                            bytes += b;
                            rep.scanning(files);
                        }
                        total.fetch_add(bytes, Ordering::Relaxed);
                        for (sloc, is_dir, size) in &items {
                            let name = sloc.name().to_string();
                            *current.lock() = name.clone();
                            let unique = remote::free_name(&name, |n| remote_taken(dst.get(), &dloc.path, n));
                            let before = tally.failed.len();
                            let relayed = remote::relay_tree_as(src.get(), &sloc.path, *is_dir, *size, dst.get(), &dloc.path, &unique, false, &ctl, &mut tally);
                            let went_wrong = relayed.is_err() || tally.failed.len() > before;
                            if went_wrong && !rep.cancel.load(Ordering::Relaxed) && fast_core::transfer::careful::stage_mode() != fast_core::transfer::careful::Stage::Never {
                                // Passing the file straight through did not work: bring it to this computer first, then send it on.
                                let why = relayed.as_ref().err().map(|e| e.to_string()).or_else(|| tally.failed.last().map(|f| f.1.clone())).unwrap_or_default();
                                fast_core::activity::note(fast_core::activity::Level::Warn, "copy", "direct pass-through failed, trying by way of this computer", &format!("{name}: {why}"));
                                tally.failed.truncate(before);
                                let target = format!("{}/{}", dloc.path.trim_end_matches('/'), unique);
                                let _ = remote::remove_tree(dst.get(), &target, *is_dir, &ctl);
                                let tmp = stage.clone().expect("staging folder");
                                let local_name = remote::free_name(&name, |n| tmp.join(remote::safe_name(n)).exists());
                                remote::download_tree_as(src.get(), &sloc.path, *is_dir, &tmp, &local_name, false, &ctl, &mut tally).map_err(err)?;
                                let staged = tmp.join(remote::safe_name(&local_name));
                                if staged.exists() && tally.failed.len() == before {
                                    remote::upload_tree_as(dst.get(), &staged, &dloc.path, &unique, false, &ctl, &mut tally).map_err(err)?;
                                }
                                let _ = if staged.is_dir() { std::fs::remove_dir_all(&staged) } else { std::fs::remove_file(&staged) };
                            } else {
                                relayed.map_err(err)?;
                            }
                        }
                        if mv && tally.failed.is_empty() {
                            for (sloc, is_dir, _) in &items {
                                remote::remove_tree(src.get(), &sloc.path, *is_dir, &ctl).map_err(err)?;
                                if let Some(parent) = sloc.parent() {
                                    out.remote_dirs.push(parent.url());
                                }
                            }
                        }
                        out.remote_dirs.push(dloc.url());
                        out.result = dloc.url();
                    } else {
                        let tmp = stage.clone().expect("staging folder");
                        download_all(&st, rep, &sources, &tmp, false, &ctl, &total, &current, &mut tally, &mut out)?;
                        let mut lease = Lease::new(&st, &dloc.key(), true)?;
                        for s in &sources {
                            let name = remote::safe_name(&base_name(s));
                            let p = tmp.join(&name);
                            if !p.exists() {
                                continue;
                            }
                            let shown = name.to_string_lossy().into_owned();
                            *current.lock() = shown.clone();
                            let unique = remote::free_name(&shown, |n| remote_taken(lease.get(), &dloc.path, n));
                            remote::upload_tree_as(lease.get(), &p, &dloc.path, &unique, false, &ctl, &mut tally).map_err(err)?;
                        }
                        if mv && tally.failed.is_empty() {
                            for s in &sources {
                                let sloc = Location::parse(s).map_err(err)?;
                                let mut sl = Lease::new(&st, &sloc.key(), false)?;
                                let (is_dir, _) = stat_remote(sl.get(), &sloc).map_err(err)?;
                                remote::remove_tree(sl.get(), &sloc.path, is_dir, &ctl).map_err(err)?;
                                if let Some(parent) = sloc.parent() {
                                    out.remote_dirs.push(parent.url());
                                }
                            }
                        }
                        out.remote_dirs.push(dloc.url());
                        out.result = dloc.url();
                    }
                }
                (false, false) => return Err("Nothing to do on a server.".into()),
            }
            Ok(())
        })();

        // Staging is only needed while copying between servers; a file fetched
        // to be opened stays until the cache is cleaned (unless fetching failed).
        let res = result.and_then(|()| {
            if open {
                finalize_staged_open(stage.as_deref(), Path::new(&out.result), &tally.failed, tally.files)?;
            }
            Ok(())
        });
        if let (Some(dir), true) = (&stage, !open || res.is_err()) {
            let _ = std::fs::remove_dir_all(dir);
        }
        res?;
        out.items = tally.files;
        out.bytes = done.load(Ordering::Relaxed);
        out.failed = tally.failed;
        Ok(out)
    })
}

/// Two connections that can hand files from one to the other without this computer keeping them: one to where all the
/// `sources` are, and one to `dest`. `None` when they cannot (a kind of connection that cannot pass files through, or
/// both ends on one phone, which allows only one connection at a time): the caller then copies by way of a temporary
/// folder.
fn direct_pair(st: &Shared, sources: &[String], dest: &Location) -> CmdResult<Option<(Lease, Lease)>> {
    let first = Location::parse(&sources[0]).map_err(err)?;
    let one_place = sources.iter().all(|s| Location::parse(s).map(|l| l.key() == first.key()).unwrap_or(false));
    if !one_place || (first.protocol == Protocol::Mtp && first.key() == dest.key()) {
        return Ok(None);
    }
    let mut src = Lease::new(st, &first.key(), true)?;
    let mut dst = Lease::new(st, &dest.key(), true)?;
    Ok((src.get().streams() && dst.get().streams()).then_some((src, dst)))
}

#[allow(clippy::too_many_arguments)]
fn download_all(st: &Shared, rep: &Reporter, sources: &[String], into: &Path, mv: bool, ctl: &Control, total: &AtomicU64, current: &parking_lot::Mutex<String>, tally: &mut Tally, out: &mut Outcome) -> CmdResult<()> {
    let mut items: Vec<(Location, bool, u64)> = Vec::new();
    for s in sources {
        let loc = Location::parse(s).map_err(err)?;
        rep.scanning_step(0, format!("Connecting to {}…", device_label(st, s)));
        let mut lease = Lease::new(st, &loc.key(), false)?;
        rep.scanning_step(0, format!("Reading details for \"{}\"…", loc.name()));
        let (is_dir, size) = stat_remote(lease.get(), &loc).map_err(err)?;
        items.push((loc, is_dir, size));
    }
    // Count what is coming, so the bar has an end.
    let mut bytes = 0;
    let mut files = 0;
    for (loc, is_dir, size) in &items {
        rep.scanning_step(files, format!("Counting files in \"{}\"…", loc.name()));
        let mut lease = Lease::new(st, &loc.key(), false)?;
        let (f, b) = remote::measure_tree(lease.get(), &loc.path, *is_dir, *size, ctl).map_err(err)?;
        files += f;
        bytes += b;
        rep.scanning(files);
    }
    total.fetch_add(bytes, Ordering::Relaxed);
    for (loc, is_dir, _) in &items {
        let name = loc.name().to_string();
        *current.lock() = name.clone();
        let mut lease = Lease::new(st, &loc.key(), true)?;
        let unique = remote::free_name(&name, |n| into.join(remote::safe_name(n)).exists());
        let before = tally.failed.len();
        remote::download_tree_as(lease.get(), &loc.path, *is_dir, into, &unique, false, ctl, tally).map_err(err)?;
        if mv && tally.failed.len() == before {
            remote::remove_tree(lease.get(), &loc.path, *is_dir, ctl).map_err(err)?;
            if let Some(parent) = loc.parent() {
                out.remote_dirs.push(parent.url());
            }
        }
    }
    Ok(())
}

/// Delete files and folders on a server.
#[tauri::command]
pub async fn remote_remove_start(app: AppHandle, state: State<'_, Shared>, paths: Vec<String>) -> CmdResult<u64> {
    let st = state.inner().clone();
    if paths.is_empty() {
        return Err("Nothing to delete.".into());
    }
    let first = base_name(&paths[0]);
    let n = paths.len() as u64;
    let st2 = st.clone();
    let method = fast_core::meter::server_method(&[paths[0].as_str()]);
    spawn_job(app, st, "remote-delete", method, n, first, move |rep| {
        let st = st2;
        let items = AtomicU64::new(0);
        let on_bytes = |_: u64| {};
        let ctl = Control { cancel: &rep.cancel, on_bytes: &on_bytes };
        let mut out = Outcome::default();
        let mut locs = Vec::new();
        for p in &paths {
            let loc = Location::parse(p).map_err(err)?;
            rep.scanning_step(items.load(Ordering::Relaxed), format!("Connecting to {}…", device_label(&st, p)));
            let mut lease = Lease::new(&st, &loc.key(), false)?;
            rep.scanning_step(items.load(Ordering::Relaxed), format!("Counting items in \"{}\"…", loc.name()));
            let (is_dir, size) = stat_remote(lease.get(), &loc).map_err(err)?;
            let (files, _) = remote::measure_tree(lease.get(), &loc.path, is_dir, size, &ctl).map_err(err)?;
            rep.scanning(items.fetch_add(files.max(1), Ordering::Relaxed) + files.max(1));
            locs.push((loc, is_dir));
        }
        let total = items.load(Ordering::Relaxed);
        let mut done = 0;
        for (loc, is_dir) in locs {
            rep.running((done, total), (0, 0), loc.name());
            let mut lease = Lease::new(&st, &loc.key(), false)?;
            match remote::remove_tree(lease.get(), &loc.path, is_dir, &ctl) {
                Ok(n) => {
                    done += n;
                    if let Some(parent) = loc.parent() {
                        out.remote_dirs.push(parent.url());
                    }
                }
                Err(_) if rep.cancelled() => break,
                Err(e) => out.failed.push((loc.url(), e.to_string())),
            }
        }
        out.items = done;
        Ok(out)
    })
}

// ---------------------------------------------------------------------------
// Archives opened like folders (read-only). See fast_core::browse.
// ---------------------------------------------------------------------------

fn archive_loc(st: &Shared, url: &str) -> CmdResult<fast_core::browse::Loc> {
    let loc = fast_core::browse::Loc::parse(url).ok_or_else(|| "This is not a place inside an archive.".to_string())?;
    crate::commands::guard(st, &loc.archive.to_string_lossy())?;
    Ok(loc)
}

/// The contents of a folder inside an archive.
pub fn archive_list(st: &Shared, url: &str) -> CmdResult<Listing> {
    let loc = archive_loc(st, url)?;
    let show_hidden = st.settings.read().general.show_hidden;
    let items = fast_core::browse::index(&loc.archive).map_err(err)?;
    if !loc.inner.is_empty() && fast_core::browse::find(&items, &loc.inner).map(|i| !i.is_dir).unwrap_or(true) {
        return Err(format!("There is no folder \"{}\" in {}.", loc.inner, loc.name()));
    }
    let entries = fast_core::browse::entries_in(&items, &loc.inner, show_hidden);
    Ok(Listing { path: loc.url(), parent: loc.parent(), entries: Arc::new(entries), cached: false, streamed: false })
}

/// What the details pane shows for something inside an archive.
pub fn archive_details(st: &Shared, url: &str) -> CmdResult<fast_core::details::Details> {
    let loc = archive_loc(st, url)?;
    let items = fast_core::browse::index(&loc.archive).map_err(err)?;
    let found = fast_core::browse::find(&items, &loc.inner).ok_or_else(|| "Not found in the archive.".to_string())?;
    let name = loc.name();
    let (size, count) = if found.is_dir { fast_core::browse::size_under(&items, &loc.inner) } else { (found.size, 0) };
    Ok(fast_core::details::Details {
        extension: (!found.is_dir && !loc.inner.is_empty()).then(|| name.rsplit_once('.').map(|(_, e)| e.to_lowercase())).flatten(),
        name,
        path: loc.url(),
        parent: loc.parent(),
        kind: if found.is_dir { "folder" } else { "file" }.to_string(),
        size,
        size_on_disk: None,
        created: None,
        modified: found.modified,
        accessed: None,
        readonly: true,
        hidden: false,
        mime: None,
        symlink_target: None,
        unix: None,
        attributes: Vec::new(),
        image: None,
        item_count: found.is_dir.then_some(count),
        volume: None,
        media: Vec::new(),
    })
}

/// Unpack items from inside archives into a folder (`open` false), or one file into
/// a temporary place for opening (`open` true; `result` names it). A file that is already
/// in the folder is handled the way "When a file already exists" (File transfers) says:
/// asked about one by one, replaced, skipped or kept under a second name.
#[tauri::command]
pub async fn archive_copy_start(app: AppHandle, state: State<'_, Shared>, sources: Vec<String>, dest: String, open: bool, remove: Option<bool>) -> CmdResult<u64> {
    let remove = remove.unwrap_or(false) && !open;
    let st = state.inner().clone();
    if sources.is_empty() {
        return Err("Nothing to copy.".into());
    }
    let locs: Vec<fast_core::browse::Loc> = sources.iter().map(|s| archive_loc(&st, s)).collect::<CmdResult<_>>()?;
    let first = locs[0].name();
    let first_target = locs[0].inner.rsplit('/').next().unwrap_or("").to_string();
    let action: &'static str = if open { "open" } else { "unpack" };
    let n = locs.len() as u64;
    let policy: fast_core::transfer::Conflict = serde_json::from_value(serde_json::Value::String(st.settings.read().transfer.conflict.clone())).unwrap_or(fast_core::transfer::Conflict::Ask);
    let st2 = st.clone();
    let method = fast_core::meter::archive_method(&sources[0], false);
    spawn_job(app, st, action, method, n, first, move |rep| {
        let into = if open { st2.paths.remote_tmp.join(format!("archive-{}", rep.id)) } else { PathBuf::from(&dest) };
        std::fs::create_dir_all(&into).map_err(err)?;
        let mut groups: Vec<(PathBuf, Vec<String>)> = Vec::new();
        for l in locs {
            match groups.iter_mut().find(|(a, _)| *a == l.archive) {
                Some((_, v)) => v.push(l.inner),
                None => groups.push((l.archive, vec![l.inner])),
            }
        }
        let mut out = Outcome::default();
        // "Replace all" / "Skip all" in an answer holds for the rest of the job.
        let mut sticky: Option<fast_core::browse::Choice> = None;
        let mut asked = 0u64;
        for (archive, inners) in groups {
            let seen = std::cell::Cell::new((0u64, 0u64));
            let mut report = |done: u64, total: u64, current: &str| {
                seen.set((done, total));
                rep.running((done, total), (0, 0), current)
            };
            let mut decide = |c: &fast_core::browse::Clash| {
                let (done, total) = seen.get();
                rep.decide(policy, &mut sticky, &mut asked, c, done, total)
            };
            let r = fast_core::browse::extract_items_with(&archive, &inners, &into, &rep.cancel, &mut report, &mut decide).map_err(err)?;
            out.items += r.files;
            if r.refused > 0 {
                out.failed.push((archive.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default(), format!("{} item(s) were skipped (links, or names that lead outside the folder).", r.refused)));
            }
            if remove {
                // A move: what was copied out leaves the archive, but only when all of it arrived.
                let name = archive.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
                if r.existing > 0 || r.refused > 0 {
                    out.failed.push((name, "Copied, but not removed from the archive because some items were not copied (skipped or left alone).".into()));
                } else if let Err(e) = fast_core::edit::delete(&archive, &inners, &rep.cancel) {
                    out.failed.push((name, format!("Copied, but could not be removed from the archive. {e}")));
                }
            }
        }
        if open {
            let target = into.join(&first_target);
            finalize_staged_open(Some(&into), &target, &out.failed, out.items)?;
            out.result = target.to_string_lossy().into_owned();
        } else {
            out.result = dest.clone();
            out.local_dirs.push(PathBuf::from(&dest));
        }
        Ok(out)
    })
}

/// Put things into an archive, or move them around inside it: from disk, from the
/// same archive (move or copy) and from other archives. `op` is "copy" or "move".
/// A move takes the originals away once they are safely in.
#[tauri::command]
pub async fn archive_paste_start(app: AppHandle, state: State<'_, Shared>, sources: Vec<String>, dest: String, op: String) -> CmdResult<u64> {
    let st = state.inner().clone();
    let dest = archive_loc(&st, &dest)?;
    fast_core::edit::check_editable(&dest.archive).map_err(err)?;
    let moving = op == "move";
    let mut local: Vec<PathBuf> = Vec::new();
    let mut foreign: Vec<fast_core::browse::Loc> = Vec::new();
    let mut same: Vec<fast_core::browse::Loc> = Vec::new();
    for src in &sources {
        if fast_core::browse::is_loc(src) {
            let l = archive_loc(&st, src)?;
            if moving && l.archive == dest.archive {
                same.push(l);
            } else {
                foreign.push(l);
            }
        } else {
            crate::commands::guard(&st, src)?;
            local.push(PathBuf::from(src));
        }
    }
    let first = sources.first().map(|s| s.rsplit(['/', '\\']).next().unwrap_or("").to_string()).unwrap_or_default();
    let n = sources.len() as u64;
    let st2 = st.clone();
    let method = fast_core::meter::archive_method(&dest.archive.to_string_lossy(), true);
    spawn_job(app, st, "pack", method, n, first, move |rep| {
        let mut out = Outcome::default();
        let mut report = |done: u64, total: u64, current: &str| rep.running((done, total), (0, 0), current);
        // Moves inside the same archive are only renames of entries.
        if !same.is_empty() {
            let inners: Vec<String> = same.iter().map(|l| l.inner.clone()).collect();
            let moved = fast_core::edit::move_within(&dest.archive, &inners, &dest.inner, &rep.cancel, &mut report).map_err(err)?;
            out.items += moved.len() as u64;
        }
        // Everything else is first laid out on disk, then added.
        let stage = st2.paths.remote_tmp.join(format!("stage-{}", rep.id));
        let staged: Result<Vec<PathBuf>, String> = (|| {
            let mut paths = local.clone();
            for (i, l) in foreign.iter().enumerate() {
                let into = stage.join(i.to_string());
                fast_core::browse::extract_items(&l.archive, std::slice::from_ref(&l.inner), &into, &rep.cancel, &mut report).map_err(err)?;
                paths.push(into.join(l.inner.rsplit('/').next().unwrap_or("")));
            }
            Ok(paths)
        })();
        let result = staged.and_then(|paths| {
            if paths.is_empty() {
                return Ok(0);
            }
            fast_core::edit::add(&dest.archive, &dest.inner, &paths, &rep.cancel, &mut report).map_err(err)
        });
        let _ = std::fs::remove_dir_all(&stage);
        out.items += result?;
        if moving {
            // The originals go once they are in: files on disk, and items of other archives.
            for p in &local {
                let r = if p.is_dir() { std::fs::remove_dir_all(p) } else { std::fs::remove_file(p) };
                if let Err(e) = r {
                    out.failed.push((p.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default(), format!("Added, but could not be removed from its folder: {e}")));
                } else {
                    out.local_dirs.extend(p.parent().map(|d| d.to_path_buf()));
                }
            }
            let mut by_archive: Vec<(PathBuf, Vec<String>)> = Vec::new();
            for l in &foreign {
                match by_archive.iter_mut().find(|(a, _)| *a == l.archive) {
                    Some((_, v)) => v.push(l.inner.clone()),
                    None => by_archive.push((l.archive.clone(), vec![l.inner.clone()])),
                }
            }
            for (archive, inners) in by_archive {
                if let Err(e) = fast_core::edit::delete(&archive, &inners, &rep.cancel) {
                    out.failed.push((archive.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default(), format!("Copied in, but could not be removed from where it was. {e}")));
                }
            }
        }
        out.local_dirs.extend(dest.archive.parent().map(Path::to_path_buf));
        out.result = dest.url();
        Ok(out)
    })
}

fn one_archive(st: &Shared, locs: &[String]) -> CmdResult<(PathBuf, Vec<String>)> {
    let mut archive: Option<PathBuf> = None;
    let mut inners = Vec::new();
    for l in locs {
        let loc = archive_loc(st, l)?;
        match &archive {
            Some(a) if *a != loc.archive => return Err("Delete from one archive at a time.".into()),
            _ => archive = Some(loc.archive.clone()),
        }
        inners.push(loc.inner);
    }
    Ok((archive.ok_or_else(|| "Nothing to delete.".to_string())?, inners))
}

/// Delete items from inside an archive. This cannot be undone.
#[tauri::command]
pub async fn archive_delete(app: AppHandle, state: State<'_, Shared>, locs: Vec<String>) -> CmdResult<()> {
    let st = state.inner().clone();
    blocking(move || {
        let (archive, inners) = one_archive(&st, &locs)?;
        fast_core::edit::delete(&archive, &inners, &std::sync::atomic::AtomicBool::new(false)).map_err(err)?;
        if let Some(parent) = archive.parent() {
            crate::commands::fs_changed(&app, &st, vec![parent.to_path_buf()]);
        }
        Ok(())
    })
    .await
}

/// Rename an item inside an archive. Returns its new location.
#[tauri::command]
pub async fn archive_rename(app: AppHandle, state: State<'_, Shared>, loc: String, new_name: String) -> CmdResult<String> {
    let st = state.inner().clone();
    blocking(move || {
        let l = archive_loc(&st, &loc)?;
        let to = fast_core::edit::rename(&l.archive, &l.inner, &new_name, &std::sync::atomic::AtomicBool::new(false)).map_err(err)?;
        if let Some(parent) = l.archive.parent() {
            crate::commands::fs_changed(&app, &st, vec![parent.to_path_buf()]);
        }
        Ok(fast_core::browse::loc_url(&l.archive, &to))
    })
    .await
}

/// Make a folder or an empty file inside an archive. Returns its location.
#[tauri::command]
pub async fn archive_create(app: AppHandle, state: State<'_, Shared>, dir: String, name: String, folder: bool) -> CmdResult<String> {
    let st = state.inner().clone();
    blocking(move || {
        let l = archive_loc(&st, &dir)?;
        let to = fast_core::edit::create(&l.archive, &l.inner, &name, folder, &std::sync::atomic::AtomicBool::new(false)).map_err(err)?;
        if let Some(parent) = l.archive.parent() {
            crate::commands::fs_changed(&app, &st, vec![parent.to_path_buf()]);
        }
        Ok(fast_core::browse::loc_url(&l.archive, &to))
    })
    .await
}

/// Remove staging folders under `root` whose names start with `prefix`. With `older_than`, only
/// those not touched for that long (so one a transfer is still reading from stays); with
/// `None`, all of them (at startup, when no transfer can be running).
pub fn sweep_staging(root: &std::path::Path, prefix: &str, older_than: Option<std::time::Duration>) {
    let Ok(rd) = std::fs::read_dir(root) else { return };
    for e in rd.flatten() {
        if !e.file_name().to_string_lossy().starts_with(prefix) {
            continue;
        }
        if let Some(age) = older_than {
            let modified = e.metadata().and_then(|m| m.modified()).ok();
            if modified.and_then(|m| m.elapsed().ok()).is_none_or(|el| el < age) {
                continue;
            }
        }
        let _ = std::fs::remove_dir_all(e.path());
    }
}

/// Unpack items from archives into a staging folder, so that real files can be put on
/// the system clipboard for other programs. Returns the staged paths, one per source.
/// The previous staging is removed.
#[tauri::command]
pub async fn archive_stage(state: State<'_, Shared>, sources: Vec<String>) -> CmdResult<Vec<String>> {
    use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
    static STAGE_SEQ: AtomicU64 = AtomicU64::new(1);

    if sources.is_empty() {
        return Ok(Vec::new());
    }
    let st = state.inner().clone();
    blocking(move || {
        let root = st.paths.remote_tmp.clone();
        sweep_staging(&root, "clip-", Some(std::time::Duration::from_secs(6 * 3600)));
        let stamp = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_millis()).unwrap_or(0);
        let seq = STAGE_SEQ.fetch_add(1, Ordering::Relaxed);
        let stage = root.join(format!("clip-{stamp}-{seq}"));
        let cancel = AtomicBool::new(false);
        let mut out = Vec::new();
        for (i, s) in sources.iter().enumerate() {
            let l = archive_loc(&st, s)?;
            let inner = l.inner.trim_end_matches('/');
            if inner.is_empty() {
                return Err("Cannot drag out an entire archive root without selecting items.".into());
            }
            let into = stage.join(i.to_string());
            fast_core::browse::extract_items(&l.archive, &[inner.to_string()], &into, &cancel, &mut |_, _, _| {}).map_err(err)?;
            let leaf = inner.rsplit('/').next().unwrap_or("");
            let expected = into.join(leaf);
            let staged = if expected.exists() {
                expected
            } else {
                // If extraction sanitized the entry name, pick the single extracted top-level entry.
                std::fs::read_dir(&into)
                    .ok()
                    .and_then(|mut it| it.next())
                    .and_then(|e| e.ok())
                    .map(|e| e.path())
                    .filter(|p| p.exists())
                    .ok_or_else(|| format!("Staged archive item not found for {inner}"))?
            };
            out.push(staged.to_string_lossy().into_owned());
        }
        Ok(out)
    })
    .await
}

/// What `remote_stage_start` answers when the items are over the limit it was given (the interface does not show it as a failure).
pub const TOO_BIG_TO_STAGE: &str = "too-big-to-stage";
// (the answer carries the size in MB after a colon, for the message)

/// The size of the files among these items together, and whether any of them is a folder (or could not be found). Each
/// folder is listed once, however many of its items are asked about.
fn file_sizes(st: &Shared, sources: &[String]) -> CmdResult<(u64, bool)> {
    let mut listings: std::collections::HashMap<String, Vec<remote::Entry>> = std::collections::HashMap::new();
    let (mut total, mut folder) = (0u64, false);
    for s in sources {
        let loc = Location::parse(s).map_err(err)?;
        let Some(parent) = loc.parent() else {
            folder = true;
            continue;
        };
        let key = parent.url();
        if !listings.contains_key(&key) {
            let mut lease = Lease::new(st, &loc.key(), false)?;
            listings.insert(key.clone(), lease.get().list(&parent.path).map_err(err)?);
        }
        match listings[&key].iter().find(|e| e.name == loc.name()) {
            Some(e) if !e.is_dir => total += e.size,
            _ => folder = true,
        }
    }
    Ok((total, folder))
}

/// Fetch items from a server or phone into real files, so they can go on the system clipboard and be pasted in other
/// programs. Each item gets its own folder (like `archive_stage`), and the job's result lists the files, one per line.
#[tauri::command]
pub async fn remote_stage_start(app: AppHandle, state: State<'_, Shared>, sources: Vec<String>, max_mb: Option<u64>, allow_folders: Option<bool>) -> CmdResult<u64> {
    let st = state.inner().clone();
    if sources.is_empty() || sources.iter().any(|s| !remote::is_remote(s)) {
        return Err("Only items on a server or phone can be fetched this way.".into());
    }
    // A limit: nothing is fetched for something bigger. A folder's size is not known without a walk, so it counts as
    // too big unless the caller accepts folders (a drag out of the window does: the person is holding it right there).
    if let Some(mb) = max_mb {
        let (st3, list) = (st.clone(), sources.clone());
        let (bytes, folder) = blocking(move || file_sizes(&st3, &list)).await?;
        if bytes > mb.saturating_mul(1 << 20) || (folder && !allow_folders.unwrap_or(false)) {
            return Err(format!("{TOO_BIG_TO_STAGE}:{}", bytes >> 20));
        }
    }
    let first = base_name(&sources[0]);
    let n = sources.len() as u64;
    let method = fast_core::meter::server_method(&[sources[0].as_str(), ""]);
    let st2 = st.clone();
    spawn_job(app, st, "stage", method, n, first, move |rep| {
        let st = st2;
        let root = st.paths.remote_tmp.clone();
        sweep_staging(&root, "clip-", Some(std::time::Duration::from_secs(6 * 3600)));
        let stamp = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_millis()).unwrap_or(0);
        let stage = root.join(format!("clip-{stamp}-{}", rep.id));
        let done = AtomicU64::new(0);
        let total = AtomicU64::new(0);
        let current = parking_lot::Mutex::new(String::new());
        let on_bytes = |n: u64| {
            let d = done.fetch_add(n, Ordering::Relaxed) + n;
            rep.running((0, 0), (d, total.load(Ordering::Relaxed)), &current.lock());
        };
        let ctl = Control { cancel: &rep.cancel, on_bytes: &on_bytes };
        let mut out = Outcome::default();
        let mut tally = Tally::default();
        let mut files: Vec<String> = Vec::new();
        for (i, s) in sources.iter().enumerate() {
            let into = stage.join(i.to_string());
            std::fs::create_dir_all(&into).map_err(err)?;
            download_all(&st, rep, std::slice::from_ref(s), &into, false, &ctl, &total, &current, &mut tally, &mut out)?;
            let path = into.join(remote::safe_name(&base_name(s)));
            if path.exists() {
                files.push(path.to_string_lossy().into_owned());
            }
        }
        if files.is_empty() && tally.failed.is_empty() && !rep.cancelled() {
            return Err("Nothing could be fetched.".into());
        }
        out.result = files.join("\n");
        out.items = tally.files;
        out.bytes = done.load(Ordering::Relaxed);
        out.failed = tally.failed;
        Ok(out)
    })
}

/// Classify a remote filename when extension or well-known Unix name makes it clear whether it is
/// text (`Some(true)`), byte-based/binary (`Some(false)`), or ambiguous (`None`, check leading bytes).
pub fn classify_remote_filename(name: &str) -> Option<bool> {
    let lower = name.rsplit('/').next().unwrap_or(name).to_ascii_lowercase();
    if lower.is_empty() {
        return None;
    }
    // Rotated or numbered archive backups (e.g. `alternatives.tar.0`, `backup.tar.1`).
    if lower.contains(".tar.") {
        return Some(false);
    }
    const BINARY_EXTS: &[&str] = &[
        "zip", "7z", "rar", "tar", "gz", "tgz", "bz2", "tbz", "tbz2", "xz", "txz", "zst", "lz4", "cab", "wim", "arj", "lzh", "lha", "cpio",
        "iso", "img", "dmg", "vhd", "vhdx", "vmdk", "exe", "msi", "app", "apk", "deb", "rpm", "appimage", "pkg", "dll", "so", "dylib", "sys",
        "bin", "dat", "o", "a", "obj", "lib", "wasm", "pyc", "class", "jar",
        "png", "jpg", "jpeg", "gif", "webp", "bmp", "ico", "tif", "tiff", "heic", "heif", "avif", "psd", "ai", "xcf", "fig", "sketch",
        "mp4", "mkv", "mov", "avi", "webm", "wmv", "flv", "m4v", "mpg", "mpeg", "3gp", "3g2", "m2ts", "m2t", "m2v", "ogv", "ogm", "vob", "asf", "divx", "f4v", "rm", "rmvb", "mxf", "tod",
        "mp3", "flac", "wav", "ogg", "m4a", "aac", "opus", "wma", "aiff", "mid", "midi",
        "pdf", "doc", "docx", "docm", "odt", "pages", "xls", "xlsx", "xlsm", "ods", "numbers", "ppt", "pptx", "pps", "ppsx", "odp", "key", "epub", "mobi", "azw3",
        "db", "sqlite", "sqlite3", "mdb", "accdb", "ttf", "otf", "woff", "woff2", "fbx", "stl", "blend", "glb", "kdbx", "pfx", "gpg",
    ];
    const TEXT_EXTS: &[&str] = &[
        "txt", "md", "markdown", "rst", "adoc", "tex", "rtf", "csv", "tsv", "log", "out", "err",
        "js", "mjs", "cjs", "jsx", "ts", "tsx", "rs", "py", "go", "c", "h", "cpp", "cc", "cxx", "hpp", "hh", "java", "kt", "kts", "swift",
        "cs", "vb", "php", "rb", "lua", "dart", "scala", "r", "jl", "zig", "hs", "ex", "exs", "erl", "clj", "sql",
        "html", "htm", "css", "scss", "sass", "less", "vue", "svelte", "astro", "sh", "bash", "zsh", "fish", "ksh", "csh",
        "bat", "cmd", "ps1", "awk", "sed", "pl", "pm", "patch", "diff", "graphql", "gql", "proto",
        "json", "jsonc", "json5", "yaml", "yml", "toml", "xml", "svg", "ini", "cfg", "conf", "cnf", "cf", "env", "properties", "props",
        "plist", "reg", "lock", "service", "socket", "timer", "target", "mount", "automount", "path", "slice", "scope", "rules", "list", "sources",
        "repo", "desktop", "gitignore", "gitattributes", "gitmodules", "editorconfig", "htaccess", "npmrc", "yarnrc",
        "bak", "old", "orig", "sample", "example", "dist", "default", "pem", "crt", "cer", "pub", "nix", "mk", "cmake", "gradle", "tf", "tfvars", "hcl", "dockerfile",
    ];
    const TEXT_NAMES: &[&str] = &[
        "makefile", "gnumakefile", "cmakelists.txt", "dockerfile", "containerfile", "vagrantfile", "procfile", "gemfile", "rakefile",
        "license", "copying", "notice", "authors", "changelog", "readme", "todo", "hosts", "hostname", "resolv.conf", "nsswitch.conf",
        "fstab", "mtab", "crypttab", "exports", "passwd", "passwd-", "group", "group-", "shadow", "shadow-", "gshadow", "gshadow-",
        "sudoers", "shells", "profile", "bash_profile", "bash_logout", "bashrc", "zshrc", "zprofile", "vimrc", "nanorc", "tmux.conf",
        "gitconfig", "authorized_keys", "known_hosts", "config", "issue", "motd", "os-release", "lsb-release", "crontab", "anacrontab", "inittab", "modules", "sysctl.conf",
    ];
    if let Some((_, ext)) = lower.rsplit_once('.') {
        if BINARY_EXTS.contains(&ext) {
            return Some(false);
        }
        if TEXT_EXTS.contains(&ext) {
            return Some(true);
        }
    }
    if TEXT_NAMES.contains(&lower.as_str()) {
        return Some(true);
    }
    None
}

/// Say whether a file on a remote server is text-based (`true`) or byte-based (`false`),
/// checking filename first and falling back to sniffing up to 4 KB without a full copy.
#[tauri::command]
pub async fn remote_is_text(state: State<'_, Shared>, path: String) -> CmdResult<bool> {
    let st = state.inner().clone();
    blocking(move || {
        let loc = Location::parse(&path).map_err(err)?;
        if let Some(known) = classify_remote_filename(loc.name()) {
            return Ok(known);
        }
        let mut lease = Lease::new(&st, &loc.key(), false)?;
        let Ok(head) = lease.get().read_head(&loc.path, 4096) else {
            return Ok(false);
        };
        Ok(fast_core::columns_extra::is_text(&head))
    })
    .await
}

/// Open an SSH/SFTP file in Visual Studio Code using VS Code Remote-SSH (`--file-uri`), without copying bytes first.
#[tauri::command]
pub async fn remote_open_vscode(path: String) -> CmdResult<()> {
    blocking(move || {
        let loc = Location::parse(&path).map_err(err)?;
        if !matches!(loc.protocol, Protocol::Ssh | Protocol::Sftp) {
            return Err("Only SSH and SFTP files can open in VS Code Remote-SSH.".into());
        }
        fast_core::openwith::open_vscode_ssh(&loc.user, &loc.host, loc.port, &loc.path).map_err(err)
    })
    .await
}

#[cfg(test)]
mod credential_tests {
    use super::*;

    #[test]
    fn saves_looks_up_and_strips_ssh_credentials() {
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("ssh-logins.json");
        let cred = SavedCredential {
            key: "ssh://me@example.com".into(),
            protocol: Protocol::Ssh,
            host: "example.com".into(),
            port: 22,
            user: "me".into(),
            key_file: Some("/home/me/.ssh/id_ed25519".into()),
            passphrase: "secret".into(),
        };
        upsert_credential(&file, cred.clone()).unwrap();
        assert_eq!(load_credentials(&file), vec![cred]);

        strip_passphrases(&file).unwrap();
        let loaded = load_credentials(&file);
        assert_eq!(loaded.len(), 1);
        assert_eq!(loaded[0].key_file.as_deref(), Some("/home/me/.ssh/id_ed25519"));
        assert!(loaded[0].passphrase.is_empty());

        remove_credential(&file, "ssh://me@example.com").unwrap();
        assert!(load_credentials(&file).is_empty());
        assert!(!file.exists());
    }

    #[test]
    fn finalize_staged_open_rejects_failures_and_missing_files_and_cleans_stage() {
        let dir = tempfile::tempdir().unwrap();
        let stage = dir.path().join("job-1");
        std::fs::create_dir_all(&stage).unwrap();
        let missing = stage.join("shadow.bak");

        let err = finalize_staged_open(Some(&stage), &missing, &[("shadow.bak".into(), "The server does not allow this".into())], 0).unwrap_err();
        assert!(err.contains("The server does not allow this"));
        assert!(!stage.exists());

        std::fs::create_dir_all(&stage).unwrap();
        let err = finalize_staged_open(Some(&stage), &missing, &[], 0).unwrap_err();
        assert!(err.contains("could not be fetched"));
        assert!(!stage.exists());

        std::fs::create_dir_all(&stage).unwrap();
        let present = stage.join("ok.txt");
        std::fs::write(&present, b"hello").unwrap();
        finalize_staged_open(Some(&stage), &present, &[], 1).unwrap();
        assert!(present.exists());
    }

    #[test]
    fn classifies_remote_text_and_binary_filenames() {
        assert_eq!(classify_remote_filename("shadow.bak"), Some(true));
        assert_eq!(classify_remote_filename("gshadow.bak"), Some(true));
        assert_eq!(classify_remote_filename("notes.txt"), Some(true));
        assert_eq!(classify_remote_filename("Makefile"), Some(true));
        assert_eq!(classify_remote_filename("alternatives.tar.0"), Some(false));
        assert_eq!(classify_remote_filename("archive.tar.gz"), Some(false));
        assert_eq!(classify_remote_filename("photo.png"), Some(false));
        assert_eq!(classify_remote_filename("mystery_file"), None);
    }

    #[test]
    fn rclone_env_spec_isolates_credentials_and_skips_unsupported_protocols() {
        let srv = Server {
            protocol: Protocol::Sftp,
            host: "nas.local".into(),
            port: 2222,
            user: "alice".into(),
            password: "raw-secret-never-in-args".into(),
            key_file: None,
            tls: false,
            trust: None,
        };
        assert!(rclone_env_spec("fastremote", &srv, None).is_none());
        let (prefix, envs) = rclone_env_spec("fastremote", &srv, Some("OBSCURED")).unwrap();
        assert_eq!(prefix, "fastremote:");
        assert!(envs.contains(&("RCLONE_CONFIG_FASTREMOTE_TYPE".into(), "sftp".into())));
        assert!(envs.contains(&("RCLONE_CONFIG_FASTREMOTE_PASS".into(), "OBSCURED".into())));
        assert!(!envs.iter().any(|(_, v)| v.contains("raw-secret-never-in-args")));

        let mtp = Server { protocol: Protocol::Mtp, ..srv };
        assert!(rclone_env_spec("fastremote", &mtp, None).is_none());
    }

    #[test]
    fn sweep_staging_respects_prefix_age_and_concurrent_cleanups() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        let clip_a = root.join("clip-100");
        let clip_b = root.join("clip-200");
        let keep_dir = root.join("keep-999");
        std::fs::create_dir_all(&clip_a).unwrap();
        std::fs::create_dir_all(&clip_b).unwrap();
        std::fs::create_dir_all(&keep_dir).unwrap();
        std::fs::write(clip_a.join("part.bin"), b"1").unwrap();

        // Active (just created) folders must survive a TTL sweep.
        sweep_staging(root, "clip-", Some(std::time::Duration::from_secs(3600)));
        assert!(clip_a.exists() && clip_b.exists() && keep_dir.exists());

        // Startup unconditional sweep (`None`) removes matching prefix concurrently without panicking, keeping other prefixes intact.
        let handles: Vec<_> = (0..4)
            .map(|_| {
                let r = root.to_path_buf();
                std::thread::spawn(move || sweep_staging(&r, "clip-", None))
            })
            .collect();
        for h in handles {
            h.join().expect("concurrent sweep must not panic");
        }
        assert!(!clip_a.exists() && !clip_b.exists());
        assert!(keep_dir.exists());
    }
}
