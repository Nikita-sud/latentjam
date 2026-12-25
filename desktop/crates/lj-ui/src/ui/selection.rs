// Copyright (c) 2026 LatentJam Project
// SPDX-License-Identifier: Apache-2.0

//! Row selection as desktop programs do it: a click picks one row, Ctrl (⌘ on macOS) adds or
//! removes one, Shift picks the range from the anchor; the keyboard moves a cursor and Shift with
//! the arrows extends from the anchor.

use std::collections::BTreeSet;

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Selection {
    rows: BTreeSet<usize>,
    /// Where a Shift range starts.
    anchor: Option<usize>,
    /// The row the keyboard is on.
    cursor: Option<usize>,
    /// Another number after each change of the rows, or of the list under them (`clamp`).
    revision: u64,
}

/// How a click arrived.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Default)]
pub struct Mods {
    /// Ctrl on Linux and Windows, ⌘ on macOS.
    pub toggle: bool,
    pub range: bool,
}

impl Selection {
    pub fn is_empty(&self) -> bool {
        self.rows.is_empty()
    }

    pub fn len(&self) -> usize {
        self.rows.len()
    }

    pub fn contains(&self, row: usize) -> bool {
        self.rows.contains(&row)
    }

    pub fn cursor(&self) -> Option<usize> {
        self.cursor
    }

    /// The one row selected. The cursor may be on another: on a row a click took out.
    pub fn only(&self) -> Option<usize> {
        self.rows.first().copied().filter(|_| self.rows.len() == 1)
    }

    /// The selected rows, in list order.
    pub fn rows(&self) -> impl Iterator<Item = usize> + '_ {
        self.rows.iter().copied()
    }

    pub fn clear(&mut self) {
        *self = Selection {
            revision: self.revision + 1,
            ..Selection::default()
        };
    }

    pub fn revision(&self) -> u64 {
        self.revision
    }

    pub fn anchor(&self) -> Option<usize> {
        self.anchor
    }

    /// Exactly `rows`; an anchor or a cursor that is gone goes to the last of them.
    pub fn put(&mut self, rows: BTreeSet<usize>, anchor: Option<usize>, cursor: Option<usize>) {
        let last = rows.last().copied();
        self.anchor = anchor.or(last);
        self.cursor = cursor.or(last);
        self.rows = rows;
        self.revision += 1;
    }

    /// A click on `row`.
    pub fn click(&mut self, row: usize, mods: Mods) {
        self.revision += 1;
        match (mods.toggle, mods.range) {
            (_, true) => {
                let anchor = self.anchor.unwrap_or(row);
                if !mods.toggle {
                    self.rows.clear();
                }
                let (a, b) = (anchor.min(row), anchor.max(row));
                self.rows.extend(a..=b);
                self.anchor = Some(anchor);
            }
            (true, false) => {
                if !self.rows.remove(&row) {
                    self.rows.insert(row);
                }
                self.anchor = Some(row);
            }
            (false, false) => {
                self.rows.clear();
                self.rows.insert(row);
                self.anchor = Some(row);
            }
        }
        self.cursor = Some(row);
    }

    /// A right-click: a row outside the selection becomes the selection; inside it, the
    /// selection stays (the menu is for all selected rows).
    pub fn context(&mut self, row: usize) {
        if !self.rows.contains(&row) {
            self.click(row, Mods::default());
        }
    }

    /// The keyboard moves the cursor to `row` (already clamped to the list); with `extend`, the
    /// selection is the range from the anchor, else the one row.
    pub fn move_to(&mut self, row: usize, extend: bool) {
        self.revision += 1;
        if extend {
            let anchor = self.anchor.or(self.cursor).unwrap_or(row);
            self.rows.clear();
            self.rows.extend(anchor.min(row)..=anchor.max(row));
            self.anchor = Some(anchor);
        } else {
            self.rows.clear();
            self.rows.insert(row);
            self.anchor = Some(row);
        }
        self.cursor = Some(row);
    }

    pub fn select_all(&mut self, count: usize) {
        self.revision += 1;
        self.rows = (0..count).collect();
        if self.cursor.is_none() && count > 0 {
            self.cursor = Some(0);
        }
        self.anchor = self.anchor.or(Some(0));
    }

    /// Drops rows past a list that got shorter.
    pub fn clamp(&mut self, count: usize) {
        self.revision += 1;
        self.rows.retain(|&r| r < count);
        if self.cursor.is_some_and(|c| c >= count) {
            self.cursor = count.checked_sub(1);
        }
        if self.anchor.is_some_and(|a| a >= count) {
            self.anchor = self.cursor;
        }
    }
}

/// Where the cursor goes for a key, in a list of `count` rows with `page` rows on screen.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Step {
    Up,
    Down,
    PageUp,
    PageDown,
    Home,
    End,
}

pub fn step(cursor: Option<usize>, step: Step, count: usize, page: usize) -> Option<usize> {
    if count == 0 {
        return None;
    }
    let last = count - 1;
    let page = page.max(1);
    let Some(c) = cursor else {
        return Some(if step == Step::End { last } else { 0 });
    };
    Some(match step {
        Step::Up => c.saturating_sub(1),
        Step::Down => (c + 1).min(last),
        Step::PageUp => c.saturating_sub(page),
        Step::PageDown => (c + page).min(last),
        Step::Home => 0,
        Step::End => last,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    const CTRL: Mods = Mods {
        toggle: true,
        range: false,
    };
    const SHIFT: Mods = Mods {
        toggle: false,
        range: true,
    };

    fn rows(s: &Selection) -> Vec<usize> {
        s.rows().collect()
    }

    #[test]
    fn click_picks_one() {
        let mut s = Selection::default();
        s.click(3, Mods::default());
        s.click(5, Mods::default());
        assert_eq!(rows(&s), [5]);
        assert_eq!(s.cursor(), Some(5));
    }

    #[test]
    fn ctrl_adds_and_removes() {
        let mut s = Selection::default();
        s.click(3, Mods::default());
        s.click(7, CTRL);
        assert_eq!(rows(&s), [3, 7]);
        s.click(3, CTRL);
        assert_eq!(rows(&s), [7]);
    }

    #[test]
    fn shift_picks_a_range_from_the_anchor() {
        let mut s = Selection::default();
        s.click(4, Mods::default());
        s.click(8, SHIFT);
        assert_eq!(rows(&s), [4, 5, 6, 7, 8]);
        // The anchor stays: a second Shift-click re-ranges from it.
        s.click(2, SHIFT);
        assert_eq!(rows(&s), [2, 3, 4]);
        // Ctrl+Shift adds the range to what was there.
        s.click(10, CTRL);
        s.click(
            12,
            Mods {
                toggle: true,
                range: true,
            },
        );
        assert_eq!(rows(&s), [2, 3, 4, 10, 11, 12]);
    }

    #[test]
    fn right_click_keeps_a_selection_it_is_inside() {
        let mut s = Selection::default();
        s.click(1, Mods::default());
        s.click(3, SHIFT);
        s.context(2);
        assert_eq!(rows(&s), [1, 2, 3]);
        s.context(9);
        assert_eq!(rows(&s), [9]);
    }

    #[test]
    fn keyboard_extends_from_the_anchor() {
        let mut s = Selection::default();
        s.click(5, Mods::default());
        s.move_to(7, true);
        assert_eq!(rows(&s), [5, 6, 7]);
        s.move_to(4, true);
        assert_eq!(rows(&s), [4, 5]);
        s.move_to(9, false);
        assert_eq!(rows(&s), [9]);
    }

    #[test]
    fn a_row_taken_out_is_not_the_one_selected() {
        let mut s = Selection::default();
        let toggle = Mods {
            toggle: true,
            range: false,
        };
        s.click(0, Mods::default());
        s.click(2, toggle);
        assert_eq!(s.only(), None);
        s.click(2, toggle);
        assert_eq!((s.only(), s.cursor()), (Some(0), Some(2)));
        s.click(0, toggle);
        assert_eq!(s.only(), None);
    }

    #[test]
    fn select_all_and_clamp() {
        let mut s = Selection::default();
        s.select_all(4);
        assert_eq!(rows(&s), [0, 1, 2, 3]);
        s.move_to(3, false);
        s.clamp(2);
        assert!(s.is_empty());
        assert_eq!(s.cursor(), Some(1));
    }

    #[test]
    fn steps_stay_in_the_list() {
        assert_eq!(step(None, Step::Down, 10, 5), Some(0));
        assert_eq!(step(None, Step::End, 10, 5), Some(9));
        assert_eq!(step(Some(0), Step::Up, 10, 5), Some(0));
        assert_eq!(step(Some(8), Step::Down, 10, 5), Some(9));
        assert_eq!(step(Some(9), Step::Down, 10, 5), Some(9));
        assert_eq!(step(Some(2), Step::PageDown, 10, 5), Some(7));
        assert_eq!(step(Some(7), Step::PageDown, 10, 5), Some(9));
        assert_eq!(step(Some(3), Step::PageUp, 10, 5), Some(0));
        assert_eq!(step(Some(3), Step::Home, 10, 5), Some(0));
        assert_eq!(step(Some(3), Step::End, 10, 5), Some(9));
        assert_eq!(step(Some(3), Step::End, 0, 5), None);
    }
}
