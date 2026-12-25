// Copyright (c) 2026 LatentJam Project
// SPDX-License-Identifier: Apache-2.0

//! The player bar (88 px; 72 in a narrow window) and the pieces the big player shares with it.

use iced::widget::{button, column, container, mouse_area, row, slider, tooltip, Space};
use iced::{mouse, Alignment, Background, Color, Length, Padding};
use lj_player::RepeatMode;

use super::El;
use crate::app::{App, MenuKind, Message, Page, Panel, BAR_COVER};
use crate::i18n::rtl;
use crate::patch::{self, Kind, Look};
use crate::strings as s;
use crate::theme::accent::Paints;
use crate::theme::styles::{self, mix};
use crate::theme::{Pal, Type, BODY, CAPTION, SECONDARY};
use crate::ui::components::{cover, icon_button, label, placeholder, tip};
use crate::ui::icons::{icon, Icon};
use crate::ui::layout::{Frame, Mode};
use crate::ui::widgets::bubble::bubble;
use crate::ui::widgets::clip::clip;
use crate::ui::widgets::hole::{hole, punched};
use crate::ui::widgets::keyless::keyless;
use crate::ui::widgets::mirror::{self, upright};
use crate::ui::widgets::row::anchor;

/// Colours the bar's controls use.
#[derive(Clone, Copy)]
pub struct Ink {
    pub on: Color,
    pub dim: Color,
    pub on22: Color,
    /// The play button's surface and glyph.
    pub play_bg: Color,
    pub play_fg: Color,
    /// Nothing playing: everything drawn at 38 % over the bar.
    pub off: bool,
}

impl Ink {
    pub fn of(app: &App, paints: &Paints) -> Ink {
        Ink {
            on: paints.on,
            dim: paints.on65,
            on22: paints.on22,
            play_bg: app.look.p.control,
            play_fg: app.look.p.on_control,
            off: false,
        }
    }

    /// The empty bar: the transport at 38 % over the container colour.
    pub fn off(app: &App) -> Ink {
        let p = app.look.p;
        // Disabled icon buttons draw their glyphs at 38 % themselves; only the play button's
        // surface needs mixing by hand (iced has no group opacity).
        let play_bg = mix(p.cont, p.control, 0.38);
        Ink {
            on: p.on,
            dim: p.dim,
            on22: p.on22,
            play_bg,
            play_fg: mix(play_bg, p.on_control, 0.38),
            off: true,
        }
    }
}

pub fn play_button<'a>(app: &'a App, side: f32, ink: Ink) -> El<'a> {
    let playing = app.ps.playing && !ink.off;
    let radius = if playing {
        (side / 3.0).floor()
    } else {
        side / 2.0
    };
    let b = button(
        container(icon(
            if playing {
                Icon::Pause
            } else {
                Icon::PlayArrow
            },
            (side / 2.0).floor(),
            ink.play_fg,
            true,
        ))
        .center_x(Length::Fixed(side))
        .center_y(Length::Fixed(side)),
    )
    .padding(0)
    .width(Length::Fixed(side))
    .height(Length::Fixed(side))
    .style(styles::icon_button(ink.play_fg, Some(ink.play_bg), radius))
    .on_press_maybe((!ink.off).then_some(Message::Toggle));
    tip(
        b,
        if playing { s::pause() } else { s::play() },
        app.look.p,
        tooltip::Position::Top,
    )
}

/// What the mode button says of SMART besides the mode: that it is choosing, why it cannot be
/// chosen, or how much of the library it knows yet.
fn smart_note(app: &App) -> Option<String> {
    let analysis = &app.x.analysis;
    if app.ps.shuffle_mode == lj_player::ShuffleMode::Smart && app.ps.smart_planning {
        Some(s::mode_smart_planning().to_string())
    } else if !app.settings.smart_enabled {
        Some(s::mode_smart_off().to_string())
    } else if matches!(analysis.state, lj_app_analysis::State::NoModels) {
        Some(s::mode_smart_no_models().to_string())
    } else if analysis.total > 0 && analysis.done < analysis.total {
        Some(s::mode_smart_learning(
            analysis.done,
            analysis.total,
            lj_smart::engine::required_audio_corpus(analysis.total),
        ))
    } else {
        None
    }
}

/// Previous and next in the order a row takes them: previous is on the left in every language,
/// as on the phone (`TimeDirection`), so a row that will be mirrored takes them turned.
fn along_time<'a>(previous: El<'a>, next: El<'a>) -> (El<'a>, El<'a>) {
    if rtl() {
        (next, previous)
    } else {
        (previous, next)
    }
}

/// Repeat, previous, play, next, mode. Right to left, repeat and mode change places.
pub fn transport<'a>(app: &'a App, ink: Ink, play: f32, gap: f32) -> El<'a> {
    let p = app.look.p;
    let live = !ink.off;
    let (rep_icon, rep_words, rep_on) = match app.ps.repeat {
        RepeatMode::Off => (Icon::Repeat, s::repeat_off(), false),
        RepeatMode::All => (Icon::Repeat, s::repeat_all(), true),
        RepeatMode::One => (Icon::RepeatOne, s::repeat_one(), true),
    };
    let (mode_icon, mode_name, mode_ink) = match app.ps.shuffle_mode {
        _ if !live => (Icon::Straight, s::mode_in_order(), ink.dim),
        lj_player::ShuffleMode::Off => (Icon::Straight, s::mode_in_order(), ink.dim),
        lj_player::ShuffleMode::On => (Icon::Shuffle, s::mode_shuffle(), ink.on),
        // Planning is shown still (dimmed), not animated: no frames while SMART thinks.
        lj_player::ShuffleMode::Smart if app.ps.smart_planning => {
            (Icon::Mark, s::mode_smart(), ink.dim)
        }
        lj_player::ShuffleMode::Smart => (Icon::Mark, s::mode_smart(), ink.on),
    };
    let mode_words = match smart_note(app) {
        Some(note) => format!("{}\n{note}", s::mode_tooltip(mode_name)),
        None => s::mode_tooltip(mode_name),
    };
    let big = play > 50.0;
    let (skip, skip_icon) = if big { (48.0, 32.0) } else { (40.0, 28.0) };
    let (small, small_icon) = if big { (44.0, 24.0) } else { (36.0, 20.0) };
    let off = |m: Message| live.then_some(m);
    let previous = icon_button(
        Icon::SkipPrevious,
        skip,
        skip_icon,
        ink.on,
        None,
        true,
        off(Message::Previous),
        s::previous(),
        p,
    );
    let next = icon_button(
        Icon::SkipNext,
        skip,
        skip_icon,
        ink.on,
        None,
        true,
        off(Message::Next),
        s::next(),
        p,
    );
    let (first, last) = along_time(previous, next);
    row![
        icon_button(
            rep_icon,
            small,
            small_icon,
            if rep_on { ink.on } else { ink.dim },
            None,
            true,
            off(Message::CycleRepeat),
            rep_words,
            p
        ),
        first,
        play_button(app, play, ink),
        last,
        anchor(
            icon_button(
                mode_icon,
                small,
                small_icon,
                mode_ink,
                None,
                true,
                off(Message::CycleMode),
                &mode_words,
                p
            ),
            |r| Message::Menu(MenuKind::Mode, r),
        )
        .on_right_click(),
    ]
    .spacing(gap)
    .align_y(Alignment::Center)
    .into()
}

/// The seek line's rail height and its handle's width.
pub const SEEK_RAIL: f32 = 4.0;
pub const SEEK_HANDLE: f32 = 4.0;

/// What the seek line and the clock show.
#[derive(Clone, Copy, Debug)]
pub struct Clock {
    /// The track's length (the player's word, else the tags').
    pub duration_ms: i64,
    pub position_ms: i64,
    /// Where the line is held while it is dragged.
    pub seeking: Option<f32>,
    /// The right label shows the time left.
    pub remaining: bool,
}

impl Clock {
    pub fn of(app: &App) -> Clock {
        Clock {
            duration_ms: app.duration_ms(),
            position_ms: app.ps.position_ms,
            seeking: app.seeking,
            remaining: app.settings.time_remaining,
        }
    }
}

/// The seek line: 4 px rail, 4 × `handle` bar; seeks when let go, the wheel moves 5 s.
fn seek_line<'a>(clock: Clock, ink: Ink, handle: f32) -> El<'a> {
    let dur = clock.duration_ms.max(1) as f32;
    let pos = clock
        .seeking
        .unwrap_or(clock.position_ms as f32)
        .clamp(0.0, dur);
    let s = slider(0.0..=dur, pos, Message::SeekPreview)
        .on_release(Message::SeekCommit)
        .step(250.0_f32)
        .height(handle)
        .width(Length::Fill)
        .style(styles::line_slider(
            ink.on,
            ink.on22,
            SEEK_RAIL,
            SEEK_HANDLE as u16,
        ));
    mouse_area(s)
        .on_scroll(|d| {
            let y = match d {
                mouse::ScrollDelta::Lines { y, .. } => y,
                mouse::ScrollDelta::Pixels { y, .. } => y,
            };
            Message::SeekWheel(y)
        })
        .into()
}

/// What the picture of the seek line needs from the window (see `crate::patch`).
pub(crate) fn look(app: &App, kind: Kind, ink: Ink, fill: Color) -> Look {
    Look {
        kind,
        scale: app.scale,
        fill,
        on: ink.on,
        on22: ink.on22,
        dim: ink.dim,
        caption: CAPTION,
        duration_ms: app.duration_ms(),
        seeking: app.seeking,
        remaining: app.settings.time_remaining,
        handle: true,
        below: 0.0,
        position_ms: app.ps.position_ms,
    }
}

/// `line` as a picture of its own when the window shows one (macOS), else as it is; with the
/// bubble over its handle while it is dragged.
fn moving<'a>(app: &'a App, kind: Kind, ink: Ink, fill: Color, line: El<'a>) -> El<'a> {
    let line = if app.picture_on() {
        hole(app.patch.clone(), look(app, kind, ink, fill), line).into()
    } else {
        line
    };
    with_bubble(app, kind, line)
}

/// The scrub bubble's time (`titleSmall`, PlayerSeekBar.kt:354) and lyric line (`labelSmall`
/// in two lines at most and at least, 230 wide at most, centred: :366-374; the window's caption
/// type is its small text).
const BUBBLE_TIME: Type = Type::new(14.0, 20.0, crate::theme::MEDIUM);
const BUBBLE_LYRIC_WIDTH: f32 = 230.0;

/// `row` (of `kind`) with, while the seek line is dragged, the bubble over its handle: the time
/// there and the lyric line sung there when the song's timed lyrics are read
/// (PlayerSeekBar.kt:126-133, 273-286, 319-379). Not on a wheel turn or at rest: only a held
/// line shows it. Time runs left to right in every language, so this row is never mirrored.
pub(crate) fn with_bubble<'a>(app: &'a App, kind: Kind, row: El<'a>) -> El<'a> {
    let floating = app.seeking.map(|ms| {
        let dur = app.duration_ms().max(1) as f32;
        let ms = ms.clamp(0.0, dur);
        let p = app.look.p;
        let mut words = column![label(s::time(ms as i64), BUBBLE_TIME, p.on)]
            .spacing(2)
            .align_x(Alignment::Center);
        if let Some(line) = app.lyric_at(ms as i64) {
            words = words.push(
                container(crate::ui::components::centred(
                    line.to_string(),
                    CAPTION,
                    p.on,
                ))
                .max_width(BUBBLE_LYRIC_WIDTH)
                .height(Length::Fixed(2.0 * CAPTION.line))
                .clip(true),
            );
        }
        let el: El<'a> = container(words)
            .padding(Padding::from([6.0, 10.0]))
            .style(styles::tooltip_box(p))
            .into();
        (ms / dur, el)
    });
    upright(bubble(kind, SEEK_HANDLE, floating, row))
}

/// Position, seek line, length (or time left: click to switch).
fn time_row<'a>(app: &'a App, ink: Ink, fill: Color) -> El<'a> {
    let row = time_row_of(Clock::of(app), ink, app.look.p);
    moving(app, Kind::Wide, ink, fill, row)
}

/// The time row itself: its layout is what [`crate::ui::widgets::hole::geometry`] reads.
pub(crate) fn time_row_of<'a>(clock: Clock, ink: Ink, p: Pal) -> El<'a> {
    let dur = clock.duration_ms;
    let pos = clock.seeking.map(|v| v as i64).unwrap_or(clock.position_ms);
    let right = if clock.remaining && dur > 0 {
        format!("\u{2212}{}", s::time(dur - pos))
    } else {
        s::time(dur)
    };
    let toggle = button(label(right, CAPTION, ink.dim))
        .padding(0)
        .style(styles::bare(ink.dim))
        .on_press_maybe((!ink.off).then_some(Message::ToggleTime));
    row![
        container(label(s::time(pos), CAPTION, ink.dim))
            .width(Length::Fixed(44.0))
            .align_x(Alignment::End),
        seek_line(clock, ink, 18.0),
        container(tip(toggle, s::time_toggle(), p, tooltip::Position::Top))
            .width(Length::Fixed(44.0)),
    ]
    .spacing(10)
    .align_y(Alignment::Center)
    .into()
}

/// The big player's seek line with the position and the length under it, `width` wide: its
/// layout is what [`crate::ui::widgets::hole::geometry`] reads.
pub(crate) fn big_clock_of<'a>(clock: Clock, ink: Ink, p: Pal, width: f32) -> El<'a> {
    let dur = clock.duration_ms;
    let pos = clock.seeking.map(|v| v as i64).unwrap_or(clock.position_ms);
    let right = if clock.remaining && dur > 0 {
        format!("\u{2212}{}", s::time(dur - pos))
    } else {
        s::time(dur)
    };
    let toggle = button(label(right, CAPTION, ink.dim))
        .padding(0)
        .style(styles::bare(ink.dim))
        .on_press(Message::ToggleTime);
    let times = row![
        label(s::time(pos), CAPTION, ink.dim),
        Space::new().width(Length::Fill),
        tip(toggle, s::time_toggle(), p, tooltip::Position::Top),
    ]
    .width(Length::Fill);
    column![
        container(seek_line(clock, ink, 26.0))
            .width(Length::Fixed(width))
            .height(Length::Fixed(36.0))
            .center_y(Length::Fixed(36.0)),
        container(times).width(Length::Fixed(width)),
    ]
    .into()
}

pub fn volume<'a>(app: &'a App, ink: Ink, width: f32) -> El<'a> {
    let p = app.look.p;
    let muted = app.ps.volume <= 0.0;
    row![
        icon_button(
            if muted {
                Icon::VolumeOff
            } else {
                Icon::VolumeUp
            },
            32.0,
            20.0,
            ink.on,
            None,
            true,
            Some(Message::Mute),
            if muted { s::unmute() } else { s::mute() },
            p
        ),
        container(keyless(mirror::slider(|turned| {
            let (value, before, after) = if turned {
                (1.0 - app.ps.volume, ink.on22, ink.on)
            } else {
                (app.ps.volume, ink.on, ink.on22)
            };
            slider(0.0..=1.0, value, Message::Volume)
                .on_release(Message::VolumeLetGo)
                .step(0.01_f32)
                .height(14.0)
                .style(move |theme, status| {
                    let mut look = styles::line_slider(before, after, 4.0, 4)(theme, status);
                    // The handle keeps its colour whichever rail is the filled one.
                    look.handle.background = ink.on.into();
                    look
                })
                .into()
        })))
        .width(Length::Fixed(width)),
    ]
    .spacing(6)
    .align_y(Alignment::Center)
    .into()
}

/// The output in use, in words, and the way to choose another: the bar's icon alone, its words
/// in the tooltip.
fn output_button<'a>(app: &'a App, on: Color) -> El<'a> {
    icon_button(
        Icon::OutputDevice,
        36.0,
        20.0,
        on,
        None,
        true,
        Some(Message::Output(crate::app::outputs::Out::Open)),
        &format!("{}\n{}", s::output_title(), app.output_words()),
        app.look.p,
    )
}

/// Title, and "Artist — Album" with each a link.
pub fn titles<'a>(
    app: &'a App,
    title_ty: Type,
    sub_ty: Type,
    on: Color,
    dim: Color,
    centered: bool,
) -> El<'a> {
    let Some(t) = &app.ps.track else {
        return Space::new().into();
    };
    let title = t.title.clone().unwrap_or_default();
    let song = app.playing_song();
    let artist_name = app.credit_of_row(t).to_string();
    let album_page = song.and_then(|i| app.lib.album_key(i));
    let link = |words: String, to: Option<Page>| -> El<'a> {
        let c = clip(words, sub_ty).color(dim).width(Length::Shrink);
        match to {
            Some(page) => button(c)
                .padding(0)
                .style(styles::bare(dim))
                .on_press(Message::Go(page))
                .into(),
            None => c.into(),
        }
    };
    let artist = artist_link(app, artist_name, song, sub_ty, dim);
    let mut sub = row![artist].align_y(Alignment::Center);
    if let Some(album) = t.album.clone().filter(|a| !a.is_empty()) {
        sub = sub.push(label(" \u{2014} ", sub_ty, dim));
        sub = sub.push(link(album, album_page.map(Page::Album)));
    }
    if centered {
        return column![clip(title, title_ty).color(on).width(Length::Shrink), sub]
            .align_x(Alignment::Center)
            .into();
    }
    column![clip(title, title_ty).color(on), sub].into()
}

/// An artist line that opens the artist's page, or, for a song of several, asks which.
pub(super) fn artist_link<'a>(
    app: &App,
    words: String,
    song: Option<usize>,
    ty: Type,
    color: Color,
) -> El<'a> {
    let line = clip(words, ty).color(color).width(Length::Shrink);
    let artists = song.map(|i| app.lib.artists_of(i)).unwrap_or_default();
    let press = |line, m: Message| {
        button(line)
            .padding(0)
            .style(styles::bare(color))
            .on_press(m)
    };
    match (artists.as_slice(), song) {
        ([one], _) => press(line, Message::Go(Page::Artist(app.lib.artist_tag(*one)))).into(),
        ([_, ..], Some(song)) => anchor(press(line, Message::Nothing), move |r| {
            Message::Menu(MenuKind::Artists(song), r)
        })
        .into(),
        _ => line.into(),
    }
}

/// The least width of the transport and the seek line under it.
const CENTER_MIN: f32 = 240.0;

pub fn view<'a>(app: &'a App, f: &Frame) -> El<'a> {
    let p = app.look.p;
    if app.ps.track.is_none() {
        return empty(app, f);
    }
    let paints = app.paints();
    let ink = Ink::of(app, &paints);
    let picture = app.playing_thumb(BAR_COVER);
    let cover_button = button(cover(p, picture, BAR_COVER.0, app.look.r(BAR_COVER.1), 1.0))
        .padding(0)
        .style(styles::bare(p.on))
        .on_press(Message::BigPlayer(true));
    let cover_button = tip(cover_button, s::open_player(), p, tooltip::Position::Top);
    let queue_on = app.panel == Some(Panel::Queue);
    let lyrics_on = app.panel == Some(Panel::Lyrics);
    let queue_b = icon_button(
        Icon::QueueMusic,
        36.0,
        20.0,
        ink.on,
        queue_on.then_some(ink.on22),
        true,
        Some(Message::TogglePanel(Panel::Queue)),
        s::queue(),
        p,
    );
    if f.mode == Mode::Narrow {
        let left = row![
            cover_button,
            titles(app, BODY, SECONDARY, ink.on, ink.dim, false)
        ]
        .spacing(12)
        .align_y(Alignment::Center)
        .width(Length::Fill);
        let pp = icon_button(
            if app.ps.playing {
                Icon::Pause
            } else {
                Icon::PlayArrow
            },
            40.0,
            26.0,
            ink.on,
            None,
            true,
            Some(Message::Toggle),
            if app.ps.playing {
                s::pause()
            } else {
                s::play()
            },
            p,
        );
        let skip = |which: Icon, m: Message, words: &str| {
            icon_button(which, 40.0, 26.0, ink.on, None, true, Some(m), words, p)
        };
        let (first, last) = along_time(
            skip(Icon::SkipPrevious, Message::Previous, s::previous()),
            skip(Icon::SkipNext, Message::Next, s::next()),
        );
        let controls = row![first, pp, last, output_button(app, ink.on), queue_b,]
            .spacing(2)
            .align_y(Alignment::Center);
        let dur = app.duration_ms().max(1) as f32;
        let done = (app.ps.position_ms as f32 / dur).clamp(0.0, 1.0);
        let a = (done * 1000.0).round() as u16;
        let progress = moving(app, Kind::Narrow, ink, paints.fill, progress_of(a, ink));
        let body = container(row![left, controls].spacing(8).align_y(Alignment::Center))
            .padding(Padding {
                top: 0.0,
                right: 10.0,
                bottom: 0.0,
                left: 12.0,
            })
            .height(Length::Fill)
            .center_y(Length::Fill);
        return surface(
            app,
            column![progress, body].into(),
            f.bar,
            paints.fill,
            paints.border,
        );
    }
    let wide = f.mode == Mode::Wide;
    let inner = f.width - 28.0 - 32.0;
    // The heart, the output, the queue and ⋮, and the lyrics when there are some.
    let buttons = if app.lyrics_button() { 5.0 } else { 4.0 };
    let fixed = 32.0 + 6.0 + (36.0 + 2.0) * buttons;
    // The volume line gives way first, so the transport keeps its place and room.
    let volume_w = ((inner - CENTER_MIN) / 2.0 - fixed)
        .min(if wide { 84.0 } else { 64.0 })
        .max(32.0);
    let right_need = fixed + volume_w;
    let cap = if wide { 520.0 } else { 400.0 };
    let center_w = (inner - 2.0 * right_need).clamp(CENTER_MIN, cap);
    let side_w = ((inner - center_w) / 2.0).max(0.0);
    let left = row![
        cover_button,
        titles(app, BODY, SECONDARY, ink.on, ink.dim, false)
    ]
    .spacing(12)
    .align_y(Alignment::Center)
    .width(Length::Fixed(side_w));
    let center = column![
        transport(app, ink, 44.0, 6.0),
        time_row(app, ink, paints.fill)
    ]
    .spacing(2)
    .align_x(Alignment::Center)
    .width(Length::Fixed(center_w));
    let more = anchor(
        icon_button(
            Icon::MoreVert,
            36.0,
            20.0,
            ink.on,
            None,
            true,
            Some(Message::Nothing),
            s::more(),
            p,
        ),
        |r| Message::Menu(MenuKind::Player, r),
    );
    let mut right = row![Space::new().width(Length::Fill), volume(app, ink, volume_w),];
    if app.lyrics_button() {
        right = right.push(icon_button(
            Icon::Lyrics,
            36.0,
            20.0,
            ink.on,
            lyrics_on.then_some(ink.on22),
            true,
            Some(Message::TogglePanel(Panel::Lyrics)),
            s::lyrics(),
            p,
        ));
    }
    let right = right
        .push(app.heart(36.0, 20.0, ink.on))
        .push(output_button(app, ink.on))
        .push(queue_b)
        .push(more)
        .spacing(2)
        .align_y(Alignment::Center)
        .width(Length::Fixed(side_w));
    let body = container(
        row![left, center, right]
            .spacing(16)
            .align_y(Alignment::Center),
    )
    .padding(Padding {
        top: 0.0,
        right: 12.0,
        bottom: 0.0,
        left: 16.0,
    })
    .height(Length::Fill)
    .center_y(Length::Fill);
    surface(app, body.into(), f.bar, paints.fill, paints.border)
}

/// The narrow bar's thin progress line: `a` thousandths played.
pub(crate) fn progress_of<'a>(a: u16, ink: Ink) -> El<'a> {
    row![
        container(Space::new())
            .width(Length::FillPortion(a.max(1)))
            .height(3.0)
            .style(styles::line(ink.on)),
        container(Space::new())
            .width(Length::FillPortion((1000 - a).max(1)))
            .height(3.0)
            .style(styles::line(ink.on22)),
    ]
    .into()
}

fn surface<'a>(app: &'a App, content: El<'a>, height: f32, fill: Color, line: Color) -> El<'a> {
    let sized = container(content)
        .width(Length::Fill)
        .height(Length::Fixed(height - 1.0));
    // Under the window's drawing, the picture is seen through a hole in the bar's surface.
    let body: El<'a> = if app.picture_on() && app.patch.mode() == patch::Mode::Under {
        punched(app.patch.clone(), Some(fill), false, sized).into()
    } else {
        sized
            .style(move |_| container::Style {
                background: Some(Background::Color(fill)),
                ..Default::default()
            })
            .into()
    };
    column![
        container(Space::new())
            .width(Length::Fill)
            .height(1.0)
            .style(styles::line(line)),
        body,
    ]
    .into()
}

/// Nothing playing: a placeholder, the words, and the transport at 38 %.
fn empty<'a>(app: &'a App, f: &Frame) -> El<'a> {
    let p = app.look.p;
    let ink = Ink::off(app);
    let left = row![
        placeholder(p, 56.0, app.look.r(12.0)),
        label(s::nothing_playing(), BODY, p.dim)
    ]
    .spacing(12)
    .align_y(Alignment::Center)
    .width(Length::Fill);
    let live = Ink {
        on: p.on,
        dim: p.dim,
        on22: p.on22,
        play_bg: p.control,
        play_fg: p.on_control,
        off: false,
    };
    let body: El<'a> = if f.mode == Mode::Narrow {
        container(
            row![left, transport(app, ink, 40.0, 2.0)]
                .spacing(8)
                .align_y(Alignment::Center),
        )
        .padding(Padding {
            top: 0.0,
            right: 10.0,
            bottom: 0.0,
            left: 12.0,
        })
        .height(Length::Fill)
        .center_y(Length::Fill)
        .into()
    } else {
        container(
            row![
                left,
                transport(app, ink, 44.0, 6.0),
                row![
                    Space::new().width(Length::Fill),
                    volume(app, live, 84.0),
                    output_button(app, live.on)
                ]
                .spacing(2)
                .align_y(Alignment::Center)
                .width(Length::Fill),
            ]
            .spacing(16)
            .align_y(Alignment::Center),
        )
        .padding(Padding {
            top: 0.0,
            right: 12.0,
            bottom: 0.0,
            left: 16.0,
        })
        .height(Length::Fill)
        .center_y(Length::Fill)
        .into()
    };
    surface(app, body, f.bar, p.cont, p.line)
}

/// The picture of the seek line against the window's own drawing of it.
#[cfg(test)]
#[path = "bar_check.rs"]
mod check;
