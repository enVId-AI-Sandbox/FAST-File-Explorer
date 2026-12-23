use super::*;

#[test]
fn splits_like_a_shell() {
    if cfg!(unix) {
        assert_eq!(split_command(r#"vlc --one "a b" c\ d 'e f'"#), vec!["vlc", "--one", "a b", "c d", "e f"]);
    }
    assert_eq!(split_command(r#""C:\Program Files\x.exe" %1"#), vec![r"C:\Program Files\x.exe", "%1"]);
    assert_eq!(split_command(""), Vec::<String>::new());
    assert_eq!(split_command(r#"a "" b"#), vec!["a", "", "b"]);
}

#[test]
fn only_a_program_that_is_really_gone_counts_as_missing() {
    assert!(names_missing_program(r#""C:\Definitely\Gone\player.exe" "%1""#));
    assert!(!names_missing_program("(value not set)"), "a Store app has no command to read");
    assert!(!names_missing_program(r#""%SystemRoot%\system32\mspaint.exe" "%1""#), "left to Windows");
    assert!(!names_missing_program(""));
    assert!(!names_missing_program("vlc.exe %1"), "found on PATH, not by this check");
}

#[test]
fn extension_is_lowercase_with_dot() {
    assert_eq!(extension_of(Path::new("/x/Photo.JPG")), ".jpg");
    assert_eq!(extension_of(Path::new("/x/Makefile")), "");
}

fn app(id: &str, name: &str) -> App {
    App { id: id.into(), name: name.into(), icon_url: None }
}

#[test]
fn picks_the_usual_program_for_a_file_type() {
    let choices = Choices {
        extension: ".png".into(),
        content_kind: None,
        default: None,
        suggested: vec![],
        others: vec![app("C:\\Tools\\7zFM.exe", "7zFM"), app("C:\\Adobe\\Acrobat.exe", "Acrobat"), app("C:\\g\\chrome.exe", "chrome"), app("C:\\x\\i_view64.exe", "i_view64")],
        general: vec![],
    };
    // An image viewer beats the browser, and archivers and PDF readers are not offered.
    assert_eq!(likely_app(&choices).map(|a| a.name), Some("i_view64".into()));
    let only_junk = Choices { extension: ".png".into(), content_kind: None, default: None, suggested: vec![], others: vec![app("a", "7zFM"), app("b", "Acrobat")], general: vec![] };
    assert_eq!(likely_app(&only_junk), None);
}

#[test]
fn raw_program_names_become_readable_and_helpers_go() {
    assert_eq!(friendly("devenv", r"C:\VS\devenv.exe"), Some("Visual Studio"));
    assert_eq!(friendly("msedge", r"C:\E\msedge.exe"), Some("Microsoft Edge"));
    assert_eq!(friendly("Visual Studio Code", r"C:\x\Code.exe"), None);
    for junk in ["IEDIAGCMD", "licensemanagershellext", "ShellMcpServers.Packaging", "UnifiedPluginInstallerAgent", "wabmig", "TabTip", "CNMNSST", "SCANUTILITY", "javaws", "Acrodist", "AcrobatInfo"] {
        assert!(is_helper(junk, &format!(r"C:\x\{junk}.exe")), "{junk}");
    }
    for fine in ["Visual Studio Code", "Notepad++", "VLC media player", "HandBrake", "Adobe Photoshop", "Windows Terminal"] {
        assert!(!is_helper(fine, &format!(r"C:\x\{fine}.exe")), "{fine}");
    }
}

#[test]
fn editors_and_terminals_are_picked_out_in_order() {
    let pool = vec![
        app(r"C:\x\vlc.exe", "VLC media player"),
        app(r"C:\s\cmd.exe", "Command Prompt"),
        app(r"C:\s\powershell.exe", "Windows PowerShell"),
        app(r"C:\s\notepad.exe", "Notepad"),
        app(r"C:\p\Code.exe", "Visual Studio Code"),
        app(r"C:\n\notepad++.exe", "Notepad++"),
        app(r"C:\v\vs_installer.exe", "Visual Studio Installer"),
    ];
    let names: Vec<String> = general_apps(&pool).into_iter().map(|a| a.name).collect();
    assert_eq!(names, ["Visual Studio Code", "Notepad++", "Notepad", "Windows PowerShell", "Command Prompt"]);
}

#[test]
fn the_installed_list_is_clean_and_has_each_program_once() {
    let list = tidy_list(vec![
        app(r"C:\a\Code.exe", "Visual Studio Code"),
        app(r"C:\A\code.exe", "code"),
        app(r"C:\b\devenv.exe", "devenv"),
        app(r"C:\c\setup.exe", "setup"),
        app(r"C:\d\vlc.exe", "VLC media player"),
    ]);
    let names: Vec<&str> = list.iter().map(|a| a.name.as_str()).collect();
    assert_eq!(names, ["Visual Studio", "Visual Studio Code", "VLC media player"]);
}

#[test]
fn reads_the_start_menu_script_output() {
    let json = "\u{feff}[{\"n\":\"Visual Studio Code\",\"p\":\"C:\\\\Code.exe\"},{\"n\":\"Uninstall X\",\"p\":\"C:\\\\u.exe\"},{\"n\":\"Docs\",\"p\":\"C:\\\\readme.txt\"}]";
    let apps = parse_start_menu(json);
    assert_eq!(apps.len(), 1);
    assert_eq!(apps[0].name, "Visual Studio Code");
    let one = parse_start_menu("{\"n\":\"HandBrake\",\"p\":\"C:\\\\hb.exe\"}");
    assert_eq!(one.len(), 1);
    assert!(parse_start_menu("").is_empty() && parse_start_menu("not json").is_empty() && parse_start_menu("[]").is_empty());
}

#[test]
fn keywords_match_whole_words() {
    assert!(name_matches("Visual Studio Code", "code"));
    assert!(name_matches("code.exe", "code"));
    assert!(!name_matches("Barcode Scanner", "code"));
    assert!(name_matches("libreoffice-writer", "libreoffice"));
    assert!(name_matches("Notepad++", "notepad++"));
    assert!(!name_matches("Notepad++", "notepad") || name_matches("Notepad", "notepad"));
    assert!(name_matches("Eye of GNOME", "eye of gnome"));
}

#[test]
fn the_system_suggestion_is_used_when_the_table_has_no_opinion() {
    let c = Choices { extension: ".weird".into(), content_kind: None, default: None, suggested: vec![app("x.desktop", "Weird Viewer")], others: vec![app("y.desktop", "Other")], general: vec![] };
    assert_eq!(likely_app(&c).map(|a| a.name), Some("Weird Viewer".into()));
    let none = Choices { extension: "".into(), content_kind: None, default: None, suggested: vec![app("x", "X")], others: vec![], general: vec![] };
    assert_eq!(likely_app(&none), None);
}

#[test]
fn finds_programs_on_path() {
    assert!(program_exists(if cfg!(windows) { "cmd" } else { "sh" }));
    assert!(!program_exists("definitely-not-a-program-xyz"));
}

#[test]
fn formats_vscode_remote_ssh_uris() {
    assert_eq!(
        vscode_ssh_file_uri("alice", "example.com", 22, "/var/backups/shadow.bak"),
        "vscode-remote://ssh-remote+alice@example.com/var/backups/shadow.bak"
    );
    assert_eq!(
        vscode_ssh_file_uri("bob", "10.0.0.5", 2222, "/home/bob/my notes.txt"),
        "vscode-remote://ssh-remote+bob@10.0.0.5:2222/home/bob/my%20notes.txt"
    );
}

#[cfg(all(unix, not(target_os = "macos"), not(target_os = "android"), not(target_os = "ios")))]
mod desktop {
    use super::super::platform::{command_for, parse_entry, program_of};
    use std::path::Path;

    const ENTRY: &str = "[Desktop Entry]\nType=Application\nName=Viewer\nName[de]=Anzeiger\nExec=env FOO=1 viewer --open %F\nIcon=viewer\nMimeType=image/png;image/jpeg;\n\n[Desktop Action x]\nName=Other\nExec=nothing\n";

    #[test]
    fn reads_the_main_group_only() {
        let e = parse_entry("viewer.desktop", ENTRY).unwrap();
        assert_eq!(e.name, "Viewer");
        assert_eq!(e.mimes, vec!["image/png", "image/jpeg"]);
        assert_eq!(program_of(&e.exec).as_deref(), Some("viewer"));
    }

    #[test]
    fn hidden_entries_are_skipped() {
        assert!(parse_entry("a.desktop", "[Desktop Entry]\nType=Application\nName=A\nExec=a\nNoDisplay=true\n").is_none());
        assert!(parse_entry("a.desktop", "[Desktop Entry]\nType=Link\nName=A\nExec=a\n").is_none());
    }

    #[test]
    fn expands_field_codes() {
        let e = parse_entry("viewer.desktop", ENTRY).unwrap();
        let argv = command_for(&e, Path::new("/tmp/a b.png"));
        assert_eq!(argv, vec!["env", "FOO=1", "viewer", "--open", "/tmp/a b.png"]);
        let bare = parse_entry("b.desktop", "[Desktop Entry]\nType=Application\nName=B\nExec=b -x\n").unwrap();
        assert_eq!(command_for(&bare, Path::new("/f")), vec!["b", "-x", "/f"]);
    }
}
