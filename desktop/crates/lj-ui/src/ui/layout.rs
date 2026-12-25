// Copyright (c) 2026 LatentJam Project
// SPDX-License-Identifier: Apache-2.0

//! The three widths of layout A (the memo's table) and the widths that follow from them.

use std::sync::atomic::{AtomicU32, Ordering};

use crate::app::HERO_COVER;
use crate::theme::size;

/// The room the system's title bar takes at the top of the window, in logical pixels, where
/// the window's content runs under it (macOS: the three window buttons lie over the window's
/// own top, with no strip of the system's above it). 0 everywhere else, and in full screen.
static TITLE_BAR: AtomicU32 = AtomicU32::new(0);

/// Tells the layout the height of the title bar that lies over the window's top.
#[cfg(target_os = "macos")]
pub fn set_title_bar(height: f32) {
    TITLE_BAR.store(height.max(0.0).to_bits(), Ordering::Relaxed);
}

/// What every column of the window leaves free at its top for the title bar over it. The
/// heads below it keep 6 px of their own above their buttons, and those 6 px may lie under the
/// bar: a click there is the system's, and there is nothing to click.
pub fn title_top() -> f32 {
    top_for(f32::from_bits(TITLE_BAR.load(Ordering::Relaxed)))
}

fn top_for(title_bar: f32) -> f32 {
    (title_bar - 6.0).max(0.0)
}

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
    /// Left free at the top of every column for the title bar over the window ([`title_top`]).
    pub top: f32,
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
            top: title_top(),
        }
    }

    /// The same window with `top` left free for the title bar.
    #[cfg(test)]
    pub fn with_top(self, top: f32) -> Frame {
        Frame { top, ..self }
    }

    /// What the lines beside the page leave of [`content`](Self::content): one along the sidebar,
    /// one along the panel.
    pub fn page_width(&self) -> f32 {
        let lines = if self.panel.is_some() { 2.0 } else { 1.0 };
        (self.content - lines).max(0.0)
    }

    /// The side of the cover at the top of a page of songs: a smaller one, or none (0), where the
    /// buttons beside it would not have their room.
    pub fn hero_side(&self) -> f32 {
        const SMALL: f32 = 132.0;
        // Shuffle, Play and SMART, 12 apart.
        const HERO_BUTTONS: f32 = 44.0 + 12.0 + 52.0 + 12.0 + 44.0;
        if self.mode == Mode::Narrow {
            return SMALL;
        }
        // The page's and the hero's padding (48), the gap (24), the alphabet and the buttons.
        let room = self.page_width() - 48.0 - 24.0 - size::ALPHABET - HERO_BUTTONS;
        if room >= HERO_COVER.0 {
            HERO_COVER.0
        } else if room >= SMALL {
            SMALL
        } else {
            0.0
        }
    }

    /// The height of the page area (window minus the player bar and the title bar's room).
    pub fn body_height(&self) -> f32 {
        (self.height - self.bar - self.top).max(0.0)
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
    fn the_title_bar_over_the_window_takes_its_room_from_the_page() {
        let f = Frame::new(1280.0, 800.0, false);
        assert_eq!(f.top, 0.0);
        assert_eq!(f.body_height(), 800.0 - 88.0);
        assert_eq!(f.with_top(26.0).body_height(), 800.0 - 88.0 - 26.0);
        // A 32 px bar leaves the heads' own 6 px under it; no bar, no room.
        assert_eq!(top_for(32.0), 26.0);
        assert_eq!(top_for(28.0), 22.0);
        assert_eq!(top_for(0.0), 0.0);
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
    fn the_cover_of_a_page_leaves_its_buttons_their_room() {
        let side = |width: f32, panel: bool| Frame::new(width, 800.0, panel).hero_side();
        for (width, with_panel) in [
            (820.0, 0.0),
            (959.0, 0.0),
            (960.0, 132.0),
            (1027.0, 132.0),
            (1028.0, 200.0),
            (1100.0, 200.0),
            (1600.0, 200.0),
        ] {
            assert_eq!(side(width, true), with_panel, "{width}");
            assert_eq!(side(width, false), 200.0, "{width}");
        }
        assert_eq!(side(819.0, false), 132.0);
        assert_eq!(side(560.0, false), 132.0);
    }

    #[test]
    fn album_grid_columns() {
        assert_eq!(Frame::new(1280.0, 800.0, false).album_columns(true), 5);
        assert_eq!(Frame::new(1000.0, 700.0, true).album_columns(true), 2);
        assert_eq!(Frame::new(700.0, 600.0, false).album_columns(true), 3);
    }
}
