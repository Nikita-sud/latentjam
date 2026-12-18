// Copyright (c) 2026 LatentJam Project
// SPDX-License-Identifier: Apache-2.0

//! Style functions for iced's widgets, from the tokens. No shadows anywhere: menus and dialogs
//! are set apart by a 1 px border and a different surface (the memo's rule for tiny-skia).

use iced::border::Radius;
use iced::widget::{button, container, scrollable, slider, text_input};
use iced::{Background, Border, Color, Shadow, Theme};

use super::{alpha, Look, Pal};

pub fn border(color: Color, width: f32, radius: impl Into<Radius>) -> Border {
    Border {
        color,
        width,
        radius: radius.into(),
    }
}

/// A plain surface.
pub fn surface(bg: Color) -> impl Fn(&Theme) -> container::Style {
    move |_| container::Style {
        background: Some(Background::Color(bg)),
        ..container::Style::default()
    }
}

/// A rounded surface.
pub fn rounded(bg: Color, radius: f32) -> impl Fn(&Theme) -> container::Style {
    move |_| container::Style {
        background: Some(Background::Color(bg)),
        border: border(Color::TRANSPARENT, 0.0, radius),
        ..container::Style::default()
    }
}

/// A rounded surface with a 1 px border.
pub fn outlined_box(bg: Color, line: Color, radius: f32) -> impl Fn(&Theme) -> container::Style {
    move |_| container::Style {
        background: Some(Background::Color(bg)),
        border: border(line, 1.0, radius),
        ..container::Style::default()
    }
}

/// A surface with a border on one side only is not in iced: a 1 px line is its own container.
pub fn line(color: Color) -> impl Fn(&Theme) -> container::Style {
    surface(color)
}

/// What a button's background does under the pointer: `fg` laid over at a low alpha.
fn state_layer(base: Option<Color>, fg: Color, status: button::Status) -> Option<Background> {
    let over = match status {
        button::Status::Hovered => 0.08,
        button::Status::Pressed => 0.14,
        _ => 0.0,
    };
    match (base, over > 0.0) {
        (Some(b), true) => Some(Background::Color(mix(b, fg, over))),
        (Some(b), false) => Some(Background::Color(b)),
        (None, true) => Some(Background::Color(alpha(fg, over))),
        (None, false) => None,
    }
}

/// `over` laid on `base` at `a`.
pub fn mix(base: Color, over: Color, a: f32) -> Color {
    let a = a * over.a;
    Color {
        r: base.r + (over.r - base.r) * a,
        g: base.g + (over.g - base.g) * a,
        b: base.b + (over.b - base.b) * a,
        a: base.a + (1.0 - base.a) * a,
    }
}

/// An icon button: no fill (or `bg`), the pointer brings a soft layer of `fg`.
pub fn icon_button(
    fg: Color,
    bg: Option<Color>,
    radius: f32,
) -> impl Fn(&Theme, button::Status) -> button::Style {
    move |_, status| button::Style {
        background: state_layer(bg, fg, status),
        text_color: if status == button::Status::Disabled {
            alpha(fg, 0.38)
        } else {
            fg
        },
        border: border(Color::TRANSPARENT, 0.0, radius),
        shadow: Shadow::default(),
        snap: true,
    }
}

/// The four button kinds of the memo.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Kind {
    Filled,
    Tonal,
    Text,
}

pub fn kind_button(
    p: Pal,
    kind: Kind,
    radius: f32,
    color: Option<Color>,
) -> impl Fn(&Theme, button::Status) -> button::Style {
    move |_, status| {
        let (bg, fg, line) = match kind {
            Kind::Filled => (Some(p.control), p.on_control, None),
            Kind::Tonal => (Some(p.highest), p.on, None),
            Kind::Text => (None, color.unwrap_or(p.on), None),
        };
        let disabled = status == button::Status::Disabled;
        let fade = |c: Color| if disabled { alpha(c, 0.38) } else { c };
        button::Style {
            background: if disabled {
                bg.map(|b| Background::Color(alpha(b, 0.38)))
            } else {
                state_layer(bg, fg, status)
            },
            text_color: fade(fg),
            border: border(
                line.map(fade).unwrap_or(Color::TRANSPARENT),
                if line.is_some() { 1.0 } else { 0.0 },
                radius,
            ),
            shadow: Shadow::default(),
            snap: true,
        }
    }
}

/// A row-like surface that lights up under the pointer (menu items, sidebar items).
pub fn row_button(
    look: Look,
    fg: Color,
    selected: bool,
    radius: f32,
) -> impl Fn(&Theme, button::Status) -> button::Style {
    let p = look.p;
    move |_, status| {
        let bg = match status {
            _ if selected => Some(p.sel),
            button::Status::Hovered | button::Status::Pressed => Some(p.hover),
            _ => None,
        };
        button::Style {
            background: bg.map(Background::Color),
            text_color: if status == button::Status::Disabled {
                alpha(fg, 0.38)
            } else {
                fg
            },
            border: border(Color::TRANSPARENT, 0.0, radius),
            shadow: Shadow::default(),
            snap: true,
        }
    }
}

/// A button that only carries text and a press (links in the player bar): no surface at all.
pub fn bare(fg: Color) -> impl Fn(&Theme, button::Status) -> button::Style {
    move |_, status| button::Style {
        background: None,
        text_color: match status {
            button::Status::Hovered | button::Status::Pressed => fg,
            button::Status::Disabled => alpha(fg, 0.38),
            _ => fg,
        },
        border: Border::default(),
        shadow: Shadow::default(),
        snap: true,
    }
}

/// The seek and volume lines: a 4 px rail and a 4 px wide bar for a handle.
pub fn line_slider(
    on: Color,
    on22: Color,
    rail: f32,
    handle: u16,
) -> impl Fn(&Theme, slider::Status) -> slider::Style {
    move |_, _| slider::Style {
        rail: slider::Rail {
            backgrounds: (Background::Color(on), Background::Color(on22)),
            width: rail,
            border: border(Color::TRANSPARENT, 0.0, rail / 2.0),
        },
        handle: slider::Handle {
            shape: slider::HandleShape::Rectangle {
                width: handle,
                border_radius: (handle as f32 / 2.0).into(),
            },
            background: Background::Color(if handle == 0 { Color::TRANSPARENT } else { on }),
            border_width: 0.0,
            border_color: Color::TRANSPARENT,
        },
    }
}

/// Thin scrollbars that show while the pointer is over the list.
pub fn scrollbar(p: Pal) -> impl Fn(&Theme, scrollable::Status) -> scrollable::Style {
    move |_, status| {
        let scroller = match status {
            scrollable::Status::Active { .. } => Color::TRANSPARENT,
            scrollable::Status::Hovered {
                is_vertical_scrollbar_hovered,
                ..
            } => alpha(
                p.on,
                if is_vertical_scrollbar_hovered {
                    0.34
                } else {
                    0.16
                },
            ),
            scrollable::Status::Dragged { .. } => alpha(p.on, 0.40),
        };
        let rail = scrollable::Rail {
            background: None,
            border: Border::default(),
            scroller: scrollable::Scroller {
                background: Background::Color(scroller),
                border: border(Color::TRANSPARENT, 0.0, 3.0),
            },
        };
        scrollable::Style {
            container: container::Style::default(),
            vertical_rail: rail,
            horizontal_rail: rail,
            gap: None,
            auto_scroll: scrollable::AutoScroll {
                background: Background::Color(p.high),
                border: border(p.menu_border, 1.0, 12.0),
                shadow: Shadow::default(),
                icon: p.on,
            },
        }
    }
}

/// A text field drawn without its own box (the box is the container around it).
pub fn bare_input(p: Pal) -> impl Fn(&Theme, text_input::Status) -> text_input::Style {
    move |_, _| text_input::Style {
        background: Background::Color(Color::TRANSPARENT),
        border: Border::default(),
        icon: p.dim,
        placeholder: p.dim,
        value: p.on,
        selection: alpha(p.on, 0.22),
    }
}

/// The tooltip bubble.
pub fn tooltip_box(p: Pal) -> impl Fn(&Theme) -> container::Style {
    move |_| container::Style {
        text_color: Some(p.on),
        background: Some(Background::Color(p.high)),
        border: border(p.menu_border, 1.0, 8.0),
        ..container::Style::default()
    }
}
