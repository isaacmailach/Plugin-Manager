//! Finds the real name of a plugin whose file is called something like `maker_some_plugin`.
//!
//! The name may be stored as text in the plugin file. A text only counts if it has the same
//! letters and digits as the file name, or if it's a name from the plugin's information file,
//! so this can't pick up an unrelated name. There are
//! deliberately no rules for particular makers or plugins here: if nothing is found, the app
//! shows the file name as it is.

/// Lowercase with underscores: a name meant for computers.
pub fn is_technical(stem: &str) -> bool {
    stem.contains('_') && !stem.contains(' ') && !stem.chars().any(char::is_uppercase)
}

fn squash(s: &str) -> String {
    s.chars().filter(|c| c.is_alphanumeric()).flat_map(char::to_lowercase).collect()
}

/// Collects possible spellings of one plugin's name and keeps the best.
pub struct NameSearch {
    keys: Vec<String>,
    best: Option<(u32, String)>,
    /// Names from an information file, and whether the plugin's code uses each one too.
    /// The one it uses is normally what a DAW shows.
    hints: Vec<(String, bool)>,
}

impl NameSearch {
    pub fn new(stem: &str, hints: Vec<String>) -> NameSearch {
        // The first word is often the maker's, and not part of the plugin's name.
        let without_first = stem.split_once('_').map_or("", |(_, rest)| rest);
        let mut keys = vec![squash(stem), squash(without_first)];
        keys.retain(|k| k.len() >= 4);
        NameSearch { keys, best: None, hints: hints.into_iter().map(|h| (h, false)).collect() }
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
                for hint in self.hints.iter_mut().filter(|h| h.0 == text) {
                    hint.1 = true;
                }
                self.offer(text);
            }
        }
    }

    pub fn finish(self) -> Option<String> {
        let confirmed = self.hints.into_iter().filter(|h| h.1).map(|h| h.0);
        confirmed.max_by_key(String::len).or(self.best.map(|b| b.1))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_technical_names_need_a_search() {
        assert!(is_technical("maker_tape_echo"));
        for name in ["Pro-Q 3", "Serum", "ValhallaRoom", "My_Plugin", "ozone"] {
            assert!(!is_technical(name), "{name}");
        }
    }

    #[test]
    fn finds_the_best_spelling_of_the_same_name() {
        let mut s = NameSearch::new("maker_xy3a", vec![]);
        s.search(b"\0Maker\0maker_xy3a\0XY3A\0XY-3A\0XY-2A\0");
        assert_eq!(s.finish().unwrap(), "XY-3A");

        let mut s = NameSearch::new("maker_pure_plate", vec![]);
        s.search(b"\0Reverb\0pure_plate\0Pure Plate/Main\0");
        assert_eq!(s.finish(), None);
    }
}
