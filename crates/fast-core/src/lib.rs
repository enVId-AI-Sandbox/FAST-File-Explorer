//! FAST File Explorer core engine.
//!
//! Everything in this crate is UI-agnostic: it knows nothing about Tauri or
//! the webview. The desktop/mobile shell (`src-tauri`) is a thin layer that
//! exposes these functions as commands. See `docs/ARCHITECTURE.md`.

pub mod archive;
pub mod fonts;
pub mod iconpacks;
pub mod proc;
pub mod tasks;
pub mod update;
pub mod cachepolicy;
pub mod columns;
pub mod columns_extra;
pub mod fill;
pub mod filetools;
pub mod browse;
pub mod edit;
pub mod details;
pub mod driveio;
pub mod drives;
pub mod devices;
pub mod network;
pub mod virtual_clip;
pub mod entry;
pub mod error;
pub mod filemanager;
pub mod foldercache;
pub mod history;
pub mod index;
pub mod indexset;
pub mod locks;
pub mod media;
pub mod mediaprobe;
pub mod meter;
pub mod openwith;
pub mod ops;
pub mod access;
#[cfg(target_os = "macos")]
pub mod lshandlers;
pub mod permissions;
pub mod phone;
pub mod platform;
pub mod pools;
pub mod predict;
pub mod remote;
pub mod rendering;
pub mod resources;
pub mod search;
pub mod session;
pub mod sizecache;
pub mod smartclear;
pub mod shellmenu;
pub mod sysreport;
pub mod settings;
pub mod share;
#[cfg(not(any(target_os = "android", target_os = "ios")))]
pub mod terminal;
pub mod sniff;
pub mod telemetry;
pub mod thumbs;
pub mod trashbin;
pub mod transfer;
pub mod treemap;
pub mod activity;
pub mod busy;
pub mod crashlog;
#[cfg(windows)]
pub mod netdrag;
pub mod usage;
pub mod watch;

#[cfg(test)]
#[path = "../../../tests/rust/fast-core/perf_tests.rs"]
mod perf_tests;
#[cfg(test)]
#[path = "../../../tests/rust/fast-core/test_strict.rs"]
pub(crate) mod test_strict;

pub use error::{CoreError, Result};

/// Milliseconds since the Unix epoch for a `SystemTime`, if representable.
pub(crate) fn to_millis(t: std::io::Result<std::time::SystemTime>) -> Option<i64> {
    let t = t.ok()?;
    match t.duration_since(std::time::UNIX_EPOCH) {
        Ok(d) => Some(d.as_millis() as i64),
        Err(e) => Some(-(e.duration().as_millis() as i64)),
    }
}
