// Copyright (c) 2026 LatentJam Project
// SPDX-License-Identifier: Apache-2.0

//! Context menus: their items (a function the desktop app does not have yet is shown disabled,
//! never as a click that does nothing) and where a menu goes so it stays inside the window.

use iced::{Point, Rectangle, Size};

use super::icons::Icon;
use crate::theme::{size, Type};

/// An item's words.
pub const LABEL: Type = Type::new(13.0, 18.0, crate::theme::REGULAR);
/// A key hint on the right.
pub const HINT: Type = Type::new(12.0, 16.0, crate::theme::REGULAR);
/// An item's padding on each side (its button).
pub const ITEM_PAD_X: f32 = 10.0;
/// The leading and trailing icons.
pub const ICON: f32 = 18.0;
/// Between the icon, the words and what is on the right.
pub const GAP: f32 = 12.0;

/// One line of a menu.
#[derive(Clone, Debug)]
pub enum Entry<A> {
    Item(Item<A>),
    Divider,
}

#[derive(Clone, Debug)]
pub struct Item<A> {
    pub label: String,
    pub icon: Option<Icon>,
    /// The key hint on the right ("Enter", "Ctrl I").
    pub hint: Option<String>,
    /// `None`: shown disabled.
    pub action: Option<A>,
    pub danger: bool,
    /// A check mark on the right (the current sort field).
    pub check: bool,
    /// A submenu opens beside this item.
    pub submenu: Option<Vec<Entry<A>>>,
}

impl<A> Item<A> {
    pub fn new(label: impl Into<String>, icon: Icon, action: Option<A>) -> Item<A> {
        Item {
            label: label.into(),
            icon: Some(icon),
            hint: None,
            action,
            danger: false,
            check: false,
            submenu: None,
        }
    }

    /// The key hint; an empty one shows none.
    pub fn hint(mut self, h: impl Into<String>) -> Self {
        let h = h.into();
        self.hint = (!h.is_empty()).then_some(h);
        self
    }

    pub fn danger(mut self) -> Self {
        self.danger = true;
        self
    }

    pub fn checked(mut self, c: bool) -> Self {
        self.check = c;
        self
    }

    pub fn submenu(mut self, items: Vec<Entry<A>>) -> Self {
        self.submenu = Some(items);
        self
    }

    pub fn enabled(&self) -> bool {
        self.action.is_some() || self.submenu.as_ref().is_some_and(|s| !s.is_empty())
    }
}

impl<A> From<Item<A>> for Entry<A> {
    fn from(i: Item<A>) -> Self {
        Entry::Item(i)
    }
}

/// The width `item` needs to show its words whole: the icon, the words, and the chevron, check
/// or key hint on the right, inside the item's padding.
pub fn item_width<A>(item: &Item<A>) -> f32 {
    use crate::ui::widgets::clip::width_of;
    let trailing = if item.submenu.is_some() || item.check {
        GAP + ICON
    } else if let Some(h) = &item.hint {
        GAP + width_of(&crate::ui::components::hint(h), HINT)
    } else {
        0.0
    };
    2.0 * ITEM_PAD_X + ICON + GAP + width_of(&item.label, LABEL) + trailing
}

/// The width of a menu of `entries`: the longest item whole, in every language, and never less
/// than `min` (the phone's menus are 200 dp at least and as wide as their content). Only a
/// window too narrow for it narrows it, to the window less its margins; the words then end in
/// "…". The menu's padding and its 1 px outline are counted.
pub fn width<A>(entries: &[Entry<A>], min: f32, window: f32) -> f32 {
    let widest = entries
        .iter()
        .filter_map(|e| match e {
            Entry::Item(i) => Some(item_width(i)),
            Entry::Divider => None,
        })
        .fold(0.0f32, f32::max);
    let need = (widest + 2.0 * size::MENU_PAD + 2.0).ceil();
    need.max(min)
        .min((window - 2.0 * MARGIN).max(min.min(window)))
}

/// The height a menu of `entries` takes.
pub fn height<A>(entries: &[Entry<A>]) -> f32 {
    2.0 * size::MENU_PAD
        + 2.0 // the border
        + entries
            .iter()
            .map(|e| match e {
                Entry::Item(_) => size::MENU_ITEM,
                Entry::Divider => size::MENU_DIVIDER,
            })
            .sum::<f32>()
}

/// The size of a menu of `entries` and `width` in a `window`: one with more entries than fit is
/// as high as the window less its margins, and its entries scroll.
pub fn size_in<A>(entries: &[Entry<A>], width: f32, window: Size) -> Size {
    let most = (window.height - 2.0 * MARGIN).max(size::MENU_ITEM);
    Size::new(width, height(entries).min(most))
}

/// Keeps a menu this far from the window's edges.
pub const MARGIN: f32 = 8.0;

/// Where a menu of `menu` size opens for a click at `at` in a `window`: right and down from the
/// pointer, flipped left or up when it would leave the window, then pushed inside.
pub fn place_at(at: Point, menu: Size, window: Size) -> Point {
    let mut x = at.x;
    let mut y = at.y;
    if x + menu.width > window.width - MARGIN {
        x = at.x - menu.width;
    }
    if y + menu.height > window.height - MARGIN {
        y = at.y - menu.height;
    }
    clamp(Point::new(x, y), menu, window)
}

/// Where a menu opens under a button `anchor` (a ⋮ or a sort pill), its right edge on the
/// button's right edge when `end` (the menu grows to the left), else its left edge on the left;
/// above the button when there is no room below.
pub fn place_under(anchor: Rectangle, menu: Size, window: Size, end: bool) -> Point {
    let x = if end {
        anchor.x + anchor.width - menu.width
    } else {
        anchor.x
    };
    let below = anchor.y + anchor.height + 4.0;
    let y = if below + menu.height > window.height - MARGIN {
        anchor.y - 4.0 - menu.height
    } else {
        below
    };
    clamp(Point::new(x, y), menu, window)
}

/// A submenu beside its item: to the right of the menu, or to the left when it would leave the
/// window; its first item level with the parent item.
pub fn place_submenu(parent: Rectangle, item_y: f32, menu: Size, window: Size) -> Point {
    let right = parent.x + parent.width - 2.0;
    let x = if right + menu.width > window.width - MARGIN {
        parent.x - menu.width + 2.0
    } else {
        right
    };
    clamp(Point::new(x, item_y - size::MENU_PAD - 1.0), menu, window)
}

/// `p`, or the place nearest to it where all of the menu is inside the window.
pub fn clamp(p: Point, menu: Size, window: Size) -> Point {
    let max_x = (window.width - MARGIN - menu.width).max(MARGIN);
    let max_y = (window.height - MARGIN - menu.height).max(MARGIN);
    Point::new(p.x.clamp(MARGIN, max_x), p.y.clamp(MARGIN, max_y))
}

#[cfg(test)]
mod tests {
    use super::*;

    const WIN: Size = Size {
        width: 1000.0,
        height: 700.0,
    };
    const MENU: Size = Size {
        width: 240.0,
        height: 300.0,
    };

    #[test]
    fn opens_right_and_down() {
        assert_eq!(
            place_at(Point::new(100.0, 100.0), MENU, WIN),
            Point::new(100.0, 100.0)
        );
    }

    #[test]
    fn flips_near_the_right_and_bottom_edges() {
        let p = place_at(Point::new(900.0, 600.0), MENU, WIN);
        assert_eq!(p, Point::new(660.0, 300.0));
    }

    #[test]
    fn stays_inside_a_small_window() {
        let small = Size::new(560.0, 480.0);
        let tall = Size::new(240.0, 520.0);
        let p = place_at(Point::new(300.0, 200.0), tall, small);
        assert_eq!(p.y, MARGIN);
        // Never left of the margin either.
        let p = place_at(Point::new(100.0, 400.0), MENU, small);
        assert!(p.x >= MARGIN && p.y >= MARGIN);
        assert!(p.y + MENU.height <= small.height - MARGIN);
    }

    #[test]
    fn under_a_button() {
        let more = Rectangle::new(Point::new(900.0, 20.0), Size::new(36.0, 36.0));
        let p = place_under(more, MENU, WIN, true);
        assert_eq!(p, Point::new(936.0 - 240.0, 60.0));
        // Near the bottom (the player bar's ⋮) it opens upward.
        let bar = Rectangle::new(Point::new(900.0, 640.0), Size::new(36.0, 36.0));
        let p = place_under(bar, MENU, WIN, true);
        assert_eq!(p.y, 640.0 - 4.0 - 300.0);
    }

    #[test]
    fn submenu_flips_left() {
        let parent = Rectangle::new(Point::new(700.0, 100.0), Size::new(240.0, 300.0));
        let sub = Size::new(220.0, 200.0);
        let p = place_submenu(parent, 200.0, sub, WIN);
        assert_eq!(p.x, 700.0 - 220.0 + 2.0);
        let parent = Rectangle::new(Point::new(100.0, 100.0), Size::new(240.0, 300.0));
        let p = place_submenu(parent, 200.0, sub, WIN);
        assert_eq!(p.x, 338.0);
        assert_eq!(p.y, 200.0 - size::MENU_PAD - 1.0);
    }

    #[test]
    fn a_menu_longer_than_the_window_is_as_high_as_it() {
        let entries: Vec<Entry<()>> = (0..60)
            .map(|i| Item::new(i.to_string(), Icon::PlaylistAdd, Some(())).into())
            .collect();
        let size = size_in(&entries, 240.0, WIN);
        assert_eq!(size, Size::new(240.0, 700.0 - 2.0 * MARGIN));
        let parent = Rectangle::new(Point::new(700.0, 100.0), Size::new(240.0, 300.0));
        assert_eq!(place_submenu(parent, 400.0, size, WIN).y, MARGIN);
        assert_eq!(
            size_in(&entries[..3], 240.0, WIN).height,
            height(&entries[..3])
        );
    }

    #[test]
    fn heights() {
        let entries: Vec<Entry<()>> = vec![
            Item::new("Play", Icon::PlayArrow, Some(())).into(),
            Entry::Divider,
            Item::new("Delete", Icon::Delete, None).into(),
        ];
        assert_eq!(height(&entries), 12.0 + 2.0 + 34.0 * 2.0 + 9.0);
        assert!(!matches!(&entries[2], Entry::Item(i) if i.enabled()));
    }
}
