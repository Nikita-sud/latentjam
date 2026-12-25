// Copyright (c) 2026 LatentJam Project
// SPDX-License-Identifier: Apache-2.0

//! One line of text that ends in "…" when it does not fit: iced 0.14 draws an unwrapped line
//! past its bounds, so the cut is measured here. The text is shaped at full length once; when it
//! is wider than the room, the longest prefix that fits together with "…" is found by bisection
//! between whole letters, as they are read (an accent or an emoji's parts stay with it). Results are kept in a small shared cache, so rows coming back into
//! view during scrolling do not measure again.

use std::borrow::Cow;
use std::cell::RefCell;
use std::collections::HashMap;
use std::hash::{Hash, Hasher};

use iced::advanced::graphics::text::{font_system, Version};
use iced::advanced::layout::{self, Layout};
use iced::advanced::renderer;
use iced::advanced::text::{self, Paragraph as _};
use iced::advanced::widget::{tree, Tree, Widget};
use iced::alignment;
use iced::mouse;
use iced::{Color, Element, Font, Length, Pixels, Rectangle, Size};
use unicode_segmentation::UnicodeSegmentation as _;

use crate::i18n::{reads_rtl, rtl, FSI, PDI};
use crate::theme::Type;

pub const ELLIPSIS: char = '…';

/// The longest start of `text` that, with "…" after it, measures at most `max` (as `measure`
/// says). `text` itself when it fits; just "…" when nothing does. The start is the logical one:
/// a right-to-left name keeps its first words, and the "…" lands at its left end, where a
/// right-to-left line ends.
pub fn ellipsize<'a>(
    text: &'a str,
    max: f32,
    mut measure: impl FnMut(&str) -> f32,
) -> Cow<'a, str> {
    if measure(text) <= max {
        return Cow::Borrowed(text);
    }
    let cuts: Vec<usize> = text
        .grapheme_indices(true)
        .map(|(i, _)| i)
        .skip(1)
        .collect();
    let candidate = |cut: usize| {
        let mut s = text[..cut].trim_end().to_string();
        // Cut inside a piece with its own direction: the "…" belongs to the line, at its end.
        for _ in s.matches(PDI).count()..s.matches(FSI).count() {
            s.push(PDI);
        }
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

pub(crate) type Para = <iced::Renderer as text::Renderer>::Paragraph;

thread_local! {
    /// Shaped lines, ready to draw, by (text, type, room), and the fonts they were shaped with. A
    /// paragraph is a shared pointer: a row scrolled back into view draws the line shaped before
    /// instead of shaping it again.
    static LINES: RefCell<(Version, HashMap<u64, Para>)> =
        RefCell::new((Version::default(), HashMap::new()));
}

/// Another one once the fonts are others: a line shaped before may show another face's glyphs.
pub(crate) fn font_version() -> Version {
    font_system().read().expect("font system").version()
}

/// Cached lines are bounded; the whole cache is dropped when it gets this big (cheap, and a
/// screenful of rows refills it in one frame).
const CACHE_LIMIT: usize = 4096;

fn key(text: &str, ty: Type, width: f32) -> u64 {
    let mut h = std::collections::hash_map::DefaultHasher::new();
    text.hash(&mut h);
    ty.size.to_bits().hash(&mut h);
    ty.line.to_bits().hash(&mut h);
    ty.font.hash(&mut h);
    // Widths change by whole pixels while a window is resized: one entry per pixel.
    (width.floor() as i32).hash(&mut h);
    h.finish()
}

/// The line laid out at its own width, starting at the left edge of its box.
///
/// The alignment is the text's own (`Default`), not `Left`: a line whose first strong letter is
/// right-to-left (Arabic, Hebrew) starts at the right end of the width it is laid out in, and
/// with an explicit alignment iced 0.14 keeps that width, here infinite, so every glyph landed
/// at x = ∞ (nothing drawn by wgpu, a panic in tiny-skia). With `Default` iced lays such a line
/// out again at its measured width, which puts it in the same box a left-to-right line gets.
/// Mixed lines are ordered by the bidirectional algorithm inside that box either way.
fn shape(text: &str, ty: Type) -> Para {
    Para::with_text(text::Text {
        content: text,
        bounds: Size::INFINITE,
        size: Pixels(ty.size),
        line_height: text::LineHeight::Absolute(Pixels(ty.line)),
        font: ty.font,
        align_x: text::Alignment::Default,
        align_y: alignment::Vertical::Top,
        shaping: text::Shaping::Advanced,
        wrapping: text::Wrapping::None,
    })
}

/// [`shape`] for a line some of whose parts are marked.
fn shape_parts(parts: &[(String, bool)], ty: Type, mark: Color) -> Para {
    let spans: Vec<text::Span<'_, ()>> = (parts.iter())
        .map(|(words, marked)| {
            let span = text::Span::new(words.as_str());
            match marked {
                true => span.font(crate::theme::SEMIBOLD).color(mark),
                false => span,
            }
        })
        .collect();
    Para::with_spans(text::Text {
        content: spans.as_slice(),
        bounds: Size::INFINITE,
        size: Pixels(ty.size),
        line_height: text::LineHeight::Absolute(Pixels(ty.line)),
        font: ty.font,
        align_x: text::Alignment::Default,
        align_y: alignment::Vertical::Top,
        shaping: text::Shaping::Advanced,
        wrapping: text::Wrapping::None,
    })
}

/// The width `text` takes on one line (shaped once, then from the cache).
pub(crate) fn width_of(text: &str, ty: Type) -> f32 {
    line(text, ty, f32::INFINITY).min_width()
}

/// `text` shaped and, when wider than `width`, cut with "…"; from the cache when it was made
/// before.
pub(crate) fn line(text: &str, ty: Type, width: f32) -> Para {
    let k = key(text, ty, width);
    let fonts = font_version();
    let hit = LINES.with(|c| {
        let mut c = c.borrow_mut();
        if c.0 != fonts {
            *c = (fonts, HashMap::new());
        }
        c.1.get(&k).cloned()
    });
    if let Some(hit) = hit {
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
        let lines = &mut c.1;
        if lines.len() >= CACHE_LIMIT {
            lines.clear();
        }
        lines.insert(k, out.clone());
    });
    out
}

/// One line of clipped text.
pub struct Clip {
    content: String,
    ty: Type,
    color: Option<Color>,
    width: Length,
    /// At the end of the room instead of its start.
    at_end: bool,
    /// The parts of the text, some of them marked, and the marks' colour.
    parts: Option<(Vec<(String, bool)>, Color)>,
}

pub fn clip(content: impl Into<String>, ty: Type) -> Clip {
    Clip {
        content: content.into(),
        ty,
        color: None,
        width: Length::Fill,
        at_end: false,
        parts: None,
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

    /// At the end of its room: the right, or the left where the window reads right to left.
    pub fn end(mut self) -> Self {
        self.at_end = true;
        self
    }

    /// The text as `parts`, the marked ones semibold in `mark` (the search's matches). Such a
    /// line is not cut with "…": what does not fit is left out.
    pub fn marked(mut self, parts: Vec<(String, bool)>, mark: Color) -> Self {
        self.parts = Some((parts, mark));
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
    made: Option<Made>,
}

/// What a paragraph was made from.
struct Made {
    content: String,
    parts: Option<(Vec<(String, bool)>, Color)>,
    ty: Type,
    room: i32,
    fonts: Version,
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

    /// Its whole text, as iced's own text gives it.
    fn operate(
        &mut self,
        _tree: &mut Tree,
        layout: Layout<'_>,
        _renderer: &iced::Renderer,
        operation: &mut dyn iced::advanced::widget::Operation,
    ) {
        operation.text(None, layout.bounds(), &self.content);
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
        let fonts = font_version();
        let same = state.made.as_ref().is_some_and(|m| {
            m.room == room_px
                && m.fonts == fonts
                && m.ty == self.ty
                && m.content == self.content
                && m.parts == self.parts
        });
        if !same {
            state.paragraph = match &self.parts {
                Some((parts, mark)) => shape_parts(parts, self.ty, *mark),
                None => line(&self.content, self.ty, room),
            };
            state.made = Some(Made {
                content: self.content.clone(),
                parts: self.parts.clone(),
                ty: self.ty,
                room: room_px,
                fonts,
            });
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
        let long = state.paragraph.min_width() - b.width;
        // Too long for its room, a line shows its beginning, which is where its own language
        // starts it.
        let from_right = if self.parts.is_some() && long > 0.0 {
            reads_rtl(&self.content)
        } else {
            self.at_end != rtl()
        };
        let x = if from_right { b.x - long } else { b.x };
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
    fn a_cut_piece_with_its_own_direction_is_closed_before_the_ellipsis() {
        let s = format!("{FSI}{FSI}Kino band{PDI} x{PDI}");
        assert_eq!(ellipsize(&s, 90.0, w), format!("{FSI}{FSI}Kino{PDI}{PDI}…"));
    }

    #[test]
    fn cuts_fall_on_character_boundaries() {
        // Cyrillic and CJK are several bytes per character.
        assert_eq!(ellipsize("Группа крови", 50.0, w), "Груп…");
        assert_eq!(ellipsize("テスト曲 440 Hz", 30.0, w), "テス…");
    }

    #[test]
    fn a_letter_of_several_characters_is_not_cut_apart() {
        // A family of four people, a flag, an accent of its own, a Devanagari syllable.
        for letter in [
            "\u{1F468}\u{200D}\u{1F469}\u{200D}\u{1F467}\u{200D}\u{1F466}",
            "\u{1F1FA}\u{1F1E6}",
            "e\u{301}",
            "\u{915}\u{93F}",
        ] {
            let text = format!("ab{letter}cdefgh");
            let whole = format!("ab{letter}\u{2026}");
            for px in 0..=text.chars().count() {
                let cut = ellipsize(&text, px as f32 * 10.0, w).into_owned();
                let apart = cut.len() > "ab\u{2026}".len() && cut.len() < whole.len();
                assert!(!apart, "{letter:?} at {px}: {cut:?}");
            }
        }
    }

    #[test]
    fn nothing_fits() {
        assert_eq!(ellipsize("Kino", 5.0, w), "…");
        assert_eq!(ellipsize("", 0.0, w), "");
    }

    fn software() -> iced::Renderer {
        use iced::advanced::renderer::Headless;
        font_system()
            .write()
            .expect("font system")
            .load_font(Cow::Borrowed(crate::ROBOTO));
        iced::futures::executor::block_on(<iced::Renderer as Headless>::new(
            crate::theme::REGULAR,
            Pixels(14.0),
            Some("tiny-skia"),
        ))
        .expect("the software renderer")
    }

    /// Fonts that are others as far as anyone can tell.
    fn other_fonts() {
        font_system()
            .write()
            .expect("font system")
            .load_font(Cow::Owned(Vec::new()));
    }

    /// The weight and the colour of every letter of `c`, laid out in `tree` after what was there.
    fn letters(tree: &mut Tree, r: &iced::Renderer, c: Clip) -> Vec<(u16, Option<u32>)> {
        let mut c: Element<'_, ()> = c.into();
        tree.diff(&c);
        let room = layout::Limits::new(Size::ZERO, Size::new(300.0, 40.0));
        c.as_widget_mut().layout(tree, r, &room);
        let line = &tree.state.downcast_ref::<State>().paragraph;
        (line.buffer().layout_runs())
            .flat_map(|run| run.glyphs.iter())
            .map(|g| (g.font_weight.0, g.color_opt.map(|c| c.0)))
            .collect()
    }

    #[test]
    fn a_line_is_made_again_when_its_type_or_its_marks_change() {
        let r = software();
        let ty = crate::theme::BODY;
        let marked = |first: bool, mark: Color| {
            let parts = vec![("So".to_string(), first), ("und".to_string(), !first)];
            clip("Sound", ty).marked(parts, mark)
        };
        let red = Color::from_rgb(1.0, 0.0, 0.0);
        let steps: [&dyn Fn() -> Clip; 6] = [
            &|| clip("Sound", ty),
            &|| clip("Sound", ty.weight(crate::theme::SEMIBOLD)),
            &|| marked(true, red),
            &|| marked(false, red),
            &|| marked(false, Color::WHITE),
            &|| clip("Sound", ty),
        ];
        let mut tree = Tree::empty();
        let mut before = Vec::new();
        for (n, step) in steps.iter().enumerate() {
            let now = letters(&mut tree, &r, step());
            assert_eq!(now.len(), 5, "step {n}");
            assert_ne!(now, before, "step {n}");
            assert_eq!(now, letters(&mut Tree::empty(), &r, step()), "step {n}");
            before = now;
        }
    }

    #[test]
    fn a_line_is_made_again_with_other_fonts() {
        let r = software();
        let ty = crate::theme::BODY;
        let made = |tree: &Tree| {
            let state = tree.state.downcast_ref::<State>();
            state.made.as_ref().map(|m| m.fonts)
        };
        let mut tree = Tree::empty();
        letters(&mut tree, &r, clip("Sound", ty));
        let before = made(&tree);
        assert!(before.is_some());
        other_fonts();
        letters(&mut tree, &r, clip("Sound", ty));
        assert_ne!(made(&tree), before);
        // Nor does a line of the old fonts wait in the shared cache.
        other_fonts();
        line("Library", ty, 300.0);
        assert_eq!(LINES.with(|c| c.borrow().1.len()), 1);
    }

    /// Right-to-left and mixed lines drawn by the software renderer: nothing panics, every glyph
    /// sits at a finite place, and the ink falls inside the line's box (and only there).
    #[test]
    fn right_to_left_lines_draw_inside_their_box() {
        use iced::advanced::layout::Limits;
        use iced::advanced::renderer::Headless;
        use iced::widget::container;
        use iced::Padding;

        let mut renderer = software();
        let ty = crate::theme::BODY;
        let long = "بحر نور في الليل الطويل على شاطئ البحر الأبيض المتوسط";
        // (text, the box's width, whether it must be cut)
        let cases = [
            ("بحر نور", 300.0, false),
            ("שלום עולם", 300.0, false),
            ("Live at بحر نور, 2019", 300.0, false),
            ("بحر نور ٢٠١٩ 2019", 300.0, false),
            ("Кино بحر נור 440 Hz", 300.0, false),
            (long, 120.0, true),
            (long, 9.0, true),
        ];
        let (left, top) = (20.0_f32, 10.0_f32);
        for (content, width, cut) in cases {
            // Shaped lines first: glyphs at finite places within [0, width].
            let para = line(content, ty, width);
            assert!(para.min_width().is_finite(), "{content}");
            assert!(
                para.min_width() <= width + 0.5 + 1.0,
                "{content}: {}",
                para.min_width()
            );
            let mut glyphs = 0;
            for run in para.buffer().layout_runs() {
                for g in run.glyphs {
                    glyphs += 1;
                    assert!(
                        g.x.is_finite() && g.x >= -1.0 && g.x + g.w <= width + 2.0,
                        "{content}: glyph at {} + {} in {width}",
                        g.x,
                        g.w
                    );
                }
            }
            assert!(glyphs > 0, "{content}");
            if cut {
                assert!(para.min_width() < line(content, ty, f32::INFINITY).min_width());
            }

            // Then drawn: ink inside the box, none outside it.
            let window = Size::new(left + width + 40.0, top + ty.line + 10.0);
            let mut root: Element<'_, ()> = container(clip(content, ty).color(Color::WHITE))
                .width(Length::Fixed(left + width))
                .padding(Padding {
                    top,
                    left,
                    right: 0.0,
                    bottom: 0.0,
                })
                .into();
            let mut tree = Tree::new(&root);
            let node =
                root.as_widget_mut()
                    .layout(&mut tree, &renderer, &Limits::new(Size::ZERO, window));
            let layout = Layout::new(&node);
            iced::advanced::Renderer::reset(&mut renderer, Rectangle::with_size(window));
            root.as_widget().draw(
                &tree,
                &mut renderer,
                &iced::Theme::Dark,
                &renderer::Style {
                    text_color: Color::WHITE,
                },
                layout,
                mouse::Cursor::Unavailable,
                &Rectangle::with_size(window),
            );
            let (w, h) = (window.width as u32, window.height as u32);
            let shot = renderer.screenshot(Size::new(w, h), 1.0, Color::BLACK);
            let (mut inside, mut outside) = (0, 0);
            for y in 0..h {
                for x in 0..w {
                    let i = ((y * w + x) * 4) as usize;
                    if shot[i..i + 3].iter().all(|&c| c < 24) {
                        continue;
                    }
                    let (fx, fy) = (x as f32, y as f32);
                    // A pixel of slack around the box for anti-aliasing.
                    if fx >= left - 1.0
                        && fx <= left + width + 1.0
                        && fy >= top - 2.0
                        && fy <= top + ty.line + 2.0
                    {
                        inside += 1;
                    } else {
                        outside += 1;
                    }
                }
            }
            // A box of 9 px holds only the "…".
            let least = if width < 20.0 { 2 } else { 20 };
            assert!(inside > least, "{content}: {inside} pixels of ink");
            assert_eq!(outside, 0, "{content}: ink outside the box");
        }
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
