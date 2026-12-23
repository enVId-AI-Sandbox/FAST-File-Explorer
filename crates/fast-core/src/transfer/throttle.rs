//! Limits on how fast and how many transfers run: a speed limit (one per transfer and one for the whole
//! app) and a queue that lets only so many transfers work at once, highest priority first.

use parking_lot::Mutex;
use serde::Serialize;
use std::collections::VecDeque;
use std::sync::atomic::{AtomicBool, AtomicU64, AtomicU8, AtomicUsize, Ordering};
use std::sync::{Arc, OnceLock};
use std::time::{Duration, Instant};

pub const LOW: u8 = 0;
pub const NORMAL: u8 = 1;
pub const HIGH: u8 = 2;

pub fn priority_from(name: &str) -> u8 {
    match name {
        "low" => LOW,
        "high" => HIGH,
        _ => NORMAL,
    }
}

/// A speed limit in bytes per second shared by every thread that moves bytes under it. 0 = no limit.
#[derive(Default)]
pub struct Limiter {
    rate: AtomicU64,
    next: Mutex<Option<Instant>>,
}

impl Limiter {
    pub fn new(rate: u64) -> Limiter {
        Limiter { rate: AtomicU64::new(rate), next: Mutex::new(None) }
    }
    pub fn set_rate(&self, bytes_per_sec: u64) {
        self.rate.store(bytes_per_sec, Ordering::Relaxed);
    }
    pub fn rate(&self) -> u64 {
        self.rate.load(Ordering::Relaxed)
    }
    /// Claim `n` bytes and say how long to wait before moving them so the average stays at the limit.
    /// Waiting never builds up credit: a pause does not allow a burst afterwards.
    pub fn reserve(&self, n: u64) -> Duration {
        let rate = self.rate();
        if rate == 0 {
            return Duration::ZERO;
        }
        let now = Instant::now();
        let mut next = self.next.lock();
        let start = next.map_or(now, |t| t.max(now));
        *next = Some(start + Duration::from_secs_f64(n as f64 / rate as f64));
        start.saturating_duration_since(now)
    }
}

/// The limit for the whole app, set from the settings.
pub fn global_limiter() -> &'static Limiter {
    static G: OnceLock<Limiter> = OnceLock::new();
    G.get_or_init(Limiter::default)
}

/// Separate read-speed cap for background thumbnail / sniffing reads (bytes per second, 0 = unlimited).
pub fn background_read_limiter() -> &'static Limiter {
    static G: OnceLock<Limiter> = OnceLock::new();
    G.get_or_init(Limiter::default)
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum WindowDecision {
    Allow,
    Wait(Duration),
    Exhausted,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct WindowSnapshot {
    pub enabled: bool,
    pub cap_bytes: u64,
    pub window_secs: u64,
    pub pause_when_full: bool,
    pub used_bytes: u64,
    pub remaining_bytes: u64,
}

#[derive(Default)]
struct WindowState {
    buckets: VecDeque<(Instant, u64)>,
    used: u64,
}

/// Rolling-window data transfer and read budget over a configurable duration (e.g. N MB per M minutes).
pub struct WindowBudget {
    cap_bytes: AtomicU64,
    window_secs: AtomicU64,
    pause_when_full: AtomicBool,
    state: Mutex<WindowState>,
}

impl Default for WindowBudget {
    fn default() -> Self {
        Self {
            cap_bytes: AtomicU64::new(0),
            window_secs: AtomicU64::new(3600),
            pause_when_full: AtomicBool::new(true),
            state: Mutex::new(WindowState::default()),
        }
    }
}

impl WindowBudget {
    pub fn configure(&self, cap_bytes: u64, window_secs: u64, pause_when_full: bool) {
        self.cap_bytes.store(cap_bytes, Ordering::Relaxed);
        self.window_secs.store(window_secs.max(1), Ordering::Relaxed);
        self.pause_when_full.store(pause_when_full, Ordering::Relaxed);
    }

    pub fn is_enabled(&self) -> bool {
        self.cap_bytes.load(Ordering::Relaxed) > 0 && self.window_secs.load(Ordering::Relaxed) > 0
    }

    pub fn reset(&self) {
        let mut s = self.state.lock();
        s.buckets.clear();
        s.used = 0;
    }

    fn prune(s: &mut WindowState, now: Instant, window: Duration) {
        while let Some(&(t, bytes)) = s.buckets.front() {
            if now.saturating_duration_since(t) >= window {
                s.buckets.pop_front();
                s.used = s.used.saturating_sub(bytes);
            } else {
                break;
            }
        }
    }

    fn push_bucket(s: &mut WindowState, now: Instant, window_secs: u64, n: u64) {
        let bucket_secs = (window_secs / 60).max(1);
        let span = Duration::from_secs(bucket_secs);
        if let Some(last) = s.buckets.back_mut() {
            if now.saturating_duration_since(last.0) < span {
                last.1 = last.1.saturating_add(n);
                s.used = s.used.saturating_add(n);
                return;
            }
        }
        s.buckets.push_back((now, n));
        s.used = s.used.saturating_add(n);
    }

    pub fn snapshot(&self) -> WindowSnapshot {
        self.snapshot_at(Instant::now())
    }

    pub fn snapshot_at(&self, now: Instant) -> WindowSnapshot {
        let cap = self.cap_bytes.load(Ordering::Relaxed);
        let secs = self.window_secs.load(Ordering::Relaxed).max(1);
        let pause_when_full = self.pause_when_full.load(Ordering::Relaxed);
        let mut s = self.state.lock();
        Self::prune(&mut s, now, Duration::from_secs(secs));
        WindowSnapshot {
            enabled: cap > 0,
            cap_bytes: cap,
            window_secs: secs,
            pause_when_full,
            used_bytes: s.used,
            remaining_bytes: if cap > 0 { cap.saturating_sub(s.used) } else { u64::MAX },
        }
    }

    pub fn reserve(&self, n: u64) -> WindowDecision {
        self.reserve_at(n, Instant::now())
    }

    pub fn reserve_at(&self, n: u64, now: Instant) -> WindowDecision {
        let cap = self.cap_bytes.load(Ordering::Relaxed);
        if cap == 0 || n == 0 {
            return WindowDecision::Allow;
        }
        let secs = self.window_secs.load(Ordering::Relaxed).max(1);
        let window = Duration::from_secs(secs);
        let mut s = self.state.lock();
        Self::prune(&mut s, now, window);
        // Allow one chunk when the window is empty even if chunk size exceeds a tiny cap so jobs never deadlock.
        if s.used.saturating_add(n) <= cap || s.used == 0 {
            Self::push_bucket(&mut s, now, secs, n);
            return WindowDecision::Allow;
        }
        if self.pause_when_full.load(Ordering::Relaxed) {
            return WindowDecision::Exhausted;
        }
        let need_to_free = s.used.saturating_add(n).saturating_sub(cap);
        let mut freed = 0u64;
        let mut until = Duration::from_millis(50);
        for &(t, bytes) in &s.buckets {
            freed = freed.saturating_add(bytes);
            if freed >= need_to_free {
                until = (t + window).saturating_duration_since(now).max(Duration::from_millis(10));
                break;
            }
        }
        WindowDecision::Wait(until)
    }

    /// Charge background SSD reads against the active rolling budget without blocking.
    pub fn record_read(&self, n: u64) {
        self.record_read_at(n, Instant::now());
    }

    pub fn record_read_at(&self, n: u64, now: Instant) {
        let cap = self.cap_bytes.load(Ordering::Relaxed);
        if cap == 0 || n == 0 {
            return;
        }
        let secs = self.window_secs.load(Ordering::Relaxed).max(1);
        let mut s = self.state.lock();
        Self::prune(&mut s, now, Duration::from_secs(secs));
        Self::push_bucket(&mut s, now, secs, n);
    }
}

/// Global rolling-window transfer and SSD read budget configured by user settings.
pub fn global_window_budget() -> &'static WindowBudget {
    static G: OnceLock<WindowBudget> = OnceLock::new();
    G.get_or_init(WindowBudget::default)
}

/// Throttle non-transfer disk reads (thumbnails, content sniffing) when a background read limit is set.
pub fn pace_background_read(bytes: u64) {
    if bytes == 0 {
        return;
    }
    let wait = background_read_limiter().reserve(bytes);
    if !wait.is_zero() {
        std::thread::sleep(wait.min(Duration::from_secs(2)));
    }
    global_window_budget().record_read(bytes);
}

/// The queue every transfer passes through before it starts working.
pub fn gate() -> &'static Gate {
    static G: OnceLock<Gate> = OnceLock::new();
    G.get_or_init(Gate::default)
}

struct Waiter {
    id: u64,
    seq: u64,
    priority: Arc<AtomicU8>,
    start_now: Arc<AtomicBool>,
    /// The hard disks (spinning drives) this transfer reads from or writes to.
    disks: Vec<String>,
}

#[derive(Default)]
struct GateState {
    /// What is working now, and on which hard disks.
    running: Vec<(u64, Vec<String>)>,
    seq: u64,
    waiting: Vec<Waiter>,
}

fn share(a: &[String], b: &[String]) -> Option<String> {
    a.iter().find(|x| b.contains(x)).cloned()
}

/// Lets `max` transfers work at once (0 = all of them). The rest wait; the highest priority goes first,
/// and among equals the one that has waited longest.
///
/// Transfers on different drives always work at the same time. Two that use the same hard disk take turns
/// (unless that is switched off), because a spinning disk asked for two things at once spends its time
/// moving its head between them and both go slower than one after the other.
#[derive(Default)]
pub struct Gate {
    max: AtomicUsize,
    /// Set when transfers on the same hard disk should work together anyway.
    together: AtomicBool,
    state: Mutex<GateState>,
}

impl Gate {
    pub fn set_max(&self, max: usize) {
        self.max.store(max, Ordering::Relaxed);
    }
    /// Whether transfers that use the same hard disk take turns (the default).
    pub fn set_disk_turns(&self, on: bool) {
        self.together.store(!on, Ordering::Relaxed);
    }
    pub fn join(&self, id: u64, priority: Arc<AtomicU8>, start_now: Arc<AtomicBool>) {
        self.join_on(id, priority, start_now, Vec::new());
    }
    /// Join the line, saying which hard disks the transfer works on.
    pub fn join_on(&self, id: u64, priority: Arc<AtomicU8>, start_now: Arc<AtomicBool>, disks: Vec<String>) {
        let mut s = self.state.lock();
        s.seq += 1;
        let seq = s.seq;
        s.waiting.push(Waiter { id, seq, priority, start_now, disks });
    }
    /// A hard disk that `w` has to wait for: one a working transfer is using, or one that a transfer
    /// ahead of it in the line is going to use first.
    fn busy_disk(&self, s: &GateState, w: &Waiter) -> Option<String> {
        if self.together.load(Ordering::Relaxed) || w.disks.is_empty() {
            return None;
        }
        let key = |w: &Waiter| (std::cmp::Reverse(w.priority.load(Ordering::Relaxed)), w.seq);
        let mine = key(w);
        s.running
            .iter()
            .find_map(|(_, d)| share(d, &w.disks))
            .or_else(|| s.waiting.iter().filter(|o| o.id != w.id && key(o) < mine && !o.start_now.load(Ordering::Relaxed)).find_map(|o| share(&o.disks, &w.disks)))
    }
    /// True when it is `id`'s turn; it then counts as running until `leave`.
    pub fn try_enter(&self, id: u64) -> bool {
        let max = self.max.load(Ordering::Relaxed);
        let mut s = self.state.lock();
        let Some(pos) = s.waiting.iter().position(|w| w.id == id) else { return true };
        let forced = s.waiting[pos].start_now.load(Ordering::Relaxed);
        // The first in line among those that are not held back by a disk.
        let first = s
            .waiting
            .iter()
            .filter(|w| !w.start_now.load(Ordering::Relaxed) && self.busy_disk(&s, w).is_none())
            .min_by_key(|w| (std::cmp::Reverse(w.priority.load(Ordering::Relaxed)), w.seq))
            .map(|w| w.id);
        let free = self.busy_disk(&s, &s.waiting[pos]).is_none();
        if forced || (free && (max == 0 || (s.running.len() < max && first == Some(id)))) {
            let w = s.waiting.remove(pos);
            s.running.push((w.id, w.disks));
            true
        } else {
            false
        }
    }
    /// Give up waiting (cancelled before its turn).
    pub fn withdraw(&self, id: u64) {
        self.state.lock().waiting.retain(|w| w.id != id);
    }
    pub fn leave(&self, id: u64) {
        let mut s = self.state.lock();
        if let Some(i) = s.running.iter().position(|(r, _)| *r == id) {
            s.running.remove(i);
        }
    }
    /// How many are ahead of `id` in the queue.
    pub fn ahead_of(&self, id: u64) -> u32 {
        let s = self.state.lock();
        let Some(me) = s.waiting.iter().find(|w| w.id == id) else { return 0 };
        let key = |w: &Waiter| (std::cmp::Reverse(w.priority.load(Ordering::Relaxed)), w.seq);
        let mine = key(me);
        s.waiting.iter().filter(|w| w.id != id && key(w) < mine).count() as u32
    }
    /// The hard disk `id` is waiting for another transfer to finish with, if that is what it waits for.
    pub fn waiting_for_disk(&self, id: u64) -> Option<String> {
        let s = self.state.lock();
        let me = s.waiting.iter().find(|w| w.id == id)?;
        self.busy_disk(&s, me)
    }
}

#[cfg(test)]
#[path = "../../../../tests/rust/fast-core/unit/transfer/throttle.rs"]
mod tests;
