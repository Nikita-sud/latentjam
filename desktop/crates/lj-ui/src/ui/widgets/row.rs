// Copyright (c) 2026 LatentJam Project
// SPDX-License-Identifier: Apache-2.0

//! A list row: its own hover and selection background, a click that knows Ctrl/⌘ and Shift, a
//! double click, and a right click that reports where the pointer is in the window (iced's
//! mouse_area has neither modifiers nor a position). Also the root tracker those positions come
//! from: inside a scrollable a widget only sees content coordinates.

use std::cell::Cell;

use iced::advanced::layout::{self, Layout};
use iced::advanced::mouse::click::Kind;
use iced::advanced::mouse::Click;
use iced::advanced::overlay;
use iced::advanced::renderer::{self, Quad};
use iced::advanced::widget::{tree, Operation, Tree, Widget};
use iced::advanced::{Clipboard, Shell};
use iced::keyboard;
use iced::mouse;
use iced::{Border, Color, Element, Event, Length, Point, Rectangle, Size, Vector};

use crate::ui::selection::Mods;

thread_local! {
    static POINTER: Cell<Point> = const { Cell::new(Point::ORIGIN) };
    static MODIFIERS: Cell<keyboard::Modifiers> = const { Cell::new(keyboard::Modifiers::empty()) };
}

/// The pointer in window coordinates, as of the last event.
pub fn pointer() -> Point {
    POINTER.with(Cell::get)
}

pub fn modifiers() -> keyboard::Modifiers {
    MODIFIERS.with(Cell::get)
}

/// How a click arrived: ⌘ adds to the selection on macOS, Ctrl elsewhere.
pub fn click_mods() -> Mods {
    let m = modifiers();
    Mods {
        toggle: if cfg!(target_os = "macos") {
            m.logo()
        } else {
            m.control()
        },
        range: m.shift(),
    }
}

/// Wraps the whole window to keep the pointer position and the modifier keys, and to say which
/// files are dropped on it.
pub struct Tracker<'a, Message> {
    content: Element<'a, Message>,
    dropped: fn(std::path::PathBuf) -> Message,
}

/// `dropped`: each file dropped on the window. The system tells them one by one, and here all of
/// one drop come out together; iced's event subscription passes on about a hundred at a time and
/// loses what does not fit.
pub fn tracker<'a, Message: 'a>(
    content: impl Into<Element<'a, Message>>,
    dropped: fn(std::path::PathBuf) -> Message,
) -> Tracker<'a, Message> {
    Tracker {
        content: content.into(),
        dropped,
    }
}

impl<Message> Widget<Message, iced::Theme, iced::Renderer> for Tracker<'_, Message> {
    fn children(&self) -> Vec<Tree> {
        vec![Tree::new(&self.content)]
    }

    fn diff(&self, tree: &mut Tree) {
        tree.diff_children(std::slice::from_ref(&self.content));
    }

    fn size(&self) -> Size<Length> {
        self.content.as_widget().size()
    }

    fn layout(
        &mut self,
        tree: &mut Tree,
        renderer: &iced::Renderer,
        limits: &layout::Limits,
    ) -> layout::Node {
        self.content
            .as_widget_mut()
            .layout(&mut tree.children[0], renderer, limits)
    }

    fn operate(
        &mut self,
        tree: &mut Tree,
        layout: Layout<'_>,
        renderer: &iced::Renderer,
        operation: &mut dyn Operation,
    ) {
        self.content
            .as_widget_mut()
            .operate(&mut tree.children[0], layout, renderer, operation);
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
            Event::Mouse(mouse::Event::CursorMoved { position }) => {
                POINTER.with(|p| p.set(*position));
            }
            Event::Keyboard(keyboard::Event::ModifiersChanged(m)) => {
                MODIFIERS.with(|c| c.set(*m));
            }
            Event::Window(iced::window::Event::FileDropped(path)) => {
                shell.publish((self.dropped)(path.clone()));
            }
            _ => {
                if let Some(p) = cursor.position() {
                    POINTER.with(|c| c.set(p));
                }
            }
        }
        self.content.as_widget_mut().update(
            &mut tree.children[0],
            event,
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
        self.content.as_widget().mouse_interaction(
            &tree.children[0],
            layout,
            cursor,
            viewport,
            renderer,
        )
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
        crate::frames::drawn();
        self.content.as_widget().draw(
            &tree.children[0],
            renderer,
            theme,
            style,
            layout,
            cursor,
            viewport,
        );
        crate::frames::drawing_done();
    }

    fn overlay<'b>(
        &'b mut self,
        tree: &'b mut Tree,
        layout: Layout<'b>,
        renderer: &iced::Renderer,
        viewport: &Rectangle,
        translation: Vector,
    ) -> Option<overlay::Element<'b, Message, iced::Theme, iced::Renderer>> {
        self.content.as_widget_mut().overlay(
            &mut tree.children[0],
            layout,
            renderer,
            viewport,
            translation,
        )
    }
}

impl<'a, Message: 'a> From<Tracker<'a, Message>> for Element<'a, Message> {
    fn from(t: Tracker<'a, Message>) -> Self {
        Element::new(t)
    }
}

/// The row.
pub struct Row<'a, Message> {
    content: Element<'a, Message>,
    on_press: Option<Box<dyn Fn(Mods) -> Message + 'a>>,
    on_click: Option<Message>,
    on_double: Option<Message>,
    on_context: Option<Box<dyn Fn(Point) -> Message + 'a>>,
    background: Option<Color>,
    hover: Option<Color>,
    radius: f32,
}

pub fn row<'a, Message: 'a>(content: impl Into<Element<'a, Message>>) -> Row<'a, Message> {
    Row {
        content: content.into(),
        on_press: None,
        on_click: None,
        on_double: None,
        on_context: None,
        background: None,
        hover: None,
        radius: 0.0,
    }
}

impl<'a, Message> Row<'a, Message> {
    pub fn on_press(mut self, f: impl Fn(Mods) -> Message + 'a) -> Self {
        self.on_press = Some(Box::new(f));
        self
    }

    /// A click told on the release, for a row that a drag may lift first.
    pub fn on_click(mut self, m: Message) -> Self {
        self.on_click = Some(m);
        self
    }

    pub fn on_double(mut self, m: Message) -> Self {
        self.on_double = Some(m);
        self
    }

    /// A right click (and Ctrl+click on macOS), with the pointer in window coordinates.
    pub fn on_context(mut self, f: impl Fn(Point) -> Message + 'a) -> Self {
        self.on_context = Some(Box::new(f));
        self
    }

    /// The resting background (selected, playing).
    pub fn background(mut self, c: Option<Color>) -> Self {
        self.background = c;
        self
    }

    /// The background under the pointer.
    pub fn hover(mut self, c: Color) -> Self {
        self.hover = Some(c);
        self
    }

    pub fn radius(mut self, r: f32) -> Self {
        self.radius = r;
        self
    }
}

#[derive(Default)]
struct State {
    /// The left button went down on the row and has not come up.
    pressed: bool,
    hovered: bool,
    last: Option<Click>,
}

impl<Message: Clone> Widget<Message, iced::Theme, iced::Renderer> for Row<'_, Message> {
    fn tag(&self) -> tree::Tag {
        tree::Tag::of::<State>()
    }

    fn state(&self) -> tree::State {
        tree::State::new(State::default())
    }

    fn children(&self) -> Vec<Tree> {
        vec![Tree::new(&self.content)]
    }

    fn diff(&self, tree: &mut Tree) {
        tree.diff_children(std::slice::from_ref(&self.content));
    }

    fn size(&self) -> Size<Length> {
        self.content.as_widget().size()
    }

    fn layout(
        &mut self,
        tree: &mut Tree,
        renderer: &iced::Renderer,
        limits: &layout::Limits,
    ) -> layout::Node {
        self.content
            .as_widget_mut()
            .layout(&mut tree.children[0], renderer, limits)
    }

    fn operate(
        &mut self,
        tree: &mut Tree,
        layout: Layout<'_>,
        renderer: &iced::Renderer,
        operation: &mut dyn Operation,
    ) {
        self.content
            .as_widget_mut()
            .operate(&mut tree.children[0], layout, renderer, operation);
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
        let bounds = layout.bounds();
        // Hover changes need a frame of their own (iced 0.14 redraws only on request), unless
        // the change is found while a frame is being made (the list scrolled under a still
        // pointer): that frame already draws it, and asking again cost a second frame per step.
        let over = cursor.is_over(bounds) && cursor.is_over(*viewport);
        let state = tree.state.downcast_mut::<State>();
        if over != state.hovered {
            state.hovered = over;
            let drawing = matches!(
                event,
                Event::Window(iced::window::Event::RedrawRequested(_))
            );
            if self.hover.is_some() && !drawing {
                shell.request_redraw();
            }
        }
        let pressed = state.pressed;
        if matches!(event, Event::Mouse(mouse::Event::ButtonPressed(_)))
            || matches!(event, Event::Mouse(mouse::Event::ButtonReleased(_)))
        {
            state.pressed = false;
        }
        self.content.as_widget_mut().update(
            &mut tree.children[0],
            event,
            layout,
            cursor,
            renderer,
            clipboard,
            shell,
            viewport,
        );
        if shell.is_event_captured() || !over {
            return;
        }
        let Some(local) = cursor.position() else {
            return;
        };
        let state = tree.state.downcast_mut::<State>();
        let mac_ctrl_click = cfg!(target_os = "macos") && modifiers().control();
        match event {
            Event::Mouse(mouse::Event::ButtonPressed(mouse::Button::Left)) if !mac_ctrl_click => {
                let click = Click::new(local, mouse::Button::Left, state.last);
                state.last = Some(click);
                state.pressed = true;
                match click.kind() {
                    Kind::Double | Kind::Triple if self.on_double.is_some() => {
                        if let Some(m) = &self.on_double {
                            shell.publish(m.clone());
                        }
                    }
                    _ => {
                        if let Some(f) = &self.on_press {
                            shell.publish(f(click_mods()));
                        }
                    }
                }
                shell.capture_event();
            }
            Event::Mouse(mouse::Event::ButtonReleased(mouse::Button::Left)) if pressed => {
                if let Some(m) = &self.on_click {
                    shell.publish(m.clone());
                    shell.capture_event();
                }
            }
            Event::Mouse(mouse::Event::ButtonPressed(mouse::Button::Left))
            | Event::Mouse(mouse::Event::ButtonPressed(mouse::Button::Right)) => {
                if let Some(f) = &self.on_context {
                    shell.publish(f(pointer()));
                    shell.capture_event();
                }
            }
            _ => {}
        }
    }

    fn mouse_interaction(
        &self,
        tree: &Tree,
        layout: Layout<'_>,
        cursor: mouse::Cursor,
        viewport: &Rectangle,
        renderer: &iced::Renderer,
    ) -> mouse::Interaction {
        self.content.as_widget().mouse_interaction(
            &tree.children[0],
            layout,
            cursor,
            viewport,
            renderer,
        )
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
        let state = tree.state.downcast_ref::<State>();
        let hovered = cursor.is_over(layout.bounds()) && cursor.is_over(*viewport);
        let _ = state;
        let bg = match (self.background, hovered, self.hover) {
            (Some(b), true, Some(h)) => Some(crate::theme::styles::mix(b, h, 1.0)),
            (Some(b), _, _) => Some(b),
            (None, true, Some(h)) => Some(h),
            _ => None,
        };
        if let Some(bg) = bg {
            iced::advanced::Renderer::fill_quad(
                renderer,
                Quad {
                    bounds: layout.bounds(),
                    border: Border {
                        radius: self.radius.into(),
                        ..Border::default()
                    },
                    snap: true,
                    ..Quad::default()
                },
                bg,
            );
        }
        self.content.as_widget().draw(
            &tree.children[0],
            renderer,
            theme,
            style,
            layout,
            cursor,
            viewport,
        );
    }

    fn overlay<'b>(
        &'b mut self,
        tree: &'b mut Tree,
        layout: Layout<'b>,
        renderer: &iced::Renderer,
        viewport: &Rectangle,
        translation: Vector,
    ) -> Option<overlay::Element<'b, Message, iced::Theme, iced::Renderer>> {
        self.content.as_widget_mut().overlay(
            &mut tree.children[0],
            layout,
            renderer,
            viewport,
            translation,
        )
    }
}

impl<'a, Message: Clone + 'a> From<Row<'a, Message>> for Element<'a, Message> {
    fn from(r: Row<'a, Message>) -> Self {
        Element::new(r)
    }
}

/// A button-like area that reports its own bounds in window coordinates when pressed, so a menu
/// can open right under it (the ⋮ buttons, the sort pill).
pub struct Anchor<'a, Message> {
    content: Element<'a, Message>,
    on_press: Box<dyn Fn(Rectangle) -> Message + 'a>,
    /// The button that opens it; others go to the content.
    button: mouse::Button,
}

impl<'a, Message> Anchor<'a, Message> {
    /// Opens on a right-click instead (a left click goes to the content: the mode button cycles
    /// on a click and offers its menu on a right-click, the phone's hold).
    pub fn on_right_click(mut self) -> Self {
        self.button = mouse::Button::Right;
        self
    }
}

pub fn anchor<'a, Message: 'a>(
    content: impl Into<Element<'a, Message>>,
    on_press: impl Fn(Rectangle) -> Message + 'a,
) -> Anchor<'a, Message> {
    Anchor {
        content: content.into(),
        on_press: Box::new(on_press),
        button: mouse::Button::Left,
    }
}

impl<Message> Widget<Message, iced::Theme, iced::Renderer> for Anchor<'_, Message> {
    fn children(&self) -> Vec<Tree> {
        vec![Tree::new(&self.content)]
    }

    fn diff(&self, tree: &mut Tree) {
        tree.diff_children(std::slice::from_ref(&self.content));
    }

    fn size(&self) -> Size<Length> {
        self.content.as_widget().size()
    }

    fn layout(
        &mut self,
        tree: &mut Tree,
        renderer: &iced::Renderer,
        limits: &layout::Limits,
    ) -> layout::Node {
        self.content
            .as_widget_mut()
            .layout(&mut tree.children[0], renderer, limits)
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
        // Another button goes to the content.
        let opens =
            matches!(event, Event::Mouse(mouse::Event::ButtonPressed(b)) if *b == self.button);
        if opens {
            if let Some(local) = cursor.position_over(layout.bounds()) {
                // Window position = local position moved by what the scrollables moved it.
                let offset = pointer() - local;
                let b = layout.bounds();
                shell.publish((self.on_press)(Rectangle::new(
                    Point::new(b.x + offset.x, b.y + offset.y),
                    b.size(),
                )));
                shell.capture_event();
                return;
            }
        }
        self.content.as_widget_mut().update(
            &mut tree.children[0],
            event,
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
        self.content.as_widget().mouse_interaction(
            &tree.children[0],
            layout,
            cursor,
            viewport,
            renderer,
        )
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
        self.content.as_widget().draw(
            &tree.children[0],
            renderer,
            theme,
            style,
            layout,
            cursor,
            viewport,
        );
    }

    fn operate(
        &mut self,
        tree: &mut Tree,
        layout: Layout<'_>,
        renderer: &iced::Renderer,
        operation: &mut dyn Operation,
    ) {
        self.content
            .as_widget_mut()
            .operate(&mut tree.children[0], layout, renderer, operation);
    }

    /// The content's own overlay: the tooltip of the button inside (without it, the mode button
    /// and every ⋮ never showed theirs).
    fn overlay<'b>(
        &'b mut self,
        tree: &'b mut Tree,
        layout: Layout<'b>,
        renderer: &iced::Renderer,
        viewport: &Rectangle,
        translation: Vector,
    ) -> Option<overlay::Element<'b, Message, iced::Theme, iced::Renderer>> {
        self.content.as_widget_mut().overlay(
            &mut tree.children[0],
            layout,
            renderer,
            viewport,
            translation,
        )
    }
}

impl<'a, Message: 'a> From<Anchor<'a, Message>> for Element<'a, Message> {
    fn from(a: Anchor<'a, Message>) -> Self {
        Element::new(a)
    }
}

#[cfg(test)]
mod tests {
    use std::borrow::Cow;

    use iced::advanced::layout::Limits;
    use iced::advanced::renderer::Headless;
    use iced::advanced::widget::Tree;
    use iced::advanced::{clipboard, Shell};
    use iced::widget::{button, text, tooltip, Space};
    use iced::{mouse, Element, Event, Pixels, Point, Rectangle, Size};

    use super::anchor;

    /// Whether `element`, laid out in 40 × 40 with the pointer moved over its middle, offers an
    /// overlay (the tooltip's).
    fn overlay_after_hover(mut element: Element<'_, ()>) -> bool {
        iced::advanced::graphics::text::font_system()
            .write()
            .expect("font system")
            .load_font(Cow::Borrowed(crate::ROBOTO));
        let renderer = iced::futures::executor::block_on(<iced::Renderer as Headless>::new(
            crate::theme::REGULAR,
            Pixels(14.0),
            Some("tiny-skia"),
        ))
        .expect("the software renderer");
        let window = Size::new(40.0, 40.0);
        let mut tree = Tree::new(&element);
        let node =
            element
                .as_widget_mut()
                .layout(&mut tree, &renderer, &Limits::new(Size::ZERO, window));
        let at = Point::new(20.0, 20.0);
        let mut messages = Vec::new();
        let mut shell = Shell::new(&mut messages);
        element.as_widget_mut().update(
            &mut tree,
            &Event::Mouse(mouse::Event::CursorMoved { position: at }),
            iced::advanced::Layout::new(&node),
            mouse::Cursor::Available(at),
            &renderer,
            &mut clipboard::Null,
            &mut shell,
            &Rectangle::with_size(window),
        );
        let shown = element
            .as_widget_mut()
            .overlay(
                &mut tree,
                iced::advanced::Layout::new(&node),
                &renderer,
                &Rectangle::with_size(window),
                iced::Vector::ZERO,
            )
            .is_some();
        shown
    }

    fn tipped() -> Element<'static, ()> {
        tooltip(
            button(Space::new().width(40).height(40)).on_press(()),
            text("Playback mode"),
            tooltip::Position::Top,
        )
        .into()
    }

    #[test]
    fn a_button_in_an_anchor_shows_its_tooltip() {
        // The check itself: a tooltip alone offers its overlay once hovered.
        assert!(overlay_after_hover(tipped()));
        // The mode button and every ⋮ are buttons with a tooltip inside an anchor.
        assert!(overlay_after_hover(anchor(tipped(), |_| ()).into()));
        assert!(overlay_after_hover(
            anchor(tipped(), |_| ()).on_right_click().into()
        ));
    }
}
