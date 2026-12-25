// Copyright (c) 2026 LatentJam Project
// SPDX-License-Identifier: Apache-2.0

//! Settings → Sound's saved equalizer presets in the real window, over a synthetic library and
//! an empty data folder, at the pinned clock: Save keeps the curve under a name, the chip plays
//! it again, Rename and Delete act on the one playing, and a backup carries the list. Nothing
//! plays.

use std::sync::Arc;

use iced::{Point, Rectangle, Size};

use super::sound_shots::{click, deps, renderer, scratch, texts, tracks, wait_for_player};
use crate::app::eq_presets::{Ep, EqDialog};
use crate::app::extra::{Dialog, Section, X};
use crate::app::library::Lib;
use crate::app::{App, Message, Page};
use crate::strings as s;

fn at(r: &iced::Renderer, a: &App, words: &str) -> Option<Rectangle> {
    texts(r, a)
        .into_iter()
        .rfind(|(t, _)| t == words)
        .map(|(_, b)| b)
}

/// Clicks the last text reading `words` and hands the window what it sent.
fn press(r: &iced::Renderer, a: &mut App, words: &str) -> Vec<Message> {
    let b = at(r, a, words).unwrap_or_else(|| panic!("{words:?} not shown"));
    let messages = click(r, a, Point::new(b.center_x(), b.center_y()));
    for m in messages.clone() {
        let _ = a.update(m);
    }
    messages
}

#[test]
fn a_curve_is_saved_played_renamed_deleted_and_backed_up() {
    let root = scratch("eq-presets");
    let r = renderer();
    let (mut a, _) = App::boot(deps(&root));
    a.set_clock(super::smart_shots::stand_clock());
    let lib = Lib::build(Arc::from(tracks()));
    let _ = a.update(Message::LibraryReady(a.scan_generation, Arc::new(lib)));
    a.size = Size::new(1280.0, 2600.0);
    let _ = a.update(Message::Go(Page::Settings));
    let _ = a.update(Message::X(X::Section(Section::Sound)));

    // Off, nothing is offered for saving.
    assert!(!a.ps.equalizer.enabled);
    assert!(press(&r, &mut a, s::eq_preset_save()).is_empty());

    // A curve of its own: bands 0 and 9 moved (the equalizer comes on), some bass.
    let _ = a.update(Message::X(X::EqBand(0, 300)));
    let _ = a.update(Message::X(X::EqBand(9, -450)));
    let _ = a.update(Message::X(X::EqBass(250)));
    let curve = a.ps.equalizer;
    assert!(curve.enabled);

    let sent = press(&r, &mut a, s::eq_preset_save());
    assert!(
        matches!(sent.as_slice(), [Message::X(X::EqPresets(Ep::AskSave))]),
        "{sent:?}"
    );
    let default = crate::i18n::fmt(crate::i18n::tmpl::eq_preset_default_name(), &[&1]);
    assert_eq!(
        a.x.dialog.as_ref().and_then(|d| match d {
            Dialog::EqPreset(EqDialog::Save { value }) => Some(value.clone()),
            _ => None,
        }),
        Some(default)
    );
    assert!(at(&r, &a, s::eq_preset_save_title()).is_some());
    // A built-in preset's name may not be taken: the note says so.
    let _ = a.update(Message::X(X::EqPresets(Ep::Name(
        s::preset_bass().to_lowercase(),
    ))));
    assert!(at(&r, &a, s::eq_preset_name_taken()).is_some());
    let _ = a.update(Message::X(X::EqPresets(Ep::Confirm)));
    assert!(a.x.dialog.is_some(), "a taken name went through");
    let _ = a.update(Message::X(X::EqPresets(Ep::Name("  IEM \t one ".into()))));
    let _ = a.update(Message::X(X::Submit));
    assert!(a.x.dialog.is_none());
    let saved = a.saved_eq_presets();
    assert_eq!(saved.len(), 1);
    assert_eq!(saved[0].name, "IEM one");
    assert_eq!(saved[0].levels, curve.levels.to_vec());
    assert_eq!(saved[0].bass, 250);
    // It plays now: its chip is chosen, and Rename and Delete are offered.
    assert_eq!(a.playing_eq_preset(&saved), Some(0));
    assert!(at(&r, &a, s::rename()).is_some() && at(&r, &a, s::delete()).is_some());

    // A built-in preset: the saved one is no longer playing; its chip brings the curve back.
    let _ = a.update(Message::X(X::EqPreset(1)));
    assert_eq!(a.playing_eq_preset(&saved), None);
    assert_eq!(
        a.ps.equalizer.bass, 0,
        "a built-in preset is the whole tone"
    );
    assert!(at(&r, &a, s::rename()).is_none());
    let sent = press(&r, &mut a, "IEM one");
    assert!(
        matches!(sent.as_slice(), [Message::X(X::EqPresets(Ep::Apply(0)))]),
        "{sent:?}"
    );
    assert_eq!(a.ps.equalizer.levels, curve.levels);
    assert_eq!(a.ps.equalizer.bass, 250);
    wait_for_player(&a, "the saved curve", |p| {
        p.equalizer.levels == curve.levels
    });

    // Rename.
    press(&r, &mut a, s::rename());
    let _ = a.update(Message::X(X::EqPresets(Ep::Name("Buds".into()))));
    let _ = a.update(Message::X(X::EqPresets(Ep::Confirm)));
    assert_eq!(a.saved_eq_presets()[0].name, "Buds");

    // A backup carries the list in the phone's form; a restore that replaces takes the file's.
    let backup = a.backup_settings();
    assert_eq!(backup.custom_equalizer_presets, a.saved_eq_presets());
    // The settings file keeps the phone's stored text.
    assert_eq!(
        a.settings.equalizer_presets,
        lj_backup::eq_presets::encode(&a.saved_eq_presets())
    );

    // Delete asks first; the sound playing does not change.
    press(&r, &mut a, s::delete());
    assert!(matches!(
        a.x.dialog,
        Some(Dialog::EqPreset(EqDialog::Delete { .. }))
    ));
    assert!(at(&r, &a, s::eq_preset_delete_body()).is_some());
    let _ = a.update(Message::X(X::EqPresets(Ep::Confirm)));
    assert!(a.saved_eq_presets().is_empty());
    assert_eq!(a.ps.equalizer.levels, curve.levels);
    drop(a);
    let _ = std::fs::remove_dir_all(&root);
}

/// The settings cannot be written: the preset is not taken for saved without a word.
#[test]
fn a_preset_that_is_not_saved_says_so() {
    let root = scratch("eq-not-saved");
    let (mut a, _) = App::boot(deps(&root));
    let _ = a.update(Message::X(X::EqBand(0, 300)));
    assert!(crate::settings::Settings::wait_saved(&root.join("data")));
    let file = crate::settings::path(&root.join("data"));
    let _ = std::fs::remove_file(&file);
    std::fs::create_dir_all(file.join("busy")).unwrap();
    let _ = a.update(Message::X(X::EqPresets(Ep::AskSave)));
    let _ = a.update(Message::X(X::EqPresets(Ep::Name("Mine".into()))));
    let task = a.update(Message::X(X::EqPresets(Ep::Confirm)));
    for m in super::transfer_shots::finish(task) {
        let _ = a.update(m);
    }
    let told = a.x.snack.as_ref().map(|snack| snack.text.as_str());
    assert_eq!(told, Some(s::manage_failed()));
    drop(a);
    let _ = std::fs::remove_dir_all(&root);
}
