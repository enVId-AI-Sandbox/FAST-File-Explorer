//! The system clipboard and drag-out, so files move between this app and
//! others (Explorer, Finder, Files, mail, chat, editors) like they do between
//! any two file managers.
//!
//! * Copy and Cut put real file references on the system clipboard (on Windows
//!   a file drop list, on macOS file URLs, on Linux a URI list), so Paste in
//!   another program works, and files copied elsewhere can be pasted here.
//! * Dragging items out of the window starts the operating system's own drag,
//!   carrying the files, so another program receives them as if dropped from a
//!   file manager.
//!
//! Neither is available on phones, where these commands report that.

use crate::commands::CmdResult;
use crate::state::Shared;
use serde::Serialize;
use tauri::State;

/// What another program put on the clipboard, as far as files go.
#[derive(Serialize, Default, Debug)]
#[serde(rename_all = "camelCase")]
pub struct ClipFiles {
    pub paths: Vec<String>,
    /// The other program cut them (paste means move).
    pub cut: bool,
    /// The files exist only inside the other program; `clipboard_stage_virtual` saves them to real files.
    pub virtual_files: bool,
}

#[cfg(not(any(target_os = "android", target_os = "ios")))]
mod imp {
    use super::CmdResult;
    use clipboard_rs::{Clipboard, ClipboardContext};

    pub fn set_files(paths: Vec<String>) -> CmdResult<()> {
        let ctx = ClipboardContext::new().map_err(|e| e.to_string())?;
        ctx.set_files(paths).map_err(|e| e.to_string())
    }

    pub fn get_files() -> CmdResult<Vec<String>> {
        let ctx = ClipboardContext::new().map_err(|e| e.to_string())?;
        Ok(clean_paths(ctx.get_files().unwrap_or_default()))
    }

    /// Everything the clipboard says about files: where they are, whether the other program
    /// cut them, and whether they exist only inside that program (a zip entry, a phone file).
    pub fn get_all() -> CmdResult<super::ClipFiles> {
        let ctx = ClipboardContext::new().map_err(|e| e.to_string())?;
        let mut paths = clean_paths(ctx.get_files().unwrap_or_default());
        #[cfg_attr(not(any(target_os = "linux", windows)), allow(unused_mut))]
        let mut cut = false;
        // Linux file managers: GNOME's own list says copy or cut; KDE marks a cut separately.
        #[cfg(target_os = "linux")]
        {
            if let Ok(buf) = ctx.get_buffer("x-special/gnome-copied-files") {
                let (is_cut, uris) = parse_gnome_copied(&String::from_utf8_lossy(&buf));
                cut = is_cut;
                if paths.is_empty() {
                    paths = clean_paths(uris);
                }
            }
            if paths.is_empty() {
                if let Ok(buf) = ctx.get_buffer("text/uri-list") {
                    paths = clean_paths(parse_uri_list(&String::from_utf8_lossy(&buf)));
                }
            }
            if let Ok(buf) = ctx.get_buffer("application/x-kde-cutselection") {
                if buf.first() == Some(&b'1') {
                    cut = true;
                }
            }
        }
        // Windows: Explorer says what Cut and Copy meant in "Preferred DropEffect".
        #[cfg(windows)]
        {
            if let Ok(buf) = ctx.get_buffer("Preferred DropEffect") {
                if buf.len() >= 4 {
                    cut = is_move_effect(u32::from_le_bytes([buf[0], buf[1], buf[2], buf[3]]));
                }
            }
        }
        // "Copy as path" and some editors put plain paths on the clipboard as text.
        if paths.is_empty() {
            if let Ok(text) = ctx.get_text() {
                paths = existing_paths_in_text(&text);
            }
        }
        let virtual_files = paths.is_empty() && fast_core::virtual_clip::has_virtual_files();
        Ok(super::ClipFiles { paths, cut, virtual_files })
    }

    pub fn clear() -> CmdResult<()> {
        let ctx = ClipboardContext::new().map_err(|e| e.to_string())?;
        ctx.clear().map_err(|e| e.to_string())
    }

    /// GNOME's `x-special/gnome-copied-files`: the first line is `copy` or `cut`, then one URI per line.
    #[cfg(any(target_os = "linux", test))]
    pub fn parse_gnome_copied(text: &str) -> (bool, Vec<String>) {
        let mut lines = text.lines();
        let first = lines.next().unwrap_or("").trim().to_lowercase();
        let (cut, rest): (bool, Vec<String>) = match first.as_str() {
            "cut" => (true, lines.map(String::from).collect()),
            "copy" => (false, lines.map(String::from).collect()),
            // No verb: the first line was already a URI.
            _ => (false, text.lines().map(String::from).collect()),
        };
        (cut, rest.into_iter().filter(|l| !l.trim().is_empty()).collect())
    }

    /// `text/uri-list`: one URI per line, `#` starts a comment.
    #[cfg(any(target_os = "linux", test))]
    pub fn parse_uri_list(text: &str) -> Vec<String> {
        text.lines().map(str::trim).filter(|l| !l.is_empty() && !l.starts_with('#')).map(String::from).collect()
    }

    /// Lines of text that name files or folders that exist (quotes around them are removed).
    pub fn existing_paths_in_text(text: &str) -> Vec<String> {
        let lines: Vec<&str> = text.lines().map(|l| l.trim().trim_matches('"')).filter(|l| !l.is_empty()).collect();
        if lines.is_empty() || lines.len() > 500 {
            return Vec::new();
        }
        let paths = clean_paths(lines.iter().map(|l| l.to_string()).collect());
        // Text that merely contains one path-like line among others is just text.
        if paths.len() == lines.len() && paths.iter().all(|p| std::path::Path::new(p).exists()) {
            paths
        } else {
            Vec::new()
        }
    }

    /// Explorer's Preferred DropEffect: move without copy means Cut.
    #[cfg_attr(not(windows), allow(dead_code))]
    pub fn is_move_effect(effect: u32) -> bool {
        effect & 2 != 0 && effect & 1 == 0
    }

    /// Clipboards hand back file references in several spellings (plain paths,
    /// `file:///…` URIs with percent-escapes). Turn them into absolute paths and
    /// drop anything else.
    pub fn clean_paths(raw: Vec<String>) -> Vec<String> {
        raw.into_iter()
            .filter_map(|r| {
                let r = r.trim().trim_end_matches('\0');
                let p = match r.strip_prefix("file://") {
                    Some(rest) => {
                        // file://host/path: only the local form (empty host) is a path here.
                        let rest = rest.strip_prefix("localhost").unwrap_or(rest);
                        let decoded = percent_decode(rest);
                        // file:///C:/dir on Windows has a leading slash before the drive letter.
                        if cfg!(windows) && decoded.len() > 2 && decoded.starts_with('/') && decoded.as_bytes()[2] == b':' {
                            decoded[1..].replace('/', "\\")
                        } else {
                            decoded
                        }
                    }
                    None => r.to_string(),
                };
                std::path::Path::new(&p).is_absolute().then_some(p)
            })
            .collect()
    }

    fn percent_decode(s: &str) -> String {
        let hex = |c: u8| match c {
            b'0'..=b'9' => Some(c - b'0'),
            b'a'..=b'f' => Some(c - b'a' + 10),
            b'A'..=b'F' => Some(c - b'A' + 10),
            _ => None,
        };
        let b = s.as_bytes();
        let mut out = Vec::with_capacity(b.len());
        let mut i = 0;
        while i < b.len() {
            if b[i] == b'%' && i + 2 < b.len() {
                if let (Some(hi), Some(lo)) = (hex(b[i + 1]), hex(b[i + 2])) {
                    out.push((hi << 4) | lo);
                    i += 3;
                    continue;
                }
            }
            out.push(b[i]);
            i += 1;
        }
        String::from_utf8_lossy(&out).into_owned()
    }

    /// The path the drag library will hand to the shell: it makes every path absolute and "real" first, which
    /// turns a mapped network drive (`U:\\folder`) into the share it points at (`\\\\server\\share\\folder`).
    #[cfg(windows)]
    fn as_the_library_sees_it(p: &std::path::Path) -> std::path::PathBuf {
        let real = std::fs::canonicalize(p).unwrap_or_else(|_| p.to_path_buf());
        let s = real.to_string_lossy().into_owned();
        if let Some(rest) = s.strip_prefix("\\\\?\\UNC\\") {
            return std::path::PathBuf::from(format!("\\\\{rest}"));
        }
        std::path::PathBuf::from(s.strip_prefix("\\\\?\\").unwrap_or(&s).to_string())
    }

    /// Windows builds the drag from `ILCreateFromPathW`, which answers null for a path the shell cannot
    /// resolve right now. The drag library passes that null on unchecked and the process dies inside the
    /// system, where nothing can catch it. Ask first, with the same path the library will use.
    #[cfg(windows)]
    fn shell_can_describe(p: &std::path::Path) -> bool {
        use std::os::windows::ffi::OsStrExt;
        #[link(name = "shell32")]
        extern "system" {
            fn ILCreateFromPathW(path: *const u16) -> *mut core::ffi::c_void;
            fn ILFree(pidl: *mut core::ffi::c_void);
        }
        let wide: Vec<u16> = p.as_os_str().encode_wide().chain(Some(0)).collect();
        let pidl = unsafe { ILCreateFromPathW(wide.as_ptr()) };
        if pidl.is_null() {
            return false;
        }
        unsafe { ILFree(pidl) };
        true
    }

    static DRAG_ACTIVE: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

    struct DragGuard;
    impl DragGuard {
        fn try_acquire() -> Option<Self> {
            use std::sync::atomic::Ordering;
            DRAG_ACTIVE
                .compare_exchange(false, true, Ordering::SeqCst, Ordering::SeqCst)
                .ok()
                .map(|_| Self)
        }
    }
    impl Drop for DragGuard {
        fn drop(&mut self) {
            DRAG_ACTIVE.store(false, std::sync::atomic::Ordering::SeqCst);
        }
    }

    #[cfg(windows)]
    fn mouse_button_down() -> bool {
        #[link(name = "user32")]
        unsafe extern "system" {
            fn GetAsyncKeyState(vkey: i32) -> i16;
        }
        unsafe { (GetAsyncKeyState(0x01) < 0) || (GetAsyncKeyState(0x02) < 0) }
    }

    /// Windows, for items on a network location: offer the system only the list of paths. The system's own data
    /// object looks the items up (a folder's whole contents, over the network) on the window's thread, which froze the
    /// app for as long as the share took to answer. The program receiving the drop reads the files itself.
    #[cfg(windows)]
    pub fn drag_paths_only(window: &tauri::WebviewWindow, paths: Vec<String>) -> CmdResult<()> {
        let Some(guard) = DragGuard::try_acquire() else {
            return Ok(());
        };
        let files: Vec<std::path::PathBuf> = paths.into_iter().map(std::path::PathBuf::from).filter(|p| p.is_absolute()).collect();
        if files.is_empty() {
            return Err("Nothing to drag".into());
        }
        if !mouse_button_down() {
            return Ok(());
        }
        fast_core::crashlog::note(&format!("drag out (list of paths only): {} item(s), first {}", files.len(), files[0].display()));
        let (tx, rx) = std::sync::mpsc::channel::<Result<(), String>>();
        window
            .run_on_main_thread(move || {
                let _guard = guard;
                if !mouse_button_down() {
                    let _ = tx.send(Ok(()));
                    return;
                }
                let outcome = std::panic::catch_unwind(std::panic::AssertUnwindSafe(move || fast_core::netdrag::drag_paths(files).map(|_| ())));
                let _ = tx.send(outcome.unwrap_or_else(|_| Err("The system could not start the drag".to_string())));
            })
            .map_err(|e| e.to_string())?;
        rx.recv().unwrap_or(Ok(()))
    }

    pub fn drag_out(window: &tauri::WebviewWindow, paths: Vec<String>) -> CmdResult<()> {
        let Some(guard) = DragGuard::try_acquire() else {
            return Ok(());
        };
        use std::path::PathBuf;
        // Avoid expensive per-file disk canonicalize/PIDL validation on the critical path before starting
        // the OS drag, so fast multi-file drags hand over before the user releases the mouse button.
        let files: Vec<PathBuf> = paths.into_iter().map(PathBuf::from).filter(|p| p.is_absolute()).collect();
        if files.is_empty() {
            return Err("Nothing to drag".into());
        }
        #[cfg(windows)]
        if !mouse_button_down() {
            return Ok(());
        }
        fast_core::crashlog::note(&format!("drag out: {} item(s), first {}", files.len(), files[0].display()));
        #[cfg(windows)]
        let valid_files: Vec<PathBuf> = if files.len() <= 8 {
            files
                .iter()
                .filter_map(|f| {
                    let seen = as_the_library_sees_it(f);
                    if shell_can_describe(&seen) {
                        Some(seen)
                    } else {
                        fast_core::crashlog::note(&format!("drag out skipping unresolvable item: {}", seen.display()));
                        None
                    }
                })
                .collect()
        } else {
            files.clone()
        };
        #[cfg(windows)]
        let files = if valid_files.is_empty() { files } else { valid_files };
        let (tx, rx) = std::sync::mpsc::channel::<Result<(), String>>();
        let win = window.clone();
        window
            .run_on_main_thread(move || {
                let _guard = guard;
                #[cfg(windows)]
                if !mouse_button_down() {
                    let _ = tx.send(Ok(()));
                    return;
                }
                // A panic here would take the whole window down; report it as an error instead.
                let outcome = std::panic::catch_unwind(std::panic::AssertUnwindSafe(move || {
                    #[cfg(target_os = "macos")]
                    {
                        macos_drag_out(&win, &files, include_bytes!("../icons/32x32.png"))
                    }
                    #[cfg(not(target_os = "macos"))]
                    {
                        let icon = drag::Image::Raw(include_bytes!("../icons/32x32.png").to_vec());
                        let item = drag::DragItem::Files(files.clone());
                        #[cfg(target_os = "linux")]
                        let result = match win.gtk_window() {
                            Ok(gtk) => drag::start_drag(&gtk, item, icon, |_, _| {}, drag::Options::default()).map_err(|e| e.to_string()),
                            Err(e) => Err(e.to_string()),
                        };
                        #[cfg(target_os = "windows")]
                        let result = drag::start_drag(&win, item, icon, |_, _| {}, drag::Options::default())
                            .map_err(|e| e.to_string())
                            .or_else(|_| fast_core::netdrag::drag_paths(files).map(|_| ()));
                        #[cfg(all(not(target_os = "linux"), not(target_os = "windows")))]
                        let result = drag::start_drag(&win, item, icon, |_, _| {}, drag::Options::default()).map_err(|e| e.to_string());
                        result
                    }
                }));
                let _ = tx.send(outcome.unwrap_or_else(|_| Err("The system could not start the drag for this file".to_string())));
            })
            .map_err(|e| e.to_string())?;
        rx.recv().unwrap_or(Ok(()))
    }

    #[cfg(target_os = "macos")]
    fn macos_drag_out(win: &tauri::WebviewWindow, files: &[std::path::PathBuf], icon_bytes: &[u8]) -> CmdResult<()> {
        use std::cell::RefCell;

        use objc2::{
            define_class, msg_send,
            rc::Retained,
            runtime::{NSObject, NSObjectProtocol, ProtocolObject},
            AnyThread, MainThreadMarker, MainThreadOnly,
        };
        use objc2_app_kit::{
            NSApp, NSDragOperation, NSDraggingContext, NSDraggingItem, NSDraggingSession,
            NSDraggingSource, NSEvent, NSEventModifierFlags, NSEventType, NSImage, NSView,
        };
        use objc2_foundation::{
            NSData, NSMutableArray, NSPoint, NSProcessInfo, NSRect, NSSize, NSString, NSURL,
        };

        thread_local! {
            // Keep the Objective-C NSDraggingSource retained until AppKit ends the dragging session.
            static ACTIVE_SOURCE: RefCell<Option<Retained<MacDragSource>>> = const { RefCell::new(None) };
        }

        struct MacDragSourceIvars;

        define_class!(
            #[unsafe(super(NSObject))]
            #[thread_kind = MainThreadOnly]
            #[name = "FastExplorerDragSource"]
            #[ivars = MacDragSourceIvars]
            struct MacDragSource;

            unsafe impl NSObjectProtocol for MacDragSource {}

            unsafe impl NSDraggingSource for MacDragSource {
                #[unsafe(method(draggingSession:sourceOperationMaskForDraggingContext:))]
                unsafe fn dragging_session_mask(
                    &self,
                    session: &NSDraggingSession,
                    _context: NSDraggingContext,
                ) -> NSDragOperation {
                    session.setAnimatesToStartingPositionsOnCancelOrFail(false);
                    NSDragOperation::Copy.union(NSDragOperation::Move)
                }

                #[unsafe(method(draggingSession:endedAtPoint:operation:))]
                unsafe fn dragging_session_ended(
                    &self,
                    _session: &NSDraggingSession,
                    _ended_at_point: NSPoint,
                    _operation: NSDragOperation,
                ) {
                    ACTIVE_SOURCE.with(|slot| {
                        let mut slot = slot.borrow_mut();
                        if slot.as_ref().is_some_and(|cur| std::ptr::eq(&**cur, self)) {
                            *slot = None;
                        }
                    });
                }
            }
        );

        impl MacDragSource {
            fn new(mtm: MainThreadMarker) -> Retained<Self> {
                let this = Self::alloc(mtm).set_ivars(MacDragSourceIvars);
                unsafe { msg_send![super(this), init] }
            }
        }

        let ptr = win.ns_view().map_err(|e| e.to_string())?;
        if ptr.is_null() {
            return Err("Missing macOS view handle".into());
        }

        unsafe {
            let mtm = MainThreadMarker::new_unchecked();
            let ns_view = &*(ptr as *const NSView);
            let window = ns_view.window().ok_or_else(|| "Missing macOS window".to_string())?;
            let content_view = window.contentView().ok_or_else(|| "Missing macOS contentView".to_string())?;
            let current_position: NSPoint = window.mouseLocationOutsideOfEventStream();

            let data = NSData::from_vec(icon_bytes.to_vec());
            let img = NSImage::initWithData(NSImage::alloc(), &data)
                .ok_or_else(|| "Failed to decode macOS drag icon".to_string())?;
            let image_size: NSSize = img.size();
            let image_rect = NSRect::new(
                NSPoint::new(
                    current_position.x - image_size.width / 2.,
                    current_position.y - image_size.height / 2.,
                ),
                image_size,
            );

            let dragging_items = NSMutableArray::new();
            for path in files {
                // Pass path.is_dir() accurately so Finder accepts dropped folders.
                let nsurl = NSURL::fileURLWithPath_isDirectory(
                    &NSString::from_str(&path.display().to_string()),
                    path.is_dir(),
                );
                let item = NSDraggingItem::initWithPasteboardWriter(
                    NSDraggingItem::alloc(),
                    &ProtocolObject::from_retained(nsurl),
                );
                item.setDraggingFrame_contents(image_rect, Some(&*img));
                dragging_items.addObject(&*item);
            }

            // Inside run_on_main_thread (GCD), NSApp.currentEvent() is usually nil; systemUptime matches the event clock so CoreDrag does not cancel timestamp 0.
            let timestamp = NSApp(mtm)
                .currentEvent()
                .map(|e| e.timestamp())
                .unwrap_or_else(|| NSProcessInfo::processInfo().systemUptime());
            let drag_event = NSEvent::mouseEventWithType_location_modifierFlags_timestamp_windowNumber_context_eventNumber_clickCount_pressure(
                NSEventType::LeftMouseDragged,
                current_position,
                NSEventModifierFlags::empty(),
                timestamp,
                window.windowNumber(),
                None,
                0,
                1,
                1.0,
            )
            .ok_or_else(|| "Failed to construct macOS drag event".to_string())?;

            let source = MacDragSource::new(mtm);
            ACTIVE_SOURCE.with(|slot| {
                *slot.borrow_mut() = Some(source.clone());
            });
            let _ = content_view.beginDraggingSessionWithItems_event_source(
                &dragging_items,
                &drag_event,
                &ProtocolObject::<dyn NSDraggingSource>::from_retained(source),
            );
            Ok(())
        }
    }

    #[cfg(test)]
    mod dnd_tests {
        use super::percent_decode;

        #[test]
        fn percent_decode_handles_stray_percent_before_multibyte_utf8() {
            assert_eq!(percent_decode("%C3%A9"), "é");
            assert_eq!(percent_decode("foo%🦀bar"), "foo%🦀bar");
            assert_eq!(percent_decode("%ZZ%20ok"), "%ZZ ok");
        }
    }
}

#[cfg(any(target_os = "android", target_os = "ios"))]
mod imp {
    use super::CmdResult;
    pub fn set_files(_: Vec<String>) -> CmdResult<()> {
        Err("Copying files to other apps is not available on this device.".into())
    }
    pub fn get_files() -> CmdResult<Vec<String>> {
        Ok(Vec::new())
    }
    pub fn get_all() -> CmdResult<super::ClipFiles> {
        Ok(super::ClipFiles::default())
    }
    pub fn clear() -> CmdResult<()> {
        Ok(())
    }
    pub fn drag_out(_: &tauri::WebviewWindow, _: Vec<String>) -> CmdResult<()> {
        Err("Dragging files to other apps is not available on this device.".into())
    }
}

#[cfg(all(test, not(any(target_os = "android", target_os = "ios"))))]
mod tests {
    use super::imp::clean_paths;

    #[test]
    fn clipboard_paths_are_normalised() {
        let out = clean_paths(vec!["file:///tmp/a%20b.txt".into(), "/tmp/c.txt".into(), "relative.txt".into(), "file://localhost/tmp/d".into()]);
        if cfg!(windows) {
            return;
        }
        assert_eq!(out, ["/tmp/a b.txt", "/tmp/c.txt", "/tmp/d"]);
    }

    #[test]
    fn gnome_and_kde_lists_are_read() {
        use super::imp::{existing_paths_in_text, is_move_effect, parse_gnome_copied, parse_uri_list};
        assert_eq!(parse_gnome_copied("copy\nfile:///a%20b\nfile:///c\n"), (false, vec!["file:///a%20b".to_string(), "file:///c".to_string()]));
        assert_eq!(parse_gnome_copied("cut\nfile:///a"), (true, vec!["file:///a".to_string()]));
        assert_eq!(parse_gnome_copied("file:///a\nfile:///b"), (false, vec!["file:///a".to_string(), "file:///b".to_string()]));
        assert_eq!(parse_uri_list("# comment\r\nfile:///a\r\n\r\nfile:///b\r\n"), ["file:///a", "file:///b"]);
        assert!(is_move_effect(2));
        assert!(!is_move_effect(1));
        assert!(!is_move_effect(5), "Explorer's Copy sets copy and link");
        // Paths pasted as text only count when every line is a real file.
        let dir = std::env::temp_dir();
        let here = dir.to_string_lossy().into_owned();
        if !cfg!(windows) {
            assert_eq!(existing_paths_in_text(&format!("\"{here}\"\n")), std::slice::from_ref(&here));
            assert!(existing_paths_in_text(&format!("{here}\nthis is just a sentence")).is_empty());
            assert!(existing_paths_in_text("/definitely/not/here").is_empty());
            assert!(existing_paths_in_text("hello").is_empty());
        }
    }

    #[test]
    fn network_drag_detection_and_local_stage_passthrough_behave_safely() {
        use super::network::{is_network, stage};
        assert!(is_network(std::path::Path::new(r"\\fileserver\share\clip.mp4")));
        assert!(!is_network(std::path::Path::new(r"\\?\C:\Users\me\doc.txt")));

        let root = tempfile::tempdir().unwrap();
        let local_a = root.path().join("local_a.txt");
        std::fs::write(&local_a, b"ok").unwrap();
        let staged = stage(
            vec![local_a.to_string_lossy().into_owned()],
            root.path(),
            64,
        )
        .expect("local path staging must succeed without copying");
        assert_eq!(staged, vec![local_a.to_string_lossy().into_owned()]);
    }
}

/// Put these files on the system clipboard.
#[tauri::command]
pub async fn clipboard_set_files(paths: Vec<String>) -> CmdResult<()> {
    tauri::async_runtime::spawn_blocking(move || imp::set_files(paths)).await.map_err(|e| e.to_string())?
}

/// Files currently on the system clipboard (put there by any program), or none.
#[tauri::command]
pub async fn clipboard_get_files() -> CmdResult<Vec<String>> {
    tauri::async_runtime::spawn_blocking(imp::get_files).await.map_err(|e| e.to_string())?
}

/// Start the operating system's drag with these files, for dropping into another program.
#[tauri::command]
pub async fn drag_out(window: tauri::WebviewWindow, state: State<'_, Shared>, paths: Vec<String>) -> CmdResult<()> {
    // Files on a network location can be handled three ways (Settings > Advanced > Files and lists).
    #[cfg(not(any(target_os = "android", target_os = "ios")))]
    let (paths, is_direct_network) = {
        let (mode, mb) = {
            let s = state.settings.read();
            (
                s.advanced.get("drag.network").and_then(|v| v.as_str()).unwrap_or("direct").to_string(),
                s.advanced.get("drag.networkCopyMb").and_then(|v| v.as_u64()).unwrap_or(1024),
            )
        };
        let has_net = paths.iter().any(|p| network::is_network(std::path::Path::new(p)));
        if mode != "direct" && has_net {
            fast_core::crashlog::note(&format!("drag out: network item, mode {mode}"));
            if mode == "refuse" {
                return Err("Dragging files out of a network location is turned off (Settings > Advanced). Use Copy, then Paste in the other program.".into());
            }
            let root = state.paths.remote_tmp.clone();
            let staged = tauri::async_runtime::spawn_blocking(move || network::stage(paths, &root, mb)).await.map_err(|e| e.to_string())??;
            (staged, false)
        } else {
            (paths, has_net)
        }
    };
    #[cfg(any(target_os = "android", target_os = "ios"))]
    let _ = &state;
    #[cfg(windows)]
    if is_direct_network {
        return tauri::async_runtime::spawn_blocking(move || imp::drag_paths_only(&window, paths))
            .await
            .map_err(|e| e.to_string())?;
    }
    #[cfg(not(any(windows, target_os = "android", target_os = "ios")))]
    let _ = is_direct_network;
    // Also use direct CF_HDROP fast path on Windows for multi-file drags (>8 items) to avoid shell PIDL stalls.
    #[cfg(windows)]
    if paths.len() > 8 {
        return tauri::async_runtime::spawn_blocking(move || imp::drag_paths_only(&window, paths))
            .await
            .map_err(|e| e.to_string())?;
    }
    tauri::async_runtime::spawn_blocking(move || imp::drag_out(&window, paths))
        .await
        .map_err(|e| e.to_string())?
}

/// Files on a network location, and copying them to this computer for a drag.
#[cfg(not(any(target_os = "android", target_os = "ios")))]
mod network {
    use super::CmdResult;
    use std::path::Path;

    pub fn is_network(p: &Path) -> bool {
        let s = p.to_string_lossy();
        if s.starts_with("\\\\") && !s.starts_with("\\\\?\\") {
            return true;
        }
        #[cfg(windows)]
        {
            use std::os::windows::ffi::OsStrExt;
            extern "system" {
                fn GetDriveTypeW(root: *const u16) -> u32;
            }
            if let Some(d) = s.get(..2).filter(|d| d.ends_with(':')) {
                let root: Vec<u16> = std::ffi::OsStr::new(&format!("{d}\\")).encode_wide().chain(Some(0)).collect();
                // DRIVE_REMOTE
                return unsafe { GetDriveTypeW(root.as_ptr()) } == 4;
            }
        }
        false
    }

    fn copy_limited(from: &Path, to: &Path, total: &mut u64, entries: &mut usize, limit: u64) -> CmdResult<()> {
        const TOO_BIG: &str = "Too large to copy for a drag (see Settings > Advanced > Files and lists). Use Copy, then Paste in the other program.";
        *entries += 1;
        if *entries > 5000 {
            return Err(TOO_BIG.into());
        }
        let meta = std::fs::metadata(from).map_err(|e| format!("Could not read {}: {e}", from.display()))?;
        if meta.is_dir() {
            std::fs::create_dir_all(to).map_err(|e| e.to_string())?;
            for e in std::fs::read_dir(from).map_err(|e| format!("Could not read {}: {e}", from.display()))?.flatten() {
                copy_limited(&e.path(), &to.join(e.file_name()), total, entries, limit)?;
            }
        } else {
            *total += meta.len();
            if *total > limit {
                return Err(TOO_BIG.into());
            }
            std::fs::copy(from, to).map_err(|e| format!("Could not read {}: {e}", from.display()))?;
        }
        Ok(())
    }

    /// Local copies of the network items (others stay as they are), up to `mb` megabytes in all.
    pub fn stage(paths: Vec<String>, root: &Path, mb: u64) -> CmdResult<Vec<String>> {
        crate::remote::sweep_staging(root, "dragnet-", Some(std::time::Duration::from_secs(6 * 3600)));
        let stamp = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_millis()).unwrap_or(0);
        let dir = root.join(format!("dragnet-{stamp}"));
        std::fs::create_dir_all(&dir).map_err(|e| e.to_string())?;
        let (mut total, mut entries, limit) = (0u64, 0usize, mb.saturating_mul(1 << 20));
        let mut out = Vec::new();
        for p in paths {
            let path = Path::new(&p);
            if !is_network(path) {
                out.push(p);
                continue;
            }
            let name = path.file_name().ok_or("Bad file name")?;
            let to = dir.join(name);
            copy_limited(path, &to, &mut total, &mut entries, limit)?;
            out.push(to.to_string_lossy().into_owned());
        }
        Ok(out)
    }
}

/// Everything on the system clipboard that is about files.
#[tauri::command]
pub async fn clipboard_get() -> CmdResult<ClipFiles> {
    tauri::async_runtime::spawn_blocking(imp::get_all).await.map_err(|e| e.to_string())?
}

/// Empty the system clipboard (after something another program cut was moved here).
#[tauri::command]
pub async fn clipboard_clear() -> CmdResult<()> {
    tauri::async_runtime::spawn_blocking(imp::clear).await.map_err(|e| e.to_string())?
}

/// How long staged files are kept before a later paste may remove them.
const STAGING_KEEP: std::time::Duration = std::time::Duration::from_secs(6 * 3600);

/// Save files that another program copied from inside itself (a zip, a phone) as real files,
/// and return where. Earlier staged pastes are removed.
#[tauri::command]
pub async fn clipboard_stage_virtual(state: State<'_, Shared>) -> CmdResult<Vec<String>> {
    let root = state.paths.remote_tmp.clone();
    tauri::async_runtime::spawn_blocking(move || {
        // Older staged pastes go, but never one a copy may still be reading from: a second
        // paste while the first is running used to delete the first one's files from under it.
        crate::remote::sweep_staging(&root, "paste-", Some(STAGING_KEEP));
        let stamp = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_millis()).unwrap_or(0);
        let made = fast_core::virtual_clip::extract_virtual_files(&root.join(format!("paste-{stamp}"))).map_err(|e| e.to_string())?;
        Ok(made.into_iter().map(|p| p.to_string_lossy().into_owned()).collect())
    })
    .await
    .map_err(|e| e.to_string())?
}
