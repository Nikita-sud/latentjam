// Copyright (c) 2026 LatentJam Project
// SPDX-License-Identifier: Apache-2.0

//! Wrapped lines where some of the words are written right to left. Two things of iced 0.14 and
//! cosmic-text 0.15 are made good here:
//!
//! - iced lays such a line out from the far end of all the room there was and moves it back only
//!   when no alignment is asked for, or when there are several lines; one centred line was drawn
//!   outside its box.
//! - cosmic-text never breaks a line right where the direction changes ("من listenbrainz.org"):
//!   the word past the change stayed on a line that had no room for it, and the paragraph's
//!   start was cut off. Such a paragraph is wrapped a little narrower until it fits.

use iced::advanced::layout::{self, Layout};
use iced::advanced::renderer;
use iced::advanced::text::{self, Paragraph as _};
use iced::advanced::widget::{tree, Tree, Widget};
use iced::{alignment, mouse, Color, Element, Length, Pixels, Rectangle, Size};

use super::clip::Para;
use crate::i18n::{self, Lang};
use crate::theme::Type;

/// The words, how they are drawn, and where a line that is not full stands.
struct Lines {
    content: String,
    ty: Type,
    color: Color,
    align: text::Alignment,
}

/// Wrapped lines; each starts where its own language does.
pub fn lines<'a, Message: 'a>(
    content: String,
    ty: Type,
    color: Color,
    align: text::Alignment,
) -> Element<'a, Message> {
    Element::new(Lines {
        content,
        ty,
        color,
        align,
    })
}

/// The laid out lines and what they were laid out for.
#[derive(Default)]
struct Shaped {
    of: Option<(String, Type, text::Alignment, Size, Lang)>,
    lines: Para,
}

/// `shape(room)`, or, when a line of it is wider than the room, the widest wrap that is not;
/// `shape(room)` still when a single word is too long for any.
fn fitted(room: f32, shape: impl Fn(f32) -> Para) -> Para {
    let fits = |p: &Para| p.min_width() <= room + 0.5;
    let first = shape(room);
    if fits(&first) {
        return first;
    }
    (1..=20)
        .map(|n| shape(room * (1.0 - 0.025 * n as f32)))
        .find(fits)
        .unwrap_or(first)
}

impl<Message> Widget<Message, iced::Theme, iced::Renderer> for Lines {
    fn tag(&self) -> tree::Tag {
        tree::Tag::of::<Shaped>()
    }

    fn state(&self) -> tree::State {
        tree::State::new(Shaped::default())
    }

    fn size(&self) -> Size<Length> {
        Size::new(Length::Shrink, Length::Shrink)
    }

    fn layout(
        &mut self,
        tree: &mut Tree,
        _renderer: &iced::Renderer,
        limits: &layout::Limits,
    ) -> layout::Node {
        let state = tree.state.downcast_mut::<Shaped>();
        let room = limits.max();
        let same = state.of.as_ref().is_some_and(|(c, ty, align, r, l)| {
            (c, *ty, *align, *r, *l) == (&self.content, self.ty, self.align, room, i18n::lang())
        });
        if !same {
            let shape = |align_x| {
                fitted(room.width, |width| {
                    Para::with_text(text::Text {
                        content: self.content.as_str(),
                        bounds: Size::new(width, room.height),
                        size: Pixels(self.ty.size),
                        line_height: text::LineHeight::Absolute(Pixels(self.ty.line)),
                        font: self.ty.font,
                        align_x,
                        align_y: alignment::Vertical::Top,
                        shaping: text::Shaping::Advanced,
                        wrapping: text::Wrapping::Word,
                    })
                })
            };
            let mut lines = shape(text::Alignment::Default);
            if self.align != text::Alignment::Default && lines.min_height() > 1.5 * self.ty.line {
                lines = shape(self.align);
            }
            state.lines = lines;
            let of = (
                self.content.clone(),
                self.ty,
                self.align,
                room,
                i18n::lang(),
            );
            state.of = Some(of);
        }
        let size = state.lines.min_bounds();
        layout::Node::new(limits.resolve(Length::Shrink, Length::Shrink, size))
    }

    fn draw(
        &self,
        tree: &Tree,
        renderer: &mut iced::Renderer,
        _theme: &iced::Theme,
        _style: &renderer::Style,
        layout: Layout<'_>,
        _cursor: mouse::Cursor,
        viewport: &Rectangle,
    ) {
        text::Renderer::fill_paragraph(
            renderer,
            &tree.state.downcast_ref::<Shaped>().lines,
            layout.bounds().position(),
            self.color,
            *viewport,
        );
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Every long Arabic and Hebrew text of the window that names something in Latin letters,
    /// at every width a card may have: no line leaves its room.
    #[test]
    fn a_line_never_leaves_its_room_where_the_direction_changes() {
        iced::advanced::graphics::text::font_system()
            .write()
            .expect("font system")
            .load_font(std::borrow::Cow::Borrowed(crate::ROBOTO));
        let ty = crate::theme::SECONDARY;
        let mut refitted = 0;
        for lang in [Lang::Ar, Lang::He] {
            let before = i18n::lang();
            i18n::set(lang);
            let texts = [
                crate::strings::history_import_body().to_string(),
                crate::strings::backup_body().to_string(),
            ];
            i18n::set(before);
            for words in &texts {
                for room in (260..700).step_by(3) {
                    let room = room as f32;
                    let shape = |width| {
                        Para::with_text(text::Text {
                            content: words.as_str(),
                            bounds: Size::new(width, f32::INFINITY),
                            size: Pixels(ty.size),
                            line_height: text::LineHeight::Absolute(Pixels(ty.line)),
                            font: ty.font,
                            align_x: text::Alignment::Default,
                            align_y: alignment::Vertical::Top,
                            shaping: text::Shaping::Advanced,
                            wrapping: text::Wrapping::Word,
                        })
                    };
                    refitted += usize::from(shape(room).min_width() > room + 0.5);
                    let width = fitted(room, shape).min_width();
                    assert!(width <= room + 0.5, "{lang:?} at {room}: {width}, {words}");
                }
            }
        }
        eprintln!("{refitted} wraps were too wide");
    }
}
