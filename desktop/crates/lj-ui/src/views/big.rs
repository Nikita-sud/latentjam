// Copyright (c) 2026 LatentJam Project
// SPDX-License-Identifier: Apache-2.0

//! The big player: the cover and controls on the left, the queue (or the words) on a card at the
//! right. Esc or ⌄ goes back.

use iced::widget::{button, column, container, row, stack, tooltip, Space};
use iced::{Alignment, Length, Padding};

use super::bar::{seek, titles, transport, volume, Ink};
use super::pages::wash;
use super::panel::{lyrics, queue_head, queue_list};
use super::El;
use crate::app::{App, MenuKind, Message, Panel, BIG_COVER};
use crate::strings as s;
use crate::theme::{size, styles, Type, CAPTION, MEDIUM, PLAYER_TITLE, REGULAR};
use crate::ui::components::{cover, icon_button, label, tip};
use crate::ui::icons::{icon, Icon};
use crate::ui::layout::{Frame, Mode};
use crate::ui::widgets::row::anchor;

pub fn view<'a>(app: &'a App, f: &Frame) -> El<'a> {
    let p = app.look.p;
    let paints = app.paints();
    let ink = Ink {
        on: p.on,
        dim: p.dim,
        on22: p.on22,
        play_bg: p.primary,
        play_fg: p.on_primary,
        off: false,
    };
    let narrow = f.mode == Mode::Narrow;
    let lyrics_on = app.panel == Some(Panel::Lyrics);
    let more = anchor(
        icon_button(
            Icon::MoreVert,
            44.0,
            22.0,
            p.on,
            None,
            true,
            Some(Message::Nothing),
            s::MORE,
            p,
        ),
        |r| Message::Menu(MenuKind::Player, r),
    );
    let mut head = row![icon_button(
        Icon::KeyboardArrowDown,
        44.0,
        24.0,
        p.on,
        None,
        true,
        Some(Message::BigPlayer(false)),
        s::CLOSE_PLAYER,
        p
    )]
    .spacing(2)
    .align_y(Alignment::Center);
    if !narrow {
        head = head.push(Space::new().width(8));
        head = head.push(volume(app, ink, 96.0));
    }
    head = head.push(Space::new().width(Length::Fill));
    head = head.push(icon_button(
        Icon::Lyrics,
        44.0,
        22.0,
        p.on,
        lyrics_on.then_some(p.sel),
        true,
        Some(Message::TogglePanel(Panel::Lyrics)),
        s::LYRICS,
        p,
    ));
    head = head.push(icon_button(
        Icon::Favorite,
        44.0,
        22.0,
        p.on,
        None,
        false,
        None::<Message>,
        s::FAVORITE_SOON,
        p,
    ));
    head = head.push(more);
    let head = container(head)
        .padding(Padding::from([0.0, 8.0]))
        .height(Length::Fixed(56.0))
        .center_y(Length::Fixed(56.0));

    // The cover takes what height is left after the words and controls (240 px of them).
    let left_w = if narrow {
        f.width
    } else {
        f.width * (1.0 / 1.85) - 12.0
    };
    let max_side = if narrow { 220.0 } else { BIG_COVER.0 };
    let side = (f.height - 56.0 - 24.0 - 250.0)
        .min(left_w - 80.0)
        .clamp(96.0, max_side)
        .floor();
    let thumb_side = ((side / 32.0).ceil() * 32.0).min(BIG_COVER.0.ceil());
    let picture = app.playing_thumb((thumb_side, BIG_COVER.1));
    let cover_el = cover(p, picture, side, app.look.r(BIG_COVER.1), 1.0);
    let from = if app.playing_from.is_empty() {
        s::TAB_TRACKS
    } else {
        app.playing_from.as_str()
    };
    let dur = app.duration_ms();
    let pos = app.seeking.map(|v| v as i64).unwrap_or(app.ps.position_ms);
    let right_time = if app.settings.time_remaining && dur > 0 {
        format!("\u{2212}{}", s::time(dur - pos))
    } else {
        s::time(dur)
    };
    let toggle = button(label(right_time, CAPTION, p.dim))
        .padding(0)
        .style(styles::bare(p.dim))
        .on_press(Message::ToggleTime);
    let times = row![
        label(s::time(pos), CAPTION, p.dim),
        Space::new().width(Length::Fill),
        tip(toggle, s::TIME_TOGGLE, p, tooltip::Position::Top),
    ]
    .width(Length::Fill);
    let seek_w = (left_w - 80.0).clamp(160.0, 520.0);
    let left = column![
        container(cover_el).center(Length::Fill),
        Space::new().height(10),
        container(titles(
            app,
            PLAYER_TITLE,
            Type::new(14.0, 20.0, REGULAR),
            p.on,
            p.dim,
            true
        ))
        .max_width(seek_w.max(320.0)),
        Space::new().height(4),
        row![
            icon(Icon::QueueMusic, 14.0, p.dim, false),
            label(s::playing_from(from), CAPTION, p.dim)
        ]
        .spacing(6)
        .align_y(Alignment::Center),
        Space::new().height(10),
        container(seek(app, ink, 26.0))
            .width(Length::Fixed(seek_w))
            .height(Length::Fixed(36.0))
            .center_y(Length::Fixed(36.0)),
        container(times).width(Length::Fixed(seek_w)),
        Space::new().height(8),
        transport(app, ink, 64.0, 18.0),
    ]
    .align_x(Alignment::Center)
    .width(Length::FillPortion(100))
    .height(Length::Fill)
    .padding(Padding {
        top: 0.0,
        right: if narrow { 24.0 } else { 40.0 },
        bottom: 24.0,
        left: if narrow { 24.0 } else { 40.0 },
    });

    let mut body = row![left].height(Length::Fill);
    if !narrow {
        let inner: El<'a> = if lyrics_on {
            column![
                container(label(s::LYRICS, Type::new(14.0, 20.0, MEDIUM), p.on))
                    .padding(Padding::from([0.0, 16.0]))
                    .height(Length::Fixed(size::PANEL_HEAD))
                    .center_y(Length::Fixed(size::PANEL_HEAD)),
                lyrics(app, 22.0, Padding::from([12.0, 28.0])),
            ]
            .into()
        } else {
            column![
                queue_head(app, false),
                queue_list(app, 8.0, f.height - 56.0 - 20.0 - size::PANEL_HEAD)
            ]
            .into()
        };
        body = body.push(
            container(
                container(inner)
                    .width(Length::Fill)
                    .height(Length::Fill)
                    .style(styles::rounded(p.high, app.look.r(24.0))),
            )
            .padding(Padding {
                top: 8.0,
                right: 12.0,
                bottom: 12.0,
                left: 0.0,
            })
            .width(Length::FillPortion(85))
            .height(Length::Fill),
        );
    }
    stack![
        wash(paints.cloud, size::CLOUD_PLAYER),
        column![head, body].width(Length::Fill).height(Length::Fill),
    ]
    .width(Length::Fill)
    .height(Length::Fill)
    .into()
}
