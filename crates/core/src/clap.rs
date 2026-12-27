//! Reads the description inside a CLAP plugin.
//!
//! CLAP has no information file. Its standard is a table in the program with the plugin's
//! name, maker, version and features, which can be read without running anything when the
//! maker filled it in ahead of time. Some fill it in as the plugin starts, but still list the
//! features ahead of time, which is enough for the category.

use crate::model::{Metadata, Source, agreed};
use object::{Object, ObjectSection, RelocationTarget, SectionKind};
use std::collections::{BTreeSet, HashMap};

/// The standard says a plugin must list at least one of these.
const MAIN: [(&str, &str); 5] = [
    ("instrument", "Instrument"),
    ("audio-effect", "Fx"),
    ("note-effect", "MIDI"),
    ("note-detector", "Analyzer"),
    ("analyzer", "Analyzer"),
];
/// CLAP's other features in the words used for the other formats.
const MORE: [(&str, &str); 24] = [
    ("synthesizer", "Synth"),
    ("sampler", "Sampler"),
    ("drum", "Drum"),
    ("drum-machine", "Drum"),
    ("filter", "Filter"),
    ("phaser", "Modulation"),
    ("chorus", "Modulation"),
    ("flanger", "Modulation"),
    ("tremolo", "Modulation"),
    ("equalizer", "EQ"),
    ("de-esser", "Dynamics"),
    ("compressor", "Dynamics"),
    ("expander", "Dynamics"),
    ("gate", "Dynamics"),
    ("limiter", "Dynamics"),
    ("transient-shaper", "Dynamics"),
    ("distortion", "Distortion"),
    ("delay", "Delay"),
    ("reverb", "Reverb"),
    ("pitch-shifter", "Pitch Shift"),
    ("pitch-correction", "Pitch Shift"),
    ("restoration", "Restoration"),
    ("mastering", "Mastering"),
    ("utility", "Tools"),
];
const MOST_FEATURES: u64 = 32;

/// A 64-bit program as it would be laid out in memory.
struct Program<'a> {
    sections: Vec<(u64, &'a [u8])>,
    /// Addresses that Linux fills in when it loads the program.
    filled_in: HashMap<u64, u64>,
}

impl<'a> Program<'a> {
    fn bytes(&self, address: u64) -> Option<&'a [u8]> {
        // One section can end exactly where the next begins, so an empty rest doesn't count.
        let rest = |(start, data): &(u64, &'a [u8])| data.get(address.checked_sub(*start)? as usize..);
        self.sections.iter().filter_map(rest).find(|rest| !rest.is_empty())
    }

    fn pointer(&self, address: u64) -> Option<u64> {
        if let Some(target) = self.filled_in.get(&address) {
            return Some(*target);
        }
        Some(u64::from_le_bytes(self.bytes(address)?.get(..8)?.try_into().ok()?))
    }

    fn text(&self, address: u64) -> Option<&'a str> {
        let data = self.bytes(address)?;
        let end = memchr::memchr(0, &data[..data.len().min(256)])?;
        std::str::from_utf8(&data[..end]).ok().filter(|t| !t.chars().any(char::is_control))
    }

    fn text_at(&self, address: u64) -> Option<&'a str> {
        self.text(self.pointer(address)?)
    }

    /// A list of features ends with an empty address.
    fn features(&self, list: u64) -> Option<BTreeSet<&'a str>> {
        let mut found = BTreeSet::new();
        for i in 0..MOST_FEATURES {
            let item = self.pointer(list + i * 8)?;
            if item == 0 {
                break;
            }
            found.insert(self.text(item).filter(|t| !t.is_empty() && !t.contains(' '))?);
        }
        MAIN.iter().any(|(name, _)| found.contains(name)).then_some(found)
    }
}

fn category(features: &BTreeSet<&str>) -> String {
    let mut parts: Vec<&str> = Vec::new();
    for (name, word) in MAIN.iter().chain(&MORE) {
        if features.contains(name) && !parts.contains(word) {
            parts.push(word);
        }
    }
    parts.join("|")
}

pub fn read(bytes: &[u8], meta: &mut Metadata) {
    let Ok(file) = object::File::parse(bytes) else { return };
    if !file.is_64() || !file.is_little_endian() {
        return;
    }
    let mut program = Program { sections: Vec::new(), filled_in: HashMap::new() };
    // Only sections that can hold addresses are searched, but the text can be in any of them.
    let mut tables = Vec::new();
    for section in file.sections() {
        let Ok(data) = section.data() else { continue };
        let kind = section.kind();
        if matches!(kind, SectionKind::Data | SectionKind::ReadOnlyData | SectionKind::ReadOnlyDataWithRel) {
            tables.push((section.address(), data.len() as u64));
        }
        if section.address() != 0 && !data.is_empty() {
            program.sections.push((section.address(), data));
        }
    }
    for (address, r) in file.dynamic_relocations().into_iter().flatten() {
        if r.target() == RelocationTarget::Absolute {
            program.filled_in.insert(address, r.addend() as u64);
        }
    }

    describe(&program, &tables, meta);
}

fn describe(program: &Program, tables: &[(u64, u64)], meta: &mut Metadata) {
    let (mut names, mut vendors, mut versions) = (BTreeSet::new(), Vec::new(), Vec::new());
    let mut described = Vec::new();
    let mut listed = Vec::new();
    for &(start, size) in tables {
        let mut in_list = false;
        for at in (start.next_multiple_of(8)..(start + size).saturating_sub(7)).step_by(8) {
            // A list is read from its first item, so the rest of it is skipped.
            let item = program.text_at(at).is_some_and(|t| !t.is_empty());
            if item && !in_list {
                listed.extend(program.features(at).map(|f| category(&f)));
            }
            in_list = item;
            let Some((name, vendor, version, features)) = description(program, at) else { continue };
            if names.insert(name.to_string()) {
                vendors.push(vendor.to_string());
                versions.push(version.to_string());
                described.push(category(&features));
            }
        }
    }

    let source = Source::Description;
    let categories = if names.is_empty() { listed } else { described };
    meta.category = agreed(categories, source);
    meta.vendor = agreed(vendors, source);
    // On a Mac, the version may already be known from the plugin's folder.
    meta.version = agreed(versions, source).or(meta.version.take());
    if names.len() > 1 {
        meta.contains = names.into_iter().collect();
    } else {
        meta.name = agreed(names, source);
    }
}

/// The table starts with the CLAP version as three numbers and a gap. The addresses of the
/// id, name, maker, three links, version, description and features follow.
fn description<'a>(p: &Program<'a>, at: u64) -> Option<(&'a str, &'a str, &'a str, BTreeSet<&'a str>)> {
    let head = p.bytes(at)?.get(..16)?;
    let number = |i: usize| u32::from_le_bytes([head[i], head[i + 1], head[i + 2], head[i + 3]]);
    if number(0) != 1 || number(4) > 99 || number(8) > 99 || number(12) != 0 {
        return None;
    }
    p.text_at(at + 16).filter(|id| !id.is_empty())?;
    let name = p.text_at(at + 24).filter(|name| !name.is_empty())?;
    let optional = |offset: u64| p.text_at(at + offset).unwrap_or_default();
    Some((name, optional(32), optional(64), p.features(p.pointer(at + 80)?)?))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::model::Field;

    const TABLES: u64 = 0x1000;
    const TEXTS: u64 = 0x2000;

    /// Lays out plugins as name, maker, version and features. A plugin without a name only
    /// lists its features.
    fn lay_out(plugins: &[(&str, &str, &str, &[&str])]) -> (Vec<u8>, Vec<u8>) {
        let (mut tables, mut texts) = (vec![0; 8], Vec::new());
        let mut text = |t: &str| {
            let at = TEXTS + texts.len() as u64;
            texts.extend_from_slice(t.as_bytes());
            texts.push(0);
            at
        };
        for (name, vendor, version, features) in plugins {
            let list = TABLES + tables.len() as u64;
            for feature in *features {
                tables.extend(text(feature).to_le_bytes());
            }
            tables.extend([0; 8]);
            if name.is_empty() {
                continue;
            }
            for n in [1u32, 2, 2, 0] {
                tables.extend(n.to_le_bytes());
            }
            for t in ["com.acme", name, vendor, "", "", "", version, ""] {
                tables.extend(text(t).to_le_bytes());
            }
            tables.extend(list.to_le_bytes());
        }
        (tables, texts)
    }

    fn read_all(plugins: &[(&str, &str, &str, &[&str])]) -> Metadata {
        let (tables, texts) = lay_out(plugins);
        let program = Program {
            sections: vec![(TABLES, &tables), (TEXTS, &texts)],
            filled_in: HashMap::new(),
        };
        let mut meta = Metadata { version: Field::new("0.1", Source::FileDetails), ..Default::default() };
        describe(&program, &[(TABLES, tables.len() as u64)], &mut meta);
        meta
    }

    fn value(field: Option<Field>) -> String {
        field.map_or(String::new(), |f| f.value)
    }

    #[test]
    fn reads_the_table() {
        let m = read_all(&[("Big Verb", "Acme", "2.1.0", &["audio-effect", "reverb", "stereo"])]);
        assert_eq!((value(m.name), value(m.vendor), value(m.version)), ("Big Verb".into(), "Acme".into(), "2.1.0".into()));
        assert_eq!(value(m.category), "Fx|Reverb");
        assert!(m.contains.is_empty());
    }

    #[test]
    fn a_group_keeps_only_what_its_plugins_share() {
        let m = read_all(&[
            ("One", "Acme", "1.0", &["audio-effect", "reverb"]),
            ("Two", "Acme", "1.1", &["instrument"]),
        ]);
        assert_eq!(m.contains, ["One", "Two"]);
        assert_eq!(value(m.vendor), "Acme");
        assert!(m.name.is_none() && m.category.is_none());
        assert_eq!(value(m.version), "0.1", "what was already known is kept");
    }

    #[test]
    fn features_alone_give_the_category() {
        let m = read_all(&[("", "", "", &["stereo", "note-effect"])]);
        assert_eq!(value(m.category), "MIDI");
        let m = read_all(&[("", "", "", &["reverb", "stereo"])]);
        assert!(m.category.is_none(), "a list without a main feature isn't CLAP's");
        let m = read_all(&[("", "", "", &["instrument"]), ("", "", "", &["audio-effect"])]);
        assert!(m.category.is_none(), "two answers are no answer");
    }
}
