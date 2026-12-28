//! Reads LV2 plugins. Each is a folder of description files written in Turtle, a format
//! that states facts as subject, property and value. No code needs to run to read them.

use crate::model::{Field, Metadata, Source};
use oxttl::TurtleParser;
use oxrdf::{NamedOrBlankNode, Term};
use std::collections::{BTreeSet, HashMap};
use std::fs::File;
use std::io::{BufReader, ErrorKind, Read};
use std::path::Path;

/// Stands in for the plugin's folder, so that file names in it become full addresses.
const BASE: &str = "http://bundle.invalid/";
const LV2: &str = "http://lv2plug.in/ns/lv2core#";
const DOAP: &str = "http://usefulinc.com/ns/doap#";
const TYPE: &str = "http://www.w3.org/1999/02/22-rdf-syntax-ns#type";
const SEE_ALSO: &str = "http://www.w3.org/2000/01/rdf-schema#seeAlso";
const PERSON_NAME: &str = "http://xmlns.com/foaf/0.1/name";
const MAX_FILE: u64 = 8 * 1024 * 1024;

#[derive(Default)]
struct Facts {
    /// Subject and property to values.
    all: HashMap<(String, String), Vec<String>>,
    subjects: Vec<String>,
}

impl Facts {
    /// Adds a file's facts. A mistake in the file ends it there, keeping what came before.
    fn load(&mut self, bundle: &Path, name: &str) {
        let Ok(file) = File::open(bundle.join(name)) else { return };
        let Ok(parser) = TurtleParser::new().with_base_iri(BASE) else { return };
        // Unnamed things are only meaningful within one file.
        let unnamed = |id: &str| format!("_:{name}:{id}");
        for fact in parser.for_reader(BufReader::new(file.take(MAX_FILE))) {
            let Ok(fact) = fact else { break };
            let subject = match &fact.subject {
                NamedOrBlankNode::NamedNode(n) => n.as_str().to_string(),
                NamedOrBlankNode::BlankNode(b) => unnamed(b.as_str()),
            };
            let value = match &fact.object {
                Term::NamedNode(n) => n.as_str().to_string(),
                Term::BlankNode(b) => unnamed(b.as_str()),
                Term::Literal(l) => {
                    // Translations would otherwise compete with the original.
                    if l.language().is_some_and(|lang| !lang.starts_with("en")) {
                        continue;
                    }
                    l.value().to_string()
                }
            };
            let key = (subject.clone(), fact.predicate.as_str().to_string());
            if key.1 == TYPE {
                self.subjects.push(subject);
            }
            self.all.entry(key).or_default().push(value);
        }
    }

    fn get(&self, subject: &str, property: &str) -> &[String] {
        self.all.get(&(subject.into(), property.into())).map_or(&[], Vec::as_slice)
    }

    fn plugins(&self) -> Vec<String> {
        let kind = format!("{LV2}Plugin");
        let mut found: Vec<String> =
            self.subjects.iter().filter(|s| self.get(s, TYPE).contains(&kind)).cloned().collect();
        found.sort();
        found.dedup();
        found
    }

    fn vendor(&self, plugin: &str) -> Option<String> {
        let mut about = vec![plugin.to_string()];
        about.extend_from_slice(self.get(plugin, &format!("{LV2}project")));
        ["maintainer", "developer"].iter().find_map(|role| {
            about
                .iter()
                .flat_map(|a| self.get(a, &format!("{DOAP}{role}")))
                .flat_map(|who| self.get(who, PERSON_NAME))
                .find(|name| !name.trim().is_empty())
                .cloned()
        })
    }

    fn version(&self, plugin: &str) -> Option<String> {
        let part = |name: &str| self.get(plugin, &format!("{LV2}{name}")).first().cloned();
        Some(format!("{}.{}", part("minorVersion")?, part("microVersion").unwrap_or("0".into())))
    }

    fn category(&self, plugin: &str) -> Option<String> {
        self.get(plugin, TYPE)
            .iter()
            .filter_map(|t| t.strip_prefix(LV2)?.strip_suffix("Plugin"))
            .find_map(category)
            .map(String::from)
    }
}

/// LV2's categories in the words used for the other formats.
fn category(lv2: &str) -> Option<&'static str> {
    Some(match lv2 {
        "Instrument" | "Oscillator" => "Instrument",
        "Generator" => "Generator",
        "Compressor" | "Dynamics" | "Envelope" | "Expander" | "Gate" | "Limiter" => "Dynamics",
        "EQ" | "MultiEQ" | "ParaEQ" => "EQ",
        "Allpass" | "Bandpass" | "Comb" | "Filter" | "Highpass" | "Lowpass" => "Filter",
        "Chorus" | "Flanger" | "Modulator" | "Phaser" => "Modulation",
        "Distortion" | "Waveshaper" => "Distortion",
        "Delay" => "Delay",
        "Reverb" => "Reverb",
        "Pitch" => "Pitch Shift",
        "Spatial" => "Spatial",
        "Analyser" => "Analyzer",
        "Amplifier" | "Constant" | "Converter" | "Function" | "Mixer" | "Utility" => "Tools",
        "MIDI" => "MIDI",
        "Simulator" | "Spectral" => "Fx",
        _ => return None,
    })
}

/// Folders ending in `.lv2` can also hold presets or parts of LV2 itself.
/// One that can't be opened counts, or a locked plugin would be missing without a word.
pub fn has_plugin(bundle: &Path) -> bool {
    if File::open(bundle.join("manifest.ttl")).is_err_and(|e| e.kind() == ErrorKind::PermissionDenied) {
        return true;
    }
    let mut facts = Facts::default();
    facts.load(bundle, "manifest.ttl");
    !facts.plugins().is_empty()
}

pub fn read(bundle: &Path) -> Metadata {
    let mut facts = Facts::default();
    facts.load(bundle, "manifest.ttl");
    let plugins = facts.plugins();
    let more: BTreeSet<String> = plugins
        .iter()
        .flat_map(|p| facts.get(p, SEE_ALSO))
        .filter_map(|f| f.strip_prefix(BASE))
        .filter(|f| f.ends_with(".ttl") && !f.contains(['/', '\\', ':']))
        .map(|f| f.replace("%20", " "))
        .collect();
    for file in more {
        facts.load(bundle, &file);
    }

    // For a group of plugins, only what they all agree on describes the group.
    let shared = |get: &dyn Fn(&str) -> Option<String>| -> Option<Field> {
        let values: BTreeSet<Option<String>> = plugins.iter().map(|p| get(p)).collect();
        let only = values.into_iter().next().filter(|_| {
            plugins.iter().map(|p| get(p)).collect::<BTreeSet<_>>().len() == 1
        })?;
        Field::new(only?, Source::Description)
    };
    let mut meta = Metadata {
        vendor: shared(&|p| facts.vendor(p)),
        version: shared(&|p| facts.version(p)),
        category: shared(&|p| facts.category(p)),
        ..Default::default()
    };
    let name = |p: &String| facts.get(p, &format!("{DOAP}name")).first().cloned();
    match plugins.as_slice() {
        [one] => meta.name = Field::new(name(one).unwrap_or_default(), Source::Description),
        many => {
            meta.contains = many.iter().filter_map(name).collect();
            meta.contains.sort();
        }
    }
    meta
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;

    const PREFIXES: &str = "@prefix lv2: <http://lv2plug.in/ns/lv2core#> .
@prefix doap: <http://usefulinc.com/ns/doap#> .
@prefix foaf: <http://xmlns.com/foaf/0.1/> .
@prefix rdfs: <http://www.w3.org/2000/01/rdf-schema#> .\n";

    fn bundle(files: &[(&str, &str)]) -> (tempfile::TempDir, std::path::PathBuf) {
        let tmp = tempfile::tempdir().unwrap();
        let dir = tmp.path().join("my plugin.lv2");
        fs::create_dir(&dir).unwrap();
        for (name, text) in files {
            fs::write(dir.join(name), format!("{PREFIXES}{text}")).unwrap();
        }
        (tmp, dir)
    }

    #[test]
    fn reads_a_plugin() {
        let (_tmp, dir) = bundle(&[
            ("manifest.ttl", "<urn:verb> a lv2:Plugin ; lv2:binary <v.so> ; rdfs:seeAlso <verb.ttl> ."),
            (
                "verb.ttl",
                "<urn:verb> a lv2:Plugin, lv2:ReverbPlugin ; doap:name \"Big Verb\", \"Großer Hall\"@de ;
                 lv2:minorVersion 2 ; lv2:microVersion 4 ;
                 doap:maintainer [ foaf:name \"Acme\" ; foaf:homepage <http://x> ] .",
            ),
        ]);
        assert!(has_plugin(&dir));
        let m = read(&dir);
        assert_eq!(m.name, Field::new("Big Verb", Source::Description));
        assert_eq!(m.vendor.unwrap().value, "Acme");
        assert_eq!(m.version.unwrap().value, "2.4");
        assert_eq!(m.category.unwrap().value, "Reverb");
        assert!(m.contains.is_empty());
    }

    #[test]
    fn a_group_keeps_only_what_its_plugins_share() {
        let (_tmp, dir) = bundle(&[(
            "manifest.ttl",
            "<urn:p> doap:developer [ foaf:name \"Acme\" ] .
             <urn:a> a lv2:Plugin, lv2:DelayPlugin ; doap:name \"A\" ; lv2:project <urn:p> .
             <urn:b> a lv2:Plugin, lv2:ReverbPlugin ; doap:name \"B\" ; lv2:project <urn:p> .",
        )]);
        let m = read(&dir);
        assert_eq!(m.contains, ["A", "B"]);
        assert_eq!(m.vendor.unwrap().value, "Acme");
        assert!(m.name.is_none() && m.category.is_none() && m.version.is_none());
    }

    #[test]
    fn preset_folders_and_damaged_files_are_not_plugins() {
        let (_tmp, dir) = bundle(&[("manifest.ttl", "<urn:x> a <urn:Preset> .")]);
        assert!(!has_plugin(&dir));
        let (_tmp, dir) = bundle(&[("manifest.ttl", "<urn:x> a lv2:Plugin . <<<oops")]);
        assert!(has_plugin(&dir), "what came before the mistake still counts");
        assert!(!has_plugin(Path::new("/nowhere.lv2")));
    }
}
