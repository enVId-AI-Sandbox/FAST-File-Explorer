//! The Launch Services preferences file (`com.apple.launchservices.secure`), as far as the handler for folders goes.
//!
//! Current macOS refuses `LSSetDefaultRoleHandlerForContentType` for `public.folder` (it answers -50). The way other
//! file managers take over folders is to write the same preference that call would have written: an entry in
//! `LSHandlers` with `LSHandlerContentType` = `public.folder`. This file only edits the dictionary; reading and
//! writing it through `defaults` (so the preferences daemon sees the change) is in `filemanager_macos.rs`.

use plist::{Dictionary, Value};

const FOLDER: &str = "public.folder";

fn is_folder_entry(v: &Value) -> bool {
    v.as_dictionary()
        .and_then(|d| d.get("LSHandlerContentType"))
        .and_then(Value::as_string)
        .is_some_and(|t| t.eq_ignore_ascii_case(FOLDER))
}

/// The program the dictionary names for folders, if any.
pub fn folder_handler(dict: &Dictionary) -> Option<String> {
    let list = dict.get("LSHandlers")?.as_array()?;
    list.iter().filter(|v| is_folder_entry(v)).find_map(|v| {
        let d = v.as_dictionary()?;
        ["LSHandlerRoleAll", "LSHandlerRoleViewer"].iter().find_map(|k| d.get(k).and_then(Value::as_string).filter(|s| !s.is_empty()).map(str::to_string))
    })
}

/// The dictionary with the folder entry replaced by one naming `handler`, or removed when `handler` is None. Entries for
/// every other kind of file are kept as they were.
pub fn with_folder_handler(mut dict: Dictionary, handler: Option<&str>) -> Dictionary {
    let mut list: Vec<Value> = match dict.remove("LSHandlers") {
        Some(Value::Array(a)) => a,
        _ => Vec::new(),
    };
    list.retain(|v| !is_folder_entry(v));
    if let Some(id) = handler {
        let mut entry = Dictionary::new();
        entry.insert("LSHandlerContentType".into(), Value::String(FOLDER.into()));
        entry.insert("LSHandlerRoleAll".into(), Value::String(id.into()));
        let mut versions = Dictionary::new();
        versions.insert("LSHandlerRoleAll".into(), Value::String("-".into()));
        entry.insert("LSHandlerPreferredVersions".into(), Value::Dictionary(versions));
        list.push(Value::Dictionary(entry));
    }
    dict.insert("LSHandlers".into(), Value::Array(list));
    dict
}

#[cfg(test)]
#[path = "../../../tests/rust/fast-core/unit/lshandlers.rs"]
mod tests;
