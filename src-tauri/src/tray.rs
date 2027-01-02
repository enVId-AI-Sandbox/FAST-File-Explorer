//! System tray icon & menu when opt-in background running is enabled.

use crate::state::Shared;
use std::sync::atomic::Ordering;
use tauri::menu::{Menu, MenuItem};
use tauri::tray::{MouseButton, MouseButtonState, TrayIconBuilder, TrayIconEvent};
use tauri::{AppHandle, Emitter, Manager};

pub const TRAY_ID: &str = "fast-tray";
const MENU_OPEN: &str = "tray-open";
const MENU_QUIT: &str = "tray-quit";

/// Put the application into near-zero-usage tray dormancy: cancel speculative work, pause OS watchers,
/// flush & shed RAM caches cleanly, trim working set, and suspend the WebView2 runtime.
pub fn enter_tray(app: &AppHandle) {
    sync_tray(app, true);
    if let Some(st) = app.try_state::<Shared>() {
        st.in_tray.store(true, Ordering::SeqCst);
        st.attention.store(2, Ordering::Relaxed);
        fast_core::crashlog::set_visible(false);
        fast_core::crashlog::flush();
        let _ = app.emit("tray-dormant", true);

        st.search_cancel.lock().store(true, Ordering::Relaxed);
        st.size_cancel.lock().store(true, Ordering::Relaxed);
        st.stats_cancel.lock().store(true, Ordering::Relaxed);
        st.multi_stats_cancel.lock().store(true, Ordering::Relaxed);
        st.thumb_bg_gen.fetch_add(1, Ordering::Relaxed);
        for cancel in st.analyses.lock().values() {
            cancel.store(true, Ordering::Relaxed);
        }

        for label in ["settings", "transfers", "metrics"] {
            if let Some(w) = app.get_webview_window(label) {
                let _ = w.destroy();
            }
        }
        if let Some(w) = app.get_webview_window("main") {
            let _ = w.hide();
        }
        crate::webview_perf::hibernate_for_tray(app, "main");

        let st_bg = st.inner().clone();
        // Swap the index to empty right away so reads see empty, but defer dropping the old Arc
        // and all cache serialization/clearing to background_io so the main thread never stalls.
        let old_index = {
            let mut w = st_bg.index.write();
            if w.is_empty() {
                None
            } else {
                Some(std::mem::replace(&mut *w, std::sync::Arc::new(fast_core::indexset::IndexSet::default())))
            }
        };

        st.pools.background_io().spawn(move || {
            drop(old_index);
            st_bg.watcher.set_dirs(Vec::new());
            let pred_bytes = st_bg.predictor.lock().save_bytes().ok();
            let sess = st_bg.session.lock().clone();
            let size_bytes = {
                let mut sz = st_bg.folder_sizes.lock();
                let b = sz.take_save_bytes().ok().flatten();
                sz.clear_ram();
                b
            };
            let stats_flush = {
                let mut fs = st_bg.folder_stats_cache.lock();
                let f = fs.take_dirty_for_disk();
                fs.clear_ram();
                f
            };
            let (list_dir, list_dirty, list_max) = {
                let mut fc = st_bg.listings.lock();
                let items = if fc.disk_enabled { fc.take_all_dirty() } else { Vec::new() };
                let dir = fc.disk_dir.clone();
                let max_b = fc.disk_max_bytes;
                fc.clear_ram();
                (dir, items, max_b)
            };
            st_bg.thumb_cache.lock().clear();
            fast_core::browse::clear_cache();
            if let Some(bytes) = pred_bytes {
                let _ = fast_core::predict::Predictor::write_save_bytes(&st_bg.paths.predictor, &bytes);
            }
            if let Some(bytes) = size_bytes {
                let _ = fast_core::sizecache::SizeCache::write_save_bytes(&st_bg.paths.sizes, &bytes);
            }
            if let Some((dir, max_b, items)) = stats_flush {
                let _ = fast_core::details::flush_stats_to_disk(&dir, max_b, &items);
            }
            if let Some(dir) = list_dir {
                if !list_dirty.is_empty() {
                    let _ = fast_core::foldercache::flush_items_to_disk(&dir, &list_dirty, list_max);
                }
            }
            let _ = sess.save(&st_bg.paths.session);
            fast_core::thumbs::flush_manifest_notes();
            fast_core::proc::trim_memory();
        });
    } else if let Some(w) = app.get_webview_window("main") {
        let _ = w.hide();
    }
}

/// Wake from dormant tray state and restore the main window cleanly.
pub fn exit_tray(app: &AppHandle) {
    let was_in_tray = app
        .try_state::<Shared>()
        .map(|st| st.in_tray.swap(false, Ordering::SeqCst))
        .unwrap_or(false);
    fast_core::crashlog::set_visible(true);
    crate::webview_perf::wake_from_tray(app, "main");
    if let Some(w) = app.get_webview_window("main") {
        let _ = w.unminimize();
        let _ = w.show();
        let _ = w.set_focus();
    }
    let _ = app.emit("tray-dormant", false);
    if was_in_tray {
        if let Some(st) = app.try_state::<Shared>() {
            let st_bg = st.inner().clone();
            let app_bg = app.clone();
            let dirs: Vec<std::path::PathBuf> = {
                let sets = st.watch_sets.lock();
                let mut all: Vec<std::path::PathBuf> = sets.values().flatten().cloned().collect();
                all.sort();
                all.dedup();
                all
            };
            st.pools.background_io().spawn(move || {
                st_bg.watcher.set_dirs(dirs);
                let size_cache_on = st_bg
                    .settings
                    .read()
                    .advanced
                    .get("files.sizeCache")
                    .and_then(|v| v.as_bool())
                    .unwrap_or(true);
                if size_cache_on && st_bg.folder_sizes.lock().is_empty() {
                    let loaded = fast_core::sizecache::SizeCache::load(&st_bg.paths.sizes);
                    st_bg.folder_sizes.lock().finish_loading(loaded);
                }
                st_bg.index_wake.notify_all();
                st_bg.thumb_bg_wake.notify_one();
                crate::commands::attention_changed(&app_bg);
            });
        }
    } else {
        crate::commands::attention_changed_debounced(app);
    }
}

pub fn restore_main_window(app: &AppHandle) {
    exit_tray(app);
}

pub fn quit_app(app: &AppHandle) {
    if let Some(st) = app.try_state::<Shared>() {
        st.explicit_quit.store(true, Ordering::SeqCst);
        st.in_tray.store(false, Ordering::SeqCst);
        st.shutdown.store(true, Ordering::SeqCst);
        st.index_wake.notify_all();
        st.thumb_bg_wake.notify_one();
    }
    app.exit(0);
}

/// Ensure the tray icon exists iff `enabled` is true.
pub fn sync_tray(app: &AppHandle, enabled: bool) {
    if !enabled {
        if let Some(icon) = app.tray_by_id(TRAY_ID) {
            let _ = icon.set_visible(false);
        }
        let _ = app.remove_tray_by_id(TRAY_ID);
        return;
    }
    if app.tray_by_id(TRAY_ID).is_some() {
        return;
    }
    let Ok(open_item) = MenuItem::with_id(app, MENU_OPEN, "Open FAST File Explorer", true, None::<&str>) else {
        return;
    };
    let Ok(quit_item) = MenuItem::with_id(app, MENU_QUIT, "Quit FAST File Explorer", true, None::<&str>) else {
        return;
    };
    let Ok(menu) = Menu::with_items(app, &[&open_item, &quit_item]) else {
        return;
    };

    let mut builder = TrayIconBuilder::with_id(TRAY_ID)
        .tooltip("FAST File Explorer (dormant in tray)")
        .menu(&menu)
        .show_menu_on_left_click(false)
        .on_menu_event(|app, ev| match ev.id().as_ref() {
            MENU_OPEN => restore_main_window(app),
            MENU_QUIT => quit_app(app),
            _ => {}
        })
        .on_tray_icon_event(|tray, event| {
            if let TrayIconEvent::Click {
                button: MouseButton::Left,
                button_state: MouseButtonState::Up,
                ..
            } = event
            {
                restore_main_window(tray.app_handle());
            }
        });
    if let Some(icon) = app.default_window_icon().cloned() {
        builder = builder.icon(icon);
    }
    let _ = builder.build(app);
}
