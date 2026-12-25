// Copyright (c) 2026 LatentJam Project
// SPDX-License-Identifier: Apache-2.0

//! The window's words and controls keep their room, laid out in every language: a line is as wide
//! as its words or wrapped, no button is squeezed. The widths come from the fonts at hand, so
//! only how the parts lie to each other is checked.

use std::cell::RefCell;
use std::sync::Arc;

use iced::advanced::layout::{Layout, Limits};
use iced::advanced::text::{self, Paragraph as _};
use iced::advanced::widget::{Id, Operation, Tree};
use iced::{alignment, Pixels, Point, Rectangle, Size};

use super::sound_shots::{deps, renderer, scratch, tracks};
use crate::app::extra::{BulkScope, Dialog, PlRef, Section, X};
use crate::app::library::Lib;
use crate::app::tagform::{BulkForm, TagForm};
use crate::app::{Act, App, Message, Page, Panel};
use crate::i18n::Lang;
use crate::strings as s;
use crate::theme::{size, Type, BODY, CAPTION, MEDIUM, PAGE_TITLE, SECONDARY, SEMIBOLD};
use crate::ui::widgets::clip::{font_version, width_of, Para};

/// A button's words.
const BUTTON: Type = Type::new(13.0, 18.0, MEDIUM);

/// Widths are measured to a fraction of a pixel, boxes are not always.
const SLACK: f32 = 1.0;

thread_local! {
    /// What [`every_language`] found wrong in the language it is at.
    static WRONG: RefCell<Vec<String>> = const { RefCell::new(Vec::new()) };
}

/// Notes `what` when it is not `right`.
fn expect(right: bool, what: impl FnOnce() -> String) {
    if !right {
        WRONG.with_borrow_mut(|w| w.push(what()));
    }
}

/// The least width that shows `words` whole on one line. iced shapes a plain Latin line more
/// simply than [`width_of`] does, which the clipped lines go by: a pixel or two apart, and which
/// of them drew the words is not told.
fn need(words: &str, ty: Type) -> f32 {
    let plain = Para::with_text(text::Text {
        content: words,
        bounds: Size::INFINITE,
        size: Pixels(ty.size),
        line_height: text::LineHeight::Absolute(Pixels(ty.line)),
        font: ty.font,
        align_x: text::Alignment::Default,
        align_y: alignment::Vertical::Top,
        shaping: text::Shaping::default(),
        wrapping: text::Wrapping::None,
    });
    plain.min_width().min(width_of(words, ty))
}

/// Every text of the window with its box, and the boxes around it, the innermost last.
#[derive(Default)]
struct Laid {
    texts: Vec<(String, Rectangle, Vec<Rectangle>)>,
    boxes: Vec<Rectangle>,
    around: Vec<Rectangle>,
    last: Option<Rectangle>,
}

impl Operation for Laid {
    fn traverse(&mut self, operate: &mut dyn FnMut(&mut dyn Operation)) {
        let depth = self.around.len();
        self.around.extend(self.last.take());
        operate(self);
        self.around.truncate(depth);
        self.last = None;
    }

    fn container(&mut self, _id: Option<&Id>, bounds: Rectangle) {
        self.last = Some(bounds);
        self.boxes.push(bounds);
    }

    fn text(&mut self, _id: Option<&Id>, bounds: Rectangle, text: &str) {
        self.texts
            .push((text.to_string(), bounds, self.around.clone()));
    }
}

impl Laid {
    fn of(r: &iced::Renderer, app: &App) -> Laid {
        let mut root = app.view();
        let mut tree = Tree::new(&root);
        let node = root
            .as_widget_mut()
            .layout(&mut tree, r, &Limits::new(Size::ZERO, app.size));
        let mut laid = Laid::default();
        root.as_widget_mut()
            .operate(&mut tree, Layout::new(&node), r, &mut laid);
        laid
    }

    /// `words` are shown whole: as wide as they are on one line, or on more lines than one. A
    /// heading or a button may say them too, in smaller letters.
    fn whole(&self, words: &str, ty: Type, at: &str) {
        let need = need(words, ty);
        let said = self.texts.iter().filter(|(t, ..)| t == words);
        let boxes: Vec<Rectangle> = said.map(|(_, b, _)| *b).collect();
        expect(
            (boxes.iter()).any(|b| b.height > 1.5 * ty.line || b.width + SLACK >= need),
            || format!("{at}: {words:?} needs {need}, has {boxes:?}"),
        );
    }

    /// A round button `size` across lies in `area`.
    fn round(&self, size: f32, area: Rectangle) -> bool {
        let is = |v: f32| (v - size).abs() < 0.1;
        (self.boxes.iter()).any(|b| is(b.width) && is(b.height) && area.contains(b.center()))
    }

    /// How many round buttons `size` across lie in `area`, beside each other.
    fn rounds(&self, size: f32, area: Rectangle) -> usize {
        let is = |v: f32| (v - size).abs() < 0.1;
        let round = |b: &&Rectangle| is(b.width) && is(b.height) && area.contains(b.center());
        // A button's box and the box in it lie at one place.
        let mut places: Vec<i32> = (self.boxes.iter().filter(round))
            .map(|b| b.x.round() as i32)
            .collect();
        places.sort_unstable();
        places.dedup();
        places.len()
    }

    /// The button that says `words`, `height` high and wide enough for them.
    fn button(&self, words: &str, height: f32, at: &str) {
        // A button holds a box that holds the row of its icon and words.
        let found = (self.texts.iter().rev()).find(|(t, ..)| t == words);
        let Some((_, text, around)) = found else {
            return expect(false, || format!("{at}: no button {words:?}"));
        };
        let button = around[around.len() - 3];
        expect(button.height >= height - 0.1, || {
            format!("{at}: {words:?} is squeezed to {button:?}")
        });
        let need = need(words, BUTTON);
        expect(text.width + SLACK >= need, || {
            format!("{at}: {words:?} needs {need}, has {text:?}")
        });
    }
}

/// The window over a silent player and a small library.
fn window(root: &std::path::Path) -> App {
    let (mut a, _) = App::boot(deps(root));
    a.set_clock(super::smart_shots::stand_clock());
    let lib = Lib::build(Arc::from(tracks()));
    let _ = a.update(Message::LibraryReady(a.scan_generation, Arc::new(lib)));
    a
}

/// Runs `check` in every language, then fails with all that was wrong in any. The fonts are the
/// whole process's: another test that sets them up for its own language between a layout and its
/// measuring makes both worthless, and the language is checked again.
fn every_language(a: &mut App, mut check: impl FnMut(&mut App, &str)) {
    let mut wrong = Vec::new();
    for l in Lang::ALL {
        let _ = a.update(Message::SetLanguage(Some(l)));
        for again in 0..=20 {
            crate::fonts::install(l, &[]);
            let fonts = font_version();
            check(a, l.code());
            let found = WRONG.take();
            if found.is_empty() {
                break;
            }
            if fonts == font_version() || again == 20 {
                wrong.extend(found);
                break;
            }
        }
    }
    let _ = a.update(Message::SetLanguage(Some(Lang::En)));
    assert!(wrong.is_empty(), "{wrong:#?}");
}

#[test]
fn the_tag_editors_buttons_keep_their_height_under_a_long_error() {
    let root = scratch("fits-tags");
    let r = renderer();
    let mut a = window(&root);
    let songs = tracks();
    let song = |n: usize| (songs[n].path.clone(), songs[n].id.0.clone());
    let snap = lj_tags::TagSnapshot::new(lj_tags::TagFormat::Flac, "FLAC");
    every_language(&mut a, |a, lang| {
        let long = format!("{} {}", s::tag_changed_since(), s::transfer_busy());
        let errors = [
            s::tag_changed_since(),
            s::transfer_busy(),
            s::tag_recovery_pending(),
            s::tag_missing(),
            long.as_str(),
        ];
        for size in [Size::new(1280.0, 800.0), Size::new(560.0, 480.0)] {
            a.size = size;
            for (n, error) in errors.iter().enumerate() {
                let at = format!("{lang} at {}, error {n}", size.width);
                let (path, id) = song(0);
                a.x.dialog = Some(Dialog::Tags {
                    song: Arc::new(songs[0].clone()),
                    form: Some(Box::new(TagForm::new(path, id, &snap))),
                    error: Some(error.to_string()),
                    saving: false,
                    discard: false,
                });
                let laid = Laid::of(&r, a);
                laid.button(s::cancel(), 40.0, &at);
                laid.button(s::save(), 40.0, &at);

                let files = [0, 1].map(|n| {
                    let (path, id) = song(n);
                    (path, id, snap.clone())
                });
                a.x.dialog = Some(Dialog::Bulk {
                    count: 2,
                    scope: BulkScope::Tracks,
                    form: Some(Box::new(BulkForm::new(files.to_vec()))),
                    error: Some(error.to_string()),
                    saving: false,
                    discard: false,
                    reading: Arc::new(()),
                });
                let laid = Laid::of(&r, a);
                laid.button(s::cancel(), 40.0, &at);
                laid.button(s::save(), 40.0, &at);
            }
        }
        a.x.dialog = None;
    });
    drop(a);
    let _ = std::fs::remove_dir_all(&root);
}

/// A window with room for a panel, the narrowest that shows two columns beside one, and the
/// smallest there is.
const WINDOWS: [(f32, f32, Option<Panel>); 3] = [
    (1280.0, 800.0, Some(Panel::Queue)),
    (1244.0, 800.0, Some(Panel::Queue)),
    (560.0, 480.0, None),
];

/// Windows that leave the page little beside the queue.
const BESIDE: [f32; 4] = [820.0, 900.0, 960.0, 1000.0];

/// The part of the window its headers are in.
fn heads(width: f32) -> Rectangle {
    Rectangle::with_size(Size::new(width, size::HEADER))
}

/// Shows the window at each of [`WINDOWS`] in every language.
fn every_window(a: &mut App, mut check: impl FnMut(&mut App, &str)) {
    every_language(a, |a, lang| {
        for (width, height, panel) in WINDOWS {
            a.size = Size::new(width, height);
            a.panel = panel;
            check(a, &format!("{lang} at {width}"));
        }
    });
}

#[test]
fn the_settings_titles_and_buttons_fit_in_every_language() {
    let root = scratch("fits-settings");
    let r = renderer();
    let mut a = window(&root);
    a.settings.smart_enabled = true;
    a.scanning = Some(lj_core::library::ScanProgress::default());
    let songs = tracks();
    let copy = |n: usize| lj_duplicates::DuplicateCopy {
        track: lj_library::TrackDescriptor::new(songs[n].id.0.as_str()),
        format: None,
        lossless: false,
        bitrate_kbps: None,
        plays: 0,
        favorite: false,
        playlists: 0,
    };
    let group = lj_duplicates::DuplicateGroup::new(vec![copy(0), copy(1)], copy(0));
    a.dups.asked = true;
    a.dups.groups = vec![group];
    let _ = a.update(Message::Go(Page::Settings));
    let open = |a: &mut App, section: Section| {
        let _ = a.update(Message::X(X::Section(section)));
        Laid::of(&r, a)
    };
    every_window(&mut a, |a, at| {
        let laid = open(a, Section::Sound);
        for title in [
            s::equalizer(),
            s::freq_response(),
            s::normalize_volume(),
            s::adaptive_crossfade(),
        ] {
            laid.whole(title, BODY, at);
        }
        laid.button(s::eq_preset_save(), 32.0, at);

        let laid = open(a, Section::Library);
        laid.whole(s::relative_paths(), BODY, at);
        for words in [s::add_folder(), s::refreshing(), s::dup_keep_recommended()] {
            laid.button(words, 36.0, at);
        }

        let laid = open(a, Section::Smart);
        for title in [
            s::use_smart(),
            s::learn_habits(),
            s::novelty_mixes(),
            s::smart_engine(),
            s::smart_library(),
            s::smart_fingerprints(),
            s::smart_rebuild(),
        ] {
            laid.whole(title, BODY, at);
        }
        laid.button(s::smart_rebuild(), 36.0, at);
        if crate::app::smart_page::LOG_EXPORT_SHOWN {
            laid.whole(s::smart_log_export(), BODY, at);
            laid.button(s::smart_log_export(), 36.0, at);
        }

        let laid = open(a, Section::Privacy);
        for title in [
            s::listening_history(),
            s::clear_history(),
            s::remember_searches(),
            s::clear_searches(),
        ] {
            laid.whole(title, BODY, at);
        }

        let laid = open(a, Section::Backup);
        laid.button(s::backup_export(), 36.0, at);
        laid.button(s::backup_import(), 36.0, at);
    });
    drop(a);
    let _ = std::fs::remove_dir_all(&root);
}

#[test]
fn the_choices_of_keeping_a_copy_are_whole_in_every_language() {
    let root = scratch("fits-duplicates");
    let r = renderer();
    let mut a = window(&root);
    every_window(&mut a, |a, at| {
        a.x.dialog = Some(Dialog::Duplicates(Box::new(crate::app::duplicates::Ask {
            merges: Vec::new(),
            recommended: true,
            delete_files: false,
            can_delete: true,
            error: None,
        })));
        let laid = Laid::of(&r, a);
        laid.whole(s::dup_hide_files(), BODY, at);
        let trash = if cfg!(windows) {
            s::dup_bin_files()
        } else {
            s::dup_trash_files()
        };
        laid.whole(trash, BODY, at);
        a.x.dialog = None;
    });
    drop(a);
    let _ = std::fs::remove_dir_all(&root);
}

/// The figures of the sound page are written as the language writes numbers.
#[test]
fn the_level_steps_and_the_bass_are_in_the_languages_figures() {
    let root = scratch("fits-figures");
    let r = renderer();
    let mut a = window(&root);
    let _ = a.update(Message::Go(Page::Settings));
    let _ = a.update(Message::X(X::Section(Section::Sound)));
    a.size = Size::new(1280.0, 800.0);
    a.ps.equalizer.bass = 200;
    for (l, shown) in [
        (Lang::En, ["\u{2212}0.5", "+0.5", "20%"]),
        (Lang::De, ["\u{2212}0,5", "+0,5", "20\u{a0}%"]),
        (Lang::Tr, ["\u{2212}0,5", "+0,5", "%20"]),
    ] {
        let _ = a.update(Message::SetLanguage(Some(l)));
        a.ps.equalizer.bass = 200;
        let laid = Laid::of(&r, &a);
        for figure in shown {
            let said = laid.texts.iter().any(|(t, ..)| t == figure);
            assert!(said, "{}: no {figure:?}", l.code());
        }
    }
    let _ = a.update(Message::SetLanguage(Some(Lang::En)));
    drop(a);
    let _ = std::fs::remove_dir_all(&root);
}

#[test]
fn the_analysis_line_is_whole_in_every_language() {
    use lj_app_analysis::State;
    let root = scratch("fits-analysis");
    let r = renderer();
    let mut a = window(&root);
    a.size = Size::new(1280.0, 800.0);
    every_language(&mut a, |a, lang| {
        a.x.analysis.done = 48_213;
        a.x.analysis.total = 51_907;
        for (state, words) in [
            (State::Running, s::analysis_sidebar(48_213, 51_907)),
            (State::Paused, s::analysis_sidebar_paused().to_string()),
            (
                State::WaitingBattery,
                s::analysis_waiting_battery().to_string(),
            ),
        ] {
            a.x.analysis.state = state;
            Laid::of(&r, a).whole(&words, CAPTION, lang);
        }
    });
    drop(a);
    let _ = std::fs::remove_dir_all(&root);
}

#[test]
fn the_statistics_headings_are_whole_in_every_language() {
    use crate::app::stats::Period;
    let root = scratch("fits-stats");
    let r = renderer();
    let now = super::smart_shots::stand_clock().now_ms();
    let mut listens: Vec<(&str, i64)> = (0..30).map(|d| ("s01", d)).collect();
    listens.extend([("s02", 200), ("s03", 400), ("s03", 900)]);
    super::stats_shots::log(&root.join("data"), now, "", &listens);
    let mut a = super::stats_shots::page(&root, Period::All);
    let read = a.x.stats.clone().expect("statistics").expect("read");
    let mut data = (*read).clone();
    data.habits.slipping_away_locked = true;
    let stuck = lj_history::insights::RankedName {
        name: "Ferris Light".into(),
        plays: 4,
        played_ms: 800_000,
        subtitle: None,
        track_id: None,
    };
    data.period_insights.stuck_artists = vec![stuck];
    data.period_insights.sessions = Some(lj_history::insights::SessionSummary {
        sessions: 12,
        median_listened_ms: 1_800_000,
        median_plays: 9,
        longest_listened_ms: 7_200_000,
        longest_start_ms: now - 86_400_000,
    });
    let data = Arc::new(data);
    every_window(&mut a, |a, at| {
        a.x.stats = Some(Ok(Arc::clone(&data)));
        let laid = Laid::of(&r, a);
        let card = Type::new(16.0, 22.0, MEDIUM);
        laid.whole(s::stats_activity_over_time(), card, at);
        laid.whole(s::stats_more_appears(), card, at);
        laid.whole(s::stats_stuck_recent(), BODY.weight(MEDIUM), at);
        laid.whole(s::stats_over_time(), Type::new(18.0, 24.0, SEMIBOLD), at);
    });
    // The figures side by side, in a window that leaves the page little beside the queue.
    every_language(&mut a, |a, lang| {
        a.size = Size::new(820.0, 800.0);
        a.panel = Some(Panel::Queue);
        a.x.stats = Some(Ok(Arc::clone(&data)));
        let laid = Laid::of(&r, a);
        for part in [
            s::stats_night(),
            s::stats_morning(),
            s::stats_afternoon(),
            s::stats_evening(),
        ] {
            laid.whole(part, CAPTION, lang);
        }
        for figure in [s::stats_plays(), s::stats_tracks(), s::stats_artists()] {
            laid.whole(figure, SECONDARY, lang);
        }
        for width in BESIDE {
            a.size = Size::new(width, 800.0);
            let laid = Laid::of(&r, a);
            for period in [s::stats_week(), s::stats_month(), s::stats_all()] {
                laid.whole(period, BUTTON, &format!("{lang} at {width}"));
            }
        }
    });
    drop(a);
    let _ = std::fs::remove_dir_all(&root);
}

/// Play stays round at the top of a playlist that SMART keeps together, beside a small cover too.
#[test]
fn a_kept_together_playlists_play_button_is_round_in_a_narrow_window() {
    let root = scratch("fits-playlist");
    let r = renderer();
    let mut a = window(&root);
    let ids: Vec<String> = tracks()[..3].iter().map(|t| t.id.0.clone()).collect();
    let mine = a.x.stores.create_playlist("Mine", &ids).unwrap().id;
    let _ = a.update(Message::Go(Page::Playlist(PlRef::User(mine.clone()))));
    for together in [false, true] {
        if together {
            let _ = a.update(Message::X(X::ToggleSmart(mine.clone())));
        }
        for width in [1280.0, 700.0, 560.0] {
            a.size = Size::new(width, 800.0);
            let laid = Laid::of(&r, &a);
            let note = (laid.texts.iter()).any(|(t, ..)| t == s::keep_together_note());
            assert_eq!(note, together, "{width}");
            // The hero's Play is 52 across; the player at the bottom has its own.
            let round = laid.round(52.0, Rectangle::with_size(Size::new(width, 400.0)));
            assert!(round, "{width}, together: {together}");
        }
    }
    drop(a);
    let _ = std::fs::remove_dir_all(&root);
}

/// Beside the queue the page has little room: its cover gives way, not Shuffle, Play and SMART.
#[test]
fn the_buttons_at_the_top_of_a_page_keep_their_width_beside_the_queue() {
    use super::library_shots::{show, song};
    let root = scratch("fits-hero");
    let r = renderer();
    let mut a = window(&root);
    let songs: Vec<_> = ["Apple", "Banana", "Cherry"]
        .iter()
        .zip(1..)
        .map(|(title, n)| song("top", title, &["Ann"], "First", n, 2001))
        .collect();
    let ids: Vec<String> = songs.iter().map(|t| t.id.0.clone()).collect();
    show(&mut a, songs);
    let plain = a.x.stores.create_playlist("Plain", &ids).unwrap().id;
    let mine = a.x.stores.create_playlist("Mine", &ids).unwrap().id;
    let _ = a.update(Message::X(X::ToggleSmart(mine.clone())));
    let album = a.lib.album_key(0).unwrap();
    let gone = a.x.stores.create_playlist("Gone", &ids).unwrap().id;
    for (page, name) in [
        (Page::Playlist(PlRef::User(gone)), "Gone"),
        (Page::Album(album), "First"),
        (Page::Artist(Some("Ann".into())), "Ann"),
        (Page::Genre(Some("Rock".into())), "Rock"),
        (Page::Playlist(PlRef::User(plain)), "Plain"),
        (Page::Playlist(PlRef::User(mine)), "Mine"),
    ] {
        let _ = a.update(Message::Go(page));
        // Songs of it that are not on this computer: a line and a button more.
        a.x.pl_gone = match name {
            "Gone" => (0..3).map(|i| format!("gone{i}")).collect(),
            _ => Vec::new(),
        };
        a.panel = Some(Panel::Queue);
        for width in [820.0, 900.0, 960.0, 1000.0, 1028.0, 1280.0] {
            a.size = Size::new(width, 800.0);
            let at = format!("{name} at {width}");
            let f = a.frame();
            let laid = Laid::of(&r, &a);
            let top = f.top + size::HEADER;
            let hero = Rectangle::new(
                Point::new(f.sidebar, top),
                Size::new(f.content, a.hero_height()),
            );
            assert_eq!(laid.rounds(44.0, hero), 2, "{at}: Shuffle and SMART");
            assert_eq!(laid.rounds(52.0, hero), 1, "{at}: Play");
            // The name lies in the block, and the rows start where the list counts them from.
            let under = hero.y + hero.height;
            let page: Vec<_> = (laid.texts.iter())
                .filter(|(_, b, _)| b.y >= top && b.y < top + a.list_height())
                .filter(|(_, b, _)| b.center_x() > hero.x && b.center_x() < hero.x + hero.width)
                .collect();
            let titled = (page.iter()).any(|(t, b, _)| t == name && b.y + b.height <= under);
            assert!(titled, "{at}: no name");
            for (t, b, _) in &page {
                let apart = b.y + b.height <= under || b.y >= under;
                assert!(apart, "{at}: {t:?} lies over the end of the block, {b:?}");
            }
            let first = (page.iter().map(|(_, b, _)| b.y))
                .filter(|y| *y >= under)
                .fold(f32::INFINITY, f32::min);
            assert!(first < under + size::ROW, "{at}: the rows start at {first}");
        }
    }
    drop(a);
    let _ = std::fs::remove_dir_all(&root);
}

/// An album's year and count are whole however long its artist's name is.
#[test]
fn a_long_artist_leaves_an_albums_year_and_count_their_room() {
    use super::library_shots::{show, song};
    let root = scratch("fits-album-line");
    let r = renderer();
    let mut a = window(&root);
    let one = ["The Very Long Named Symphony Orchestra of the Northern Capital"];
    let two = ["Academy of St. Martin in the Fields", "Neville Marriner"];
    show(
        &mut a,
        vec![
            song("one", "Apple", &one, "First", 1, 1996),
            song("one", "Banana", &one, "First", 2, 1996),
            song("two", "Cherry", &two, "Second", 1, 1996),
            song("two", "Damson", &two, "Second", 2, 1996),
        ],
    );
    let facts = format!(" \u{b7} 1996 \u{b7} {}", s::tracks(2));
    for (title, artist) in [("First", one[0].to_string()), ("Second", two.join(", "))] {
        let album = (a.lib.catalog.albums.iter()).find(|g| g.title.as_deref() == Some(title));
        let album = album.expect("the album");
        assert_eq!(album.artist.as_deref(), Some(artist.as_str()));
        // One is an artist of the library, two together are none.
        assert_eq!(a.lib.artist_named(&artist).is_some(), title == "First");
        let key = album.key.clone();
        let _ = a.update(Message::Go(Page::Album(key)));
        for (width, panel) in [
            (1280.0, None),
            (1100.0, Some(Panel::Queue)),
            (960.0, Some(Panel::Queue)),
            (820.0, Some(Panel::Queue)),
            (560.0, None),
        ] {
            a.size = Size::new(width, 800.0);
            a.panel = panel;
            let at = format!("{title} at {width}");
            let laid = Laid::of(&r, &a);
            laid.whole(&facts, BODY, &at);
            let named = (laid.texts.iter())
                .any(|(t, b, _)| *t == artist && b.height < 1.5 * BODY.line && b.width > 40.0);
            expect(named, || format!("{at}: no artist on one line"));
            if width > 1200.0 {
                laid.whole(&artist, BODY, &at);
            }
        }
    }
    let wrong = WRONG.take();
    assert!(wrong.is_empty(), "{wrong:#?}");
    drop(a);
    let _ = std::fs::remove_dir_all(&root);
}

/// The place the queue was started from, however long its name, is not written over the queue
/// beside the player. Only the picture tells: a line's box is no wider than its room either way.
#[test]
fn a_long_playing_from_stays_beside_the_queue() {
    use super::smart_shots::render;
    use lj_player::{QueueSource, QueueSourceKind, TrackDescriptor};
    let root = scratch("fits-source");
    let mut r = renderer();
    let mut a = window(&root);
    let queue: Vec<TrackDescriptor> = tracks()[..2].iter().map(TrackDescriptor::from).collect();
    a.ps.track = Some(queue[0].clone());
    a.ps.queue = Arc::from(queue);
    a.ps.queue_index = 0;
    a.big = true;
    a.size = Size::new(900.0, 800.0);
    let mut picture = |name: &str| {
        let source = QueueSource::named(QueueSourceKind::Collection, name);
        a.ps.source = Some(Arc::new(source));
        render(&mut r, &a, "playing-from", None).1
    };
    let long = "The Complete Symphonies and Concertos Recorded in the Great Hall ".repeat(3);
    let (short, long) = loop {
        let fonts = font_version();
        let both = (picture("Short"), picture(&long));
        // Another test may set the fonts up for its own language between the two.
        if fonts == font_version() {
            break both;
        }
    };
    // The player's column takes 100 parts of 185, 40 of padding at its end.
    let end = 900 * 100 / 185 - 40 + 1;
    let differs = |x: usize| {
        (0..800).any(|y| {
            let i = (y * 900 + x) * 4;
            short[i..i + 4] != long[i..i + 4]
        })
    };
    assert!((0..end).any(differs), "the name is not drawn");
    let over: Vec<usize> = (end + 1..900).filter(|&x| differs(x)).collect();
    assert!(over.is_empty(), "drawn past {end}, at {over:?}");
    drop(a);
    let _ = std::fs::remove_dir_all(&root);
}

#[test]
fn the_tracks_header_keeps_its_title_and_shuffle_in_a_narrow_window() {
    use lj_library::{SongSort, SongSortDirection};
    let root = scratch("fits-header");
    let r = renderer();
    let mut a = window(&root);
    let _ = a.update(Message::Go(Page::Tracks));
    every_language(&mut a, |a, lang| {
        for (width, sort) in [
            (560.0, SongSort::Modified),
            (560.0, SongSort::Recent),
            (1280.0, SongSort::Modified),
        ] {
            a.size = Size::new(width, 480.0);
            a.track_sort = (sort, SongSortDirection::Descending);
            let at = format!("{lang} at {width}");
            let laid = Laid::of(&r, a);
            laid.whole(s::tab_tracks(), PAGE_TITLE, &at);
            // At the header's end, the far side from the sidebar and its buttons.
            let x = if crate::i18n::rtl() {
                0.0
            } else {
                width - 100.0
            };
            let end = Rectangle::new(Point::new(x, 0.0), Size::new(100.0, 100.0));
            expect(laid.round(40.0, end), || {
                format!("{at}: Shuffle all is squeezed")
            });
            let count = s::tracks(a.lib.songs.len());
            let shown = laid.texts.iter().any(|(t, ..)| *t == count);
            expect(shown || width < 1000.0, || format!("{at}: no count"));
        }
    });
    drop(a);
    let _ = std::fs::remove_dir_all(&root);
}

#[test]
fn a_long_preset_name_is_whole_in_the_question_before_its_deletion() {
    use crate::app::eq_presets::EqDialog;
    use crate::i18n::{fmt, tmpl};
    let root = scratch("fits-preset");
    let r = renderer();
    let mut a = window(&root);
    let title = Type::new(22.0, 28.0, SEMIBOLD);
    every_window(&mut a, |a, at| {
        for name in [
            "Late evenings with the big ones",
            "Mmmmmmmmmmmmmmmmmmmmmmmmmmmmmmmm",
        ] {
            let name = name.to_string();
            let asked = fmt(tmpl::eq_preset_delete_title(), &[&name]);
            a.x.dialog = Some(Dialog::EqPreset(EqDialog::Delete { name }));
            let laid = Laid::of(&r, a);
            laid.whole(&asked, title, at);
            laid.button(s::cancel(), 40.0, at);
            laid.button(s::delete(), 40.0, at);
        }
        a.x.dialog = None;
    });
    drop(a);
    let _ = std::fs::remove_dir_all(&root);
}

/// The open folder's name has room however deep it lies: the first folders of the trail give way.
#[test]
fn a_deep_folders_trail_keeps_the_open_folders_name() {
    use super::library_shots::{show, song};
    let root = scratch("fits-trail");
    let r = renderer();
    let mut a = window(&root);
    let trail = [
        "Recorded from the radio",
        "Concerts of the summer",
        "Second evening",
        "Before the interval",
    ];
    let deep = song(&trail.join("/"), "Deep", &["Ann"], "First", 1, 2001);
    show(
        &mut a,
        vec![deep, song("Loose", "Near", &["Bob"], "Second", 1, 2002)],
    );
    let mut node = crate::app::extra::folder_top(&a.lib.tree);
    for name in trail {
        let next = node.folders.iter().find(|n| n.name() == name).cloned();
        node = next.unwrap_or_else(|| panic!("no folder {name:?}"));
    }
    let _ = a.update(Message::Go(Page::Folder(node.key.clone())));
    let open = trail[3];
    let ty = BODY.weight(SEMIBOLD);
    let shows = |laid: &Laid, words: &str| laid.texts.iter().any(|(t, ..)| t == words);
    for width in [1280.0, 700.0, 560.0] {
        a.size = Size::new(width, 600.0);
        let laid = Laid::of(&r, &a);
        // The header says the name too, in larger letters.
        let room = (laid.texts.iter())
            .filter(|(t, b, _)| t == open && b.height < 25.0)
            .map(|(_, b, _)| b.width)
            .fold(0.0, f32::max);
        let need = width_of(open, ty).min(120.0);
        assert!(room + SLACK >= need, "{width}: {room} of {need}");
        // All of the trail in a wide window, its start behind "…" in the narrowest.
        if width > 1000.0 {
            assert!(trail.iter().all(|t| shows(&laid, t)));
            assert!(!shows(&laid, "\u{2026}"));
        } else if width < 600.0 {
            assert!(!shows(&laid, trail[0]) && shows(&laid, "\u{2026}"));
        }
    }
    drop(a);
    let _ = std::fs::remove_dir_all(&root);
}

/// A file's name longer than a line is broken, not drawn past its box, where its end tells it
/// from others.
#[test]
fn a_long_file_name_is_shown_to_its_end() {
    use crate::app::extra::{Info, Snack};
    let root = scratch("fits-path");
    let r = renderer();
    let mut a = window(&root);
    let name = "Long_name_of_a_file_".repeat(12);
    a.x.dialog = Some(Dialog::Info(Info {
        song: Arc::new(tracks()[0].clone()),
        rows: vec![(s::info_file(), name.clone())],
        loading: false,
    }));
    let snack = format!("{name}!");
    a.x.snack = Some(Snack {
        id: 1,
        text: snack.clone(),
        undo: None,
        edit: None,
    });
    let laid = Laid::of(&r, &a);
    laid.whole(&name, BODY, "Information");
    laid.whole(&snack, BODY, "the snackbar");
    let wrong = WRONG.take();
    assert!(wrong.is_empty(), "{wrong:#?}");
    drop(a);
    let _ = std::fs::remove_dir_all(&root);
}

/// Close, "Select all" and the menu of what can be done with the selection are whole beside the
/// queue and in the smallest window.
#[test]
fn the_selections_header_keeps_its_controls_in_every_language() {
    let root = scratch("fits-selection");
    let r = renderer();
    let mut a = window(&root);
    every_language(&mut a, |a, lang| {
        for page in [Page::Tracks, Page::Albums] {
            let _ = a.update(Message::Go(page.clone()));
            let _ = a.update(Message::Act(Act::SelectAll));
            assert!(a.picking());
            let beside = BESIDE.map(|width| (width, Some(Panel::Queue)));
            for (width, panel) in beside.into_iter().chain([(560.0, None)]) {
                a.size = Size::new(width, 800.0);
                a.panel = panel;
                let at = format!("{lang}, {page:?} at {width}");
                let laid = Laid::of(&r, a);
                let named = laid.texts.iter().any(|(t, ..)| t == s::select_all());
                if named {
                    laid.button(s::select_all(), 36.0, &at);
                }
                // Close and the menu, and "Select all" where it is an icon alone.
                let (round, want) = (laid.rounds(36.0, heads(width)), if named { 2 } else { 3 });
                expect(round == want, || {
                    format!("{at}: {round} whole round buttons of {want}")
                });
                let count = s::tracks(a.list.picked.1.len());
                let title = Type::new(18.0, 24.0, SEMIBOLD);
                let said = (laid.texts.iter()).any(|(t, b, _)| {
                    let least = need(&count, title).min(40.0);
                    t.contains(count.as_str()) && b.y < size::HEADER && b.width + SLACK >= least
                });
                expect(said, || format!("{at}: the selection is not counted"));
            }
        }
    });
    drop(a);
    let _ = std::fs::remove_dir_all(&root);
}

/// The control at the end of a page's header is whole beside the queue, and the sort control's
/// words are whole or not there.
#[test]
fn the_control_at_a_headers_end_is_whole_beside_the_queue() {
    use super::library_shots::{show, song};
    let root = scratch("fits-header-end");
    let r = renderer();
    let mut a = window(&root);
    let songs: Vec<_> = ["Apple", "Banana", "Cherry"]
        .iter()
        .zip(1..)
        .map(|(title, n)| song("Rock and Roll", title, &["Ann"], "First", n, 2001))
        .chain([song("Quiet", "Damson", &["Bob"], "Second", 1, 2002)])
        .collect();
    let ids: Vec<String> = songs.iter().map(|t| t.id.0.clone()).collect();
    show(&mut a, songs);
    let mine = a.x.stores.create_playlist("Mine", &ids).unwrap().id;
    let top = crate::app::extra::folder_top(&a.lib.tree);
    let folder = (top.folders.iter())
        .find(|n| n.name() == "Rock and Roll")
        .expect("the folder")
        .key
        .clone();
    a.settings.folders_as_list = false;
    a.panel = Some(Panel::Queue);
    every_language(&mut a, |a, lang| {
        // A folder's back is in the trail under its header.
        for (page, round) in [
            (Page::Folders, 0),
            (Page::Folder(folder.clone()), 1),
            (Page::Playlist(PlRef::User(mine.clone())), 2),
        ] {
            let _ = a.update(Message::Go(page.clone()));
            for sort in ["name", "recent", "modified"] {
                a.settings.folder_sort = sort.to_string();
                let words = match (&page, a.folder_sort().0) {
                    (Page::Playlist(_), _) => {
                        let (by, _) = a.playlist_sort().expect("a playlist's order");
                        crate::app::extra::playlist_sort_label(by)
                    }
                    (_, lj_library::FolderSort::Name) => s::sort_name(),
                    (_, lj_library::FolderSort::Recent) => s::sort_date_added(),
                    (_, lj_library::FolderSort::Modified) => s::sort_date_modified(),
                };
                for width in BESIDE {
                    a.size = Size::new(width, 800.0);
                    let at = format!("{lang}, {page:?} by {sort} at {width}");
                    let laid = Laid::of(&r, a);
                    let found = laid.rounds(36.0, heads(width));
                    expect(found == round, || {
                        format!("{at}: {found} whole round buttons of {round}")
                    });
                    if page == Page::Folders && sort == "name" && width == 1000.0 {
                        laid.whole(s::tab_folders(), PAGE_TITLE, &at);
                    }
                    if page == Page::Folders {
                        let halves: std::collections::BTreeSet<i32> = (laid.boxes.iter())
                            .filter(|b| {
                                (b.width - 40.0).abs() < 0.1 && (b.height - 32.0).abs() < 0.1
                            })
                            .filter(|b| heads(width).contains(b.center()))
                            .map(|b| b.x.round() as i32)
                            .collect();
                        // The two lie side by side; the words of the order may be as wide.
                        let pair = halves.iter().any(|x| halves.contains(&(x + 40)));
                        expect(pair, || {
                            format!("{at}: Tree and List are squeezed, {halves:?}")
                        });
                    }
                    for (t, b, _) in &laid.texts {
                        if t == words && b.y < size::HEADER {
                            let need = need(words, BUTTON);
                            expect(b.width + SLACK >= need, || {
                                format!("{at}: {words:?} needs {need}, has {b:?}")
                            });
                        }
                    }
                }
            }
        }
    });
    drop(a);
    let _ = std::fs::remove_dir_all(&root);
}

/// The Map's zoom and "Reset view" are whole beside the queue, also while the map is made again.
#[test]
fn the_maps_controls_are_whole_beside_the_queue() {
    use super::map_shots::{ready, snapshot, synthetic};
    use crate::app::map::{mp, Mp};
    use lj_smart_service::map::MapPhase;
    let root = scratch("fits-map");
    let r = renderer();
    let stand = synthetic(300, 4, 7);
    let mut a = ready(&root, true, 1280.0, 800.0, &stand);
    a.panel = Some(Panel::Queue);
    every_language(&mut a, |a, lang| {
        for rebuilding in [false, true] {
            let phase = MapPhase::Ready { rebuilding };
            let _ = a.update(mp(Mp::Snapshot(snapshot(&stand, phase))));
            assert!(a.map_shown());
            for width in BESIDE {
                a.size = Size::new(width, 800.0);
                let at = format!("{lang} at {width}, made again: {rebuilding}");
                let laid = Laid::of(&r, a);
                laid.button(s::MAP_ZOOM_OUT_GLYPH, 36.0, &at);
                laid.button(s::MAP_ZOOM_IN_GLYPH, 36.0, &at);
                if laid.texts.iter().any(|(t, ..)| t == s::map_reset_view()) {
                    laid.button(s::map_reset_view(), 36.0, &at);
                } else {
                    let round = laid.rounds(36.0, heads(width));
                    expect(round == 1, || format!("{at}: {round} whole for Reset view"));
                }
            }
        }
    });
    drop(a);
    let _ = std::fs::remove_dir_all(&root);
}

/// A sound device's name, however long, is not drawn past its chip. Only the picture tells: a
/// line's box is no wider than its room either way.
#[test]
fn a_long_device_name_stays_in_its_chip() {
    use super::smart_shots::render;
    use lj_audio::{OutputDevice, OutputDeviceId, OutputKind};
    let root = scratch("fits-device");
    let mut r = renderer();
    let mut a = window(&root);
    let name = "Family 17h/19h HD Audio Controller Analog Stereo ".repeat(3);
    a.panel = Some(Panel::Queue);
    let _ = a.update(Message::Go(Page::Settings));
    let _ = a.update(Message::X(X::Section(Section::Sound)));
    a.outputs.devices = vec![OutputDevice {
        id: OutputDeviceId::parse("alsa:plughw:CARD=PCH,DEV=0").unwrap(),
        name: name.clone(),
        kind: OutputKind::Speaker,
        is_default: true,
    }];
    for dialog in [false, true] {
        a.x.dialog = dialog.then_some(Dialog::Output);
        for width in BESIDE.into_iter().chain([1280.0]) {
            a.size = Size::new(width, 800.0);
            let laid = Laid::of(&r, &a);
            let picture = render(&mut r, &a, "device-name", None).1;
            let pixel = |x: usize, y: usize| {
                let i = (y * width as usize + x) * 4;
                &picture[i..i + 4]
            };
            for words in [s::output_system_default_named(Some(&name)), name.clone()] {
                let at = format!("{width}, dialog: {dialog}, {words:?}");
                // The dialog lies over the page.
                let found = laid.texts.iter().rev().find(|(t, ..)| *t == words);
                let (_, text, around) = found.unwrap_or_else(|| panic!("{at}: not shown"));
                let chip = around[around.len() - 3];
                let lines = text.y as usize..(text.y + text.height) as usize;
                // The card's own padding, empty beside the chip.
                let end = (chip.x + chip.width).ceil() as usize + 2;
                let ground = pixel(end, lines.start);
                let inked = |x: usize| lines.clone().any(|y| pixel(x, y) != ground);
                assert!((text.x as usize..end - 4).any(inked), "{at}: not drawn");
                let over: Vec<usize> = (end..end + 6).filter(|&x| inked(x)).collect();
                assert!(over.is_empty(), "{at}: drawn past its chip at {over:?}");
            }
        }
    }
    drop(a);
    let _ = std::fs::remove_dir_all(&root);
}

/// The equalizer's figures do not run into each other beside the queue, and its heading is not
/// broken inside a word.
#[test]
fn the_equalizers_words_are_whole_beside_the_queue() {
    let root = scratch("fits-bands");
    let r = renderer();
    let mut a = window(&root);
    let _ = a.update(Message::Go(Page::Settings));
    let _ = a.update(Message::X(X::Section(Section::Sound)));
    a.panel = Some(Panel::Queue);
    a.ps.equalizer.levels.fill(-1250);
    every_language(&mut a, |a, lang| {
        for width in BESIDE {
            a.size = Size::new(width, 800.0);
            let at = format!("{lang} at {width}");
            let laid = Laid::of(&r, a);
            let bands = lj_dsp::equalizer::BAND_FREQUENCIES;
            let mut words: Vec<String> = (bands.iter())
                .map(|hz| super::settings::band_label(*hz))
                .collect();
            words.push(s::db_number(-12.5));
            for words in &words {
                let need = need(words, CAPTION);
                let boxes = laid.texts.iter().filter(|(t, ..)| t == words);
                let boxes: Vec<Rectangle> = boxes.map(|(_, b, _)| *b).collect();
                expect(
                    !boxes.is_empty() && boxes.iter().all(|b| b.width + SLACK >= need),
                    || format!("{at}: {words:?} needs {need}, has {boxes:?}"),
                );
            }
            laid.whole(&s::eq_rate(None, 48_000), CAPTION, &at);
            let heading = s::freq_response();
            let room = (laid.texts.iter())
                .filter(|(t, ..)| t == heading)
                .map(|(_, b, _)| b.width)
                .fold(0.0, f32::max);
            for word in heading.split_whitespace() {
                let need = need(word, BODY);
                expect(room + SLACK >= need, || {
                    format!("{at}: {word:?} of the heading needs {need}, has {room}")
                });
            }
        }
    });
    drop(a);
    let _ = std::fs::remove_dir_all(&root);
}

/// Beside the queue: the name of For You, the button that looks again into a folder without music,
/// and sentences that stand alone on their line.
#[test]
fn names_buttons_and_sentences_are_whole_beside_the_queue() {
    let root = scratch("fits-sentences");
    let music = root.join("empty");
    std::fs::create_dir_all(&music).unwrap();
    let r = renderer();
    let mut a = window(&root);
    a.settings.smart_enabled = true;
    a.panel = Some(Panel::Queue);
    let mut bare = window(&root);
    assert!(bare.library.add_folder(music).unwrap());
    bare.x.scanned_once = true;
    bare.scanning = None;
    bare.panel = Some(Panel::Queue);
    let empty = Lib::build(Arc::from(Vec::new()));
    let _ = bare.update(Message::LibraryReady(bare.scan_generation, Arc::new(empty)));
    every_language(&mut a, |a, lang| {
        for width in BESIDE {
            a.size = Size::new(width, 800.0);
            let at = format!("{lang} at {width}");
            let _ = a.update(Message::Go(Page::ForYou));
            if width >= 900.0 {
                Laid::of(&r, a).whole(s::tab_for_you(), PAGE_TITLE, &at);
            }
            let _ = a.update(Message::Go(Page::Search));
            Laid::of(&r, a).whole(&s::search_hint(a.lib.songs.len()), BODY, &at);
            let _ = a.update(Message::Go(Page::Settings));
            let _ = a.update(Message::X(X::Section(Section::Smart)));
            a.x.analysis.state = lj_app_analysis::State::Syncing;
            let laid = Laid::of(&r, a);
            laid.whole(s::exclusions_empty(), BODY, &at);
            laid.whole(s::analysis_syncing(), BODY, &at);
            for name in [
                s::smart_engine(),
                s::smart_library(),
                s::smart_fingerprints(),
            ] {
                let wide = (laid.texts.iter())
                    .filter(|(t, ..)| t == name)
                    .map(|(_, b, _)| b.width)
                    .fold(0.0, f32::max);
                for word in name.split_whitespace() {
                    let need = need(word, BODY);
                    expect(wide + SLACK >= need, || {
                        format!("{at}: {word:?} of {name:?} needs {need}, has {wide}")
                    });
                }
            }
        }
        for width in BESIDE {
            bare.size = Size::new(width, 800.0);
            let _ = bare.update(Message::Go(Page::Tracks));
            Laid::of(&r, &bare).button(s::refresh(), 40.0, &format!("{lang}, no music at {width}"));
        }
    });
    drop((a, bare));
    let _ = std::fs::remove_dir_all(&root);
}
