//! Speed, time left and the speed graph for jobs that are not copies (deleting, compressing,
//! unpacking), measured the same way a transfer's are, so the Transfers window shows them alike
//! and what they take teaches the time estimates for the next one.

use crate::drives::{self, Drive, Media};
use crate::history::{Prediction, Query, Route};
use crate::transfer::eta::EtaTracker;
use serde::{Deserialize, Serialize};
use std::collections::VecDeque;
use std::path::Path;

#[derive(Serialize, Deserialize, Clone, Debug, Default, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct JobStats {
    pub items_per_sec: f64,
    pub bytes_per_sec: f64,
    pub eta_secs: Option<f64>,
    /// How far to trust `eta_secs`, 0 (rough guess) to 1 (settled).
    pub eta_confidence: f64,
    /// 0..=1, only ever increasing.
    pub fraction: f64,
    pub avg_items_per_sec: f64,
    pub avg_bytes_per_sec: f64,
    pub peak_items_per_sec: f64,
    pub peak_bytes_per_sec: f64,
    /// What similar earlier jobs took, in seconds.
    pub typical_secs: Option<f64>,
    pub samples: u32,
}

impl JobStats {
    /// The numbers for a job that has just ended.
    pub fn finish(mut self, completed: bool) -> JobStats {
        if completed {
            self.fraction = 1.0;
            self.eta_secs = Some(0.0);
            self.eta_confidence = 1.0;
        }
        self
    }
}

/// Speed is judged over this many recent seconds.
const WINDOW: f64 = 3.0;

pub struct Meter {
    window: VecDeque<(f64, u64, u64)>,
    tracker: EtaTracker,
    last_t: f64,
    fraction: f64,
    peak_items: f64,
    peak_bytes: f64,
    prediction: Option<Prediction>,
}

impl Meter {
    pub fn new(prediction: Option<Prediction>) -> Meter {
        Meter {
            window: VecDeque::new(),
            tracker: EtaTracker::with_head_start(if prediction.is_some() { 0.5 } else { 0.0 }),
            last_t: 0.0,
            fraction: 0.0,
            peak_items: 0.0,
            peak_bytes: 0.0,
            prediction,
        }
    }

    /// Give the job a prediction once it is known (after the items have been counted).
    pub fn set_prediction(&mut self, p: Option<Prediction>) {
        self.prediction = p;
    }

    /// Feed the job's counters `secs` after it began and get the numbers to show.
    pub fn update(&mut self, secs: f64, items_done: u64, items_total: u64, bytes_done: u64, bytes_total: u64) -> JobStats {
        self.window.push_back((secs, items_done, bytes_done));
        while self.window.len() > 2 && self.window.front().is_some_and(|f| secs - f.0 > WINDOW) {
            self.window.pop_front();
        }
        let (items_ps, bytes_ps) = match (self.window.front(), self.window.back()) {
            (Some(a), Some(b)) if b.0 - a.0 > 0.05 => ((b.1.saturating_sub(a.1)) as f64 / (b.0 - a.0), (b.2.saturating_sub(a.2)) as f64 / (b.0 - a.0)),
            _ => (0.0, 0.0),
        };
        self.peak_items = self.peak_items.max(items_ps);
        self.peak_bytes = self.peak_bytes.max(bytes_ps);

        // By bytes when the job knows how many there are, otherwise by items.
        let by_bytes = bytes_total > 0;
        let share = if by_bytes { bytes_done as f64 / bytes_total as f64 } else if items_total > 0 { items_done as f64 / items_total as f64 } else { 0.0 };
        self.fraction = self.fraction.max(share.clamp(0.0, 1.0));

        let measured = if by_bytes && bytes_ps > 0.0 {
            Some(bytes_total.saturating_sub(bytes_done) as f64 / bytes_ps)
        } else if !by_bytes && items_ps > 0.0 && items_total > 0 {
            Some(items_total.saturating_sub(items_done) as f64 / items_ps)
        } else {
            None
        };
        let predicted = self.prediction.map(|p| p.typical_secs * (1.0 - self.fraction));
        // Early on the earlier jobs speak; as measurements accumulate they take over.
        let weight = (secs / 5.0).clamp(0.0, 1.0);
        let raw = match (measured, predicted) {
            (Some(m), Some(p)) => Some(m * weight + p * (1.0 - weight)),
            (Some(m), None) if secs >= 0.5 => Some(m),
            (None, Some(p)) => Some(p),
            _ => None,
        };
        let dt = (secs - self.last_t).max(0.0);
        self.last_t = secs;
        let (eta, confidence) = self.tracker.update(raw, dt, self.fraction, secs);
        let avg = |n: u64| if secs > 0.0 { n as f64 / secs } else { 0.0 };
        JobStats {
            items_per_sec: items_ps,
            bytes_per_sec: bytes_ps,
            eta_secs: eta,
            eta_confidence: confidence,
            fraction: self.fraction,
            avg_items_per_sec: avg(items_done),
            avg_bytes_per_sec: avg(bytes_done),
            peak_items_per_sec: self.peak_items,
            peak_bytes_per_sec: self.peak_bytes,
            typical_secs: self.prediction.map(|p| p.typical_secs),
            samples: self.prediction.map(|p| p.samples).unwrap_or(0),
        }
    }
}

/// How a job to or from a server travels, by the kind of server at each end.
pub fn server_method(places: &[&str]) -> String {
    let mut kinds: Vec<&str> = Vec::new();
    for p in places {
        let scheme = p.split("://").next().filter(|_| p.contains("://")).unwrap_or("").to_ascii_lowercase();
        let k = match scheme.as_str() {
            "sftp" => "SFTP (over SSH)",
            "ssh" => "SSH",
            "ftp" => "FTP",
            "dav" | "davs" => "WebDAV",
            "mtp" => "MTP (phone or camera on a cable)",
            _ => continue,
        };
        if !kinds.contains(&k) {
            kinds.push(k);
        }
    }
    if kinds.is_empty() { "Server connection".into() } else { kinds.join(" → ") }
}

/// What reads or writes an archive, by its name.
pub fn archive_method(archive: &str, writing: bool) -> String {
    let n = archive.to_ascii_lowercase();
    let n = n.split('!').next().unwrap_or("");
    let built_in = |what: &str| format!("Built-in {what} {}", if writing { "writer" } else { "reader" });
    if n.ends_with(".zip") {
        built_in("zip")
    } else if [".tar", ".tgz", ".tbz2", ".tbz", ".txz", ".gz", ".bz2", ".xz", ".zst"].iter().any(|e| n.ends_with(e)) {
        built_in("tar and gzip / bzip2 / xz")
    } else if n.ends_with(".7z") {
        built_in("7z")
    } else {
        "7-Zip or bsdtar, whichever is installed".into()
    }
}

/// Where a job of this `kind` ("delete", "compress", "extract") runs, for the history. The kind takes
/// the place of a destination, so deleting is judged against earlier deletes and not against copies.
pub fn route_for(kind: &str, path: &Path, drives: &[Drive]) -> Route {
    let vol = drives::volume_for(path, drives);
    let name = vol.map(|d| d.name.clone()).unwrap_or_default();
    Route { src: vol.map(|d| d.mount.clone()).unwrap_or_default(), dst: format!("<{kind}>"), src_media: drives::media_for(path, drives), dst_media: Media::Unknown, src_name: name.clone(), dst_name: kind.to_string() }
}

/// The question to ask the history about a job that is about to run.
pub fn query_for(route: Route, files: u64, bytes: u64) -> Query {
    // `is_move` is true for every job of these kinds, which keeps copies further away.
    Query { route, files, bytes, is_move: true }
}

#[cfg(test)]
#[path = "../../../tests/rust/fast-core/unit/meter.rs"]
mod tests;
