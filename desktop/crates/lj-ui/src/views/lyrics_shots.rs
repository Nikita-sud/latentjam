// Copyright (c) 2026 LatentJam Project
// SPDX-License-Identifier: Apache-2.0

//! The lyrics panel of the phone's lyrics sheet (NowPlayingScreen.kt's `SyncedLyricsBody`), laid
//! out in the real window at the pinned clock: the lines being sung are kept 35 % down the list,
//! a hand on the list holds that, a click on a timed line plays from its time. No sound device
//! is opened.

use std::sync::Arc;

use iced::advanced::layout::{Layout, Limits};
use iced::advanced::widget::operation::{black_box, Outcome, Scrollable};
use iced::advanced::widget::{Id, Operation, Tree};
use iced::advanced::{clipboard, Shell};
use iced::{mouse, Point, Rectangle, Size, Vector};
use lj_player::TrackDescriptor;
use lj_tags::{LyricLine, Lyrics};

use super::sound_shots::{click, deps, renderer, scratch, texts, tracks};
use crate::app::library::Lib;
use crate::app::lyrics::{self, ACTIVE_LINE_FRACTION, LYRICS_NOW};
use crate::app::{App, Message, Panel, LYRICS_LIST};

/// 40 lines two seconds apart from 10 s, every fifth with an unstamped translation under it.
fn song_words() -> Lyrics {
    let mut lines = Vec::new();
    for i in 0..40i64 {
        lines.push(LyricLine {
            time_ms: Some(10_000 + i * 2_000),
            text: format!("Line {i}"),
        });
        if i % 5 == 0 {
            lines.push(LyricLine {
                time_ms: None,
                text: format!("Translation {i}"),
            });
        }
    }
    Lyrics { lines }
}

/// The lyrics list's place and the followed line's, as laid out with the scroll it has now.
#[derive(Default)]
struct Seen {
    inside: bool,
    list: Option<(Rectangle, Rectangle, Vector)>,
    now: Option<Rectangle>,
}

impl Operation for Seen {
    fn traverse(&mut self, operate: &mut dyn FnMut(&mut dyn Operation)) {
        operate(self);
    }

    fn scrollable(
        &mut self,
        id: Option<&Id>,
        bounds: Rectangle,
        content: Rectangle,
        translation: Vector,
        _state: &mut dyn Scrollable,
    ) {
        self.inside = id == Some(&Id::new(LYRICS_LIST));
        if self.inside {
            self.list = Some((bounds, content, translation));
        }
    }

    fn container(&mut self, id: Option<&Id>, bounds: Rectangle) {
        if self.inside && id == Some(&Id::new(LYRICS_NOW)) {
            self.now = Some(bounds);
        }
    }
}

/// Runs the window's follow operation on the laid out view, as the runtime would, and answers
/// what it found.
fn aim(r: &iced::Renderer, app: &App) -> lyrics::Aimed {
    let mut root = app.view();
    let mut tree = Tree::new(&root);
    let node = root
        .as_widget_mut()
        .layout(&mut tree, r, &Limits::new(Size::ZERO, app.size));
    let mut op = lyrics::follow_line(LYRICS_LIST.into(), LYRICS_NOW.into(), ACTIVE_LINE_FRACTION);
    root.as_widget_mut().operate(
        &mut tree,
        Layout::new(&node),
        r,
        &mut black_box::<lyrics::Aimed, ()>(&mut op),
    );
    let Outcome::Some(aimed) = op.finish() else {
        panic!(
            "the follow found no line to aim at: at {} ms",
            app.ps.position_ms
        );
    };
    aimed
}

/// Runs the window's follow operation on the laid out view and puts the list where it aims, as
/// the travel's last frame does, and answers where the followed line then sits in the list, as a
/// share of the list's height.
fn follow_and_place(r: &iced::Renderer, app: &App) -> f32 {
    let mut root = app.view();
    let mut tree = Tree::new(&root);
    let node = root
        .as_widget_mut()
        .layout(&mut tree, r, &Limits::new(Size::ZERO, app.size));
    let mut op = lyrics::follow_line(LYRICS_LIST.into(), LYRICS_NOW.into(), ACTIVE_LINE_FRACTION);
    root.as_widget_mut().operate(
        &mut tree,
        Layout::new(&node),
        r,
        &mut black_box::<lyrics::Aimed, ()>(&mut op),
    );
    let Outcome::Some(aimed) = op.finish() else {
        let mut seen = Seen::default();
        root.as_widget_mut()
            .operate(&mut tree, Layout::new(&node), r, &mut seen);
        panic!(
            "the follow found no line to aim at: at {} ms, list {:?}, line {:?}",
            app.ps.position_ms, seen.list, seen.now
        );
    };
    let mut next = iced::advanced::widget::operation::scrollable::scroll_to::<()>(
        LYRICS_LIST.into(),
        iced::advanced::widget::operation::scrollable::AbsoluteOffset {
            x: None,
            y: Some(aimed.to),
        },
    );
    root.as_widget_mut()
        .operate(&mut tree, Layout::new(&node), r, &mut next);
    let mut seen = Seen::default();
    root.as_widget_mut()
        .operate(&mut tree, Layout::new(&node), r, &mut seen);
    let (list, _, scroll) = seen.list.expect("the lyrics list");
    let now = seen.now.expect("the followed line");
    (now.y - scroll.y - list.y) / list.height
}

/// The messages a wheel step over `at` gives.
fn wheel(r: &iced::Renderer, app: &App, at: Point) -> Vec<Message> {
    let mut root = app.view();
    let mut tree = Tree::new(&root);
    let node = root
        .as_widget_mut()
        .layout(&mut tree, r, &Limits::new(Size::ZERO, app.size));
    let mut messages = Vec::new();
    let mut shell = Shell::new(&mut messages);
    root.as_widget_mut().update(
        &mut tree,
        &iced::Event::Mouse(mouse::Event::WheelScrolled {
            delta: mouse::ScrollDelta::Lines { x: 0.0, y: -1.0 },
        }),
        Layout::new(&node),
        mouse::Cursor::Available(at),
        r,
        &mut clipboard::Null,
        &mut shell,
        &Rectangle::with_size(app.size),
    );
    messages
}

#[test]
fn the_lyrics_panel_keeps_the_sung_line_a_third_down_and_a_click_plays_from_a_line() {
    let root = scratch("lyrics");
    let r = renderer();
    let (mut a, _) = App::boot(deps(&root));
    a.set_clock(super::smart_shots::stand_clock());
    let songs = tracks();
    let lib = Lib::build(Arc::from(songs.clone()));
    let _ = a.update(Message::LibraryReady(a.scan_generation, Arc::new(lib)));
    a.size = Size::new(1280.0, 800.0);
    let playing = TrackDescriptor::from(&songs[0]);
    let id = playing.id.0.clone();
    a.ps.track = Some(playing);
    a.ps.position_ms = 0;
    let _ = a.update(Message::TogglePanel(Panel::Lyrics));
    let _ = a.update(Message::Lyrics(id, Some(song_words())));

    // Before the first line: nothing lit, the list at its top.
    let shown = texts(&r, &a);
    let first = shown
        .iter()
        .find(|(t, _)| t == "Line 0")
        .map(|(_, b)| *b)
        .expect("the first line on screen");
    assert_eq!(
        lyrics::followed(a.lyrics.as_ref().unwrap().1.as_ref().unwrap(), 0),
        None
    );

    // A click on a timed line plays from its time; the translation under it has none.
    let clicked = click(&r, &a, Point::new(first.x + 4.0, first.center_y()));
    assert!(
        clicked
            .iter()
            .any(|m| matches!(m, Message::LyricsSeek(10_000))),
        "{clicked:?}"
    );
    let translation = shown
        .iter()
        .find(|(t, _)| t == "Translation 0")
        .map(|(_, b)| *b)
        .expect("the translation on screen");
    let clicked = click(
        &r,
        &a,
        Point::new(translation.x + 4.0, translation.center_y()),
    );
    assert!(!clicked.iter().any(|m| matches!(m, Message::LyricsSeek(_))));

    // Line 20 (and no translation) at 50 s less the lead: followed, 35 % down the list.
    // As the player reports it (the window catches up with the newest report it has).
    a.ps.position_ms = 50_000 - lyrics::LEAD_MS;
    a.patch.note_position(a.ps.position_ms);
    let _ = a.update(Message::Nothing);
    let at = follow_and_place(&r, &a);
    assert!((at - ACTIVE_LINE_FRACTION).abs() < 0.01, "{at}");

    // A wheel step over the list: the next lines are not followed for four seconds.
    let list = texts(&r, &a)
        .iter()
        .find(|(t, _)| t.starts_with("Line "))
        .map(|(_, b)| *b)
        .expect("a line");
    let hands = wheel(&r, &a, Point::new(list.x + 4.0, list.center_y()));
    assert!(
        matches!(hands.as_slice(), [Message::LyricsHand(false)]),
        "{hands:?}"
    );
    for m in hands {
        let _ = a.update(m);
    }
    let now = a.clock.now_ms();
    assert!(a.lyrics_follow.held(now));
    assert!(a.lyrics_follow.held(now + lyrics::HOLD_MS - 1));
    assert!(!a.lyrics_follow.held(now + lyrics::HOLD_MS));
    drop(a);
    let _ = std::fs::remove_dir_all(&root);
}

/// Long lyrics are built in stretches: the lines stand as in one list, every one a click away, and
/// the sung one is followed wherever a stretch begins or ends.
#[test]
fn long_lyrics_are_one_list_and_are_followed_all_through() {
    let root = scratch("lyrics-long");
    let r = renderer();
    let mut a = super::library_shots::window(&root, tracks());
    a.size = Size::new(1280.0, 800.0);
    let playing = TrackDescriptor::from(&tracks()[0]);
    let id = playing.id.0.clone();
    a.ps.track = Some(playing);
    a.ps.position_ms = 0;
    let words = |i: i64| LyricLine {
        time_ms: Some(10_000 + i * 2_000),
        text: format!("Line {i}"),
    };
    let _ = a.update(Message::TogglePanel(Panel::Lyrics));
    let long = Lyrics {
        lines: (0..230).map(words).collect(),
    };
    let _ = a.update(Message::Lyrics(id, Some(long)));
    let shown = texts(&r, &a);
    let lines: Vec<Rectangle> = (shown.iter())
        .filter(|(t, _)| t.starts_with("Line "))
        .map(|(_, b)| *b)
        .collect();
    assert_eq!(lines.len(), 230);
    let step = lines[1].y - lines[0].y;
    for (i, pair) in lines.windows(2).enumerate() {
        let gap = pair[1].y - pair[0].y;
        assert!(
            (gap - step).abs() < 0.1,
            "after line {i}: {gap}, not {step}"
        );
    }
    for i in [49, 50, 51, 149, 150, 180] {
        a.ps.position_ms = 10_000 + i * 2_000;
        a.patch.note_position(a.ps.position_ms);
        let _ = a.update(Message::Nothing);
        let at = follow_and_place(&r, &a);
        assert!((at - ACTIVE_LINE_FRACTION).abs() < 0.01, "line {i}: {at}");
    }
    drop(a);
    let _ = std::fs::remove_dir_all(&root);
}

/// How many subscriptions the window holds now.
fn subscriptions(app: &App) -> usize {
    iced::advanced::subscription::into_recipes(app.subscription()).len()
}

/// A new line sets the list travelling, and the window asks for frames only while it travels:
/// once the line is in its place, and once a hand stops the travel, it holds no subscription to
/// frames; an aim measured before the hand, or for a panel since closed, starts nothing. The
/// window's clock is pinned and moved by hand: no real time passes between frames.
#[test]
fn the_lyrics_list_travels_to_each_line_and_wants_no_frames_once_there() {
    use crate::app::clock::Clock;
    let root = scratch("lyrics-glide");
    let r = renderer();
    let (mut a, _) = App::boot(deps(&root));
    a.set_clock(super::smart_shots::stand_clock());
    let songs = tracks();
    let lib = Lib::build(Arc::from(songs.clone()));
    let _ = a.update(Message::LibraryReady(a.scan_generation, Arc::new(lib)));
    a.size = Size::new(1280.0, 800.0);
    let playing = TrackDescriptor::from(&songs[0]);
    let id = playing.id.0.clone();
    a.ps.track = Some(playing);
    a.ps.position_ms = 0;
    let _ = a.update(Message::TogglePanel(Panel::Lyrics));
    let _ = a.update(Message::Lyrics(id, Some(song_words())));
    // The accent at rest, whatever the machine's speed: only the list can want frames here.
    let settled = a
        .fade
        .at(std::time::Instant::now() + std::time::Duration::from_secs(1));
    a.fade.snap(settled);
    let rest = subscriptions(&a);
    assert!(!a.ticking());

    // Line 5 is sung: the list sets off from where it is.
    a.ps.position_ms = 20_000 - lyrics::LEAD_MS;
    a.patch.note_position(a.ps.position_ms);
    let _ = a.update(Message::Nothing);
    let aimed = aim(&r, &a);
    assert!(aimed.to > aimed.shown, "{aimed:?}");
    let start = a.clock.now_ms();
    let zone = a.clock.zone();
    let _ = a.update(Message::LyricsAimed(aimed));
    assert!(a.lyrics_glide.running());
    assert!(a.ticking());
    assert_eq!(subscriptions(&a), rest + 1);
    // Halfway: still travelling. At its end: in place, and no frames are wanted any more.
    a.set_clock(Clock::pinned(start + lyrics::GLIDE_MS / 2, zone.clone()));
    let _ = a.update(Message::Frame);
    assert!(a.lyrics_glide.running());
    a.set_clock(Clock::pinned(start + lyrics::GLIDE_MS, zone.clone()));
    let _ = a.update(Message::Frame);
    assert!(!a.lyrics_glide.running());
    assert!(!a.ticking());
    assert_eq!(subscriptions(&a), rest);
    // More frames already on their way do nothing.
    let _ = a.update(Message::Frame);
    assert!(!a.ticking());

    // A hand on the list stops a travel at once, and an aim measured before it starts none.
    let again = lyrics::Aimed {
        shown: aimed.to,
        to: aimed.to + 120.0,
        view: aimed.view,
    };
    let _ = a.update(Message::LyricsAimed(again));
    assert!(a.lyrics_glide.running());
    let _ = a.update(Message::LyricsHand(false));
    assert!(!a.lyrics_glide.running());
    assert_eq!(subscriptions(&a), rest);
    let _ = a.update(Message::LyricsAimed(again));
    assert!(!a.lyrics_glide.running());

    // Past the hold, a travel under way stops with the panel closed.
    let after = start + lyrics::GLIDE_MS + lyrics::HOLD_MS + 1;
    a.set_clock(Clock::pinned(after, zone));
    let _ = a.update(Message::LyricsHoldOver);
    let _ = a.update(Message::LyricsAimed(again));
    assert!(a.lyrics_glide.running());
    let _ = a.update(Message::TogglePanel(Panel::Lyrics));
    assert!(!a.lyrics_glide.running());
    assert_eq!(subscriptions(&a), rest);
    let _ = a.update(Message::LyricsAimed(again));
    assert!(!a.lyrics_glide.running());
    drop(a);
    let _ = std::fs::remove_dir_all(&root);
}

/// The machine's date set back an hour while a hand holds the list, or while the list travels:
/// the hold still ends after its four seconds and the travel after its own time.
#[test]
fn a_date_set_back_holds_neither_the_lyrics_nor_their_travel() {
    use crate::app::clock::Clock;
    const HOUR: i64 = 3_600_000;
    let root = scratch("lyrics-date");
    let mut a = super::library_shots::window(&root, tracks());
    let playing = TrackDescriptor::from(&tracks()[0]);
    let id = playing.id.0.clone();
    a.ps.track = Some(playing);
    let _ = a.update(Message::TogglePanel(Panel::Lyrics));
    let _ = a.update(Message::Lyrics(id, Some(song_words())));
    let (start, zone) = (a.clock.now_ms(), a.clock.zone());
    let _ = a.update(Message::LyricsHand(false));
    let over = Clock::pinned(start + lyrics::HOLD_MS, zone.clone()).set_by(-HOUR);
    a.set_clock(over);
    let _ = a.update(Message::LyricsHoldOver);
    let aimed = lyrics::Aimed {
        shown: 0.0,
        to: 120.0,
        view: 600.0,
    };
    let _ = a.update(Message::LyricsAimed(aimed));
    assert!(a.lyrics_glide.running(), "the hold is over");
    let there = start + lyrics::HOLD_MS + lyrics::GLIDE_MS;
    a.set_clock(Clock::pinned(there, zone).set_by(-2 * HOUR));
    let _ = a.update(Message::Frame);
    assert!(!a.lyrics_glide.running(), "the list is there");
    let _ = std::fs::remove_dir_all(&root);
}

#[test]
fn the_lyrics_button_shows_only_for_a_song_with_lyrics_or_while_the_panel_is_open() {
    let root = scratch("lyrics-button");
    let (mut a, _) = App::boot(deps(&root));
    let songs = tracks();
    let first = TrackDescriptor::from(&songs[0]);
    let id = first.id.0.clone();
    a.ps.track = Some(first);
    // Not read yet, then read without lyrics: no button (NowPlayingScreen.kt:542-553).
    assert!(!a.lyrics_button());
    let _ = a.update(Message::Lyrics(id.clone(), None));
    assert!(!a.lyrics_button());
    let _ = a.update(Message::Lyrics(id, Some(song_words())));
    assert!(a.lyrics_button());
    // The lyrics read are another song's: none for this one yet.
    a.ps.track = Some(TrackDescriptor::from(&songs[1]));
    assert!(!a.lyrics_button());
    // The open panel keeps the button that closes it.
    a.panel = Some(Panel::Lyrics);
    assert!(a.lyrics_button());
    drop(a);
    let _ = std::fs::remove_dir_all(&root);
}

/// A narrow big player has no card for the words: the button there opens them in the window under
/// it, also when they were open beside a wide one made narrow since.
#[test]
fn the_lyrics_and_the_queue_open_from_a_narrow_big_player() {
    let root = scratch("lyrics-narrow");
    let r = renderer();
    let (mut a, _) = App::boot(deps(&root));
    let first = TrackDescriptor::from(&tracks()[0]);
    let id = first.id.0.clone();
    a.ps.track = Some(first);
    let _ = a.update(Message::Lyrics(id, Some(song_words())));
    let words_shown = |a: &App| {
        let mut root = a.view();
        let mut tree = Tree::new(&root);
        let node = root
            .as_widget_mut()
            .layout(&mut tree, &r, &Limits::new(Size::ZERO, a.size));
        let mut seen = Seen::default();
        root.as_widget_mut()
            .operate(&mut tree, Layout::new(&node), &r, &mut seen);
        seen.list.is_some()
    };
    let (narrow, wide) = (Size::new(700.0, 600.0), Size::new(1280.0, 800.0));
    let lyrics = || Message::TogglePanel(Panel::Lyrics);

    a.size = narrow;
    let _ = a.update(Message::BigPlayer(true));
    let _ = a.update(lyrics());
    assert_eq!((a.big, a.panel), (false, Some(Panel::Lyrics)));
    assert!(words_shown(&a));
    let _ = a.update(lyrics());
    assert_eq!((a.big, a.panel), (false, None));

    a.size = wide;
    let _ = a.update(Message::BigPlayer(true));
    let _ = a.update(lyrics());
    assert_eq!((a.big, a.panel), (true, Some(Panel::Lyrics)));
    assert!(words_shown(&a));
    a.size = narrow;
    assert!(!words_shown(&a));
    let _ = a.update(lyrics());
    assert_eq!((a.big, a.panel), (false, Some(Panel::Lyrics)));
    assert!(words_shown(&a));

    let _ = a.update(Message::BigPlayer(true));
    let _ = a.update(Message::TogglePanel(Panel::Queue));
    assert_eq!((a.big, a.panel), (false, Some(Panel::Queue)));
    drop(a);
    let _ = std::fs::remove_dir_all(&root);
}

/// The texts of the window's overlays (the scrub bubble, an open tooltip) as laid out now.
fn floating(r: &iced::Renderer, app: &App) -> Vec<(String, Rectangle)> {
    struct Texts(Vec<(String, Rectangle)>);
    impl Operation for Texts {
        fn traverse(&mut self, operate: &mut dyn FnMut(&mut dyn Operation)) {
            operate(self);
        }
        fn text(&mut self, _id: Option<&Id>, bounds: Rectangle, text: &str) {
            self.0.push((text.to_string(), bounds));
        }
    }
    let mut root = app.view();
    let mut tree = Tree::new(&root);
    let node = root
        .as_widget_mut()
        .layout(&mut tree, r, &Limits::new(Size::ZERO, app.size));
    let viewport = Rectangle::with_size(app.size);
    let mut found = Texts(Vec::new());
    if let Some(mut overlay) =
        root.as_widget_mut()
            .overlay(&mut tree, Layout::new(&node), r, &viewport, Vector::ZERO)
    {
        let node = overlay.as_overlay_mut().layout(r, app.size);
        overlay
            .as_overlay_mut()
            .operate(Layout::new(&node), r, &mut found);
    }
    found.0
}

/// While the seek line is held, a bubble over its handle shows the time there and the lyric line
/// sung there, in the bar and in the big player (PlayerSeekBar.kt:126-133, 273-286); with lyrics
/// that do not know their times, the time alone; at rest and once let go, nothing.
#[test]
fn a_held_seek_line_shows_the_time_and_the_lyric_line_over_its_handle() {
    let root = scratch("scrub-bubble");
    let r = renderer();
    let (mut a, _) = App::boot(deps(&root));
    a.set_clock(super::smart_shots::stand_clock());
    let songs = tracks();
    let lib = Lib::build(Arc::from(songs.clone()));
    let _ = a.update(Message::LibraryReady(a.scan_generation, Arc::new(lib)));
    a.size = Size::new(1280.0, 800.0);
    let playing = TrackDescriptor::from(&songs[0]);
    let id = playing.id.0.clone();
    a.ps.track = Some(playing);
    a.ps.duration_ms = 200_000;
    a.ps.position_ms = 0;
    let _ = a.update(Message::Lyrics(id.clone(), Some(song_words())));
    assert!(floating(&r, &a).is_empty(), "nothing floats at rest");

    // Held at 0:31: line 10 is sung from 0:30.
    let time = crate::strings::time(31_000);
    for big in [false, true] {
        let _ = a.update(Message::BigPlayer(big));
        let _ = a.update(Message::SeekPreview(31_000.0));
        let shown = floating(&r, &a);
        let words: Vec<&str> = shown.iter().map(|(t, _)| t.as_str()).collect();
        assert_eq!(words, [time.as_str(), "Line 10"], "big: {big}");
        // Above the row: the row's own position label (the held time) is under the bubble.
        let label = texts(&r, &a)
            .into_iter()
            .filter(|(t, _)| *t == time)
            .map(|(_, b)| b)
            .max_by(|x, y| x.y.total_cmp(&y.y))
            .expect("the position under the line");
        let bubble = shown[1].1;
        assert!(
            bubble.y + bubble.height < label.y,
            "{bubble:?} over {label:?}"
        );
    }

    // Lyrics without times: the time alone.
    let plain = Lyrics {
        lines: vec![LyricLine {
            time_ms: None,
            text: "Words".into(),
        }],
    };
    let _ = a.update(Message::Lyrics(id, Some(plain)));
    let shown = floating(&r, &a);
    assert_eq!(
        shown.iter().map(|(t, _)| t.as_str()).collect::<Vec<_>>(),
        [time.as_str()]
    );
    // Let go: gone.
    let _ = a.update(Message::SeekCommit);
    assert!(floating(&r, &a).is_empty());
    let _ = std::fs::remove_dir_all(&root);
}
