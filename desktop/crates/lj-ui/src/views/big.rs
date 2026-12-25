// Copyright (c) 2026 LatentJam Project
// SPDX-License-Identifier: Apache-2.0

//! The big player: the cover and controls on the left, the queue (or the words) on a card at the
//! right. Esc or ⌄ goes back.

use iced::widget::image::FilterMethod;
use iced::widget::{button, column, container, image, row, stack, Space};
use iced::{Alignment, ContentFit, Length, Padding};

use super::bar::{big_clock_of, look, titles, transport, volume, Clock, Ink};
use super::panel::{lyrics, queue_head, queue_list};
use super::El;
use crate::app::extra::X;
use crate::app::{App, MenuKind, Message, Panel, BIG_COVER};
use crate::patch::{self, Kind};
use crate::strings as s;
use crate::theme::{alpha, size, styles, Type, CAPTION, MEDIUM, PLAYER_TITLE, REGULAR, SECONDARY};
use crate::ui::components::{cover, icon_button_under, label};
use crate::ui::icons::{icon, Icon};
use crate::ui::layout::{Frame, Mode};
use crate::ui::widgets::clip::clip;
use crate::ui::widgets::hole::hole;
use crate::ui::widgets::row::anchor;
use crate::ui::widgets::wash::wash;

/// The row that plays when this one ends (`nextUpTrack`). At the end of a queue SMART still
/// adds to, nothing is promised.
fn next_up(ps: &lj_player::PlayerState) -> Option<&lj_player::TrackDescriptor> {
    use lj_player::RepeatMode;
    let at = usize::try_from(ps.queue_index).ok()?;
    match ps.repeat {
        RepeatMode::One => ps.track.as_ref(),
        _ if at + 1 < ps.queue.len() => ps.queue.get(at + 1),
        _ if ps.shuffle_mode == lj_player::ShuffleMode::Smart => None,
        RepeatMode::All => ps.queue.first(),
        RepeatMode::Off => None,
    }
}

/// The height of the "Next" line, kept at the end of the queue too.
const NEXT_UP: f32 = 36.0;

/// The next song as one quiet line that opens the queue (`NextUpRow`), where the queue is not
/// beside the player.
fn next_line<'a>(app: &'a App, width: f32) -> El<'a> {
    let p = app.look.p;
    let Some(t) = next_up(&app.ps) else {
        return Space::new().height(Length::Fixed(NEXT_UP)).into();
    };
    let title = t.title.as_deref().unwrap_or(s::untitled());
    let artist = app.credit_of_row(t);
    let song = app.lib.by_id.get(&t.id.0).copied();
    let picture = song.and_then(|i| app.thumb(i, (28.0, 6.0)));
    let line = row![
        cover(p, picture, 28.0, app.look.r(6.0), 1.0),
        clip(s::next_up(title, artist), SECONDARY).color(p.dim),
        icon(Icon::ChevronRight, 18.0, p.dim, false),
    ]
    .spacing(12)
    .align_y(Alignment::Center);
    button(container(line).center_y(Length::Fixed(NEXT_UP)))
        .padding(Padding::from([0.0, 4.0]))
        .width(Length::Fixed(width))
        .height(Length::Fixed(NEXT_UP))
        .style(styles::bare(p.dim))
        .on_press(Message::X(X::OpenQueue))
        .into()
}

pub fn view<'a>(app: &'a App, f: &Frame) -> El<'a> {
    let p = app.look.p;
    let paints = app.paints();
    let ink = Ink {
        on: p.on,
        dim: p.dim,
        on22: p.on22,
        play_bg: p.control,
        play_fg: p.on_control,
        off: false,
    };
    let narrow = f.mode == Mode::Narrow;
    // A window too low for it keeps its room for the cover.
    let says_next = narrow && f.height - f.top >= 530.0;
    let lyrics_on = !narrow && app.panel == Some(Panel::Lyrics);
    let more = anchor(
        icon_button_under(
            Icon::MoreVert,
            44.0,
            22.0,
            p.on,
            None,
            true,
            Some(Message::Nothing),
            s::more(),
            p,
        ),
        |r| Message::Menu(MenuKind::Player, r),
    );
    let mut head = row![icon_button_under(
        Icon::KeyboardArrowDown,
        44.0,
        24.0,
        p.on,
        None,
        true,
        Some(Message::BigPlayer(false)),
        s::close_player(),
        p
    )]
    .spacing(2)
    .align_y(Alignment::Center);
    if !narrow {
        head = head.push(Space::new().width(8));
        head = head.push(volume(app, ink, 96.0));
    }
    // Where the music goes, by name, as in the phone's player; a long name is cut.
    head = head.push(
        button(
            row![
                icon(Icon::OutputDevice, 20.0, p.dim, false),
                container(
                    clip(app.output_words(), SECONDARY)
                        .color(p.dim)
                        .width(Length::Shrink)
                )
                .max_width(200.0),
            ]
            .spacing(6)
            .align_y(Alignment::Center)
            .height(Length::Fixed(32.0)),
        )
        .padding(Padding::from([0.0, 8.0]))
        .style(styles::bare(p.dim))
        .on_press(Message::Output(crate::app::outputs::Out::Open)),
    );
    head = head.push(Space::new().width(Length::Fill));
    if app.lyrics_button() {
        head = head.push(icon_button_under(
            Icon::Lyrics,
            44.0,
            22.0,
            p.on,
            lyrics_on.then_some(p.sel),
            true,
            Some(Message::TogglePanel(Panel::Lyrics)),
            s::lyrics(),
            p,
        ));
    }
    head = head.push(app.heart(44.0, 22.0, p.on));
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
    let side =
        (f.height - f.top - 56.0 - 24.0 - 250.0 - if says_next { NEXT_UP + 8.0 } else { 0.0 })
            .min(left_w - 80.0)
            .clamp(96.0, max_side)
            .floor();
    let thumb_side = ((side / 32.0).ceil() * 32.0).min(BIG_COVER.0.ceil());
    let picture = app.playing_thumb((thumb_side, BIG_COVER.1));
    let cover_el = cover(p, picture, side, app.look.r(BIG_COVER.1), 1.0);
    // "Playing from" the place the queue was started from, SMART or not (the phone's queue
    // source), and the way back there; nothing when that is not known, with the line's room kept
    // so the player does not shift.
    let source = app.playing_from();
    let from: El<'a> = if source.is_empty() {
        Space::new().height(Length::Fixed(CAPTION.line)).into()
    } else {
        button(
            row![
                icon(Icon::QueueMusic, 14.0, p.dim, false),
                clip(s::playing_from(&source), CAPTION)
                    .color(p.dim)
                    .width(Length::Shrink)
            ]
            .spacing(6)
            .align_y(Alignment::Center),
        )
        .padding(0)
        .style(styles::bare(p.dim))
        .on_press(Message::OpenSource)
        .into()
    };
    let seek_w = (left_w - 80.0).clamp(160.0, 520.0);
    // The seek line and the clock, which a picture of their own can stand for (`crate::patch`):
    // `crate::ui::widgets::hole::geometry` reads this layout.
    let moving = big_clock_of(Clock::of(app), ink, p, seek_w);
    // The blurred cover when it is chosen and ready (Settings → Appearance → Player background).
    let backdrop = app.backdrop();
    let moving: El<'a> =
        if app.picture_on() && app.patch.mode() == patch::Mode::Under && backdrop.is_none() {
            // Only on the plain surface under the cloud; over the window's drawing the picture would
            // need the surface under it, which is not one colour here.
            let mut look = look(app, Kind::Big, ink, p.bg);
            look.below = size::CLOUD_PLAYER;
            hole(app.patch.clone(), look, moving).into()
        } else {
            moving
        };
    let moving = super::bar::with_bubble(app, Kind::Big, moving);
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
        from,
        Space::new().height(10),
        moving,
        Space::new().height(8),
        transport(app, ink, 64.0, 18.0),
    ]
    .push(says_next.then(|| Space::new().height(8)))
    .push(says_next.then(|| next_line(app, seek_w)))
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
                container(label(s::lyrics(), Type::new(14.0, 20.0, MEDIUM), p.on))
                    .padding(Padding::from([0.0, 16.0]))
                    .height(Length::Fixed(size::PANEL_HEAD))
                    .center_y(Length::Fixed(size::PANEL_HEAD)),
                lyrics(app, 22.0, Padding::from([12.0, 28.0])),
            ]
            .into()
        } else {
            column![
                queue_head(app, false),
                queue_list(app, 8.0, f.height - f.top - 56.0 - 20.0 - size::PANEL_HEAD)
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
    let page = super::below_bar(f.top, column![head, body])
        .width(Length::Fill)
        .height(Length::Fill);
    let (back, floor): (El<'a>, El<'a>) = match backdrop {
        // PlayerCloud.kt `PlayerCoverBackdrop`: the cover filling the player, blurred, under
        // the floor at the dim the words need. A still picture: nothing moves at rest.
        Some(b) => (
            image(b.picture.clone())
                .width(Length::Fill)
                .height(Length::Fill)
                .content_fit(ContentFit::Cover)
                .filter_method(FilterMethod::Linear)
                .into(),
            container(Space::new())
                .width(Length::Fill)
                .height(Length::Fill)
                .style(styles::surface(alpha(p.bg, b.dim)))
                .into(),
        ),
        None => {
            let empty = || Space::new().width(Length::Fill).height(Length::Fill);
            let cloud = wash(paints.cloud, size::CLOUD_PLAYER, app.scale, empty());
            (cloud.into(), empty().into())
        }
    };
    // The page has the same place over either: the cover comes and goes with the songs, and the
    // queue beside it stays where it was scrolled to.
    stack![back, floor, page]
        .width(Length::Fill)
        .height(Length::Fill)
        .into()
}
