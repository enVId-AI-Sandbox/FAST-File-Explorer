//! Predicts which folders the user will open next, so their listings can be
//! loaded before the click.
//!
//! Two signals, both decayed over time so old habits fade:
//! * transitions: "after being in A, the user usually opens B"
//! * frecency: how often and how recently a folder was visited at all

use serde::{Deserialize, Serialize};
use std::collections::{HashMap, HashSet, VecDeque};

/// Scores halve after this many seconds without a visit.
const HALF_LIFE_SECS: f64 = 14.0 * 24.0 * 3600.0;
const MAX_TRANSITIONS_PER_DIR: usize = 32;
const MAX_DIRS: usize = 4096;
const MAX_FILES: usize = 4096;
const MAX_FILES_PER_DIR: usize = 32;
const MAX_FILE_TRANSITIONS: usize = 16;
const MAX_EXTS: usize = 256;
/// How many navigations are remembered for the Frequently used list.
const MAX_LOG: usize = 3000;
/// A folder left open for hours counts as this long at most, so one forgotten window does not outweigh a day's work.
const DWELL_CAP_SECS: f32 = 900.0;

#[derive(Serialize, Deserialize, Clone, Copy, Debug)]
struct Score {
    value: f64,
    /// Unix seconds of the last update.
    at: i64,
}

impl Score {
    fn current(&self, now: i64) -> f64 {
        let age = (now - self.at).max(0) as f64;
        self.value * 0.5f64.powf(age / HALF_LIFE_SECS)
    }
    fn bump(&mut self, now: i64) {
        self.value = self.current(now) + 1.0;
        self.at = now;
    }
}

#[derive(Serialize, Deserialize, Clone, Debug)]
struct FileScore {
    value: f64,
    at: i64,
    #[serde(default)]
    hits: u64,
    #[serde(default)]
    dir: String,
}

impl FileScore {
    fn current(&self, now: i64) -> f64 {
        let age = (now - self.at).max(0) as f64;
        self.value * 0.5f64.powf(age / HALF_LIFE_SECS)
    }
    fn bump(&mut self, now: i64, dir: Option<&str>) {
        self.value = self.current(now) + 1.0;
        self.at = now;
        self.hits = self.hits.saturating_add(1);
        if let Some(d) = dir {
            self.dir = d.to_string();
        }
    }
}

#[derive(Serialize, Clone, Debug, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct PredictedFile {
    pub path: String,
    pub name: String,
    pub confidence: f64,
    pub reason: String,
}

#[derive(Serialize, Clone, Debug, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct PredictedFolder {
    pub path: String,
    pub name: String,
    pub confidence: f64,
    pub reason: String,
}

#[derive(Serialize, Clone, Debug, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct ProfileItem {
    pub path: String,
    pub name: String,
    pub parent: String,
    pub score: f64,
    pub hits: u64,
    pub share_pct: f64,
}

#[derive(Serialize, Clone, Debug, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct ProfileTransition {
    pub from: String,
    pub to: String,
    pub probability: f64,
    pub score: f64,
}

#[derive(Serialize, Clone, Debug, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct ProfileExtension {
    pub ext: String,
    pub score: f64,
    pub share_pct: f64,
}

#[derive(Serialize, Clone, Debug, Default, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct AccessProfileSummary {
    pub total_folder_visits: u64,
    pub total_file_opens: u64,
    pub tracked_folders: usize,
    pub tracked_files: usize,
    pub tracked_transitions: usize,
    pub top_folders: Vec<ProfileItem>,
    pub top_files: Vec<ProfileItem>,
    pub top_transitions: Vec<ProfileTransition>,
    pub top_extensions: Vec<ProfileExtension>,
}

/// One navigation into a folder.
#[derive(Serialize, Deserialize, Clone, Debug)]
struct Visit {
    /// The folder.
    p: String,
    /// Unix seconds.
    at: i64,
    /// Seconds it stayed open (until the next navigation), up to a limit.
    #[serde(default)]
    d: f32,
}

/// A folder put in the Frequently used list by hand: it counts as this many visits, and fades as other navigations
/// pass without it being opened.
#[derive(Serialize, Deserialize, Clone, Debug)]
struct Seed {
    count: f64,
    /// The number of navigations made so far when it was added.
    nav: u64,
}

/// How the Frequently used list is worked out.
#[derive(Deserialize, Clone, Copy, Debug)]
#[serde(rename_all = "camelCase", default)]
pub struct FrequentPolicy {
    /// Only this many of the latest navigations count; 0 is all that are remembered.
    pub window: usize,
    /// 0 to 100: how much of the score is time spent open, the rest being how many times it was opened.
    pub time_weight: f64,
    /// A folder must have been opened at least this many times to be listed.
    pub min_visits: f64,
    /// 0 to 100: how much more the newest navigations in the window count than the oldest.
    pub recency_bias: f64,
}

impl Default for FrequentPolicy {
    fn default() -> Self {
        FrequentPolicy { window: 300, time_weight: 25.0, min_visits: 2.0, recency_bias: 30.0 }
    }
}

#[derive(Serialize, Deserialize, Default, Debug)]
pub struct Predictor {
    transitions: HashMap<String, HashMap<String, Score>>,
    visits: HashMap<String, Score>,
    #[serde(default)]
    log: VecDeque<Visit>,
    #[serde(default)]
    seeds: HashMap<String, Seed>,
    /// Navigations made in all.
    #[serde(default)]
    navs: u64,
    /// Folders taken out of the list by hand; opening one again brings it back.
    #[serde(default)]
    removed: HashSet<String>,
    /// Learned file frecency across opens.
    #[serde(default)]
    file_visits: HashMap<String, FileScore>,
    /// Most frequently opened files within each parent folder.
    #[serde(default)]
    dir_files: HashMap<String, HashMap<String, Score>>,
    /// Sequential workflow chains between files opened one after another.
    #[serde(default)]
    file_transitions: HashMap<String, HashMap<String, Score>>,
    /// User's affinity toward file extensions (e.g. "rs", "png", "pdf").
    #[serde(default)]
    ext_affinity: HashMap<String, Score>,
    /// 6-hour time-of-day affinity buckets per folder (`0..4`).
    #[serde(default)]
    hour_buckets: HashMap<String, [f32; 4]>,
    #[serde(default)]
    file_opens: u64,
    #[serde(default)]
    last_file: Option<String>,
}

impl Predictor {
    pub fn load(file: &std::path::Path) -> Predictor {
        std::fs::read_to_string(file)
            .ok()
            .and_then(|s| serde_json::from_str(&s).ok())
            .unwrap_or_default()
    }

    pub fn save_bytes(&self) -> crate::Result<Vec<u8>> {
        serde_json::to_vec(self).map_err(|e| crate::CoreError::Invalid(e.to_string()))
    }

    pub fn write_save_bytes(file: &std::path::Path, bytes: &[u8]) -> crate::Result<()> {
        if let Some(dir) = file.parent() {
            std::fs::create_dir_all(dir).map_err(|e| crate::CoreError::io(dir, e))?;
        }
        let tmp = file.with_extension("tmp");
        std::fs::write(&tmp, bytes).map_err(|e| crate::CoreError::io(&tmp, e))?;
        std::fs::rename(&tmp, file).map_err(|e| crate::CoreError::io(file, e))
    }

    pub fn save(&self, file: &std::path::Path) -> crate::Result<()> {
        crate::settings::write_json(file, self)
    }

    /// Record that the user navigated from `from` (if any) to `to`.
    pub fn record(&mut self, from: Option<&str>, to: &str, now: i64) {
        // The folder just left was open until now.
        if let (Some(from), Some(last)) = (from, self.log.back_mut()) {
            if last.p == from {
                last.d = ((now - last.at).max(0) as f32).min(DWELL_CAP_SECS);
            }
        }
        self.log.push_back(Visit { p: to.to_string(), at: now, d: 0.0 });
        while self.log.len() > MAX_LOG {
            self.log.pop_front();
        }
        self.navs += 1;
        self.removed.remove(to);
        self.visits.entry(to.to_string()).or_insert(Score { value: 0.0, at: now }).bump(now);
        let slot = hour_slot(now);
        let buckets = self.hour_buckets.entry(to.to_string()).or_insert([0.0; 4]);
        for v in buckets.iter_mut() {
            *v *= 0.995;
        }
        buckets[slot] += 1.0;

        if let Some(from) = from.filter(|f| *f != to) {
            let row = self.transitions.entry(from.to_string()).or_default();
            row.entry(to.to_string()).or_insert(Score { value: 0.0, at: now }).bump(now);
            if row.len() > MAX_TRANSITIONS_PER_DIR {
                prune(row, MAX_TRANSITIONS_PER_DIR / 2, now);
            }
        }
        if self.visits.len() > MAX_DIRS {
            prune(&mut self.visits, MAX_DIRS / 2, now);
            let keep = &self.visits;
            self.transitions.retain(|k, _| keep.contains_key(k));
            self.hour_buckets.retain(|k, _| keep.contains_key(k));
        }
    }

    /// Record that a file was opened by the user so future file suggestions & folder priorities adapt.
    pub fn record_file_open(&mut self, file_path: &str, parent_dir: Option<&str>, now: i64) {
        self.file_opens = self.file_opens.saturating_add(1);
        let parent = parent_dir.map(str::to_string).or_else(|| parent_of(file_path).map(str::to_string));
        self.file_visits
            .entry(file_path.to_string())
            .or_insert_with(|| FileScore {
                value: 0.0,
                at: now,
                hits: 0,
                dir: parent.clone().unwrap_or_default(),
            })
            .bump(now, parent.as_deref());

        if let Some(dir) = parent.as_deref() {
            let row = self.dir_files.entry(dir.to_string()).or_default();
            row.entry(file_path.to_string()).or_insert(Score { value: 0.0, at: now }).bump(now);
            if row.len() > MAX_FILES_PER_DIR {
                prune(row, MAX_FILES_PER_DIR / 2, now);
            }
        }

        if let Some(prev) = self.last_file.as_deref().filter(|p| *p != file_path) {
            let row = self.file_transitions.entry(prev.to_string()).or_default();
            row.entry(file_path.to_string()).or_insert(Score { value: 0.0, at: now }).bump(now);
            if row.len() > MAX_FILE_TRANSITIONS {
                prune(row, MAX_FILE_TRANSITIONS / 2, now);
            }
        }
        self.last_file = Some(file_path.to_string());

        if let Some(ext) = extract_ext(file_path) {
            self.ext_affinity.entry(ext).or_insert(Score { value: 0.0, at: now }).bump(now);
            if self.ext_affinity.len() > MAX_EXTS {
                prune(&mut self.ext_affinity, MAX_EXTS / 2, now);
            }
        }

        if self.file_visits.len() > MAX_FILES {
            prune_file_scores(&mut self.file_visits, MAX_FILES / 2, now);
            let keep = &self.file_visits;
            self.file_transitions.retain(|k, row| {
                row.retain(|to, _| keep.contains_key(to));
                keep.contains_key(k) && !row.is_empty()
            });
            for row in self.dir_files.values_mut() {
                row.retain(|f, _| keep.contains_key(f));
            }
            self.dir_files.retain(|_, row| !row.is_empty());
        }
    }

    /// Forget every folder under `root` (visits and transitions in or out of it); how many were visited folders.
    pub fn remove_under(&mut self, root: &std::path::Path) -> usize {
        let rule = root.to_string_lossy().into_owned();
        let inside = |k: &str| crate::cachepolicy::is_under(std::path::Path::new(k), &rule);
        let before = self.visits.len();
        self.visits.retain(|k, _| !inside(k));
        self.hour_buckets.retain(|k, _| !inside(k));
        self.transitions.retain(|k, _| !inside(k));
        for row in self.transitions.values_mut() {
            row.retain(|k, _| !inside(k));
        }
        self.transitions.retain(|_, row| !row.is_empty());

        let before_files = self.file_visits.len();
        self.file_visits.retain(|k, v| !inside(k) && !inside(&v.dir));
        self.dir_files.retain(|k, _| !inside(k));
        for row in self.dir_files.values_mut() {
            row.retain(|k, _| !inside(k));
        }
        self.dir_files.retain(|_, row| !row.is_empty());
        self.file_transitions.retain(|k, _| !inside(k));
        for row in self.file_transitions.values_mut() {
            row.retain(|k, _| !inside(k));
        }
        self.file_transitions.retain(|_, row| !row.is_empty());
        if self.last_file.as_deref().is_some_and(inside) {
            self.last_file = None;
        }
        (before - self.visits.len()) + (before_files - self.file_visits.len())
    }

    /// Composite cache priority for `dir`: blends Markov transitions from `current_dir`,
    /// overall folder frecency, time-of-day affinity, and hot files inside `dir`.
    pub fn folder_priority(&self, dir: &str, current_dir: Option<&str>, now: i64) -> f64 {
        let mut score = self.visits.get(dir).map_or(0.0, |s| s.current(now) * 1.5);
        if let Some(cur) = current_dir {
            if let Some(row) = self.transitions.get(cur) {
                if let Some(s) = row.get(dir) {
                    score += s.current(now) * 3.0;
                }
            }
        }
        if let Some(buckets) = self.hour_buckets.get(dir) {
            let sum: f32 = buckets.iter().sum();
            if sum > 0.5 {
                let share = (buckets[hour_slot(now)] / sum) as f64;
                score += share * 0.5;
            }
        }
        if let Some(files) = self.dir_files.get(dir) {
            let hot = files.values().map(|s| s.current(now)).fold(0.0, f64::max);
            score += hot.min(3.0) * 0.4;
        }
        score
    }

    /// True when navigating `from -> to` leaves the user's learned routine so cold-folder heuristics apply.
    pub fn is_deviation(&self, from: Option<&str>, to: &str, now: i64) -> bool {
        if self.navs < 5 {
            return false;
        }
        let known_visit = self.visits.get(to).map_or(0.0, |s| s.current(now));
        if known_visit >= 2.0 {
            return false;
        }
        if let Some(f) = from {
            if self.predict(f, 5, now).iter().any(|p| p == to) {
                return false;
            }
        }
        true
    }

    /// Scored likely next folders from `dir`.
    pub fn predict_folders_scored(&self, dir: &str, n: usize, now: i64) -> Vec<PredictedFolder> {
        let mut scored: HashMap<&str, (f64, bool)> = HashMap::new();
        if let Some(row) = self.transitions.get(dir) {
            for (to, s) in row {
                let v = 3.0 * s.current(now);
                let e = scored.entry(to).or_insert((0.0, false));
                e.0 += v;
                e.1 = true;
            }
        }
        for (path, s) in &self.visits {
            if is_child(dir, path) {
                let e = scored.entry(path).or_insert((0.0, false));
                e.0 += s.current(now);
            }
        }
        let mut list: Vec<(&str, f64, bool)> = scored
            .into_iter()
            .filter(|(_, (v, _))| *v > 0.05)
            .map(|(p, (v, direct))| (p, v, direct))
            .collect();
        list.sort_by(|a, b| b.1.partial_cmp(&a.1).unwrap_or(std::cmp::Ordering::Equal).then(a.0.cmp(b.0)));
        let top_score = list.first().map(|x| x.1).unwrap_or(1.0).max(1.0);
        list.into_iter()
            .take(n)
            .map(|(p, sc, direct)| PredictedFolder {
                path: p.to_string(),
                name: base_name_of(p),
                confidence: (sc / (top_score + 0.5)).clamp(0.1, 0.99),
                reason: if direct {
                    "Usually opened next from here".into()
                } else {
                    "Frequently visited subfolder".into()
                },
            })
            .collect()
    }

    /// Rank files inside `dir` that the user is most likely to access, adapting automatically
    /// when deviating into an unfamiliar folder via extension habits, modified recency, and stem affinity.
    pub fn predict_files(
        &self,
        dir: &str,
        entries: &[crate::entry::FileEntry],
        deviated: bool,
        limit: usize,
        now: i64,
    ) -> Vec<PredictedFile> {
        if limit == 0 || entries.is_empty() {
            return Vec::new();
        }
        let max_ext = self
            .ext_affinity
            .values()
            .map(|s| s.current(now))
            .fold(0.0, f64::max)
            .max(1.0);
        let dir_row = self.dir_files.get(dir);
        let chain_row = self.last_file.as_deref().and_then(|lf| self.file_transitions.get(lf));

        // Collect 4+ char lowercase stem tokens from the last opened file and top 15 frequent files.
        let mut ref_tokens: HashSet<String> = HashSet::new();
        if let Some(lf) = self.last_file.as_deref() {
            collect_stem_tokens(&base_name_of(lf), &mut ref_tokens);
        }
        let mut hot_files: Vec<(&str, f64)> = self
            .file_visits
            .iter()
            .map(|(p, s)| (p.as_str(), s.current(now)))
            .collect();
        hot_files.sort_by(|a, b| b.1.partial_cmp(&a.1).unwrap_or(std::cmp::Ordering::Equal));
        for (p, _) in hot_files.into_iter().take(15) {
            collect_stem_tokens(&base_name_of(p), &mut ref_tokens);
        }

        let mut ranked: Vec<(String, String, f64, String)> = Vec::new();
        for e in entries {
            if e.is_dir {
                continue;
            }
            let full = join_dir_name(dir, &e.name);
            let mut score = 0.0;
            let mut reason_parts: Vec<String> = Vec::new();

            if let Some(sc) = dir_row.and_then(|r| r.get(&full)) {
                let v = sc.current(now) * 4.0;
                if v > 0.1 {
                    score += v;
                    reason_parts.push("Often opened in this folder".into());
                }
            }
            if let Some(sc) = chain_row.and_then(|r| r.get(&full)) {
                let v = sc.current(now) * 3.5;
                if v > 0.1 {
                    score += v;
                    reason_parts.push("Usually opened next".into());
                }
            }
            if let Some(fs) = self.file_visits.get(&full) {
                let v = fs.current(now) * 2.0;
                if v > 0.1 {
                    score += v;
                    if reason_parts.is_empty() {
                        reason_parts.push("Frequently accessed file".into());
                    }
                }
            }

            // Extension habit + recency + stem overlap heuristic (stronger when off usual path or cold folder).
            let ext_weight = if deviated || dir_row.is_none() { 1.4 } else { 0.7 };
            if let Some(ext) = extract_ext(&e.name) {
                if let Some(es) = self.ext_affinity.get(&ext) {
                    let norm = (es.current(now) / max_ext).clamp(0.0, 1.0);
                    let bonus = norm * ext_weight;
                    if bonus > 0.18 {
                        score += bonus;
                        if reason_parts.is_empty() {
                            reason_parts.push(format!("Matches your .{ext} habit"));
                        }
                    }
                }
            }
            if let Some(m) = e.modified {
                let age = (now - m).max(0);
                let rec = if age <= 86_400 {
                    0.8
                } else if age <= 7 * 86_400 {
                    0.45
                } else if age <= 30 * 86_400 {
                    0.2
                } else {
                    0.0
                };
                if rec > 0.0 {
                    score += rec;
                    if rec >= 0.45 && (deviated || !reason_parts.is_empty()) {
                        reason_parts.push("Recently modified".into());
                    }
                }
            }
            if !ref_tokens.is_empty() && shares_stem_token(&e.name, &ref_tokens) {
                score += 0.7;
                if reason_parts.is_empty() {
                    reason_parts.push("Similar to recent work".into());
                }
            }
            if e.is_hidden {
                score *= 0.35;
            }
            if score > 0.25 {
                let reason = if reason_parts.is_empty() {
                    "Suggested from activity".into()
                } else {
                    reason_parts.join(" · ")
                };
                ranked.push((full, e.name.clone(), score, reason));
            }
        }

        ranked.sort_by(|a, b| b.2.partial_cmp(&a.2).unwrap_or(std::cmp::Ordering::Equal).then(a.1.cmp(&b.1)));
        let top = ranked.first().map(|x| x.2).unwrap_or(1.0).max(1.0);
        ranked
            .into_iter()
            .take(limit)
            .map(|(path, name, sc, reason)| PredictedFile {
                path,
                name,
                confidence: (sc / (top + 0.6)).clamp(0.15, 0.99),
                reason,
            })
            .collect()
    }

    /// Top folders to keep warm in cache based on learned access profile + transition likelihood from `current_dir`.
    pub fn top_cache_targets(&self, current_dir: Option<&str>, limit: usize, now: i64) -> Vec<String> {
        if limit == 0 {
            return Vec::new();
        }
        let mut candidates: HashSet<&str> = self.visits.keys().map(|s| s.as_str()).collect();
        if let Some(cur) = current_dir {
            if let Some(row) = self.transitions.get(cur) {
                for to in row.keys() {
                    candidates.insert(to.as_str());
                }
            }
        }
        let mut list: Vec<(&str, f64)> = candidates
            .into_iter()
            .map(|p| (p, self.folder_priority(p, current_dir, now)))
            .filter(|(_, sc)| *sc > 0.05)
            .collect();
        list.sort_by(|a, b| b.1.partial_cmp(&a.1).unwrap_or(std::cmp::Ordering::Equal).then(a.0.cmp(b.0)));
        list.into_iter().take(limit).map(|(p, _)| p.to_string()).collect()
    }

    /// Inspectable summary of the learned folder/file/extension access profile for Settings > Storage.
    pub fn profile_summary(&self, now: i64) -> AccessProfileSummary {
        let mut folders: Vec<(&str, f64)> = self
            .visits
            .iter()
            .map(|(p, s)| (p.as_str(), s.current(now)))
            .filter(|(_, sc)| *sc > 0.05)
            .collect();
        folders.sort_by(|a, b| b.1.partial_cmp(&a.1).unwrap_or(std::cmp::Ordering::Equal).then(a.0.cmp(b.0)));
        let folder_total: f64 = folders.iter().map(|(_, s)| *s).sum::<f64>().max(1e-9);
        let top_folders = folders
            .into_iter()
            .take(12)
            .map(|(p, sc)| ProfileItem {
                path: p.to_string(),
                name: base_name_of(p),
                parent: parent_of(p).unwrap_or("").to_string(),
                score: (sc * 10.0).round() / 10.0,
                hits: sc.round().max(1.0) as u64,
                share_pct: ((sc / folder_total) * 1000.0).round() / 10.0,
            })
            .collect();

        let mut files: Vec<(&str, &FileScore, f64)> = self
            .file_visits
            .iter()
            .map(|(p, s)| (p.as_str(), s, s.current(now)))
            .filter(|(_, _, sc)| *sc > 0.05)
            .collect();
        files.sort_by(|a, b| b.2.partial_cmp(&a.2).unwrap_or(std::cmp::Ordering::Equal).then(a.0.cmp(b.0)));
        let file_total: f64 = files.iter().map(|(_, _, s)| *s).sum::<f64>().max(1e-9);
        let top_files = files
            .into_iter()
            .take(12)
            .map(|(p, fs, sc)| ProfileItem {
                path: p.to_string(),
                name: base_name_of(p),
                parent: if fs.dir.is_empty() { parent_of(p).unwrap_or("").to_string() } else { fs.dir.clone() },
                score: (sc * 10.0).round() / 10.0,
                hits: fs.hits.max(1),
                share_pct: ((sc / file_total) * 1000.0).round() / 10.0,
            })
            .collect();

        let mut transitions: Vec<ProfileTransition> = Vec::new();
        let mut tracked_transitions = 0usize;
        for (from, row) in &self.transitions {
            let row_sum: f64 = row.values().map(|s| s.current(now)).sum::<f64>().max(1e-9);
            for (to, s) in row {
                let sc = s.current(now);
                if sc > 0.05 {
                    tracked_transitions += 1;
                    transitions.push(ProfileTransition {
                        from: from.clone(),
                        to: to.clone(),
                        probability: ((sc / row_sum) * 1000.0).round() / 10.0,
                        score: (sc * 10.0).round() / 10.0,
                    });
                }
            }
        }
        transitions.sort_by(|a, b| b.score.partial_cmp(&a.score).unwrap_or(std::cmp::Ordering::Equal));
        transitions.truncate(10);

        let mut exts: Vec<(&str, f64)> = self
            .ext_affinity
            .iter()
            .map(|(e, s)| (e.as_str(), s.current(now)))
            .filter(|(_, sc)| *sc > 0.05)
            .collect();
        exts.sort_by(|a, b| b.1.partial_cmp(&a.1).unwrap_or(std::cmp::Ordering::Equal).then(a.0.cmp(b.0)));
        let ext_total: f64 = exts.iter().map(|(_, s)| *s).sum::<f64>().max(1e-9);
        let top_extensions = exts
            .into_iter()
            .take(10)
            .map(|(e, sc)| ProfileExtension {
                ext: e.to_string(),
                score: (sc * 10.0).round() / 10.0,
                share_pct: ((sc / ext_total) * 1000.0).round() / 10.0,
            })
            .collect();

        AccessProfileSummary {
            total_folder_visits: self.navs,
            total_file_opens: self.file_opens,
            tracked_folders: self.visits.len(),
            tracked_files: self.file_visits.len(),
            tracked_transitions,
            top_folders,
            top_files,
            top_transitions: transitions,
            top_extensions,
        }
    }

    pub fn memory_bytes(&self) -> usize {
        let visit_b: usize = self.visits.keys().map(|k| k.len() + 32).sum();
        let file_b: usize = self.file_visits.iter().map(|(k, v)| k.len() + v.dir.len() + 48).sum();
        let trans_b: usize = self
            .transitions
            .iter()
            .map(|(k, r)| k.len() + 24 + r.keys().map(|t| t.len() + 24).sum::<usize>())
            .sum();
        let log_b: usize = self.log.iter().map(|v| v.p.len() + 16).sum();
        visit_b + file_b + trans_b + log_b + self.ext_affinity.len() * 32
    }

    pub fn item_count(&self) -> usize {
        let trans_edges: usize = self.transitions.values().map(|r| r.len()).sum();
        self.visits.len() + self.file_visits.len() + trans_edges
    }

    /// Lightweight count and RAM byte estimate of learned profile items under `root`:
    /// `(dir_items, total_items, dir_mem_bytes, total_mem_bytes)`.
    pub fn stats_under(&self, root: &std::path::Path) -> (usize, usize, u64, u64) {
        let rule = root.to_string_lossy().into_owned();
        let mut dir_items = 0usize;
        let mut dir_bytes = 0u64;
        for k in self.visits.keys() {
            if crate::cachepolicy::is_under(std::path::Path::new(k), &rule) {
                dir_items += 1;
                dir_bytes += (k.len() + 32) as u64;
            }
        }
        for (k, v) in &self.file_visits {
            if crate::cachepolicy::is_under(std::path::Path::new(k), &rule) {
                dir_items += 1;
                dir_bytes += (k.len() + v.dir.len() + 48) as u64;
            }
        }
        for (from, row) in &self.transitions {
            if crate::cachepolicy::is_under(std::path::Path::new(from), &rule) {
                dir_items += row.len();
                dir_bytes += (from.len() + 24 + row.keys().map(|t| t.len() + 24).sum::<usize>()) as u64;
            }
        }
        (dir_items, self.item_count(), dir_bytes, self.memory_bytes() as u64)
    }

    /// The `n` folders most likely to be opened next from `dir`.
    pub fn predict(&self, dir: &str, n: usize, now: i64) -> Vec<String> {
        let mut scored: HashMap<&str, f64> = HashMap::new();
        if let Some(row) = self.transitions.get(dir) {
            for (to, s) in row {
                // A direct transition is much stronger evidence than general popularity.
                *scored.entry(to).or_default() += 3.0 * s.current(now);
            }
        }
        // Popular children of this folder, even if never opened from here.
        for (path, s) in &self.visits {
            if is_child(dir, path) {
                *scored.entry(path).or_default() += s.current(now);
            }
        }
        let mut list: Vec<(&str, f64)> = scored.into_iter().filter(|(_, v)| *v > 0.05).collect();
        list.sort_by(|a, b| b.1.partial_cmp(&a.1).unwrap_or(std::cmp::Ordering::Equal).then(a.0.cmp(b.0)));
        list.into_iter().take(n).map(|(p, _)| p.to_string()).collect()
    }

    /// Most visited folders overall (for the Home page's "frequent" list).
    pub fn frequent(&self, n: usize, now: i64) -> Vec<String> {
        let mut list: Vec<(&String, f64)> = self.visits.iter().map(|(p, s)| (p, s.current(now))).collect();
        list.sort_by(|a, b| b.1.partial_cmp(&a.1).unwrap_or(std::cmp::Ordering::Equal).then(a.0.cmp(b.0)));
        list.into_iter().take(n).map(|(p, _)| p.clone()).collect()
    }

    /// The folders to list as Frequently used, best first (folders that are no longer there are left to the caller).
    pub fn frequent_list(&self, n: usize, pol: &FrequentPolicy) -> Vec<String> {
        let window = if pol.window == 0 { self.log.len() } else { pol.window.min(self.log.len()) };
        let skip = self.log.len() - window;
        let bias = (pol.recency_bias / 100.0).clamp(0.0, 1.0);
        let tw = (pol.time_weight / 100.0).clamp(0.0, 1.0);
        // (opened, opened with the newest counting more, seconds open)
        let mut by: HashMap<&str, (f64, f64, f64)> = HashMap::new();
        for (i, v) in self.log.iter().skip(skip).enumerate() {
            let weight = 1.0 + bias * (i as f64 / window.max(1) as f64);
            let e = by.entry(v.p.as_str()).or_default();
            e.0 += 1.0;
            e.1 += weight;
            e.2 += v.d as f64;
        }
        for (p, seed) in &self.seeds {
            // Fades as navigations pass without it being opened; with no window it stays.
            let fade = if pol.window == 0 { 1.0 } else { (1.0 - self.navs.saturating_sub(seed.nav) as f64 / pol.window as f64).max(0.0) };
            let c = seed.count * fade;
            if c > 0.0 {
                let e = by.entry(p.as_str()).or_default();
                e.0 += c;
                e.1 += c;
            }
        }
        let max_count = by.values().map(|e| e.1).fold(0.0, f64::max).max(1e-9);
        let max_dwell = by.values().map(|e| e.2).fold(0.0, f64::max);
        let mut list: Vec<(&str, f64)> = by
            .into_iter()
            .filter(|(p, e)| e.0 + 1e-9 >= pol.min_visits && !self.removed.contains(*p))
            .map(|(p, e)| {
                let time = if max_dwell > 0.0 { e.2 / max_dwell } else { e.1 / max_count };
                let score = (1.0 - tw) * (e.1 / max_count) + tw * time;
                // Scores that are nearly the same count as the same, so those fall back to the alphabet.
                (p, (score * 100.0).round() / 100.0)
            })
            .collect();
        list.sort_by(|a, b| b.1.partial_cmp(&a.1).unwrap_or(std::cmp::Ordering::Equal).then_with(|| a.0.to_lowercase().cmp(&b.0.to_lowercase())));
        list.into_iter().take(n).map(|(p, _)| p.to_string()).collect()
    }

    /// Put folders in the list by hand, each counting as `count` visits to begin with.
    pub fn seed(&mut self, paths: &[String], count: f64) {
        for p in paths {
            self.removed.remove(p);
            self.seeds.insert(p.clone(), Seed { count: count.max(0.0), nav: self.navs });
        }
    }

    /// Take a folder out of the list; opening it again brings it back.
    pub fn forget_frequent(&mut self, path: &str) {
        self.seeds.remove(path);
        self.removed.insert(path.to_string());
    }

    pub fn clear(&mut self) {
        self.transitions.clear();
        self.visits.clear();
        self.log.clear();
        self.seeds.clear();
        self.removed.clear();
        self.file_visits.clear();
        self.dir_files.clear();
        self.file_transitions.clear();
        self.ext_affinity.clear();
        self.hour_buckets.clear();
        self.navs = 0;
        self.file_opens = 0;
        self.last_file = None;
    }
}

fn hour_slot(now: i64) -> usize {
    ((now.rem_euclid(86_400) / 21_600) as usize).min(3)
}

fn base_name_of(path: &str) -> String {
    let trimmed = path.trim_end_matches(['/', '\\']);
    if trimmed.is_empty() {
        return path.to_string();
    }
    trimmed.rsplit(['/', '\\']).next().unwrap_or(trimmed).to_string()
}

fn parent_of(path: &str) -> Option<&str> {
    let trimmed = path.trim_end_matches(['/', '\\']);
    let idx = trimmed.rfind(['/', '\\'])?;
    if idx == 0 {
        Some("/")
    } else {
        Some(&trimmed[..idx])
    }
}

fn extract_ext(name: &str) -> Option<String> {
    let base = name.rsplit(['/', '\\']).next().unwrap_or(name);
    let dot = base.rfind('.')?;
    if dot == 0 || dot + 1 >= base.len() {
        return None;
    }
    let ext = &base[dot + 1..];
    if ext.len() > 16 || ext.contains(' ') {
        return None;
    }
    Some(ext.to_ascii_lowercase())
}

fn join_dir_name(dir: &str, name: &str) -> String {
    if dir.ends_with(['/', '\\']) {
        format!("{dir}{name}")
    } else {
        let sep = if dir.contains('\\') && !dir.contains('/') { '\\' } else { '/' };
        format!("{dir}{sep}{name}")
    }
}

fn collect_stem_tokens(name: &str, out: &mut HashSet<String>) {
    let stem = name.rfind('.').filter(|&i| i > 0).map_or(name, |i| &name[..i]);
    for tok in stem.split(|c: char| !c.is_alphanumeric()) {
        if tok.len() >= 4 {
            out.insert(tok.to_ascii_lowercase());
        }
    }
}

fn shares_stem_token(name: &str, tokens: &HashSet<String>) -> bool {
    let stem = name.rfind('.').filter(|&i| i > 0).map_or(name, |i| &name[..i]);
    stem.split(|c: char| !c.is_alphanumeric())
        .any(|t| t.len() >= 4 && tokens.contains(&t.to_ascii_lowercase()))
}

fn prune_file_scores(map: &mut HashMap<String, FileScore>, keep: usize, now: i64) {
    let mut scores: Vec<f64> = map.values().map(|s| s.current(now)).collect();
    scores.sort_by(|a, b| b.partial_cmp(a).unwrap_or(std::cmp::Ordering::Equal));
    let cutoff = scores.get(keep).copied().unwrap_or(0.0);
    map.retain(|_, s| s.current(now) > cutoff);
}

fn is_child(dir: &str, path: &str) -> bool {
    let Some(rest) = path.strip_prefix(dir) else { return false };
    let rest = if dir.ends_with(['/', '\\']) {
        rest
    } else {
        match rest.strip_prefix(['/', '\\']) {
            Some(r) => r,
            None => return false,
        }
    };
    !rest.is_empty() && !rest.contains(['/', '\\'])
}

fn prune(map: &mut HashMap<String, Score>, keep: usize, now: i64) {
    let mut scores: Vec<f64> = map.values().map(|s| s.current(now)).collect();
    scores.sort_by(|a, b| b.partial_cmp(a).unwrap_or(std::cmp::Ordering::Equal));
    let cutoff = scores.get(keep).copied().unwrap_or(0.0);
    map.retain(|_, s| s.current(now) > cutoff);
}

#[cfg(test)]
#[path = "../../../tests/rust/fast-core/unit/predict.rs"]
mod tests;
