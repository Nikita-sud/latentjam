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
use crate::app::{App, Message, Page, Panel};
use crate::i18n::Lang;
use crate::strings as s;
use crate::theme::{Type, BODY, CAPTION, MEDIUM, PAGE_TITLE, SECONDARY, SEMIBOLD};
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
