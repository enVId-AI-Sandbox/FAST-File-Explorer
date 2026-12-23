use super::*;

#[test]
fn tool_spec_deserializes_all_variants_and_reports_paths() {
    let specs = [
        (r#"{"kind":"split","src":"/a/file.bin","destDir":"/b","partSize":1024}"#, vec!["/a/file.bin", "/b"]),
        (r#"{"kind":"join","first":"/a/file.001","destDir":"/b"}"#, vec!["/a/file.001", "/b"]),
        (r#"{"kind":"encode","src":"/a/f.txt","destDir":"/b","encoding":"base64"}"#, vec!["/a/f.txt", "/b"]),
        (r#"{"kind":"decode","src":"/a/f.uue","destDir":"/b"}"#, vec!["/a/f.uue", "/b"]),
        (r#"{"kind":"compareFiles","a":"/left/a","b":"/right/b"}"#, vec!["/left/a", "/right/b"]),
        (r#"{"kind":"compareDirs","left":"/left","right":"/right"}"#, vec!["/left", "/right"]),
        (r#"{"kind":"duplicates","roots":["/r1","/r2"]}"#, vec!["/r1", "/r2"]),
        (r#"{"kind":"grep","roots":["/src"],"opts":{"pattern":"todo"}}"#, vec!["/src"]),
        (r#"{"kind":"convert","paths":["/img/a.png"],"opts":{"format":"webp"}}"#, vec!["/img/a.png"]),
    ];
    for (raw, expected) in specs {
        let parsed: ToolSpec = serde_json::from_str(raw).unwrap_or_else(|e| panic!("failed {raw}: {e}"));
        assert_eq!(parsed.paths(), expected);
    }
    assert!(serde_json::from_str::<ToolSpec>(r#"{"kind":"bogus"}"#).is_err());
}
