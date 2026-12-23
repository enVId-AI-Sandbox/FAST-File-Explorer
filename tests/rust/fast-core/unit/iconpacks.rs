use super::*;

const SAMPLE: &str = r#"{"prefix":"x","width":24,"height":24,"icons":{
    "a":{"body":"<path d=\"M1 1h2\"/>"},
    "b":{"body":"<path d=\"M1 1\"/>","width":32,"height":32},
    "c":{"body":"<defs><linearGradient id=\"g\"/></defs><path fill=\"url(#g)\" d=\"M0 0\"/>"},
    "d":{"body":"<path d=\"M1\"/>","hFlip":true}},
    "aliases":{"e":{"parent":"a"}}}"#;

#[test]
fn reduce_keeps_plain_shapes_only() {
    let (json, n) = reduce(SAMPLE).unwrap();
    assert_eq!(n, 2);
    let v: serde_json::Value = serde_json::from_str(&json).unwrap();
    assert_eq!(v["w"], 24);
    assert!(v["icons"]["a"].is_string());
    assert_eq!(v["icons"]["b"][1], 32);
    assert!(v["icons"].get("c").is_none());
    assert!(v["icons"].get("d").is_none());
    assert!(v["icons"].get("e").is_none());
}

#[test]
fn reduce_refuses_nonsense() {
    assert!(reduce("not json").is_err());
    assert!(reduce(r#"{"icons":{}}"#).is_err());
    assert!(reduce(r#"{"icons":{"a":{"body":"<script/>"}}}"#).is_err());
}

#[test]
fn store_read_remove_and_clear() {
    let d = tempfile::tempdir().unwrap();
    let dir = d.path().join("packs");
    assert!(states(&dir).iter().all(|s| !s.installed));
    let (json, _) = reduce(SAMPLE).unwrap();
    store(&dir, "lucide", &json).unwrap();
    let s = states(&dir);
    let l = s.iter().find(|s| s.id == "lucide").unwrap();
    assert!(l.installed && l.disk == json.len() as u64);
    assert_eq!(read(&dir, "lucide").unwrap(), json);
    assert_eq!(footprint(&dir), (json.len() as u64, 1));
    remove(&dir, "lucide").unwrap();
    remove(&dir, "lucide").unwrap();
    assert!(read(&dir, "lucide").is_err());
    store(&dir, "feather", &json).unwrap();
    clear(&dir);
    assert_eq!(footprint(&dir), (0, 0));
}

#[test]
fn unknown_collections_and_paths_are_refused() {
    let d = tempfile::tempdir().unwrap();
    assert!(store(d.path(), "../evil", "{}").is_err());
    assert!(read(d.path(), "nope").is_err());
    assert!(remove(d.path(), "a/b").is_err());
}

#[test]
fn listing_names() {
    let v = serde_json::json!({"uncategorized":["b","a"],"categories":{"X":["c","a"]}});
    assert_eq!(names_in_listing(&v), vec!["a", "b", "c"]);
    let v = serde_json::json!({"uncategorized":["ok","bad name","x,y"]});
    assert_eq!(names_in_listing(&v), vec!["ok"]);
}

#[test]
fn body_ok_blocks_case_variants_and_inline_event_handlers() {
    assert!(!body_ok("<SCRIPT>alert(1)</SCRIPT>"));
    assert!(!body_ok("<FOREIGNOBJECT><div/></FOREIGNOBJECT>"));
    assert!(!body_ok("<path d='M0 0' onload='alert(1)'/>"));
    assert!(!body_ok("<path d='M0 0' ONERROR=alert(1)/>"));
    assert!(!body_ok("<a HREF='JavaScript:alert(1)'><path/></a>"));
    assert!(body_ok("<path d='M1 2L3 4' stroke='currentColor'/>"));
}
