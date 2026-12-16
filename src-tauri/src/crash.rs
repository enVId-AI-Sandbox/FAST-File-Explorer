//! Crash log commands, and the sending of reports to the developer through the project's bug report form.
//! Automatic sending is off until the person turns it on in Settings (`crash.github`), or presses Send on one report.

use crate::commands::CmdResult;
use crate::feedback::TelemetryMetric;
use crate::state::Shared;
use fast_core::crashlog;
use serde::Serialize;
use std::collections::HashSet;
use tauri::State;

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct LogInfo {
    pub name: String,
    pub bytes: u64,
    pub modified: u64,
    pub sent: bool,
}

#[tauri::command]
pub fn crash_note(lines: Vec<String>) {
    for l in lines.iter().take(200) {
        crashlog::note(&l.chars().take(300).collect::<String>());
    }
}

#[tauri::command]
pub fn crash_context(text: String) {
    crashlog::set_context(&text.chars().take(2000).collect::<String>());
}

/// The page caught an error of its own.
#[tauri::command]
pub fn crash_report(kind: String, message: String) {
    crashlog::note(&format!("!! page error: {}", message.lines().next().unwrap_or("").chars().take(200).collect::<String>()));
    crashlog::flush();
    crashlog::report(&kind.chars().take(60).collect::<String>(), &message.chars().take(8000).collect::<String>(), None);
}

#[tauri::command]
pub async fn crash_logs(state: State<'_, Shared>) -> CmdResult<Vec<LogInfo>> {
    let dir = state.paths.crash.clone();
    tauri::async_runtime::spawn_blocking(move || {
        crashlog::list(&dir)
            .into_iter()
            .map(|l| LogInfo { name: l.name, bytes: l.bytes, modified: l.modified, sent: l.sent })
            .collect()
    })
    .await
    .map_err(|e| e.to_string())
}

fn safe_name(name: &str) -> bool {
    name.starts_with("crash-") && name.ends_with(".txt") && !name.contains(['/', '\\'])
}

#[tauri::command]
pub async fn crash_log_read(state: State<'_, Shared>, name: String) -> CmdResult<String> {
    if !safe_name(&name) {
        return Err("Not a crash log".into());
    }
    let path = state.paths.crash.join(name);
    tauri::async_runtime::spawn_blocking(move || std::fs::read_to_string(path).map_err(|e| e.to_string()))
        .await
        .map_err(|e| e.to_string())?
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct BugReportPreview {
    pub name: String,
    pub metrics: Vec<TelemetryMetric>,
    pub preview_text: String,
}

fn parse_crash_metrics(raw: &str) -> Vec<TelemetryMetric> {
    let mut vals: std::collections::HashMap<&str, String> = std::collections::HashMap::new();
    let mut has_context = false;
    let mut has_events = false;
    for line in raw.lines() {
        let trimmed = line.trim_end();
        if let Some(rest) = trimmed.strip_prefix("App:") {
            vals.insert("appVersion", rest.trim().to_string());
        } else if let Some(rest) = trimmed.strip_prefix("Build:") {
            if let Some(app) = vals.get_mut("appVersion") {
                app.push_str(&format!(" ({})", rest.trim()));
            }
        } else if let Some(rest) = trimmed.strip_prefix("OS:") {
            vals.insert("os", rest.trim().to_string());
        } else if let Some(rest) = trimmed.strip_prefix("Arch:") {
            vals.insert("arch", rest.trim().to_string());
        } else if let Some(rest) = trimmed.strip_prefix("CPU:") {
            vals.insert("cpu", rest.trim().to_string());
        } else if let Some(rest) = trimmed.strip_prefix("Memory:") {
            vals.insert("memory", rest.trim().to_string());
        } else if let Some(rest) = trimmed.strip_prefix("WebView:") {
            vals.insert("webview", rest.trim().to_string());
        } else if trimmed.starts_with("--- Window state") {
            has_context = true;
        } else if trimmed.starts_with("--- What happened last") || trimmed.starts_with("--- Commands still running") {
            has_events = true;
        }
    }
    let mut out = vec![
        TelemetryMetric {
            id: "appVersion".into(),
            label: "App version & build".into(),
            value: vals.remove("appVersion").unwrap_or_else(|| "FAST File Explorer".into()),
        },
        TelemetryMetric {
            id: "os".into(),
            label: "Operating system & kernel".into(),
            value: vals.remove("os").unwrap_or_else(|| "Not recorded".into()),
        },
        TelemetryMetric {
            id: "arch".into(),
            label: "CPU architecture".into(),
            value: vals.remove("arch").unwrap_or_else(|| std::env::consts::ARCH.into()),
        },
        TelemetryMetric {
            id: "cpu".into(),
            label: "Processor & logical cores".into(),
            value: vals.remove("cpu").unwrap_or_else(|| "Not recorded".into()),
        },
        TelemetryMetric {
            id: "memory".into(),
            label: "Memory total, free & swap".into(),
            value: vals.remove("memory").unwrap_or_else(|| "Not recorded".into()),
        },
        TelemetryMetric {
            id: "webview".into(),
            label: "WebView runtime".into(),
            value: vals.remove("webview").unwrap_or_else(|| "Not recorded".into()),
        },
    ];
    if has_context {
        out.push(TelemetryMetric {
            id: "context".into(),
            label: "Last window state (redacted)".into(),
            value: "Active tab / view layout summary".into(),
        });
    }
    if has_events {
        out.push(TelemetryMetric {
            id: "events".into(),
            label: "Recent operations trail (redacted)".into(),
            value: "Commands & timestamps leading up to crash".into(),
        });
    }
    out
}

pub fn filter_crash_report(raw: &str, include_metrics: bool, excluded_metrics: &[String]) -> String {
    let excluded: HashSet<&str> = excluded_metrics.iter().map(|s| s.as_str()).collect();
    let strip = |id: &str| !include_metrics || excluded.contains(id);

    let mut out = String::with_capacity(raw.len());
    let mut skip_section: Option<&'static str> = None;

    for line in raw.lines() {
        let trimmed = line.trim();
        if trimmed.starts_with("--- ") || trimmed.starts_with("=== ") {
            skip_section = None;
            if trimmed.starts_with("--- Window state") && strip("context") {
                skip_section = Some("context");
                continue;
            }
            if (trimmed.starts_with("--- What happened last") || trimmed.starts_with("--- Commands still running"))
                && strip("events")
            {
                skip_section = Some("events");
                continue;
            }
        }
        if skip_section.is_some() {
            continue;
        }
        if (line.starts_with("App:") || line.starts_with("Build:")) && strip("appVersion") {
            continue;
        }
        if line.starts_with("OS:") && strip("os") {
            continue;
        }
        if line.starts_with("Arch:") && strip("arch") {
            continue;
        }
        if line.starts_with("CPU:") && strip("cpu") {
            continue;
        }
        if line.starts_with("Memory:") && strip("memory") {
            continue;
        }
        if line.starts_with("WebView:") && strip("webview") {
            continue;
        }
        out.push_str(line);
        out.push('\n');
    }
    crashlog::redact(&out)
}

#[tauri::command]
pub async fn crash_preview(
    state: State<'_, Shared>,
    name: String,
    include_metrics: Option<bool>,
    excluded_metrics: Option<Vec<String>>,
) -> CmdResult<BugReportPreview> {
    if !safe_name(&name) {
        return Err("Not a crash log".into());
    }
    let path = state.paths.crash.join(&name);
    let inc = include_metrics.unwrap_or(true);
    let exc = excluded_metrics.unwrap_or_default();
    tauri::async_runtime::spawn_blocking(move || {
        let raw = std::fs::read_to_string(&path).map_err(|e| e.to_string())?;
        let metrics = parse_crash_metrics(&raw);
        let preview_text = filter_crash_report(&raw, inc, &exc);
        Ok(BugReportPreview {
            name,
            metrics,
            preview_text,
        })
    })
    .await
    .map_err(|e| e.to_string())?
}

/// Sends one report to the developer: it is filled into the project's bug report form (a Google Form that needs no
/// sign-in and collects no e-mail address), so there is nothing for the person to do.
#[tauri::command]
pub async fn crash_send(
    state: State<'_, Shared>,
    name: String,
    include_metrics: Option<bool>,
    excluded_metrics: Option<Vec<String>>,
) -> CmdResult<String> {
    if !safe_name(&name) {
        return Err("Not a crash log".into());
    }
    let path = state.paths.crash.join(&name);
    let inc = include_metrics.unwrap_or(true);
    let exc = excluded_metrics.unwrap_or_default();
    tauri::async_runtime::spawn_blocking(move || send_filtered(&path, inc, &exc))
        .await
        .map_err(|e| e.to_string())?
}

/// Where the form takes its answers, and the one question in it (a paragraph box).
const FORM_URL: &str = "https://docs.google.com/forms/d/e/1FAIpQLSdoBKWIIjyzHu5WcpxBid2BwjiaEnd_gwVwOiTb3Oze0sJBIw/formResponse";
const FORM_FIELD: &str = "entry.1859183185";
/// Longest answer sent. A longer report keeps its start (problem, computer, state) and its end (the last events).
const FORM_MAX_CHARS: usize = 40_000;

/// Reports being sent right now, so a double press cannot send one twice.
static SENDING: std::sync::Mutex<Vec<std::path::PathBuf>> = std::sync::Mutex::new(Vec::new());

/// Takes the right to send one report, once: refused when it was sent before or is being sent now. Dropping the claim
/// lets go of "being sent"; "sent" is remembered on disk by `mark_sent` and never lets go.
struct Claim(std::path::PathBuf);

impl Claim {
    fn take(path: &std::path::Path) -> Result<Claim, String> {
        if path.with_extension("sent").exists() {
            return Err("This report was already sent. Each one is only sent once.".into());
        }
        let mut busy = SENDING.lock().unwrap_or_else(|e| e.into_inner());
        if busy.iter().any(|p| p == path) {
            return Err("This report is being sent already.".into());
        }
        busy.push(path.to_path_buf());
        Ok(Claim(path.to_path_buf()))
    }
}

impl Drop for Claim {
    fn drop(&mut self) {
        SENDING.lock().unwrap_or_else(|e| e.into_inner()).retain(|p| p != &self.0);
    }
}

pub(crate) fn post_google_form(url: &str, field: &str, text: &str, max_chars: usize, ua: &str) -> CmdResult<()> {
    let body = form_body_for(field, text, max_chars);
    let agent: ureq::Agent = ureq::Agent::config_builder()
        .timeout_connect(Some(std::time::Duration::from_secs(15)))
        .timeout_global(Some(std::time::Duration::from_secs(40)))
        .http_status_as_error(false)
        // A redirect is how Google says "sign in first": it must be seen, not followed.
        .max_redirects(0)
        .user_agent(ua)
        .build()
        .into();
    let resp = agent
        .post(url)
        .content_type("application/x-www-form-urlencoded")
        .send(body)
        .map_err(|e| format!("Could not reach Google Forms: {e}. Check the internet connection and try again."))?;
    let location = resp.headers().get("location").and_then(|v| v.to_str().ok()).map(str::to_string);
    outcome(resp.status().as_u16(), location.as_deref())
}

fn send_filtered(path: &std::path::Path, include_metrics: bool, excluded_metrics: &[String]) -> CmdResult<String> {
    let _claim = Claim::take(path)?;
    let raw = std::fs::read_to_string(path).map_err(|e| e.to_string())?;
    let filtered = filter_crash_report(&raw, include_metrics, excluded_metrics);
    post_google_form(FORM_URL, FORM_FIELD, &filtered, FORM_MAX_CHARS, "FAST-File-Explorer-crash")?;
    crashlog::mark_sent(path);
    Ok("Sent to the developer. Thank you.".into())
}

/// What the form's answer means. Success is a plain 200; a redirect to Google's sign-in, or a 401/403, means the form
/// asks for an account now.
fn outcome(code: u16, location: Option<&str>) -> Result<(), String> {
    match code {
        200 => Ok(()),
        301 | 302 | 303 | 307 | 308 if location.is_some_and(|l| l.contains("accounts.google.")) => Err("Google asked for a sign-in before it would take the report. Sign in to a Google account in your browser, then try again.".into()),
        401 | 403 => Err("Google asked for a sign-in before it would take the report. Sign in to a Google account in your browser, then try again.".into()),
        301 | 302 | 303 | 307 | 308 => Err(format!("Google Forms redirected the report instead of taking it ({code}). Try again later.")),
        400 | 404 => Err(format!("Google Forms did not accept the report ({code}); the form may have been changed or closed. Save the crash log as a text file and send that instead.")),
        429 => Err("Google Forms says there were too many reports just now. Try again in a few minutes.".into()),
        other => Err(format!("Google Forms answered {other}. Try again later.")),
    }
}

/// The answer as the form wants it: one field, the whole report, shortened in the middle if it is very long.
fn form_body_for(field: &str, text: &str, max_chars: usize) -> String {
    format!("{field}={}", enc(&shorten(text, max_chars)))
}

#[cfg(test)]
fn form_body(text: &str) -> String {
    form_body_for(FORM_FIELD, text, FORM_MAX_CHARS)
}

fn shorten(text: &str, max: usize) -> String {
    let chars: Vec<char> = text.chars().collect();
    if chars.len() <= max {
        return text.to_string();
    }
    let (head, tail) = (max * 3 / 10, max * 7 / 10);
    format!("{}\n[... shortened ...]\n{}", chars[..head].iter().collect::<String>(), chars[chars.len() - tail..].iter().collect::<String>())
}

fn enc(s: &str) -> String {
    let mut o = String::with_capacity(s.len() * 2);
    for b in s.bytes() {
        if b.is_ascii_alphanumeric() || b"-_.~".contains(&b) {
            o.push(b as char);
        } else {
            o.push_str(&format!("%{b:02X}"));
        }
    }
    o
}

#[cfg(test)]
mod form_tests {
    use super::*;

    #[test]
    fn a_report_is_sent_only_once() {
        let dir = std::env::temp_dir().join(format!("fast-claim-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let log = dir.join("crash-1.txt");
        std::fs::write(&log, "x").unwrap();
        let first = Claim::take(&log).unwrap();
        assert!(Claim::take(&log).err().unwrap().contains("being sent"));
        drop(first);
        let again = Claim::take(&log).unwrap();
        drop(again);
        crashlog::mark_sent(&log);
        assert!(Claim::take(&log).err().unwrap().contains("already sent"));
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn the_report_goes_into_the_one_field() {
        let b = form_body("Kind: Crash\nline two & more=");
        assert_eq!(b, "entry.1859183185=Kind%3A%20Crash%0Aline%20two%20%26%20more%3D");
    }

    #[test]
    fn a_long_report_keeps_its_start_and_its_end() {
        let text: String = (0..100_000).map(|i| char::from(b'a' + (i % 26) as u8)).collect();
        let s = shorten(&text, 1000);
        assert!(s.chars().count() < 1100);
        assert!(s.starts_with(&text[..300]));
        assert!(s.ends_with(&text[text.len() - 700..]));
        assert!(s.contains("[... shortened ...]"));
        assert_eq!(shorten("short", 1000), "short");
    }

    #[test]
    fn google_answers_are_read() {
        assert!(outcome(200, None).is_ok());
        assert!(outcome(302, Some("https://accounts.google.com/ServiceLogin?x=1")).unwrap_err().contains("sign-in"));
        assert!(outcome(401, None).unwrap_err().contains("sign-in"));
        assert!(outcome(302, Some("https://docs.google.com/forms/x")).unwrap_err().contains("redirected"));
        assert!(outcome(400, None).unwrap_err().contains("did not accept"));
        assert!(outcome(429, None).unwrap_err().contains("too many"));
        assert!(outcome(500, None).unwrap_err().contains("500"));
    }

    #[test]
    fn filter_crash_report_strips_excluded_telemetry_metrics() {
        let raw = "\
=== FAST File Explorer crash report ===
Kind: Panic

--- Problem ---
index out of bounds

--- Computer ---
App:        FAST File Explorer 40.0.0
OS:         Windows 11
CPU:        Ryzen 9 (16 logical cores)
Memory:     64.0 GB total, 40.0 GB free
WebView:    132.0

--- Window state (last known) ---
tab: C:\\Work

--- What happened last (oldest first, last 1 events) ---
12:00:00 -> open
=== end ===
";
        let filtered = filter_crash_report(raw, true, &["cpu".into(), "context".into()]);
        assert!(filtered.contains("index out of bounds"));
        assert!(filtered.contains("OS:         Windows 11"));
        assert!(!filtered.contains("Ryzen 9"));
        assert!(!filtered.contains("Window state"));
        assert!(filtered.contains("What happened last"));

        let stripped_all = filter_crash_report(raw, false, &[]);
        assert!(stripped_all.contains("index out of bounds"));
        assert!(!stripped_all.contains("Windows 11"));
        assert!(!stripped_all.contains("What happened last"));
    }
}

/// At start: if sending is on, send reports that were not sent yet (a few at most, quietly).
pub fn send_pending(st: &crate::state::AppState) {
    let (on, include_metrics, excluded_metrics) = {
        let adv = &st.settings.read().advanced;
        let on = adv.get("crash.github").and_then(|v| v.as_bool()).unwrap_or(false);
        let inc = adv.get("feedback.bugIncludeMetrics").and_then(|v| v.as_bool()).unwrap_or(true);
        let exc: Vec<String> = adv
            .get("feedback.bugExcludedMetrics")
            .and_then(|v| v.as_array())
            .map(|a| a.iter().filter_map(|v| v.as_str().map(str::to_string)).collect())
            .unwrap_or_default();
        (on, inc, exc)
    };
    if !on {
        return;
    }
    let todo: Vec<_> = crashlog::list(&st.paths.crash).into_iter().filter(|l| !l.sent).take(3).collect();
    if todo.is_empty() {
        return;
    }
    std::thread::spawn(move || {
        for l in todo {
            if send_filtered(&l.path, include_metrics, &excluded_metrics).is_err() {
                break;
            }
        }
    });
}

static PREVIOUS: std::sync::Mutex<Option<String>> = std::sync::Mutex::new(None);

pub fn remember_previous(path: Option<std::path::PathBuf>) {
    if let (Some(p), Ok(mut g)) = (path, PREVIOUS.lock()) {
        *g = p.file_name().map(|n| n.to_string_lossy().into_owned());
    }
}

/// The report about how the last run ended, once (so the page can tell the person).
#[tauri::command]
pub fn crash_previous() -> Option<String> {
    PREVIOUS.lock().ok().and_then(|mut g| g.take())
}

/// Where the reports are kept.
#[tauri::command]
pub fn crash_folder(state: State<'_, Shared>) -> String {
    state.paths.crash.to_string_lossy().into_owned()
}

/// Opens the folder of reports in the system's file manager.
#[tauri::command]
pub fn crash_open_folder(state: State<'_, Shared>) -> CmdResult<()> {
    let dir = state.paths.crash.clone();
    let _ = std::fs::create_dir_all(&dir);
    fast_core::platform::open_path(&dir).map_err(|e| e.to_string())
}

/// Combines webview visibility with native window/tray state so minimizing never leaves the freeze watchdog armed.
pub fn effective_heartbeat_visible(js_visible: bool, in_tray: bool, minimized: bool, window_visible: bool) -> bool {
    js_visible && !in_tray && !minimized && window_visible
}

/// The page reports in every second. Cheap on purpose: no logging, one lock-free store.
#[tauri::command]
pub fn crash_heartbeat(state: State<'_, Shared>, window: tauri::WebviewWindow, visible: bool) {
    let in_tray = state.in_tray.load(std::sync::atomic::Ordering::Relaxed);
    #[cfg(desktop)]
    let (minimized, win_visible) = (
        window.is_minimized().unwrap_or(false),
        window.is_visible().unwrap_or(true),
    );
    #[cfg(not(desktop))]
    let (minimized, win_visible) = {
        let _ = &window;
        (false, true)
    };
    let actual_visible = effective_heartbeat_visible(visible, in_tray, minimized, win_visible);
    let (close, secs) = {
        let s = state.settings.read();
        (
            s.advanced.get("crash.closeWhenFrozen").and_then(|v| v.as_bool()).unwrap_or(true),
            s.advanced.get("crash.freezeSeconds").and_then(|v| v.as_u64()).unwrap_or(15),
        )
    };
    crashlog::heartbeat(actual_visible, close, secs);
}

/// Copies one crash report directly to an explicit in-app chosen folder/file path (no OS dialog).
#[tauri::command]
pub async fn crash_log_save_to(state: State<'_, Shared>, name: String, dest_path: String) -> CmdResult<String> {
    if !safe_name(&name) {
        return Err("Not a crash log".into());
    }
    let trimmed = dest_path.trim().trim_matches('"');
    if trimmed.is_empty() {
        return Err("Choose a destination path".into());
    }
    let from = state.paths.crash.join(&name);
    let mut to = std::path::PathBuf::from(trimmed);
    if trimmed.ends_with(['/', '\\']) || to.is_dir() {
        to = to.join(&name);
    }
    tauri::async_runtime::spawn_blocking(move || {
        if let Some(parent) = to.parent() {
            if !parent.as_os_str().is_empty() {
                std::fs::create_dir_all(parent).map_err(|e| e.to_string())?;
            }
        }
        std::fs::copy(&from, &to).map_err(|e| e.to_string())?;
        Ok::<String, String>(to.to_string_lossy().into_owned())
    })
    .await
    .map_err(|e| e.to_string())?
}

/// Deletes a single crash report (and any `.sent` marker). Returns remaining crash logs.
#[tauri::command]
pub async fn crash_log_delete(state: State<'_, Shared>, name: String) -> CmdResult<Vec<LogInfo>> {
    if !safe_name(&name) {
        return Err("Not a crash log".into());
    }
    let st = state.inner().clone();
    let dir = st.paths.crash.clone();
    let res = tauri::async_runtime::spawn_blocking(move || {
        crashlog::delete_one(&dir, &name).map_err(|e| e.to_string())?;
        Ok::<Vec<LogInfo>, String>(
            crashlog::list(&dir)
                .into_iter()
                .map(|l| LogInfo { name: l.name, bytes: l.bytes, modified: l.modified, sent: l.sent })
                .collect(),
        )
    })
    .await
    .map_err(|e| e.to_string())??;
    st.mark_cache_write("crashlogs");
    Ok(res)
}

/// Saves a copy of one report where the person chooses (a Save dialog). Returns where, or nothing if cancelled.
#[tauri::command]
pub async fn crash_log_save(app: tauri::AppHandle, state: State<'_, Shared>, name: String) -> CmdResult<Option<String>> {
    if !safe_name(&name) {
        return Err("Not a crash log".into());
    }
    let from = state.paths.crash.join(&name);
    tauri::async_runtime::spawn_blocking(move || {
        #[cfg(not(any(target_os = "android", target_os = "ios")))]
        {
            use tauri_plugin_dialog::DialogExt;
            let Some(to) = app.dialog().file().set_file_name(&name).add_filter("Text file", &["txt"]).blocking_save_file() else {
                return Ok(None);
            };
            let to = to.into_path().map_err(|e| e.to_string())?;
            std::fs::copy(&from, &to).map_err(|e| e.to_string())?;
            Ok(Some(to.to_string_lossy().into_owned()))
        }
        #[cfg(any(target_os = "android", target_os = "ios"))]
        {
            use tauri::Manager;
            let base = app
                .path()
                .download_dir()
                .or_else(|_| app.path().document_dir())
                .map_err(|e| e.to_string())?;
            std::fs::create_dir_all(&base).map_err(|e| e.to_string())?;
            let to = base.join(&name);
            std::fs::copy(&from, &to).map_err(|e| e.to_string())?;
            Ok(Some(to.to_string_lossy().into_owned()))
        }
    })
    .await
    .map_err(|e| e.to_string())?
}

/// One way of writing a file the person is saving: the label for the Save dialog, the extension, the contents.
#[derive(serde::Deserialize)]
pub struct SaveVariant {
    pub label: String,
    pub ext: String,
    pub contents: String,
}

/// Asks where to save (a Save dialog offering each variant as a file type) and writes the one whose type was chosen.
/// Returns where it went, or nothing if the person cancelled.
#[tauri::command]
pub async fn save_text_file(app: tauri::AppHandle, name: String, variants: Vec<SaveVariant>) -> CmdResult<Option<String>> {
    if variants.is_empty() {
        return Err("Nothing to save".into());
    }
    tauri::async_runtime::spawn_blocking(move || {
        let safe: String = name.chars().map(|c| if c.is_alphanumeric() || " ._-()".contains(c) { c } else { '_' }).collect();
        #[cfg(not(any(target_os = "android", target_os = "ios")))]
        {
            use tauri_plugin_dialog::DialogExt;
            let mut dialog = app.dialog().file().set_file_name(format!("{safe}.{}", variants[0].ext));
            for v in &variants {
                dialog = dialog.add_filter(&v.label, &[v.ext.as_str()]);
            }
            let Some(to) = dialog.blocking_save_file() else { return Ok(None) };
            let mut to = to.into_path().map_err(|e| e.to_string())?;
            // The extension typed (or chosen) decides the format; with none, the first.
            let chosen = to.extension().and_then(|e| e.to_str()).map(|e| e.to_ascii_lowercase());
            let variant = variants.iter().find(|v| Some(v.ext.to_ascii_lowercase()) == chosen);
            let variant = match variant {
                Some(v) => v,
                None => {
                    let v = &variants[0];
                    let mut os = to.into_os_string();
                    os.push(format!(".{}", v.ext));
                    to = std::path::PathBuf::from(os);
                    v
                }
            };
            std::fs::write(&to, variant.contents.as_bytes()).map_err(|e| e.to_string())?;
            Ok(Some(to.to_string_lossy().into_owned()))
        }
        #[cfg(any(target_os = "android", target_os = "ios"))]
        {
            use tauri::Manager;
            let base = app
                .path()
                .download_dir()
                .or_else(|_| app.path().document_dir())
                .map_err(|e| e.to_string())?;
            std::fs::create_dir_all(&base).map_err(|e| e.to_string())?;
            let v = &variants[0];
            let to = base.join(format!("{safe}.{}", v.ext));
            std::fs::write(&to, v.contents.as_bytes()).map_err(|e| e.to_string())?;
            Ok(Some(to.to_string_lossy().into_owned()))
        }
    })
    .await
    .map_err(|e| e.to_string())?
}

#[cfg(test)]
mod tests {
    use super::effective_heartbeat_visible;

    #[test]
    fn minimized_tray_or_hidden_windows_never_keep_watchdog_visible() {
        assert!(effective_heartbeat_visible(true, false, false, true));
        assert!(!effective_heartbeat_visible(true, false, true, true));
        assert!(!effective_heartbeat_visible(true, true, false, true));
        assert!(!effective_heartbeat_visible(true, false, false, false));
        assert!(!effective_heartbeat_visible(false, false, false, true));
    }
}
