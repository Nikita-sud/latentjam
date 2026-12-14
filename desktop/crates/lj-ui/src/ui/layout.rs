// Copyright (c) 2026 LatentJam Project
// SPDX-License-Identifier: Apache-2.0

//! The three widths of layout A (the memo's table) and the widths that follow from them.

use crate::theme::size;

/// Window width classes.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Mode {
    /// ≥ 1100.
    Wide,
    /// 820–1099.
    Mid,
    /// < 820: icon rail, short player bar, the right panel covers the list.
    Narrow,
}

impl Mode {
    pub fn of(width: f32) -> Mode {
        if width >= 1100.0 {
            Mode::Wide
        } else if width >= 820.0 {
            Mode::Mid
        } else {
            Mode::Narrow
        }
    }
}

pub const MIN_WINDOW: (f32, f32) = (560.0, 480.0);
pub const DEFAULT_WINDOW: (f32, f32) = (1280.0, 800.0);

/// Where things go for a window of `width` × `height`.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Frame {
    pub mode: Mode,
    pub width: f32,
    pub height: f32,
    pub sidebar: f32,
    /// The Queue / Lyrics panel, when one is open; in a narrow window it takes the whole area
    /// right of the sidebar.
    pub panel: Option<f32>,
    /// The page area between sidebar and panel (0 when the panel covers it).
    pub content: f32,
    pub bar: f32,
}

impl Frame {
    pub fn new(width: f32, height: f32, panel_open: bool) -> Frame {
        let mode = Mode::of(width);
        let sidebar = if mode == Mode::Narrow {
            size::RAIL
        } else {
            size::SIDEBAR
        };
        let rest = (width - sidebar).max(0.0);
        let panel = panel_open.then_some(match mode {
            Mode::Narrow => rest,
            _ if width >= 1600.0 => size::PANEL_WIDE,
            _ => size::PANEL,
        });
        let content = (rest - panel.unwrap_or(0.0)).max(0.0);
        Frame {
            mode,
            width,
            height,
            sidebar,
            panel,
            content,
            bar: if mode == Mode::Narrow {
                size::BAR_NARROW
            } else {
                size::BAR
            },
        }
    }

    /// The height of the page area (window minus the player bar).
    pub fn body_height(&self) -> f32 {
        (self.height - self.bar).max(0.0)
    }

    /// The width rows get: the page minus the list's padding (12 left, 4 right), the alphabet
    /// gutter when it shows, and the scrollbar's lane.
    pub fn list_width(&self, alphabet: bool) -> f32 {
        (self.content - 16.0 - if alphabet { size::ALPHABET } else { 0.0 } - 8.0).max(0.0)
    }

    /// The Album column shows while the rows keep at least 640 px for themselves.
    pub fn album_column(&self, alphabet: bool) -> bool {
        self.mode != Mode::Narrow && self.list_width(alphabet) >= 640.0
    }

    /// Album grid columns: the list width over 176, at least 2; three in a narrow window.
    pub fn album_columns(&self, alphabet: bool) -> usize {
        if self.mode == Mode::Narrow {
            return 3;
        }
        ((self.list_width(alphabet) / size::ALBUM_CELL) as usize).max(2)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn breakpoints() {
        assert_eq!(Mode::of(1440.0), Mode::Wide);
        assert_eq!(Mode::of(1100.0), Mode::Wide);
        assert_eq!(Mode::of(1099.0), Mode::Mid);
        assert_eq!(Mode::of(820.0), Mode::Mid);
        assert_eq!(Mode::of(819.0), Mode::Narrow);
        assert_eq!(Mode::of(560.0), Mode::Narrow);
    }

    #[test]
    fn panel_widths() {
        let f = Frame::new(1280.0, 800.0, true);
        assert_eq!(f.panel, Some(340.0));
        assert_eq!(f.content, 1280.0 - 220.0 - 340.0);
        assert_eq!(Frame::new(1680.0, 960.0, true).panel, Some(360.0));
        let n = Frame::new(700.0, 600.0, true);
        assert_eq!(n.sidebar, 64.0);
        assert_eq!(n.panel, Some(636.0));
        assert_eq!(n.content, 0.0);
        assert_eq!(n.bar, 72.0);
        assert_eq!(Frame::new(1280.0, 800.0, false).panel, None);
    }

    #[test]
    fn album_column_hides_when_rows_get_narrow() {
        assert!(Frame::new(1440.0, 900.0, false).album_column(true));
        // 1280 with the queue open: 720 - 54 left for rows.
        assert!(Frame::new(1280.0, 800.0, true).album_column(true));
        // 1000 wide with the queue: 440 px of page, no Album column.
        assert!(!Frame::new(1000.0, 700.0, true).album_column(true));
        assert!(!Frame::new(700.0, 600.0, false).album_column(false));
    }

    #[test]
    fn album_grid_columns() {
        assert_eq!(Frame::new(1280.0, 800.0, false).album_columns(true), 5);
        assert_eq!(Frame::new(1000.0, 700.0, true).album_columns(true), 2);
        assert_eq!(Frame::new(700.0, 600.0, false).album_columns(true), 3);
    }
}
