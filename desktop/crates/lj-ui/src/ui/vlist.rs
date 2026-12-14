// Copyright (c) 2026 LatentJam Project
// SPDX-License-Identifier: Apache-2.0

//! The arithmetic of a virtual list: items of a few fixed heights stacked from y = 0, of which
//! only those in the viewport (plus a margin) are built. iced 0.14 has no virtual list; the view
//! puts empty space of the right height above and below the built rows.

use std::ops::Range;

/// Where every item starts, and where the list ends.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Offsets {
    starts: Vec<f32>,
    total: f32,
}

impl Offsets {
    /// From the items' heights.
    pub fn new(heights: impl IntoIterator<Item = f32>) -> Offsets {
        let mut starts = Vec::new();
        let mut y = 0.0;
        for h in heights {
            starts.push(y);
            y += h;
        }
        Offsets { starts, total: y }
    }

    #[cfg(test)]
    pub fn len(&self) -> usize {
        self.starts.len()
    }

    pub fn total(&self) -> f32 {
        self.total
    }

    pub fn start(&self, i: usize) -> f32 {
        self.starts.get(i).copied().unwrap_or(self.total)
    }

    pub fn end(&self, i: usize) -> f32 {
        self.start(i + 1)
    }

    /// The item at `y` (the last one for any y past the end).
    pub fn at(&self, y: f32) -> usize {
        if self.starts.is_empty() {
            return 0;
        }
        match self.starts.binary_search_by(|s| s.total_cmp(&y)) {
            Ok(i) => i,
            Err(i) => i.saturating_sub(1),
        }
        .min(self.starts.len() - 1)
    }

    /// The items to build for a viewport at `scroll` of `height`, with `margin` pixels more on
    /// each side so a fast wheel does not show an empty strip before the next frame.
    pub fn visible(&self, scroll: f32, height: f32, margin: f32) -> Range<usize> {
        if self.starts.is_empty() {
            return 0..0;
        }
        let top = (scroll - margin).max(0.0);
        let bottom = scroll + height + margin;
        let first = self.at(top);
        let mut last = self.at(bottom);
        if self.start(last) < bottom {
            last += 1;
        }
        first..last.min(self.starts.len())
    }

    /// The scroll offset that brings item `i` into a viewport of `height` at `scroll`, moving as
    /// little as possible; `None` when it is already in view.
    pub fn reveal(&self, i: usize, scroll: f32, height: f32) -> Option<f32> {
        let (top, bottom) = (self.start(i), self.end(i));
        if top < scroll {
            Some(top)
        } else if bottom > scroll + height {
            Some((bottom - height).max(0.0))
        } else {
            None
        }
    }
}

/// Rows of one height: the common case, without a table.
pub fn uniform(count: usize, row: f32, scroll: f32, height: f32, margin: f32) -> Range<usize> {
    if count == 0 || row <= 0.0 {
        return 0..0;
    }
    let first = ((scroll - margin).max(0.0) / row) as usize;
    let last = ((scroll + height + margin) / row).ceil() as usize;
    first.min(count)..last.min(count)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn list() -> Offsets {
        // A header of 24, three rows of 52, a header, two rows.
        Offsets::new([24.0, 52.0, 52.0, 52.0, 24.0, 52.0, 52.0])
    }

    #[test]
    fn offsets_add_up() {
        let o = list();
        assert_eq!(o.len(), 7);
        assert_eq!(o.start(0), 0.0);
        assert_eq!(o.start(1), 24.0);
        assert_eq!(o.start(4), 180.0);
        assert_eq!(o.total(), 308.0);
        assert_eq!(o.end(6), 308.0);
    }

    #[test]
    fn item_at_a_height() {
        let o = list();
        assert_eq!(o.at(0.0), 0);
        assert_eq!(o.at(23.9), 0);
        assert_eq!(o.at(24.0), 1);
        assert_eq!(o.at(179.0), 3);
        assert_eq!(o.at(10_000.0), 6);
        assert_eq!(Offsets::default().at(5.0), 0);
    }

    #[test]
    fn visible_range_covers_the_viewport() {
        let o = list();
        assert_eq!(o.visible(0.0, 100.0, 0.0), 0..3);
        assert_eq!(o.visible(76.0, 104.0, 0.0), 2..4);
        // The margin reaches one more item above and the header and row below (46..210).
        assert_eq!(o.visible(76.0, 104.0, 30.0), 1..6);
        assert_eq!(o.visible(250.0, 500.0, 0.0), 5..7);
        assert_eq!(Offsets::default().visible(0.0, 100.0, 10.0), 0..0);
    }

    #[test]
    fn ten_thousand_rows_build_only_a_screenful() {
        let o = Offsets::new(std::iter::repeat_n(52.0, 10_000));
        let r = o.visible(260_000.0, 700.0, 104.0);
        assert!(r.len() <= 20, "{r:?}");
        assert!(r.contains(&5000));
        assert_eq!(uniform(10_000, 52.0, 260_000.0, 700.0, 104.0), r);
    }

    #[test]
    fn reveal_moves_the_least() {
        let o = list();
        assert_eq!(o.reveal(1, 0.0, 100.0), None);
        assert_eq!(o.reveal(3, 0.0, 100.0), Some(180.0 - 100.0));
        assert_eq!(o.reveal(0, 50.0, 100.0), Some(0.0));
    }

    #[test]
    fn uniform_handles_ends() {
        assert_eq!(uniform(0, 52.0, 0.0, 500.0, 0.0), 0..0);
        assert_eq!(uniform(5, 52.0, 0.0, 500.0, 0.0), 0..5);
        assert_eq!(uniform(100, 52.0, 52.0 * 99.0, 500.0, 0.0), 99..100);
    }
}
