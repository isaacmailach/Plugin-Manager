//! Which plugins are highlighted, following the usual Windows list rules:
//! click for one, Ctrl+click to add or remove, Shift+click for everything in between.
//! The arrow keys do the same as a click on the row they reach.

use std::collections::HashSet;
use std::path::{Path, PathBuf};

#[derive(Default, Debug)]
pub struct Selection {
    chosen: HashSet<PathBuf>,
    /// Where a Shift+click range starts.
    anchor: Option<PathBuf>,
    /// The last one clicked or reached, where the arrow keys start.
    last: Option<PathBuf>,
}

impl Selection {
    /// `shown` is the list in its current order.
    pub fn click(&mut self, path: &Path, ctrl: bool, shift: bool, shown: &[PathBuf]) {
        let at = |wanted: &Path| shown.iter().position(|p| p == wanted);
        self.last = Some(path.into());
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

    /// The row the arrow keys start from: the last one used, or else the first selected one.
    pub fn current(&self, shown: &[PathBuf]) -> Option<usize> {
        let last = self.last.as_ref().and_then(|l| shown.iter().position(|p| p == l));
        last.or_else(|| shown.iter().position(|p| self.contains(p))).or((!shown.is_empty()).then_some(0))
    }

    /// Selects the plugin this many rows further, or everything up to it. If nothing on show is
    /// selected, it starts with the current row. Returns the row it ends up at.
    pub fn step(&mut self, rows: isize, extend: bool, shown: &[PathBuf]) -> Option<usize> {
        let from = self.current(shown)?;
        let none = !shown.iter().any(|p| self.contains(p));
        // Home and End go to the ends either way.
        let rows = if none && rows.unsigned_abs() < shown.len() { 0 } else { rows };
        let to = from.saturating_add_signed(rows).min(shown.len() - 1);
        if extend && !self.anchor.as_ref().is_some_and(|a| shown.contains(a)) {
            self.anchor = Some(shown[from].clone());
        }
        self.click(&shown[to], false, extend, shown);
        Some(to)
    }

    pub fn replace(&mut self, paths: impl IntoIterator<Item = PathBuf>) {
        self.chosen = paths.into_iter().collect();
    }

    pub fn clear(&mut self) {
        // The arrow keys go on from where they were.
        *self = Selection { last: self.last.take(), ..Selection::default() };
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
    fn arrow_keys_move_and_extend() {
        let (list, mut s) = (list(), Selection::default());
        let mut step = |rows, extend| {
            let at = s.step(rows, extend, &list).unwrap();
            format!("{} {at}", chosen(&s))
        };
        assert_eq!(step(1, false), "a 0", "nothing was selected, so it starts with the first");
        assert_eq!(step(1, false), "b 1");
        assert_eq!(step(1, true), "bc 2");
        assert_eq!(step(1, true), "bcd 3");
        assert_eq!(step(-1, true), "bc 2");
        assert_eq!(step(-2, true), "ab 0", "the range still starts at b");
        assert_eq!(step(1000, true), "bcde 4");
        assert_eq!(step(1, false), "e 4", "there's no row after the last");
        assert_eq!(step(-1000, false), "a 0");
    }

    #[test]
    fn arrow_keys_go_on_from_the_last_plugin_on_show() {
        let (list, mut s) = (list(), Selection::default());
        s.click(Path::new("c"), false, false, &list);
        s.clear();
        assert_eq!((s.step(1, false, &list), chosen(&s)), (Some(2), "c".into()));
        // A filter hides it.
        assert_eq!((s.step(1, false, &list[3..]), chosen(&s)), (Some(0), "d".into()));
        s.click(Path::new("a"), false, false, &list);
        assert_eq!((s.step(1, true, &list[1..]), chosen(&s)), (Some(0), "b".into()));
        assert_eq!(s.step(1, false, &[]), None);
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
