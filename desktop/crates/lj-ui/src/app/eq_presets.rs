// Copyright (c) 2026 LatentJam Project
// SPDX-License-Identifier: Apache-2.0

// Kotlin: app/EqualizerCustomPresets.kt (EqualizerPresetChooser, saveVerdict, renameVerdict,
// defaultPresetName) over app/CustomEqualizerPresets.kt (lj_backup::eq_presets).

//! The equalizer curves the listener saved under names of their own (the phone's issue #46), on
//! Settings → Sound's Presets card: after the built-in presets, a chip for each saved one; Save
//! keeps the curve that plays now under a name; the saved preset that plays now can be renamed
//! or deleted. They are kept in the window's settings in the phone's stored form
//! ([`crate::settings::Settings::equalizer_presets`]) and travel in a backup as the phone's do.

use iced::widget::operation;
use iced::Task;
use lj_backup::eq_presets::{self, CustomEqualizerPreset, MAX_PRESETS};
use lj_history::kotlin;

use super::extra::{Dialog, DIALOG_FIELD, X};
use super::{App, Message};
use crate::i18n::{fmt, tmpl};
use crate::strings as s;

/// The page's memory of the saved preset chosen or saved last: of two with the same curve, the one
/// shown as playing (`lastName`, EqualizerSettings.kt:68).
#[derive(Default)]
pub struct EqPresets {
    pub last_name: Option<String>,
}

/// The dialogs, as the phone's `PresetDialog`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum EqDialog {
    Save { value: String },
    Rename { name: String, value: String },
    Delete { name: String },
}

#[derive(Debug, Clone)]
pub enum Ep {
    /// A saved preset's chip.
    Apply(usize),
    /// Save (the equalizer must be on), Rename and Delete (the preset playing now).
    AskSave,
    AskRename,
    AskDelete,
    /// The name field.
    Name(String),
    /// The dialog's confirm button, or Enter in its field.
    Confirm,
}

pub fn ep(e: Ep) -> Message {
    Message::X(X::EqPresets(e))
}

/// The name a dialog's field holds, judged (`NameVerdict`): what the confirm button says, a note
/// under the field, and whether it may go.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Verdict {
    pub confirm: &'static str,
    pub note: Option<String>,
    pub error: bool,
    pub allowed: bool,
}

/// The built-in presets' names, in the window's language: a saved name may not read as one
/// (EqualizerCustomPresets.kt:60-61).
fn built_in_names() -> [&'static str; 5] {
    s::preset_names()
}

fn is_built_in_name(built_in: &[&str], clean: &str) -> bool {
    !clean.is_empty()
        && built_in
            .iter()
            .any(|b| kotlin::equals_ignore_case(b, clean))
}

/// `saveVerdict` (EqualizerCustomPresets.kt:161-180).
pub fn save_verdict(saved: &[CustomEqualizerPreset], built_in: &[&str], name: &str) -> Verdict {
    let clean = eq_presets::clean_name(name);
    let replaces = !clean.is_empty() && eq_presets::index_of_name(saved, &clean).is_some();
    // Only a new name is held against the built-in labels: a preset that came with one (a
    // backup, another language) can still be updated in place.
    let built_in_name = !replaces && is_built_in_name(built_in, &clean);
    let full = !replaces && saved.len() >= MAX_PRESETS;
    Verdict {
        confirm: if replaces {
            s::eq_preset_replace()
        } else {
            s::eq_preset_save()
        },
        note: if built_in_name {
            Some(s::eq_preset_name_taken().to_string())
        } else if full {
            Some(fmt(tmpl::eq_preset_full(), &[&MAX_PRESETS]))
        } else if replaces {
            Some(s::eq_preset_replace_note().to_string())
        } else {
            None
        },
        error: full || built_in_name,
        allowed: !clean.is_empty() && !full && !built_in_name,
    }
}

/// `renameVerdict` (EqualizerCustomPresets.kt:185-196).
pub fn rename_verdict(
    saved: &[CustomEqualizerPreset],
    built_in: &[&str],
    index: Option<usize>,
    name: &str,
) -> Verdict {
    let clean = eq_presets::clean_name(name);
    let other = eq_presets::index_of_name(saved, &clean);
    let taken = !clean.is_empty()
        && (other.is_some_and(|o| Some(o) != index) || is_built_in_name(built_in, &clean));
    Verdict {
        confirm: s::rename(),
        note: taken.then(|| s::eq_preset_name_taken().to_string()),
        error: taken,
        allowed: !clean.is_empty() && !taken && index.is_some(),
    }
}

/// `defaultPresetName`: "My preset 1", or the first number no saved preset is named with
/// (EqualizerCustomPresets.kt:198-206).
pub fn default_name(saved: &[CustomEqualizerPreset]) -> String {
    let pattern = tmpl::eq_preset_default_name();
    (saved.len() + 1..=saved.len() + MAX_PRESETS + 1)
        .map(|n| fmt(pattern, &[&n]))
        .find(|name| eq_presets::index_of_name(saved, name).is_none())
        .unwrap_or_default()
}

impl App {
    /// The saved presets, as the settings keep them.
    pub fn saved_eq_presets(&self) -> Vec<CustomEqualizerPreset> {
        eq_presets::decode(&self.settings.equalizer_presets)
    }

    /// The saved preset playing now (`CustomEqualizerPresets.playing`): the equalizer is on, no
    /// built-in preset is chosen (here: the tone is not a built-in one's) and the bands and
    /// bass are the preset's.
    pub fn playing_eq_preset(&self, saved: &[CustomEqualizerPreset]) -> Option<usize> {
        let eq = self.ps.equalizer;
        // A built-in one has no bass of its own: its curve with bass is the listener's.
        let built_in = eq.bass == 0
            && lj_playback::software_equalizer::SoftwareEqualizerSettings::PRESETS
                .contains(&eq.levels);
        eq_presets::playing(
            saved,
            eq.enabled,
            built_in,
            &eq.levels,
            eq.bass,
            self.x.eq_presets.last_name.as_deref(),
        )
    }

    /// What the open dialog's field holds, judged; `None` with no name dialog open.
    pub fn eq_dialog_verdict(&self, d: &EqDialog) -> Option<Verdict> {
        let saved = self.saved_eq_presets();
        let names = built_in_names();
        match d {
            EqDialog::Save { value } => Some(save_verdict(&saved, &names, value)),
            EqDialog::Rename { name, value } => Some(rename_verdict(
                &saved,
                &names,
                eq_presets::index_of_name(&saved, name),
                value,
            )),
            EqDialog::Delete { .. } => None,
        }
    }

    /// What the settings keep is what is shown: the stored text read back (setCustomEqualizerPresets,
    /// AppSettings.android.kt:328-333).
    fn keep_eq_presets(&mut self, presets: &[CustomEqualizerPreset]) -> Task<Message> {
        self.settings.equalizer_presets = eq_presets::encode(presets);
        self.save_settings_or_tell()
    }

    /// The curve and bass of a preset, the equalizer on (`applyCurve`, Equalizer.kt:112-116).
    fn apply_curve(&mut self, levels: &[i32], bass: i32) {
        let mut eq = self.ps.equalizer;
        eq.enabled = true;
        for (i, l) in eq.levels.iter_mut().enumerate() {
            *l = levels.get(i).copied().unwrap_or(0).clamp(-1500, 1500);
        }
        eq.bass = bass.clamp(0, 1000);
        self.ps.equalizer = eq;
        self.send(lj_player::Command::SetEqualizerCurve(eq));
    }

    pub fn update_eq_presets(&mut self, e: Ep) -> Task<Message> {
        let saved = self.saved_eq_presets();
        let playing = self.playing_eq_preset(&saved);
        match e {
            Ep::Apply(i) => {
                if let Some(p) = saved.get(i) {
                    self.x.eq_presets.last_name = Some(p.name.clone());
                    self.apply_curve(&p.levels, p.bass);
                }
                Task::none()
            }
            Ep::AskSave => {
                // A curve that is not heard is not offered for saving.
                if !self.ps.equalizer.enabled {
                    return Task::none();
                }
                // Saving over a preset is offered only for the one playing now.
                let value = playing
                    .and_then(|i| saved.get(i))
                    .map(|p| p.name.clone())
                    .unwrap_or_else(|| default_name(&saved));
                self.open_eq_dialog(EqDialog::Save { value })
            }
            Ep::AskRename => match playing.and_then(|i| saved.get(i)) {
                Some(p) => self.open_eq_dialog(EqDialog::Rename {
                    name: p.name.clone(),
                    value: p.name.clone(),
                }),
                None => Task::none(),
            },
            Ep::AskDelete => {
                if let Some(p) = playing.and_then(|i| saved.get(i)) {
                    self.menu = None;
                    self.x.dialog = Some(Dialog::EqPreset(EqDialog::Delete {
                        name: p.name.clone(),
                    }));
                }
                Task::none()
            }
            Ep::Name(v) => {
                if let Some(Dialog::EqPreset(
                    EqDialog::Save { value } | EqDialog::Rename { value, .. },
                )) = &mut self.x.dialog
                {
                    *value = v;
                }
                Task::none()
            }
            Ep::Confirm => {
                let Some(Dialog::EqPreset(d)) = &self.x.dialog else {
                    return Task::none();
                };
                let d = d.clone();
                if self.eq_dialog_verdict(&d).is_some_and(|v| !v.allowed) {
                    return Task::none();
                }
                self.x.dialog = None;
                let mut kept = Task::none();
                match d {
                    EqDialog::Save { value } => {
                        let eq = self.ps.equalizer;
                        if let Some(updated) =
                            eq_presets::saved(&saved, &value, &eq.levels, eq.bass)
                        {
                            kept = self.keep_eq_presets(&updated);
                            self.x.eq_presets.last_name = Some(eq_presets::clean_name(&value));
                            // The same sound, now as the saved preset.
                            let (levels, bass) = (eq.levels, eq.bass);
                            self.apply_curve(&levels, bass);
                        }
                    }
                    EqDialog::Rename { name, value } => {
                        if let Some(updated) = eq_presets::index_of_name(&saved, &name)
                            .and_then(|i| eq_presets::renamed(&saved, i, &value))
                        {
                            kept = self.keep_eq_presets(&updated);
                            if self
                                .x
                                .eq_presets
                                .last_name
                                .as_deref()
                                .is_some_and(|l| kotlin::equals_ignore_case(l, &name))
                            {
                                self.x.eq_presets.last_name = Some(eq_presets::clean_name(&value));
                            }
                        }
                    }
                    EqDialog::Delete { name } => {
                        if let Some(i) = eq_presets::index_of_name(&saved, &name) {
                            kept = self.keep_eq_presets(&eq_presets::removed(&saved, i));
                        }
                        if self
                            .x
                            .eq_presets
                            .last_name
                            .as_deref()
                            .is_some_and(|l| kotlin::equals_ignore_case(l, &name))
                        {
                            self.x.eq_presets.last_name = None;
                        }
                    }
                }
                kept
            }
        }
    }

    fn open_eq_dialog(&mut self, d: EqDialog) -> Task<Message> {
        self.menu = None;
        self.x.dialog = Some(Dialog::EqPreset(d));
        Task::batch([
            operation::focus(DIALOG_FIELD),
            operation::select_all(DIALOG_FIELD),
        ])
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn preset(name: &str) -> CustomEqualizerPreset {
        CustomEqualizerPreset::new(name, vec![0; 10], 0)
    }

    #[test]
    fn a_save_is_judged_as_the_phone_judges_it() {
        let built_in = ["Flat", "Bass"];
        let saved = vec![preset("IEM")];
        let new = save_verdict(&saved, &built_in, "Buds");
        assert!(new.allowed && !new.error && new.note.is_none());
        assert_eq!(new.confirm, s::eq_preset_save());
        let replace = save_verdict(&saved, &built_in, " iem ");
        assert!(replace.allowed && !replace.error);
        assert_eq!(replace.confirm, s::eq_preset_replace());
        assert_eq!(replace.note.as_deref(), Some(s::eq_preset_replace_note()));
        let taken = save_verdict(&saved, &built_in, "bass");
        assert!(!taken.allowed && taken.error);
        assert!(!save_verdict(&saved, &built_in, " \u{200B} ").allowed);
        // A built-in name that came with a backup can still be updated in place.
        let with_flat = vec![preset("Flat")];
        assert!(save_verdict(&with_flat, &built_in, "flat").allowed);
        let full: Vec<_> = (0..MAX_PRESETS).map(|i| preset(&format!("P{i}"))).collect();
        let over = save_verdict(&full, &built_in, "New");
        assert!(!over.allowed && over.error);
        assert_eq!(
            over.note,
            Some(fmt(tmpl::eq_preset_full(), &[&MAX_PRESETS]))
        );
        assert!(save_verdict(&full, &built_in, "P3").allowed);
    }

    /// The name is saved, and goes to the phone with a backup: it holds none of the unseen marks
    /// that a line of the window gets in a right-to-left language.
    #[test]
    fn a_suggested_name_has_no_direction_marks() {
        for l in [crate::i18n::Lang::Ar, crate::i18n::Lang::He] {
            crate::i18n::set(l);
            let name = default_name(&[]);
            crate::i18n::set(crate::i18n::Lang::En);
            let mark = |c| matches!(c, '\u{200e}' | '\u{200f}' | '\u{2066}'..='\u{2069}');
            assert!(!name.contains(mark), "{name:?}");
        }
    }

    #[test]
    fn a_rename_and_the_suggested_name_follow_the_phone() {
        let built_in = ["Flat"];
        let saved = vec![preset("A"), preset("B")];
        assert!(rename_verdict(&saved, &built_in, Some(0), "a").allowed);
        assert!(!rename_verdict(&saved, &built_in, Some(0), "b").allowed);
        assert!(!rename_verdict(&saved, &built_in, Some(0), "FLAT").allowed);
        assert!(!rename_verdict(&saved, &built_in, None, "C").allowed);
        let first = default_name(&[]);
        assert_eq!(first, fmt(tmpl::eq_preset_default_name(), &[&1]));
        // The first free number after the count.
        let taken = vec![preset(&fmt(tmpl::eq_preset_default_name(), &[&2]))];
        assert_eq!(
            default_name(&taken),
            fmt(tmpl::eq_preset_default_name(), &[&3])
        );
    }
}
