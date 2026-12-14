//! Native WebView2 memory target and lifecycle suspension helpers.

use tauri::AppHandle;
#[cfg(target_os = "windows")]
use tauri::Manager;

/// Browser flags passed to WebView2 windows on Windows to reduce background overhead.
#[cfg(target_os = "windows")]
pub const BROWSER_ARGS: &str = "--disable-background-networking --disable-component-update --disable-features=msEdgeMouseGestureDefaultEnabled,Translate,OptimizationHints";

static BACKGROUND_UNLOADED: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

/// Disable built-in Edge/Chromium browser shortcut popups (F3 find bar, F7 caret browsing, Ctrl+P/S/U, F12, etc.).
pub fn disable_browser_accelerators(win: &tauri::WebviewWindow) {
    #[cfg(target_os = "windows")]
    {
        use webview2_com::Microsoft::Web::WebView2::Win32::ICoreWebView2Settings3;
        use windows_core::Interface;

        let _ = win.with_webview(|wv| unsafe {
            if let Ok(core) = wv.controller().CoreWebView2() {
                if let Ok(settings) = core.Settings() {
                    if let Ok(s3) = settings.cast::<ICoreWebView2Settings3>() {
                        let _ = s3.SetAreBrowserAcceleratorKeysEnabled(false);
                    }
                }
            }
        });
    }
    #[cfg(not(target_os = "windows"))]
    let _ = win;
}

/// Hint the embedded webview to lower or restore its working-set / GPU / V8 memory target.
pub fn set_memory_target(app: &AppHandle, low: bool) {
    if low {
        BACKGROUND_UNLOADED.store(true, std::sync::atomic::Ordering::Release);
    }
    #[cfg(target_os = "windows")]
    {
        use webview2_com::Microsoft::Web::WebView2::Win32::{
            ICoreWebView2_19, COREWEBVIEW2_MEMORY_USAGE_TARGET_LEVEL_LOW,
            COREWEBVIEW2_MEMORY_USAGE_TARGET_LEVEL_NORMAL,
        };
        use windows_core::Interface;

        let level = if low {
            COREWEBVIEW2_MEMORY_USAGE_TARGET_LEVEL_LOW
        } else {
            COREWEBVIEW2_MEMORY_USAGE_TARGET_LEVEL_NORMAL
        };
        for w in app.webview_windows().values() {
            let _ = w.with_webview(move |wv| unsafe {
                if let Ok(core) = wv.controller().CoreWebView2() {
                    if let Ok(wv19) = core.cast::<ICoreWebView2_19>() {
                        let _ = wv19.SetMemoryUsageTargetLevel(level);
                    }
                }
            });
        }
    }
    #[cfg(not(target_os = "windows"))]
    let _ = (app, low);
}

/// Wake and repaint the WebView2 window only if it was previously marked unloaded in background.
pub fn wake_if_unloaded(app: &AppHandle, label: &str) {
    if BACKGROUND_UNLOADED.swap(false, std::sync::atomic::Ordering::AcqRel) {
        set_window_suspended(app, label, false);
    }
}

/// Ensure a WebView2 window's DirectComposition visual tree is active and repainted on restore.
///
/// We intentionally never call `ctrl.SetIsVisible(false)` or `wv3.TrySuspend` when going into
/// the background: Windows DWM already throttles occluded/minimized HWNDs, and calling
/// `SetIsVisible(false)` + `TrySuspend` can discard the root WebView2 DirectComposition surface
/// so only child GPU layers (like the virtualized file list) paint upon restore. Keeping
/// `SetMemoryUsageTargetLevel(LOW)` handles background RAM reduction safely.
pub fn set_window_suspended(app: &AppHandle, label: &str, suspend: bool) {
    if suspend {
        BACKGROUND_UNLOADED.store(true, std::sync::atomic::Ordering::Release);
        return;
    }
    BACKGROUND_UNLOADED.store(false, std::sync::atomic::Ordering::Release);
    #[cfg(target_os = "windows")]
    {
        use webview2_com::Microsoft::Web::WebView2::Win32::ICoreWebView2_3;
        use windows_core::Interface;

        let Some(w) = app.get_webview_window(label) else {
            return;
        };
        let _ = w.with_webview(move |wv| unsafe {
            let ctrl = wv.controller();
            if let Ok(core) = ctrl.CoreWebView2() {
                if let Ok(wv3) = core.cast::<ICoreWebView2_3>() {
                    let _ = wv3.Resume();
                }
            }
            let _ = ctrl.SetIsVisible(true);
            let mut bounds = std::mem::zeroed();
            if ctrl.Bounds(&mut bounds).is_ok() {
                let _ = ctrl.SetBounds(bounds);
            }
            let _ = ctrl.NotifyParentWindowPositionChanged();
        });
    }
    #[cfg(not(target_os = "windows"))]
    let _ = (app, label, suspend);
}

/// Suspend the embedded WebView2 cleanly while hidden in the system tray (`SW_HIDE`):
/// lowers Chromium/V8 memory target, hides the DirectComposition visual host, and calls
/// `ICoreWebView2_3::TrySuspend` so Chromium JS timers, GPU compositing, and network tasks halt (~0% CPU).
pub fn hibernate_for_tray(app: &AppHandle, label: &str) {
    BACKGROUND_UNLOADED.store(true, std::sync::atomic::Ordering::Release);
    set_memory_target(app, true);
    #[cfg(target_os = "windows")]
    {
        use webview2_com::Microsoft::Web::WebView2::Win32::ICoreWebView2_3;
        use windows_core::Interface;

        let Some(w) = app.get_webview_window(label) else {
            return;
        };
        let _ = w.with_webview(|wv| unsafe {
            let ctrl = wv.controller();
            let _ = ctrl.SetIsVisible(false);
            if let Ok(core) = ctrl.CoreWebView2() {
                if let Ok(wv3) = core.cast::<ICoreWebView2_3>() {
                    let _ = wv3.TrySuspend(None);
                }
            }
        });
    }
    #[cfg(not(target_os = "windows"))]
    let _ = label;
}

/// Wake a hibernated tray WebView2 back to interactive rendering (`Resume` + visible + normal memory target).
pub fn wake_from_tray(app: &AppHandle, label: &str) {
    set_window_suspended(app, label, false);
    set_memory_target(app, false);
}

#[cfg(test)]
mod tests {
    use super::BACKGROUND_UNLOADED;
    use std::sync::atomic::Ordering;

    #[test]
    fn background_unloaded_flag_tracks_unload_and_clears_on_wake() {
        BACKGROUND_UNLOADED.store(false, Ordering::Release);
        assert!(!BACKGROUND_UNLOADED.swap(false, Ordering::AcqRel));
        BACKGROUND_UNLOADED.store(true, Ordering::Release);
        assert!(BACKGROUND_UNLOADED.swap(false, Ordering::AcqRel));
        assert!(!BACKGROUND_UNLOADED.load(Ordering::Acquire));
    }
}
