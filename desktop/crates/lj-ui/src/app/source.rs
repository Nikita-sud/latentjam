// Copyright (c) 2026 LatentJam Project
// SPDX-License-Identifier: Apache-2.0

//! Where a queue is started from (QueueSource.kt): the page in front as the player and the
//! history name it, the words of "Playing from", and the way back.

use iced::Task;
use lj_library::auto_playlists::AutoPlaylistKind;
use lj_library::folder_tree::{FolderNode, FolderTree};
use lj_player::{QueueSource, QueueSourceKind};

use super::extra::{auto_name, PlRef};
use super::{App, Message, Page, Panel};
use crate::strings as s;

impl App {
    /// What "Playing from" names: the source's own name (a playlist's as it is called now), else
    /// its place's (`fallbackLabelRes`); empty when that is not known.
    pub fn playing_from(&self) -> String {
        let Some(source) = &self.ps.source else {
            return String::new();
        };
        if source.kind == QueueSourceKind::Collection {
            let id = source.reference.as_deref();
            if let Some(list) = id.and_then(|id| self.x.stores.playlist(id)) {
                return list.name.clone();
            }
        }
        match (&source.name, source.kind) {
            (Some(name), _) => name.clone(),
            (None, QueueSourceKind::Tracks) => s::tab_tracks().to_string(),
            (None, QueueSourceKind::Map) => s::tab_map().to_string(),
            (None, QueueSourceKind::ForYou) => s::tab_for_you().to_string(),
            (None, _) => String::new(),
        }
    }

    /// "Playing from" clicked: its page, or the queue when the place cannot be found again
    /// (`openQueueSource`, App.kt).
    pub(super) fn open_source(&mut self) -> Task<Message> {
        let Some(source) = self.ps.source.clone() else {
            return Task::none();
        };
        if let Some(page) = self.page_of_source(&source) {
            return match source.name.clone().filter(|_| page == Page::Search) {
                Some(query) => self.update(Message::SearchInput(query)),
                None => self.go(page),
            };
        }
        // Wide, the big player shows the queue beside it unless the lyrics are there.
        if self.big && self.frame().mode != crate::ui::layout::Mode::Narrow {
            self.panel = None;
            return Task::none();
        }
        self.big = false;
        self.panel = Some(Panel::Queue);
        self.reveal_playing_in_queue()
    }

    /// The page `source` names, when it is still there: found by its identity, however an earlier
    /// version or another spelling wrote it, never by a like name (`resolveGroup`).
    fn page_of_source(&self, source: &QueueSource) -> Option<Page> {
        let tab = |page: Page| self.sidebar_pages().contains(&page).then_some(page);
        let catalog = &self.lib.catalog;
        match source.kind {
            QueueSourceKind::Tracks => return tab(Page::Tracks),
            QueueSourceKind::Map => return tab(Page::Map),
            QueueSourceKind::ForYou => return tab(Page::ForYou),
            QueueSourceKind::Search => return Some(Page::Search),
            QueueSourceKind::Collection => {
                let id = source.reference.as_ref()?;
                self.x.stores.playlist(id)?;
                return Some(Page::Playlist(PlRef::User(id.clone())));
            }
            QueueSourceKind::LibraryGroup => {}
        }
        let (group, key) = source.reference.as_deref()?.split_once(':')?;
        let named = |name: &Option<String>| name.as_deref().unwrap_or("") == key;
        match group {
            "album" => {
                (catalog.album_by_key(key)).map(|i| Page::Album(catalog.albums[i].key.clone()))
            }
            "artist" => (catalog.artists.iter().position(|a| named(&a.name)))
                .or_else(|| self.lib.artist_named(key))
                .map(|i| Page::Artist(self.lib.artist_tag(i))),
            "genre" => (catalog.genres.iter().position(|g| named(&g.name)))
                .or_else(|| self.lib.genre_at(Some(key)))
                .map(|i| Page::Genre(self.lib.genre_tag(i))),
            "auto" => AutoPlaylistKind::ALL
                .into_iter()
                .find(|kind| kind.name() == key)
                .map(|kind| Page::Playlist(PlRef::Auto(kind))),
            "foldertree" => {
                FolderTree::holds_folder(&self.lib.tracks, key).then(|| Page::Folder(key.into()))
            }
            "foldertracks" => {
                FolderTree::holds_tracks_in(&self.lib.tracks, key).then(|| Page::Folder(key.into()))
            }
            _ => None,
        }
    }

    /// The page in front as the source of a queue started on it (`CollectionSelection.queueSource`
    /// and the pages' own).
    pub(super) fn page_source(&self) -> Option<QueueSource> {
        self.source_of_page(&self.page)
    }

    /// `page` as the source; one that is not in front must be an album's, an artist's or a
    /// genre's.
    pub(super) fn source_of_page(&self, page: &Page) -> Option<QueueSource> {
        let catalog = &self.lib.catalog;
        Some(match page {
            // Every album, one after the other: a list of no lasting identity.
            Page::Albums => QueueSource::named(QueueSourceKind::Collection, s::tab_albums()),
            Page::Search => {
                let query = self.answered_search();
                QueueSource {
                    name: (!query.is_empty()).then_some(query),
                    ..QueueSource::of(QueueSourceKind::Search)
                }
            }
            Page::Album(key) => {
                let album = &catalog.albums[*self.lib.album_index.get(key)?];
                QueueSource::album(key, album.title.as_deref().unwrap_or(s::unknown_album()))
            }
            Page::Artist(tag) => {
                let i = self.lib.artist_at(tag.as_deref())?;
                let tag = catalog.artists[i].name.as_deref();
                QueueSource::artist(tag, tag.unwrap_or(s::unknown_artist()))
            }
            Page::Genre(tag) => {
                let i = self.lib.genre_at(tag.as_deref())?;
                let tag = catalog.genres[i].name.as_deref();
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

    /// The folder `key`, or the one in front, as `folder_songs` takes it: with all below it, or
    /// a row of the flat list with its own songs only.
    pub(super) fn folder_source(&mut self, key: Option<&str>) -> Option<QueueSource> {
        let folder = match key {
            Some(key) => self.tree().node(key).cloned(),
            None => self.x.folder.clone(),
        }?;
        let own = key.is_some() && self.settings.folders_as_list && self.page == Page::Folders;
        let name = folder_name(&folder);
        Some(match own {
            true => QueueSource::folder_tracks(&folder.key, name),
            false => QueueSource::folder_tree(&folder.key, name),
        })
    }
}

fn folder_name(folder: &FolderNode) -> &str {
    match folder.name() {
        "" => s::tab_folders(),
        name => name,
    }
}
