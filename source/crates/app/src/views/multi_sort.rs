//! Sorting a list on up to three keys (sort by, then by, then by), each in one of two directions, and the window that
//! chooses them. The Catalogue explorer, the Builders Club explorer and the Catalogue manager's lists use it, each with
//! its own keys.

use std::cmp::Ordering;

use eframe::egui::{self, RichText};

use crate::gui::theme::Palette;
use crate::gui::widgets;
use crate::i18n::t;

/// A key a list can be sorted on.
pub trait Field: Copy + PartialEq + std::fmt::Debug + 'static {
    fn label(self) -> &'static str;
    /// The two directions, the usual one first.
    fn directions(self) -> [&'static str; 2];
}

/// Up to three keys, each the usual way (false) or the other way (true). Empty rows sit at the end.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Sort<K>(pub [Option<(K, bool)>; 3]);

impl<K: Field> Sort<K> {
    /// From a list of keys (the fourth and later are left out).
    pub fn of(keys: &[(K, bool)]) -> Self {
        Sort([keys.first().copied(), keys.get(1).copied(), keys.get(2).copied()])
    }

    pub fn keys(&self) -> impl Iterator<Item = (K, bool)> + '_ {
        self.0.iter().flatten().copied()
    }

    pub fn is_empty(&self) -> bool {
        self.0[0].is_none()
    }

    /// "Price, cheapest first, then HC, HC first": for a status line.
    pub fn describe(&self) -> String {
        self.keys().map(|(key, down)| format!("{}, {}", key.label(), key.directions()[down as usize])).collect::<Vec<_>>().join(t(", then "))
    }

    /// `a` against `b` on the keys in turn; `compare` gives one key's usual order.
    pub fn compare<T>(&self, a: &T, b: &T, compare: impl Fn(&T, &T, K) -> Ordering) -> Ordering {
        let mut order = Ordering::Equal;
        for (key, down) in self.keys() {
            if order != Ordering::Equal {
                break;
            }
            let next = compare(a, b, key);
            order = if down { next.reverse() } else { next };
        }
        order
    }

    /// Sorts `items` in place; equal ones keep the order they had.
    pub fn apply<T>(&self, items: &mut [T], compare: impl Fn(&T, &T, K) -> Ordering) {
        items.sort_by(|a, b| self.compare(a, b, &compare));
    }
}

/// Text keys compare case blind, without making lowercase copies (lists are sorted again each frame).
pub fn text(a: &str, b: &str) -> Ordering {
    a.chars().flat_map(char::to_lowercase).cmp(b.chars().flat_map(char::to_lowercase))
}

/// The directions of a name: A to Z, Z to A.
pub fn alphabetical() -> [&'static str; 2] {
    [t("A to Z"), t("Z to A")]
}

/// The directions of a number: low to high, high to low.
pub fn numeric() -> [&'static str; 2] {
    [t("low to high"), t("high to low")]
}

/// What the window did this frame.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Outcome<K> {
    Open,
    Apply(Sort<K>),
    Close,
}

/// The sort window: Sort by / Then by / Then by, each a key and a direction. `keys`: the keys this list has; `id`: a
/// name of its own; `title` and `button`: what it sorts ("Sort 12 offers").
pub fn window<K: Field>(ctx: &egui::Context, palette: &Palette, id: &str, title: &str, button: &str, keys: &[K], sort: &mut Sort<K>, busy: bool) -> Outcome<K> {
    let mut outcome = Outcome::Open;
    egui::Modal::new(egui::Id::new(("multi-sort", id))).frame(widgets::card_frame(palette).inner_margin(egui::Margin::symmetric(22, 18))).show(ctx, |ui| {
        ui.set_width(520.0);
        ui.label(RichText::new(title).size(17.0).strong());
        ui.label(RichText::new(t("The first key decides; ones that are equal on it go by the second, then by the third.")).size(12.0).color(palette.muted));
        ui.add_space(10.0);
        egui::Grid::new(("multi-sort-grid", id)).num_columns(3).spacing([12.0, 8.0]).show(ui, |ui| {
            for row in 0..3 {
                // A row without a key ends the list: the rows after it stay empty.
                let enabled = row == 0 || sort.0[row - 1].is_some();
                if !enabled {
                    sort.0[row] = None;
                }
                ui.label(if row == 0 { t("Sort by") } else { t("Then by") });
                let current = sort.0[row];
                ui.add_enabled_ui(enabled, |ui| {
                    egui::ComboBox::from_id_salt(("multi-sort-key", id, row)).selected_text(current.map(|(k, _)| k.label()).unwrap_or("-")).width(190.0).show_ui(ui, |ui| {
                        if row > 0 && ui.selectable_label(current.is_none(), "-").clicked() {
                            sort.0[row] = None;
                        }
                        for &key in keys {
                            // A key once is enough: a second time sorts nothing.
                            let used = sort.0.iter().enumerate().any(|(i, k)| i != row && k.is_some_and(|(k, _)| k == key));
                            if !used && ui.selectable_label(current.is_some_and(|(k, _)| k == key), key.label()).clicked() {
                                sort.0[row] = Some((key, false));
                            }
                        }
                    });
                });
                match sort.0[row] {
                    Some((key, down)) => {
                        let directions = key.directions();
                        egui::ComboBox::from_id_salt(("multi-sort-direction", id, row)).selected_text(directions[down as usize]).width(230.0).show_ui(ui, |ui| {
                            for (index, label) in directions.iter().enumerate() {
                                if ui.selectable_label(down == (index == 1), *label).clicked() {
                                    sort.0[row] = Some((key, index == 1));
                                }
                            }
                        });
                    }
                    None => {
                        ui.label("");
                    }
                }
                ui.end_row();
            }
        });
        // Empty rows in between close up.
        let kept: Vec<_> = sort.keys().collect();
        *sort = Sort::of(&kept);
        ui.add_space(12.0);
        ui.horizontal(|ui| {
            if widgets::button(ui, !sort.is_empty() && !busy, widgets::Look::Primary, button).clicked() {
                outcome = Outcome::Apply(*sort);
            }
            if ui.add(widgets::secondary_button(t("Cancel"))).clicked() {
                outcome = Outcome::Close;
            }
        });
    });
    if outcome == Outcome::Open && ctx.input(|i| i.key_pressed(egui::Key::Escape)) {
        outcome = Outcome::Close;
    }
    outcome
}

#[cfg(test)]
mod tests {
    use super::*;

    #[derive(Debug, Clone, Copy, PartialEq)]
    enum Key {
        Word,
        Number,
    }

    impl Field for Key {
        fn label(self) -> &'static str {
            match self {
                Key::Word => "word",
                Key::Number => "number",
            }
        }
        fn directions(self) -> [&'static str; 2] {
            ["up", "down"]
        }
    }

    #[test]
    fn text_compares_like_lowercase_copies() {
        let words = ["Chair", "chair", "CHAIR_2", "Ärmel", "armchair", "Zebra", "zebra rug", "", "Ǆ", "ǆa", "İstanbul", "ß"];
        for a in words {
            for b in words {
                assert_eq!(text(a, b), a.to_lowercase().cmp(&b.to_lowercase()), "{a} / {b}");
            }
        }
    }

    #[test]
    fn keys_sort_in_turn_and_equal_ones_keep_their_order() {
        let mut list = vec![("b", 2, 'x'), ("A", 1, 'y'), ("a", 2, 'z'), ("b", 1, 'w'), ("a", 2, 'v')];
        let compare = |a: &(&str, i32, char), b: &(&str, i32, char), key: Key| match key {
            Key::Word => text(a.0, b.0),
            Key::Number => a.1.cmp(&b.1),
        };
        Sort::of(&[(Key::Word, false), (Key::Number, true)]).apply(&mut list, compare);
        assert_eq!(list.iter().map(|i| i.2).collect::<String>(), "zvyxw");
        Sort::of(&[(Key::Number, false)]).apply(&mut list, compare);
        assert_eq!(list.iter().map(|i| i.2).collect::<String>(), "ywzvx");
        assert_eq!(Sort::of(&[(Key::Word, true), (Key::Number, false)]).describe(), "word, down, then number, up");
    }
}
