// Copyright (c) 2026 LatentJam Project
// SPDX-License-Identifier: Apache-2.0

//! The memo's components, built from iced's widgets and the tokens: icon buttons with tooltips,
//! the four button kinds, chips, the switch, key hints, covers and their placeholder, letter
//! headers, the alphabet strip, and menus.

use std::time::Duration;

use iced::widget::{
    button, column, container, image, opaque, progress_bar, row, scrollable, stack, text, tooltip,
    Space,
};
use iced::{alignment, Alignment, Background, Border, Color, Element, Length, Padding, Size};

use super::icons::{icon, Icon};
use super::menu::{Entry, Item};
use super::widgets::clip::{clip, width_of};
use super::widgets::lines::lines;
use super::widgets::mirror::bar_at_end;
use crate::i18n::{has_rtl, reads_rtl, rtl};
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

/// Wrapped text with its lines at the start of its room. iced starts a line where the line's own
/// language does, which is the window's side for all but a name in another script: a
/// left-to-right one in a right-to-left window.
pub fn at_start<'a, M: 'a>(words: String, ty: Type, color: Color) -> Element<'a, M> {
    if rtl() && !reads_rtl(&words) {
        lines(words, ty, color, text::Alignment::Right)
    } else {
        para(words, ty, color)
    }
}

/// Wrapped text with its lines centred.
pub fn centred<'a, M: 'a>(words: String, ty: Type, color: Color) -> Element<'a, M> {
    if rtl() {
        lines(words, ty, color, text::Alignment::Center)
    } else {
        wrapped(words, ty, color)
            .align_x(alignment::Horizontal::Center)
            .into()
    }
}

/// How far something is, as a thin bar that fills along the reading direction.
pub fn progress<'a, M: 'a>(p: Pal, done: f32) -> Element<'a, M> {
    let rest = alpha(p.primary, 0.2);
    let girth = 4.0;
    if rtl() {
        // iced's own fills from the left whatever its box; two boxes in a row are mirrored.
        let a = (done.clamp(0.0, 1.0) * 1000.0).round() as u16;
        let part = |portion, color| {
            container(Space::new())
                .width(Length::FillPortion(portion))
                .height(girth)
                .style(styles::line(color))
        };
        return row![part(a.max(1), p.primary), part((1000 - a).max(1), rest)].into();
    }
    progress_bar(0.0..=1.0, done)
        .girth(girth)
        .style(move |_| progress_bar::Style {
            background: Background::Color(rest),
            bar: Background::Color(p.primary),
            border: Border::default(),
        })
        .into()
}

/// Wrapped text (empty states, notes).
pub fn para<'a, M: 'a>(s: impl text::IntoFragment<'a>, ty: Type, color: Color) -> Element<'a, M> {
    let words = s.into_fragment();
    if has_rtl(&words) {
        lines(words.into_owned(), ty, color, text::Alignment::Default)
    } else {
        wrapped(words, ty, color).into()
    }
}

fn wrapped<'a>(s: impl text::IntoFragment<'a>, ty: Type, color: Color) -> text::Text<'a> {
    text(s)
        .size(ty.size)
        .line_height(text::LineHeight::Absolute(ty.line.into()))
        .font(ty.font)
        // A long word (a file's name) goes on in the next line instead of out of its box.
        .wrapping(text::Wrapping::WordOrGlyph)
        .color(color)
}

thread_local! {
    /// A menu is open: no tooltip shows (the view sets it before it builds the window).
    static TIPS_PAUSED: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
}

/// While a menu is open the window shows no tooltip: a button's tooltip would lie over the menu
/// it just opened (the ⋮ in the player bar opens its menu above itself, where its tooltip goes).
pub fn pause_tips(paused: bool) {
    TIPS_PAUSED.with(|t| t.set(paused));
}

pub fn tips_paused() -> bool {
    TIPS_PAUSED.with(|t| t.get())
}

/// A tooltip of `words` on `content`, in a bubble after 600 ms, on the side `position` names.
///
/// The side is the one with room that covers nothing the pointer is after: above for controls
/// low in the window (the player bar, cards), below for the controls along the top (page and
/// panel headers, the big player's head), where above would run into the title bar and be
/// pushed back down over the control itself; beside for the narrow rail's icons (`Right` is
/// the side the lines run to: the left in a right-to-left window).
pub fn tip<'a, M: 'a>(
    content: impl Into<Element<'a, M>>,
    words: impl Into<String>,
    p: Pal,
    position: tooltip::Position,
) -> Element<'a, M> {
    let words: String = words.into();
    if words.is_empty() || tips_paused() {
        return content.into();
    }
    let position = match position {
        tooltip::Position::Right if rtl() => tooltip::Position::Left,
        other => other,
    };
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

/// A round icon button: `size` across, icon `isz`, tinted `fg`, optional fill `bg`; its
/// tooltip above it.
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
    icon_button_tip(
        which,
        size,
        isz,
        fg,
        bg,
        filled,
        on_press,
        tooltip_words,
        p,
        tooltip::Position::Top,
    )
}

/// [`icon_button`] along the top of the window or a panel: its tooltip below it.
#[allow(clippy::too_many_arguments)]
pub fn icon_button_under<'a, M: Clone + 'a>(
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
    icon_button_tip(
        which,
        size,
        isz,
        fg,
        bg,
        filled,
        on_press,
        tooltip_words,
        p,
        tooltip::Position::Bottom,
    )
}

#[allow(clippy::too_many_arguments)]
fn icon_button_tip<'a, M: Clone + 'a>(
    which: Icon,
    size: f32,
    isz: f32,
    fg: Color,
    bg: Option<Color>,
    filled: bool,
    on_press: Option<M>,
    tooltip_words: &str,
    p: Pal,
    position: tooltip::Position,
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
    tip(b, tooltip_words.to_string(), p, position)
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
        Kind::Filled => p.on_control,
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
    // Words longer than the room there is are cut inside the button, not drawn past it.
    content = content.push(clip(words, CHIP).color(ink).width(Length::Shrink));
    let pad = if kind == Kind::Text { 10.0 } else { 16.0 };
    button(container(content).center_y(Length::Fixed(h)))
        .padding(Padding::from([0.0, pad]))
        .height(Length::Fixed(h))
        .style(styles::kind_button(p, kind, h / 2.0, None))
        .on_press_maybe(on_press)
        .into()
}

/// The width of a [`kind_button`] without an icon, or with one.
pub fn kind_button_width(kind: Kind, words: &str, icon: bool) -> f32 {
    let pad = if kind == Kind::Text { 10.0 } else { 16.0 };
    let icon = if icon { 18.0 + 8.0 } else { 0.0 };
    2.0 * pad + icon + width_of(words, CHIP).ceil()
}

/// A button's words, and a chip's.
const CHIP: Type = Type::new(13.0, 18.0, MEDIUM);

/// The width of a [`chip`] with all its words.
pub fn chip_width(words: &str, on: bool) -> f32 {
    2.0 * 12.0 + if on { 16.0 + 6.0 } else { 0.0 } + width_of(words, CHIP).ceil()
}

/// A filter chip (32 high): selected = chip surface and a check; else a 1 px line.
pub fn chip<'a, M: Clone + 'a>(look: Look, words: &str, on: bool, press: M) -> Element<'a, M> {
    let p = look.p;
    let fg = if on { p.on } else { p.dim };
    let mut r = row![].spacing(6).align_y(Alignment::Center);
    if on {
        r = r.push(icon(Icon::Check, 16.0, fg, true));
    }
    // A name longer than the line the chips have is cut.
    r = r.push(clip(words, CHIP).color(fg).width(Length::Shrink));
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
    switch_maybe(look, on, Some(press))
}

/// [`switch`], greyed and deaf without a message (a setting that waits for another).
pub fn switch_maybe<'a, M: Clone + 'a>(look: Look, on: bool, press: Option<M>) -> Element<'a, M> {
    let enabled = press.is_some();
    let mut p = look.p;
    if !enabled {
        p.on_control = alpha(p.on_control, 0.38);
        p.outline = alpha(p.outline, 0.38);
        p.control = alpha(p.control, 0.38);
        p.highest = alpha(p.highest, 0.38);
    }
    let knob = container(Space::new())
        .width(Length::Fixed(16.0))
        .height(Length::Fixed(16.0))
        .style(styles::rounded(
            if on { p.on_control } else { p.outline },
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
            background: Some(Background::Color(if on { p.control } else { p.highest })),
            border: styles::border(if on { Color::TRANSPARENT } else { p.outline }, 1.0, 12.0),
            ..Default::default()
        });
    button(track)
        .padding(0)
        .style(|_, _| button::Style::default())
        .on_press_maybe(press)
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
    hint_for(keys, cfg!(target_os = "macos"))
}

/// The memo's key words as macOS writes them: ⌘ for Ctrl, ⌥ Alt, ⇧ Shift, ↩ Enter, and Del (which
/// is ⌘⌫ there, as in Finder) — modifiers in Apple's order ⇧⌘ before the key.
pub fn hint_for(keys: &str, mac: bool) -> String {
    if !mac {
        return keys.to_string();
    }
    let mut mods = String::new();
    let mut key = String::new();
    for part in keys.split(' ') {
        match part {
            "Ctrl" => mods.push('\u{2318}'),
            "Alt" => mods.push('\u{2325}'),
            "Shift" => mods.insert(0, '\u{21e7}'),
            "Del" => {
                if !mods.contains('\u{2318}') {
                    mods.push('\u{2318}');
                }
                key.push('\u{232b}');
            }
            "Enter" => key.push('\u{21a9}'),
            other => key.push_str(other),
        }
    }
    mods + &key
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
    // 16 px a letter, 12 px of padding above and below.
    let fits = ((height - 24.0) / 16.0).floor().max(0.0) as usize;
    let shown = strip(letters, fits);
    if shown.len() < 2 {
        return Space::new().width(Length::Fixed(size::ALPHABET)).into();
    }
    let bg = if p.dark { p.high } else { p.highest };
    let mut col = column![].align_x(Alignment::Center);
    for (l, target) in shown {
        let on = current == Some(l.as_str());
        let color = if on { p.on } else { p.dim };
        let font = if on { SEMIBOLD } else { crate::theme::REGULAR };
        let cell = container(label(l.clone(), Type::new(11.0, 16.0, font), color))
            .center_x(Length::Fixed(24.0))
            .center_y(Length::Fixed(16.0));
        col = col.push(
            button(cell)
                .padding(0)
                .style(|_, _| button::Style::default())
                .on_press(jump(target)),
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

/// The letters the strip shows: the list's own groups in its order (Latin, Cyrillic, CJK, "#",
/// whatever the library holds), all of them when they fit in `fits` cells, else an even pick
/// that keeps the first and the last. Each jumps to its own header.
pub fn strip(letters: &[(String, usize)], fits: usize) -> Vec<(String, usize)> {
    if fits < 2 || letters.len() <= fits {
        return if fits == 0 {
            Vec::new()
        } else {
            letters.to_vec()
        };
    }
    let n = letters.len();
    (0..fits)
        .map(|k| {
            let i = (k * (n - 1) + (fits - 1) / 2) / (fits - 1);
            letters[i.min(n - 1)].clone()
        })
        .fold(Vec::new(), |mut v: Vec<(String, usize)>, x| {
            if v.last().map(|l| &l.0) != Some(&x.0) {
                v.push(x);
            }
            v
        })
}

/// A menu's box and items, `size` large ([`crate::ui::menu::size_in`]): the entries scroll when
/// they do not fit in it. `on_item` maps an item to the message it sends; `on_sub` opens a
/// submenu (index of the entry); `on_scroll` hears how far the entries are scrolled.
pub fn menu_box<'a, A: Clone + 'a, M: Clone + 'a>(
    look: Look,
    entries: &[Entry<A>],
    (id, size): (&'static str, Size),
    open_sub: Option<usize>,
    on_scroll: impl Fn(f32) -> M + 'a,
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
    let fits = crate::ui::menu::height(entries) <= size.height;
    let body: Element<'a, M> = if fits {
        col.into()
    } else {
        bar_at_end(
            scrollable(col)
                .id(id)
                .on_scroll(move |v| on_scroll(v.absolute_offset().y))
                .style(styles::scrollbar(p))
                .width(Length::Fill)
                .height(Length::Fill),
        )
    };
    let menu = container(body)
        .padding(crate::theme::size::MENU_PAD)
        .width(Length::Fixed(size.width))
        .style(styles::outlined_box(p.high, p.menu_border, look.r(12.0)));
    if fits {
        menu.into()
    } else {
        // The wheel at the end of the entries does not scroll the page under the menu.
        opaque(menu.height(Length::Fixed(size.height)))
    }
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
    // The sizes `menu::item_width` measures with.
    use crate::ui::menu::{GAP, HINT, ICON, ITEM_PAD_X, LABEL};
    let lead: Element<'a, M> = match item.icon {
        Some(Icon::Mark) => icon(Icon::Mark, ICON, p.smart, false),
        Some(i) => icon(i, ICON, icon_ink, false),
        None => Space::new().width(ICON).into(),
    };
    let mut r = row![lead, clip(item.label.clone(), LABEL).color(ink)]
        .spacing(GAP)
        .align_y(Alignment::Center);
    if item.submenu.is_some() {
        r = r.push(icon(
            Icon::ChevronRight,
            ICON,
            if enabled { p.dim } else { alpha(p.dim, 0.38) },
            true,
        ));
    } else if item.check {
        r = r.push(icon(Icon::Check, ICON, p.on, true));
    } else if let Some(h) = &item.hint {
        r = r.push(label(
            hint(h),
            HINT,
            if enabled { p.dim } else { alpha(p.dim, 0.38) },
        ));
    }
    let press = match (&item.action, &item.submenu) {
        (_, Some(s)) if !s.is_empty() => Some(on_sub(index)),
        (Some(a), None) => Some(on_item(a.clone())),
        _ => None,
    };
    let b = button(container(r).center_y(Length::Fixed(size::MENU_ITEM)))
        .padding(Padding::from([0.0, ITEM_PAD_X]))
        .width(Length::Fill)
        .height(Length::Fixed(size::MENU_ITEM))
        .style(styles::row_button(look, ink, sub_open, look.r(8.0)))
        .on_press_maybe(press);
    if enabled {
        b.into()
    } else {
        tip(b, crate::strings::not_yet(), p, tooltip::Position::Right)
    }
}

/// A page's empty state: a line, a quieter line, an action.
pub fn empty_state<'a, M: 'a>(
    p: Pal,
    words: &str,
    sub: &str,
    action: Option<Element<'a, M>>,
) -> Element<'a, M> {
    let mut col = column![centred(
        words.to_string(),
        Type::new(16.0, 24.0, crate::theme::REGULAR),
        p.on
    )]
    .spacing(12)
    .align_x(Alignment::Center)
    .max_width(460);
    if !sub.is_empty() {
        col = col.push(
            container(centred(
                sub.to_string(),
                SECONDARY.weight(crate::theme::REGULAR),
                p.dim,
            ))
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

#[cfg(test)]
mod strip_tests {
    use super::strip;

    fn ls(s: &[&str]) -> Vec<(String, usize)> {
        s.iter()
            .enumerate()
            .map(|(i, l)| (l.to_string(), i * 10))
            .collect()
    }

    #[test]
    fn the_strip_shows_the_librarys_own_letters() {
        let l = ls(&["#", "A", "B", "Г", "Д", "日"]);
        assert_eq!(strip(&l, 30), l);
        assert!(strip(&l, 0).is_empty());
    }

    #[test]
    fn a_short_window_keeps_first_and_last() {
        let all: Vec<String> = (0..40).map(|i| format!("L{i}")).collect();
        let refs: Vec<&str> = all.iter().map(String::as_str).collect();
        let l = ls(&refs);
        let s = strip(&l, 10);
        assert_eq!(s.len(), 10);
        assert_eq!(s[0].0, "L0");
        assert_eq!(s[9].0, "L39");
        // In list order.
        assert!(s.windows(2).all(|w| w[0].1 < w[1].1));
    }
}

#[cfg(test)]
mod hint_tests {
    use super::hint_for;

    #[test]
    fn macos_writes_keys_its_own_way() {
        assert_eq!(hint_for("Ctrl I", true), "\u{2318}I");
        assert_eq!(hint_for("Del", true), "\u{2318}\u{232b}");
        assert_eq!(hint_for("Shift Del", true), "\u{21e7}\u{2318}\u{232b}");
        assert_eq!(hint_for("Alt \u{2191}", true), "\u{2325}\u{2191}");
        assert_eq!(hint_for("Enter", true), "\u{21a9}");
        assert_eq!(hint_for("F2", true), "F2");
        assert_eq!(hint_for("Ctrl I", false), "Ctrl I");
    }
}
