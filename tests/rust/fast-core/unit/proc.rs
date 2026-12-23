#[test]
fn quiet_still_runs_the_program() {
    let mut c = if cfg!(windows) {
        let mut c = std::process::Command::new("cmd");
        c.args(["/C", "echo hi"]);
        c
    } else {
        let mut c = std::process::Command::new("sh");
        c.args(["-c", "echo hi"]);
        c
    };
    let out = super::quiet(&mut c).output().unwrap();
    assert!(String::from_utf8_lossy(&out.stdout).contains("hi"));
}

#[test]
fn trim_memory_does_not_panic() {
    super::trim_memory();
}
