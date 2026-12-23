//! Reads information files that some makers put in a plugin's `Resources` folder.
//!
//! There's no standard for these, so nothing here knows about a particular maker. An entry
//! only counts if it refers to the plugin by its exact file name, which keeps out details
//! about presets, libraries and other products that may be in the same file.

use serde_json::{Map, Value};
use std::fs;
use std::path::Path;

const MAX_SIZE: u64 = 1024 * 1024;
const VENDOR_KEYS: [&str; 5] = ["manufacturer", "vendor", "company", "developer", "author"];
const VERSION_KEYS: [&str; 3] = ["version", "plugin_version", "product_version"];

#[derive(Debug, Default, PartialEq, Eq)]
pub struct Manifest {
    /// Every name given to the plugin. There may be several, such as a short one for menus.
    pub names: Vec<String>,
    /// The one simply called "name", if any.
    pub plain_name: Option<String>,
    pub vendor: Option<String>,
    pub version: Option<String>,
}

pub fn read(plugin: &Path, stem: &str) -> Manifest {
    let mut found = Manifest::default();
    let Ok(dir) = fs::read_dir(plugin.join("Contents/Resources")) else { return found };
    let mut files: Vec<_> = dir
        .flatten()
        .filter(|e| e.metadata().is_ok_and(|m| m.is_file() && m.len() <= MAX_SIZE))
        .map(|e| e.path())
        .filter(|p| p.extension().is_some_and(|x| x.eq_ignore_ascii_case("json")))
        .filter(|p| p.file_name().is_some_and(|n| n != "moduleinfo.json"))
        .collect();
    files.sort();
    for file in files {
        if let Some(json) = fs::read(file).ok().and_then(|b| serde_json::from_slice::<Value>(&b).ok()) {
            visit(&json, stem, false, &mut found);
        }
    }
    found
}

/// `named` is true when the entry above filed this one under the plugin's file name.
fn visit(value: &Value, stem: &str, named: bool, found: &mut Manifest) {
    match value {
        Value::Object(map) => {
            if named || map.values().any(|v| is(v, stem)) {
                take(map, stem, found);
            }
            for (key, inner) in map {
                visit(inner, stem, key.eq_ignore_ascii_case(stem), found);
            }
        }
        Value::Array(list) => list.iter().for_each(|v| visit(v, stem, false, found)),
        _ => {}
    }
}

fn is(value: &Value, stem: &str) -> bool {
    value.as_str().is_some_and(|s| s.eq_ignore_ascii_case(stem))
}

fn take(map: &Map<String, Value>, stem: &str, found: &mut Manifest) {
    let texts: Vec<(String, &str)> = map
        .iter()
        .filter(|(_, v)| !is(v, stem))
        .filter_map(|(k, v)| Some((k.to_lowercase().replace('-', "_"), v.as_str()?.trim())))
        .filter(|(_, v)| !v.is_empty() && v.len() <= 80)
        .collect();
    let first = |keys: &[&str]| {
        keys.iter()
            .find_map(|key| texts.iter().find(|(k, _)| k == key))
            .map(|(_, v)| v.to_string())
    };
    for (key, text) in &texts {
        if (key == "name" || key.ends_with("name")) && !found.names.iter().any(|n| n == text) {
            found.names.push(text.to_string());
        }
    }
    found.plain_name = found.plain_name.take().or_else(|| first(&["name"]));
    found.vendor = found.vendor.take().or_else(|| first(&VENDOR_KEYS));
    found.version = found
        .version
        .take()
        .or_else(|| first(&VERSION_KEYS).filter(|v| v.starts_with(|c: char| c.is_ascii_digit())));
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Made up, but laid out like a real one.
    const SAMPLE: &str = r#"{
      "plugin_id": "maker_opto_x2_silver",
      "plugin_bundle_name": "Maker Opto X-2 Silver Compressor",
      "plugin_preset_folder_name": "Maker Opto Slvr",
      "old_bundle_name": "Classic Opto X-2",
      "products": {
        "maker_opto_x2_silver": {
          "author": "Maker Audio", "name": "Opto X-2 Silver", "version": "1.4.2",
          "plan_name": "maker_opto_x2_silver",
          "panels": [{ "name": "Front", "author": "Somebody Else" }]
        },
        "maker_other": { "author": "Wrong Audio", "name": "Other", "version": "9" }
      }
    }"#;

    #[test]
    fn only_entries_about_this_plugin_count() {
        let mut m = Manifest::default();
        visit(&serde_json::from_str(SAMPLE).unwrap(), "maker_opto_x2_silver", false, &mut m);
        assert_eq!(m.vendor.as_deref(), Some("Maker Audio"));
        assert_eq!(m.version.as_deref(), Some("1.4.2"));
        assert_eq!(m.plain_name.as_deref(), Some("Opto X-2 Silver"));
        assert_eq!(m.names.len(), 4, "{:?}", m.names);

        let mut other = Manifest::default();
        visit(&serde_json::from_str(SAMPLE).unwrap(), "unrelated", false, &mut other);
        assert_eq!(other, Manifest::default());
    }
}
