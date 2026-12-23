//! Better names for plugins whose files are called things like `uaudio_pultec_eqp-1a`.
//!
//! The real name is often stored as text in the plugin file. A text only counts if it has
//! the same letters and digits as the file name, so this can't pick up an unrelated name.

/// Makers' prefixes that aren't part of the product's name.
const PREFIXES: [&str; 1] = ["uaudio_"];
const INITIALS: [&str; 3] = ["ua", "eq", "api"];

/// Lowercase with underscores: a name meant for computers.
pub fn is_technical(stem: &str) -> bool {
    stem.contains('_') && !stem.contains(' ') && !stem.chars().any(char::is_uppercase)
}

fn product_part(stem: &str) -> &str {
    PREFIXES.iter().find_map(|p| stem.strip_prefix(p)).unwrap_or(stem)
}

fn squash(s: &str) -> String {
    s.chars().filter(|c| c.is_alphanumeric()).flat_map(char::to_lowercase).collect()
}

/// Collects possible spellings of one plugin's name and keeps the best.
pub struct NameSearch {
    keys: Vec<String>,
    best: Option<(u32, String)>,
}

impl NameSearch {
    pub fn new(stem: &str) -> NameSearch {
        let product = squash(product_part(stem));
        // Universal Audio's own labels for its plugins, which may come before the name.
        let mut keys = vec![squash(stem), format!("uad{product}"), format!("uadx{product}"), product];
        keys.retain(|k| k.len() >= 4);
        NameSearch { keys, best: None }
    }

    pub fn offer(&mut self, text: &str) {
        let text = text.trim();
        let has_upper = text.chars().any(char::is_uppercase);
        let plain = text.chars().all(|c| c.is_alphanumeric() || " -+&'.".contains(c));
        if !has_upper || !plain || !self.keys.contains(&squash(text)) {
            return;
        }
        // "Pure Plate" beats "PURE PLATE", which beats "PurePlate".
        let separators = text.chars().filter(|c| !c.is_alphanumeric()).count() as u32;
        let score = separators * 2 + u32::from(text.chars().any(char::is_lowercase));
        if self.best.as_ref().is_none_or(|(s, _)| score > *s) {
            self.best = Some((score, text.to_string()));
        }
    }

    /// Looks through text separated by zero bytes, which is how programs store it.
    pub fn search(&mut self, data: &[u8]) {
        for piece in data.split(|b| *b == 0) {
            if (3..=64).contains(&piece.len())
                && let Ok(text) = std::str::from_utf8(piece)
            {
                self.offer(text);
            }
        }
    }

    pub fn finish(self) -> Option<String> {
        self.best.map(|b| b.1)
    }
}

/// `uaudio_teletronix_la-2a_silver` becomes `Teletronix LA-2A Silver`.
pub fn tidy(stem: &str) -> String {
    let word = |w: &str| {
        let no_vowels = w.len() <= 3 && !w.contains(['a', 'e', 'i', 'o', 'u', 'y']);
        if no_vowels || INITIALS.contains(&w) || w.contains(|c: char| c.is_ascii_digit()) {
            return w.to_uppercase();
        }
        let mut letters = w.chars();
        letters.next().map_or(String::new(), |c| c.to_uppercase().chain(letters).collect())
    };
    let words: Vec<String> =
        product_part(stem).split('_').filter(|w| !w.is_empty()).map(word).collect();
    words.join(" ")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn tidied_names_from_a_real_folder() {
        for (file, name) in [
            ("uaudio_galaxy_tape_echo", "Galaxy Tape Echo"),
            ("uaudio_la3a", "LA3A"),
            ("uaudio_pultec_eqp-1a", "Pultec EQP-1A"),
            ("uaudio_pultec_hlf-3c", "Pultec HLF-3C"),
            ("uaudio_teletronix_la-2a_silver", "Teletronix LA-2A Silver"),
            ("uaudio_teletronix_la-2a_tc", "Teletronix LA-2A TC"),
            ("uaudio_topline_vocal_tune", "Topline Vocal Tune"),
            ("uaudio_ua_1176", "UA 1176"),
        ] {
            assert!(is_technical(file));
            assert_eq!(tidy(file), name);
        }
    }

    #[test]
    fn normal_names_are_left_alone() {
        for name in ["Pro-Q 3", "Serum", "ValhallaRoom", "My_Plugin", "ozone"] {
            assert!(!is_technical(name), "{name}");
        }
    }

    #[test]
    fn finds_the_best_spelling_of_the_same_name() {
        let mut s = NameSearch::new("uaudio_la3a");
        s.search(b"\0Teletronix\0uaudio_la3a\0LA3A\0LA-3A\0LA-2A\0");
        assert_eq!(s.finish().unwrap(), "LA-3A");

        let mut s = NameSearch::new("uaudio_polymax");
        s.search(b"\0UADx PolyMAX\0PolyMAX is great\0PolyMAX\0");
        assert_eq!(s.finish().unwrap(), "UADx PolyMAX");

        let mut s = NameSearch::new("uaudio_pure_plate");
        s.search(b"\0Reverb\0pure_plate\0Pure Plate/Main\0");
        assert_eq!(s.finish(), None);
    }
}
