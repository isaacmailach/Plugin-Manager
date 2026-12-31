//! Reads plugin details from files, without ever loading a plugin.
//!
//! Order of trust: the format's own description (such as `moduleinfo.json` for VST3), then file
//! details, then other information files that came with the plugin, then the digital signature,
//! then text in the plugin file. A copyright notice is the last resort for the manufacturer.
//! Anything ambiguous is left blank; a blank is better than a wrong answer.

use crate::clap;
use crate::format::Format;
use crate::lv2;
use crate::manifest;
use crate::model::{Field, Metadata, Source, agreed};
use crate::names::{self, NameSearch};
use crate::signature;
use crate::store::MetaCache;
use memchr::memmem;
use object::{Object, ObjectSection, SectionKind};
use pelite::FileMap;
use serde::{Deserialize, Serialize};
use std::collections::BTreeSet;
use std::fs;
use std::path::{Path, PathBuf};
use std::time::UNIX_EPOCH;

/// Most text of interest sits early on; this stops huge embedded samples slowing a scan.
const MAX_TEXT_SCAN: usize = 64 * 1024 * 1024;

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct CacheEntry {
    /// Changes whenever the plugin is updated.
    pub stamp: String,
    pub meta: Metadata,
}

/// Returns the metadata, plus a new cache entry if there was none for this place. `before` is
/// where the plugin may have been moved from. An unchanged file with the same name says the same.
pub fn read_cached(
    plugin: &Path,
    before: Option<&Path>,
    cache: &MetaCache,
) -> (Metadata, Option<(String, CacheEntry)>) {
    let key = plugin.to_string_lossy().into_owned();
    let stamp = stamp(plugin);
    let known = |key: &str| cache.get(key).filter(|e| !stamp.is_empty() && e.stamp == stamp);
    if let Some(hit) = known(&key) {
        return (hit.meta.clone(), None);
    }
    if let Some(moved) = before.and_then(|b| known(&b.to_string_lossy())) {
        return (moved.meta.clone(), Some((key, moved.clone())));
    }
    // A damaged file must not be able to take the whole scan down.
    let meta = std::panic::catch_unwind(|| read(plugin)).unwrap_or_default();
    if stamp.is_empty() {
        return (meta, None); // unreadable now, so try again next time
    }
    (meta.clone(), Some((key, CacheEntry { stamp, meta })))
}

fn stamp(plugin: &Path) -> String {
    let mut parts = Vec::new();
    let description = match Format::of(plugin) {
        Some(Format::Lv2) => Some(plugin.join("manifest.ttl")),
        Some(Format::Au) => Some(plugin.join("Contents/Info.plist")),
        _ => module_info_of(plugin),
    };
    for path in [binary_of(plugin), description].into_iter().flatten() {
        // Being able to see a file isn't enough: a locked plugin can't be read.
        let Ok(info) = fs::File::open(&path).and_then(|f| f.metadata()) else { return String::new() };
        let time = info
            .modified()
            .ok()
            .and_then(|t| t.duration_since(UNIX_EPOCH).ok())
            .map_or(0, |d| d.as_nanos());
        parts.push(format!("{}:{}", info.len(), time));
    }
    parts.join("/")
}

pub fn read(plugin: &Path) -> Metadata {
    let format = Format::of(plugin);
    if format == Some(Format::Lv2) {
        return lv2::read(plugin);
    }
    let mut meta = Metadata::default();
    if let Some(info) = module_info_of(plugin).and_then(|p| fs::read_to_string(p).ok()) {
        read_module_info(&info, &mut meta);
    }
    if plugin.is_dir() {
        read_plist(&plugin.join("Contents/Info.plist"), &mut meta);
    }
    if let Some(binary) = binary_of(plugin) {
        let stem = plugin.file_stem().unwrap_or_default().to_string_lossy();
        let extra = manifest::read(plugin, &stem);
        if format == Some(Format::Clap)
            && let Ok(map) = FileMap::open(&binary)
        {
            clap::read(map.as_ref(), &mut meta);
        }
        let search = (meta.name.is_none() && names::is_technical(&stem))
            .then(|| NameSearch::new(&stem, extra.names));
        let text_version = read_binary(&binary, &mut meta, search);
        if format != Some(Format::Vst3) {
            // Other formats can contain a VST3 version, but aren't one.
            meta.sdk_version = None;
        }
        let fill = |field: &mut Option<Field>, text: Option<String>| {
            if field.is_none() {
                *field = Field::new(text.unwrap_or_default(), Source::Manifest);
            }
        };
        fill(&mut meta.vendor, extra.vendor);
        fill(&mut meta.version, extra.version);
        meta.version = meta.version.take().or(text_version);
        if meta.vendor.is_none() {
            meta.vendor = read_signer(&binary).or_else(|| read_copyright(plugin, &binary));
        }
    }
    meta
}

fn module_info_of(plugin: &Path) -> Option<PathBuf> {
    // The second location was used by early versions of the VST3 SDK.
    ["Contents/Resources/moduleinfo.json", "Contents/moduleinfo.json"]
        .iter()
        .map(|p| plugin.join(p))
        .find(|p| p.is_file())
}

/// The file containing the plugin's code: the file itself, or one inside the bundle.
fn binary_of(plugin: &Path) -> Option<PathBuf> {
    if plugin.is_file() {
        return Some(plugin.to_path_buf());
    }
    let mut dirs: Vec<&str> = vec![
        "x86_64-win", "arm64ec-win", "arm64x-win", "arm64-win", "x86-win", "MacOS",
        "x86_64-linux", "aarch64-linux", // VST3, and any format on a Mac
        "x64", "Win32", // AAX on Windows
    ];
    let native = match std::env::consts::OS {
        "macos" => "MacOS",
        "linux" => "-linux",
        _ => "-win",
    };
    dirs.sort_by_key(|d| !d.ends_with(native));
    dirs.iter().find_map(|dir| {
        let mut files: Vec<PathBuf> = fs::read_dir(plugin.join("Contents").join(dir))
            .ok()?
            .flatten()
            .map(|e| e.path())
            .filter(|p| p.is_file())
            .filter(|p| {
                let ext = p.extension().unwrap_or_default().to_string_lossy().to_lowercase();
                *dir == "MacOS" || ["vst3", "so", "aaxplugin"].contains(&ext.as_str())
            })
            .collect();
        files.sort();
        files.into_iter().next()
    })
}

fn read_module_info(text: &str, meta: &mut Metadata) {
    // The format allows trailing commas, which strict JSON doesn't.
    let Ok(json) = json5::from_str::<serde_json::Value>(text.trim_start_matches('\u{feff}')) else {
        return;
    };
    let get = |v: &serde_json::Value, key: &str| {
        Field::new(v.get(key).and_then(|x| x.as_str()).unwrap_or_default(), Source::ModuleInfo)
    };
    let empty = Vec::new();
    let effects: Vec<&serde_json::Value> = json
        .get("Classes")
        .and_then(|c| c.as_array())
        .unwrap_or(&empty)
        .iter()
        .filter(|c| c.get("Category").and_then(|x| x.as_str()) == Some("Audio Module Class"))
        .collect();

    let factory_vendor = json.get("Factory Info").and_then(|f| get(f, "Vendor"));
    let first = effects.first().copied();
    meta.vendor = first.and_then(|c| get(c, "Vendor")).or(factory_vendor);
    meta.version = first.and_then(|c| get(c, "Version")).or_else(|| get(&json, "Version"));
    meta.sdk_version = first
        .and_then(|c| get(c, "SDKVersion"))
        .map(|f| Field { value: f.value.trim_start_matches("VST ").to_string(), ..f });

    if effects.len() > 1 {
        meta.contains = effects
            .iter()
            .filter_map(|c| c.get("Name").and_then(|n| n.as_str()).map(str::to_string))
            .collect();
        meta.name = get(&json, "Name");
        return; // one category can't describe several plugins
    }
    meta.name = first.and_then(|c| get(c, "Name")).or_else(|| get(&json, "Name"));
    if let Some(cats) = first.and_then(|c| c.get("Sub Categories")).and_then(|c| c.as_array()) {
        let joined = cats.iter().filter_map(|c| c.as_str()).collect::<Vec<_>>().join("|");
        meta.category = Field::new(joined, Source::ModuleInfo);
    }
}

fn read_plist(path: &Path, meta: &mut Metadata) {
    let Ok(plist::Value::Dictionary(dict)) = plist::Value::from_file(path) else { return };
    let get = |key: &str| {
        Field::new(dict.get(key).and_then(|v| v.as_string()).unwrap_or_default(), Source::FileDetails)
    };
    if meta.version.is_none() {
        meta.version = get("CFBundleShortVersionString").or_else(|| get("CFBundleVersion"));
    }
    if let Some(units) = dict.get("AudioComponents").and_then(|v| v.as_array()) {
        read_audio_units(units, meta);
    }
}

/// Audio Units describe themselves as "Maker: Plugin", with a four-letter type.
fn read_audio_units(units: &[plist::Value], meta: &mut Metadata) {
    let get = |unit: &plist::Value, key: &str| -> String {
        let value = unit.as_dictionary().and_then(|d| d.get(key)).and_then(|v| v.as_string());
        value.unwrap_or_default().to_string()
    };
    let full: Vec<String> = units.iter().map(|u| get(u, "name")).filter(|n| !n.is_empty()).collect();
    let split = |name: &str| -> (String, String) {
        name.split_once(':').map_or((String::new(), name.trim().into()), |(maker, plugin)| {
            (maker.trim().into(), plugin.trim().into())
        })
    };
    meta.vendor = agreed(full.iter().map(|n| split(n).0), Source::Description);
    let category = |unit: &plist::Value| match get(unit, "type").as_str() {
        "aumu" => "Instrument",
        "aufx" | "aumf" => "Fx",
        "aumi" => "MIDI",
        "augn" => "Generator",
        _ => "",
    };
    meta.category = agreed(units.iter().map(|u| category(u).to_string()), Source::Description);
    match full.as_slice() {
        [one] => meta.name = Field::new(split(one).1, Source::Description),
        many => meta.contains = many.iter().map(|n| split(n).1).collect(),
    }
}

/// Returns the version found in the plugin's text, which every other source should beat.
fn read_binary(path: &Path, meta: &mut Metadata, mut name: Option<NameSearch>) -> Option<Field> {
    let map = FileMap::open(path).ok()?;
    let bytes: &[u8] = map.as_ref();
    read_windows_details(bytes, meta, &mut name);

    if name.is_none() && meta.sdk_version.is_some() && (meta.category.is_some() || !meta.contains.is_empty()) {
        return None;
    }
    let mut versions = BTreeSet::new();
    let mut categories = BTreeSet::new();
    let mut nearby = Nearby::default();
    for chunk in text_sections(bytes) {
        find_sdk_versions(chunk, &mut versions);
        find_categories(chunk, &mut categories);
        nearby.search(chunk);
        if let Some(name) = &mut name {
            name.search(chunk);
        }
    }
    if let Some(found) = name.and_then(NameSearch::finish) {
        meta.name = Field::new(found, Source::FileText);
    }
    // More than one candidate means we can't tell which is the plugin's own.
    let only = |set: BTreeSet<String>| {
        (set.len() == 1).then(|| set.into_iter().next().unwrap_or_default())
    };
    if meta.sdk_version.is_none() {
        meta.sdk_version = only(versions).and_then(|v| Field::new(v, Source::FileText));
    }
    if meta.category.is_none() && meta.contains.is_empty() {
        let found = if nearby.categories.is_empty() { categories } else { nearby.categories };
        meta.category = only(found).and_then(|v| Field::new(v, Source::FileText));
    }
    only(nearby.versions).and_then(|v| Field::new(v, Source::FileText))
}

fn read_windows_details(bytes: &[u8], meta: &mut Metadata, name: &mut Option<NameSearch>) {
    let Some(info) = pelite::PeFile::from_bytes(bytes)
        .ok()
        .and_then(|pe| pe.resources().ok())
        .and_then(|res| res.version_info().ok())
    else {
        return;
    };
    let clean = |s: String| s.trim_matches(|c: char| c == '\0' || c == '"' || c.is_whitespace()).to_string();
    let all = info.file_info().strings;
    let get = |key: &str| {
        let listed = info.translation().iter().filter_map(|lang| info.value(*lang, key));
        // Some plugins list one language but store their details under another.
        let mut others: Vec<String> = all.values().filter_map(|t| t.get(key).cloned()).collect();
        others.sort();
        listed.chain(others).map(clean).find(|v| !v.is_empty())
    };
    if let Some(name) = name {
        for key in ["ProductName", "FileDescription", "InternalName"] {
            if let Some(text) = get(key) {
                name.offer(&text);
            }
        }
    }
    if meta.vendor.is_none() {
        meta.vendor = get("CompanyName").and_then(|v| Field::new(v, Source::FileDetails));
    }
    if meta.version.is_none() {
        meta.version = get("ProductVersion")
            .or_else(|| get("FileVersion"))
            // Some compilers write "1, 2, 0, 3" or "1,2,0,3".
            .map(|v| v.replace(", ", ".").replace(',', "."))
            // Windows also keeps the version as four numbers, which can be there without the text.
            .or_else(|| {
                let v = info.fixed()?.dwProductVersion;
                let v = [v.Major, v.Minor, v.Patch, v.Build];
                (v != [0; 4]).then(|| v.map(|n| n.to_string()).join("."))
            })
            .and_then(|v| Field::new(v, Source::FileDetails));
    }
}

fn read_signer(path: &Path) -> Option<Field> {
    let map = FileMap::open(path).ok()?;
    let pe = pelite::PeFile::from_bytes(map.as_ref()).ok()?;
    let name = signature::signer(pe.security().ok()?.certificate_data())?;
    Field::new(name, Source::Signature)
}

/// The copyright notice in the Windows details or a Mac `Info.plist`.
fn read_copyright(plugin: &Path, binary: &Path) -> Option<Field> {
    let windows = || {
        let map = FileMap::open(binary).ok()?;
        let info = pelite::PeFile::from_bytes(map.as_ref()).ok()?.resources().ok()?.version_info().ok()?;
        let all = info.file_info().strings;
        all.values().filter_map(|t| t.get("LegalCopyright").cloned()).min()
    };
    let mac = || {
        let file = plist::Value::from_file(plugin.join("Contents/Info.plist")).ok()?;
        Some(file.as_dictionary()?.get("NSHumanReadableCopyright")?.as_string()?.to_string())
    };
    Field::new(copyright_holder(&windows().or_else(mac)?)?, Source::Copyright)
}

/// "Copyright (c) 2015-2018 Acme Audio. All rights reserved." names "Acme Audio". Anything
/// that isn't laid out like that is left alone.
fn copyright_holder(notice: &str) -> Option<String> {
    let notice = notice.replace("(c)", "©").replace("(C)", "©").replace('©', " © ").replace('\0', " ");
    let mut words: Vec<&str> = notice.split_whitespace().collect();
    let rights = words.windows(3).position(|w| w.join(" ").to_lowercase().starts_with("all rights reserved"));
    words.truncate(rights.unwrap_or(words.len()));

    // Years may be written as "2015", "2015," or "2015-2018".
    let year = |w: &str| {
        let mut parts = w.split(|c: char| !c.is_alphanumeric()).filter(|p| !p.is_empty()).peekable();
        parts.peek().is_none() || parts.all(|p| p.len() == 4 && p.bytes().all(|b| b.is_ascii_digit()))
    };
    let mark = |w: &str| w == "©" || w.trim_end_matches(':').eq_ignore_ascii_case("copyright");
    if !words.first().is_some_and(|w| mark(w)) {
        return None;
    }
    let start = words.iter().position(|w| !mark(w) && !year(w) && !w.eq_ignore_ascii_case("by"))?;
    let end = words.iter().rposition(|w| !mark(w) && !year(w))?;
    let name = words.get(start..=end)?.join(" ").trim_end_matches(['.', ',', ';']).to_string();
    let plain = name.chars().all(|c| c.is_alphanumeric() || " -+&'.,".contains(c));
    (plain && name.len() <= 60).then_some(name)
}

fn text_sections(bytes: &[u8]) -> Vec<&[u8]> {
    let mut out: Vec<&[u8]> = Vec::new();
    let mut left = MAX_TEXT_SCAN;
    if let Ok(file) = object::File::parse(bytes) {
        for section in file.sections() {
            let wanted = matches!(
                section.kind(),
                SectionKind::ReadOnlyData | SectionKind::ReadOnlyString | SectionKind::ReadOnlyDataWithRel
            );
            if let (true, Ok(data)) = (wanted && left > 0, section.data()) {
                let data = &data[..data.len().min(left)];
                left -= data.len();
                out.push(data);
            }
        }
    }
    if out.is_empty() {
        // For example a Mac file holding both Intel and Apple Silicon code.
        out.push(&bytes[..bytes.len().min(MAX_TEXT_SCAN)]);
    }
    out
}

/// Text between two zero bytes that starts at `at`, if it is short and plain.
fn whole_string(data: &[u8], at: usize) -> Option<&str> {
    if at > 0 && data[at - 1] != 0 {
        return None;
    }
    let rest = &data[at..data.len().min(at + 128)];
    let end = memchr::memchr(0, rest)?;
    std::str::from_utf8(&rest[..end]).ok()
}

/// Plugins carry the SDK version they were built with as text, such as `VST 3.7.9`.
fn find_sdk_versions(data: &[u8], out: &mut BTreeSet<String>) {
    for at in memmem::find_iter(data, b"VST 3.") {
        if let Some(version) = whole_string(data, at).map(|s| &s[4..])
            && version.split('.').all(|n| !n.is_empty() && n.bytes().all(|b| b.is_ascii_digit()))
        {
            out.insert(version.to_string());
        }
    }
}

const KNOWN_CATEGORIES: [&str; 38] = [
    "Fx", "Instrument", "Analyzer", "Delay", "Distortion", "Drum", "Dynamics", "EQ", "External",
    "Filter", "Generator", "Guitar", "Bass", "Mastering", "Microphone", "Modulation", "Network",
    "Piano", "Pitch Shift", "Restoration", "Reverb", "Sampler", "Spatial", "Surround", "Synth",
    "Tools", "Up-Downmix", "Vocals", "Mono", "Stereo", "Ambisonics", "OnlyRT",
    "OnlyOfflineProcess", "NoOfflineProcess", "OnlyARA", "Channel Strip", "Tuning", "Organ",
];

fn find_categories(data: &[u8], out: &mut BTreeSet<String>) {
    for prefix in [&b"Fx|"[..], b"Instrument|"] {
        for at in memmem::find_iter(data, prefix) {
            if let Some(text) = whole_string(data, at)
                && text.split('|').all(|p| KNOWN_CATEGORIES.contains(&p))
            {
                out.insert(text.to_string());
            }
        }
    }
}

/// A VST3 plugin describes itself in one place in its code, so the texts it uses there tend to
/// be stored together. One of them is always the same: the name of the class for effects and
/// instruments. Text close to it can be trusted where the same text elsewhere can't.
#[derive(Default)]
struct Nearby {
    categories: BTreeSet<String>,
    versions: BTreeSet<String>,
}

impl Nearby {
    const MARK: &[u8] = b"Audio Module Class\0";
    const REACH: usize = 256;

    fn search(&mut self, data: &[u8]) {
        for at in memmem::find_iter(data, Self::MARK) {
            let area = &data[at.saturating_sub(Self::REACH)..data.len().min(at + Self::MARK.len() + Self::REACH)];
            // The first and last pieces may be cut off.
            let mut pieces = area.split(|b| *b == 0).skip(1).peekable();
            while let Some(piece) = pieces.next() {
                let Ok(text) = std::str::from_utf8(piece) else { continue };
                if pieces.peek().is_none() {
                    break;
                }
                let parts: Vec<&str> = text.split('|').collect();
                if (parts.contains(&"Fx") || parts.contains(&"Instrument"))
                    && parts.iter().all(|p| KNOWN_CATEGORIES.contains(p))
                {
                    self.categories.insert(text.to_string());
                }
                let numbers: Vec<&str> = text.split('.').collect();
                if (3..=4).contains(&numbers.len())
                    && numbers.iter().all(|n| (1..=5).contains(&n.len()) && n.bytes().all(|b| b.is_ascii_digit()))
                {
                    self.versions.insert(text.to_string());
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const INFO: &str = r#"{
      "Name": "Comp", "Version": "1.4.0",
      "Factory Info": { "Vendor": "Acme Audio", "URL": "https://acme.example", },
      "Classes": [
        { "CID": "A", "Category": "Audio Module Class", "Name": "Acme Comp", "Vendor": "",
          "Version": "1.4.2", "SDKVersion": "VST 3.7.8", "Sub Categories": ["Fx", "Dynamics",], },
        { "CID": "B", "Category": "Component Controller Class", "Name": "Controller" },
      ],
    }"#;

    #[test]
    fn module_info_with_trailing_commas() {
        let mut m = Metadata::default();
        read_module_info(INFO, &mut m);
        assert_eq!(m.name.unwrap().value, "Acme Comp");
        assert_eq!(m.vendor.unwrap().value, "Acme Audio");
        assert_eq!(m.version.unwrap().value, "1.4.2");
        assert_eq!(m.sdk_version.unwrap().value, "3.7.8");
        assert_eq!(m.category.unwrap().value, "Fx|Dynamics");
        assert!(m.contains.is_empty());
    }

    #[test]
    fn several_plugins_in_one_file_get_no_single_category() {
        let two = INFO.replace("Component Controller Class", "Audio Module Class");
        let mut m = Metadata::default();
        read_module_info(&two, &mut m);
        assert_eq!(m.contains, ["Acme Comp", "Controller"]);
        assert!(m.category.is_none());
    }

    #[test]
    fn text_search_only_accepts_whole_known_strings() {
        let data = b"\0VST 3.6.14\0xVST 3.7.1\0VST 3.x\0Fx|Dynamics\0Fx|Nonsense\0some Fx|EQ\0";
        let (mut v, mut c) = (BTreeSet::new(), BTreeSet::new());
        find_sdk_versions(data, &mut v);
        find_categories(data, &mut c);
        assert_eq!(v.into_iter().collect::<Vec<_>>(), ["3.6.14"]);
        assert_eq!(c.into_iter().collect::<Vec<_>>(), ["Fx|Dynamics"]);
    }

    #[test]
    fn text_beside_the_class_name_settles_it() {
        let far = "x".repeat(400);
        let own = "\0Fx\x001.4.2\0Audio Module Class\0Comp\0";
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("a.vst3");
        fs::write(&file, format!("\0Fx|EQ\0Fx|Reverb\09.9.9\0{far}{own}{far}\0")).unwrap();
        let m = read(&file);
        assert_eq!(m.category, Field::new("Fx", Source::FileText));
        assert_eq!(m.version, Field::new("1.4.2", Source::FileText));
        // Several plugins in one file each have their own.
        fs::write(&file, format!("\0Fx|EQ\0{own}")).unwrap();
        assert!(read(&file).category.is_none());
    }

    #[test]
    fn copyright_notices_name_their_owner() {
        for (notice, owner) in [
            ("Copyright (C) 2015-2018 Acme DSP, LLC. All rights reserved.", Some("Acme DSP, LLC")),
            ("© Acme Audio 2021", Some("Acme Audio")),
            ("Copyright © 2020 by Jo Smith", Some("Jo Smith")),
            ("(c) 2019, 2020 Müller & Söhne", Some("Müller & Söhne")),
            ("Copyright ©2016-2019, Studio 42 Ltd.", Some("Studio 42 Ltd")),
            ("Copyright (C) 2010", None),
            ("Copyright (C) 2020 TODO: <Company name>", None),
            ("Made with care", None),
            ("", None),
        ] {
            assert_eq!(copyright_holder(notice).as_deref(), owner, "{notice}");
        }
    }

    #[test]
    fn ambiguous_text_is_left_blank() {
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("a.vst3");
        fs::write(&file, b"\0VST 3.6.14\0Fx|EQ\0Fx|Reverb\0").unwrap();
        let m = read(&file);
        assert_eq!(m.sdk_version.unwrap().value, "3.6.14");
        assert!(m.category.is_none());
    }

    #[test]
    fn technical_file_names_become_real_ones() {
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("maker_xy3a.vst3");
        fs::write(&file, b"\0XY-3A\0").unwrap();
        assert_eq!(read(&file).name, Field::new("XY-3A", Source::FileText));
        fs::write(&file, b"\0nothing useful\0").unwrap();
        assert_eq!(read(&file).name, None); // so the file name is shown unchanged
    }

    #[test]
    fn information_file_fills_the_gaps() {
        let dir = tempfile::tempdir().unwrap();
        let plugin = dir.path().join("maker_opto.vst3");
        let (code, res) = (plugin.join("Contents/x86_64-win"), plugin.join("Contents/Resources"));
        fs::create_dir_all(&code).unwrap();
        fs::create_dir_all(&res).unwrap();
        let json = r#"{"id":"maker_opto","short_name":"Mk Opto","bundle_name":"Maker Opto Plus",
            "name":"Opto Plus","author":"Maker Audio"}"#;
        fs::write(res.join("info.json"), json).unwrap();
        let binary = code.join("maker_opto.vst3");

        // Of several names, the one the plugin's own code uses wins.
        fs::write(&binary, b"\0Maker Opto Plus\0Fx|Dynamics\0").unwrap();
        let m = read(&plugin);
        assert_eq!(m.name.unwrap().value, "Maker Opto Plus");
        assert_eq!(m.vendor, Field::new("Maker Audio", Source::Manifest));
        assert_eq!(m.category.unwrap().value, "Fx|Dynamics");

        // If it uses none of them, the app shows the file name.
        fs::write(&binary, b"nothing useful").unwrap();
        assert_eq!(read(&plugin).name, None);
    }

    /// Uses a signed program that comes with Windows.
    #[cfg(windows)]
    #[test]
    fn signer_of_a_real_program() {
        let explorer = PathBuf::from(std::env::var_os("WINDIR").unwrap()).join("explorer.exe");
        assert_eq!(read_signer(&explorer), Field::new("Microsoft Corporation", Source::Signature));
        assert!(read(&explorer).vendor.unwrap().value.contains("Microsoft"));
    }

    #[test]
    fn audio_units_describe_themselves() {
        let dir = tempfile::tempdir().unwrap();
        let plugin = dir.path().join("Verb.component");
        fs::create_dir_all(plugin.join("Contents")).unwrap();
        let unit = |name: &str| format!("<dict><key>name</key><string>{name}</string><key>type</key><string>aufx</string></dict>");
        let write = |units: &str| {
            let text = format!(
                r#"<?xml version="1.0" encoding="UTF-8"?><plist version="1.0"><dict>
                <key>CFBundleShortVersionString</key><string>3.1</string>
                <key>AudioComponents</key><array>{units}</array></dict></plist>"#
            );
            fs::write(plugin.join("Contents/Info.plist"), text).unwrap();
        };
        write(&unit("Acme Audio: Big Verb"));
        let m = read(&plugin);
        assert_eq!(m.name, Field::new("Big Verb", Source::Description));
        assert_eq!(m.vendor.unwrap().value, "Acme Audio");
        assert_eq!((m.category.unwrap().value, m.version.unwrap().value), ("Fx".into(), "3.1".into()));

        write(&(unit("Acme Audio: One") + &unit("Acme Audio: Two")));
        let m = read(&plugin);
        assert_eq!(m.contains, ["One", "Two"]);
        assert_eq!((m.name, m.vendor.unwrap().value), (None, "Acme Audio".into()));
    }

    #[test]
    fn aax_code_is_found_and_has_no_vst_version() {
        let dir = tempfile::tempdir().unwrap();
        let plugin = dir.path().join("maker_verb.aaxplugin");
        let code = plugin.join("Contents/x64");
        fs::create_dir_all(&code).unwrap();
        fs::write(code.join("maker_verb.aaxplugin"), b"\0VST 3.7.9\0Maker Verb\0").unwrap();
        let m = read(&plugin);
        assert_eq!(m.name.unwrap().value, "Maker Verb");
        assert!(m.sdk_version.is_none());
    }

    #[test]
    fn junk_files_are_harmless() {
        let dir = tempfile::tempdir().unwrap();
        for (i, junk) in [&b""[..], b"MZ", b"MZ\0\0\0\0\0\0garbage", &[0xff; 4096]].iter().enumerate() {
            let file = dir.path().join(format!("{i}.vst3"));
            fs::write(&file, junk).unwrap();
            assert!(read_cached(&file, None, &MetaCache::default()).0.vendor.is_none());
        }
    }
}
