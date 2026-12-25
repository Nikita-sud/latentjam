// Copyright (c) 2026 LatentJam Project
// SPDX-License-Identifier: Apache-2.0

//! The window's words and controls keep their room, laid out in every language: a line is as wide
//! as its words or wrapped, no button is squeezed. The widths come from the fonts at hand, so
//! only how the parts lie to each other is checked.

use std::sync::Arc;

use iced::advanced::layout::{Layout, Limits};
use iced::advanced::widget::{Id, Operation, Tree};
use iced::{Rectangle, Size};

use super::sound_shots::{deps, renderer, scratch, tracks};
use crate::app::extra::{BulkScope, Dialog};
use crate::app::library::Lib;
use crate::app::tagform::{BulkForm, TagForm};
use crate::app::{App, Message};
use crate::i18n::Lang;
use crate::strings as s;
use crate::theme::{Type, MEDIUM};
use crate::ui::widgets::clip::width_of;

/// A button's words.
const BUTTON: Type = Type::new(13.0, 18.0, MEDIUM);

/// Widths are measured to a fraction of a pixel, boxes are not always.
const SLACK: f32 = 1.5;

/// Every text of the window with its box, and the boxes around it, the innermost last.
#[derive(Default)]
struct Laid {
    texts: Vec<(String, Rectangle, Vec<Rectangle>)>,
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

    /// The button that says `words`, `height` high and wide enough for them.
    fn button(&self, words: &str, height: f32, at: &str) -> Rectangle {
        // A button holds a box that holds the row of its icon and words.
        let found = (self.texts.iter().rev()).find(|(t, ..)| t == words);
        let (_, text, around) = found.unwrap_or_else(|| panic!("{at}: no button {words:?}"));
        let button = around[around.len() - 3];
        assert!(
            button.height >= height - 0.1,
            "{at}: {words:?} is squeezed to {button:?}"
        );
        let need = width_of(words, BUTTON);
        assert!(
            text.width + SLACK >= need,
            "{at}: {words:?} needs {need}, has {text:?}"
        );
        button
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

/// Runs `check` in every language.
fn every_language(a: &mut App, mut check: impl FnMut(&mut App, &str)) {
    for l in Lang::ALL {
        let _ = a.update(Message::SetLanguage(Some(l)));
        crate::fonts::install(l, &[]);
        check(a, l.code());
    }
    let _ = a.update(Message::SetLanguage(Some(Lang::En)));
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
