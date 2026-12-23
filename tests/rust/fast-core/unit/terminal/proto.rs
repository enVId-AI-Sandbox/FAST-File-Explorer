use super::*;

#[test]
fn requests_round_trip_with_their_id() {
    let line = serde_json::to_string(&Frame { id: 7, req: Request::Resize { sid: "a".into(), cols: 80, rows: 24 } }).unwrap();
    assert!(line.contains("\"id\":7") && line.contains("\"cmd\":\"resize\""));
    let back: Frame = serde_json::from_str(&line).unwrap();
    assert_eq!(back.id, 7);
    assert!(matches!(back.req, Request::Resize { cols: 80, rows: 24, .. }));
}

#[test]
fn finds_the_folder_a_shell_reports() {
    let mut carry = Vec::new();
    assert_eq!(osc7_cwd(&mut carry, b"hello\x1b]7;file://box/home/me/My%20Docs\x07$ ").as_deref(), Some("/home/me/My Docs"));
    // Split across two reads.
    assert_eq!(osc7_cwd(&mut carry, b"x\x1b]7;file://box/tm"), None);
    assert_eq!(osc7_cwd(&mut carry, b"p/a\x1b\\").as_deref(), Some("/tmp/a"));
    // Windows drive paths.
    assert_eq!(osc7_cwd(&mut carry, b"\x1b]7;file:///C:/Users/me\x07").as_deref(), Some("C:\\Users\\me"));
}

#[test]
fn ordinary_output_leaves_nothing_behind() {
    let mut carry = Vec::new();
    assert_eq!(osc7_cwd(&mut carry, b"plain text\r\n"), None);
    assert!(carry.is_empty());
}

#[test]
fn handles_incomplete_escapes_invalid_utf8_and_caps_carry_buffer() {
    // Broken percent sequences and raw non-UTF8 bytes must lossy-decode cleanly without panicking.
    let mut carry = Vec::new();
    let got = crate::test_strict::strict_no_panic("proto.osc7_bad_pct", || {
        osc7_cwd(&mut carry, b"\x1b]7;file://box/dir/%ZZ%2%FF%FE/end\x07")
    });
    assert!(got.is_some());

    // Oversized unterminated ESC carry (>4096 bytes) must drop rather than growing unboundedly.
    let mut big = Vec::new();
    let mut noisy = vec![b'\x1b'];
    noisy.resize(5000, b'x');
    assert_eq!(osc7_cwd(&mut big, &noisy), None);
    assert!(big.is_empty(), "oversized carry buffer exceeded cap: {}", big.len());

    // Malformed JSON frames must fail deserialization cleanly.
    let _ = crate::test_strict::strict_err(
        "proto.bad_frame",
        serde_json::from_str::<Frame>(r#"{"id":1,"cmd":"nonexistent"}"#),
    );
}
