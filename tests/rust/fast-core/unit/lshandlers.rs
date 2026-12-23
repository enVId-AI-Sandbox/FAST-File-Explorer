use super::*;

fn other(kind: &str, id: &str) -> Value {
    let mut d = Dictionary::new();
    d.insert("LSHandlerContentType".into(), Value::String(kind.into()));
    d.insert("LSHandlerRoleAll".into(), Value::String(id.into()));
    Value::Dictionary(d)
}

#[test]
fn the_folder_entry_is_replaced_and_the_others_are_kept() {
    let mut dict = Dictionary::new();
    dict.insert("LSHandlers".into(), Value::Array(vec![other("public.html", "com.google.chrome"), other("public.folder", "com.old.thing"), other("public.folder", "com.dup")]));
    dict.insert("LSQuarantine".into(), Value::Boolean(true));
    assert_eq!(folder_handler(&dict).as_deref(), Some("com.old.thing"));
    let now = with_folder_handler(dict, Some("dev.example.app"));
    assert_eq!(folder_handler(&now).as_deref(), Some("dev.example.app"));
    let list = now.get("LSHandlers").unwrap().as_array().unwrap();
    assert_eq!(list.len(), 2);
    assert_eq!(list.iter().filter(|v| is_folder_entry(v)).count(), 1);
    assert!(now.get("LSQuarantine").is_some());
}

#[test]
fn removing_and_starting_from_nothing_work() {
    let fresh = with_folder_handler(Dictionary::new(), Some("a.b"));
    assert_eq!(folder_handler(&fresh).as_deref(), Some("a.b"));
    let gone = with_folder_handler(fresh, None);
    assert_eq!(folder_handler(&gone), None);
    assert!(gone.get("LSHandlers").unwrap().as_array().unwrap().is_empty());
}

#[test]
fn it_survives_a_round_trip_through_the_xml_form() {
    let dict = with_folder_handler(Dictionary::new(), Some("a.b"));
    let mut xml = Vec::new();
    Value::Dictionary(dict).to_writer_xml(&mut xml).unwrap();
    let back = Value::from_reader(std::io::Cursor::new(xml)).unwrap().into_dictionary().unwrap();
    assert_eq!(folder_handler(&back).as_deref(), Some("a.b"));
}

#[test]
fn handles_500_handler_updates_within_budget_and_preserves_siblings() {
    let base_handlers: Vec<Value> = (0..40)
        .map(|i| other(&format!("public.type_{i}"), &format!("com.app.{i}")))
        .collect();
    let mut d = Dictionary::new();
    d.insert("LSHandlers".into(), Value::Array(base_handlers));

    crate::test_strict::strict_budget_ms("lshandlers.500_updates", 80, || {
        let mut cur = d;
        for i in 0..500 {
            cur = with_folder_handler(cur, Some(&format!("dev.fast.{i}")));
            assert_eq!(cur.get("LSHandlers").unwrap().as_array().unwrap().len(), 41);
        }
    });
}
