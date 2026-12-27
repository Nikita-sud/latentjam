// Copyright (c) 2026 LatentJam Project
// SPDX-License-Identifier: Apache-2.0

//! The menus of the memo, in its order. What the desktop app cannot do yet stays in the menu,
//! disabled, so the menu reads the same as on the phone and nothing is a click that does nothing.

use std::path::PathBuf;
use std::sync::Arc;

use lj_library::{AlbumSort, SongSort, SongSortDirection};
use lj_playback::temporary::TemporaryTrackIdExt as _;
use lj_player::{SleepRequest, SleepTimerState, TrackDescriptor};

use super::extra::{PlRef, X};
use super::{Act, App, Page};
use crate::strings as s;
use crate::ui::icons::Icon;
use crate::ui::menu::{Entry, Item};

fn item(label: &str, icon: Icon, act: Option<Act>) -> Item<Act> {
    Item::new(label, icon, act)
}

fn folder_item(path: Option<PathBuf>) -> Item<Act> {
    item(
        s::show_in_folder(),
        Icon::Folder,
        path.and_then(|p| x(X::ShowInFolder(p))),
    )
}

fn arrow(dir: SongSortDirection) -> Icon {
    match dir {
        SongSortDirection::Ascending => Icon::ArrowUpward,
        SongSortDirection::Descending => Icon::ArrowDownward,
    }
}

fn x(a: X) -> Option<Act> {
    Some(Act::X(a))
}

impl App {
    /// "Don't recommend this track", or "Recommend this track again" when it is excluded.
    fn no_rec_track(&self, song: Option<usize>) -> Item<Act> {
        let id = song
            .and_then(|s| self.lib.core.get(s))
            .map(|t| t.id.0.as_str());
        let excluded = id.is_some_and(|i| self.x.stores.track_excluded(i));
        item(
            if excluded {
                s::include_track()
            } else {
                s::no_rec_track()
            },
            Icon::Block,
            song.and_then(|s| x(X::ExcludeTrack(s))),
        )
    }

    /// "Don't recommend this artist", or "Recommend this artist again" when an excluded artist
    /// hides the track (one of several on it, too); disabled for a track with no artist.
    fn no_rec_artist(&self, song: Option<usize>) -> Item<Act> {
        let song = song.filter(|&s| self.credit_of(s).is_some());
        let excluded = song.is_some_and(|s| !self.artists_hiding(s).is_empty());
        item(
            if excluded {
                s::include_artist()
            } else {
                s::no_rec_artist()
            },
            Icon::PersonOff,
            song.and_then(|s| x(X::ExcludeArtist(s))),
        )
    }

    /// "Go to artist": the page of the song's artist, or, for a song of several, a choice of
    /// them (ArtistChooserSheet.kt).
    fn go_to_artist(&self, song: Option<usize>) -> Item<Act> {
        let artists = song.map(|s| self.lib.artists_of(s)).unwrap_or_default();
        let one = (artists.len() == 1).then(|| Act::Artist(artists[0]));
        let it = item(s::go_to_artist(), Icon::Person, one);
        if artists.len() > 1 {
            it.submenu(self.artist_choice(&artists))
        } else {
            it
        }
    }

    /// Artists to choose from, with how many tracks each has.
    fn artist_choice(&self, artists: &[usize]) -> Vec<Entry<Act>> {
        (artists.iter())
            .filter_map(|&i| Some((i, self.lib.catalog.artists.get(i)?)))
            .map(|(i, a)| {
                let name = a.name.as_deref().unwrap_or(s::unknown_artist());
                item(name, Icon::Person, Some(Act::Artist(i)))
                    .hint(s::map_region_size(a.tracks.len()))
                    .into()
            })
            .collect()
    }

    /// The menu under a song's artist line that names several.
    pub(super) fn artists_menu(&self, song: usize) -> Vec<Entry<Act>> {
        self.artist_choice(&self.lib.artists_of(song))
    }

    /// The playback modes; SMART only when it can be chosen.
    fn mode_items(&self) -> Vec<Entry<Act>> {
        use lj_player::ShuffleMode;
        let now = self.ps.shuffle_mode;
        [
            (ShuffleMode::Off, s::mode_in_order(), Icon::Straight),
            (ShuffleMode::On, s::mode_shuffle(), Icon::Shuffle),
            (ShuffleMode::Smart, s::mode_smart(), Icon::Mark),
        ]
        .into_iter()
        .map(|(mode, words, icon)| {
            let can = mode != ShuffleMode::Smart || self.smart_available();
            item(words, icon, can.then_some(Act::Mode(mode)))
                .checked(now == mode)
                .into()
        })
        .collect()
    }

    /// "SMART queue length ▸" with the phone's three lengths.
    fn queue_length_item(&self) -> Item<Act> {
        let lengths: Vec<Entry<Act>> = lj_player::smart::SMART_QUEUE_LENGTH_OPTIONS
            .into_iter()
            .map(|n| {
                item(
                    &n.to_string(),
                    Icon::QueueMusic,
                    Some(Act::SmartQueueLength(n)),
                )
                .checked(self.settings.smart_queue_length == n)
                .into()
            })
            .collect();
        item(s::queue_length(), Icon::QueueMusic, None).submenu(lengths)
    }

    /// The mode button's menu, as the phone's hold opens it: the modes, then (with SMART) the
    /// queue length and "How SMART works".
    pub(super) fn mode_entries(&self) -> Vec<Entry<Act>> {
        let mut entries = self.mode_items();
        if self.smart_available() {
            entries.push(Entry::Divider);
            entries.push(self.queue_length_item().into());
            entries.push(item(s::how_smart_works(), Icon::Info, x(X::HowSmart)).into());
        }
        entries
    }

    /// "Add to playlist ▸": New playlist, then the listener's playlists.
    pub(super) fn add_to_playlist(&self, songs: Option<Arc<[usize]>>) -> Item<Act> {
        let Some(songs) = songs.filter(|s| !s.is_empty()) else {
            return item(s::add_to_playlist(), Icon::PlaylistAdd, None);
        };
        item(s::add_to_playlist(), Icon::PlaylistAdd, None).submenu(self.playlist_targets(&songs))
    }

    /// Where `songs` can go: a new playlist, then the listener's playlists; all disabled when
    /// there is no song to add.
    fn playlist_targets(&self, songs: &Arc<[usize]>) -> Vec<Entry<Act>> {
        let add = |a: X| x(a).filter(|_| !songs.is_empty());
        let mut to: Vec<Entry<Act>> = vec![item(
            s::new_playlist(),
            Icon::PlaylistAdd,
            add(X::NewPlaylist(songs.clone())),
        )
        .into()];
        if !self.x.stores.playlist_list.is_empty() {
            to.push(Entry::Divider);
        }
        for pl in &self.x.stores.playlist_list {
            let act = add(X::AddTo(pl.id.clone(), songs.clone()));
            to.push(item(&pl.name, Icon::QueueMusic, act).into());
        }
        to
    }

    /// The queue's "Add to playlist": its songs in the queue's order. A file opened from
    /// outside is in no library a playlist names, so it is left out (App.kt:3939). A merged copy
    /// goes in as the song kept for it, and not beside that song.
    pub(super) fn save_queue_menu(&self) -> Vec<Entry<Act>> {
        let queue = self.ps.queue.iter().map(|t| t.id.0.clone()).collect();
        let ids = lj_backup::merges::merged_list(queue, &|id| self.standing_id(id));
        let songs: Arc<[usize]> = (ids.iter())
            .filter_map(|id| self.lib.by_id.get(id).copied())
            .collect();
        self.playlist_targets(&songs)
    }

    /// Favorite / Unfavorite for these songs (the phone's rule: Unfavorite when all are).
    fn favorite_item(&self, songs: &Arc<[usize]>, short: bool) -> Item<Act> {
        let ids = self.ids(songs);
        let all = self.x.stores.all_favorite(&ids);
        let label = match (all, short) {
            (true, true) => s::unfavorite(),
            (true, false) => s::remove_favorite(),
            (false, true) => s::favorite(),
            (false, false) => s::add_favorite(),
        };
        item(label, Icon::Favorite, x(X::Favorite(songs.clone()))).hint("F")
    }

    /// "Remove from this playlist" when a playlist of the listener's is open.
    fn remove_from_playlist(&self, songs: &Arc<[usize]>) -> Option<Entry<Act>> {
        match &self.page {
            Page::Playlist(PlRef::User(_)) => Some(
                item(
                    s::remove_from_playlist(),
                    Icon::Close,
                    x(X::RemoveFromPlaylist(songs.clone())),
                )
                .hint("Del")
                .into(),
            ),
            _ => None,
        }
    }

    /// Del removes from the playlist on one's own playlist, else from LatentJam: the hint goes
    /// where the key acts.
    fn hide_hint(&self) -> &'static str {
        if matches!(self.page, Page::Playlist(PlRef::User(_))) {
            ""
        } else {
            "Del"
        }
    }

    /// The menu for a selection of several rows.
    pub(super) fn several_menu(&self, songs: Arc<[usize]>) -> Vec<Entry<Act>> {
        let play = item(
            s::play(),
            Icon::PlayArrow,
            Some(Act::Play(songs.clone(), 0)),
        );
        let edit = item(s::edit_tags(), Icon::Edit, x(X::EditTags(songs.clone()))).hint("Ctrl E");
        let mut menu = vec![play.hint("Enter").into()];
        menu.extend(self.songs_items(&songs, edit));
        menu
    }

    /// The menu of one album, artist, genre or folder (`group` is its page) with these songs.
    pub(super) fn group_row_menu(&self, group: &Page, songs: Arc<[usize]>) -> Vec<Entry<Act>> {
        let on = |act: Act| (!songs.is_empty()).then_some(act);
        let folder = match group {
            Page::Folder(key) => self.list.folders.iter().find(|n| n.key == *key),
            _ => None,
        };
        let mut menu = match folder {
            Some(node) => {
                let mut menu = self.folder_menu(node);
                menu.push(Entry::Divider);
                menu
            }
            None => {
                let smart = on(Act::SmartFrom(songs.clone(), 0)).filter(|_| self.smart_available());
                vec![
                    item(s::play(), Icon::PlayArrow, on(Act::Play(songs.clone(), 0))).into(),
                    item(s::shuffle(), Icon::Shuffle, on(Act::Shuffle(songs.clone()))).into(),
                    item(s::smart_from_here(), Icon::Mark, smart).into(),
                ]
            }
        };
        let edit = match group {
            Page::Album(_) => item(s::edit_album(), Icon::Edit, x(X::EditAlbum(songs.clone()))),
            Page::Artist(_) => item(
                s::edit_artist(),
                Icon::Edit,
                x(X::EditArtist(songs.clone())),
            ),
            _ => item(s::edit_tags(), Icon::Edit, x(X::EditTags(songs.clone()))).hint("Ctrl E"),
        };
        menu.extend(self.songs_items(&songs, edit));
        menu
    }

    /// What several songs' menu has after Play.
    fn songs_items(&self, songs: &Arc<[usize]>, edit: Item<Act>) -> Vec<Entry<Act>> {
        let mut items: Vec<Entry<Act>> = vec![
            item(
                s::play_next(),
                Icon::PlaylistPlay,
                Some(Act::PlayNext(songs.clone())),
            )
            .into(),
            item(
                s::add_to_queue(),
                Icon::QueueMusic,
                Some(Act::AddToQueue(songs.clone())),
            )
            .into(),
            Entry::Divider,
            self.add_to_playlist(Some(songs.clone())).into(),
            self.favorite_item(songs, true).into(),
            edit.into(),
            Entry::Divider,
        ];
        items.extend(self.remove_from_playlist(songs));
        items.push(
            item(
                s::remove_from_app(),
                Icon::VisibilityOff,
                x(X::Hide(songs.clone())),
            )
            .hint(self.hide_hint())
            .into(),
        );
        items.push(
            item(
                s::delete_from_device(),
                Icon::Delete,
                x(X::Delete(songs.clone())).filter(|_| lj_platform::trash::AVAILABLE),
            )
            .hint("Shift Del")
            .danger()
            .into(),
        );
        items
    }

    /// The menu for one track (`pos` in `list`).
    pub(super) fn track_menu(&self, list: Arc<[usize]>, pos: usize) -> Vec<Entry<Act>> {
        let Some(&song) = list.get(pos) else {
            return Vec::new();
        };
        let one: Arc<[usize]> = Arc::from([song]);
        // Not to the page that is open.
        let here = |p: Page| self.page == p;
        let to_album = match self.lib.album_key(song) {
            Some(key) if here(Page::Album(key.clone())) => None,
            key => Some(item(s::go_to_album(), Icon::Album, key.map(Act::Album)).into()),
        };
        let to_artist = match self.lib.artists_of(song)[..] {
            [only] if here(Page::Artist(self.lib.artist_tag(only))) => None,
            _ => Some(self.go_to_artist(Some(song)).into()),
        };
        let smart_from = self
            .smart_available()
            .then(|| Act::SmartFrom(list.clone(), pos));
        vec![
            item(s::play(), Icon::PlayArrow, Some(Act::Play(list, pos)))
                .hint("Enter")
                .into(),
            item(s::smart_from_here(), Icon::Mark, smart_from).into(),
            item(
                s::play_next(),
                Icon::PlaylistPlay,
                Some(Act::PlayNext(one.clone())),
            )
            .into(),
            item(
                s::add_to_queue(),
                Icon::QueueMusic,
                Some(Act::AddToQueue(one.clone())),
            )
            .into(),
            Entry::Divider,
            self.favorite_item(&one, false).into(),
            self.add_to_playlist(Some(one.clone())).into(),
        ]
        .into_iter()
        .chain(self.remove_from_playlist(&one))
        .chain(to_album)
        .chain(to_artist)
        .chain([
            item(s::show_on_map(), Icon::Map, self.show_on_map(song)).into(),
            item(s::information(), Icon::Info, x(X::Info(song)))
                .hint("Ctrl I")
                .into(),
            item(s::edit_tags(), Icon::Edit, x(X::EditTags(one.clone())))
                .hint("Ctrl E")
                .into(),
            folder_item(Some(self.lib.core[song].path.clone())).into(),
            Entry::Divider,
            self.no_rec_track(Some(song)).into(),
            self.no_rec_artist(Some(song)).into(),
            Entry::Divider,
            item(
                s::remove_from_app(),
                Icon::VisibilityOff,
                x(X::Hide(one.clone())),
            )
            .hint(self.hide_hint())
            .into(),
            item(
                s::delete_from_device(),
                Icon::Delete,
                x(X::Delete(one)).filter(|_| lj_platform::trash::AVAILABLE),
            )
            .hint("Shift Del")
            .danger()
            .into(),
        ])
        .collect()
    }

    /// "Show in folder", for a song of the library or a file opened from outside.
    fn show_in_folder(&self, track: Option<&TrackDescriptor>) -> Item<Act> {
        let path = track.and_then(|t| match self.lib.by_id.get(&t.id.0) {
            Some(&song) => Some(self.lib.core[song].path.clone()),
            None => t.file(),
        });
        folder_item(path)
    }

    /// "Add to library", only for a file opened from outside it.
    fn add_to_library(&self, track: Option<&TrackDescriptor>) -> Vec<Entry<Act>> {
        let file = track
            .filter(|t| t.id.is_temporary())
            .and_then(TrackDescriptor::file);
        let Some(file) = file else {
            return Vec::new();
        };
        let add = x(X::AddFile(super::add_file::Af::Start(file)));
        vec![
            item(s::add_to_library(), Icon::LibraryAdd, add).into(),
            Entry::Divider,
        ]
    }

    /// "Show on the Map": with SMART on, for a track the map has (any track before a map is
    /// known: the page then says why it has none).
    fn show_on_map(&self, song: usize) -> Option<Act> {
        if !self.smart_available() {
            return None;
        }
        let id = &self.lib.core.get(song)?.id.0;
        let known = match (&self.map.model, &self.map.snapshot.layout) {
            (Some(m), _) => m.dot_of(id).is_some(),
            (None, Some(l)) => l.ids.iter().any(|x| x == id),
            (None, None) => true,
        };
        known.then(|| Act::Map(super::map::Mp::Focus(std::sync::Arc::from(id.as_str()))))
    }

    pub(super) fn queue_menu(&self, i: usize) -> Vec<Entry<Act>> {
        let len = self.ps.queue.len();
        let current = self.ps.queue_index;
        let song = self.queue_standing(i);
        let album = song.and_then(|s| self.lib.album_key(s));
        // "Play next" in the queue moves the row to just after the playing one.
        let next_slot = if current < 0 {
            None
        } else {
            let c = current as usize;
            let to = if i > c { c + 1 } else { c };
            (i != c && to != i).then_some(to)
        };
        let mut menu = self.add_to_library(self.ps.queue.get(i));
        menu.extend([
            item(s::play(), Icon::PlayArrow, Some(Act::QueuePlay(i)))
                .hint("Enter")
                .into(),
            item(
                s::play_next(),
                Icon::PlaylistPlay,
                next_slot.map(|to| Act::QueueMove(i, to)),
            )
            .into(),
            Entry::Divider,
            item(s::remove(), Icon::Close, Some(Act::QueueRemove(i)))
                .hint("Del")
                .into(),
            item(
                s::move_up(),
                Icon::ArrowUpward,
                (i > 0).then(|| Act::QueueMove(i, i - 1)),
            )
            .hint("Alt \u{2191}")
            .into(),
            item(
                s::move_down(),
                Icon::ArrowDownward,
                (i + 1 < len).then(|| Act::QueueMove(i, i + 1)),
            )
            .hint("Alt \u{2193}")
            .into(),
            Entry::Divider,
            self.add_to_playlist(song.map(|s| Arc::from([s]))).into(),
            item(s::go_to_album(), Icon::Album, album.map(Act::Album)).into(),
            self.go_to_artist(song).into(),
            item(
                s::information(),
                Icon::Info,
                song.and_then(|s| x(X::Info(s))),
            )
            .hint("Ctrl I")
            .into(),
            self.show_in_folder(self.ps.queue.get(i)).into(),
            // The phone's queue row opens the track's own sheet, with these in it.
            Entry::Divider,
            self.no_rec_track(song).into(),
            self.no_rec_artist(song).into(),
        ]);
        menu
    }

    pub(super) fn player_menu(&self) -> Vec<Entry<Act>> {
        let song = self.playing_standing();
        // Its tags and its file are its own, not those of the song kept for it.
        let own: Option<Arc<[usize]>> = self.playing_song().map(|s| Arc::from([s]));
        let one: Option<Arc<[usize]>> = song.map(|s| Arc::from([s]));
        let album = song.and_then(|s| self.lib.album_key(s));
        let has_track = self.ps.track.is_some();
        let mut sleep: Vec<Entry<Act>> = [15, 30, 45, 60]
            .into_iter()
            .map(|m| {
                let on = matches!(self.ps.sleep_timer, SleepTimerState::Countdown { .. });
                let _ = on;
                item(
                    &s::sleep_minutes(m),
                    Icon::Bedtime,
                    Some(Act::Sleep(SleepRequest::Minutes(m))),
                )
                .into()
            })
            .collect();
        sleep.push(
            item(
                s::sleep_end_of_track(),
                Icon::Bedtime,
                has_track.then_some(Act::Sleep(SleepRequest::EndOfTrack)),
            )
            .checked(self.ps.sleep_timer == SleepTimerState::EndOfTrack)
            .into(),
        );
        if self.ps.sleep_timer != SleepTimerState::Off {
            let label = match self.ps.sleep_timer {
                SleepTimerState::Countdown { remaining_minutes } => {
                    format!(
                        "{} \u{b7} {}",
                        s::sleep_off(),
                        s::sleep_remaining(remaining_minutes as i64)
                    )
                }
                _ => s::sleep_off().to_string(),
            };
            sleep.push(Entry::Divider);
            sleep.push(item(&label, Icon::Close, Some(Act::Sleep(SleepRequest::Cancel))).into());
        }
        let mut menu = self.add_to_library(self.ps.track.as_ref());
        menu.extend([
            item(
                s::play_next(),
                Icon::PlaylistPlay,
                one.clone().map(Act::PlayNext),
            )
            .into(),
            item(
                s::add_to_queue(),
                Icon::QueueMusic,
                one.clone().map(Act::AddToQueue),
            )
            .into(),
            Entry::Divider,
            match &one {
                Some(o) => self.favorite_item(o, false).into(),
                None => item(s::add_favorite(), Icon::Favorite, None).into(),
            },
            self.add_to_playlist(one.clone()).into(),
            item(s::go_to_album(), Icon::Album, album.map(Act::Album)).into(),
            self.go_to_artist(song).into(),
            item(
                s::show_on_map(),
                Icon::Map,
                song.and_then(|s| self.show_on_map(s)),
            )
            .into(),
            item(
                s::information(),
                Icon::Info,
                song.and_then(|s| x(X::Info(s))),
            )
            .hint("Ctrl I")
            .into(),
            item(
                s::edit_tags(),
                Icon::Edit,
                own.clone().and_then(|o| x(X::EditTags(o))),
            )
            .hint("Ctrl E")
            .into(),
            self.show_in_folder(self.ps.track.as_ref()).into(),
            item(s::sleep_timer(), Icon::Bedtime, None)
                .submenu(sleep)
                .into(),
            Entry::Divider,
            item(s::mode_title(), Icon::Mark, None)
                .submenu(self.mode_items())
                .into(),
            if self.smart_available() {
                self.queue_length_item().into()
            } else {
                item(s::queue_length(), Icon::QueueMusic, None).into()
            },
            Entry::Divider,
            self.no_rec_track(song).into(),
            self.no_rec_artist(song).into(),
            Entry::Divider,
            item(
                s::remove_from_app(),
                Icon::VisibilityOff,
                one.and_then(|o| x(X::Hide(o))),
            )
            .into(),
            item(
                s::delete_from_device(),
                Icon::Delete,
                own.and_then(|o| x(X::Delete(o)))
                    .filter(|_| lj_platform::trash::AVAILABLE),
            )
            .danger()
            .into(),
        ]);
        menu
    }

    pub(super) fn album_menu(&self, songs: Arc<[usize]>) -> Vec<Entry<Act>> {
        self.group_menu(s::edit_album(), X::EditAlbum, songs)
    }

    /// The menu of an album's page or an artist's. Play and Shuffle are on the page itself.
    pub(super) fn group_menu(
        &self,
        edit: &str,
        how: fn(Arc<[usize]>) -> X,
        songs: Arc<[usize]>,
    ) -> Vec<Entry<Act>> {
        vec![
            item(
                edit,
                Icon::Edit,
                (!songs.is_empty()).then(|| Act::X(how(songs))),
            )
            .into(),
            item(s::select_all(), Icon::SelectAll, Some(Act::SelectAll))
                .hint("Ctrl A")
                .into(),
        ]
    }

    pub(super) fn track_sort_menu(&self) -> Vec<Entry<Act>> {
        let (cur, dir) = self.track_sort;
        [
            (SongSort::Title, s::sort_title()),
            (SongSort::Artist, s::sort_artist()),
            (SongSort::Recent, s::sort_date_added()),
            (SongSort::Modified, s::sort_date_modified()),
        ]
        .into_iter()
        .map(|(by, label)| {
            let mut it = item(label, arrow(dir), Some(Act::SortTracks(by)));
            if by != cur {
                it.icon = None;
            }
            it.into()
        })
        .collect()
    }

    pub(super) fn artist_album_sort_menu(&self) -> Vec<Entry<Act>> {
        let (cur, dir) = self.artist_album_sort();
        [
            (AlbumSort::Year, s::sort_year()),
            (AlbumSort::Title, s::sort_title()),
        ]
        .into_iter()
        .map(|(by, label)| {
            let mut it = item(label, arrow(dir), Some(Act::SortArtistAlbums(by)));
            if by != cur {
                it.icon = None;
            }
            it.into()
        })
        .collect()
    }

    pub(super) fn album_sort_menu(&self) -> Vec<Entry<Act>> {
        let (cur, dir) = self.album_sort;
        [
            (AlbumSort::Title, s::sort_title()),
            (AlbumSort::Artist, s::sort_artist()),
            (AlbumSort::Year, s::sort_year()),
            (AlbumSort::Recent, s::sort_recent()),
        ]
        .into_iter()
        .map(|(by, label)| {
            let mut it = item(label, arrow(dir), Some(Act::SortAlbums(by)));
            if by != cur {
                it.icon = None;
            }
            it.into()
        })
        .collect()
    }
}
