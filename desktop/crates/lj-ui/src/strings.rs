// Copyright (c) 2026 LatentJam Project
// SPDX-License-Identifier: Apache-2.0

//! The window's words: the phone's English strings (values/strings.xml) where the phone has
//! them, "Click" for "Tap", and the few the desktop memo adds. One place, ready for translation.

pub const APP: &str = "LatentJam";

pub const TAB_FOR_YOU: &str = "For You";
pub const TAB_MAP: &str = "Map";
pub const TAB_PLAYLISTS: &str = "Playlists";
pub const TAB_TRACKS: &str = "Tracks";
pub const TAB_ALBUMS: &str = "Albums";
pub const TAB_ARTISTS: &str = "Artists";
pub const TAB_GENRES: &str = "Genres";
pub const TAB_FOLDERS: &str = "Folders";
pub const TAB_STATISTICS: &str = "Statistics";
pub const TAB_SETTINGS: &str = "Settings";
pub const SEARCH: &str = "Search";

pub const SEARCH_PLACEHOLDER: &str = "Track, artist or lyrics";

pub const PLAY: &str = "Play";
pub const PAUSE: &str = "Pause";
pub const NEXT: &str = "Next";
pub const PREVIOUS: &str = "Previous";
pub const SHUFFLE: &str = "Shuffle";
pub const SHUFFLE_ALL: &str = "Shuffle all";
pub const SELECT_ALL: &str = "Select all";
pub const CLOSE: &str = "Close";
pub const BACK: &str = "Back";
pub const MORE: &str = "More options";
pub const PLAY_NEXT: &str = "Play next";
pub const ADD_TO_QUEUE: &str = "Add to queue";
pub const ADD_TO_PLAYLIST: &str = "Add to playlist";
pub const ADD_FAVORITE: &str = "Add to favorites";
pub const GO_TO_ALBUM: &str = "Go to album";
pub const GO_TO_ARTIST: &str = "Go to artist";
pub const SHOW_ON_MAP: &str = "Show on the Map";
pub const INFORMATION: &str = "Information";
pub const EDIT_TAGS: &str = "Edit tags";
pub const EDIT_ALBUM: &str = "Edit album";
pub const NO_REC_TRACK: &str = "Don\u{2019}t recommend this track";
pub const NO_REC_ARTIST: &str = "Don\u{2019}t recommend this artist";
pub const REMOVE_FROM_APP: &str = "Remove from LatentJam";
pub const DELETE_FROM_DEVICE: &str = "Delete from device";
pub const REMOVE: &str = "Remove";
pub const MOVE_UP: &str = "Move up";
pub const MOVE_DOWN: &str = "Move down";
pub const FAVORITE: &str = "Favorite";

pub const SLEEP_TIMER: &str = "Sleep timer";
pub const SLEEP_OFF: &str = "Off";
pub const SLEEP_END_OF_TRACK: &str = "End of current track";

pub const UNKNOWN_ARTIST: &str = "Unknown artist";
pub const UNKNOWN_ALBUM: &str = "Unknown album";
pub const UNKNOWN_GENRE: &str = "Unknown genre";

pub const NOTHING_PLAYING: &str = "Nothing playing";
pub const QUEUE: &str = "Queue";
pub const LYRICS: &str = "Lyrics";
pub const LYRICS_NOT_FOUND: &str = "No lyrics were found for this track.";
pub const QUEUE_EMPTY: &str = "The queue is empty.";

pub const MODE_IN_ORDER: &str = "In order";
pub const MODE_SHUFFLE: &str = "Shuffle";
pub const MODE_SMART_LATER: &str = "SMART comes to the desktop app later.";
pub const TIME_TOGGLE: &str = "Show length or time left";
pub const FAVORITE_SOON: &str = "Favorites are not in the desktop app yet";
pub const MODE_SMART_SOON: &str = "SMART is not in the desktop app yet";

pub const REPEAT_OFF: &str = "Repeat off. Click to repeat the queue.";
pub const REPEAT_ALL: &str = "Repeating the queue. Click to repeat one track.";
pub const REPEAT_ONE: &str = "Repeating one track. Click to turn repeat off.";
pub const MUTE: &str = "Mute";
pub const UNMUTE: &str = "Unmute";
pub const OPEN_PLAYER: &str = "Open player";
pub const CLOSE_PLAYER: &str = "Close player";
pub const NOT_YET: &str = "Not in the desktop app yet";

pub const SORT_TITLE: &str = "Title";
pub const SORT_ARTIST: &str = "Artist";
pub const SORT_YEAR: &str = "Year";
pub const SORT_DATE_ADDED: &str = "Date added";
pub const SORT_DATE_MODIFIED: &str = "Date modified";
pub const SORT_RECENT: &str = "Recently added";

pub const LIBRARY_EMPTY: &str = "No music found on this device.";
pub const ADD_FOLDER: &str = "Add Music Folder";
pub const ADD_FOLDER_HINT: &str =
    "Add a folder with your music. LatentJam reads it where it is and changes nothing in it.";
pub const REFRESH: &str = "Refresh";
pub const REFRESHING: &str = "Refreshing\u{2026}";

pub const THEME: &str = "Theme";
pub const THEME_SYSTEM: &str = "Follow system";
pub const THEME_LIGHT: &str = "Light";
pub const THEME_DARK: &str = "Dark";
pub const SHAPE: &str = "Shape";
pub const SHAPE_ROUND: &str = "Round";
pub const SHAPE_SOFT: &str = "Soft";
pub const SHAPE_SHARP: &str = "Sharp";
pub const APPEARANCE: &str = "Appearance";
pub const REMAINING_TIME: &str = "Show remaining time";
pub const LIBRARY: &str = "Library";
pub const THEME_SYSTEM_UNKNOWN: &str =
    "This system does not say whether it is light or dark, so LatentJam stays dark.";
pub const SHAPE_NOTE: &str = "Corners of menus, buttons, chips and covers across the app.";
pub const REVERSE_ORDER: &str = "Reverse order";
pub const NAME: &str = "Name";
pub const READING_LIBRARY: &str = "Reading your music\u{2026}";
pub const ADD_TO_PLAYLIST_SOON: &str = "Playlists are not in the desktop app yet";
pub const CLOSE_QUEUE: &str = "Close queue";

/// Placeholder pages: what the page will hold, and that it is not here yet.
pub const SOON: &str = "This page is not in the desktop app yet. It comes in a later version.";
pub const FOR_YOU_SOON: &str = "Mixes and SMART picks from your own listening.";
pub const MAP_SOON: &str = "Your library as a map of sound.";
pub const PLAYLISTS_SOON: &str = "Your playlists and the automatic ones.";
pub const FOLDERS_SOON: &str = "Your music by the folders it lives in.";
pub const STATISTICS_SOON: &str = "What you listen to, and when.";

pub fn tracks(n: usize) -> String {
    if n == 1 {
        "1 track".to_string()
    } else {
        format!("{n} tracks")
    }
}

pub fn albums(n: usize) -> String {
    if n == 1 {
        "1 album".to_string()
    } else {
        format!("{n} albums")
    }
}

pub fn artists(n: usize) -> String {
    if n == 1 {
        "1 artist".to_string()
    } else {
        format!("{n} artists")
    }
}

pub fn genres(n: usize) -> String {
    if n == 1 {
        "1 genre".to_string()
    } else {
        format!("{n} genres")
    }
}

pub fn queue_count(n: usize) -> String {
    format!("Queue \u{b7} {n}")
}

pub fn playing_from(source: &str) -> String {
    format!("Playing from {source}")
}

pub fn sleep_minutes(m: i32) -> String {
    format!("{m} minutes")
}

pub fn sleep_remaining(m: i64) -> String {
    format!("{m} min remaining")
}

pub fn search_hint(n: usize) -> String {
    format!("Search your {n} tracks.")
}

pub fn search_none(q: &str) -> String {
    format!("No matches for \u{201c}{q}\u{201d}.")
}

/// The caption over search results: "9 TRACKS".
pub fn search_count(n: usize) -> String {
    tracks(n).to_uppercase()
}

pub fn scan_progress(done: usize, found: usize) -> String {
    if found == 0 {
        "Looking for music files\u{2026}".to_string()
    } else {
        format!("{done} of {found} files read")
    }
}

pub fn mode_tooltip(mode: &str) -> String {
    format!("Playback mode: {mode}. Click to change.")
}

/// "m:ss", or "h:mm:ss" past an hour.
pub fn time(ms: i64) -> String {
    let s = ms.max(0) / 1000;
    let (h, m, s) = (s / 3600, (s / 60) % 60, s % 60);
    if h > 0 {
        format!("{h}:{m:02}:{s:02}")
    } else {
        format!("{m}:{s:02}")
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn times() {
        assert_eq!(time(0), "0:00");
        assert_eq!(time(65_400), "1:05");
        assert_eq!(time(3_725_000), "1:02:05");
        assert_eq!(time(-5), "0:00");
    }

    #[test]
    fn plurals() {
        assert_eq!(tracks(1), "1 track");
        assert_eq!(tracks(12), "12 tracks");
        assert_eq!(queue_count(3), "Queue \u{b7} 3");
    }
}
