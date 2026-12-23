//! Transfer time estimation.
//!
//! Windows Explorer estimates remaining time from MB/s alone. That is right
//! for a few big files and badly wrong for thousands of small ones, where
//! almost all the time goes to per-file work (create, metadata, close).
//!
//! This model treats each file as costing a fixed overhead plus time
//! proportional to its size:
//!
//! ```text
//! time(file)  = a + b * size
//! remaining   = (files_left * a + bytes_left * b) / workers
//! ```
//!
//! `a` (seconds per file) and `b` (seconds per byte) are fitted online with an
//! exponentially weighted least-squares regression over completed files, so
//! the estimate follows changing conditions. Whichever term dominates the
//! remaining work decides whether the UI shows MB/s, files/s, or both.

use serde::{Deserialize, Serialize};

const MB: f64 = 1024.0 * 1024.0;

/// Learned parameters, persisted per source/destination pair so the next
/// transfer between the same devices has a good estimate from the first frame.
#[derive(Serialize, Deserialize, Clone, Copy, Debug, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct EtaParams {
    /// Seconds of fixed overhead per file.
    pub per_file_secs: f64,
    /// Seconds per megabyte.
    pub per_mb_secs: f64,
}

#[derive(Serialize, Deserialize, Clone, Copy, Debug, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub enum DisplayMode {
    /// Throughput dominates: show MB/s.
    Bytes,
    /// Per-file overhead dominates: show files/s.
    Files,
    /// Neither dominates: show both.
    Mixed,
}

#[derive(Clone, Copy, Debug)]
pub struct Estimate {
    pub seconds: f64,
    /// Fraction of the remaining time attributed to per-file overhead (0..=1).
    pub overhead_share: f64,
    pub display: DisplayMode,
}

#[derive(Debug, Clone)]
pub struct EtaModel {
    // Weighted sums for regressing t on s (s in MB): w, s, t, s², s·t.
    sw: f64,
    ss: f64,
    st: f64,
    sss: f64,
    sst: f64,
    samples: u64,
    /// Per-sample decay. 0.995 gives the last ~200 files most of the weight.
    decay: f64,
    /// Seconds per MB measured from in-flight chunks of large files.
    stream_b: Option<f64>,
    prior: Option<EtaParams>,
    smoothed: Option<f64>,
}

impl EtaModel {
    pub fn new(prior: Option<EtaParams>) -> Self {
        EtaModel {
            sw: 0.0, ss: 0.0, st: 0.0, sss: 0.0, sst: 0.0,
            samples: 0, decay: 0.995, stream_b: None, prior, smoothed: None,
        }
    }

    /// Set what is believed about the devices before any file has finished
    /// (for example from similar past transfers).
    pub fn set_prior(&mut self, prior: Option<EtaParams>) {
        self.prior = prior;
    }

    /// Record a completed file: its size and how long one worker spent on it.
    pub fn observe_file(&mut self, bytes: u64, secs: f64) {
        if !secs.is_finite() || secs < 0.0 {
            return;
        }
        let s = bytes as f64 / MB;
        let d = self.decay;
        self.sw = self.sw * d + 1.0;
        self.ss = self.ss * d + s;
        self.st = self.st * d + secs;
        self.sss = self.sss * d + s * s;
        self.sst = self.sst * d + s * secs;
        self.samples += 1;
    }

    /// Record progress inside a large file that has not finished yet.
    pub fn observe_chunk(&mut self, bytes: u64, secs: f64) {
        if bytes == 0 || !secs.is_finite() || secs <= 0.0 {
            return;
        }
        let b = secs / (bytes as f64 / MB);
        self.stream_b = Some(match self.stream_b {
            Some(prev) => prev * 0.8 + b * 0.2,
            None => b,
        });
    }

    /// Current best parameters, or `None` before any evidence exists.
    pub fn params(&self) -> Option<EtaParams> {
        let (mut a, mut b);
        if self.samples == 0 {
            match (self.stream_b, self.prior) {
                (Some(sb), p) => {
                    a = p.map(|p| p.per_file_secs).unwrap_or(0.0);
                    b = sb;
                }
                (None, Some(p)) => return Some(p),
                (None, None) => return None,
            }
        } else {
            let mean_s = self.ss / self.sw;
            let mean_t = self.st / self.sw;
            // Weighted variance of sizes; near zero means every file is about
            // the same size and the two parameters cannot be separated.
            let var = self.sss / self.sw - mean_s * mean_s;
            let separable = self.samples >= 8 && var > 1e-9 && var > (0.05 * mean_s).powi(2);
            if separable {
                let denom = self.sw * self.sss - self.ss * self.ss;
                b = (self.sw * self.sst - self.ss * self.st) / denom;
                a = (self.st - b * self.ss) / self.sw;
                if b < 0.0 {
                    b = 0.0;
                    a = mean_t;
                }
                if a < 0.0 {
                    a = 0.0;
                    b = if self.sss > 0.0 { self.sst / self.sss } else { 0.0 };
                }
            } else {
                // Split the mean using outside knowledge of throughput.
                let known_b = self.stream_b.or(self.prior.map(|p| p.per_mb_secs));
                match known_b {
                    Some(kb) => {
                        b = kb;
                        a = (mean_t - kb * mean_s).max(0.0);
                        if a == 0.0 && mean_s > 0.0 {
                            b = mean_t / mean_s;
                        }
                    }
                    // No throughput evidence: small files are mostly
                    // overhead, large files mostly throughput.
                    None if mean_s < 0.25 => {
                        a = mean_t;
                        b = 0.0;
                    }
                    None => {
                        a = 0.0;
                        b = mean_t / mean_s;
                    }
                }
            }
            // Live chunk timing reflects current throughput better than
            // history when a large file is mid-flight.
            if let (true, Some(sb)) = (separable, self.stream_b) {
                b = 0.5 * b + 0.5 * sb;
            }
        }
        Some(EtaParams { per_file_secs: a, per_mb_secs: b })
    }

    /// Estimate remaining wall-clock time.
    pub fn estimate(&mut self, files_left: u64, bytes_left: u64, workers: usize) -> Option<Estimate> {
        let p = self.params()?;
        let overhead = files_left as f64 * p.per_file_secs;
        let stream = bytes_left as f64 / MB * p.per_mb_secs;
        let total = overhead + stream;
        let effective = (workers.max(1) as f64).min(files_left.max(1) as f64);
        let raw = total / effective;
        // Light smoothing so the displayed number does not jitter, while still
        // counting down. The first value is taken as is.
        let secs = match self.smoothed {
            Some(prev) if raw > 0.0 => prev * 0.7 + raw * 0.3,
            _ => raw,
        };
        self.smoothed = Some(secs);
        let share = if total > 0.0 { overhead / total } else { 0.0 };
        let display = if share >= 0.65 {
            DisplayMode::Files
        } else if share <= 0.35 {
            DisplayMode::Bytes
        } else {
            DisplayMode::Mixed
        };
        Some(Estimate { seconds: secs, overhead_share: share, display })
    }
}

#[cfg(test)]
#[path = "../../../../tests/rust/fast-core/unit/transfer/eta/tests.rs"]
mod tests;


/// How fast the job is really getting done, measured, not modelled.
///
/// The cost model above needs files to finish one by one under its own eyes, and starts from what past
/// jobs cost; a tool such as Robocopy reports only totals, and a past job on another day may have been
/// ten times slower. This measures the one number that matters: how much of the job (as a share of the
/// whole, weighted between files and bytes) is finished each second.
///
/// Which stretch of the past is worth looking at depends on how far ahead the guess has to reach. With
/// minutes to go, a few seconds of speed say little and a minute of it says more; with seconds to go the
/// last few seconds are what matters. So the rate is taken over a window about half as long as the time
/// left, grown from a few seconds as long as the older stretch was going at about the same pace as the
/// newer one. When the pace really changed, the older stretch disagrees, the window stops short of it,
/// and the estimate lands on the new pace within seconds instead of averaging it with the old one.
#[derive(Debug, Default)]
pub struct LiveRate {
    /// (seconds since copying began, finished share of the job), newest last.
    samples: std::collections::VecDeque<(f64, f64)>,
    /// Share of the job finished per second, as currently believed.
    rate: Option<f64>,
    /// Seconds left as last worked out: it says how far ahead the next guess has to reach.
    hint: f64,
}

const WINDOWS: [f64; 7] = [4.0, 8.0, 16.0, 32.0, 64.0, 128.0, 256.0];
/// Samples further back than this are not needed.
const HISTORY_SECS: f64 = 520.0;

impl LiveRate {
    /// The finished share at `t` seconds after the start, read linearly between samples (the job began at 0).
    fn share_at(&self, t: f64) -> Option<f64> {
        self.samples.back()?;
        let mut prev = (0.0, 0.0);
        for &(ts, sh) in self.samples.iter() {
            if ts >= t {
                let span = ts - prev.0;
                return Some(if span <= 0.0 { sh } else { prev.1 + (sh - prev.1) * ((t - prev.0) / span).clamp(0.0, 1.0) });
            }
            prev = (ts, sh);
        }
        Some(prev.1)
    }

    /// Rate over the stretch from `from` to `to` (seconds since the start), when there is data for all of it.
    fn rate_between(&self, from: f64, to: f64) -> Option<f64> {
        if to - from < 0.5 || from < -1e-9 {
            return None;
        }
        let (a, b) = (self.share_at(from)?, self.share_at(to)?);
        Some(((b - a) / (to - from)).max(0.0))
    }

    /// Add a reading and return the current rate (share of the job per second), once there is one.
    pub fn update(&mut self, t: f64, share: f64) -> Option<f64> {
        if !t.is_finite() || !share.is_finite() {
            return self.rate;
        }
        if self.samples.back().is_some_and(|l| t - l.0 < 0.2) {
            self.samples.pop_back();
        }
        self.samples.push_back((t, share));
        while self.samples.len() > 2 && t - self.samples[1].0 >= HISTORY_SECS {
            self.samples.pop_front();
        }
        if t < 0.8 {
            return self.rate;
        }
        // How far back to look: about half the time left, from a few seconds to minutes.
        let reach = if self.hint > 0.0 { (self.hint * 0.5).clamp(4.0, 256.0) } else { 256.0 };
        let mut best = self.rate_between((t - WINDOWS[0]).max(0.0), t).or(self.rate_between(0.0, t));
        let mut previous = WINDOWS[0];
        for &w in WINDOWS.iter().skip(1) {
            // Wider only while the stretch before the window can be looked at too, and the window is within reach.
            if w > reach || w > t {
                break;
            }
            let (Some(inner), Some(older), Some(wide)) = (self.rate_between(t - previous, t), self.rate_between(t - 2.0 * previous, t - previous), self.rate_between(t - w, t)) else { break };
            // The newer stretch against the one just before it: a different pace means the older one is another regime.
            let ratio = if inner.min(older) <= 1e-12 { if inner.max(older) <= 1e-12 { 1.0 } else { f64::MAX } } else { inner.max(older) / inner.min(older) };
            if ratio - 1.0 > 0.15 + 0.9 / previous.sqrt() {
                break;
            }
            best = Some(wide);
            previous = w;
        }
        self.rate = best;
        self.rate
    }

    /// Seconds left at the current rate, when the rate is known and above zero.
    pub fn remaining(&mut self, share: f64) -> Option<f64> {
        let rate = self.rate.filter(|r| *r > 1e-9)?;
        let left = ((1.0 - share).max(0.0)) / rate;
        self.hint = left;
        Some(left)
    }
}

/// Joins what the cost model expects with what is measured. Measurement takes over as it gets
/// reliable: after a few seconds, or when a few percent of the job is done, whichever comes first.
pub fn blend_estimates(model: Option<f64>, live: Option<f64>, copying: f64, share: f64) -> Option<f64> {
    let Some(live) = live else { return model };
    let Some(model) = model else { return Some(live) };
    let trust = (copying / 6.0).max(share / 0.02).clamp(0.0, 1.0);
    Some(live * trust + model * (1.0 - trust))
}

/// Smooths the time-left readout and says how far to trust it (0..=1).
///
/// Confidence needs both enough data (some seconds of copying, or a good
/// share of the job already done, whichever comes first) and a steady
/// prediction: the projected finish time must stop moving around.
#[derive(Debug, Default)]
pub struct EtaTracker {
    /// (seconds since copying began, projected finish time), newest last.
    finishes: std::collections::VecDeque<(f64, f64)>,
    shown: Option<f64>,
    trusted: bool,
    /// How much a speed test or earlier transfers already vouch for the first
    /// estimate (0..=1), so it can be trusted sooner.
    head_start: f64,
}

/// Stability is judged over this many seconds of recent estimates.
const STABILITY_WINDOW: f64 = 5.0;

const TRACKER_SAMPLES: usize = 64;

impl EtaTracker {
    pub fn with_head_start(head_start: f64) -> Self {
        EtaTracker { head_start: head_start.clamp(0.0, 0.9), ..Default::default() }
    }

    /// `raw` is the model's estimate; `dt` the seconds since the last call;
    /// `done` the finished share of the job (0..=1); `copying` seconds spent copying.
    /// Returns the smoothed estimate and the confidence.
    pub fn update(&mut self, raw: Option<f64>, dt: f64, done: f64, copying: f64) -> (Option<f64>, f64) {
        let Some(raw) = raw.filter(|r| r.is_finite() && *r >= 0.0) else {
            self.finishes.clear();
            self.shown = None;
            self.trusted = false;
            return (None, 0.0);
        };
        self.finishes.push_back((copying, copying + raw));
        while self.finishes.len() > TRACKER_SAMPLES || self.finishes.front().is_some_and(|f| copying - f.0 > STABILITY_WINDOW) {
            self.finishes.pop_front();
        }
        let data = (copying / 2.5).max(done / 0.04).max(self.head_start).min(1.0);
        // Needs a few estimates over at least most of a second, however often they arrive.
        let span = self.finishes.front().map(|f| copying - f.0).unwrap_or(0.0);
        let stability = if self.finishes.len() < 3 || span < 0.8 {
            0.0
        } else {
            let (lo, hi) = self.finishes.iter().fold((f64::MAX, f64::MIN), |(l, h), &(_, f)| (l.min(f), h.max(f)));
            // Small files over a network come in bursts: a swing of a third of the time left within a few
            // seconds is still a steady estimate.
            (1.0 - (hi - lo) / raw.max(2.0) / 0.35).clamp(0.0, 1.0)
        };
        let mut confidence = data * stability;
        // However bumpy the speed, a quarter of the job done is a real basis: the estimate is at least
        // "getting more accurate" by a fifth of the way through, and trusted a little later.
        confidence = confidence.max((done * 2.5).min(0.7));
        if self.trusted {
            if confidence > 0.5 {
                confidence = confidence.max(0.85);
            } else {
                self.trusted = false;
            }
        } else if confidence >= 0.85 {
            self.trusted = true;
        }
        // The shown time counts down by the clock, and is pulled toward the new estimate at a pace that depends on
        // the scale: with minutes left a few seconds of difference barely move it, with seconds left it follows closely,
        // and an estimate that is far off lands quickly whatever the scale.
        let shown = match self.shown {
            Some(prev) => {
                let counted = (prev - dt).max(0.0);
                let off = ((raw - counted).abs() / raw.max(counted).max(1.0)).min(1.0);
                let tau = (0.1 * raw).clamp(1.0, 30.0) / (1.0 + 10.0 * off);
                let alpha = 1.0 - (-dt.max(0.0) / tau).exp();
                counted + (raw - counted) * alpha
            }
            None => raw,
        };
        self.shown = Some(shown);
        (Some(shown), confidence)
    }
}

#[cfg(test)]
#[path = "../../../../tests/rust/fast-core/unit/transfer/eta/tracker_tests.rs"]
mod tracker_tests;

#[cfg(test)]
#[path = "../../../../tests/rust/fast-core/unit/transfer/eta/live_tests.rs"]
mod live_tests;

#[cfg(test)]
#[path = "../../../../tests/rust/fast-core/unit/transfer/eta/scale_tests.rs"]
mod scale_tests;
