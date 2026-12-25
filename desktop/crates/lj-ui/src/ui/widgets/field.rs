// Copyright (c) 2026 LatentJam Project
// SPDX-License-Identifier: Apache-2.0

//! A line to type in. iced's field types the letter of a shortcut (⌘K puts a "k") and keeps the
//! key from the window; here a shortcut has no letter, so the window hears it.
//!
//! In a right-to-left window it is drawn here too. iced 0.14's own field edits such text rightly
//! but finds its caret and its selection by counting letters from the left, so in Arabic or
//! Hebrew the caret stood a letter off and the selection covered the wrong words. Here iced's
//! field keeps doing everything but the drawing of the typed text, the caret and the selection.
//! Left to right it looks as iced's own.

use std::cell::Cell;
use std::ops::Range;
use std::time::Instant;

use iced::advanced::layout::{self, Layout};
use iced::advanced::renderer::{self, Quad, Renderer as _};
use iced::advanced::text::{Paragraph as _, Renderer as _};
use iced::advanced::widget::{tree, Operation, Tree, Widget};
use iced::advanced::{Clipboard, Shell};
use iced::keyboard::{key::Named, Key};
use iced::widget::text_input::{cursor, State, Status, Style, TextInput, Value};
use iced::{
    alignment, keyboard, mouse, window, Color, Element, Event, Length, Point, Rectangle, Size,
};

use super::clip::{line, Para};
use crate::i18n::{reads_rtl, rtl};
use crate::theme::Type;

/// Half of the caret's blink, as iced's.
const BLINK_MS: u128 = 500;

thread_local! {
    /// When the caret last moved, so that it starts its blink shown; and the window has the
    /// keyboard.
    static CARET: Cell<(Option<Instant>, bool)> = const { Cell::new((None, true)) };
}

struct Field<'a, Message, Look> {
    input: Element<'a, Message>,
    value: String,
    ty: Type,
    /// It can be typed in.
    enabled: bool,
    look: Look,
    /// The window reads right to left: the words are drawn here.
    rtl: bool,
}

/// `input`, which holds `value` in `ty` and hears the keyboard when `enabled`, drawn as `look`
/// says.
pub fn field<'a, Message: Clone + 'a>(
    input: TextInput<'a, Message>,
    value: &str,
    ty: Type,
    enabled: bool,
    look: impl Fn(Status) -> Style + Copy + 'a,
) -> Element<'a, Message> {
    let rtl = rtl();
    let input = if rtl {
        input
            .font(ty.font)
            .size(ty.size)
            .line_height(iced::widget::text::LineHeight::Absolute(ty.line.into()))
            .align_x(alignment::Horizontal::Right)
            .style(move |_, status| Style {
                value: Color::TRANSPARENT,
                selection: Color::TRANSPARENT,
                ..look(status)
            })
    } else {
        input.style(move |_, status| look(status))
    };
    Element::new(Field {
        input: input.into(),
        value: value.to_string(),
        ty,
        enabled,
        look,
        rtl,
    })
}

/// Whether a key pressed with these is a shortcut and types nothing. Windows tells AltGr, which
/// does type, as Ctrl with Alt.
pub fn is_shortcut(held: keyboard::Modifiers) -> bool {
    held.command() && !held.alt()
}

/// A shortcut without the letter its key would type.
fn wordless(event: &Event) -> Option<Event> {
    let mut event = match event {
        Event::Keyboard(keyboard::Event::KeyPressed {
            modifiers,
            text: Some(_),
            ..
        }) if is_shortcut(*modifiers) => event.clone(),
        _ => return None,
    };
    if let Event::Keyboard(keyboard::Event::KeyPressed { text, .. }) = &mut event {
        *text = None;
    }
    Some(event)
}

/// The byte where grapheme `n` of `s` starts (its end past the last).
fn byte_of(s: &str, n: usize) -> usize {
    Value::new(s).until(n).to_string().len()
}

/// Where the caret stands before byte `at`: after the letter typed last, on the side its own
/// direction ends at; before the first letter at the start.
fn caret_x(p: &Para, at: usize) -> Option<f32> {
    let run = p.buffer().layout_runs().next()?;
    let before = run.glyphs.iter().find(|g| g.start < at && at <= g.end);
    let (glyph, into) = match before {
        Some(g) => (g, (at - g.start) as f32 / (g.end - g.start) as f32),
        None => (run.glyphs.iter().find(|g| g.start == at)?, 0.0),
    };
    Some(if glyph.level.is_rtl() {
        glyph.x + glyph.w * (1.0 - into)
    } else {
        glyph.x + glyph.w * into
    })
}

/// `x` kept inside a field `room` wide whose first point is `left`, the caret's own pixel with it;
/// at `left` in a field too narrow for a caret.
fn inside(x: f32, left: f32, room: f32) -> f32 {
    x.min(left + room - 1.0).max(left)
}

/// The stretches of the line `bytes` cover: one, or several where directions mix.
fn covered(p: &Para, bytes: Range<usize>) -> Vec<(f32, f32)> {
    let mut parts: Vec<(f32, f32)> = (p.buffer().layout_runs().next().into_iter())
        .flat_map(|run| run.glyphs.iter())
        .filter(|g| g.start < bytes.end && bytes.start < g.end)
        .map(|g| (g.x, g.x + g.w))
        .collect();
    parts.sort_by(|a, b| a.0.total_cmp(&b.0));
    let mut joined: Vec<(f32, f32)> = Vec::new();
    for (from, to) in parts {
        match joined.last_mut() {
            Some(last) if from <= last.1 + 0.5 => last.1 = last.1.max(to),
            _ => joined.push((from, to)),
        }
    }
    joined
}

/// The arrow keys go the way they point: in right-to-left text the next letter is on the left.
fn turned(event: &Event) -> Option<Event> {
    let Event::Keyboard(keyboard::Event::KeyPressed { key, .. }) = event else {
        return None;
    };
    let to = match key {
        Key::Named(Named::ArrowLeft) => Key::Named(Named::ArrowRight),
        Key::Named(Named::ArrowRight) => Key::Named(Named::ArrowLeft),
        _ => return None,
    };
    let mut event = event.clone();
    if let Event::Keyboard(keyboard::Event::KeyPressed {
        key, modified_key, ..
    }) = &mut event
    {
        *key = to.clone();
        *modified_key = to;
    }
    Some(event)
}

impl<Message, Look: Fn(Status) -> Style> Widget<Message, iced::Theme, iced::Renderer>
    for Field<'_, Message, Look>
{
    fn tag(&self) -> tree::Tag {
        self.input.as_widget().tag()
    }

    fn state(&self) -> tree::State {
        self.input.as_widget().state()
    }

    fn children(&self) -> Vec<Tree> {
        self.input.as_widget().children()
    }

    fn diff(&self, tree: &mut Tree) {
        self.input.as_widget().diff(tree);
    }

    fn size(&self) -> Size<Length> {
        self.input.as_widget().size()
    }

    fn layout(
        &mut self,
        tree: &mut Tree,
        renderer: &iced::Renderer,
        limits: &layout::Limits,
    ) -> layout::Node {
        self.input.as_widget_mut().layout(tree, renderer, limits)
    }

    fn operate(
        &mut self,
        tree: &mut Tree,
        layout: Layout<'_>,
        renderer: &iced::Renderer,
        operation: &mut dyn Operation,
    ) {
        self.input
            .as_widget_mut()
            .operate(tree, layout, renderer, operation);
    }

    fn update(
        &mut self,
        tree: &mut Tree,
        event: &Event,
        layout: Layout<'_>,
        cursor: mouse::Cursor,
        renderer: &iced::Renderer,
        clipboard: &mut dyn Clipboard,
        shell: &mut Shell<'_, Message>,
        viewport: &Rectangle,
    ) {
        match event {
            Event::Keyboard(keyboard::Event::KeyPressed { .. })
            | Event::Mouse(mouse::Event::ButtonPressed(_)) => {
                CARET.with(|c| c.set((Some(Instant::now()), c.get().1)));
            }
            Event::Window(window::Event::Focused) => {
                CARET.with(|c| c.set((Some(Instant::now()), true)));
            }
            Event::Window(window::Event::Unfocused) => CARET.with(|c| c.set((c.get().0, false))),
            _ => {}
        }
        let wordless = wordless(event);
        let event = wordless.as_ref().unwrap_or(event);
        let turned = (self.rtl && reads_rtl(&self.value))
            .then(|| turned(event))
            .flatten();
        self.input.as_widget_mut().update(
            tree,
            turned.as_ref().unwrap_or(event),
            layout,
            cursor,
            renderer,
            clipboard,
            shell,
            viewport,
        );
    }

    fn mouse_interaction(
        &self,
        tree: &Tree,
        layout: Layout<'_>,
        cursor: mouse::Cursor,
        viewport: &Rectangle,
        renderer: &iced::Renderer,
    ) -> mouse::Interaction {
        self.input
            .as_widget()
            .mouse_interaction(tree, layout, cursor, viewport, renderer)
    }

    fn draw(
        &self,
        tree: &Tree,
        renderer: &mut iced::Renderer,
        theme: &iced::Theme,
        style: &renderer::Style,
        layout: Layout<'_>,
        cursor: mouse::Cursor,
        viewport: &Rectangle,
    ) {
        self.input
            .as_widget()
            .draw(tree, renderer, theme, style, layout, cursor, viewport);
        if !self.rtl {
            return;
        }
        let Some(room) = layout.children().next().map(|l| l.bounds()) else {
            return;
        };
        let state = tree.state.downcast_ref::<State<Para>>();
        let look = (self.look)(if self.enabled {
            Status::Active
        } else {
            Status::Disabled
        });
        let text = line(&self.value, self.ty, f32::INFINITY);
        let (since, window) = CARET.with(Cell::get);
        let focused = state.is_focused() && window;
        let value = Value::new(&self.value);
        let at = state.cursor().state(&value);
        // iced's own scroll of a line wider than its room, which clicks go by.
        let spare = (room.width - text.min_width()).max(0.0);
        let end = match at {
            cursor::State::Index(i) => i,
            cursor::State::Selection { end, .. } => end,
        };
        let scroll = if state.is_focused() {
            let x = text.grapheme_position(0, end).map_or(0.0, |p| p.x);
            (x + 5.0 - room.width).max(0.0)
        } else {
            0.0
        };
        let left = room.x + spare - scroll;
        let bar = |from: f32, width: f32| Quad {
            bounds: Rectangle::new(
                Point::new(left + from, room.y),
                Size::new(width, room.height),
            ),
            ..Quad::default()
        };
        renderer.with_layer(room, |renderer| {
            match at {
                _ if !focused => {}
                cursor::State::Index(i) => {
                    let shown = since
                        .is_none_or(|t| (t.elapsed().as_millis() / BLINK_MS).is_multiple_of(2));
                    if shown {
                        let x = caret_x(&text, byte_of(&self.value, i)).unwrap_or(0.0);
                        // Kept inside the field at its two ends.
                        let x = inside(x, scroll - spare, room.width);
                        renderer.fill_quad(bar(x.floor(), 1.0), look.value);
                    }
                }
                cursor::State::Selection { start, end } => {
                    let (a, b) = (start.min(end), start.max(end));
                    let bytes = byte_of(&self.value, a)..byte_of(&self.value, b);
                    for (from, to) in covered(&text, bytes) {
                        renderer.fill_quad(bar(from, to - from), look.selection);
                    }
                }
            }
            let y = room.y + (room.height - self.ty.line) / 2.0;
            renderer.fill_paragraph(&text, Point::new(left, y), look.value, room);
        });
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const TY: Type = Type::new(15.0, 19.5, crate::theme::REGULAR);

    fn para(s: &str) -> Para {
        line(s, TY, f32::INFINITY)
    }

    #[test]
    fn the_caret_goes_left_through_hebrew_and_right_through_latin() {
        let words = "שלום";
        let p = para(words);
        let xs: Vec<f32> = (0..=4)
            .map(|n| caret_x(&p, byte_of(words, n)).expect("a place"))
            .collect();
        assert!(xs.windows(2).all(|w| w[1] < w[0]), "{xs:?}");
        assert!((xs[0] - p.min_width()).abs() < 1.0 && xs[4].abs() < 1.0);

        let p = para("Mix");
        let xs: Vec<f32> = (0..=3).map(|n| caret_x(&p, n).expect("a place")).collect();
        assert!(xs.windows(2).all(|w| w[1] > w[0]), "{xs:?}");
        assert_eq!(caret_x(&para(""), 0), None);
    }

    #[test]
    fn the_caret_stays_inside_its_field_however_narrow() {
        assert_eq!(inside(50.0, 10.0, 100.0), 50.0);
        assert_eq!(inside(0.0, 10.0, 100.0), 10.0);
        assert_eq!(inside(500.0, 10.0, 100.0), 109.0);
        // A window drawn very small leaves the field less than the caret's pixel.
        assert_eq!(inside(50.0, 10.0, 0.5), 10.0);
        assert_eq!(inside(0.0, 0.0, 0.0), 0.0);
    }

    #[test]
    fn a_selection_across_two_directions_is_in_two_parts() {
        let words = "שלום abc";
        let p = para(words);
        let all = covered(&p, 0..words.len());
        assert_eq!(all.len(), 1, "{all:?}");
        // The first two Hebrew letters: at the right end.
        let two = covered(&p, 0..byte_of(words, 2));
        assert_eq!(two.len(), 1);
        assert!((two[0].1 - p.min_width()).abs() < 1.0, "{two:?}");
        // From the third Hebrew letter to the first Latin one there is a gap: "bc" between.
        let across = covered(&p, byte_of(words, 2)..byte_of(words, 6));
        assert_eq!(across.len(), 2, "{across:?}");
    }

    #[test]
    fn a_shortcut_types_nothing_and_every_other_key_keeps_its_letter() {
        use keyboard::Modifiers;
        let press = |modifiers, text: Option<&str>| {
            Event::Keyboard(keyboard::Event::KeyPressed {
                key: Key::Character("k".into()),
                modified_key: Key::Character("k".into()),
                physical_key: keyboard::key::Physical::Code(keyboard::key::Code::KeyK),
                location: keyboard::Location::Standard,
                modifiers,
                text: text.map(Into::into),
                repeat: false,
            })
        };
        for held in [Modifiers::COMMAND, Modifiers::COMMAND | Modifiers::SHIFT] {
            assert_eq!(wordless(&press(held, Some("k"))), Some(press(held, None)));
        }
        // AltGr on Windows, Option on macOS, and a Mac's own Ctrl+letter.
        let mut typing = vec![
            Modifiers::empty(),
            Modifiers::SHIFT,
            Modifiers::ALT,
            Modifiers::CTRL | Modifiers::ALT,
        ];
        if cfg!(target_os = "macos") {
            typing.push(Modifiers::CTRL);
        }
        for held in typing {
            assert_eq!(wordless(&press(held, Some("k"))), None, "{held:?}");
        }
    }

    #[test]
    fn side_arrows_change_places_and_no_other_key_does() {
        let press = |named: Named| {
            Event::Keyboard(keyboard::Event::KeyPressed {
                key: Key::Named(named),
                modified_key: Key::Named(named),
                physical_key: keyboard::key::Physical::Code(keyboard::key::Code::KeyA),
                location: keyboard::Location::Standard,
                modifiers: keyboard::Modifiers::empty(),
                text: None,
                repeat: false,
            })
        };
        assert_eq!(
            turned(&press(Named::ArrowLeft)),
            Some(press(Named::ArrowRight))
        );
        assert_eq!(
            turned(&press(Named::ArrowRight)),
            Some(press(Named::ArrowLeft))
        );
        assert_eq!(turned(&press(Named::Home)), None);
    }
}
