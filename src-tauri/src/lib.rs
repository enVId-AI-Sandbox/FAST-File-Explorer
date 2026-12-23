//! Tauri shell: wires the UI-agnostic `fast-core` engine to the webview.

mod commands;
mod iconpacks;
mod crash;
mod feedback;
mod launch;
mod metrics;
// Used by the desktop build only; a phone compiles the code but never calls it.
#[cfg_attr(not(desktop), allow(unused))]
mod merge;
mod native_dnd;
mod remote;
mod smartclear;
mod state;
#[cfg(desktop)]
mod terminal;
#[cfg(desktop)]
mod tray;
// Used by the desktop build only; a phone compiles the code but never calls it.
#[cfg_attr(not(desktop), allow(unused))]
mod tasks;
mod tools;
// Used by the desktop build only; a phone compiles the code but never calls it.
#[cfg_attr(not(desktop), allow(unused))]
mod update;
mod theme;
mod webview_perf;

use fast_core::history::History;
use fast_core::predict::Predictor;
use fast_core::resources;
use fast_core::session::Session;
use fast_core::settings::Settings;
use parking_lot::{Mutex, RwLock};
use state::{AppState, IndexStatus, Paths};
use std::collections::HashMap;
use std::sync::atomic::{AtomicBool, AtomicU64};
use std::sync::Arc;
use tauri::Manager;

#[cfg_attr(mobile, tauri::mobile_entry_point)]
pub fn run() {
    #[cfg(desktop)]
    fast_core::rendering::configure_from_early_settings("dev.envid.fastfileexplorer");

    #[cfg_attr(mobile, allow(unused_mut))]
    let mut builder = tauri::Builder::default();
    // Starting the app again (or opening a folder with it) goes to the copy
    // that is already running. This has to be the first plugin.
    #[cfg(desktop)]
    {
        builder = builder.plugin(tauri_plugin_single_instance::init(|app, args, cwd| {
            let launches = fast_core::filemanager::parse_launch(&args, std::path::Path::new(&cwd));
            launch::deliver(app, launches);
        }));
        launch::queue_own_arguments();
    }
    builder
        .plugin(tauri_plugin_dialog::init())
        .setup(|app| {
            let config = app.path().app_config_dir()?;
            let cache = app.path().app_cache_dir()?;
            let paths = Paths::new(&config, &cache);
            // Before anything else: paint the window the theme's color and show it, so it never flashes white.
            let settings = Settings::load(&paths.settings);
            // What the person allowed folder by folder is used from the first moment (and dropped if macOS has forgotten it).
            fast_core::access::set_granted_from(&settings.mac_access.granted, &settings.mac_access.granted_for);
            #[cfg(desktop)]
            if let Some(w) = app.get_webview_window("main") {
                let dark = theme::system_dark(&w);
                let _ = w.set_background_color(Some(theme::background(&settings.appearance.theme, dark)));
                if !std::env::args().any(|a| a == "--minimized") {
                    let _ = w.show();
                }
            }
            // The activity log first of all, so everything after it is on record.
            fast_core::activity::init(paths.activity.clone());
            fast_core::transfer::careful::sweep_stage_dirs();
            // Crash logging next, so even a failure while starting is written down.
            let webview = tauri::webview_version().unwrap_or_default();
            fast_core::crashlog::install_panic_hook();
            let earlier = fast_core::crashlog::init(&paths.crash, env!("CARGO_PKG_VERSION"), &webview);
            fast_core::crashlog::start_flusher();
            fast_core::crashlog::install_native_handler();
            fast_core::crashlog::start_watchdog();
            // Nothing can be reading staged files yet, so leftovers from the last run go.
            for prefix in ["paste-", "clip-", "stage-"] {
                remote::sweep_staging(&paths.remote_tmp, prefix, None);
            }

            // Only small JSON files are read before the window appears; the
            // index and drive list load on background threads.
            let session = Session::load(&paths.session);
            {
                let open_path = paths.open_defaults.clone();
                let _ = std::thread::Builder::new().name("openwith-load".into()).spawn(move || {
                    fast_core::openwith::load_app_defaults(&open_path);
                });
            }
            let base_budget = resources::compute(&settings.performance, &resources::snapshot());
            let budget = resources::startup_ramp(&base_budget, 0);
            fast_core::proc::apply_process_priority(&settings.performance.process_priority, budget.intensity, false);
            let pools = fast_core::pools::WorkerPools::new(&budget);

            let temp_max = settings
                .advanced
                .get("cache.tempMaxFolders")
                .and_then(|v| v.as_u64())
                .map(|v| v as usize)
                .unwrap_or(budget.listing_cache_dirs);
            let temp_ttl = settings.advanced.get("cache.tempTtlSecs").and_then(|v| v.as_u64()).unwrap_or(600);
            let disk_on = settings.advanced.get("cache.persistentListings").and_then(|v| v.as_bool()).unwrap_or(true);
            let disk_mb = settings
                .advanced
                .get("cache.persistentListingsMaxMb")
                .and_then(|v| v.as_u64())
                .map(|v| v as usize)
                .unwrap_or(256);

            let ram_dirs = if budget.listing_cache_dirs == 0 {
                0
            } else {
                temp_max.min(budget.listing_cache_dirs)
            };
            let state = Arc::new(AppState {
                listings: Mutex::new(
                    fast_core::foldercache::FolderCache::new(
                        ram_dirs,
                        temp_ttl,
                        Some(paths.folder_cache.clone()),
                        disk_on,
                        disk_mb,
                    )
                    .with_ram_budget_bytes(budget.listing_cache_ram_mb.saturating_mul(1024 * 1024)),
                ),
                pools,
                started: std::time::Instant::now(),
                cache_activity: Default::default(),
                shutdown: AtomicBool::new(false),
                in_tray: AtomicBool::new(false),
                #[cfg(desktop)]
                explicit_quit: AtomicBool::new(false),
                #[cfg(desktop)]
                terminal: Default::default(),
                thumb_permits: RwLock::new(Arc::new(tokio::sync::Semaphore::new(budget.thumb_threads.max(1)))),
                slow_thumb_permits: RwLock::new(Arc::new(tokio::sync::Semaphore::new(budget.slow_thumb_threads.max(1)))),
                prewarm_permits: RwLock::new(Arc::new(tokio::sync::Semaphore::new((budget.thumb_threads / 2).max(1)))),
                thumb_gens: Mutex::new(HashMap::new()),
                prewarm_generation: Default::default(),
                thumb_bg_wake: Default::default(),
                thumb_bg_gen: Default::default(),
                drives: RwLock::new(session.drives.clone()),
                devices: RwLock::new(Vec::new()),
                shares: Default::default(),
                remotes: Mutex::new(HashMap::new()),
                watcher: {
                    let handle = app.handle().clone();
                    fast_core::watch::Watcher::new(move |batch| {
                        let st = handle.state::<state::Shared>();
                        commands::fs_watched(&handle, &st, batch);
                    })
                },
                watch_sets: Mutex::new(HashMap::new()),
                job_owners: Mutex::new(HashMap::new()),
                predictor: Mutex::new(Predictor::load(&paths.predictor)),
                history: Mutex::new(History::load(&paths.history)),
                deletes: Mutex::new(HashMap::new()),
                job_asks: Mutex::new(HashMap::new()),
                elevated: Mutex::new(HashMap::new()),
                analyses: Mutex::new(HashMap::new()),
                settings: RwLock::new(settings),
                session: Mutex::new(session),
                budget: RwLock::new(budget),
                attention: std::sync::atomic::AtomicU8::new(0),
                index: RwLock::new(Arc::new(fast_core::indexset::IndexSet::default())),
                index_status: Mutex::new(IndexStatus { state: "idle".into(), ..Default::default() }),
                index_busy: AtomicBool::new(false),
                stale_index_dirs: Mutex::new(Default::default()),
                index_pending: Mutex::new(Default::default()),
                index_wake: Default::default(),
                search_cancel: Mutex::new(Arc::new(AtomicBool::new(false))),
                size_cancel: Mutex::new(Arc::new(AtomicBool::new(false))),
                stats_cancel: Mutex::new(Arc::new(AtomicBool::new(false))),
                multi_stats_cancel: Mutex::new(Arc::new(AtomicBool::new(false))),
                bg_folder_queued: Mutex::new(Default::default()),
                // Read in the background (FASTSZ2 binary loads in milliseconds): sizes show as they are found until ready.
                folder_sizes: Mutex::new(fast_core::sizecache::SizeCache::loading()),
                folder_stats_cache: Mutex::new(fast_core::details::FolderStatsCache::with_disk(
                    256,
                    Some(paths.folder_stats_cache.clone()),
                    true,
                    128,
                )),
                thumb_cache: Mutex::new(fast_core::thumbs::ThumbMemoryCache::default()),
                locks: RwLock::new(fast_core::locks::Locks::load(&paths.locks)),
                monitor: Mutex::new(sysinfo::System::new()),
                transfers: Mutex::new(HashMap::new()),
                next_id: AtomicU64::new(1),
                visits_since_save: AtomicU64::new(0),
                paths,
            });
            app.manage(state.clone());
            {
                let st = state.clone();
                let load_sizes = state.settings.read().advanced.get("files.sizeCache").and_then(|v| v.as_bool()).unwrap_or(true)
                    && state.budget.read().cache_mb > 16;
                if load_sizes {
                    let _ = std::thread::Builder::new().name("size-cache".into()).spawn(move || {
                        std::thread::sleep(std::time::Duration::from_millis(50));
                        if st.shutdown.load(std::sync::atomic::Ordering::Relaxed) {
                            return;
                        }
                        let loaded = fast_core::sizecache::SizeCache::load(&st.paths.sizes);
                        st.folder_sizes.lock().finish_loading(loaded);
                    });
                } else {
                    st.folder_sizes.lock().finish_loading(Default::default());
                }
            }
            crash::remember_previous(earlier);
            crash::send_pending(&state);

            #[cfg(desktop)]
            {
                if let Some(w) = app.get_webview_window("main") {
                    webview_perf::disable_browser_accelerators(&w);
                }
                launch::start(app.handle());
                tray::sync_tray(app.handle(), state.settings.read().performance.keep_running_in_background);
            }
            commands::start_indexing(app.handle().clone(), state.clone());
            commands::start_drive_watch(app.handle().clone(), state.clone());
            commands::start_thumb_bg_scrape(state.clone());
            commands::apply_transfer_limits(&state);
            update::start(app.handle(), state.clone());
            tasks::start(app.handle(), state.clone());
            // Started with the computer: stay out of the way until the person opens it.
            #[cfg(desktop)]
            if std::env::args().any(|a| a == "--minimized") {
                if let Some(w) = app.get_webview_window("main") {
                    let _ = w.minimize();
                    let _ = w.show();
                }
            }

            // Re-evaluate the resource budget periodically: plugging in or
            // unplugging a laptop changes what background work is allowed.
            let handle = app.handle().clone();
            std::thread::Builder::new().name("governor".into()).spawn(move || {
                let mut tick: u64 = 0;
                loop {
                    let secs = if state.in_tray.load(std::sync::atomic::Ordering::Relaxed) {
                        15
                    } else if tick < 12 {
                        5
                    } else {
                        30
                    };
                    for _ in 0..secs {
                        if state.shutdown.load(std::sync::atomic::Ordering::Relaxed) {
                            return;
                        }
                        std::thread::sleep(std::time::Duration::from_secs(1));
                    }
                    if state.shutdown.load(std::sync::atomic::Ordering::Relaxed) {
                        return;
                    }
                    if state.in_tray.load(std::sync::atomic::Ordering::Relaxed) {
                        continue;
                    }
                    commands::apply_budget(&handle, &state);
                    // Every ten minutes, keep the thumbnail cache inside its size limit.
                    if tick % 20 == 1 {
                        commands::trim_thumbnails(&state);
                    }
                    tick += 1;
                }
            })?;
            Ok(())
        })
        .on_window_event(|window, event| {
            // Panels that were detached from the main window go with it.
            if window.label() == "main" && matches!(event, tauri::WindowEvent::Destroyed) {
                for label in ["settings", "transfers", "metrics"] {
                    if let Some(w) = window.app_handle().get_webview_window(label) {
                        let _ = w.destroy();
                    }
                }
            }
            if matches!(event, tauri::WindowEvent::Destroyed) {
                // A closed window no longer needs its folders watched or thumb generation tracked.
                let st = window.state::<state::Shared>().inner().clone();
                st.thumb_gens.lock().remove(window.label());
                let all: Vec<std::path::PathBuf> = {
                    let mut sets = st.watch_sets.lock();
                    sets.remove(window.label());
                    sets.values().flatten().cloned().collect()
                };
                let handle = window.app_handle().clone();
                let label = window.label().to_string();
                st.pools.background_io().spawn(move || {
                    st.watcher.set_dirs(all);
                    commands::hand_over_jobs(&handle, &st, &label);
                });
            }
            #[cfg(desktop)]
            if matches!(event, tauri::WindowEvent::Moved(_)) {
                merge::moved(window);
            }
            #[cfg(desktop)]
            if window.label() == "main" {
                let in_tray = window.state::<state::Shared>().in_tray.load(std::sync::atomic::Ordering::Relaxed);
                if matches!(event, tauri::WindowEvent::Focused(true)) {
                    if in_tray {
                        tray::exit_tray(window.app_handle());
                    } else {
                        webview_perf::wake_if_unloaded(window.app_handle(), "main");
                    }
                } else if matches!(event, tauri::WindowEvent::Resized(_)) && !in_tray && !window.is_minimized().unwrap_or(false) {
                    webview_perf::wake_if_unloaded(window.app_handle(), "main");
                }
            }
            #[cfg(desktop)]
            if window.label() == "main" && matches!(event, tauri::WindowEvent::Focused(_) | tauri::WindowEvent::Resized(_)) {
                let in_tray = window.state::<state::Shared>().in_tray.load(std::sync::atomic::Ordering::Relaxed);
                let visible_now = !in_tray && !window.is_minimized().unwrap_or(false) && window.is_visible().unwrap_or(true);
                fast_core::crashlog::set_visible(visible_now);
                commands::attention_changed_debounced(window.app_handle());
            }
            if let tauri::WindowEvent::CloseRequested { api, .. } = event {
                #[cfg(desktop)]
                {
                    let st = window.state::<state::Shared>().inner().clone();
                    let keep_bg = st.settings.read().performance.keep_running_in_background
                        && !st.explicit_quit.load(std::sync::atomic::Ordering::Relaxed);
                    if window.label() == "main" && keep_bg {
                        api.prevent_close();
                        tray::enter_tray(window.app_handle());
                        return;
                    }
                }
                let st = window.state::<state::Shared>().inner().clone();
                let pred_bytes = st.predictor.lock().save_bytes().ok();
                let sess = st.session.lock().clone();
                let size_bytes = st.folder_sizes.lock().take_save_bytes().ok().flatten();
                let stats_flush = st.folder_stats_cache.lock().take_dirty_for_disk();
                st.pools.background_io().spawn(move || {
                    if let Some(bytes) = pred_bytes {
                        let _ = fast_core::predict::Predictor::write_save_bytes(&st.paths.predictor, &bytes);
                    }
                    if let Some(bytes) = size_bytes {
                        let _ = fast_core::sizecache::SizeCache::write_save_bytes(&st.paths.sizes, &bytes);
                    }
                    if let Some((dir, max_b, items)) = stats_flush {
                        let _ = fast_core::details::flush_stats_to_disk(&dir, max_b, &items);
                    }
                    let _ = sess.save(&st.paths.session);
                    fast_core::thumbs::flush_manifest_notes();
                });
                #[cfg(not(desktop))]
                let _ = api;
            }
        })
        .invoke_handler(tauri::generate_handler![
            commands::claim_job,
            tools::tool_run,
            tools::tool_cancel,
            tools::view_info,
            tools::view_read,
            tools::view_find,
            commands::thumbs_prewarm,
            commands::stat_many,
            commands::multi_selection_stats,
            commands::trash_list,
            commands::trash_restore,
            commands::trash_purge,
            commands::trash_empty,
            commands::rename_by_copy,
            commands::folder_fill,
            commands::run_program,
            tools::preview_external,
            tasks::tasks_list,
            tasks::tasks_save,
            tasks::tasks_delete,
            tasks::tasks_run,
            tasks::tasks_cancel,
            tasks::tasks_preview,
            tasks::tasks_history,
            tasks::tasks_stats,
            tasks::tasks_clear_history,
            tasks::tasks_export,
            tasks::tasks_import,
            tasks::autostart_get,
            tasks::autostart_set,
            commands::smartctl_installed,
            commands::install_smartmontools,
            commands::refresh_media_tools,
            commands::install_media_tool,
            commands::list_dir,
            commands::list_dir_cancel,
            smartclear::smart_clear_scan,
            smartclear::smart_clear_cancel,
            launch::take_launch,
            launch::default_fm_status,
            launch::default_fm_set,
            remote::remote_connect,
            remote::remote_disconnect,
            remote::remote_is_connected,
            remote::remote_mkdir,
            remote::remote_create_file,
            remote::remote_rename,
            remote::remote_copy_start,
            remote::archive_copy_start,
            remote::archive_paste_start,
            remote::archive_delete,
            remote::archive_rename,
            remote::archive_create,
            remote::archive_stage,
            remote::remote_stage_start,
            iconpacks::icon_packs_list,
            iconpacks::icon_pack_read,
            iconpacks::icon_pack_remove,
            iconpacks::icon_packs_clear,
            iconpacks::icon_pack_preview,
            iconpacks::icon_packs_search,
            iconpacks::icon_pack_install,
            remote::remote_remove_start,
            remote::servers_list,
            remote::servers_save,
            remote::servers_rename,
            remote::servers_remove,
            remote::servers_forget_host,
            remote::ssh_credentials_status,
            remote::ssh_credentials_lookup,
            remote::ssh_credentials_clear,
            commands::prefetch,
            commands::record_visit,
            commands::predict_for_folder,
            commands::access_profile,
            commands::frequent_folders,
            commands::list_fonts,
            commands::frequent_seed,
            commands::frequent_forget,
            commands::get_details,
            commands::get_permissions,
            commands::set_permissions,
            commands::set_file_attributes,
            commands::folder_stats,
            commands::open_window,
            commands::drop_tab,
            commands::tab_hover,
            merge::merge_offer,
            merge::merge_cancel,
            merge::merge_done,
            native_dnd::clipboard_set_files,
            native_dnd::clipboard_get_files,
            native_dnd::clipboard_get,
            native_dnd::clipboard_clear,
            native_dnd::clipboard_stage_virtual,
            native_dnd::drag_out,
            commands::share_start,
            commands::share_stop,
            commands::share_internet_available,
            commands::share_list,
            commands::system_report,
            commands::open_transfers_window,
            commands::open_terminal_window,
            commands::open_settings_window,
            commands::reattach,
            commands::resolve_path,
            commands::folder_sizes_start,
            commands::hash_file,
            commands::thumbnail,
            commands::thumbs_cancel_generation,
            commands::sniff_types,
            commands::read_for_view,
            commands::get_drives,
            commands::get_devices,
            commands::network_link,
            commands::network_status,
            commands::network_hint_set,
            commands::access_status,
            commands::access_open_pane,
            commands::access_reveal_app,
            commands::access_ask_folders,
            commands::access_reset_grant,
            commands::restart_app,
            commands::connect_device,
            commands::open_device_in_system,
            commands::known_folders,
            commands::index_status,
            commands::index_memory_estimate,
            commands::list_dir_frontier_warm,
            commands::folder_sizes_frontier_warm,
            commands::reindex,
            commands::search,
            commands::analysis_snapshot,
            commands::analyze_start,
            commands::analyze_cancel,
            commands::check_conflicts,
            commands::watch_dirs,
            commands::archive_start,
            commands::trash_paths,
            commands::restore_from_trash,
            commands::transfer_start,
            commands::transfer_control,
            commands::activity_log,
            commands::activity_clear,
            commands::activity_export,
            commands::activity_note,
            commands::transfer_adjust,
            commands::get_data_limits_status,
            commands::reset_data_limit_window,
            update::update_check,
            update::update_status,
            update::update_download,
            update::update_install,
            update::update_discard,
            update::update_install_manual,
            update::update_forget_failure,
            commands::transfer_force_stop,
            commands::transfer_resolve,
            commands::check_access,
            commands::elevated_start,
            remote::remote_is_text,
            remote::remote_open_vscode,
            #[cfg(desktop)]
            terminal::term_info,
            #[cfg(desktop)]
            terminal::term_list,
            #[cfg(desktop)]
            terminal::term_spawn,
            #[cfg(desktop)]
            terminal::term_attach,
            #[cfg(desktop)]
            terminal::term_input,
            #[cfg(desktop)]
            terminal::term_resize,
            #[cfg(desktop)]
            terminal::term_do,
            #[cfg(desktop)]
            terminal::term_popout,
            #[cfg(desktop)]
            terminal::term_open_url,
            #[cfg(desktop)]
            terminal::term_transcript,
            #[cfg(desktop)]
            terminal::term_sweep_transcripts,
            commands::delete_start,
            commands::delete_control,
            commands::show_properties,
            commands::open_os_properties,
            commands::history_info,
            commands::transfer_methods,
            commands::column_values,
            commands::clear_history,
            commands::rename_item,
            commands::rename_batch,
            commands::extract_video_frame,
            commands::create_item,
            commands::open_item,
            commands::open_choices,
            commands::default_app,
            commands::installed_apps,
            commands::open_with_app,
            commands::open_system_chooser,
            commands::open_terminal,
            commands::get_settings,
            commands::set_settings,
            commands::get_session,
            commands::save_session,
            commands::app_info,
            commands::cache_usage,
            commands::cache_usage_active,
            commands::network_map,
            commands::network_relogin,
            commands::shell_menu,
            commands::run_custom_action,
            commands::config_folder,
            commands::import_settings,
            commands::shell_invoke,
            commands::create_shortcut,
            commands::import_asset,
            commands::list_assets,
            commands::read_asset,
            commands::delete_asset,
            commands::network_disconnect,
            commands::drive_eject,
            commands::locks_list,
            commands::lock_add,
            commands::lock_unlock,
            commands::lock_remove,
            commands::lock_set_main,
            commands::locks_relock,
            commands::delete_guard_status,
            commands::delete_guard_set,
            commands::delete_guard_check,
            commands::resource_usage,
            commands::compact_memory,
            commands::webview_memory_hint,
            commands::open_metrics_window,
            metrics::metrics_set_active,
            metrics::metrics_reset,
            metrics::metrics_snapshot,
            metrics::metrics_collect_admin,
            metrics::metrics_save_file,
            commands::disk_smart_admin,
            commands::directory_storage_profile,
            commands::clear_cache,
            commands::clear_cache_for,
            crash::crash_previous,
            crash::crash_heartbeat,
            crash::crash_folder,
            crash::crash_open_folder,
            crash::crash_note,
            crash::crash_context,
            crash::crash_report,
            crash::crash_logs,
            crash::crash_log_read,
            crash::crash_preview,
            crash::crash_send,
            crash::crash_log_save,
            crash::crash_log_save_to,
            crash::crash_log_delete,
            crash::save_text_file,
            feedback::feature_request_status,
            feedback::feature_request_send,
        ])
        .build(tauri::generate_context!())
        .expect("error while building FAST File Explorer")
        .run(|app, event| {
            // Links only work while the app runs: end them (and any tunnel process) on the way out.
            // When background tray mode is opted in and not explicitly quit, stay alive in the tray;
            // otherwise shut down all background workers and flush pending caches cleanly.
            if let tauri::RunEvent::ExitRequested { api, .. } = &event {
                use tauri::Manager;
                if let Some(st) = app.try_state::<state::Shared>() {
                    #[cfg(desktop)]
                    let keep_bg = st.settings.read().performance.keep_running_in_background
                        && !st.explicit_quit.load(std::sync::atomic::Ordering::Relaxed);
                    #[cfg(not(desktop))]
                    let keep_bg = false;
                    if keep_bg {
                        api.prevent_exit();
                    } else {
                        st.shutdown.store(true, std::sync::atomic::Ordering::SeqCst);
                        st.index_wake.notify_all();
                        st.search_cancel.lock().store(true, std::sync::atomic::Ordering::SeqCst);
                        st.size_cancel.lock().store(true, std::sync::atomic::Ordering::SeqCst);
                        for cancel in st.analyses.lock().values() {
                            cancel.store(true, std::sync::atomic::Ordering::SeqCst);
                        }
                        fast_core::thumbs::flush_manifest_notes();
                        let (dir_opt, batch, max_bytes) = {
                            let mut fc = st.listings.lock();
                            if fc.disk_enabled {
                                (fc.disk_dir.clone(), fc.take_dirty(512), fc.disk_max_bytes)
                            } else {
                                (None, Vec::new(), 0)
                            }
                        };
                        if let Some(dir) = dir_opt {
                            if !batch.is_empty() {
                                let _ = fast_core::foldercache::flush_items_to_disk(&dir, &batch, max_bytes);
                            }
                        }
                        tasks::shutdown(app);
                        fast_core::crashlog::note("app closing");
                        fast_core::crashlog::clean_exit();
                    }
                } else {
                    tasks::shutdown(app);
                    fast_core::crashlog::note("app closing");
                    fast_core::crashlog::clean_exit();
                }
            }
            if let tauri::RunEvent::Exit = event {
                use tauri::Manager;
                if let Some(st) = app.try_state::<state::Shared>() {
                    st.shutdown.store(true, std::sync::atomic::Ordering::SeqCst);
                    st.index_wake.notify_all();
                    st.shares.stop_all();
                }
                fast_core::crashlog::note("app closing");
                fast_core::crashlog::clean_exit();
                tasks::shutdown(app);
                #[cfg(desktop)]
                terminal::on_exit(app);
            }
            // macOS: a folder or file handed to the app by the system (Open With,
            // the Dock, or another app revealing a file). iOS: a file sent with "Open in".
            #[cfg(any(target_os = "macos", target_os = "ios"))]
            if let tauri::RunEvent::Opened { urls } = &event {
                let found = urls
                    .iter()
                    .filter_map(|u| u.to_file_path().ok())
                    .filter_map(|p| fast_core::filemanager::launch_for(&p, false))
                    .collect();
                launch::deliver(app, fast_core::filemanager::merge(found));
            }
        });
}

/// Headless mode used for operations run through the OS's administrator
/// prompt: do one job and exit. Returns the process exit code.
pub fn run_helper(args: &[String]) -> i32 {
    // The terminal host (keeps the shells) and a window attached to one of them.
    #[cfg(desktop)]
    if let Some(i) = args.iter().position(|a| a == "--terminal-host") {
        return fast_core::terminal::host::serve(std::path::Path::new(args.get(i + 1).map(String::as_str).unwrap_or(".")));
    }
    #[cfg(desktop)]
    if let Some(i) = args.iter().position(|a| a == "--terminal-attach") {
        return match (args.get(i + 1), args.get(i + 2)) {
            (Some(dir), Some(sid)) => fast_core::terminal::attach::run(std::path::Path::new(dir), sid),
            _ => 2,
        };
    }
    // What the uninstaller runs: stop being the system's file manager.
    #[cfg(desktop)]
    if args.iter().any(|a| a == "--restore-file-manager") {
        return match fast_core::filemanager::restore_for("dev.envid.fastfileexplorer") {
            Ok(()) => 0,
            Err(_) => 1,
        };
    }
    if args.iter().any(|a| a == "--admin-metrics") {
        return metrics::admin_helper_main(args);
    }
    // An automated task that needs administrator rights.
    if args.iter().any(|a| a == "--run-task") {
        return fast_core::tasks::helper_main(args);
    }
    fast_core::ops::helper_main(args)
}

#[cfg(test)]
mod tests {
    #[test]
    fn windows_installer_template_skips_welcome_and_reinstall_prompts() {
        let conf = include_str!("../tauri.conf.json");
        assert!(conf.contains("\"template\": \"windows/installer.nsi\""));
        assert!(conf.contains("\"installerHooks\": \"windows/hooks.nsh\""));

        let nsi = include_str!("../windows/installer.nsi");
        assert!(!nsi.starts_with('\u{feff}'), "NSIS script must not have a UTF-8 BOM");
        assert!(nsi.contains("Win\\RestartManager.nsh"), "must include RestartManager for CheckIfAppIsRunning");
        assert!(nsi.contains("MUI_PAGE_DIRECTORY"), "must allow choosing directory");
        assert!(nsi.contains("MUI_PAGE_INSTFILES"), "must include install progress");
        assert!(nsi.contains("MUI_PAGE_FINISH"), "must include finish page to launch app");
        assert!(nsi.contains("RunMainBinary"), "finish page must allow opening the app");
        assert!(!nsi.contains("MUI_PAGE_WELCOME"), "streamlined installer must skip welcome page");
        assert!(!nsi.contains("PageReinstall"), "must skip Already Installed prompt");
        assert!(!nsi.contains("MUI_FINISHPAGE_NOAUTOCLOSE"), "must auto-advance to finish page");
    }
}
