//! Crash logs: what was happening when the app stopped, in one plain text file that can be pasted anywhere.
//!
//! * A short trail of events (what the person did, which commands ran) is kept in memory and flushed
//!   to disk every couple of seconds, so it survives even a crash that no panic hook can see.
//! * A panic writes a report straight away (message, place, backtrace, trail, computer information).
//! * A marker file says "running". If it is still there at the next start, the last run ended without
//!   a clean exit (a native crash, a kill, a power cut) and a report is written from the saved trail.
//!
//! Names of people are kept out: the user name in paths becomes `<user>`; the computer name and e-mail
//! addresses are never written.

use parking_lot::Mutex;
use std::collections::VecDeque;
use std::path::{Path, PathBuf};
use std::sync::OnceLock;
use std::time::{SystemTime, UNIX_EPOCH};

const TRAIL: usize = 250;
const KEEP_LOGS: usize = 30;

struct State {
    dir: PathBuf,
    trail: VecDeque<String>,
    dirty: bool,
    context: String,
    started: u64,
    version: String,
    webview: String,
}

static STATE: OnceLock<Mutex<State>> = OnceLock::new();
/// The computer's description, worked out once in the background (asking the system for it can be slow).
static INFO: OnceLock<String> = OnceLock::new();
static DIR: OnceLock<PathBuf> = OnceLock::new();

fn now_ms() -> u128 {
    SystemTime::now().duration_since(UNIX_EPOCH).map_or(0, |d| d.as_millis())
}

/// `2026-11-15 19:52:03` (UTC) from seconds since 1970.
pub fn stamp(secs: u64) -> String {
    let days = (secs / 86400) as i64;
    let rem = secs % 86400;
    let z = days + 719468;
    let era = z.div_euclid(146097);
    let doe = z.rem_euclid(146097);
    let yoe = (doe - doe / 1460 + doe / 36524 - doe / 146096) / 365;
    let y = yoe + era * 400;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = doy - (153 * mp + 2) / 5 + 1;
    let m = if mp < 10 { mp + 3 } else { mp - 9 };
    let y = if m <= 2 { y + 1 } else { y };
    format!("{y:04}-{m:02}-{d:02} {:02}:{:02}:{:02}", rem / 3600, rem % 3600 / 60, rem % 60)
}

fn file_stamp(secs: u64) -> String {
    stamp(secs).replace([' ', ':'], "-")
}

/// Starts the crash log in `dir`. Returns the report written for an unclean last exit, if any.
pub fn init(dir: &Path, version: &str, webview: &str) -> Option<PathBuf> {
    let _ = std::fs::create_dir_all(dir);
    let _ = DIR.set(dir.to_path_buf());
    let marker = dir.join("running.marker");
    let events = dir.join("last-events.log");
    let mut found = None;
    if marker.exists() {
        let trail = std::fs::read_to_string(&events).unwrap_or_default();
        let since = std::fs::read_to_string(&marker).ok().and_then(|s| s.trim().parse::<u64>().ok()).unwrap_or(0);
        let ended = std::fs::metadata(&events)
            .and_then(|m| m.modified())
            .ok()
            .and_then(|t| t.duration_since(UNIX_EPOCH).ok())
            .map(|d| d.as_secs())
            .filter(|&e| e >= since);
        let ctx = std::fs::read_to_string(dir.join("last-context.txt")).unwrap_or_default();
        // A panic that took the app down already wrote its own report; do not write a second one.
        let lines: Vec<&str> = trail.lines().collect();
        let died_of_panic = lines.iter().rev().take(5).any(|l| l.contains(" PANIC on thread "));
        let text = build_with_end(
            "The last run ended without closing properly",
            "No panic was recorded. That usually means a crash inside the system or a graphics/driver library, the program being killed, or the computer losing power. The trail below is what happened right before.",
            None,
            since,
            ended,
            version,
            webview,
            &ctx,
            trail.lines().map(str::to_string).collect(),
        );
        found = if died_of_panic { list(dir).first().map(|l| l.path.clone()) } else { write_report(dir, &text) };
    }
    let started = now_ms() as u64 / 1000;
    {
        let (v, w) = (version.to_string(), webview.to_string());
        let d = dir.to_path_buf();
        // Worked out once per run and kept in a file, so the report about a crash can say what computer it was
        // without asking the system again.
        std::thread::Builder::new()
            .name("crashlog-info".into())
            .spawn(move || {
                let text = computer_info(&v, &w);
                let _ = std::fs::write(d.join("computer.txt"), &text);
                let _ = INFO.set(text);
            })
            .ok();
    }
    let _ = std::fs::write(&marker, started.to_string());
    let _ = std::fs::remove_file(&events);
    let st = State { dir: dir.to_path_buf(), trail: VecDeque::new(), dirty: false, context: String::new(), started, version: version.into(), webview: webview.into() };
    let _ = STATE.set(Mutex::new(st));
    note("app started");
    found
}

/// The app is closing normally: no crash report will be made for this run.
pub fn clean_exit() {
    if let Some(s) = STATE.get() {
        let dir = s.lock().dir.clone();
        let _ = std::fs::remove_file(dir.join("running.marker"));
        let _ = std::fs::remove_file(dir.join("last-events.log"));
        let _ = std::fs::remove_file(dir.join("last-context.txt"));
    }
}

/// One line in the trail.
pub fn note(event: &str) {
    let Some(s) = STATE.get() else { return };
    let mut s = s.lock();
    let line = format!("{} {}", stamp_ms(now_ms()), redact(event.trim()));
    if s.trail.len() >= TRAIL {
        s.trail.pop_front();
    }
    s.trail.push_back(line);
    s.dirty = true;
}

fn stamp_ms(ms: u128) -> String {
    format!("{}.{:03}", &stamp((ms / 1000) as u64)[11..], ms % 1000)
}

/// What the window looks like right now (tabs, view, selection...), set by the page every few seconds.
pub fn set_context(text: &str) {
    if let Some(s) = STATE.get() {
        let mut s = s.lock();
        s.context = redact(text);
        let (dir, ctx) = (s.dir.clone(), s.context.clone());
        drop(s);
        let _ = std::fs::write(dir.join("last-context.txt"), ctx);
    }
}

/// Writes the trail to disk if it changed. Called from a timer.
pub fn flush() {
    let Some(s) = STATE.get() else { return };
    let (dir, text) = {
        let mut s = s.lock();
        if !s.dirty {
            return;
        }
        s.dirty = false;
        (s.dir.clone(), s.trail.iter().cloned().collect::<Vec<_>>().join("\n"))
    };
    let _ = std::fs::write(dir.join("last-events.log"), text);
}

/// Keeps a background thread flushing the trail cleanly with longer sleeps while hidden.
pub fn start_flusher() {
    std::thread::Builder::new()
        .name("crashlog-flush".into())
        .spawn(|| loop {
            let secs = if VISIBLE.load(Ordering::Relaxed) { 2 } else { 5 };
            std::thread::sleep(std::time::Duration::from_secs(secs));
            flush();
        })
        .ok();
}

/// Writes a report for a problem the app caught itself (a panic, an error in the page).
pub fn report(kind: &str, message: &str, location: Option<&str>) -> Option<PathBuf> {
    let s = STATE.get()?;
    let (dir, trail, ctx, started, version, webview) = {
        let s = s.lock();
        (s.dir.clone(), s.trail.iter().cloned().collect::<Vec<_>>(), s.context.clone(), s.started, s.version.clone(), s.webview.clone())
    };
    let text = build(kind, message, location, started, &version, &webview, &ctx, trail);
    write_report(&dir, &text)
}

/// Non-blocking variant for crash/exception handlers: never waits on `STATE` if the crashing thread holds it.
#[cfg(windows)]
fn report_unlocked(kind: &str, message: &str, location: Option<&str>) -> Option<PathBuf> {
    if let Some(s) = STATE.get().and_then(|m| m.try_lock()) {
        let (dir, trail, ctx, started, version, webview) = (s.dir.clone(), s.trail.iter().cloned().collect::<Vec<_>>(), s.context.clone(), s.started, s.version.clone(), s.webview.clone());
        drop(s);
        let text = build(kind, message, location, started, &version, &webview, &ctx, trail);
        return write_report(&dir, &text);
    }
    let dir = DIR.get()?;
    let text = build(kind, message, location, now_ms() as u64, "unknown", "unknown", "", Vec::new());
    write_report(dir, &text)
}

/// Makes panics write a report (and still print as usual).
pub fn install_panic_hook() {
    let previous = std::panic::take_hook();
    std::panic::set_hook(Box::new(move |info| {
        let msg = if let Some(s) = info.payload().downcast_ref::<&str>() {
            (*s).to_string()
        } else if let Some(s) = info.payload().downcast_ref::<String>() {
            s.clone()
        } else {
            "(no message)".to_string()
        };
        let thread = std::thread::current().name().unwrap_or("unnamed").to_string();
        let loc = info.location().map(|l| format!("{}:{}:{}", l.file(), l.line(), l.column()));
        note(&format!("PANIC on thread {thread}: {msg}"));
        // Write the report at once. Turning the backtrace into names can take seconds, so it gets a short
        // time to finish and is added if it does.
        let first = report("Panic", &format!("{msg}\nthread: {thread}\n\n(backtrace follows if it was ready in time)"), loc.as_deref());
        let bt = std::backtrace::Backtrace::force_capture();
        let (tx, rx) = std::sync::mpsc::channel();
        std::thread::spawn(move || {
            let _ = tx.send(format!("{bt}"));
        });
        if let (Ok(text), Some(path)) = (rx.recv_timeout(std::time::Duration::from_millis(1500)), first) {
            if let Ok(mut f) = std::fs::OpenOptions::new().append(true).open(path) {
                use std::io::Write;
                let _ = writeln!(f, "\n--- Backtrace ---\n{}", redact(&text));
            }
        }
        previous(info);
    }));
}

fn write_report(dir: &Path, text: &str) -> Option<PathBuf> {
    let name = format!("crash-{}-{}.txt", file_stamp(now_ms() as u64 / 1000), now_ms() % 1000);
    let path = dir.join(name);
    std::fs::write(&path, text).ok()?;
    prune(dir);
    Some(path)
}

fn prune(dir: &Path) {
    let mut logs = list(dir);
    while logs.len() > KEEP_LOGS {
        if let Some(old) = logs.pop() {
            let _ = std::fs::remove_file(&old.path);
            let _ = std::fs::remove_file(old.path.with_extension("sent"));
        }
    }
}

#[derive(Debug, Clone)]
pub struct Log {
    pub path: PathBuf,
    pub name: String,
    pub bytes: u64,
    pub modified: u64,
    pub sent: bool,
}

/// Saved reports, newest first.
pub fn list(dir: &Path) -> Vec<Log> {
    let mut out: Vec<Log> = std::fs::read_dir(dir)
        .into_iter()
        .flatten()
        .flatten()
        .filter_map(|e| {
            let name = e.file_name().to_string_lossy().into_owned();
            if !(name.starts_with("crash-") && name.ends_with(".txt")) {
                return None;
            }
            let m = e.metadata().ok()?;
            let modified = m.modified().ok()?.duration_since(UNIX_EPOCH).ok()?.as_secs();
            Some(Log { sent: e.path().with_extension("sent").exists(), path: e.path(), name, bytes: m.len(), modified })
        })
        .collect();
    out.sort_by(|a, b| b.name.cmp(&a.name));
    out
}

/// Removes every saved report. Returns how many.
pub fn clear(dir: &Path) -> usize {
    let logs = list(dir);
    for l in &logs {
        let _ = std::fs::remove_file(&l.path);
        let _ = std::fs::remove_file(l.path.with_extension("sent"));
    }
    logs.len()
}

/// Removes a single saved report (and its `.sent` marker if present).
pub fn delete_one(dir: &Path, name: &str) -> Result<bool, std::io::Error> {
    if !(name.starts_with("crash-") && name.ends_with(".txt") && !name.contains(['/', '\\'])) {
        return Err(std::io::Error::new(std::io::ErrorKind::InvalidInput, "Not a crash log"));
    }
    let path = dir.join(name);
    if !path.is_file() {
        return Ok(false);
    }
    std::fs::remove_file(&path)?;
    let _ = std::fs::remove_file(path.with_extension("sent"));
    Ok(true)
}

pub fn mark_sent(path: &Path) {
    let _ = std::fs::write(path.with_extension("sent"), "");
}

/// The user's name, home folder and e-mail addresses removed from text.
pub fn redact(text: &str) -> String {
    let mut out = text.to_string();
    let home = std::env::var("USERPROFILE").or_else(|_| std::env::var("HOME")).unwrap_or_default();
    if home.len() > 3 {
        out = out.replace(&home, "~");
        out = out.replace(&home.replace('\\', "/"), "~");
    }
    let user = std::env::var("USERNAME").or_else(|_| std::env::var("USER")).unwrap_or_default();
    if user.len() > 2 && !matches!(user.to_lowercase().as_str(), "root" | "user" | "admin" | "users" | "home") {
        out = out.replace(&user, "<user>");
    }
    // anything shaped like a@b.c
    let mut res = String::with_capacity(out.len());
    for (i, word) in out.split(' ').enumerate() {
        if i > 0 {
            res.push(' ');
        }
        let at = word.find('@');
        if at.is_some_and(|a| a > 0 && word[a..].contains('.')) {
            res.push_str("<email>");
        } else {
            res.push_str(word);
        }
    }
    res
}

/// What is known without asking the system anything slow.
fn quick_info(version: &str, webview: &str) -> String {
    format!("App:        FAST File Explorer {version}\nOS:         {}\nArch:       {}\nWebView:    {webview}\n(more detail was not ready yet)\n", std::env::consts::OS, std::env::consts::ARCH)
}

/// The computer, as far as helps find a problem. No name of the computer or the person.
#[cfg(not(any(target_os = "android", target_os = "ios")))]
pub fn computer_info(version: &str, webview: &str) -> String {
    use sysinfo::System;
    let mut sys = System::new();
    sys.refresh_memory();
    sys.refresh_cpu_all();
    let cpu = sys.cpus().first().map(|c| c.brand().trim().to_string()).unwrap_or_default();
    let gb = |b: u64| format!("{:.1} GB", b as f64 / 1_073_741_824.0);
    let mut s = String::new();
    s.push_str(&format!("App:        FAST File Explorer {version}\n"));
    s.push_str(&format!("OS:         {} {} (kernel {})\n", System::name().unwrap_or_default(), System::os_version().unwrap_or_default(), System::kernel_version().unwrap_or_default()));
    s.push_str(&format!("Arch:       {}\n", std::env::consts::ARCH));
    s.push_str(&format!("CPU:        {} ({} logical cores)\n", cpu, sys.cpus().len()));
    s.push_str(&format!("Memory:     {} total, {} free, {} swap in use\n", gb(sys.total_memory()), gb(sys.available_memory()), gb(sys.used_swap())));
    s.push_str(&format!("WebView:    {webview}\n"));
    s.push_str(&format!("Build:      {}\n", if cfg!(debug_assertions) { "debug" } else { "release" }));
    s
}

/// Phones: the system library used on computers is not part of the mobile builds.
#[cfg(any(target_os = "android", target_os = "ios"))]
pub fn computer_info(version: &str, webview: &str) -> String {
    let cores = std::thread::available_parallelism().map_or(0, |n| n.get());
    format!(
        "App:        FAST File Explorer {version}\nOS:         {}\nArch:       {}\nCPU:        {cores} logical cores\nWebView:    {webview}\nBuild:      {}\n",
        std::env::consts::OS,
        std::env::consts::ARCH,
        if cfg!(debug_assertions) { "debug" } else { "release" }
    )
}

#[allow(clippy::too_many_arguments)]
fn build(kind: &str, message: &str, location: Option<&str>, started: u64, version: &str, webview: &str, ctx: &str, trail: Vec<String>) -> String {
    build_with_end(kind, message, location, started, None, version, webview, ctx, trail)
}

#[allow(clippy::too_many_arguments)]
fn build_with_end(kind: &str, message: &str, location: Option<&str>, started: u64, ended: Option<u64>, version: &str, webview: &str, ctx: &str, trail: Vec<String>) -> String {
    let now = now_ms() as u64 / 1000;
    let mut s = String::new();
    s.push_str("=== FAST File Explorer crash report ===\n");
    s.push_str(&format!("Time (UTC): {}\n", stamp(now)));
    if started > 0 {
        let up = ended.unwrap_or(now).saturating_sub(started);
        s.push_str(&format!("Run started (UTC): {}  (up {} s)\n", stamp(started), up));
        if let Some(end) = ended {
            s.push_str(&format!("Last activity (UTC): {}\n", stamp(end)));
        }
    }
    s.push_str(&format!("Kind: {kind}\n"));
    if let Some(l) = location {
        s.push_str(&format!("Where: {}\n", redact(l)));
    }
    s.push_str("\n--- Problem ---\n");
    s.push_str(&redact(message));
    s.push_str("\n\n--- Computer ---\n");
    let saved = || DIR.get().and_then(|d| std::fs::read_to_string(d.join("computer.txt")).ok());
    s.push_str(&INFO.get().cloned().or_else(saved).unwrap_or_else(|| quick_info(version, webview)));
    if !ctx.trim().is_empty() {
        s.push_str("\n--- Window state (last known) ---\n");
        s.push_str(&redact(ctx.trim()));
        s.push('\n');
    }
    let pending = pending_commands(&trail);
    if !pending.is_empty() {
        s.push_str("\n--- Commands still running ---\n");
        for p in pending {
            s.push_str(&format!("{p}\n"));
        }
    }
    s.push_str(&format!("\n--- What happened last (oldest first, last {} events) ---\n", trail.len()));
    for l in &trail {
        s.push_str(l);
        s.push('\n');
    }
    s.push_str("\n=== end ===\n");
    s
}

/// Lines like `12:00:01.100 -> copy_items` with no matching `<- copy_items`.
fn pending_commands(trail: &[String]) -> Vec<String> {
    let mut open: Vec<(String, String)> = Vec::new();
    for l in trail {
        let body = l.split_once(' ').map_or("", |(_, b)| b);
        if let Some(name) = body.strip_prefix("-> ") {
            open.push((name.trim().to_string(), l.clone()));
        } else if let Some(rest) = body.strip_prefix("<- ").or_else(|| body.strip_prefix("!! ")) {
            let name = rest.split(' ').next().unwrap_or("");
            if let Some(i) = open.iter().position(|(n, _)| n == name) {
                open.remove(i);
            }
        }
    }
    open.into_iter().map(|(_, l)| l).collect()
}

// ---------------------------------------------------------------------------
// Frozen window: the page reports in every second; when it stops, the report is saved and the app closes.
// ---------------------------------------------------------------------------

use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};

static LAST_BEAT: AtomicU64 = AtomicU64::new(0);
static SEEN_BEAT: AtomicBool = AtomicBool::new(false);
static VISIBLE: AtomicBool = AtomicBool::new(true);
static CLOSE_ON_FREEZE: AtomicBool = AtomicBool::new(true);
static FREEZE_MS: AtomicU64 = AtomicU64::new(15_000);

/// The page is alive. `visible` is false while the window is minimized or hidden (the browser slows
/// its timers then, so silence means nothing).
pub fn heartbeat(visible: bool, close_on_freeze: bool, freeze_secs: u64) {
    LAST_BEAT.store(now_ms() as u64, Ordering::Relaxed);
    SEEN_BEAT.store(true, Ordering::Relaxed);
    VISIBLE.store(visible, Ordering::Relaxed);
    CLOSE_ON_FREEZE.store(close_on_freeze, Ordering::Relaxed);
    FREEZE_MS.store(freeze_secs.clamp(5, 600) * 1000, Ordering::Relaxed);
}

/// Update window visibility immediately (e.g. when hiding to or restoring from tray).
pub fn set_visible(visible: bool) {
    if visible {
        LAST_BEAT.store(now_ms() as u64, Ordering::Relaxed);
    }
    VISIBLE.store(visible, Ordering::Relaxed);
}

/// Has the page been silent for too long? (`seen`: it has reported at least once, so start-up is not a freeze.)
pub fn is_frozen(now: u64, last: u64, visible: bool, seen: bool, limit_ms: u64) -> bool {
    seen && visible && now.saturating_sub(last) > limit_ms
}

/// Watches the heartbeat. A computer that slept for a while does not count as a freeze.
pub fn start_watchdog() {
    std::thread::Builder::new()
        .name("crashlog-watchdog".into())
        .spawn(|| {
            let mut tick = now_ms() as u64;
            let mut reported = false;
            loop {
                let secs = if VISIBLE.load(Ordering::Relaxed) { 1000 } else { 5000 };
                std::thread::sleep(std::time::Duration::from_millis(secs));
                let now = now_ms() as u64;
                let slept = now.saturating_sub(tick) > secs + 5000;
                tick = now;
                if slept {
                    LAST_BEAT.store(now, Ordering::Relaxed);
                    continue;
                }
                let last = LAST_BEAT.load(Ordering::Relaxed);
                let frozen = is_frozen(now, last, VISIBLE.load(Ordering::Relaxed), SEEN_BEAT.load(Ordering::Relaxed), FREEZE_MS.load(Ordering::Relaxed));
                if !frozen {
                    reported = false;
                    continue;
                }
                if reported {
                    continue;
                }
                reported = true;
                let secs = now.saturating_sub(last) / 1000;
                note(&format!("!! window not responding for {secs} s"));
                report("Window stopped responding", &format!("The page has not reported in for {secs} seconds while the window was visible. Either the page is stuck in a loop, or the program's main thread is blocked (look at the last events below for what it was waiting on)."), None);
                if CLOSE_ON_FREEZE.load(Ordering::Relaxed) {
                    clean_exit();
                    std::process::exit(2);
                }
            }
        })
        .ok();
}

#[cfg(windows)]
mod win {
    #[repr(C)]
    pub struct Record {
        pub code: u32,
        pub flags: u32,
        pub chained: *mut Record,
        pub address: *mut core::ffi::c_void,
        pub count: u32,
        pub info: [usize; 15],
    }
    #[repr(C)]
    pub struct Pointers {
        pub record: *const Record,
        pub context: *mut core::ffi::c_void,
    }
    type Handler = Option<unsafe extern "system" fn(*const Pointers) -> i32>;
    extern "system" {
        pub fn SetUnhandledExceptionFilter(f: Handler) -> *mut core::ffi::c_void;
        pub fn AddVectoredExceptionHandler(first: u32, f: Handler) -> *mut core::ffi::c_void;
        pub fn GetCurrentProcess() -> isize;
        pub fn TerminateProcess(process: isize, code: u32) -> i32;
        pub fn GetModuleHandleExW(flags: u32, addr: *const core::ffi::c_void, out: *mut isize) -> i32;
        pub fn GetModuleFileNameW(module: isize, buf: *mut u16, n: u32) -> u32;
        pub fn GetCurrentThreadId() -> u32;
    }

    /// `name.dll+0x1234` for the code at `addr`: which library the failure was in.
    pub unsafe fn where_is(addr: *const core::ffi::c_void) -> String {
        let mut h: isize = 0;
        // FROM_ADDRESS | UNCHANGED_REFCOUNT
        if GetModuleHandleExW(0x4 | 0x2, addr, &mut h) == 0 || h == 0 {
            return format!("0x{:X} (no module)", addr as usize);
        }
        let mut buf = [0u16; 260];
        let n = GetModuleFileNameW(h, buf.as_mut_ptr(), 260) as usize;
        let path = String::from_utf16_lossy(&buf[..n.min(260)]);
        let name = path.rsplit('\\').next().unwrap_or("?");
        format!("{name}+0x{:X}", (addr as usize).saturating_sub(h as usize))
    }

    pub unsafe fn describe(p: *const Pointers) -> (u32, String) {
        if p.is_null() || (*p).record.is_null() {
            return (0xC000_0409, "unknown exception".into());
        }
        let r = &*(*p).record;
        let mut what = format!("exception 0x{:08X} in {} (thread {})", r.code, where_is(r.address), GetCurrentThreadId());
        if r.code == 0xC000_0005 && r.count >= 2 {
            let op = match r.info[0] {
                0 => "reading",
                1 => "writing",
                _ => "running code at",
            };
            what.push_str(&format!(", access violation {op} 0x{:X}", r.info[1]));
        }
        (r.code, what)
    }
}

/// Windows: writes down failures that would otherwise leave nothing behind. A vectored handler sees an
/// exception before anything can swallow it, so even a crash that skips the final handler (or a replaced one)
/// leaves a line in the trail naming the library and offset. Only fatal-looking kinds are written, a few times at most.
#[cfg(windows)]
pub fn install_native_handler() {
    use win::*;
    static SEEN: AtomicU64 = AtomicU64::new(0);
    unsafe extern "system" fn vectored(p: *const Pointers) -> i32 {
        if p.is_null() || (*p).record.is_null() {
            return 0;
        }
        let code = (*p).record.read().code;
        // access violation, stack overflow, heap corruption, illegal/privileged instruction, in-page error,
        // stack buffer overrun (fast fail), array bounds
        let fatal_looking = matches!(code, 0xC000_0005 | 0xC000_00FD | 0xC000_0374 | 0xC000_001D | 0xC000_0096 | 0xC000_0006 | 0xC000_0409 | 0xC000_008C);
        if fatal_looking && SEEN.fetch_add(1, Ordering::Relaxed) < 12 {
            let (_, what) = describe(p);
            note_unlocked(&format!("EXCEPTION (may be handled): {what}"));
        }
        0
    }
    unsafe extern "system" fn last_chance(p: *const Pointers) -> i32 {
        let (code, what) = describe(p);
        note_unlocked(&format!("NATIVE CRASH: {what}"));
        report_unlocked("Native crash", &format!("{what}\nThe program failed inside the system or a library (not in Rust code that can be caught). The last events below show what it was doing."), None);
        if let Some(d) = DIR.get() {
            let _ = std::fs::remove_file(d.join("running.marker"));
        }
        TerminateProcess(GetCurrentProcess(), code);
        1
    }
    unsafe {
        AddVectoredExceptionHandler(1, Some(vectored));
        SetUnhandledExceptionFilter(Some(last_chance));
    }
}

/// `note`, for a thread that may be crashing: never waits for the lock, and writes the trail to disk at once.
#[allow(dead_code)]
fn note_unlocked(event: &str) {
    let Some(m) = STATE.get() else { return };
    let Some(mut s) = m.try_lock() else { return };
    let line = format!("{} {}", stamp_ms(now_ms()), redact(event.trim()));
    if s.trail.len() >= TRAIL {
        s.trail.pop_front();
    }
    s.trail.push_back(line);
    let text = s.trail.iter().cloned().collect::<Vec<_>>().join("\n");
    let dir = s.dir.clone();
    drop(s);
    let _ = std::fs::write(dir.join("last-events.log"), text);
}

#[cfg(not(windows))]
pub fn install_native_handler() {}

#[cfg(test)]
mod tests {
    #[test]
    fn a_silent_page_is_frozen_only_when_visible_and_after_the_first_beat() {
        use super::is_frozen;
        assert!(is_frozen(30_000, 10_000, true, true, 15_000));
        assert!(!is_frozen(30_000, 20_000, true, true, 15_000));
        assert!(!is_frozen(30_000, 10_000, false, true, 15_000));
        assert!(!is_frozen(30_000, 0, true, false, 15_000));
    }

    use super::*;

    #[test]
    fn stamps_are_utc_dates() {
        assert_eq!(stamp(0), "1970-01-01 00:00:00");
        assert_eq!(stamp(1_700_000_000), "2023-11-14 22:13:20");
    }

    #[test]
    fn commands_without_an_end_are_the_ones_that_were_running() {
        let t: Vec<String> = ["00:00:01.000 -> a", "00:00:01.100 -> b", "00:00:01.200 <- a 100ms", "00:00:01.300 !! c boom"].iter().map(|s| s.to_string()).collect();
        let p = pending_commands(&t);
        assert_eq!(p.len(), 1);
        assert!(p[0].ends_with("-> b"));
    }

    #[test]
    fn e_mail_addresses_do_not_get_into_a_log() {
        assert_eq!(redact("sent to me@example.com now"), "sent to <email> now");
    }

    #[test]
    fn an_unclean_exit_leaves_a_report_and_a_clean_one_does_not() {
        let dir = std::env::temp_dir().join(format!("fast-crash-test-{}", now_ms()));
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(dir.join("running.marker"), "1700000000").unwrap();
        std::fs::write(dir.join("last-events.log"), "00:00:01.000 -> copy_items\n").unwrap();
        let r = init(&dir, "0.0.0", "test").expect("a report");
        let text = std::fs::read_to_string(r).unwrap();
        assert!(text.contains("ended without closing properly"));
        assert!(text.contains("Last activity (UTC):"));
        assert!(text.contains("copy_items"));
        assert!(text.contains("Commands still running"));
        assert_eq!(list(&dir).len(), 1);
        assert_eq!(clear(&dir), 1);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn delete_one_removes_only_chosen_log_and_rejects_traversal() {
        let dir = std::env::temp_dir().join(format!("fast-crash-del-{}", now_ms()));
        std::fs::create_dir_all(&dir).unwrap();
        let a = dir.join("crash-2026-01-01-00-00-01.txt");
        let b = dir.join("crash-2026-01-01-00-00-02.txt");
        std::fs::write(&a, "first").unwrap();
        std::fs::write(a.with_extension("sent"), "").unwrap();
        std::fs::write(&b, "second").unwrap();

        assert!(delete_one(&dir, "../evil.txt").is_err());
        assert!(delete_one(&dir, "other.txt").is_err());
        assert!(delete_one(&dir, "crash-2026-01-01-00-00-01.txt").unwrap());
        assert!(!a.exists());
        assert!(!a.with_extension("sent").exists());
        assert!(b.exists());
        assert_eq!(list(&dir).len(), 1);
        assert!(!delete_one(&dir, "crash-2026-01-01-00-00-99.txt").unwrap());
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn clock_skew_redaction_utf8_boundaries_and_log_cap_never_panic() {
        // Reversed timestamps (`ended_at < started`) must saturate cleanly rather than wrapping around.
        let report = crate::test_strict::strict_no_panic("crashlog.clock_skew", || {
            build_with_end(
                "Crash",
                "bad clock test from admin@example.com with 日本語",
                Some("src/main.rs:1:1"),
                1_700_000_500,
                Some(1_700_000_100),
                "44.10.0",
                "120",
                "tab=/é/テスト email=user@domain.org",
                vec!["00:00:01.000 -> open_dir".into()],
            )
        });
        assert!(report.contains("<email>"));
        assert!(!report.contains("admin@example.com"));
        assert!(!report.contains("user@domain.org"));
        assert!(report.contains("up 0 s"));

        // Prune enforces KEEP_LOGS ceiling so reports never grow unbounded.
        let dir = std::env::temp_dir().join(format!("fast-crash-prune-{}", now_ms()));
        std::fs::create_dir_all(&dir).unwrap();
        for i in 0..(KEEP_LOGS + 5) {
            std::fs::write(dir.join(format!("crash-2026-01-01-00-00-{i:02}.txt")), "entry").unwrap();
        }
        prune(&dir);
        assert_eq!(list(&dir).len(), KEEP_LOGS);
        assert!(delete_one(&dir, "crash-..\\evil.txt").is_err());
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn set_visible_false_suppresses_frozen_detection_while_hidden_in_tray() {
        heartbeat(true, false, 5);
        assert!(is_frozen(100_000, 1_000, VISIBLE.load(Ordering::Relaxed), true, 5_000));
        set_visible(false);
        assert!(!is_frozen(100_000, 1_000, VISIBLE.load(Ordering::Relaxed), true, 5_000));
        set_visible(true);
        assert!(VISIBLE.load(Ordering::Relaxed));
        assert!(!is_frozen(LAST_BEAT.load(Ordering::Relaxed) + 100, LAST_BEAT.load(Ordering::Relaxed), true, true, 5_000));
    }
}
