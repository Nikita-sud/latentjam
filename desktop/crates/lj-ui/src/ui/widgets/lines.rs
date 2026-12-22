// Copyright (c) 2026 LatentJam Project
// SPDX-License-Identifier: Apache-2.0

//! A few wrapped lines, centred, in a right-to-left language. iced 0.14 lays such a line out
//! from the far end of all the room there was and moves it back only when no alignment is asked
//! for, or when there are several lines; one centred line was drawn outside its box.

use iced::advanced::layout::{self, Layout};
use iced::advanced::renderer;
use iced::advanced::text::{self, Paragraph as _};
use iced::advanced::widget::{tree, Tree, Widget};
use iced::{alignment, mouse, Color, Element, Length, Pixels, Rectangle, Size};

use super::clip::Para;
use crate::theme::Type;

struct Lines {
    content: String,
    ty: Type,
    color: Color,
}

pub fn centred_lines<'a, Message: 'a>(
    content: String,
    ty: Type,
    color: Color,
) -> Element<'a, Message> {
    Element::new(Lines { content, ty, color })
}

impl<Message> Widget<Message, iced::Theme, iced::Renderer> for Lines {
    fn tag(&self) -> tree::Tag {
        tree::Tag::of::<Para>()
    }

    fn state(&self) -> tree::State {
        tree::State::new(Para::default())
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
        let shape = |align_x| {
            Para::with_text(text::Text {
                content: self.content.as_str(),
                bounds: limits.max(),
                size: Pixels(self.ty.size),
                line_height: text::LineHeight::Absolute(Pixels(self.ty.line)),
                font: self.ty.font,
                align_x,
                align_y: alignment::Vertical::Top,
                shaping: text::Shaping::Advanced,
                wrapping: text::Wrapping::Word,
            })
        };
        let mut lines = shape(text::Alignment::Default);
        if lines.min_height() > 1.5 * self.ty.line {
            lines = shape(text::Alignment::Center);
        }
        let size = lines.min_bounds();
        *tree.state.downcast_mut::<Para>() = lines;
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
            tree.state.downcast_ref::<Para>(),
            layout.bounds().position(),
            self.color,
            *viewport,
        );
    }
}
