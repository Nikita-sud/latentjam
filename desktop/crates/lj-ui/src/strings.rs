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

/// The phone's "Track, artist or lyrics" does not fit the sidebar's 220 px field beside the
/// shortcut chip (round 1 cut it mid-word); this is the phone's own content description.
pub const SEARCH_PLACEHOLDER: &str = "Search library";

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
pub const MODE_SMART: &str = "SMART";
pub const MODE_TITLE: &str = "Playback mode";
pub const MODE_SMART_PLANNING: &str = "SMART is choosing the next track\u{2026}";
pub const MODE_SMART_OFF: &str = "SMART is off in Settings";
pub const MODE_SMART_NO_MODELS: &str =
    "SMART needs the analysis models, which this copy came without";
pub const QUEUE_LENGTH: &str = "SMART queue length";
pub const QUEUE_LENGTH_BODY: &str = "Choose how many tracks SMART adds when it builds a queue.";
pub const HOW_SMART_WORKS: &str = "How SMART works";
pub const HOW_SMART_WORKS_BODY: &str = "SMART compares sound fingerprints on this device, then combines musical similarity with your listening history. It works without an account or internet connection.";
pub const SMART_FROM_HERE: &str = "SMART from here";
pub const QUEUE_CONTINUATION: &str = "Not a recommendation \u{2014} keeping the music going";
pub const USE_SMART: &str = "Use SMART";
/// The phone's `settings_smart_enabled_body` up to its sentence on the Map and the duplicates
/// finder, which the desktop app does not have yet.
pub const USE_SMART_BODY: &str =
    "When off, LatentJam is a plain player: there is no SMART mode and your music is not analysed.";
pub const ARTIST_VARIETY: &str = "Artist variety";
pub const ARTIST_VARIETY_BODY: &str = "How much SMART spreads out songs by the same artist. A song that clearly fits better still plays, even right after the same artist.";
pub const ARTIST_VARIETY_LEVELS: [&str; 5] = ["Off", "Low", "Balanced", "High", "Maximum"];
pub const LEARN_HABITS: &str = "Learn from my habits";
pub const LEARN_HABITS_BODY: &str = "SMART also learns from your own listening: what you play often and what you usually play next. Stays on this device.";
pub const EXCLUSIONS: &str = "Recommendation exclusions";
pub const EXCLUSIONS_BODY: &str = "Tracks and artists SMART should never recommend";
pub const EXCLUSIONS_EMPTY: &str = "No recommendation exclusions";
pub const EXCLUSIONS_CLEAR: &str = "Clear all exclusions";
pub const INCLUDE_TRACK: &str = "Recommend this track again";
pub const INCLUDE_ARTIST: &str = "Recommend this artist again";
pub const TRACK_EXCLUDED: &str = "Track removed from SMART recommendations";
pub const ARTIST_EXCLUDED: &str = "Artist removed from SMART recommendations";
pub const TRACK_INCLUDED: &str = "Track restored to SMART recommendations";
pub const ARTIST_INCLUDED: &str = "Artist restored to SMART recommendations";
pub const EXCLUSION_FAILED: &str = "Could not update SMART recommendations. Try again.";

/// While the analysis is not done: SMART plans with what it has. Below `required` analysed
/// tracks every queue is planned from tags (the engine's corpus gate); above, from the analysed
/// tracks, and from tags when the starting track is not analysed yet.
pub fn mode_smart_learning(done: usize, total: usize, required: usize) -> String {
    if done < required {
        format!("{done} of {total} tracks analysed; SMART picks by tags until {required} are")
    } else {
        format!(
            "{done} of {total} tracks analysed; SMART picks among them, and by tags from a track not analysed yet"
        )
    }
}
pub const TIME_TOGGLE: &str = "Show length or time left";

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
pub const PLAYLISTS_SOON: &str = "Your playlists and the automatic ones.";
pub const FOLDERS_SOON: &str = "Your music by the folders it lives in.";
pub const STATISTICS_SOON: &str = "What you listen to, and when.";

// ----- Map (MapTab.kt) -----

pub const MAP_LENS_WORLDS: &str = "Worlds";
pub const MAP_LENS_PLAYS: &str = "Plays";
pub const MAP_LENS_NEVER_PLAYED: &str = "Never played";
pub const MAP_LENS_SKIPS: &str = "Skips";
pub const MAP_SELECT_REGION: &str = "Choose region";
pub const MAP_RESET_VIEW: &str = "Reset map view";
/// The desktop design's hint under the region card (the phone's speaks of two fingers).
pub const MAP_HINT: &str = "Scroll to zoom, drag to move.";
pub const MAP_ZOOM_IN: &str = "Zoom in";
pub const MAP_ZOOM_OUT: &str = "Zoom out";
/// The zoom buttons' faces (their names are the tooltips).
pub const MAP_ZOOM_IN_GLYPH: &str = "+";
pub const MAP_ZOOM_OUT_GLYPH: &str = "\u{2212}";
pub const MAP_PLAY_UNHEARD: &str = "Play unheard";
pub const MAP_PLAY_REGION: &str = "Play region";
pub const MAP_EMPTY_INDEXING: &str =
    "Still reading your library. The map appears when indexing finishes.";
pub const MAP_EMPTY_BUILDING: &str = "Working out the shape of your library. This can take a little while, especially on a large one.";
pub const MAP_MEMORY_LIMITED: &str =
    "Not enough free memory to calculate the map. Close other apps and reopen the map.";
pub const MAP_UNAVAILABLE: &str = "The map could not be calculated. Reopen it to try again.";
/// Desktop: "Use SMART" switched off (the phone's map has no such state).
pub const MAP_SMART_OFF: &str =
    "The map is drawn from SMART\u{2019}s analysis. Turn on Use SMART in Settings to see it.";
/// Desktop: the phone's small spinner beside the reset button, in words.
pub const MAP_UPDATING: &str = "Updating\u{2026}";
pub const MAP_LEGEND_SELECTED: &str = "selected region";
pub const MAP_LEGEND_REST: &str = "rest of the library";
pub const MAP_LEGEND_NEVER: &str = "never played";
pub const MAP_LEGEND_PLAYED: &str = "played at least once";
pub const MAP_LEGEND_NEVER_SKIPS: &str = "never skipped";
pub const MAP_LEGEND_ALWAYS_SKIPS: &str = "always skipped";
/// Desktop: the ends of the Plays lens' ramp (the phone draws the ramp alone).
pub const MAP_LEGEND_FEW_PLAYS: &str = "fewer plays";
pub const MAP_LEGEND_MANY_PLAYS: &str = "more plays";

/// `count_regions`.
pub fn regions(n: usize) -> String {
    if n == 1 {
        "1 region".to_string()
    } else {
        format!("{n} regions")
    }
}

/// `map_headline_worlds_partial`, "Click" for "Tap".
pub fn map_headline_worlds_partial(claimed: usize, drawn: &str, regions: &str) -> String {
    format!("{claimed} of {drawn} across {regions}. Click one to hear what\u{2019}s in it.")
}

/// `map_headline_plays`.
pub fn map_headline_plays(tracks: &str, percent: i32) -> String {
    format!("Within mapped regions, half of all plays come from {tracks} \u{2014} {percent}% of their tracks.")
}

/// `map_headline_never_played`.
pub fn map_headline_never_played(n: i32, total: &str, region: &str, percent: i32) -> String {
    format!("In mapped regions, {n} of {total} have never been played. {region} is {percent}% untouched.")
}

/// `map_headline_skips`.
pub fn map_headline_skips(region: &str, percent: i32) -> String {
    format!("You bail out of {region} more than anywhere else \u{2014} {percent}% of starts.")
}

/// `map_headline_unplayed_total`.
pub fn map_headline_unplayed_total(n: i32, total: &str) -> String {
    format!("Mapped regions: {total} \u{b7} No recorded plays: {n}.")
}

/// `map_region_unplayed`.
pub fn map_region_unplayed(n: i32) -> String {
    format!("Not played here: {n}")
}

/// A region's size in the region list (`count_tracks`, kept in one piece: the list's hint
/// column splits key names at spaces).
pub fn map_region_size(n: usize) -> String {
    tracks(n).replace(' ', "\u{a0}")
}

/// `map_dot_outside_hint`.
pub fn map_dot_outside_hint(region: &str) -> String {
    format!("Closest region: {region}")
}

/// `map_empty_too_large`.
pub fn map_too_large(tracks: &str, cap: &str) -> String {
    format!("Your library has {tracks} \u{2014} more than the {cap} the map can currently draw.")
}

// ----- For You (ForYouTab.kt) -----

pub const FOR_YOU_EMPTY: &str =
    "Play a few tracks and this page will fill up with things worth returning to.";
pub const FOR_YOU_CONTINUE: &str = "Still unfinished";
pub const FOR_YOU_WORTH_REVISITING: &str = "Haven\u{2019}t heard in a while";
pub const FOR_YOU_WORLDS: &str = "Your mixes";
pub const FOR_YOU_NEVER_PLAYED: &str = "Never played";
pub const FOR_YOU_MORNINGS: &str = "Your mornings";
pub const FOR_YOU_AFTERNOONS: &str = "Your afternoons";
pub const FOR_YOU_EVENINGS: &str = "Your evenings";
pub const FOR_YOU_LATE_NIGHTS: &str = "Your late nights";
pub const FOR_YOU_DISCOVERY_MIX: &str = "Discovery mix";
/// The mixes of the regions named by what they hold rather than by a genre (`foryou_mix_*`).
pub const FOR_YOU_MIX_MEME_VIRAL: &str = "Meme & Viral Audio";
pub const FOR_YOU_MIX_SOUND_EFFECTS: &str = "Sound effects";
pub const FOR_YOU_MIX_SPOKEN_AUDIO: &str = "Spoken audio";
pub const FOR_YOU_MIX_INSTRUMENTAL: &str = "Instrumental";
pub const FOR_YOU_SHOW_TRACKS: &str = "Show the tracks";
pub const FOR_YOU_PLAY_SIMILAR: &str = "Play similar";
pub const FOR_YOU_RESUME: &str = "Pick up where you left off";
pub const UNTITLED: &str = "Untitled";
pub const SCROLL_LEFT: &str = "Scroll left";
pub const SCROLL_RIGHT: &str = "Scroll right";

/// "On repeat: %1$s": the heading's own words in capitals, the artist's name as written.
pub fn for_you_on_repeat(artist: &str) -> String {
    format!("ON REPEAT: {artist}")
}

/// `foryou_kicker_played_times`.
pub fn for_you_played_times(n: i32) -> String {
    if n == 1 {
        "You played this 1 time".to_string()
    } else {
        format!("You played this {n} times")
    }
}

/// `foryou_caption_played_before`.
pub fn for_you_played_before(n: i32) -> String {
    format!("{n}\u{d7} before")
}

/// `foryou_caption_left_turn`.
pub fn for_you_if_you_like(title: &str) -> String {
    format!("If you like {title}")
}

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
    format!("Playback mode: {mode}. Click to change, right-click to choose.")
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

// ----- round 2: the phone's strings for the pages built now -----

pub const REMOVE_FAVORITE: &str = "Remove from favorites";
pub const UNFAVORITE: &str = "Unfavorite";
pub const NEW_PLAYLIST: &str = "New playlist";
pub const PLAYLIST_NAME: &str = "Playlist name";
pub const RENAME_PLAYLIST: &str = "Rename playlist";
pub const RENAME: &str = "Rename";
pub const DELETE: &str = "Delete";
pub const CREATE: &str = "Create";
pub const SAVE: &str = "Save";
pub const CANCEL: &str = "Cancel";
pub const UNDO: &str = "Undo";
pub const REMOVE_FROM_PLAYLIST: &str = "Remove from this playlist";
pub const ADD_ALL_FAVORITES: &str = "Add all to favorites";
pub const KEEP_TOGETHER: &str = "Keep together in SMART";
pub const KEEP_TOGETHER_NOTE: &str = "SMART keeps this playlist\u{2019}s tracks together.";
pub const EXPORT_M3U: &str = "Export as M3U";
pub const M3U_SOON: &str = "M3U files are not in the desktop app yet";
pub const CHANGE_COVER: &str = "Change cover";
pub const YOUR_PLAYLISTS: &str = "YOUR PLAYLISTS";
pub const PLAYLISTS_EMPTY: &str = "Create a playlist to keep your music together.";
pub const AUTO_FAVORITES: &str = "Favorites";
pub const AUTO_RECENTLY_ADDED: &str = "Recently added";
pub const AUTO_MOST_PLAYED: &str = "Most played";
pub const AUTO_RECENTLY_PLAYED: &str = "Recently played";
pub const UNTITLED_PLAYLIST: &str = "Untitled playlist";
pub const SORT_CUSTOM: &str = "Custom order";
pub const SORT_ALBUM: &str = "Album";
pub const SORT_DURATION: &str = "Duration";
pub const SORT_PLAYS: &str = "Plays";
pub const SORT_NAME: &str = "Name";

pub const FOLDERS_TREE: &str = "Tree";
pub const FOLDERS_LIST: &str = "List";
pub const SHOW_AS_ALBUM: &str = "Show as an album";
pub const STOP_AS_ALBUM: &str = "Stop showing as an album";

pub const RECENT_SEARCHES: &str = "RECENT SEARCHES";
pub const CLEAR: &str = "Clear";
pub const FORGET: &str = "Forget";

pub const INFO_TITLE: &str = "Title";
pub const INFO_ARTIST: &str = "Artist";
pub const INFO_ALBUM: &str = "Album";
pub const INFO_ALBUM_ARTIST: &str = "Album artist";
pub const INFO_GENRE: &str = "Genre";
pub const INFO_YEAR: &str = "Year";
pub const INFO_TRACK: &str = "Track";
pub const INFO_TRACK_TOTAL: &str = "Total tracks";
pub const INFO_DISC: &str = "Disc";
pub const INFO_DISC_TOTAL: &str = "Total discs";
pub const INFO_LYRICS: &str = "Lyrics";
pub const INFO_DURATION: &str = "Duration";
pub const INFO_FORMAT: &str = "Format";
pub const INFO_FILE: &str = "File";
pub const INFO_PLAYS: &str = "Plays";
pub const INFO_FIRST_RELEASED: &str = "First released";
pub const INFO_NOT_PLAYED: &str = "Not played yet";
pub const READING_FILE: &str = "Reading the file\u{2026}";
pub const SAVING: &str = "Saving\u{2026}";
pub const EDIT_NOTE: &str = "Saved into the file itself, so every app sees the correction.";
pub const DISCARD_TITLE: &str = "Discard your changes?";
pub const DISCARD: &str = "Discard";
pub const KEEP_EDITING: &str = "Keep editing";
pub const BULK_DIFFERENT: &str = "Different values";
pub const BULK_REMOVE_FIELD: &str = "Remove from every file";
pub const BULK_KEEP_FIELD: &str = "Keep as it is";
pub const BULK_WILL_REMOVE: &str = "will be removed";
pub const BULK_NOTHING: &str = "None of these files can be edited.";
pub const TAG_BAD_NUMBER: &str = "Track and disc numbers must be whole numbers from 1 to 999.";
pub const TAG_BAD_YEAR: &str =
    "The year must be four digits, like 1999, or a date like 1999-05-03.";
pub const TAG_UNSUPPORTED: &str = "LatentJam can't edit this kind of file.";
pub const TAG_DAMAGED: &str = "This file looks damaged, so it is left as it is.";
pub const TAG_UNREADABLE: &str = "This file could not be read.";
pub const TAG_MISSING: &str = "The file is no longer there.";
pub const TAG_READ_ONLY: &str = "This file is on storage that can't be written to.";
pub const TAG_FAILED: &str = "Could not write to this file. It was left as it was.";
pub const TAG_NO_SPACE: &str =
    "Not enough free space to save these tags safely. Nothing was changed.";
pub const TAG_RECOVERY_PENDING: &str = "Saving was interrupted. LatentJam will finish or undo it the next time it is allowed to write the file.";
pub const TAGS_SAVED: &str = "Tags saved";

pub const STATS_LATELY: &str = "You lately";
pub const STATS_NUMBERS: &str = "Your numbers";
pub const STATS_WEEK: &str = "7 days";
pub const STATS_MONTH: &str = "30 days";
pub const STATS_ALL: &str = "All time";
pub const STATS_EMPTY: &str = "Nothing has been played in this period yet.";
pub const STATS_ON_REPEAT: &str = "On repeat now";
pub const STATS_RHYTHM: &str = "Your daily rhythm";
pub const STATS_WHEN: &str = "When you listen";
pub const STATS_TOP: &str = "Your top";
pub const STATS_HOW: &str = "How you listen";
pub const STATS_PLAYS: &str = "Plays";
pub const STATS_TRACKS: &str = "Tracks";
pub const STATS_ARTISTS: &str = "Artists";
pub const STATS_ALBUMS: &str = "Albums";
pub const STATS_GENRES: &str = "Genres";
pub const STATS_STREAK: &str = "Streak";
pub const STATS_RECORD: &str = "Record";
pub const STATS_FINISHED: &str = "Finished";
pub const STATS_PARTLY: &str = "Partly heard";
pub const STATS_SKIPPED: &str = "Skipped";
pub const STATS_SMART_MODE: &str = "Played in SMART mode";
pub const STATS_FINISH_NOTE: &str =
    "Shares of all starts. Finished = heard to 85%, skipped = left in the first 30 s.";
pub const STATS_NIGHT: &str = "Night";
pub const STATS_MORNING: &str = "Morning";
pub const STATS_AFTERNOON: &str = "Afternoon";
pub const STATS_EVENING: &str = "Evening";
pub const STATS_TYPICAL: &str = "Typical session";
pub const STATS_LONGEST: &str = "Longest session";
pub const STATS_SHOW_10: &str = "Show 10";
pub const STATS_SHOW_5: &str = "Show 5";
pub const STATS_TODAY: &str = "Today";
pub const STATS_PAUSED: &str = "Listening history is paused. Your saved statistics are still here; new listens won\u{2019}t be added until history is enabled in Privacy settings.";
pub const STATS_NOTE: &str = "Based on saved history, in this device\u{2019}s time zone; updated when a track ends or changes. Lists show tracks still in your library.";
pub const STATS_NOTE_UTC: &str = "Based on saved history. Days and hours are counted in UTC: this computer's time zone could not be read.";
pub const STATS_LOADING: &str = "Reading your listening history\u{2026}";
pub const STATS_LOAD_FAILED: &str = "Could not load listening statistics.";
pub const STATS_ARTISTS_ON_REPEAT: &str = "Artists on repeat";
pub const STATS_PLAYLIST: &str = "Playlist";
pub const STATS_MORE_APPEARS: &str = "More appears as you listen";
pub const STATS_UNLOCK_ON_REPEAT: &str = "On repeat now \u{2014} after a week of listening";

pub const SET_PREFERENCES: &str = "PREFERENCES";
pub const SET_MUSIC: &str = "MUSIC";
pub const SET_DATA: &str = "DATA & SUPPORT";
pub const SET_APPEARANCE_SUB: &str = "Theme and shape";
pub const SET_SOUND: &str = "Sound";
pub const SET_SOUND_SUB: &str = "Equalizer, output level and transitions";
pub const SET_LIBRARY_SUB: &str = "Folders, refresh and hidden tracks";
pub const SET_SMART: &str = "SMART engine";
pub const SET_SMART_SUB: &str = "Library analysis";
pub const SET_SMART_BODY: &str = "SMART builds the queue from how your tracks sound. Each track is listened to once, on this computer; nothing leaves it.";
pub const ANALYSIS: &str = "Library analysis";
pub const ANALYSIS_NO_MODELS: &str = "This copy of LatentJam came without the analysis models, so nothing is analysed. Music plays as usual.";
pub const ANALYSIS_WAITING_LIBRARY: &str = "Starts when the library has been read";
pub const ANALYSIS_NO_TRACKS: &str = "Add a music folder to analyse its tracks";
pub const ANALYSIS_SYNCING: &str = "Syncing library\u{2026}";
pub const ANALYSIS_STARTING: &str = "Starting\u{2026}";
pub const ANALYSIS_WAITING_BATTERY: &str = "Waiting: continues when charging";
/// Why the analysis runs slower now.
pub fn analysis_slower(why: lj_app_analysis::Slower) -> &'static str {
    match why {
        lj_app_analysis::Slower::Playing => "Slower while music plays",
        lj_app_analysis::Slower::OnBattery => "Slower on battery",
        lj_app_analysis::Slower::PlayingOnBattery => "Slower while music plays on battery",
    }
}
pub const ANALYSIS_STOPPED: &str = "Analysis stopped";
pub const ANALYSIS_PAUSE: &str = "Pause";
pub const ANALYSIS_CONTINUE: &str = "Continue";
pub const ANALYSIS_SHOW: &str = "Show";
pub const ANALYSIS_PROBLEMS: &str = "Analysis problems";
pub const ANALYSIS_PROBLEMS_BODY: &str =
    "Tracks SMART could not analyse. Your music stays playable.";
pub const ANALYSIS_SIDEBAR_PAUSED: &str = "Analysis paused";
pub const SET_PRIVACY: &str = "Privacy and data";
pub const SET_PRIVACY_SUB: &str = "Listening history and recent searches";
pub const SET_ABOUT: &str = "About LatentJam";
pub const SET_ABOUT_SUB: &str = "License and source code";
pub const EQUALIZER: &str = "Equalizer";
pub const EQ_NOTE: &str = "Choose a preset to turn it on, or adjust the bands to your taste.";
pub const PRESETS: &str = "Presets";
pub const PRESET_NAMES: [&str; 5] = ["Flat", "Bass", "Treble", "Vocal", "Electronic"];
pub const FREQ_RESPONSE: &str = "Frequency response";
pub const FREQ_NOTE: &str = "Frequency in Hz \u{b7} gain in dB";
pub const BASS: &str = "Bass";
pub const OUTPUT_LEVEL: &str = "Output level";
pub const OUTPUT_LEVEL_NOTE: &str =
    "Lowers everything that plays, before the equalizer: room for raised bands without clipping.";
pub const TRANSITIONS: &str = "Smooth transitions";
pub const TRANSITIONS_NOTE: &str = "The end of a track overlaps the start of the next";
pub const TRANSITIONS_OFF: &str = "Off";
pub const GAPLESS_NOTE: &str =
    "With transitions off, albums made to play without gaps play without gaps.";
pub const FOLDERS_IN_LIBRARY: &str = "Music folders";
pub const REMOVE_FOLDER: &str = "Remove folder";
pub const FOLDER_REMOVE_NOTE: &str =
    "Removing a folder only stops LatentJam reading it; its files stay where they are.";
pub const HIDDEN_TRACKS: &str = "Hidden tracks";
pub const HIDDEN_TRACKS_BODY: &str =
    "Tracks hidden only in LatentJam. Restore any track without changing its file.";
pub const HIDDEN_TRACKS_EMPTY: &str = "No tracks are hidden in LatentJam.";
pub const RESTORE_HIDDEN: &str = "Restore hidden tracks";
pub const LISTENING_HISTORY: &str = "Listening history";
pub const HISTORY_BODY: &str =
    "Remember plays and skips on this device for For You and SMART recommendations.";
pub const HISTORY_OFF_BODY: &str =
    "Stop saving new listening activity. What should happen to the history already on this device?";
pub const KEEP_EXISTING: &str = "Keep existing";
pub const DELETE_EXISTING: &str = "Delete existing";
pub const CLEAR_HISTORY: &str = "Clear listening history";
pub const CLEAR_HISTORY_BODY: &str =
    "Remove play and skip data used to personalize recommendations.";
pub const CLEAR_HISTORY_CONFIRM: &str =
    "Clear all listening history? Recommendations will start learning your taste again.";
pub const HISTORY_EMPTY: &str = "No listening history";
pub const REMEMBER_SEARCHES: &str = "Recent searches";
pub const REMEMBER_SEARCHES_BODY: &str = "Show what you searched for before you type.";
pub const ON_DEVICE: &str = "On-device data";
pub const ON_DEVICE_BODY: &str = "Your library, listening history and SMART data stay on this device. LatentJam has no account and sends none of this to a server.";
pub const ABOUT_BODY: &str =
    "An on-device music player. Free software under the Apache License 2.0.";
pub const ABOUT_LICENSES: &str = "The icons are Material Symbols (Apache-2.0) and the font is Roboto (SIL Open Font License 1.1). Every component and its license is listed under Third-party licenses.";
/// About's buttons, each opening a file installed with the app.
pub const DOC_LICENSE: &str = "License";
pub const DOC_THIRD_PARTY: &str = "Third-party licenses";
pub const DOC_TEXTS: &str = "License texts";
pub const DOC_RUST: &str = "Rust standard library notices";
pub const DOC_MODEL: &str = "Model license";
/// The tooltip of a button whose file this copy does not have (a run from the source code).
pub const DOC_MISSING: &str = "This copy of LatentJam was installed without this file.";
pub const DOC_OPEN_FAILED: &str = "Could not open the file.";
pub const SOURCE: &str = "Source code: github.com/Nikita-sud/latentjam";

pub fn listens(n: usize) -> String {
    if n == 1 {
        "1 listen".to_string()
    } else {
        format!("{n} listens")
    }
}

pub fn folders_line(folders: usize, tracks: usize) -> String {
    let f = if folders == 1 {
        "1 folder".to_string()
    } else {
        format!("{folders} folders")
    };
    if folders == 0 {
        return self::tracks(tracks);
    }
    format!("{f} \u{2022} {}", self::tracks(tracks))
}

pub fn folders_count(n: usize) -> String {
    if n == 1 {
        "1 folder".to_string()
    } else {
        format!("{n} folders")
    }
}

pub fn favorites_added(n: usize) -> String {
    if n == 1 {
        "Added 1 track to favorites".to_string()
    } else {
        format!("Added {n} tracks to favorites")
    }
}

pub fn favorites_removed(n: usize) -> String {
    if n == 1 {
        "Removed 1 track from favorites".to_string()
    } else {
        format!("Removed {n} tracks from favorites")
    }
}

pub fn hidden(n: usize) -> String {
    if n == 1 {
        "Removed from LatentJam".to_string()
    } else {
        format!("{n} tracks removed from LatentJam")
    }
}

pub fn playlist_created(name: &str) -> String {
    format!("Created \u{201c}{name}\u{201d}")
}
pub fn playlist_deleted(name: &str) -> String {
    format!("Deleted \u{201c}{name}\u{201d}")
}
pub fn added_to_playlist(name: &str) -> String {
    format!("Added to \u{201c}{name}\u{201d}")
}
pub fn removed_from_playlist(name: &str) -> String {
    format!("Removed from \u{201c}{name}\u{201d}")
}
pub fn playlist_missing(n: usize) -> String {
    if n == 1 {
        "1 track in this playlist is not on this computer.".to_string()
    } else {
        format!("{n} tracks in this playlist are not on this computer.")
    }
}
pub fn bulk_files(n: usize) -> String {
    if n == 1 {
        "1 file".to_string()
    } else {
        format!("{n} files")
    }
}
pub fn bulk_refused(n: usize) -> String {
    if n == 1 {
        "1 file can't be edited and is left as it is.".to_string()
    } else {
        format!("{n} files can't be edited and are left as they are.")
    }
}
pub fn bulk_result(saved: usize, of: usize) -> String {
    format!("Saved {saved} of {of}.")
}
/// "N of M · about X min left" (the phone's notification line), or "N of M" before there is a
/// pace.
pub fn analysis_progress(done: usize, total: usize, minutes: Option<u32>) -> String {
    match minutes {
        Some(m) => format!("{done} of {total} \u{b7} about {m} min left"),
        None => format!("{done} of {total}"),
    }
}

/// "N of M tracks analysed".
pub fn analysis_done(done: usize, total: usize) -> String {
    format!("{done} of {total} tracks analysed")
}

/// "Paused by you · N of M analysed".
pub fn analysis_paused(done: usize, total: usize) -> String {
    format!("Paused by you \u{b7} {done} of {total} analysed")
}

/// "Could not analyse: N".
pub fn analysis_failed(n: usize) -> String {
    format!("Could not analyse: {n}")
}

/// The sidebar's line while the analysis runs: "Analysing · N of M".
pub fn analysis_sidebar(done: usize, total: usize) -> String {
    format!("Analysing \u{b7} {done} of {total}")
}

pub fn hidden_count(n: usize) -> String {
    if n == 1 {
        "1 hidden track".to_string()
    } else {
        format!("{n} hidden tracks")
    }
}
pub fn comparison(delta_ms: i64, days: i32) -> String {
    let t = duration_words(delta_ms.abs());
    if delta_ms > 0 {
        format!("{t} more than the previous {days} days")
    } else if delta_ms < 0 {
        format!("{t} less than the previous {days} days")
    } else {
        format!("Same listening time as the previous {days} days")
    }
}
pub fn comparison_first(days: i32) -> String {
    format!("No listening in the previous {days} days")
}
/// "41 h 12 min", "52 min", "< 1 min".
pub fn duration_words(ms: i64) -> String {
    let min = ms / 60_000;
    if min < 1 {
        return "< 1 min".to_string();
    }
    let (h, m) = (min / 60, min % 60);
    match (h, m) {
        (0, m) => format!("{m} min"),
        (h, 0) => format!("{h} h"),
        (h, m) => format!("{h} h {m} min"),
    }
}
pub fn on_days(days: i32, plays: i32) -> String {
    let d = if days == 1 {
        "on 1 day".to_string()
    } else {
        format!("on {days} days")
    };
    format!("{d} \u{b7} {}", listens(plays.max(0) as usize))
}
pub fn week_days(n: i32) -> String {
    format!("On {n} of the last 7 days")
}
pub fn days_ago(n: i64) -> String {
    match n {
        0 => STATS_TODAY.to_string(),
        1 => "Yesterday".to_string(),
        n => format!("{n} days ago"),
    }
}
pub fn listened_caption(period: &str) -> String {
    format!("LISTENED \u{b7} {}", period.to_uppercase())
}
pub fn level_reserve(db: f32) -> String {
    format!("Level reserve: {}", db_words(db))
}
pub fn db_words(db: f32) -> String {
    let r = (db * 10.0).round() / 10.0;
    if r == 0.0 {
        "0 dB".to_string()
    } else if r < 0.0 {
        format!("\u{2212}{} dB", trim_num(-r))
    } else {
        format!("+{} dB", trim_num(r))
    }
}
fn trim_num(v: f32) -> String {
    let s = format!("{v:.1}");
    s.strip_suffix(".0").map(str::to_string).unwrap_or(s)
}
pub fn seconds(n: i32) -> String {
    format!("{n} s")
}
pub fn version_line(v: &str) -> String {
    format!("Version {v}")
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
