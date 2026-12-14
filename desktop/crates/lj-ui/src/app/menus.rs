// Copyright (c) 2026 LatentJam Project
// SPDX-License-Identifier: Apache-2.0

//! The menus of the memo, in its order. What the desktop app cannot do yet stays in the menu,
//! disabled, so the menu reads the same as on the phone and nothing is a click that does nothing.

use std::sync::Arc;

use lj_library::{AlbumSort, SongSort, SongSortDirection};
use lj_player::{SleepRequest, SleepTimerState};

use super::{Act, App};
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

impl App {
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
                    Some(Act::AddToQueue(songs)),
                )
                .into(),
                Entry::Divider,
                item(s::ADD_TO_PLAYLIST, Icon::PlaylistAdd, None)
                    .submenu(Vec::new())
                    .into(),
                item(s::FAVORITE, Icon::Favorite, None).into(),
                item(s::EDIT_TAGS, Icon::Edit, None).hint("Ctrl E").into(),
                Entry::Divider,
                item(s::REMOVE_FROM_APP, Icon::VisibilityOff, None)
                    .hint("Del")
                    .into(),
                item(s::DELETE_FROM_DEVICE, Icon::Delete, None)
                    .hint("Shift Del")
                    .danger()
                    .into(),
            ];
        }
        let Some(&song) = list.get(pos) else {
            return Vec::new();
        };
        let one: Arc<[usize]> = Arc::from([song]);
        let album = self.lib.songs.get(song).and_then(|s| s.album_key.clone());
        let artist = self.lib.artist_of(song);
        vec![
            item(s::PLAY, Icon::PlayArrow, Some(Act::Play(list, pos)))
                .hint("Enter")
                .into(),
            item(
                s::PLAY_NEXT,
                Icon::PlaylistPlay,
                Some(Act::PlayNext(one.clone())),
            )
            .into(),
            item(
                s::ADD_TO_QUEUE,
                Icon::QueueMusic,
                Some(Act::AddToQueue(one)),
            )
            .into(),
            Entry::Divider,
            item(s::ADD_FAVORITE, Icon::Favorite, None).hint("F").into(),
            item(s::ADD_TO_PLAYLIST, Icon::PlaylistAdd, None)
                .submenu(Vec::new())
                .into(),
            item(s::GO_TO_ALBUM, Icon::Album, album.map(Act::Album)).into(),
            item(s::GO_TO_ARTIST, Icon::Person, artist.map(Act::Artist)).into(),
            item(s::SHOW_ON_MAP, Icon::Map, None).into(),
            item(s::INFORMATION, Icon::Info, None).hint("Ctrl I").into(),
            item(s::EDIT_TAGS, Icon::Edit, None).hint("Ctrl E").into(),
            Entry::Divider,
            item(s::NO_REC_TRACK, Icon::Block, None).into(),
            item(s::NO_REC_ARTIST, Icon::PersonOff, None).into(),
            Entry::Divider,
            item(s::REMOVE_FROM_APP, Icon::VisibilityOff, None)
                .hint("Del")
                .into(),
            item(s::DELETE_FROM_DEVICE, Icon::Delete, None)
                .hint("Shift Del")
                .danger()
                .into(),
        ]
    }

    pub(super) fn queue_menu(&self, i: usize) -> Vec<Entry<Act>> {
        let len = self.ps.queue.len();
        let current = self.ps.queue_index;
        let song = self
            .ps
            .queue
            .get(i)
            .and_then(|t| self.lib.by_id.get(&t.id.0).copied());
        let album = song.and_then(|s| self.lib.songs[s].album_key.clone());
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
            item(s::ADD_TO_PLAYLIST, Icon::PlaylistAdd, None)
                .submenu(Vec::new())
                .into(),
            item(s::GO_TO_ALBUM, Icon::Album, album.map(Act::Album)).into(),
            item(s::GO_TO_ARTIST, Icon::Person, artist.map(Act::Artist)).into(),
            item(s::INFORMATION, Icon::Info, None).hint("Ctrl I").into(),
        ]
    }

    pub(super) fn player_menu(&self) -> Vec<Entry<Act>> {
        let song = self.playing_song();
        let one: Option<Arc<[usize]>> = song.map(|s| Arc::from([s]));
        let album = song.and_then(|s| self.lib.songs[s].album_key.clone());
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
            item(s::ADD_TO_QUEUE, Icon::QueueMusic, one.map(Act::AddToQueue)).into(),
            Entry::Divider,
            item(s::ADD_TO_PLAYLIST, Icon::PlaylistAdd, None)
                .submenu(Vec::new())
                .into(),
            item(s::GO_TO_ALBUM, Icon::Album, album.map(Act::Album)).into(),
            item(s::GO_TO_ARTIST, Icon::Person, artist.map(Act::Artist)).into(),
            item(s::SHOW_ON_MAP, Icon::Map, None).into(),
            item(s::INFORMATION, Icon::Info, None).hint("Ctrl I").into(),
            item(s::SLEEP_TIMER, Icon::Bedtime, None)
                .submenu(sleep)
                .into(),
            Entry::Divider,
            item(s::NO_REC_TRACK, Icon::Block, None).into(),
            item(s::NO_REC_ARTIST, Icon::PersonOff, None).into(),
            Entry::Divider,
            item(s::REMOVE_FROM_APP, Icon::VisibilityOff, None).into(),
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
