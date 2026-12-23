use super::*;

/// The remembered choices are one set for the whole program: tests that change them take turns.
static TURN: std::sync::Mutex<()> = std::sync::Mutex::new(());

fn packets(stride: usize, first: usize, n: usize) -> Vec<u8> {
    let mut v = vec![0u8; first + stride * n];
    for i in 0..n {
        v[first + i * stride] = 0x47;
    }
    v
}

#[test]
fn transport_streams_are_told_from_text() {
    assert!(looks_like_mpeg_ts(&packets(188, 0, 5)));
    assert!(looks_like_mpeg_ts(&packets(192, 4, 5)));
    assert!(!looks_like_mpeg_ts(b"export const x: number = 1;\n"));
    assert!(!looks_like_mpeg_ts(b""));
    // One sync byte by chance, or a text that starts with the letter G, is not a stream.
    assert!(!looks_like_mpeg_ts(&packets(188, 0, 1)));
    let mut text = vec![b' '; 1024];
    text[0] = b'G';
    assert!(!looks_like_mpeg_ts(&text));
}

#[test]
fn only_a_ts_file_with_a_stream_in_it_is_video() {
    let dir = tempfile::tempdir().unwrap();
    let video = dir.path().join("clip.ts");
    std::fs::write(&video, packets(188, 0, 8)).unwrap();
    let code = dir.path().join("app.ts");
    std::fs::write(&code, "export const x = 1;\n").unwrap();
    let other = dir.path().join("clip.bin");
    std::fs::write(&other, packets(188, 0, 8)).unwrap();
    assert_eq!(content_kind(&video), Some("video"));
    assert_eq!(content_kind(&code), None);
    assert_eq!(content_kind(&other), None, "only the extensions that mean two things are looked into");
    assert_eq!(open_key(&video), ".ts+video");
    assert_eq!(open_key(&code), ".ts");
    assert_eq!(open_key(&dir.path().join("missing.ts")), ".ts");
}

#[test]
fn a_choice_for_always_is_kept_per_kind_and_survives_a_restart() {
    let _turn = TURN.lock().unwrap_or_else(|e| e.into_inner());
    let dir = tempfile::tempdir().unwrap();
    let file = dir.path().join("open-with.json");
    load_app_defaults(&file);
    set_app_default(".ts+video", "/usr/bin/vlc");
    assert_eq!(app_default_for(".ts+video").as_deref(), Some("/usr/bin/vlc"));
    assert_eq!(app_default_for(".ts"), None, "TypeScript is not affected");
    load_app_defaults(&file);
    assert_eq!(app_default_for(".ts+video").as_deref(), Some("/usr/bin/vlc"));
    load_app_defaults(&dir.path().join("nothing.json"));
    assert_eq!(app_default_for(".ts+video"), None);
}

#[test]
fn what_is_chosen_with_always_is_what_the_file_opens_with() {
    let _turn = TURN.lock().unwrap_or_else(|e| e.into_inner());
    let dir = tempfile::tempdir().unwrap();
    load_app_defaults(&dir.path().join("open-with.json"));
    let video = dir.path().join("clip.ts");
    std::fs::write(&video, packets(188, 0, 8)).unwrap();
    let code = dir.path().join("app.ts");
    std::fs::write(&code, "let a = 1;\n").unwrap();
    let program = std::env::current_exe().unwrap();
    set_app_default(&open_key(&video), &program.to_string_lossy());
    forget_openers();
    let shown = default_opener(&video, false);
    assert_eq!(shown.kind, "app");
    assert_eq!(shown.id, program.to_string_lossy());
    assert_ne!(default_opener(&code, false).id, program.to_string_lossy(), "the other kind of .ts keeps its own program");
    load_app_defaults(&dir.path().join("reset.json"));
    forget_openers();
}

#[test]
fn single_type_and_disambiguated_extensions_keep_independent_defaults() {
    let _turn = TURN.lock().unwrap_or_else(|e| e.into_inner());
    let dir = tempfile::tempdir().unwrap();
    load_app_defaults(&dir.path().join("open-with.json"));

    let yml1 = dir.path().join("config.yml");
    let yml2 = dir.path().join("other.yml");
    std::fs::write(&yml1, "key: val\n").unwrap();
    std::fs::write(&yml2, "name: app\n").unwrap();

    let ts_code_1 = dir.path().join("a.ts");
    let ts_code_2 = dir.path().join("b.ts");
    let ts_video_1 = dir.path().join("media1.ts");
    let ts_video_2 = dir.path().join("media2.ts");
    let mts_video = dir.path().join("cam.mts");
    std::fs::write(&ts_code_1, "export const a = 1;\n").unwrap();
    std::fs::write(&ts_code_2, "export const b = 2;\n").unwrap();
    std::fs::write(&ts_video_1, packets(188, 0, 8)).unwrap();
    std::fs::write(&ts_video_2, packets(188, 0, 8)).unwrap();
    std::fs::write(&mts_video, packets(192, 4, 8)).unwrap();

    assert_eq!(open_key(&yml1), ".yml");
    assert_eq!(open_key(&yml2), ".yml");
    assert_eq!(open_key(&ts_code_1), ".ts");
    assert_eq!(open_key(&ts_code_2), ".ts");
    assert_eq!(open_key(&ts_video_1), ".ts+video");
    assert_eq!(open_key(&ts_video_2), ".ts+video");
    assert_eq!(open_key(&mts_video), ".mts+video");

    let exe = std::env::current_exe().unwrap();
    let exe_s = exe.to_string_lossy().into_owned();
    set_app_default(&open_key(&yml1), &exe_s);
    set_app_default(&open_key(&ts_code_1), &exe_s);
    forget_openers();

    assert_eq!(default_opener(&yml2, false).id, exe_s, "all .yml files share the remembered app");
    assert_eq!(default_opener(&ts_code_2, false).id, exe_s, "all TypeScript .ts files share the remembered app");
    assert_ne!(default_opener(&ts_video_1, false).id, exe_s, "media .ts does not inherit the TypeScript .ts app");
    assert_ne!(default_opener(&ts_video_2, false).id, exe_s);

    let c_code = choices(&ts_code_2);
    assert_eq!(c_code.content_kind, None);
    assert_eq!(c_code.default.as_ref().map(|a| a.id.as_str()), Some(exe_s.as_str()));

    let c_video = choices(&ts_video_1);
    assert_eq!(c_video.content_kind.as_deref(), Some("video"));

    load_app_defaults(&dir.path().join("reset.json"));
    forget_openers();
}

#[test]
fn extensionless_and_app_media_defaults_persist_and_survive_reload() {
    let _turn = TURN.lock().unwrap_or_else(|e| e.into_inner());
    let dir = tempfile::tempdir().unwrap();
    let file = dir.path().join("open-with.json");
    load_app_defaults(&file);

    let dockerfile = dir.path().join("Dockerfile");
    std::fs::write(&dockerfile, "FROM debian:bookworm\n").unwrap();
    assert_eq!(open_key(&dockerfile), "n:dockerfile");

    let yml = dir.path().join("docker-compose.yml");
    std::fs::write(&yml, "services: {}\n").unwrap();

    let exe = std::env::current_exe().unwrap();
    let exe_s = exe.to_string_lossy().into_owned();
    bind_app_defaults(&dockerfile, &exe_s);
    bind_app_defaults(&yml, &exe_s);
    forget_openers();

    assert_eq!(app_default_for("n:dockerfile").as_deref(), Some(exe_s.as_str()));
    assert_eq!(default_opener(&dockerfile, false).id, exe_s);
    assert_eq!(app_default_for(".yml").as_deref(), Some(exe_s.as_str()));

    // Reload from disk and verify both extensionless and extension defaults persist.
    load_app_defaults(&file);
    assert_eq!(app_default_for("n:dockerfile").as_deref(), Some(exe_s.as_str()));
    assert_eq!(app_default_for(".yml").as_deref(), Some(exe_s.as_str()));

    load_app_defaults(&dir.path().join("reset.json"));
    forget_openers();
}

#[test]
fn clear_cache_clears_openers_and_system_apps() {
    *system_apps_cache().lock().unwrap() = Some((std::time::Instant::now(), Vec::new()));
    memory().lock().unwrap().insert("test.ext".into(), (std::time::Instant::now(), Opener::of("ok", "", ""), String::new()));
    #[cfg(windows)]
    {
        platform::clear_icon_cache();
    }
    clear_cache();
    assert!(system_apps_cache().lock().unwrap().is_none());
    assert!(memory().lock().unwrap().is_empty());
}
