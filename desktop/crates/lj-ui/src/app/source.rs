// Copyright (c) 2026 LatentJam Project
// SPDX-License-Identifier: Apache-2.0

//! Where a queue is started from (QueueSource.kt): the page in front as the player and the
//! history name it, and the words of "Playing from".

use lj_player::{QueueSource, QueueSourceKind};

use super::extra::{auto_name, PlRef};
use super::{App, Page};
use crate::strings as s;

/// The words for `source`: its own name, else its place's (`fallbackLabelRes`); empty for one with
/// nothing honest to show.
pub fn label(source: &QueueSource) -> String {
    match (&source.name, source.kind) {
        (Some(name), _) => name.clone(),
        (None, QueueSourceKind::Tracks) => s::tab_tracks().to_string(),
        (None, QueueSourceKind::Map) => s::tab_map().to_string(),
        (None, QueueSourceKind::ForYou) => s::tab_for_you().to_string(),
        (None, _) => String::new(),
    }
}

impl App {
    /// The page in front as the source of a queue started on it (`CollectionSelection.queueSource`
    /// and the pages' own).
    pub(super) fn page_source(&self) -> Option<QueueSource> {
        let catalog = &self.lib.catalog;
        Some(match &self.page {
            // Every album, one after the other: a list of no lasting identity.
            Page::Albums => QueueSource::named(QueueSourceKind::Collection, s::tab_albums()),
            Page::Search => {
                let query = self.trimmed_search();
                QueueSource {
                    name: (!query.is_empty()).then_some(query),
                    ..QueueSource::of(QueueSourceKind::Search)
                }
            }
            Page::Album(key) => {
                let album = &catalog.albums[*self.lib.album_index.get(key)?];
                QueueSource::album(key, album.title.as_deref().unwrap_or(s::unknown_album()))
            }
            Page::Artist(i) => {
                let tag = catalog.artists.get(*i)?.name.as_deref();
                QueueSource::artist(tag, tag.unwrap_or(s::unknown_artist()))
            }
            Page::Genre(i) => {
                let tag = catalog.genres.get(*i)?.name.as_deref();
                QueueSource::genre(tag, tag.unwrap_or(s::unknown_genre()))
            }
            Page::Playlist(PlRef::User(id)) => {
                QueueSource::playlist(id, self.x.stores.playlist(id)?.name.clone())
            }
            Page::Playlist(PlRef::Auto(kind)) => QueueSource::auto(kind.name(), auto_name(*kind)),
            Page::ForYou => QueueSource::of(QueueSourceKind::ForYou),
            // A mix or a region opened as a list: named, with no identity to find it by later.
            Page::Mix(_) => match &self.fy.mix {
                Some((_, title, _)) => QueueSource::named(QueueSourceKind::Collection, title),
                None => return None,
            },
            Page::Map => QueueSource::of(QueueSourceKind::Map),
            Page::Folders | Page::Folder(_) => {
                let folder = self.x.folder.as_ref()?;
                QueueSource::folder_tracks(&folder.key, folder_name(folder))
            }
            _ => QueueSource::of(QueueSourceKind::Tracks),
        })
    }

    /// The folder in front with all below it, as its Play, Shuffle and SMART take it.
    pub(super) fn folder_tree_source(&self) -> Option<QueueSource> {
        let folder = self.x.folder.as_ref()?;
        Some(QueueSource::folder_tree(&folder.key, folder_name(folder)))
    }
}

fn folder_name(folder: &lj_library::folder_tree::FolderNode) -> &str {
    match folder.name() {
        "" => s::tab_folders(),
        name => name,
    }
}
