// Copyright (c) 2026 LatentJam Project
// SPDX-License-Identifier: Apache-2.0

//! The window read right to left: every screen laid out both ways and compared box by box,
//! clicks and drags on what is drawn, and pictures in Arabic and Hebrew. With
//! `LATENTJAM_LANG_SHOTS=<folder>` the pictures are written there as PNGs.

use std::sync::Arc;

use iced::advanced::layout::{Layout, Limits, Node};
use iced::advanced::widget::operation::scrollable::{scroll_by, AbsoluteOffset};
use iced::advanced::widget::operation::{Focusable, Outcome, Scrollable};
use iced::advanced::widget::{Id, Operation, Tree};
use iced::advanced::{clipboard, Shell};
use iced::{mouse, Event, Point, Rectangle, Size, Vector};

use super::lang_shots::{app, deps, render, renderer, scratch, tracks};
use crate::app::extra::{Dialog, Section, X};
use crate::app::{App, Message, Page, Panel, QueueEvent, RowEvent};
use crate::i18n::{self, Lang};

/// The window with a song playing a third of the way in, its queue, and its volume at 0.8.
fn playing(root: &std::path::Path, dark: bool, width: f32, height: f32) -> App {
    let mut a = app(root, dark, width, height);
    let queue: Vec<lj_player::TrackDescriptor> = tracks()[..8]
        .iter()
        .map(lj_player::TrackDescriptor::from)
        .collect();
    a.ps.track = Some(queue[0].clone());
    a.ps.queue = Arc::from(queue);
    a.ps.queue_index = 0;
    a.ps.duration_ms = 180_000;
    a.ps.position_ms = 60_000;
    a.ps.volume = 0.8;
    a
}

/// The player's state as [`playing`] sets it: some updates ask the real player, which is silent.
fn at_a_third(a: &mut App) {
    a.ps.duration_ms = 180_000;
    a.ps.position_ms = 60_000;
    a.ps.volume = 0.8;
}

/// Timed lines in several scripts, one of them too long for its room.
fn song_words() -> lj_tags::Lyrics {
    let long = "A line that is sung for so long that it takes a second row in the panel";
    let lines = ["بنت الشلبية عيونها لوزية", long, "שיר של בוקר", "Кукушка"];
    let lines = (lines.into_iter().zip(1i64..))
        .map(|(text, n)| lj_tags::LyricLine {
            time_ms: Some(n * 20_000),
            text: text.to_string(),
        })
        .collect();
    lj_tags::Lyrics { lines }
}

/// Opens each screen in turn and hands it to `each` with its name.
fn every_screen(a: &mut App, each: &mut dyn FnMut(&mut App, &str)) {
    for (page, name) in [
        (Page::Tracks, "tracks"),
        (Page::Albums, "albums"),
        (Page::Artists, "artists"),
        (Page::Genres, "genres"),
        (Page::Folders, "folders"),
        (Page::Playlists, "playlists"),
    ] {
        let _ = a.update(Message::Go(page));
        each(a, name);
    }
    let album = a.lib.album_key(0).expect("an album");
    let _ = a.update(Message::Go(Page::Album(album)));
    each(a, "album");
    let _ = a.update(Message::Go(Page::Tracks));
    let _ = a.update(Message::TogglePanel(Panel::Queue));
    each(a, "queue");
    let menu = QueueEvent::Context(2, Point::new(200.0, 300.0));
    let _ = a.update(Message::Queue(menu));
    each(a, "queue-menu");
    a.menu = None;
    let _ = a.update(Message::TogglePanel(Panel::Lyrics));
    let id = a.ps.track.as_ref().map(|t| t.id.0.clone());
    let _ = a.update(Message::Lyrics(id.unwrap_or_default(), Some(song_words())));
    a.seeking = Some(66_000.0);
    each(a, "lyrics");
    a.seeking = None;
    let _ = a.update(Message::ClosePanel);
    let _ = a.update(Message::BigPlayer(true));
    each(a, "big");
    let _ = a.update(Message::BigPlayer(false));
    let menu = RowEvent::Context(1, Point::new(500.0, 200.0));
    let _ = a.update(Message::Row(menu));
    let sub = a.menu.as_ref().and_then(|m| {
        m.entries.iter().position(
            |e| matches!(e, crate::ui::menu::Entry::Item(i) if i.submenu.is_some() && i.enabled()),
        )
    });
    let _ = a.update(Message::Submenu(sub.expect("a submenu")));
    each(a, "submenu");
    a.menu = None;
    let _ = a.update(Message::X(X::HowSmart));
    each(a, "dialog");
    a.x.dialog = Some(Dialog::Name {
        rename: None,
        songs: Vec::new(),
        value: "Mix".into(),
        failed: false,
    });
    each(a, "dialog-name");
    a.x.dialog = Some(Dialog::Output);
    each(a, "dialog-output");
    a.x.dialog = None;
    let _ = a.update(Message::SearchInput("light".into()));
    a.search_run_all();
    each(a, "search");
    let _ = a.update(Message::SearchInput("بنت الش".into()));
    a.search_run_all();
    each(a, "search-arabic");
    let _ = a.update(Message::SearchInput(String::new()));
    let _ = a.update(Message::Go(Page::Settings));
    for section in Section::ALL {
        let _ = a.update(Message::X(X::Section(section)));
        each(a, &format!("settings-{section:?}").to_lowercase());
    }
}

#[test]
fn the_pictures_of_a_window_read_right_to_left() {
    let root = scratch("rtl-shots");
    let mut r = renderer("tiny-skia").expect("the software renderer");
    for (l, dark, w, h) in [
        (Lang::Ar, true, 1280.0, 800.0),
        (Lang::He, false, 1280.0, 800.0),
        (Lang::He, true, 760.0, 640.0),
        (Lang::Ar, false, 760.0, 640.0),
    ] {
        i18n::set(Lang::En);
        let mut a = playing(&root, dark, w, h);
        let _ = a.update(Message::SetLanguage(Some(l)));
        crate::fonts::install(l, &[]);
        every_screen(&mut a, &mut |a, name| {
            at_a_third(a);
            let name = format!("rtl-{}-{w}-{name}", l.code());
            let (_, px) = render(&mut r, a, &name, None);
            assert!(px.iter().any(|&b| b != 0), "{name}");
        });
    }
    let _ = std::fs::remove_dir_all(&root);
}

const WIDE: Size = Size::new(1280.0, 800.0);

/// The window with its widgets' state kept from one view to the next, as the running one is.
struct Stage {
    a: App,
    r: iced::Renderer,
    tree: Tree,
    root: std::path::PathBuf,
    /// A widget kept the last event for itself: the window's own keys do not hear it.
    kept: bool,
}

impl Stage {
    fn new(name: &str, size: Size) -> Self {
        let root = scratch(name);
        let a = playing(&root, true, size.width, size.height);
        let tree = Tree::new(a.view());
        let r = renderer("tiny-skia").expect("the software renderer");
        Stage {
            a,
            r,
            tree,
            root,
            kept: false,
        }
    }

    /// What the window says to these events, the pointer at the place given with each.
    fn hear(&mut self, events: &[(Event, Point)]) -> Vec<Message> {
        let mut view = self.a.view();
        self.tree.diff(&view);
        let limits = Limits::new(Size::ZERO, self.a.size);
        let node = (view.as_widget_mut()).layout(&mut self.tree, &self.r, &limits);
        let mut messages = Vec::new();
        for (event, at) in events {
            let mut shell = Shell::new(&mut messages);
            view.as_widget_mut().update(
                &mut self.tree,
                event,
                Layout::new(&node),
                mouse::Cursor::Available(*at),
                &self.r,
                &mut clipboard::Null,
                &mut shell,
                &Rectangle::with_size(self.a.size),
            );
            self.kept = shell.is_event_captured();
        }
        messages
    }

    fn operate(&mut self, operation: &mut dyn Operation) {
        let mut view = self.a.view();
        self.tree.diff(&view);
        let limits = Limits::new(Size::ZERO, self.a.size);
        let node = (view.as_widget_mut()).layout(&mut self.tree, &self.r, &limits);
        view.as_widget_mut()
            .operate(&mut self.tree, Layout::new(&node), &self.r, operation);
    }

    /// Hears `message`, and does to the widgets what its answer says at once.
    fn tell(&mut self, message: Message) {
        use iced::futures::{FutureExt as _, StreamExt as _};
        let task = self.a.update(message);
        let Some(mut stream) = iced_runtime::task::into_stream(task) else {
            return;
        };
        while let Some(Some(action)) = stream.next().now_or_never() {
            let iced_runtime::Action::Widget(operation) = action else {
                continue;
            };
            let mut next = Some(operation);
            while let Some(mut operation) = next.take() {
                self.operate(operation.as_mut());
                if let Outcome::Chain(then) = operation.finish() {
                    next = Some(then);
                }
            }
        }
    }

    /// The names of the fields with the keyboard, and whether any field has it.
    fn keyboard(&mut self) -> (Vec<Id>, bool) {
        let mut seen = Seen::default();
        self.operate(&mut seen);
        (seen.focused, seen.holds.is_some())
    }

    /// Gives the keyboard to the field `id`.
    fn focus(&mut self, id: &'static str) {
        use iced::advanced::widget::operation::{black_box, focusable};
        let mut focus = focusable::focus::<()>(Id::new(id));
        self.operate(&mut black_box(&mut focus));
        assert_eq!(self.keyboard().0, [Id::new(id)]);
    }

    /// Turns the wheel down over `at`; the window hears what the list says of it.
    fn wheel(&mut self, at: Point, by: f32) {
        let delta = mouse::ScrollDelta::Pixels { x: 0.0, y: -by };
        let wheel = Event::Mouse(mouse::Event::WheelScrolled { delta });
        for m in self.hear(&[(moved(at), at), (wheel, at)]) {
            let _ = self.a.update(m);
        }
    }

    /// How far down the list `id` is.
    fn down(&mut self, id: &'static str) -> f32 {
        let mut seen = Seen::default();
        self.operate(&mut seen);
        let id = Some(Id::from(id));
        let list = seen.scrolled.iter().find(|(i, _)| *i == id);
        list.expect("the list is shown").1.y
    }

    /// Draws the window as it is, into a picture when asked.
    fn draw(&mut self, name: &str) {
        let mut view = self.a.view();
        self.tree.diff(&view);
        let limits = Limits::new(Size::ZERO, self.a.size);
        let node = (view.as_widget_mut()).layout(&mut self.tree, &self.r, &limits);
        let all = Rectangle::with_size(self.a.size);
        iced::advanced::Renderer::reset(&mut self.r, all);
        view.as_widget().draw(
            &self.tree,
            &mut self.r,
            &iced::Theme::Dark,
            &iced::advanced::renderer::Style {
                text_color: iced::Color::WHITE,
            },
            Layout::new(&node),
            mouse::Cursor::Unavailable,
            &all,
        );
        let size = Size::new(self.a.size.width as u32, self.a.size.height as u32);
        let px = iced::advanced::renderer::Headless::screenshot(
            &mut self.r,
            size,
            1.0,
            iced::Color::BLACK,
        );
        if let Some(dir) = std::env::var_os("LATENTJAM_LANG_SHOTS") {
            image::RgbaImage::from_raw(size.width, size.height, px)
                .expect("a whole picture")
                .save(std::path::Path::new(&dir).join(format!("{name}.png")))
                .expect("picture written");
        }
    }

    fn press(&mut self, button: mouse::Button, at: Point) -> Vec<Message> {
        self.hear(&[
            (moved(at), at),
            (Event::Mouse(mouse::Event::ButtonPressed(button)), at),
            (Event::Mouse(mouse::Event::ButtonReleased(button)), at),
        ])
    }

    fn click(&mut self, at: Point) -> Vec<Message> {
        self.press(mouse::Button::Left, at)
    }

    /// Where the window shows `words`.
    fn find(&mut self, words: &str) -> Rectangle {
        let mut seen = Seen::default();
        self.operate(&mut seen);
        (seen.texts.iter())
            .find(|(t, _)| t == words)
            .unwrap_or_else(|| panic!("{words:?} is not shown"))
            .1
    }

    /// The presses a line across the window at `y` answers to, from the left.
    fn across(&mut self, y: f32) -> Vec<(f32, Message)> {
        let mut found = Vec::new();
        let mut x = 2.0;
        while x < self.a.size.width {
            for m in self.click(Point::new(x, y)) {
                found.push((x, m));
            }
            x += 4.0;
        }
        found
    }
}

impl Drop for Stage {
    fn drop(&mut self) {
        i18n::set_rtl(None);
        i18n::set(Lang::En);
        let _ = std::fs::remove_dir_all(&self.root);
    }
}

fn moved(position: Point) -> Event {
    Event::Mouse(mouse::Event::CursorMoved { position })
}

/// The window's texts, its scrolled lists and the field with the keyboard.
#[derive(Default)]
struct Seen {
    texts: Vec<(String, Rectangle)>,
    scrolled: Vec<(Option<Id>, Vector)>,
    /// Where the lists with a name are, and how far down.
    lists: std::collections::HashMap<Id, (Rectangle, Vector)>,
    focused: Vec<Id>,
    /// What has the keyboard, where its list has it.
    holds: Option<Rectangle>,
}

impl Operation for Seen {
    fn traverse(&mut self, operate: &mut dyn FnMut(&mut dyn Operation)) {
        operate(self);
    }

    fn text(&mut self, _id: Option<&Id>, bounds: Rectangle, text: &str) {
        self.texts.push((text.to_string(), bounds));
    }

    fn scrollable(
        &mut self,
        id: Option<&Id>,
        bounds: Rectangle,
        _content: Rectangle,
        by: Vector,
        _state: &mut dyn Scrollable,
    ) {
        if let Some(id) = id {
            self.lists.insert(id.clone(), (bounds, by));
        }
        self.scrolled.push((id.cloned(), by));
    }

    fn focusable(&mut self, id: Option<&Id>, bounds: Rectangle, state: &mut dyn Focusable) {
        if state.is_focused() {
            self.holds = Some(bounds);
            self.focused.extend(id.cloned());
        }
    }
}

/// The boxes with nothing in them, where the window has them.
fn leaves(node: &Node, at: Point, out: &mut Vec<Rectangle>) {
    let b = node.bounds() + Vector::new(at.x, at.y);
    if node.children().is_empty() && b.width > 0.0 && b.height > 0.0 {
        out.push(b);
    }
    for child in node.children() {
        leaves(child, b.position(), out);
    }
}

/// Same words, both ways: every box is where the other window has it, on the other side. What
/// runs along time or frequency is not, and is all that is not.
#[test]
fn every_box_is_on_the_other_side_but_time_and_the_equalizer() {
    for size in [WIDE, Size::new(760.0, 640.0)] {
        let root = scratch(&format!("rtl-boxes-{}", size.width));
        let r = renderer("tiny-skia").expect("the software renderer");
        let mut a = playing(&root, true, size.width, size.height);
        every_screen(&mut a, &mut |a, name| {
            at_a_third(a);
            let boxes = |turned: bool| {
                i18n::set_rtl(Some(turned));
                let mut view = a.view();
                let mut tree = Tree::new(&view);
                let limits = Limits::new(Size::ZERO, a.size);
                let node = view.as_widget_mut().layout(&mut tree, &r, &limits);
                let mut out = Vec::new();
                leaves(&node, Point::ORIGIN, &mut out);
                i18n::set_rtl(None);
                out
            };
            // Another test that sets up the fonts of its language in between makes both worthless.
            let (mut rtl, ltr) = loop {
                let fonts = crate::ui::widgets::clip::font_version();
                let both = (boxes(true), boxes(false));
                if fonts == crate::ui::widgets::clip::font_version() {
                    break both;
                }
            };
            let mut stayed = Vec::new();
            for b in ltr {
                let x = a.size.width - b.x - b.width;
                // iced measures a centred line a hair wider than the same line on its own.
                // A result's marked words take the whole line there.
                let marked = name.starts_with("search");
                let there = rtl.iter().position(|c| {
                    if marked && c.y == b.y && c.x < x && (c.x + c.width - x - b.width).abs() < 1.0
                    {
                        return true;
                    }
                    (c.center_x() - x - b.width / 2.0).abs() < 1.0
                        && (c.y - b.y).abs() < 1.0
                        && (c.width - b.width).abs() < 2.0
                        && (c.height - b.height).abs() < 1.0
                });
                match there {
                    Some(i) => drop(rtl.swap_remove(i)),
                    None => stayed.push(b),
                }
            }
            if name == "settings-sound" {
                // The curve, its axes and the bands' values.
                assert!(stayed.len() > 10, "{stayed:?}");
                let (from, to) = (
                    stayed.iter().map(|b| b.x),
                    stayed.iter().map(|b| b.x + b.width),
                );
                let from = from.fold(f32::MAX, f32::min);
                assert!(to.fold(0.0, f32::max) - from < 660.0, "{stayed:?}");
            } else {
                assert!(
                    stayed.is_empty() && rtl.is_empty(),
                    "{name}: {stayed:?} {rtl:?}"
                );
            }
        });
        let _ = std::fs::remove_dir_all(&root);
    }
}

/// Left to right the helpers add no widget, change no box and keep the widget's own state.
#[test]
fn left_to_right_nothing_is_wrapped() {
    use crate::ui::widgets::mirror::{bar_at_end, mirror, upright};
    use iced::widget::{column, row, scrollable, text, text_input};
    type El<'a> = iced::Element<'a, Message>;
    let list = || -> El<'static> {
        scrollable(column![row![text("a"), text("bcd")], text_input("", "x")]).into()
    };
    let r = renderer("tiny-skia").expect("the software renderer");
    let lay = |mut e: El<'static>| {
        let mut tree = Tree::new(&e);
        let limits = Limits::new(Size::ZERO, Size::new(300.0, 20.0));
        let node = e.as_widget_mut().layout(&mut tree, &r, &limits);
        (format!("{node:?}"), format!("{tree:?}"))
    };
    let plain = lay(list());
    i18n::set_rtl(Some(false));
    let wrapped = lay(upright(mirror(bar_at_end(list()))));
    assert_eq!(wrapped, plain);
    i18n::set_rtl(Some(true));
    // Turned once it differs; turned twice it is as it was.
    assert_ne!(lay(mirror(list())).0, plain.0);
    assert_eq!(lay(upright(mirror(list()))).0, plain.0);
    i18n::set_rtl(None);
}

#[test]
fn clicks_land_on_what_is_drawn_there() {
    let mut s = Stage::new("rtl-clicks", WIDE);
    i18n::set_rtl(Some(true));
    // The sidebar is on the right.
    let albums = s.find(crate::strings::tab_albums());
    assert!(albums.x > 1000.0, "{albums:?}");
    let m = s.click(albums.center());
    assert!(
        m.iter().any(|m| matches!(m, Message::Go(Page::Albums))),
        "{m:?}"
    );

    // The bar's buttons: Previous, Play, Next from the left as time runs; Repeat past Next.
    let at = |m: &[(f32, Message)], is: fn(&Message) -> bool| {
        (m.iter().find(|(_, m)| is(m)))
            .unwrap_or_else(|| panic!("{m:?}"))
            .0
    };
    let line = s.across(747.0);
    let previous = at(&line, |m| matches!(m, Message::Previous));
    let play = at(&line, |m| matches!(m, Message::Toggle));
    let next = at(&line, |m| matches!(m, Message::Next));
    let repeat = at(&line, |m| matches!(m, Message::CycleRepeat));
    let mode = at(&line, |m| matches!(m, Message::CycleMode));
    assert!(mode < previous && previous < play && play < next && next < repeat);

    // Louder to the left, later to the right.
    let line = s.across(755.0);
    let volumes: Vec<f32> = (line.iter())
        .filter_map(|(_, m)| match m {
            Message::Volume(v) => Some(*v),
            _ => None,
        })
        .collect();
    assert!(volumes.len() > 10, "{volumes:?}");
    assert!(volumes.windows(2).all(|w| w[1] <= w[0]), "{volumes:?}");
    assert!(
        volumes[0] > 0.9 && volumes[volumes.len() - 1] < 0.1,
        "{volumes:?}"
    );
    let times: Vec<f32> = (s.across(779.0).iter())
        .filter_map(|(_, m)| match m {
            Message::SeekPreview(v) => Some(*v),
            _ => None,
        })
        .collect();
    assert!(times.len() > 10, "{times:?}");
    assert!(times.windows(2).all(|w| w[1] >= w[0]), "{times:?}");

    // The letters are at the line's end, on the left; the list's own bar beside them.
    let m = s.click(Point::new(15.0, 380.0));
    assert!(m.iter().any(|m| matches!(m, Message::Jump(_))), "{m:?}");
}

#[test]
fn drags_follow_the_pointer() {
    let mut s = Stage::new("rtl-drags", WIDE);
    i18n::set_rtl(Some(true));
    let left = |e: mouse::Event| Event::Mouse(e);
    let drag = |from: Point, to: Point| {
        [
            (moved(from), from),
            (left(mouse::Event::ButtonPressed(mouse::Button::Left)), from),
            (moved(to), to),
            (left(mouse::Event::ButtonReleased(mouse::Button::Left)), to),
        ]
    };
    // The volume's handle at 0.8 is towards the left; to the rail's right end it is silent.
    let volumes = |m: Vec<Message>| -> Vec<f32> {
        (m.into_iter())
            .filter_map(|m| match m {
                Message::Volume(v) => Some(v),
                _ => None,
            })
            .collect()
    };
    let v = volumes(s.hear(&drag(Point::new(182.0, 755.0), Point::new(300.0, 755.0))));
    assert!(v.first().is_some_and(|v| *v > 0.7), "{v:?}");
    assert_eq!(v.last(), Some(&0.0), "{v:?}");

    // The list's scrollbar is at its left edge, beside the letters, and only there.
    let scrolled = |m: Vec<Message>| {
        (m.into_iter())
            .filter_map(|m| match m {
                Message::Scrolled(v) => Some(v.absolute_offset().y),
                _ => None,
            })
            .next_back()
    };
    let m = s.hear(&drag(Point::new(37.0, 120.0), Point::new(37.0, 400.0)));
    assert!(scrolled(m).is_some_and(|y| y > 100.0));
    let mut other = Stage::new("rtl-drags-right", WIDE);
    let m = other.hear(&drag(Point::new(1055.0, 120.0), Point::new(1055.0, 400.0)));
    assert_eq!(scrolled(m), None);
}

#[test]
fn a_menu_opens_at_the_pointer_and_its_submenu_to_the_left() {
    let mut s = Stage::new("rtl-menus", WIDE);
    i18n::set_rtl(Some(true));
    let row = s.find("Dil Se Re 2").center();
    let m = s.press(mouse::Button::Right, row);
    let context = (m.into_iter())
        .find(|m| matches!(m, Message::Row(RowEvent::Context(..))))
        .expect("a menu asked for");
    let _ = s.a.update(context);
    let menu = s.find(crate::strings::play());
    assert!(
        menu.x + menu.width < row.x && menu.x > row.x - 300.0,
        "{menu:?} {row:?}"
    );
    let add = s.find(crate::strings::add_to_playlist());
    let open = s.click(add.center());
    for m in open {
        let _ = s.a.update(m);
    }
    let sub = s.find(crate::strings::new_playlist());
    assert!(sub.x + sub.width < add.x, "{sub:?} {add:?}");
}

/// The language changes while the window is open: it turns over at once, and what was typed,
/// scrolled and focused stays.
#[test]
fn the_window_turns_with_its_language_and_keeps_its_state() {
    let mut s = Stage::new("rtl-switch", WIDE);
    crate::fonts::install(Lang::He, &[]);
    let field = Point::new(130.0, 82.0);
    s.click(field);
    let list = Point::new(700.0, 400.0);
    let down = mouse::ScrollDelta::Pixels { x: 0.0, y: -250.0 };
    let wheel = Event::Mouse(mouse::Event::WheelScrolled { delta: down });
    s.hear(&[(moved(list), list), (wheel, list)]);
    let state = |s: &mut Stage| {
        let mut seen = Seen::default();
        s.operate(&mut seen);
        let list = Some(Id::from(crate::app::MAIN_LIST));
        let y = seen.scrolled.iter().find(|(id, _)| *id == list);
        (y.expect("the list").1.y, seen.focused)
    };
    let kept = state(&mut s);
    assert!(kept.0 > 200.0 && kept.1.len() == 1, "{kept:?}");
    for l in [Lang::He, Lang::Ar] {
        let _ = s.a.update(Message::SetLanguage(Some(l)));
        assert!(s.find(crate::strings::tab_albums()).x > 1000.0);
        assert_eq!(state(&mut s), kept, "{}", l.code());
    }
    let _ = s.a.update(Message::SetLanguage(Some(Lang::En)));
    at_a_third(&mut s.a);
    assert!(s.find(crate::strings::tab_albums()).x < 300.0);
    assert_eq!(state(&mut s), kept);
}

/// The page behind the big player, or behind a panel in a narrow window, and the queue in a
/// window made narrow and wide again, are where they were left.
#[test]
fn lists_seen_again_are_where_they_were() {
    use crate::app::{MAIN_LIST, QUEUE_LIST};
    let mut s = Stage::new("lists-again", Size::new(1280.0, 500.0));
    s.wheel(Point::new(700.0, 300.0), 250.0);
    let kept = s.down(MAIN_LIST);
    assert!(kept > 200.0, "{kept}");
    for open in [true, false] {
        s.tell(Message::BigPlayer(open));
        let mut seen = Seen::default();
        s.operate(&mut seen);
    }
    assert_eq!(s.down(MAIN_LIST), kept, "after the big player");

    s.tell(Message::Resized(Size::new(700.0, 500.0)));
    let kept = s.down(MAIN_LIST);
    assert!(kept > 200.0, "{kept}");
    for _ in 0..2 {
        s.tell(Message::TogglePanel(Panel::Queue));
        let mut seen = Seen::default();
        s.operate(&mut seen);
    }
    assert_eq!(s.down(MAIN_LIST), kept, "after the queue in its place");

    s.tell(Message::TogglePanel(Panel::Queue));
    s.wheel(Point::new(400.0, 300.0), 60.0);
    let queue = s.down(QUEUE_LIST);
    assert!(queue > 30.0, "{queue}");
    for width in [1280.0, 700.0] {
        s.tell(Message::Resized(Size::new(width, 500.0)));
        assert_eq!(s.down(QUEUE_LIST), queue, "{width} wide");
    }
}

/// The queue beside the big player stays where it is while the blurred cover comes and goes with
/// the songs.
#[test]
fn a_cover_behind_the_player_leaves_the_queue_where_it_is() {
    use crate::app::look::{backdrop_thumb, Lk};
    use crate::app::QUEUE_LIST;
    use lj_backup::settings::PlayerBackground;
    let mut s = Stage::new("cover-queue", Size::new(1280.0, 500.0));
    s.tell(Message::Look(Lk::Background(
        PlayerBackground::BlurredCover,
    )));
    s.tell(Message::BigPlayer(true));
    s.wheel(Point::new(1000.0, 300.0), 60.0);
    let queue = s.down(QUEUE_LIST);
    assert!(queue > 30.0, "{queue}");
    assert!(s.a.backdrop().is_none());
    let key = s.a.playing_key().expect("a song plays");
    let source: Vec<u8> = (0..24 * 24).flat_map(|_| [90, 60, 30, 255]).collect();
    s.tell(Message::Covers(vec![crate::covers::Done::Image {
        thumb: backdrop_thumb(key),
        rgba: Arc::new(source),
    }]));
    assert!(s.a.backdrop().is_some());
    assert_eq!(s.down(QUEUE_LIST), queue, "it came");
    s.tell(Message::Look(Lk::Background(PlayerBackground::Cloud)));
    assert_eq!(s.down(QUEUE_LIST), queue, "it went");
}

/// The big player's queue, back in the place of the words, is at the song that plays.
#[test]
fn the_big_players_queue_comes_back_at_the_song_that_plays() {
    use crate::app::QUEUE_LIST;
    let mut s = Stage::new("big-words", Size::new(1280.0, 500.0));
    let last = s.a.ps.queue.len() - 1;
    s.a.ps.queue_index = last as i32;
    s.a.ps.track = Some(s.a.ps.queue[last].clone());
    s.tell(Message::BigPlayer(true));
    let queue = s.down(QUEUE_LIST);
    assert!(queue > 0.0);
    for back in [Panel::Lyrics, Panel::Queue] {
        s.tell(Message::TogglePanel(Panel::Lyrics));
        s.operate(&mut Seen::default());
        s.tell(Message::TogglePanel(back));
        assert_eq!(s.down(QUEUE_LIST), queue, "{back:?}");
    }
}

/// A double click on an album opens it and nothing more: its second press is not for the song
/// that lies in the same place on the page just opened.
#[test]
fn a_double_click_on_a_group_only_opens_it() {
    let mut s = Stage::new("double-group", Size::new(1280.0, 800.0));
    // Again where this machine was too slow for a double click.
    let mut heard = Vec::new();
    for n in 0.. {
        assert!(n < 20, "no two clicks in 300 ms");
        s.tell(Message::Go(Page::Artists));
        let at = s.find("YOASOBI").center();
        let first = s.click(at);
        let began = std::time::Instant::now();
        for m in first {
            s.tell(m);
        }
        assert!(matches!(s.a.page, Page::Artist(_)), "{:?}", s.a.page);
        heard = s.click(at);
        if began.elapsed().as_millis() < 250 {
            break;
        }
        // The next round's click is no part of this one's.
        std::thread::sleep(std::time::Duration::from_millis(310));
    }
    assert!(
        !heard
            .iter()
            .any(|m| matches!(m, Message::Row(_) | Message::Go(_))),
        "{heard:?}"
    );
    // One that comes later is its own.
    let song = s.find("夜に駆ける").center();
    let heard = s.click(song);
    assert!(
        heard.iter().any(|m| matches!(m, Message::Row(_))),
        "{heard:?}"
    );
}

/// Timed words under a finger: a tap plays from there, a longer way scrolls the list and holds it.
#[test]
fn a_finger_on_the_words_scrolls_them_and_only_a_tap_plays_from_there() {
    use iced::touch::{Event as Touch, Finger};
    let mut s = Stage::new("words-finger", WIDE);
    s.tell(Message::TogglePanel(Panel::Lyrics));
    let id = s.a.ps.track.as_ref().map(|t| t.id.0.clone());
    s.tell(Message::Lyrics(id.unwrap(), Some(song_words())));
    // Words that no song of the page beside them has for its name.
    let at = s.find("שיר של בוקר").center();
    let mut finger = |by: f32| {
        let (id, to) = (Finger(1), Point::new(at.x, at.y - by));
        s.hear(&[
            (Event::Touch(Touch::FingerPressed { id, position: at }), at),
            (Event::Touch(Touch::FingerMoved { id, position: to }), to),
            (Event::Touch(Touch::FingerLifted { id, position: to }), to),
        ])
    };
    let said = finger(3.0);
    let seeks = (said.iter()).filter(|m| matches!(m, Message::LyricsSeek(60_000)));
    assert_eq!(seeks.count(), 1, "{said:?}");
    assert!(!said.iter().any(|m| matches!(m, Message::LyricsHand(_))));
    let said = finger(40.0);
    let hands: Vec<bool> = (said.iter())
        .filter_map(|m| match m {
            Message::LyricsHand(on) => Some(*on),
            _ => None,
        })
        .collect();
    assert_eq!(hands, [true, false], "{said:?}");
    assert!(!said.iter().any(|m| matches!(m, Message::LyricsSeek(_))));

    // A second finger comes and goes: the list is let go with the last of them all the same.
    let to = Point::new(at.x, at.y - 40.0);
    let press = |id, position| {
        (
            Event::Touch(Touch::FingerPressed { id, position }),
            position,
        )
    };
    let lift = |id, position| (Event::Touch(Touch::FingerLifted { id, position }), position);
    let id = Finger(1);
    let said = s.hear(&[
        press(id, at),
        (Event::Touch(Touch::FingerMoved { id, position: to }), to),
        press(Finger(2), at),
        lift(Finger(2), at),
        lift(id, to),
    ]);
    let last = said.iter().rev().find_map(|m| match m {
        Message::LyricsHand(on) => Some(*on),
        _ => None,
    });
    assert_eq!(last, Some(false), "{said:?}");
}

/// ↑ and ↓ are the list's, also while the pointer rests on the volume line.
#[test]
fn keys_over_the_volume_line_are_not_its_own() {
    use iced::keyboard::{self, key};
    let mut s = Stage::new("volume-keys", WIDE);
    let volume = |said: &[Message]| said.iter().any(|m| matches!(m, Message::Volume(_)));
    let places = (0..14).flat_map(|r| (0..14).map(move |c| (r as f32, c as f32)));
    let mut places = places.map(|(r, c)| Point::new(1270.0 - 20.0 * c, 716.0 + 6.0 * r));
    let on = places.find(|at| volume(&s.click(*at)));
    let on = on.expect("the volume line");
    let down = keyboard::Key::Named(key::Named::ArrowDown);
    let key = Event::Keyboard(keyboard::Event::KeyPressed {
        key: down.clone(),
        modified_key: down,
        physical_key: key::Physical::Code(key::Code::ArrowDown),
        location: keyboard::Location::Standard,
        modifiers: keyboard::Modifiers::empty(),
        text: None,
        repeat: false,
    });
    let said = s.hear(&[(moved(on), on), (key, on)]);
    assert!(!volume(&said), "{said:?}");
}

/// Tab brings the field it moves to into view.
#[test]
fn tab_shows_the_field_it_moves_to() {
    use crate::app::extra::FORM_LIST;
    use crate::app::keys::Action;
    use crate::app::tagform::TagForm;
    let mut s = Stage::new("tab-form", Size::new(560.0, 480.0));
    let song = tracks()[0].clone();
    let snap = lj_tags::TagSnapshot::new(lj_tags::TagFormat::Flac, "FLAC");
    let form = TagForm::new(song.path.clone(), song.id.0.clone(), &snap);
    s.a.x.dialog = Some(Dialog::Tags {
        song: Arc::new(song),
        form: Some(Box::new(form)),
        error: None,
        saving: false,
        discard: false,
    });
    let mut furthest = 0.0f32;
    let mut fields = 0;
    for _ in 0..12 {
        s.tell(Message::MenuAction(Action::Focus(false)));
        let mut seen = Seen::default();
        s.operate(&mut seen);
        let (list, by) = seen.lists[&Id::new(FORM_LIST)];
        // A button under the form may have the keyboard too.
        let Some(field) = seen.holds.filter(|f| f.y - by.y < list.y + list.height) else {
            continue;
        };
        fields += 1;
        furthest = furthest.max(by.y);
        let (top, end) = (field.y - by.y, field.y - by.y + field.height);
        // The words of a song may be higher than the list: their top is seen.
        let whole = end <= list.y + list.height + 0.5;
        assert!(
            top >= list.y - 0.5 && (whole || field.height + 52.0 > list.height),
            "{top}..{end} in {list:?}"
        );
    }
    assert!(fields > 8, "{fields}");
    assert!(furthest > 100.0, "{furthest}");
}

/// A form of tags with nothing in it, open in the window.
fn open_tags(s: &mut Stage) {
    let song = tracks()[0].clone();
    let snap = lj_tags::TagSnapshot::new(lj_tags::TagFormat::Flac, "FLAC");
    let form = crate::app::tagform::TagForm::new(song.path.clone(), song.id.0.clone(), &snap);
    s.a.x.dialog = Some(Dialog::Tags {
        song: Arc::new(song),
        form: Some(Box::new(form)),
        error: None,
        saving: false,
        discard: false,
    });
}

/// The K key, which types a "k" whatever is held with it, as macOS tells it.
fn press_k(modifiers: iced::keyboard::Modifiers) -> Event {
    use iced::keyboard::{key, Event as Keyboard, Key, Location};
    Event::Keyboard(Keyboard::KeyPressed {
        key: Key::Character("k".into()),
        modified_key: Key::Character("k".into()),
        physical_key: key::Physical::Code(key::Code::KeyK),
        location: Location::Standard,
        modifiers,
        text: Some("k".into()),
        repeat: false,
    })
}

/// A shortcut pressed in a field types nothing there and is left for the window.
#[test]
fn a_shortcut_in_a_field_is_the_windows() {
    use iced::keyboard::Modifiers;
    for turned in [false, true] {
        let mut s = Stage::new(&format!("field-shortcut-{turned}"), WIDE);
        if turned {
            i18n::set(Lang::Ar);
            crate::fonts::install(Lang::Ar, &[]);
        }
        let away = Point::new(700.0, 400.0);
        s.focus(crate::app::SEARCH_FIELD);
        let said = s.hear(&[(press_k(Modifiers::COMMAND), away)]);
        let typed = |m: &Message| matches!(m, Message::SearchInput(_));
        assert!(!said.iter().any(typed) && !s.kept, "{turned}: {said:?}");
        let said = s.hear(&[(press_k(Modifiers::empty()), away)]);
        assert!(said.iter().any(typed) && s.kept, "{turned}: {said:?}");

        // The lyrics are the last field of the form.
        open_tags(&mut s);
        s.tell(Message::MenuAction(crate::app::keys::Action::Focus(true)));
        let said = s.hear(&[(press_k(Modifiers::COMMAND), away)]);
        let typed = |m: &Message| matches!(m, Message::X(X::LyricsBox(_)));
        assert!(!said.iter().any(typed) && !s.kept, "{turned}: {said:?}");
        let said = s.hear(&[(press_k(Modifiers::empty()), away)]);
        assert!(said.iter().any(typed) && s.kept, "{turned}: {said:?}");
    }
}

/// Tab goes round the fields of a dialog and never to the search field under it.
#[test]
fn tab_stays_in_the_dialog() {
    use crate::app::keys::Action;
    let search = Id::new(crate::app::SEARCH_FIELD);
    let mut s = Stage::new("tab-dialog", WIDE);
    for tags in [false, true] {
        if tags {
            open_tags(&mut s);
        } else {
            s.a.x.dialog = Some(Dialog::Name {
                rename: None,
                songs: Vec::new(),
                value: "Mix".into(),
                failed: false,
            });
        }
        for back in [false, true] {
            // Also from the search field, should it have the keyboard.
            s.focus(crate::app::SEARCH_FIELD);
            for n in 0..12 {
                s.tell(Message::MenuAction(Action::Focus(back)));
                let (names, any) = s.keyboard();
                assert!(any, "tags {tags}, back {back}, {n}: no field");
                assert!(!names.contains(&search), "tags {tags}, back {back}, {n}");
            }
        }
    }
}

/// A dialog opened while the search field is typed in takes the keyboard from it, and gives it
/// to its own field when it has one.
#[test]
fn a_dialog_takes_the_keyboard_from_the_search_field() {
    let mut s = Stage::new("dialog-over-search", WIDE);
    s.focus(crate::app::SEARCH_FIELD);
    s.tell(Message::X(X::HowSmart));
    assert!(s.a.x.dialog.is_some());
    assert_eq!(s.keyboard(), (Vec::new(), false));
    s.tell(Message::X(X::Cancel));
    assert!(s.a.x.dialog.is_none());

    s.focus(crate::app::SEARCH_FIELD);
    s.tell(Message::X(X::NewPlaylist(Arc::from(Vec::new()))));
    let own = Id::new(crate::app::extra::DIALOG_FIELD);
    assert_eq!(s.keyboard(), (vec![own], true));
}

/// A page opened by its key leaves no field with the keyboard: Space plays and pauses there.
#[test]
fn a_page_opened_by_key_takes_the_keyboard_from_the_search_field() {
    use crate::app::keys::Action;
    let mut s = Stage::new("page-by-key", WIDE);
    for open in [Action::Tab(3), Action::Settings] {
        s.focus(crate::app::SEARCH_FIELD);
        s.tell(Message::MenuAction(open));
        assert_eq!(s.keyboard(), (Vec::new(), false), "{open:?}");
    }
    assert_eq!(s.a.page, Page::Settings);
}

/// With the window closed the menu bar still works: what is done in the window brings it back,
/// and the player's commands do not.
#[test]
fn a_menu_command_done_in_the_window_brings_it_back() {
    use crate::app::keys::Action;
    use iced::futures::{FutureExt as _, StreamExt as _};
    let mut s = Stage::new("menu-window", WIDE);
    s.a.window = Some(iced::window::Id::unique());
    let mut asks = |shown: bool, action: Action| {
        let on = std::sync::atomic::Ordering::Relaxed;
        s.a.x.window_shown.store(shown, on);
        let task = s.a.update(Message::MenuAction(action));
        let Some(mut stream) = iced_runtime::task::into_stream(task) else {
            return false;
        };
        while let Some(Some(action)) = stream.next().now_or_never() {
            if matches!(action, iced_runtime::Action::Window(_)) {
                return true;
            }
        }
        false
    };
    assert!(asks(false, Action::Settings));
    assert!(asks(false, Action::Tab(1)));
    assert!(!asks(true, Action::Settings));
    assert!(!asks(false, Action::Mute));
}

/// A playlist opened from Finder with the window closed is asked about in the window: it is
/// brought back.
#[test]
fn a_playlist_opened_from_outside_brings_the_window_back() {
    use iced::futures::{FutureExt as _, StreamExt as _};
    let mut s = Stage::new("outside-window", WIDE);
    s.a.window = Some(iced::window::Id::unique());
    let list = s.a.deps.dirs.data.join("mix.m3u8");
    let task =
        s.a.update(Message::Outside(crate::Outside::Open(vec![list])));
    let mut stream = iced_runtime::task::into_stream(task).expect("a task");
    let mut raised = false;
    while let Some(Some(action)) = stream.next().now_or_never() {
        raised |= matches!(action, iced_runtime::Action::Window(_));
    }
    assert!(raised);
}

/// The title bar over the window goes in full screen and comes back: the parts below it keep
/// their state.
#[test]
fn a_list_stays_where_it_is_when_the_title_bar_goes() {
    use iced::widget::{column, scrollable, text, Space};
    let r = renderer("tiny-skia").expect("the software renderer");
    let view = |top: f32| -> iced::Element<'static, Message> {
        let list = scrollable(column![text("a"), Space::new().height(900)]).id("list");
        super::below_bar(top, column![text("head"), list]).into()
    };
    let mut tree = Tree::new(view(26.0));
    let mut operate = |top: f32, operation: &mut dyn Operation| {
        let mut view = view(top);
        tree.diff(&view);
        let limits = Limits::new(Size::ZERO, Size::new(300.0, 200.0));
        let node = view.as_widget_mut().layout(&mut tree, &r, &limits);
        (view.as_widget_mut()).operate(&mut tree, Layout::new(&node), &r, operation);
    };
    let by = AbsoluteOffset { x: 0.0, y: 120.0 };
    operate(26.0, &mut scroll_by::<()>(Id::new("list"), by));
    for top in [26.0, 0.0, 26.0] {
        let mut seen = Seen::default();
        operate(top, &mut seen);
        assert_eq!(seen.scrolled[0].1.y, 120.0, "{top}");
    }
}

/// "Keep editing" goes back to the place in the form; under the question it takes no keys.
#[test]
fn keep_editing_goes_back_to_the_same_place_in_the_form() {
    use crate::app::tagform::{Field, TagForm};
    let mut s = Stage::new("keep-editing", Size::new(1280.0, 500.0));
    let tags = lj_tags::TagSnapshot::new(lj_tags::TagFormat::Flac, "FLAC");
    let mut form = TagForm::new(std::path::PathBuf::new(), "t00".into(), &tags);
    form.set(Field::Title, "Changed".into());
    s.a.x.dialog = Some(Dialog::Tags {
        song: Arc::new(s.a.lib.core[0].clone()),
        form: Some(Box::new(form)),
        error: None,
        saving: false,
        discard: false,
    });
    let scrolled = |s: &mut Stage| -> f32 {
        let mut seen = Seen::default();
        s.operate(&mut seen);
        // The dialog's list comes after the page's.
        seen.scrolled.last().expect("the form's fields").1.y
    };
    s.wheel(Point::new(640.0, 250.0), 150.0);
    let kept = scrolled(&mut s);
    assert!(kept > 50.0, "{kept}");
    s.tell(Message::X(X::Cancel));
    s.find(crate::strings::keep_editing());
    s.tell(Message::X(X::Input(Field::Title, "Typed under it".into())));
    s.tell(Message::X(X::KeepEditing));
    assert_eq!(scrolled(&mut s), kept);
    let Some(Dialog::Tags { form: Some(f), .. }) = &s.a.x.dialog else {
        panic!("the editor stays open");
    };
    assert_eq!(f.get(Field::Title), "Changed");
}

/// A message that comes or goes leaves the keyboard in the field being typed in.
#[test]
fn a_message_leaves_the_keyboard_in_the_dialog() {
    let mut s = Stage::new("dialog-keyboard", Size::new(1280.0, 800.0));
    s.a.x.dialog = Some(Dialog::Name {
        rename: None,
        songs: Vec::new(),
        value: "Ro".into(),
        failed: false,
    });
    let field = [Id::new(crate::app::extra::DIALOG_FIELD)];
    let mut focus = iced::advanced::widget::operation::focusable::focus::<()>(field[0].clone());
    s.operate(&mut iced::advanced::widget::operation::black_box(
        &mut focus,
    ));
    let focused = |s: &mut Stage| {
        let mut seen = Seen::default();
        s.operate(&mut seen);
        seen.focused
    };
    assert_eq!(focused(&mut s), field);
    let _ = s.a.snack("Saved".into(), None);
    assert_eq!(focused(&mut s), field, "it came");
    s.a.x.snack = None;
    assert_eq!(focused(&mut s), field, "it went");
}

/// For You's rows start at the right and go on to the left, by the wheel, the arrows and keys.
#[test]
fn a_row_of_cards_goes_on_to_the_left() {
    use super::smart_shots::{foryou_history, foryou_tracks, stand_clock};
    let root = scratch("rtl-cards");
    let clock = stand_clock();
    foryou_history(&root.join("data"), &clock);
    let (mut a, _) = App::boot(deps(&root));
    a.set_clock(clock.clone());
    let lib = crate::app::library::Lib::build(Arc::from(foryou_tracks(clock.now_ms())));
    let _ = a.update(Message::LibraryReady(a.scan_generation, Arc::new(lib)));
    a.size = WIDE;
    let _ = a.update(Message::Go(Page::ForYou));
    a.foryou_build_now();
    let mut s = Stage::new("rtl-cards-stage", WIDE);
    s.a = a;
    i18n::set_rtl(Some(true));
    let row = crate::app::foryou::row_id(1);
    // Where a card is drawn: its place in the row, less how far the row is scrolled.
    let first = |s: &mut Stage| {
        let mut seen = Seen::default();
        s.operate(&mut seen);
        let is = |id: &Option<Id>| *id == Some(row.clone());
        let by = seen
            .scrolled
            .iter()
            .find(|(id, _)| is(id))
            .expect("the row")
            .1;
        s.find("Ferris Light 1") - by
    };
    let start = first(&mut s);
    assert!(
        (900.0..1050.0).contains(&(start.x + start.width)),
        "{start:?}"
    );
    let by = AbsoluteOffset { x: 200.0, y: 0.0 };
    s.operate(&mut scroll_by::<()>(row.clone(), by));
    let moved = first(&mut s);
    assert!(
        (moved.x - start.x - 200.0).abs() < 1.0,
        "{start:?} {moved:?}"
    );
    let _ = std::fs::remove_dir_all(&root);
}

/// A name in Hebrew: a click at the field's right end puts the caret before its first letter,
/// ← goes on through the word, and Shift with it selects.
#[test]
fn a_hebrew_name_is_edited_from_the_right() {
    use iced::keyboard::{self, key};
    let mut s = Stage::new("rtl-field", WIDE);
    i18n::set(Lang::He);
    crate::fonts::install(Lang::He, &[]);
    s.a.x.dialog = Some(Dialog::Name {
        rename: None,
        songs: Vec::new(),
        value: "שיר חדש".into(),
        failed: false,
    });
    let press = |key: keyboard::Key, modifiers, text: Option<&str>| {
        Event::Keyboard(keyboard::Event::KeyPressed {
            key: key.clone(),
            modified_key: key,
            physical_key: key::Physical::Code(key::Code::KeyA),
            location: keyboard::Location::Standard,
            modifiers,
            text: text.map(Into::into),
            repeat: false,
        })
    };
    let caption = s.find(crate::strings::playlist_name());
    let start = Point::new(caption.x + caption.width - 14.0, caption.y + 40.0);
    s.click(start);
    let none = keyboard::Modifiers::empty();
    let left = || keyboard::Key::Named(key::Named::ArrowLeft);
    let letter = || press(keyboard::Key::Character("ב".into()), none, Some("ב"));
    let typed = |m: Vec<Message>| {
        (m.into_iter()).find_map(|m| match m {
            Message::X(X::Name(v)) => Some(v),
            _ => None,
        })
    };
    assert_eq!(
        typed(s.hear(&[(letter(), start)])).as_deref(),
        Some("בשיר חדש")
    );
    // The dialog still holds the old name; the caret is one letter in, and goes on by two.
    s.hear(&[(press(left(), none, None), start)]);
    s.hear(&[(press(left(), none, None), start)]);
    assert_eq!(
        typed(s.hear(&[(letter(), start)])).as_deref(),
        Some("שירב חדש")
    );
    let shift = keyboard::Modifiers::SHIFT;
    s.hear(&[
        (
            Event::Keyboard(keyboard::Event::ModifiersChanged(shift)),
            start,
        ),
        (press(left(), shift, None), start),
        (press(left(), shift, None), start),
    ]);
    s.draw("rtl-field-selected");
}
