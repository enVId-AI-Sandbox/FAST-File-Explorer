use super::*;

fn r(x: f64, y: f64, w: f64, h: f64) -> Rect {
    Rect { x, y, w, h }
}

#[test]
fn the_window_underneath_is_found_but_never_the_dragged_one() {
    let windows = vec![("window-2".to_string(), r(100.0, 100.0, 800.0, 600.0)), ("main".to_string(), r(0.0, 0.0, 1000.0, 700.0))];
    assert_eq!(window_under(150.0, 120.0, &windows, "window-2"), Some("main".into()));
    assert_eq!(window_under(150.0, 120.0, &windows, "main"), Some("window-2".into()));
    assert_eq!(window_under(1500.0, 120.0, &windows, "window-2"), None);
    assert_eq!(window_under(50.0, 50.0, &windows, "window-2"), Some("main".into()));
    assert_eq!(window_under(50.0, 50.0, &windows[..1], "window-2"), None);
}

#[test]
fn a_window_is_only_held_by_its_top_strip() {
    let w = r(100.0, 100.0, 800.0, 600.0);
    assert!(on_title_strip(300.0, 130.0, &w, 90.0));
    assert!(!on_title_strip(300.0, 400.0, &w, 90.0));
    assert!(!on_title_strip(50.0, 130.0, &w, 90.0));
}

#[test]
fn only_folder_windows_take_part() {
    assert!(is_folder_window("main") && is_folder_window("window-3"));
    assert!(!is_folder_window("settings") && !is_folder_window("transfers"));
}
