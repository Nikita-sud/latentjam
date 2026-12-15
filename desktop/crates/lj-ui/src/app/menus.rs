// Copyright (c) 2026 LatentJam Project
// SPDX-License-Identifier: Apache-2.0

//! The menus of the memo, in its order. What the desktop app cannot do yet stays in the menu,
//! disabled, so the menu reads the same as on the phone and nothing is a click that does nothing.

use std::sync::Arc;

use lj_library::{AlbumSort, SongSort, SongSortDirection};
use lj_player::{SleepRequest, SleepTimerState};

use super::extra::{PlRef, X};
use super::{Act, App, Page};
use crate::strings as s;
use crate::ui::icons::Icon;
use crate::ui::menu::{Entry, Item};

fn item(label: &str, icon: Icon, act: Option<Act>) -> Item<Act> {
    Item::new(label, icon, act)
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
                s::INCLUDE_TRACK
            } else {
                s::NO_REC_TRACK
            },
            Icon::Block,
            song.and_then(|s| x(X::ExcludeTrack(s))),
        )
    }

    /// "Don't recommend this artist", or "Recommend this artist again" when the track's credit
    /// is excluded; disabled for a track with no artist.
    fn no_rec_artist(&self, song: Option<usize>) -> Item<Act> {
        let credit = song
            .and_then(|s| self.lib.core.get(s))
            .filter(|t| !t.artists.is_empty())
            .map(|t| t.artists.join(", "));
        let excluded = credit
            .as_deref()
            .is_some_and(|a| self.x.stores.artist_excluded(a));
        item(
            if excluded {
                s::INCLUDE_ARTIST
            } else {
                s::NO_REC_ARTIST
            },
            Icon::PersonOff,
            credit.and_then(|a| x(X::ExcludeArtist(a))),
        )
    }

    /// The playback modes; SMART only when it can be chosen.
    fn mode_items(&self) -> Vec<Entry<Act>> {
        use lj_player::ShuffleMode;
        let now = self.ps.shuffle_mode;
        [
            (ShuffleMode::Off, s::MODE_IN_ORDER, Icon::Straight),
            (ShuffleMode::On, s::MODE_SHUFFLE, Icon::Shuffle),
            (ShuffleMode::Smart, s::MODE_SMART, Icon::Mark),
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
        item(s::QUEUE_LENGTH, Icon::QueueMusic, None).submenu(lengths)
    }

    /// The mode button's menu, as the phone's hold opens it: the modes, then (with SMART) the
    /// queue length and "How SMART works".
    pub(super) fn mode_entries(&self) -> Vec<Entry<Act>> {
        let mut entries = self.mode_items();
        if self.smart_available() {
            entries.push(Entry::Divider);
            entries.push(self.queue_length_item().into());
            entries.push(item(s::HOW_SMART_WORKS, Icon::Info, x(X::HowSmart)).into());
        }
        entries
    }

    /// "Add to playlist ▸": New playlist, then the listener's playlists.
    pub(super) fn add_to_playlist(&self, songs: Option<Arc<[usize]>>) -> Item<Act> {
        let Some(songs) = songs.filter(|s| !s.is_empty()) else {
            return item(s::ADD_TO_PLAYLIST, Icon::PlaylistAdd, None);
        };
        let mut sub: Vec<Entry<Act>> = vec![item(
            s::NEW_PLAYLIST,
            Icon::PlaylistAdd,
            x(X::NewPlaylist(songs.clone())),
        )
        .into()];
        if !self.x.stores.playlist_list.is_empty() {
            sub.push(Entry::Divider);
        }
        for pl in &self.x.stores.playlist_list {
            sub.push(
                item(
                    &pl.name,
                    Icon::QueueMusic,
                    x(X::AddTo(pl.id.clone(), songs.clone())),
                )
                .into(),
            );
        }
        item(s::ADD_TO_PLAYLIST, Icon::PlaylistAdd, None).submenu(sub)
    }

    /// Favorite / Unfavorite for these songs (the phone's rule: Unfavorite when all are).
    fn favorite_item(&self, songs: &Arc<[usize]>, short: bool) -> Item<Act> {
        let ids = self.ids(songs);
        let all = self.x.stores.all_favorite(&ids);
        let label = match (all, short) {
            (true, true) => s::UNFAVORITE,
            (true, false) => s::REMOVE_FAVORITE,
            (false, true) => s::FAVORITE,
            (false, false) => s::ADD_FAVORITE,
        };
        item(label, Icon::Favorite, x(X::Favorite(songs.clone()))).hint("F")
    }

    /// "Remove from this playlist" when a playlist of the listener's is open.
    fn remove_from_playlist(&self, songs: &Arc<[usize]>) -> Option<Entry<Act>> {
        match &self.page {
            Page::Playlist(PlRef::User(_)) => Some(
                item(
                    s::REMOVE_FROM_PLAYLIST,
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

    /// The menu for one track (`pos` in `list`) or for a selection of several.
    pub(super) fn track_menu(
        &self,
        list: Arc<[usize]>,
        pos: usize,
        selected: Vec<usize>,
    ) -> Vec<Entry<Act>> {
        if selected.len() > 1 {
            let songs: Arc<[usize]> = selected.into();
            return vec![
                item(s::PLAY, Icon::PlayArrow, Some(Act::Play(songs.clone(), 0)))
                    .hint("Enter")
                    .into(),
                item(
                    s::PLAY_NEXT,
                    Icon::PlaylistPlay,
                    Some(Act::PlayNext(songs.clone())),
                )
                .into(),
                item(
                    s::ADD_TO_QUEUE,
                    Icon::QueueMusic,
                    Some(Act::AddToQueue(songs.clone())),
                )
                .into(),
                Entry::Divider,
                self.add_to_playlist(Some(songs.clone())).into(),
                self.favorite_item(&songs, true).into(),
                item(s::EDIT_TAGS, Icon::Edit, x(X::EditTags(songs.clone())))
                    .hint("Ctrl E")
                    .into(),
                Entry::Divider,
            ]
            .into_iter()
            .chain(self.remove_from_playlist(&songs))
            .chain([
                item(s::REMOVE_FROM_APP, Icon::VisibilityOff, x(X::Hide(songs)))
                    .hint(self.hide_hint())
                    .into(),
                item(s::DELETE_FROM_DEVICE, Icon::Delete, None)
                    .hint("Shift Del")
                    .danger()
                    .into(),
            ])
            .collect();
        }
        let Some(&song) = list.get(pos) else {
            return Vec::new();
        };
        let one: Arc<[usize]> = Arc::from([song]);
        let album = self.lib.album_key(song);
        let artist = self.lib.artist_of(song);
        let smart_from = self
            .smart_available()
            .then(|| Act::SmartFrom(list.clone(), pos));
        vec![
            item(s::PLAY, Icon::PlayArrow, Some(Act::Play(list, pos)))
                .hint("Enter")
                .into(),
            item(s::SMART_FROM_HERE, Icon::Mark, smart_from).into(),
            item(
                s::PLAY_NEXT,
                Icon::PlaylistPlay,
                Some(Act::PlayNext(one.clone())),
            )
            .into(),
            item(
                s::ADD_TO_QUEUE,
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
        .chain([
            item(s::GO_TO_ALBUM, Icon::Album, album.map(Act::Album)).into(),
            item(s::GO_TO_ARTIST, Icon::Person, artist.map(Act::Artist)).into(),
            item(s::SHOW_ON_MAP, Icon::Map, self.show_on_map(song)).into(),
            item(s::INFORMATION, Icon::Info, x(X::Info(song)))
                .hint("Ctrl I")
                .into(),
            item(s::EDIT_TAGS, Icon::Edit, x(X::EditTags(one.clone())))
                .hint("Ctrl E")
                .into(),
            Entry::Divider,
            self.no_rec_track(Some(song)).into(),
            self.no_rec_artist(Some(song)).into(),
            Entry::Divider,
            item(s::REMOVE_FROM_APP, Icon::VisibilityOff, x(X::Hide(one)))
                .hint(self.hide_hint())
                .into(),
            item(s::DELETE_FROM_DEVICE, Icon::Delete, None)
                .hint("Shift Del")
                .danger()
                .into(),
        ])
        .collect()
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
        let song = self
            .ps
            .queue
            .get(i)
            .and_then(|t| self.lib.by_id.get(&t.id.0).copied());
        let album = song.and_then(|s| self.lib.album_key(s));
        let artist = song.and_then(|s| self.lib.artist_of(s));
        // "Play next" in the queue moves the row to just after the playing one.
        let next_slot = if current < 0 {
            None
        } else {
            let c = current as usize;
            let to = if i > c { c + 1 } else { c };
            (i != c && to != i).then_some(to)
        };
        vec![
            item(s::PLAY, Icon::PlayArrow, Some(Act::QueuePlay(i)))
                .hint("Enter")
                .into(),
            item(
                s::PLAY_NEXT,
                Icon::PlaylistPlay,
                next_slot.map(|to| Act::QueueMove(i, to)),
            )
            .into(),
            Entry::Divider,
            item(s::REMOVE, Icon::Close, Some(Act::QueueRemove(i)))
                .hint("Del")
                .into(),
            item(
                s::MOVE_UP,
                Icon::ArrowUpward,
                (i > 0).then(|| Act::QueueMove(i, i - 1)),
            )
            .hint("Alt \u{2191}")
            .into(),
            item(
                s::MOVE_DOWN,
                Icon::ArrowDownward,
                (i + 1 < len).then(|| Act::QueueMove(i, i + 1)),
            )
            .hint("Alt \u{2193}")
            .into(),
            Entry::Divider,
            self.add_to_playlist(song.map(|s| Arc::from([s]))).into(),
            item(s::GO_TO_ALBUM, Icon::Album, album.map(Act::Album)).into(),
            item(s::GO_TO_ARTIST, Icon::Person, artist.map(Act::Artist)).into(),
            item(s::INFORMATION, Icon::Info, song.and_then(|s| x(X::Info(s))))
                .hint("Ctrl I")
                .into(),
            // The phone's queue row opens the track's own sheet, with these in it.
            Entry::Divider,
            self.no_rec_track(song).into(),
            self.no_rec_artist(song).into(),
        ]
    }

    pub(super) fn player_menu(&self) -> Vec<Entry<Act>> {
        let song = self.playing_song();
        let one: Option<Arc<[usize]>> = song.map(|s| Arc::from([s]));
        let album = song.and_then(|s| self.lib.album_key(s));
        let artist = song.and_then(|s| self.lib.artist_of(s));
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
                s::SLEEP_END_OF_TRACK,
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
                        s::SLEEP_OFF,
                        s::sleep_remaining(remaining_minutes as i64)
                    )
                }
                _ => s::SLEEP_OFF.to_string(),
            };
            sleep.push(Entry::Divider);
            sleep.push(item(&label, Icon::Close, Some(Act::Sleep(SleepRequest::Cancel))).into());
        }
        vec![
            item(
                s::PLAY_NEXT,
                Icon::PlaylistPlay,
                one.clone().map(Act::PlayNext),
            )
            .into(),
            item(
                s::ADD_TO_QUEUE,
                Icon::QueueMusic,
                one.clone().map(Act::AddToQueue),
            )
            .into(),
            Entry::Divider,
            match &one {
                Some(o) => self.favorite_item(o, false).into(),
                None => item(s::ADD_FAVORITE, Icon::Favorite, None).into(),
            },
            self.add_to_playlist(one.clone()).into(),
            item(s::GO_TO_ALBUM, Icon::Album, album.map(Act::Album)).into(),
            item(s::GO_TO_ARTIST, Icon::Person, artist.map(Act::Artist)).into(),
            item(
                s::SHOW_ON_MAP,
                Icon::Map,
                song.and_then(|s| self.show_on_map(s)),
            )
            .into(),
            item(s::INFORMATION, Icon::Info, song.and_then(|s| x(X::Info(s))))
                .hint("Ctrl I")
                .into(),
            item(
                s::EDIT_TAGS,
                Icon::Edit,
                one.clone().and_then(|o| x(X::EditTags(o))),
            )
            .hint("Ctrl E")
            .into(),
            item(s::SLEEP_TIMER, Icon::Bedtime, None)
                .submenu(sleep)
                .into(),
            Entry::Divider,
            item(s::MODE_TITLE, Icon::Mark, None)
                .submenu(self.mode_items())
                .into(),
            if self.smart_available() {
                self.queue_length_item().into()
            } else {
                item(s::QUEUE_LENGTH, Icon::QueueMusic, None).into()
            },
            Entry::Divider,
            self.no_rec_track(song).into(),
            self.no_rec_artist(song).into(),
            Entry::Divider,
            item(
                s::REMOVE_FROM_APP,
                Icon::VisibilityOff,
                one.and_then(|o| x(X::Hide(o))),
            )
            .into(),
            item(s::DELETE_FROM_DEVICE, Icon::Delete, None)
                .danger()
                .into(),
        ]
    }

    pub(super) fn album_menu(&self, songs: Arc<[usize]>) -> Vec<Entry<Act>> {
        vec![
            item(s::EDIT_ALBUM, Icon::Edit, None).into(),
            Entry::Divider,
            item(s::PLAY, Icon::PlayArrow, Some(Act::Play(songs.clone(), 0))).into(),
            item(s::SHUFFLE, Icon::Shuffle, Some(Act::Shuffle(songs))).into(),
            item(s::SELECT_ALL, Icon::SelectAll, Some(Act::SelectAll))
                .hint("Ctrl A")
                .into(),
        ]
    }

    pub(super) fn track_sort_menu(&self) -> Vec<Entry<Act>> {
        let (cur, dir) = self.track_sort;
        [
            (SongSort::Title, s::SORT_TITLE),
            (SongSort::Artist, s::SORT_ARTIST),
            (SongSort::Recent, s::SORT_DATE_ADDED),
            (SongSort::Modified, s::SORT_DATE_MODIFIED),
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

    pub(super) fn album_sort_menu(&self) -> Vec<Entry<Act>> {
        let (cur, dir) = self.album_sort;
        [
            (AlbumSort::Title, s::SORT_TITLE),
            (AlbumSort::Artist, s::SORT_ARTIST),
            (AlbumSort::Year, s::SORT_YEAR),
            (AlbumSort::Recent, s::SORT_RECENT),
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
