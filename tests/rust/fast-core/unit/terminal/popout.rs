use super::*;

#[test]
fn each_terminal_gets_its_own_way_to_run_a_command() {
    let cmd = vec!["/app".to_string(), "--terminal-attach".into()];
    assert_eq!(linux_command("gnome-terminal", &cmd).1, vec!["--", "/app", "--terminal-attach"]);
    assert_eq!(linux_command("konsole", &cmd).1, vec!["-e", "/app", "--terminal-attach"]);
    assert_eq!(linux_command("xfce4-terminal", &cmd).1, vec!["-x", "/app", "--terminal-attach"]);
    assert_eq!(linux_command("kitty", &cmd).1, vec!["/app", "--terminal-attach"]);
    assert_eq!(linux_command("wezterm", &cmd).1, vec!["start", "--", "/app", "--terminal-attach"]);
    assert_eq!(linux_command("xterm", &cmd).1[0], "-e");
}

#[test]
fn quotes_for_the_shell() {
    assert_eq!(sh_quote("it's here"), "'it'\\''s here'");
}
