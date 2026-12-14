// Copyright (c) 2026 LatentJam Project
// SPDX-License-Identifier: Apache-2.0

//! The memo's components, built from iced's widgets and the tokens: icon buttons with tooltips,
//! the four button kinds, chips, the switch, key hints, covers and their placeholder, letter
//! headers, the alphabet strip, and menus.

use std::time::Duration;

use iced::widget::{button, column, container, image, row, stack, text, tooltip, Space};
use iced::{alignment, Alignment, Background, Color, Element, Length, Padding};

use super::icons::{icon, Icon};
use super::menu::{Entry, Item};
use super::widgets::clip::clip;
use crate::theme::styles::{self, Kind};
use crate::theme::{alpha, motion, size, Look, Pal, Type, CAPTION, MEDIUM, SECONDARY, SEMIBOLD};

/// Text of one type-scale step.
pub fn label<'a, M: 'a>(s: impl text::IntoFragment<'a>, ty: Type, color: Color) -> Element<'a, M> {
    text(s)
        .size(ty.size)
        .line_height(text::LineHeight::Absolute(ty.line.into()))
        .font(ty.font)
        .color(color)
        .wrapping(text::Wrapping::None)
        .into()
}

/// Wrapped text (empty states, notes).
pub fn para<'a>(s: impl text::IntoFragment<'a>, ty: Type, color: Color) -> text::Text<'a> {
    text(s)
        .size(ty.size)
        .line_height(text::LineHeight::Absolute(ty.line.into()))
        .font(ty.font)
        .color(color)
}

/// A tooltip after 600 ms, in a bubble.
pub fn tip<'a, M: 'a>(
    content: impl Into<Element<'a, M>>,
    words: impl Into<String>,
    p: Pal,
    position: tooltip::Position,
) -> Element<'a, M> {
    let words: String = words.into();
    if words.is_empty() {
        return content.into();
    }
    tooltip(
        content,
        container(label(words, CAPTION, p.on))
            .padding(Padding::from([6.0, 10.0]))
            .style(styles::tooltip_box(p)),
        position,
    )
    .gap(6.0)
    .delay(Duration::from_millis(motion::TOOLTIP_MS))
    .snap_within_viewport(true)
    .into()
}

/// A round icon button: `size` across, icon `isz`, tinted `fg`, optional fill `bg`.
#[allow(clippy::too_many_arguments)]
pub fn icon_button<'a, M: Clone + 'a>(
    which: Icon,
    size: f32,
    isz: f32,
    fg: Color,
    bg: Option<Color>,
    filled: bool,
    on_press: Option<M>,
    tooltip_words: &str,
    p: Pal,
) -> Element<'a, M> {
    let ink = if on_press.is_some() {
        fg
    } else {
        alpha(fg, 0.38)
    };
    let b = button(
        container(icon(which, isz, ink, filled))
            .center_x(Length::Fixed(size))
            .center_y(Length::Fixed(size)),
    )
    .padding(0)
    .width(Length::Fixed(size))
    .height(Length::Fixed(size))
    .style(styles::icon_button(fg, bg, size / 2.0))
    .on_press_maybe(on_press);
    tip(b, tooltip_words.to_string(), p, tooltip::Position::Top)
}

/// The memo's button: height `h` (36, 40 for main actions), radius h/2, icon 18, 13/500.
pub fn kind_button<'a, M: Clone + 'a>(
    look: Look,
    kind: Kind,
    words: &str,
    which: Option<Icon>,
    h: f32,
    on_press: Option<M>,
) -> Element<'a, M> {
    let p = look.p;
    let fg = match kind {
        Kind::Filled => p.on_primary,
        _ => p.on,
    };
    let ink = if on_press.is_some() {
        fg
    } else {
        alpha(fg, 0.38)
    };
    let mut content = row![].spacing(8).align_y(Alignment::Center);
    if let Some(i) = which {
        content = content.push(icon(i, 18.0, ink, true));
    }
    content = content.push(label(words.to_string(), Type::new(13.0, 18.0, MEDIUM), ink));
    let pad = if kind == Kind::Text { 10.0 } else { 16.0 };
    button(container(content).center_y(Length::Fixed(h)))
        .padding(Padding::from([0.0, pad]))
        .height(Length::Fixed(h))
        .style(styles::kind_button(p, kind, h / 2.0, None))
        .on_press_maybe(on_press)
        .into()
}

/// A filter chip (32 high): selected = chip surface and a check; else a 1 px line.
pub fn chip<'a, M: Clone + 'a>(look: Look, words: &str, on: bool, press: M) -> Element<'a, M> {
    let p = look.p;
    let fg = if on { p.on } else { p.dim };
    let mut r = row![].spacing(6).align_y(Alignment::Center);
    if on {
        r = r.push(icon(Icon::Check, 16.0, fg, true));
    }
    r = r.push(label(words.to_string(), Type::new(13.0, 18.0, MEDIUM), fg));
    let radius = look.r(16.0);
    button(container(r).center_y(Length::Fixed(32.0)))
        .padding(Padding::from([0.0, 12.0]))
        .height(Length::Fixed(32.0))
        .style(move |_, status| {
            let hover = matches!(status, button::Status::Hovered | button::Status::Pressed);
            let bg = if on {
                Some(p.chip)
            } else if hover {
                Some(p.hover)
            } else {
                None
            };
            button::Style {
                background: bg.map(Background::Color),
                text_color: fg,
                border: styles::border(if on { Color::TRANSPARENT } else { p.line }, 1.0, radius),
                ..button::Style::default()
            }
        })
        .on_press(press)
        .into()
}

/// The 44 × 24 switch.
pub fn switch<'a, M: Clone + 'a>(look: Look, on: bool, press: M) -> Element<'a, M> {
    let p = look.p;
    let knob = container(Space::new())
        .width(Length::Fixed(16.0))
        .height(Length::Fixed(16.0))
        .style(styles::rounded(
            if on { p.on_primary } else { p.outline },
            8.0,
        ));
    let track = container(knob)
        .width(Length::Fixed(44.0))
        .height(Length::Fixed(24.0))
        .padding(Padding::from([3.0, 3.0]))
        .align_x(if on {
            alignment::Horizontal::Right
        } else {
            alignment::Horizontal::Left
        })
        .align_y(alignment::Vertical::Center)
        .style(move |_| iced::widget::container::Style {
            background: Some(Background::Color(if on { p.primary } else { p.highest })),
            border: styles::border(if on { Color::TRANSPARENT } else { p.outline }, 1.0, 12.0),
            ..Default::default()
        });
    button(track)
        .padding(0)
        .style(|_, _| button::Style::default())
        .on_press(press)
        .into()
}

/// A key hint ("Ctrl K").
pub fn kbd<'a, M: 'a>(p: Pal, words: &str) -> Element<'a, M> {
    container(label(
        words.to_string(),
        Type::new(11.0, 16.0, crate::theme::REGULAR),
        p.dim,
    ))
    .padding(Padding::from([1.0, 6.0]))
    .style(styles::outlined_box(Color::TRANSPARENT, p.line, 5.0))
    .into()
}

/// "Ctrl" or "⌘" for key hints.
pub fn primary_key() -> &'static str {
    if cfg!(target_os = "macos") {
        "\u{2318}"
    } else {
        "Ctrl"
    }
}

pub fn hint(keys: &str) -> String {
    if cfg!(target_os = "macos") {
        keys.replace("Ctrl ", "\u{2318}")
            .replace("Shift ", "\u{21e7}")
            .replace("Del", "\u{232b}")
    } else {
        keys.to_string()
    }
}

/// CoverPlaceholder.kt: a surfaceVariant tile with five rounded bars.
pub fn placeholder<'a, M: 'a>(p: Pal, side: f32, radius: f32) -> Element<'a, M> {
    let stroke = (side * 0.055).max(1.5);
    let heights = [0.20, 0.40, 0.62, 0.40, 0.20];
    let gap = side * 0.13 - stroke;
    let bars = row(heights.iter().map(|h| {
        container(Space::new())
            .width(Length::Fixed(stroke))
            .height(Length::Fixed(h * side + stroke))
            .style(styles::rounded(p.mark, stroke / 2.0))
            .into()
    }))
    .spacing(gap)
    .align_y(Alignment::Center);
    container(bars)
        .center_x(Length::Fixed(side))
        .center_y(Length::Fixed(side))
        .style(styles::rounded(p.var, radius))
        .into()
}

/// A cover: the picture (corners already rounded in its pixels), or the placeholder.
pub fn cover<'a, M: 'a>(
    p: Pal,
    picture: Option<image::Handle>,
    side: f32,
    radius: f32,
    opacity: f32,
) -> Element<'a, M> {
    match picture {
        Some(h) => image(h)
            .width(Length::Fixed(side))
            .height(Length::Fixed(side))
            .filter_method(image::FilterMethod::Linear)
            .opacity(opacity)
            .into(),
        None => {
            let ph = placeholder(p, side, radius);
            if opacity < 1.0 {
                // No group opacity in iced: a scrim of the panel colour gives the same look.
                stack![
                    ph,
                    container(Space::new())
                        .width(side)
                        .height(side)
                        .style(styles::rounded(alpha(p.low, 1.0 - opacity), radius))
                ]
                .into()
            } else {
                ph
            }
        }
    }
}

/// Three static bars: the playing row's mark.
pub fn playing_bars<'a, M: 'a>(ink: Color) -> Element<'a, M> {
    let hs: [f32; 3] = [0.55, 0.30, 0.75];
    container(
        row(hs.iter().map(|h| {
            container(Space::new())
                .width(Length::Fixed(3.0))
                .height(Length::Fixed((16.0 * h).round()))
                .style(styles::rounded(ink, 2.0))
                .into()
        }))
        .spacing(3)
        .align_y(Alignment::Center),
    )
    .center_y(Length::Fixed(16.0))
    .into()
}

/// A letter header: the letter, then a hairline to the end.
pub fn letter_header<'a, M: 'a>(p: Pal, letter: &str) -> Element<'a, M> {
    container(
        row![
            label(letter.to_string(), CAPTION, p.dim),
            container(Space::new())
                .width(Length::Fill)
                .height(1.0)
                .style(styles::line(p.hair)),
        ]
        .spacing(10)
        .align_y(Alignment::Center),
    )
    .padding(Padding {
        top: 0.0,
        right: 12.0,
        bottom: 0.0,
        left: 14.0,
    })
    .height(Length::Fixed(size::LETTER))
    .center_y(Length::Fixed(size::LETTER))
    .into()
}

/// The alphabet strip: '#' and A–Z in a pill; letters the list has can be clicked.
pub fn alphabet<'a, M: Clone + 'a>(
    p: Pal,
    letters: &[(String, usize)],
    current: Option<&str>,
    height: f32,
    jump: impl Fn(usize) -> M,
) -> Element<'a, M> {
    const ALL: &str = "#ABCDEFGHIJKLMNOPQRSTUVWXYZ";
    // 16 px a letter; shorter windows get every other letter.
    let fits = ((height - 24.0) / 16.0).floor() as usize;
    let step = if fits >= 27 {
        1
    } else if fits >= 14 {
        2
    } else {
        0
    };
    if step == 0 || letters.is_empty() {
        return Space::new().width(Length::Fixed(size::ALPHABET)).into();
    }
    let bg = if p.dark { p.high } else { p.highest };
    let mut col = column![].align_x(Alignment::Center);
    for (n, c) in ALL.chars().enumerate() {
        if n % step != 0 {
            continue;
        }
        let s = c.to_string();
        // The first header at or after this letter.
        let target = letters
            .iter()
            .find(|(l, _)| l.as_str() >= s.as_str() && (l.len() == 1 && l.is_ascii() || l == "#"))
            .or_else(|| letters.last())
            .map(|(_, i)| *i);
        let on = current == Some(s.as_str());
        let has = letters.iter().any(|(l, _)| *l == s);
        let color = if on {
            p.on
        } else if has {
            p.dim
        } else {
            alpha(p.dim, 0.5)
        };
        let font = if on { SEMIBOLD } else { crate::theme::REGULAR };
        let cell = container(label(s, Type::new(11.0, 16.0, font), color))
            .center_x(Length::Fixed(24.0))
            .center_y(Length::Fixed(16.0));
        col = col.push(
            button(cell)
                .padding(0)
                .style(|_, _| button::Style::default())
                .on_press_maybe(target.map(&jump)),
        );
    }
    container(
        container(col)
            .padding(Padding::from([6.0, 0.0]))
            .width(Length::Fixed(24.0))
            .style(styles::rounded(bg, 12.0)),
    )
    .center_x(Length::Fixed(size::ALPHABET))
    .center_y(Length::Fill)
    .into()
}

/// A menu's box and items. `on_item` maps an item to the message it sends; `on_sub` opens a
/// submenu (index of the entry).
pub fn menu_box<'a, A: Clone + 'a, M: Clone + 'a>(
    look: Look,
    entries: &[Entry<A>],
    width: f32,
    open_sub: Option<usize>,
    on_item: impl Fn(A) -> M,
    on_sub: impl Fn(usize) -> M,
) -> Element<'a, M> {
    let p = look.p;
    let mut col = column![];
    for (i, e) in entries.iter().enumerate() {
        match e {
            Entry::Divider => {
                col = col.push(
                    container(
                        container(Space::new())
                            .width(Length::Fill)
                            .height(1.0)
                            .style(styles::line(p.line)),
                    )
                    .padding(Padding::from([4.0, 0.0])),
                );
            }
            Entry::Item(item) => {
                col = col.push(menu_item(
                    look,
                    item,
                    open_sub == Some(i),
                    i,
                    &on_item,
                    &on_sub,
                ))
            }
        }
    }
    container(col)
        .padding(size::MENU_PAD)
        .width(Length::Fixed(width))
        .style(styles::outlined_box(p.high, p.menu_border, look.r(12.0)))
        .into()
}

fn menu_item<'a, A: Clone + 'a, M: Clone + 'a>(
    look: Look,
    item: &Item<A>,
    sub_open: bool,
    index: usize,
    on_item: &impl Fn(A) -> M,
    on_sub: &impl Fn(usize) -> M,
) -> Element<'a, M> {
    let p = look.p;
    let enabled = item.enabled();
    let fg = if item.danger { p.err } else { p.on };
    let ink = if enabled { fg } else { alpha(fg, 0.38) };
    let icon_ink = if item.danger {
        ink
    } else if enabled {
        p.dim
    } else {
        alpha(p.dim, 0.38)
    };
    let lead: Element<'a, M> = match item.icon {
        Some(Icon::Mark) => icon(Icon::Mark, 18.0, p.smart, false),
        Some(i) => icon(i, 18.0, icon_ink, false),
        None => Space::new().width(18.0).into(),
    };
    let mut r = row![
        lead,
        clip(
            item.label.clone(),
            Type::new(13.0, 18.0, crate::theme::REGULAR)
        )
        .color(ink)
    ]
    .spacing(12)
    .align_y(Alignment::Center);
    if item.submenu.is_some() {
        r = r.push(icon(
            Icon::ChevronRight,
            18.0,
            if enabled { p.dim } else { alpha(p.dim, 0.38) },
            true,
        ));
    } else if item.check {
        r = r.push(icon(Icon::Check, 18.0, p.on, true));
    } else if let Some(h) = &item.hint {
        r = r.push(label(
            hint(h),
            Type::new(12.0, 16.0, crate::theme::REGULAR),
            if enabled { p.dim } else { alpha(p.dim, 0.38) },
        ));
    }
    let press = match (&item.action, &item.submenu) {
        (_, Some(s)) if !s.is_empty() => Some(on_sub(index)),
        (Some(a), None) => Some(on_item(a.clone())),
        _ => None,
    };
    let b = button(container(r).center_y(Length::Fixed(size::MENU_ITEM)))
        .padding(Padding::from([0.0, 10.0]))
        .width(Length::Fill)
        .height(Length::Fixed(size::MENU_ITEM))
        .style(styles::row_button(look, ink, sub_open, look.r(8.0)))
        .on_press_maybe(press);
    if enabled {
        b.into()
    } else {
        tip(b, crate::strings::NOT_YET, p, tooltip::Position::Right)
    }
}

/// A page's empty state: a line, a quieter line, an action.
pub fn empty_state<'a, M: 'a>(
    p: Pal,
    words: &str,
    sub: &str,
    action: Option<Element<'a, M>>,
) -> Element<'a, M> {
    let mut col = column![para(
        words.to_string(),
        Type::new(16.0, 24.0, crate::theme::REGULAR),
        p.on
    )
    .align_x(alignment::Horizontal::Center)
    .width(Length::Shrink)]
    .spacing(12)
    .align_x(Alignment::Center)
    .max_width(460);
    if !sub.is_empty() {
        col = col.push(
            container(
                para(
                    sub.to_string(),
                    SECONDARY.weight(crate::theme::REGULAR),
                    p.dim,
                )
                .align_x(alignment::Horizontal::Center),
            )
            .max_width(420),
        );
    }
    if let Some(a) = action {
        col = col.push(container(a).padding(Padding {
            top: 4.0,
            ..Padding::ZERO
        }));
    }
    container(col).center(Length::Fill).into()
}
