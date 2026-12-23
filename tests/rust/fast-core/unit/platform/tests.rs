use super::TerminalOptions;
fn opts() -> TerminalOptions {
    TerminalOptions::default()
}

#[test]
fn command_words_honor_quotes_and_fill_in_the_path() {
    let w = super::command_words(r#"alacritty --working-directory {path} -e "my shell" --flag='a b'"#, "/home/me/My Files");
    assert_eq!(w, ["alacritty", "--working-directory", "/home/me/My Files", "-e", "my shell", "--flag=a b"]);
    assert_eq!(super::command_words("  ", "/x"), Vec::<String>::new());
    assert_eq!(super::command_words("run ''", "/x"), ["run", ""]);
}

#[test]
fn unix_script_runs_the_startup_then_keeps_a_shell_open() {
    assert_eq!(super::unix_script("", ""), "exec \"${SHELL:-sh}\"");
    assert_eq!(super::unix_script("git status", "zsh"), "git status\nexec 'zsh'");
    assert_eq!(super::unix_script("", "/opt/it's/fish"), "exec '/opt/it'\\''s/fish'");
}

#[test]
fn linux_terminal_arguments() {
    let plain = super::unix_terminal_args("gnome-terminal", "--working-directory", "--", "/d", &opts(), false);
    assert_eq!(plain, ["--working-directory", "/d"], "nothing extra when nothing is set");
    let o = TerminalOptions { startup: "ls".into(), new_tab: true, ..opts() };
    let a = super::unix_terminal_args("gnome-terminal", "--working-directory", "--", "/d", &o, false);
    assert_eq!(a, ["--working-directory", "/d", "--tab", "--", "sh", "-c", "ls\nexec \"${SHELL:-sh}\""]);
    // A terminal without a command flag takes the command directly.
    let a = super::unix_terminal_args("kitty", "--directory", "", "/d", &o, false);
    assert_eq!(a[..3], ["--directory", "/d", "sh"]);
    let admin = super::unix_terminal_args("xterm", "", "-e", "/d", &o, true);
    assert_eq!(admin, ["-e", "sudo", "-s"], "an administrator terminal ignores the startup command");
}

#[test]
fn windows_terminal_plans() {
    let (p, a) = super::windows_plan(r"C:\Work", &opts());
    assert_eq!((p.as_str(), a.join(" ")), ("cmd.exe", r"/C start  /D C:\Work cmd.exe".to_string()));
    let o = TerminalOptions { shell: "cmd".into(), startup: "dir".into(), ..opts() };
    assert!(super::windows_plan("C:\\W", &o).1.ends_with(&["/K".to_string(), "dir".to_string()]));
    let o = TerminalOptions { shell: "pwsh".into(), startup: "git status".into(), ..opts() };
    let (p, a) = super::windows_plan("C:\\W", &o);
    assert_eq!(p, "cmd.exe");
    assert!(a.contains(&"pwsh.exe".to_string()) && a.ends_with(&["-NoExit".to_string(), "-Command".to_string(), "git status".to_string()]));
    let o = TerminalOptions { shell: "wt".into(), profile: "Ubuntu".into(), new_tab: true, ..opts() };
    let (p, a) = super::windows_plan("C:\\W", &o);
    assert_eq!((p.as_str(), a.join(" ")), ("wt.exe", "-w 0 new-tab -p Ubuntu -d C:\\W".to_string()));
    let o = TerminalOptions { shell: "wsl".into(), ..opts() };
    assert!(super::windows_plan("C:\\W", &o).1.ends_with(&["wsl.exe".to_string(), "--cd".to_string(), "C:\\W".to_string()]));
}

#[test]
fn macos_line() {
    assert_eq!(super::mac_line("/a b", "", ""), "cd '/a b'");
    assert_eq!(super::mac_line("/a", "make", "zsh"), "cd '/a' && make && exec 'zsh'");
}
use super::*;

#[cfg(all(unix, not(target_os = "macos"), not(target_os = "ios"), not(target_os = "android")))]
#[test]
fn a_trashed_file_comes_back_where_it_was() {
    // Under $HOME so the file is on the home volume, whose trash always exists.
    let home = dirs::home_dir().unwrap();
    let dir = tempfile::Builder::new().prefix("fast-restore-").tempdir_in(&home).unwrap();
    let file = dir.path().join("note.txt");
    std::fs::write(&file, b"hello").unwrap();
    trash(std::slice::from_ref(&file)).unwrap();
    assert!(!file.exists());
    assert_eq!(restore_from_trash(std::slice::from_ref(&file)).unwrap(), 1);
    assert_eq!(std::fs::read(&file).unwrap(), b"hello");
    // Asking again finds nothing in the trash and is not an error.
    assert_eq!(restore_from_trash(std::slice::from_ref(&file)).unwrap(), 0);
}

#[test]
fn known_folders_exist() {
    for (_, path) in known_folders() {
        assert!(Path::new(&path).is_dir());
    }
}

#[test]
fn file_uris_are_percent_encoded() {
    assert_eq!(file_uri(Path::new("/home/me/My Files/a#b.txt")), "file:///home/me/My%20Files/a%23b.txt");
}

#[test]
fn drive_root_is_an_ancestor() {
    let here = std::env::current_dir().unwrap();
    let root = drive_root(&here);
    assert!(here.starts_with(&root));
}
#[test]
fn normalizes_properties_page_names() {
    assert_eq!(normalize_properties_page(Some("security")), Some("Security"));
    assert_eq!(normalize_properties_page(Some("Permissions")), Some("Security"));
    assert_eq!(normalize_properties_page(Some(" general ")), Some("General"));
    assert_eq!(normalize_properties_page(Some("unknown")), None);
    assert_eq!(normalize_properties_page(None), None);
}

#[test]
fn quote_win_arg_escapes_quotes_empty_and_trailing_backslashes() {
    assert_eq!(quote_win_arg("simple"), "simple");
    assert_eq!(quote_win_arg(""), "\"\"");
    assert_eq!(quote_win_arg(r"C:\My Docs\"), r#""C:\My Docs\\""#);
    assert_eq!(quote_win_arg("a\"b c"), r#""a\"b c""#);
    assert_eq!(quote_win_arg("a\\\"b"), r#""a\\\"b""#);
}
