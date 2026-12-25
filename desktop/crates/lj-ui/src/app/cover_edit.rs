// Copyright (c) 2026 LatentJam Project
// SPDX-License-Identifier: Apache-2.0

//! Changing covers: the Edit tags forms' cover row (TrackInfoSheet.kt, BulkTagEditorSheet.kt,
//! TagEditorFields.kt `CoverEditRow`) and a playlist's own cover (App.kt `changePlaylistCover`,
//! `resetPlaylistCover`). Pictures are made ready by [`super::coverpick`]; a track's new cover is
//! written with the form's other fields by the tag writer's journalled save (`tagform::save_and_tell`),
//! after which the library scan reads the changed files again and every view's thumbnails follow
//! (they are keyed by the file's size and time).

use std::path::{Path, PathBuf};
use std::sync::Arc;

use iced::Task;

use super::coverpick::{self, PLAYLIST_RULE, TAG_RULE};
use super::extra::{run_blocking, Dialog, X};
use super::playlist_edits::Edit;
use super::tagform::{CoverChoice, CoverField, PickedCover};
use super::{App, Message};
use crate::covers::FileKey;
use crate::strings as s;
use crate::ui::menu::{Entry, Item as MenuItem};

/// The editors' preview: the size of the single editor's head picture.
pub const PREVIEW: (f32, f32) = (72.0, 10.0);

#[derive(Clone, Debug)]
pub enum Ce {
    /// The form's "Replace": the system's chooser for a picture.
    Pick,
    /// What the chooser gave, for the dialog of that generation.
    Chosen(u64, Option<PathBuf>),
    /// The picture made ready, or `None` when it is not a JPEG or PNG that can be read.
    Ready(u64, Option<Arc<PickedCover>>),
    Remove,
    Keep,
    /// A playlist's "Change cover".
    PlaylistPick(String),
    PlaylistChosen(String, Option<PathBuf>),
    /// The stored cover's reference, or `None` when the picture could not be stored.
    PlaylistStored(String, Option<String>),
    /// "Use automatic cover".
    PlaylistReset(String),
}

/// A playlist cover is being picked or stored: one at a time (App.kt `coverSaveInProgress`).
#[derive(Debug, Default)]
pub struct CoverState {
    pub busy: bool,
}

fn ce(m: Ce) -> Message {
    Message::X(X::Cover(m))
}

impl App {
    /// The open editor's cover row, while it can be changed.
    fn cover_field(&mut self) -> Option<&mut CoverField> {
        match &mut self.x.dialog {
            Some(Dialog::Tags {
                form: Some(f),
                saving: false,
                ..
            }) if f.refused.is_none() => Some(&mut f.cover),
            Some(Dialog::Bulk {
                form: Some(f),
                saving: false,
                ..
            }) => Some(&mut f.cover),
            _ => None,
        }
    }

    fn cover_error(&mut self, words: Option<String>) {
        if let Some(error) = self.dialog_error() {
            *error = words;
        }
    }

    /// The line for errors of the open tag editor, one song's or several songs'.
    pub(super) fn dialog_error(&mut self) -> Option<&mut Option<String>> {
        match &mut self.x.dialog {
            Some(Dialog::Tags { error, .. } | Dialog::Bulk { error, .. }) => Some(error),
            _ => None,
        }
    }

    /// The generation of the open dialog: an answer for another one is dropped.
    #[cfg(test)]
    pub(crate) fn dialog_generation(&self) -> u64 {
        self.x.dialog_for
    }

    pub(super) fn update_cover(&mut self, m: Ce) -> Task<Message> {
        match m {
            Ce::Pick => {
                let g = self.x.dialog_for;
                let Some(field) = self.cover_field() else {
                    return Task::none();
                };
                if field.picking {
                    return Task::none();
                }
                field.picking = true;
                super::chooser::ask(
                    lj_platform::pick_file(
                        s::info_cover(),
                        s::image_files(),
                        &coverpick::EXTENSIONS,
                    ),
                    move |p| ce(Ce::Chosen(g, p)),
                )
            }
            Ce::Chosen(g, path) => {
                if g != self.x.dialog_for {
                    return Task::none();
                }
                let Some(path) = path else {
                    if let Some(f) = self.cover_field() {
                        f.picking = false;
                    }
                    return Task::none();
                };
                let t = self.thumb_key(FileKey(0), PREVIEW.0, PREVIEW.1);
                run_blocking(
                    move || {
                        coverpick::prepare_file(&path, &TAG_RULE).map(|c| {
                            let px = u32::from(t.px);
                            let preview = coverpick::preview(&c.bytes, px, f32::from(t.radius))
                                .map(|rgba| iced::widget::image::Handle::from_rgba(px, px, rgba));
                            Arc::new(PickedCover {
                                bytes: c.bytes,
                                mime: c.mime,
                                preview,
                            })
                        })
                    },
                    move |r| ce(Ce::Ready(g, r)),
                )
            }
            Ce::Ready(g, picked) => {
                if g != self.x.dialog_for {
                    return Task::none();
                }
                let Some(f) = self.cover_field() else {
                    return Task::none();
                };
                f.picking = false;
                let failed = picked.is_none();
                if let Some(c) = picked {
                    f.choice = CoverChoice::Replace(c);
                }
                self.cover_error(failed.then(|| s::tag_bad_image().to_string()));
                Task::none()
            }
            Ce::Remove => {
                if let Some(f) = self.cover_field().filter(|f| f.can_remove && !f.picking) {
                    f.choice = CoverChoice::Remove;
                }
                Task::none()
            }
            Ce::Keep => {
                if let Some(f) = self.cover_field().filter(|f| !f.picking) {
                    f.choice = CoverChoice::Keep;
                }
                Task::none()
            }
            Ce::PlaylistPick(id) => {
                self.menu = None;
                if self.x.cover_edit.busy || self.x.stores.playlist(&id).is_none() {
                    return Task::none();
                }
                self.x.cover_edit.busy = true;
                super::chooser::ask(
                    lj_platform::pick_file(
                        s::change_cover(),
                        s::image_files(),
                        &coverpick::EXTENSIONS,
                    ),
                    move |p| ce(Ce::PlaylistChosen(id.clone(), p)),
                )
            }
            Ce::PlaylistChosen(id, path) => {
                let Some(path) = path else {
                    self.x.cover_edit.busy = false;
                    return Task::none();
                };
                let data = self.deps.dirs.data.clone();
                run_blocking(
                    move || store_picked(&data, &path),
                    move |r| ce(Ce::PlaylistStored(id.clone(), r)),
                )
            }
            Ce::PlaylistStored(id, reference) => {
                self.x.cover_edit.busy = false;
                match reference {
                    Some(r) => self.set_playlist_cover(&id, Some(r)),
                    None => self.tell_result(s::playlist_cover_error().to_string()),
                }
            }
            Ce::PlaylistReset(id) => {
                self.menu = None;
                let custom = self
                    .x
                    .stores
                    .playlist(&id)
                    .is_some_and(|p| p.custom_artwork_ref.is_some());
                if self.x.cover_edit.busy || !custom {
                    return Task::none();
                }
                self.set_playlist_cover(&id, None)
            }
        }
    }

    /// Gives the playlist another cover, or its automatic one again (App.kt `savePlaylistCover`).
    fn set_playlist_cover(&mut self, id: &str, reference: Option<String>) -> Task<Message> {
        match self.x.stores.set_playlist_artwork(id, reference.as_deref()) {
            Ok(true) => Task::none(),
            Ok(false) => {
                self.discard_unused_cover(reference.as_deref());
                Task::none()
            }
            Err(e) => {
                eprintln!("[ui] playlist cover not saved: {e}");
                self.discard_unused_cover(reference.as_deref());
                self.tell_result(s::playlist_cover_error().to_string())
            }
        }
    }

    /// The playlist's cover was saved: the picture it named before is let go of; one that was
    /// not saved is let go of instead.
    pub(super) fn playlist_cover_written(&self, edit: &Edit, saved: bool) {
        if let Edit::Artwork {
            reference,
            previous,
            ..
        } = edit
        {
            let unused = if saved { previous } else { reference };
            self.discard_unused_cover(unused.as_deref());
        }
    }

    /// Deletes a stored cover no playlist names (`discardUnusedPlaylistCover`). One that a
    /// deleted playlist named stays for its Undo, and the next start's sweep takes it a day on.
    fn discard_unused_cover(&self, reference: Option<&str>) {
        let Some(r) = reference else {
            return;
        };
        if self
            .x
            .stores
            .playlist_list
            .iter()
            .all(|p| p.custom_artwork_ref.as_deref() != Some(r))
        {
            coverpick::delete_playlist_cover(&self.deps.dirs.data, r);
        }
    }

    /// A playlist page's cover items: "Change cover", and "Use automatic cover" when it has one
    /// of its own.
    pub(super) fn playlist_cover_items(&self, id: &str) -> Vec<Entry<super::Act>> {
        let free = !self.x.cover_edit.busy;
        let mut v: Vec<Entry<super::Act>> = vec![MenuItem::new(
            s::change_cover(),
            crate::ui::icons::Icon::Album,
            free.then(|| super::Act::X(X::Cover(Ce::PlaylistPick(id.to_string())))),
        )
        .into()];
        if self
            .x
            .stores
            .playlist(id)
            .is_some_and(|p| p.custom_artwork_ref.is_some())
        {
            v.push(
                MenuItem::new(
                    s::reset_playlist_cover(),
                    crate::ui::icons::Icon::Album,
                    free.then(|| super::Act::X(X::Cover(Ce::PlaylistReset(id.to_string())))),
                )
                .into(),
            );
        }
        v
    }

    /// A picture file's thumbnail (a playlist's own cover), asking for it when it is not ready.
    /// A stored cover never changes under its name, so its path alone keys it.
    pub fn picture_thumb(
        &self,
        path: &Path,
        (side, radius): (f32, f32),
    ) -> Option<iced::widget::image::Handle> {
        let key = FileKey::of(path, 0, 0);
        if self.has_no_picture(key) {
            return None;
        }
        let t = self.thumb_key(key, side, radius);
        if let Some(h) = self.memory.peek(&t) {
            return Some(h.clone());
        }
        self.covers.request_picture(t, path);
        self.memory.nearest(&t).cloned()
    }

    /// A playlist's picture: its own cover, else its first track's (App.kt `playlistCoverUri(...)
    /// ?: tracks.firstNotNullOfOrNull { it.artworkUri }`).
    pub fn playlist_picture(
        &self,
        id: &str,
        songs: &[usize],
        look: (f32, f32),
    ) -> Option<iced::widget::image::Handle> {
        let own = self.x.stores.playlist(id).and_then(|p| {
            coverpick::playlist_cover_path(&self.deps.dirs.data, p.custom_artwork_ref.as_deref())
        });
        match own {
            Some(path) => self.picture_thumb(&path, look),
            None => self
                .first_with_picture(songs.iter().copied())
                .and_then(|i| self.thumb_or_next(i, look)),
        }
    }

    /// The first of `songs` that may have a picture: the phone's `firstNotNullOfOrNull {
    /// it.artworkUri }` (PlaylistsTab.kt:375, :444). The phone knows every track's artwork from
    /// the system's library; the desktop knows a file has none only once the cover workers have
    /// read it, so the walk passes over the tracks known to have none and stops at the first
    /// one not known to: its picture is asked for ([`App::thumb_or_next`]), and should it have
    /// none the next frame goes one further. Nothing is read ahead of need.
    ///
    /// At most [`PICTURE_WALK`] tracks from the top: past that a playlist of songs without
    /// pictures would have its files read one after another for a picture it does not have.
    pub fn first_with_picture(&self, songs: impl IntoIterator<Item = usize>) -> Option<usize> {
        songs.into_iter().take(PICTURE_WALK).find(|&i| {
            self.lib
                .songs
                .get(i)
                .is_some_and(|s| !self.has_no_picture(s.key))
        })
    }
}

impl App {
    /// The song whose picture a group shows: its first that has one (LibraryCatalog.kt:112).
    pub fn first_pictured(&self, tracks: &[lj_library::Track]) -> Option<usize> {
        self.first_with_picture(tracks.iter().filter_map(|t| self.lib.index_of(t)))
    }
}

/// How far down a playlist [`App::first_with_picture`] looks. The phone has no such number (it
/// reads no files for this); 32 is the desktop's own: the tags of 32 files are read in well
/// under a second, once, since the cover workers keep what they found, and a playlist whose
/// first 32 songs all lack a picture shows the placeholder rather than having every file read.
pub const PICTURE_WALK: usize = 32;

/// The picked file made into a playlist cover and stored; its reference.
fn store_picked(data: &Path, path: &Path) -> Option<String> {
    let cover = coverpick::prepare_file(path, &PLAYLIST_RULE)?;
    match coverpick::store_playlist_cover(data, &cover) {
        Ok(r) => Some(r),
        Err(e) => {
            eprintln!("[ui] playlist cover not stored: {e}");
            None
        }
    }
}
