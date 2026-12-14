// Copyright (c) 2026 LatentJam Project
// SPDX-License-Identifier: Apache-2.0

//! One line of text that ends in "…" when it does not fit: iced 0.14 draws an unwrapped line
//! past its bounds, so the cut is measured here. The text is shaped at full length once; when it
//! is wider than the room, the longest prefix that fits together with "…" is found by bisection
//! over character boundaries. Results are kept in a small shared cache, so rows coming back into
//! view during scrolling do not measure again.

use std::borrow::Cow;
use std::cell::RefCell;
use std::collections::HashMap;
use std::hash::{Hash, Hasher};

use iced::advanced::layout::{self, Layout};
use iced::advanced::renderer;
use iced::advanced::text::{self, Paragraph as _};
use iced::advanced::widget::{tree, Tree, Widget};
use iced::alignment;
use iced::mouse;
use iced::{Color, Element, Font, Length, Pixels, Rectangle, Size};

use crate::theme::Type;

pub const ELLIPSIS: char = '…';

/// The longest start of `text` that, with "…" after it, measures at most `max` (as `measure`
/// says). `text` itself when it fits; just "…" when nothing does.
pub fn ellipsize<'a>(
    text: &'a str,
    max: f32,
    mut measure: impl FnMut(&str) -> f32,
) -> Cow<'a, str> {
    if measure(text) <= max {
        return Cow::Borrowed(text);
    }
    let cuts: Vec<usize> = text.char_indices().map(|(i, _)| i).skip(1).collect();
    let candidate = |cut: usize| {
        let mut s = text[..cut].trim_end().to_string();
        s.push(ELLIPSIS);
        s
    };
    // Bisection for the last cut that fits: widths grow with the prefix.
    let (mut lo, mut hi) = (0usize, cuts.len());
    while lo < hi {
        let mid = (lo + hi).div_ceil(2);
        if measure(&candidate(cuts[mid - 1])) <= max {
            lo = mid;
        } else {
            hi = mid - 1;
        }
    }
    if lo == 0 {
        Cow::Owned(ELLIPSIS.to_string())
    } else {
        Cow::Owned(candidate(cuts[lo - 1]))
    }
}

type Para = <iced::Renderer as text::Renderer>::Paragraph;

thread_local! {
    /// Shaped lines, ready to draw, by (text, size, font, room). A paragraph is a shared pointer:
    /// a row scrolled back into view draws the line shaped before instead of shaping it again.
    static LINES: RefCell<HashMap<u64, Para>> = RefCell::new(HashMap::new());
}

/// Cached lines are bounded; the whole cache is dropped when it gets this big (cheap, and a
/// screenful of rows refills it in one frame).
const CACHE_LIMIT: usize = 4096;

fn key(text: &str, ty: Type, width: f32) -> u64 {
    let mut h = std::collections::hash_map::DefaultHasher::new();
    text.hash(&mut h);
    ty.size.to_bits().hash(&mut h);
    ty.font.hash(&mut h);
    // Widths change by whole pixels while a window is resized: one entry per pixel.
    (width.floor() as i32).hash(&mut h);
    h.finish()
}

fn shape(text: &str, ty: Type) -> Para {
    Para::with_text(text::Text {
        content: text,
        bounds: Size::INFINITE,
        size: Pixels(ty.size),
        line_height: text::LineHeight::Absolute(Pixels(ty.line)),
        font: ty.font,
        align_x: text::Alignment::Left,
        align_y: alignment::Vertical::Top,
        shaping: text::Shaping::Advanced,
        wrapping: text::Wrapping::None,
    })
}

/// `text` shaped and, when wider than `width`, cut with "…"; from the cache when it was made
/// before.
fn line(text: &str, ty: Type, width: f32) -> Para {
    let k = key(text, ty, width);
    if let Some(hit) = LINES.with(|c| c.borrow().get(&k).cloned()) {
        return hit;
    }
    // Half a pixel of slack: shaping widths are fractional and the last glyph's side bearing
    // never reaches the edge.
    let room = width + 0.5;
    let full = shape(text, ty);
    let out = if !width.is_finite() || full.min_width() <= room {
        full
    } else {
        shape(&ellipsize(text, room, |s| shape(s, ty).min_width()), ty)
    };
    LINES.with(|c| {
        let mut c = c.borrow_mut();
        if c.len() >= CACHE_LIMIT {
            c.clear();
        }
        c.insert(k, out.clone());
    });
    out
}

/// One line of clipped text.
pub struct Clip {
    content: String,
    ty: Type,
    color: Option<Color>,
    width: Length,
    align_right: bool,
}

pub fn clip(content: impl Into<String>, ty: Type) -> Clip {
    Clip {
        content: content.into(),
        ty,
        color: None,
        width: Length::Fill,
        align_right: false,
    }
}

impl Clip {
    pub fn color(mut self, c: Color) -> Self {
        self.color = Some(c);
        self
    }

    /// `Shrink`: as wide as the text, up to the room there is.
    pub fn width(mut self, w: impl Into<Length>) -> Self {
        self.width = w.into();
        self
    }

    pub fn right(mut self) -> Self {
        self.align_right = true;
        self
    }

    pub fn font(mut self, f: Font) -> Self {
        self.ty.font = f;
        self
    }
}

#[derive(Default)]
struct State {
    paragraph: Para,
    /// What the paragraph was made from: (content, room).
    made: Option<(String, i32)>,
}

impl<Message> Widget<Message, iced::Theme, iced::Renderer> for Clip {
    fn tag(&self) -> tree::Tag {
        tree::Tag::of::<State>()
    }

    fn state(&self) -> tree::State {
        tree::State::new(State::default())
    }

    fn size(&self) -> Size<Length> {
        Size::new(self.width, Length::Shrink)
    }

    fn layout(
        &mut self,
        tree: &mut Tree,
        _renderer: &iced::Renderer,
        limits: &layout::Limits,
    ) -> layout::Node {
        let state = tree.state.downcast_mut::<State>();
        let room = limits.max().width;
        let room_px = room.floor() as i32;
        let fresh = !matches!(&state.made, Some((c, w)) if *w == room_px && *c == self.content);
        if fresh {
            state.paragraph = line(&self.content, self.ty, room);
            state.made = Some((self.content.clone(), room_px));
        }
        let w = match self.width {
            Length::Shrink => state.paragraph.min_width().ceil().min(room),
            Length::Fixed(w) => w.min(room),
            _ => room,
        };
        layout::Node::new(Size::new(w, self.ty.line))
    }

    fn draw(
        &self,
        tree: &Tree,
        renderer: &mut iced::Renderer,
        _theme: &iced::Theme,
        style: &renderer::Style,
        layout: Layout<'_>,
        _cursor: mouse::Cursor,
        viewport: &Rectangle,
    ) {
        let state = tree.state.downcast_ref::<State>();
        let b = layout.bounds();
        let x = if self.align_right {
            b.x + b.width - state.paragraph.min_width()
        } else {
            b.x
        };
        text::Renderer::fill_paragraph(
            renderer,
            &state.paragraph,
            iced::Point::new(x, b.y),
            self.color.unwrap_or(style.text_color),
            b.intersection(viewport).unwrap_or(b),
        );
    }
}

impl<'a, Message: 'a> From<Clip> for Element<'a, Message> {
    fn from(c: Clip) -> Self {
        Element::new(c)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A fake font: every char is 10 px wide, "…" too.
    fn w(s: &str) -> f32 {
        s.chars().count() as f32 * 10.0
    }

    #[test]
    fn fitting_text_is_untouched() {
        assert_eq!(ellipsize("Kino", 40.0, w), "Kino");
        assert!(matches!(ellipsize("Kino", 40.0, w), Cow::Borrowed(_)));
    }

    #[test]
    fn long_text_gets_the_longest_prefix() {
        // 60 px: five chars plus "…".
        assert_eq!(ellipsize("Bohemian Rhapsody", 60.0, w), "Bohem…");
        assert_eq!(ellipsize("Bohemian Rhapsody", 59.0, w), "Bohe…");
    }

    #[test]
    fn trailing_space_before_the_ellipsis_is_dropped() {
        // "Bohemian " would fit in 100 with the "…"; the space goes.
        assert_eq!(ellipsize("Bohemian Rhapsody", 100.0, w), "Bohemian…");
    }

    #[test]
    fn cuts_fall_on_character_boundaries() {
        // Cyrillic and CJK are several bytes per character.
        assert_eq!(ellipsize("Группа крови", 50.0, w), "Груп…");
        assert_eq!(ellipsize("テスト曲 440 Hz", 30.0, w), "テス…");
    }

    #[test]
    fn nothing_fits() {
        assert_eq!(ellipsize("Kino", 5.0, w), "…");
        assert_eq!(ellipsize("", 0.0, w), "");
    }

    #[test]
    fn measures_logarithmically() {
        let text = "x".repeat(1000);
        let mut calls = 0;
        let _ = ellipsize(&text, 300.0, |s| {
            calls += 1;
            w(s)
        });
        assert!(calls <= 12, "{calls}");
    }
}
