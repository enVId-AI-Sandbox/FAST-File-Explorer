use super::split_command;

#[test]
fn splits_a_command_line() {
    assert_eq!(split_command("pwsh -NoLogo"), vec!["pwsh", "-NoLogo"]);
    assert_eq!(split_command(r#""C:\Program Files\Git\bin\bash.exe" --login -i"#), vec![r"C:\Program Files\Git\bin\bash.exe", "--login", "-i"]);
    assert!(split_command("   ").is_empty());
}

#[test]
fn split_command_handles_double_quotes_apostrophes_and_5k_perf() {
    assert_eq!(split_command("\"echo hi\" -c \"a b\" it's"), vec!["echo hi", "-c", "a b", "it's"]);
    assert_eq!(split_command("\"unclosed arg"), vec!["unclosed arg"]);

    let t0 = std::time::Instant::now();
    for _ in 0..5_000 {
        let parts = split_command(r#""/usr/bin/env bash" --rcfile "/tmp/my rc" -i"#);
        assert_eq!(parts.len(), 4);
    }
    let budget_ms = if std::env::var_os("CI").is_some()
        || std::env::var_os("GITHUB_ACTIONS").is_some()
    {
        350
    } else {
        80
    };
    assert!(t0.elapsed().as_millis() < budget_ms, "split_command 5k exceeded {budget_ms}ms budget");
}
