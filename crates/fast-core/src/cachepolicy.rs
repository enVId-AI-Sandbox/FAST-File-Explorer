//! Where saving things is switched off. A list of folders and drives
//! (`advanced["cache.exclude"]` in the settings) says "do not keep anything
//! learned about what is in here": no remembered listings, folder sizes,
//! thumbnails, disk-usage snapshots, search index entries or predictions.
//! A rule covers the folder and everything below it; a drive is just a folder.

use crate::settings::Settings;
use std::path::Path;

pub const KEY: &str = "cache.exclude";

/// A path as it is compared: no trailing separator, and without case on
/// systems whose file names have none.
fn normal(p: &str) -> String {
    let t = p.trim_end_matches(['/', '\\']);
    let t = if t.is_empty() { p } else { t }; // "/" stays "/"
    let norm: std::borrow::Cow<'_, str> = if cfg!(windows) && t.contains('\\') {
        std::borrow::Cow::Owned(t.replace('\\', "/"))
    } else {
        std::borrow::Cow::Borrowed(t)
    };
    if cfg!(any(windows, target_os = "macos")) { norm.to_lowercase() } else { norm.into_owned() }
}

/// Is `path` the folder `rule` or inside it?
pub fn is_under(path: &Path, rule: &str) -> bool {
    let (p, r) = (normal(&path.to_string_lossy()), normal(rule));
    if r.is_empty() {
        return false;
    }
    if p == r {
        return true;
    }
    let sep_ok = r.ends_with(['/', '\\']);
    p.starts_with(&r) && (sep_ok || p[r.len()..].starts_with(['/', '\\']))
}

/// The rules saved in the settings (anything that is not text is ignored).
pub fn rules(settings: &Settings) -> Vec<String> {
    settings
        .advanced
        .get(KEY)
        .and_then(|v| v.as_array())
        .map(|a| a.iter().filter_map(|x| x.as_str()).map(str::to_string).filter(|s| !s.trim().is_empty()).collect())
        .unwrap_or_default()
}

/// Does a rule switch caching off for `path`?
pub fn excluded(rules: &[String], path: &Path) -> bool {
    rules.iter().any(|r| is_under(path, r))
}

/// Would saving something about the whole of `root` also save something about
/// an excluded place: `root` is inside a rule, or a rule is inside `root`?
pub fn touches(rules: &[String], root: &Path) -> bool {
    excluded(rules, root) || rules.iter().any(|r| is_under(Path::new(r), &root.to_string_lossy()))
}

#[cfg(test)]
#[path = "../../../tests/rust/fast-core/unit/cachepolicy.rs"]
mod tests;
