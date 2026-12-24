//! Which plugins are highlighted, following the usual Windows list rules:
//! click for one, Ctrl+click to add or remove, Shift+click for everything in between.

use std::collections::HashSet;
use std::path::{Path, PathBuf};

#[derive(Default, Debug)]
pub struct Selection {
    chosen: HashSet<PathBuf>,
    /// Where a Shift+click range starts.
    anchor: Option<PathBuf>,
}

impl Selection {
    /// `shown` is the list in its current order.
    pub fn click(&mut self, path: &Path, ctrl: bool, shift: bool, shown: &[PathBuf]) {
        let at = |wanted: &Path| shown.iter().position(|p| p == wanted);
        if shift && let (Some(a), Some(b)) = (self.anchor.as_deref().and_then(at), at(path)) {
            if !ctrl {
                self.chosen.clear();
            }
            self.chosen.extend(shown[a.min(b)..=a.max(b)].iter().cloned());
            return; // the start stays put, so the range can be adjusted
        }
        if ctrl {
            if !self.chosen.remove(path) {
                self.chosen.insert(path.into());
            }
        } else {
            self.chosen = [path.into()].into();
        }
        self.anchor = Some(path.into());
    }

    pub fn replace(&mut self, paths: impl IntoIterator<Item = PathBuf>) {
        self.chosen = paths.into_iter().collect();
    }

    pub fn clear(&mut self) {
        *self = Selection::default();
    }

    /// Hidden plugins must not be changed by accident, so a group only keeps what's on show.
    /// A single plugin stays, so its details don't vanish while you search.
    pub fn keep_shown(&mut self, shown: &[PathBuf]) {
        if self.chosen.len() > 1 {
            let shown: HashSet<&PathBuf> = shown.iter().collect();
            self.chosen.retain(|p| shown.contains(p));
        }
    }

    pub fn contains(&self, path: &Path) -> bool {
        self.chosen.contains(path)
    }

    pub fn len(&self) -> usize {
        self.chosen.len()
    }

    /// The plugin to show details for, when exactly one is chosen.
    pub fn single(&self) -> Option<&PathBuf> {
        self.chosen.iter().next().filter(|_| self.chosen.len() == 1)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn list() -> Vec<PathBuf> {
        ["a", "b", "c", "d", "e"].map(PathBuf::from).to_vec()
    }
    fn chosen(s: &Selection) -> String {
        list().iter().filter(|p| s.contains(p)).map(|p| p.to_string_lossy().into_owned()).collect()
    }

    #[test]
    fn clicks_follow_the_usual_rules() {
        let (list, mut s) = (list(), Selection::default());
        let mut click = |p: &str, ctrl, shift| {
            s.click(Path::new(p), ctrl, shift, &list);
            chosen(&s)
        };
        assert_eq!(click("b", false, false), "b");
        assert_eq!(click("d", false, true), "bcd");
        assert_eq!(click("a", false, true), "ab", "the range still starts at b");
        assert_eq!(click("e", true, false), "abe");
        assert_eq!(click("a", true, false), "be");
        assert_eq!(click("c", false, false), "c");
    }

    #[test]
    fn hidden_plugins_leave_a_group_but_not_a_single_choice() {
        let (list, mut s) = (list(), Selection::default());
        s.replace(list.clone());
        s.keep_shown(&list[1..3]);
        assert_eq!(chosen(&s), "bc");
        s.click(Path::new("a"), false, false, &list);
        s.keep_shown(&list[1..3]);
        assert_eq!(chosen(&s), "a");
    }

    #[test]
    fn shift_click_with_no_visible_start_is_a_plain_click() {
        let (list, mut s) = (list(), Selection::default());
        s.click(Path::new("a"), false, false, &list);
        s.click(Path::new("d"), false, true, &list[2..]);
        assert_eq!(chosen(&s), "d");
    }
}
