// Copyright (c) 2026 LatentJam Project
// SPDX-License-Identifier: Apache-2.0

//! The right panel: Queue or Lyrics (340 px, 360 from 1600 px; the whole page in a narrow window).

use std::ops::Range;

use iced::widget::{column, container, mouse_area, row, scrollable, Space};
use iced::{Alignment, Background, Color, Length, Padding};
use lj_tags::LyricLine;

use super::rows::{track_row, RowKind, RowSpec};
use super::El;
use crate::app::lyrics::{Timeline, END_ROOM, LYRICS_NOW};
use crate::app::{App, MenuKind, Message, Panel, QueueEvent, QUEUE_LIST};
use crate::strings as s;
use crate::theme::{size, styles, Type, BODY, MEDIUM, REGULAR, SEMIBOLD};
use crate::ui::components::{at_start, centred, icon_button_under, label};
use crate::ui::icons::Icon;
use crate::ui::layout::Frame;
use crate::ui::vlist;
use crate::ui::widgets::hand::hand;
use crate::ui::widgets::kept::kept;
use crate::ui::widgets::mirror::bar_at_end;
use crate::ui::widgets::reorder::reorder;
use crate::ui::widgets::row::{anchor, row as row_area};

pub fn view<'a>(app: &'a App, which: Panel, f: &Frame) -> El<'a> {
    let p = app.look.p;
    let width = match f.panel {
        Some(w) if f.mode != crate::ui::layout::Mode::Narrow => Length::Fixed(w - 1.0),
        _ => Length::Fill,
    };
    let body = match which {
        Panel::Queue => column![
            queue_head(app, true),
            queue_list(app, 6.0, f.body_height() - size::PANEL_HEAD)
        ],
        Panel::Lyrics => column![
            lyrics_head(app, true),
            lyrics(app, 18.0, Padding::from([8.0, 20.0]))
        ],
    };
    let body = super::below_bar(f.top, body).height(Length::Fill);
    container(body)
        .width(width)
        .height(Length::Fill)
        .style(move |_| container::Style {
            background: Some(Background::Color(p.low)),
            ..Default::default()
        })
        .into()
}

pub fn queue_head<'a>(app: &'a App, close: bool) -> El<'a> {
    let p = app.look.p;
    let n = app.ps.queue.len();
    let title = if n == 0 {
        s::queue().to_string()
    } else {
        s::queue_count(n)
    };
    let mut r =
        row![container(label(title, Type::new(14.0, 20.0, MEDIUM), p.on)).width(Length::Fill)]
            .spacing(4)
            .align_y(Alignment::Center);
    // Nothing to save, no button (NowPlayingScreen.kt:1936).
    if n > 0 {
        r = r.push(anchor(
            icon_button_under(
                Icon::LibraryAdd,
                32.0,
                18.0,
                p.dim,
                None,
                true,
                Some(Message::Nothing),
                s::add_to_playlist(),
                p,
            ),
            |r| Message::Menu(MenuKind::SaveQueue, r),
        ));
    }
    if close {
        r = r.push(icon_button_under(
            Icon::Close,
            32.0,
            18.0,
            p.dim,
            None,
            true,
            Some(Message::ClosePanel),
            s::close_queue(),
            p,
        ));
    }
    container(r)
        .padding(Padding {
            top: 0.0,
            right: 6.0,
            bottom: 0.0,
            left: 12.0,
        })
        .height(Length::Fixed(size::PANEL_HEAD))
        .center_y(Length::Fixed(size::PANEL_HEAD))
        .into()
}

fn lyrics_head<'a>(app: &'a App, close: bool) -> El<'a> {
    let p = app.look.p;
    let mut r = row![
        container(label(s::lyrics(), Type::new(14.0, 20.0, MEDIUM), p.on)).width(Length::Fill)
    ]
    .align_y(Alignment::Center);
    if close {
        r = r.push(icon_button_under(
            Icon::Close,
            32.0,
            18.0,
            p.dim,
            None,
            true,
            Some(Message::ClosePanel),
            s::close(),
            p,
        ));
    }
    container(r)
        .padding(Padding {
            top: 0.0,
            right: 6.0,
            bottom: 0.0,
            left: 16.0,
        })
        .height(Length::Fixed(size::PANEL_HEAD))
        .center_y(Length::Fixed(size::PANEL_HEAD))
        .into()
}

fn queue_row<'a>(app: &'a App, i: usize, pad: f32) -> El<'a> {
    let t = &app.ps.queue[i];
    let song = app.lib.by_id.get(&t.id.0).copied();
    let current = app.ps.queue_index;
    track_row(
        app,
        RowSpec {
            n: i,
            song,
            title: t.title.clone().unwrap_or_default(),
            // The credit whole, as the phone keeps it: the note is a mark of its own.
            artist: app.credit_of_row(t).to_string(),
            album: None,
            duration_ms: t.duration_ms.unwrap_or(0),
            album_w: None,
            artist_line: true,
            pad,
            selected: app.queue_sel == Some(i) && app.drag.is_none(),
            playing: current >= 0 && i == current as usize,
            played: current >= 0 && i < current as usize,
            kind: RowKind::Queue,
            // A track SMART did not choose but that keeps the music going is said so.
            note: app
                .ps
                .smart_continuations
                .contains(&t.id)
                .then_some(s::queue_continuation()),
            lyric: None,
        },
    )
}

/// The queue's rows: only those in view are built; rows can be dragged to a new place.
pub fn queue_list<'a>(app: &'a App, pad_x: f32, height: f32) -> El<'a> {
    let p = app.look.p;
    let count = app.ps.queue.len();
    if count == 0 {
        let words = if app.ps.track.is_none() {
            s::nothing_playing()
        } else {
            s::queue_empty()
        };
        return container(label(words, BODY, p.dim))
            .center(Length::Fill)
            .into();
    }
    let view_h = if app.queue_height > 0.0 {
        app.queue_height
    } else {
        height
    };
    let range = vlist::uniform(
        count,
        size::ROW,
        app.queue_scroll,
        view_h.max(height),
        size::ROW * 4.0,
    );
    let rows: Vec<El<'a>> = range.clone().map(|i| queue_row(app, i, 8.0)).collect();
    let ghost = app
        .drag
        .filter(|&d| d < count)
        .map(|d| queue_row(app, d, 8.0));
    let list = reorder(
        rows,
        range.start,
        count,
        size::ROW,
        |i| Message::Queue(QueueEvent::DragStart(i)),
        |from, to| Message::Queue(QueueEvent::Drop(from, to)),
        |dy| Message::Queue(QueueEvent::AutoScroll(dy)),
        Message::Queue(QueueEvent::DragCancel),
    )
    .ghost(ghost)
    .locked(app.menu.is_some())
    .lift(p.highest, p.line, app.look.r(12.0));
    bar_at_end(
        scrollable(container(list).padding(Padding::from([0.0, pad_x])))
            .id(QUEUE_LIST)
            .on_scroll(Message::QueueScrolled)
            .direction(scrollable::Direction::Vertical(
                scrollable::Scrollbar::new()
                    .width(6)
                    .scroller_width(6)
                    .margin(2),
            ))
            .style(styles::scrollbar(p))
            .width(Length::Fill)
            .height(Length::Fill),
    )
}

/// The playing track's words; with times, the lines being sung stand out
/// (`lyrics::Timeline::lit_at`), the list keeps them in view and a click on a timed line plays
/// from there (NowPlayingScreen.kt's `SyncedLyricsBody`).
pub fn lyrics<'a>(app: &'a App, size_px: f32, pad: Padding) -> El<'a> {
    let p = app.look.p;
    if app.ps.track.is_none() {
        return container(label(s::nothing_playing(), BODY, p.dim))
            .center(Length::Fill)
            .into();
    }
    let Some((_, found)) = &app.lyrics else {
        return Space::new().width(Length::Fill).height(Length::Fill).into();
    };
    let Some(l) = found else {
        return container(centred(
            s::lyrics_not_found().to_string(),
            Type::new(14.0, 18.2, REGULAR),
            p.dim,
        ))
        .padding(24)
        .center(Length::Fill)
        .into();
    };
    let synced = l.synced();
    let lit = if synced {
        Timeline::new(&l.lines).lit_at(app.ps.position_ms)
    } else {
        0..0
    };
    let col = column(l.lines.chunks(STRETCH).enumerate().map(|(n, lines)| {
        let start = n * STRETCH;
        let within = |i: usize| i.saturating_sub(start).min(lines.len());
        let look = LinesLook {
            size_px,
            synced,
            lit: within(lit.start)..within(lit.end),
            now: (!lit.is_empty() && (start..start + lines.len()).contains(&lit.start))
                .then(|| lit.start - start),
            on: p.on,
            dim: p.dim,
            rtl: crate::i18n::rtl(),
        };
        kept(lines, look, lyric_lines)
    }));
    let list = bar_at_end(
        scrollable(container(col.width(Length::Fill)).padding(Padding {
            bottom: pad.bottom + if synced { END_ROOM } else { 0.0 },
            ..pad
        }))
        .id(crate::app::LYRICS_LIST)
        .style(styles::scrollbar(p))
        .width(Length::Fill)
        .height(Length::Fill),
    );
    hand(12.0, Message::LyricsHand, list).into()
}

/// So many lines are built and laid out together, and only when one of them changes its looks: the
/// lyrics may be a whole book's.
const STRETCH: usize = 50;

/// How a stretch of the lyrics is drawn; its lines are counted from its first.
#[derive(Clone, PartialEq)]
struct LinesLook {
    size_px: f32,
    synced: bool,
    lit: Range<usize>,
    /// The line the list follows.
    now: Option<usize>,
    on: Color,
    dim: Color,
    /// Where a line starts depends on it.
    rtl: bool,
}

fn lyric_lines(lines: &[LyricLine], look: &LinesLook) -> El<'static> {
    let size_px = look.size_px;
    let cells = lines.iter().enumerate().map(|(i, line)| -> El<'static> {
        let on = look.lit.contains(&i);
        // Plain lyrics are all one ink; timed ones dim but for the lines being sung.
        let color = if !look.synced || on {
            look.on
        } else {
            crate::theme::alpha(look.dim, 0.6)
        };
        let font = if on { SEMIBOLD } else { REGULAR };
        // A timed but wordless line is an instrumental gap; it shows that it is one.
        let words = if lj_tags::kt::is_blank(&line.text) && line.time_ms.is_some() {
            "\u{266A}".to_string()
        } else {
            line.text.clone()
        };
        let mut cell = container(at_start(
            words,
            Type::new(size_px, size_px + 8.0, font),
            color,
        ))
        .width(Length::Fill)
        .padding(Padding {
            top: 0.0,
            right: 0.0,
            bottom: size_px - 4.0,
            left: 0.0,
        });
        if look.now == Some(i) {
            cell = cell.id(LYRICS_NOW);
        }
        match line.time_ms {
            // A finger may scroll the list from here: only its tap is a press.
            Some(ms) => row_area(mouse_area(cell).interaction(iced::mouse::Interaction::Pointer))
                .on_press(move |_| Message::LyricsSeek(ms))
                .into(),
            None => cell.into(),
        }
    });
    column(cells).width(Length::Fill).into()
}
