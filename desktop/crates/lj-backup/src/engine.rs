// Copyright (c) 2026 LatentJam Project
// SPDX-License-Identifier: Apache-2.0

// Kotlin: app/LocalBackup.kt — LocalBackupService (capture, restore, heldOnThisDevice,
// mergeFavorites, mergeHistoryLog, mergePlaylists), mergedFavorites; app/PlaylistTrackReorder.kt
// (mergePlaylistOccurrences).

//! What a backup holds and what a restore makes of this device's files, computed in memory from
//! the files' bytes as they were read. Nothing here touches the disk: [`crate::device`] reads the
//! files and commits what this module returns, all of it or none.

use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet};
use std::hash::{Hash, Hasher};
use std::io;
use std::sync::Arc;

use lj_history::favorite_times;
use lj_history::files::{names, MemoryLinesStore};
use lj_history::linked::{LinkedMap, LinkedSet};
use lj_history::recent_searches::{self, RecentSearches};
use lj_history::smart_exclusions::{SmartExclusionState, SmartExclusions};
use lj_history::{kotlin, HistoryStore, ListenEvent, ListenReader, ListeningHistory, TrackId};
use lj_library::playlist::{
    reconcile_playlist_added_order, PlaylistSerializer, PLAYLISTS_FILE_NAME,
};
use lj_library::{AlbumSort, DefaultPlaylists, Playlist, PlaylistStore, SongSort, TrackDescriptor};

use crate::codec::{
    self, BackupListen, BackupPlaylist, Snapshot, TrackReference, MAX_HISTORY_EVENTS,
};
use crate::dismissals;
use crate::eq_presets;
use crate::merges::{self, MergeMap, DUPLICATE_MERGES_FILE};
use crate::output_levels;
use crate::resolve::{length_once_misread, Resolver};
use crate::settings::{
    sanitize_artist_variety, sanitize_smart_queue_length, song_sort_in_backup_form, BackupSettings,
    CloudStrength, GroupSortOrders, PageLayout, PlayerBackground, ShapeStyle, SortChoice,
    StartPage, ThemeMode, TrackColorMode, CUSTOM_ACCENT_PALETTE, MAX_CROSSFADE_SECONDS,
};
use crate::{BackupError, BackupLibrary};

/// The duplicate finder's verdicts, in the phone's payload (`AppSettings` keeps it as a string).
pub const DUPLICATE_DISMISSALS_FILE: &str = "duplicate_dismissals.txt";
/// The phone settings the desktop has no switch for, kept as a settings-only backup document so a
/// backup this desktop writes gives them back to the phone.
pub const BACKUP_SETTINGS_FILE: &str = "backup_settings.txt";
/// The settings a restore left for the window and the player to take. It is written
/// with the restore's other files, in the same commit, so a restore a stop interrupted and
/// [`crate::device::recover`] finished at the next start leaves it too; the window takes it then
/// (or at once, after a restore that was not interrupted) and removes it once its own settings
/// and the player's are on disk ([`crate::settings_taken`]). The desktop's own: never in a backup.
pub const PENDING_SETTINGS_FILE: &str = "backup_settings.pending";

/// Every file of the data folder a backup reads or a restore may write.
pub const FILES: [&str; 11] = [
    PLAYLISTS_FILE_NAME,
    names::FAVORITES,
    // When each heart was given: carried and restored with the favourites.
    names::FAVORITE_TIMES,
    names::LISTENING_HISTORY,
    names::RECENT_SEARCHES,
    lj_library::hidden_tracks::HIDDEN_TRACKS_FILE_NAME,
    names::SMART_EXCLUSIONS,
    DUPLICATE_DISMISSALS_FILE,
    BACKUP_SETTINGS_FILE,
    PENDING_SETTINGS_FILE,
    // Read only: where the duplicate finder's merged copies went (see `merged_copy_survivors`).
    DUPLICATE_MERGES_FILE,
];

/// The files as read: name to bytes, `None` for a file that does not exist.
pub type Files = BTreeMap<&'static str, Option<Vec<u8>>>;

/// Import behaviour (`LocalBackupRestoreMode`).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum RestoreMode {
    /// Adds the backup's state to this device's.
    Merge,
    /// Makes this device's state the backup's.
    Replace,
}

/// The sections a restore applies, each on its own (`LocalBackupSections`); all by default.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct Sections {
    pub settings: bool,
    pub playlists: bool,
    pub listening_history: bool,
    pub recent_searches: bool,
    pub hidden_tracks: bool,
    pub smart_exclusions: bool,
    /// From backup v9; an older file carries no favourites, and the current ones stay.
    pub favorites: bool,
    /// The duplicate finder's "Not duplicates", from v9 like the favourites.
    pub duplicate_decisions: bool,
}

impl Default for Sections {
    fn default() -> Self {
        Sections {
            settings: true,
            playlists: true,
            listening_history: true,
            recent_searches: true,
            hidden_tracks: true,
            smart_exclusions: true,
            favorites: true,
            duplicate_decisions: true,
        }
    }
}

/// One section of a restore (`LocalBackupSection`).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub enum Section {
    Playlists,
    ListeningHistory,
    RecentSearches,
    HiddenTracks,
    SmartExclusions,
    Favorites,
    DuplicateDecisions,
    Settings,
}

/// What a restore applied (`LocalBackupRestoreReport`), plus the settings the desktop must take.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct RestoreReport {
    /// In the order the phone applies them.
    pub completed_sections: Vec<Section>,
    pub resolved_track_references: usize,
    /// References no track of this library matched: what they named was left out.
    /// Of the references the restored sections name, those that matched no track.
    pub unresolved_track_references: usize,
    pub playlists_applied: usize,
    pub listening_events_applied: usize,
    pub recent_searches_applied: usize,
    pub hidden_tracks_applied: usize,
    pub smart_track_exclusions_applied: usize,
    pub smart_artist_exclusions_applied: usize,
    /// Restored hearts that matched a track here; 0 for a file older than v9.
    pub favorites_applied: usize,
    /// Restored verdicts the store keeps, each with at least two matched tracks; 0 before v9.
    pub duplicate_decisions_applied: usize,
    /// Restored verdicts with two matched tracks the store could not keep.
    pub duplicate_decisions_not_kept: usize,
    /// With the settings section: what the backup brings for them, to apply to the desktop's own
    /// as they are by then ([`RestoredSettings::over`]).
    pub settings: Option<RestoredSettings>,
    /// The sections a replace left as they were, in the order they are applied: the file has
    /// nothing for them (no record; only kept lines, read before every list, with no record of a
    /// later kind after them) while this device holds data in them, and does not count its
    /// records ([`Snapshot::complete`]), so it cannot show it was not cut short there.
    pub sections_kept: Vec<Section>,
    /// The section a replace merged instead, the device keeping what the file lacks there: the
    /// file does not count its records, so a cut at the end of a line could have shortened the
    /// section its last record is in ([`Snapshot::last_record`]), and the file cannot show it was
    /// not cut short there. At most one; only one this device holds data in.
    pub sections_merged: Vec<Section>,
}

/// The settings the desktop has a switch for, as the backup speaks of them. The UI hands its
/// current ones to export and restore, and applies what a restore returns to them.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct DesktopSettings {
    pub theme: ThemeMode,
    /// The corner shape ("round", "soft", "sharp"): the phone's look carries it.
    pub shape: ShapeStyle,
    pub song_sort: SortChoice<SongSort>,
    pub album_sort: SortChoice<AlbumSort>,
    /// An artist page's albums (`artistAlbumSort`); `None` while never chosen on the desktop:
    /// the one a phone's backup brought is kept.
    pub artist_album_sort: Option<SortChoice<AlbumSort>>,
    /// Artists, Genres and Folders A to Z or Z to A (`groupSortOrders`); `None` as above.
    pub group_sort_orders: Option<GroupSortOrders>,
    pub save_listening_history: bool,
    pub remember_searches: bool,
    /// Folders marked "show as an album", by their `volume:path` key.
    pub album_folders: BTreeSet<String>,
    pub smart_enabled: bool,
    /// 10, 20 or 40.
    pub smart_queue_length: i32,
    /// 0..=4.
    pub artist_variety: i32,
    pub learn_from_habits: bool,
    /// The player's crossfade, 0..=12 seconds.
    pub crossfade_seconds: i32,
    /// The player's "Volume normalization" (`normalizeVolume`).
    pub normalize_volume: bool,
    /// The player's "Smart crossfade" (`adaptiveCrossfade`).
    pub adaptive_crossfade: bool,
    /// "Include novelty mixes" (`includeNoveltyMixes`).
    pub include_novelty_mixes: bool,
    /// The equalizer curves saved under names of their own (`customEqualizerPresets`).
    pub custom_equalizer_presets: Vec<eq_presets::CustomEqualizerPreset>,
    /// How the pages of the playlists and of Favorites are ordered.
    pub playlist_orders: lj_library::PlaylistSortOrders,
    /// The output levels set by hand here ([`output_levels`]). In what
    /// [`RestoredSettings::over`] returns: the file's, for the player to fold into its own (per
    /// output the lower of the two).
    pub output_levels: Option<String>,
    /// Player colors (`trackColorMode`).
    pub track_color_mode: TrackColorMode,
    /// The look's custom colour (one of [`crate::settings::CUSTOM_ACCENT_PALETTE`]), Pure black,
    /// the cloud's strength and the player's background (`Appearance`).
    pub custom_accent: i64,
    pub pure_black: bool,
    pub cloud: CloudStrength,
    pub player_background: PlayerBackground,
    /// The browse pages' order, with the pages the phone switches off (`pageLayout`), and the
    /// page the app opens on (`startPage`).
    pub page_layout: PageLayout,
    pub start_page: StartPage,
}

/// `settings` with every value the desktop holds taken from `desktop`, in the form the phone
/// reads: a Tracks order by date modified travels as date added, out-of-range numbers snap into
/// range.
pub fn with_desktop(mut settings: BackupSettings, desktop: &DesktopSettings) -> BackupSettings {
    settings.theme_mode = desktop.theme;
    settings.appearance.shape = desktop.shape;
    settings.track_color_mode = desktop.track_color_mode;
    // An accent outside the palette is not one the phone reads back: the palette's first, as
    // `decodeAppearance` would make it.
    settings.appearance.custom_accent = if CUSTOM_ACCENT_PALETTE.contains(&desktop.custom_accent) {
        desktop.custom_accent
    } else {
        CUSTOM_ACCENT_PALETTE[0]
    };
    settings.appearance.pure_black = desktop.pure_black;
    settings.appearance.cloud = desktop.cloud;
    settings.appearance.player_background = desktop.player_background;
    settings.page_layout = desktop.page_layout.normalized();
    settings.start_page = desktop.start_page;
    settings.song_sort = song_sort_in_backup_form(desktop.song_sort);
    settings.album_sort = desktop.album_sort;
    if let Some(chosen) = desktop.artist_album_sort {
        settings.artist_album_sort = chosen;
    }
    if let Some(chosen) = desktop.group_sort_orders {
        settings.group_sort_orders = chosen;
    }
    settings.save_listening_history = desktop.save_listening_history;
    settings.remember_searches = desktop.remember_searches;
    settings.album_folders = Some(desktop.album_folders.clone());
    settings.smart_enabled = Some(desktop.smart_enabled);
    settings.smart_queue_length = sanitize_smart_queue_length(desktop.smart_queue_length);
    settings.artist_variety = sanitize_artist_variety(desktop.artist_variety);
    settings.learn_from_habits = Some(desktop.learn_from_habits);
    settings.crossfade_seconds = desktop.crossfade_seconds.clamp(0, MAX_CROSSFADE_SECONDS);
    settings.normalize_volume = desktop.normalize_volume;
    settings.adaptive_crossfade = Some(desktop.adaptive_crossfade);
    settings.include_novelty_mixes = desktop.include_novelty_mixes;
    // As the phone's export: always the list, an empty one too (LocalBackup.kt:1249).
    settings.custom_equalizer_presets = Some(desktop.custom_equalizer_presets.clone());
    settings.playlist_orders = Some(desktop.playlist_orders.clone());
    // An output of another device keeps the level a restored backup brought for it.
    settings.output_levels = output_levels::over(
        desktop.output_levels.as_deref(),
        settings.output_levels.as_deref(),
    );
    settings
}

fn text(files: &Files, name: &str) -> String {
    match files.get(name).and_then(Option::as_ref) {
        Some(bytes) => String::from_utf8_lossy(bytes).into_owned(),
        None => String::new(),
    }
}

/// The listening history's file as it was read. Never as lines: it is the longest of the files.
fn log(files: &Files) -> &[u8] {
    files
        .get(names::LISTENING_HISTORY)
        .and_then(Option::as_deref)
        .unwrap_or_default()
}

/// Lines as the JVM's `readLines` and the desktop stores read them.
fn lines(files: &Files, name: &str) -> Vec<String> {
    let mut out = Vec::new();
    if let Some(bytes) = files.get(name).and_then(Option::as_ref) {
        kotlin::jvm_lines(bytes, |line| out.push(line.to_owned()));
    }
    out
}

/// The phone settings kept beside the desktop's data, or the defaults of a phone never changed
/// (and of a file this build cannot read: [`settings_file_readable`]).
fn stored_settings(files: &Files) -> BackupSettings {
    files
        .get(BACKUP_SETTINGS_FILE)
        .and_then(Option::as_ref)
        .and_then(|bytes| decode_settings(bytes))
        .unwrap_or_else(BackupSettings::phone_defaults)
}

fn decode_settings(bytes: &[u8]) -> Option<BackupSettings> {
    let text = std::str::from_utf8(bytes).ok()?;
    codec::decode(text).ok().map(|s| s.settings)
}

/// Whether [`BACKUP_SETTINGS_FILE`]'s bytes read as settings here. One that does not (damaged, or
/// a later build's) is read as the defaults, so a restore of the settings, which writes the file
/// from what it read, would write those defaults over it: it is kept aside first.
pub fn settings_file_readable(bytes: &[u8]) -> bool {
    decode_settings(bytes).is_some()
}

fn settings_document(settings: &BackupSettings) -> Result<Vec<u8>, BackupError> {
    Ok(codec::encode(&Snapshot::empty(0, settings.clone()))?.into_bytes())
}

/// What a restore brings for the settings: the values the backup says, and how they join the ones
/// held here. [`RestoredSettings::over`] applies them to the settings as they are at that moment,
/// so what was changed while the restore ran, and the backup does not speak of, stays.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct RestoredSettings {
    /// The backup's, with each playlist called by the id it has here. `None` where the backup
    /// does not say.
    pub file: BackupSettings,
    /// The backup has no look (it is from before v11).
    pub without_look: bool,
    /// A merge: the marked folders and the equalizer presets join the ones here.
    pub merge_lists: bool,
    /// The playlists' orders join the ones here: not every playlist here is the backup's.
    pub merge_orders: bool,
}

/// How the settings of [`PENDING_SETTINGS_FILE`] join the ones here, as a pair of the note's look:
/// the words of those that hold, with commas between. A note without it (an earlier version's)
/// holds the whole result of its restore, and every value of it is taken as it is.
const JOIN_KEY: &str = "restore";
const WITHOUT_LOOK: &str = "without_look";
const MERGE_LISTS: &str = "merge_lists";
const MERGE_ORDERS: &str = "merge_orders";

impl RestoredSettings {
    /// The desktop's settings `now` with the backup's applied. What the backup says wins; the
    /// lists of a merge are joined; what it does not say stays as it is.
    pub fn over(&self, now: &DesktopSettings) -> DesktopSettings {
        let file = &self.file;
        let mut applied = now.clone();
        applied.save_listening_history = file.save_listening_history;
        applied.remember_searches = file.remember_searches;
        applied.theme = file.theme_mode;
        // Always restored: older files carry the default layout (LocalBackup.kt restores it so).
        applied.page_layout = file.page_layout.clone();
        applied.start_page = file.page_layout.resolve_start_page(file.start_page);
        applied.track_color_mode = file.track_color_mode;
        applied.smart_queue_length = file.smart_queue_length;
        applied.include_novelty_mixes = file.include_novelty_mixes;
        applied.normalize_volume = file.normalize_volume;
        applied.crossfade_seconds = file.crossfade_seconds;
        applied.artist_variety = file.artist_variety;
        applied.song_sort = file.song_sort;
        applied.album_sort = file.album_sort;
        applied.artist_album_sort = Some(file.artist_album_sort);
        applied.group_sort_orders = Some(file.group_sort_orders);
        // A backup from before v11 has no look: restoring it keeps the one chosen since.
        if !self.without_look {
            applied.shape = file.appearance.shape;
            applied.custom_accent = file.appearance.custom_accent;
            applied.pure_black = file.appearance.pure_black;
            applied.cloud = file.appearance.cloud;
            applied.player_background = file.appearance.player_background;
        }
        // Switches a file does not speak of stay as they are.
        if let Some(habits) = file.learn_from_habits {
            applied.learn_from_habits = habits;
        }
        if let Some(adaptive) = file.adaptive_crossfade {
            applied.adaptive_crossfade = adaptive;
        }
        if let Some(smart) = file.smart_enabled {
            applied.smart_enabled = smart;
        }
        if let Some(restored) = &file.album_folders {
            applied.album_folders = if self.merge_lists {
                now.album_folders.union(restored).cloned().collect()
            } else {
                restored.clone()
            };
        }
        // A list the listener built, as the marked folders: a merge keeps the desktop's and adds
        // the file's other names, a replace takes the file's; a file from 0.9.7 or older says
        // nothing (LocalBackup.kt:1486-1496).
        if let Some(restored) = &file.custom_equalizer_presets {
            applied.custom_equalizer_presets = if self.merge_lists {
                eq_presets::merged(&now.custom_equalizer_presets, restored)
            } else {
                restored.clone()
            };
        }
        if let Some(restored) = &file.playlist_orders {
            applied.playlist_orders = if self.merge_orders {
                now.playlist_orders.merged(restored)
            } else {
                restored.clone()
            };
        }
        // In both modes the lower level wins per output: a restore never makes an output louder.
        // The player folds the file's in (LocalBackup.kt:1483-1485).
        applied.output_levels = file.output_levels.clone();
        applied
    }
}

/// [`PENDING_SETTINGS_FILE`]'s bytes: `restored` as a settings-only backup document.
fn pending_document(restored: &RestoredSettings) -> Result<Vec<u8>, BackupError> {
    let words: Vec<&str> = [
        (restored.without_look, WITHOUT_LOOK),
        (restored.merge_lists, MERGE_LISTS),
        (restored.merge_orders, MERGE_ORDERS),
    ]
    .into_iter()
    .filter_map(|(holds, word)| holds.then_some(word))
    .collect();
    let mut settings = restored.file.clone();
    settings.other_look_pairs = vec![format!("{JOIN_KEY}={}", words.join(","))];
    settings_document(&settings)
}

/// What [`PENDING_SETTINGS_FILE`] holds; `None` for bytes this build does not read.
pub fn pending_settings_of(bytes: &[u8]) -> Option<RestoredSettings> {
    let mut file = decode_settings(bytes)?;
    let pairs = std::mem::take(&mut file.other_look_pairs);
    let words: Vec<&str> = pairs
        .iter()
        .filter_map(|pair| pair.strip_prefix(JOIN_KEY)?.strip_prefix('='))
        .flat_map(|value| value.split(','))
        .collect();
    Some(RestoredSettings {
        without_look: words.contains(&WITHOUT_LOOK),
        merge_lists: words.contains(&MERGE_LISTS),
        merge_orders: words.contains(&MERGE_ORDERS),
        file,
    })
}

/// An in-memory [`PlaylistStore`] over the lines of `playlists.txt`.
struct MemoryPlaylists {
    lines: Vec<String>,
}

impl PlaylistStore for MemoryPlaylists {
    fn read(&mut self) -> io::Result<Vec<String>> {
        Ok(self.lines.clone())
    }

    fn write(&mut self, lines: &[String]) -> io::Result<()> {
        self.lines = lines.to_vec();
        Ok(())
    }
}

/// The device's stores, loaded from the files' bytes.
struct Stores {
    playlists: DefaultPlaylists<MemoryPlaylists>,
    favorites: lj_history::favorites::Favorites<MemoryLinesStore>,
    searches: RecentSearches<MemoryLinesStore>,
    hidden: BTreeSet<String>,
    exclusions: SmartExclusions<MemoryLinesStore>,
    dismissals: Option<String>,
    merges: Option<String>,
}

impl Stores {
    fn load(files: &Files) -> Result<Stores, BackupError> {
        let playlists = DefaultPlaylists::new(MemoryPlaylists {
            lines: lj_library::playlist::read_lines(&text(files, PLAYLISTS_FILE_NAME)),
        });
        let searches = match files.get(names::RECENT_SEARCHES).and_then(Option::as_ref) {
            // A later version's searches are left out; everything else is still backed up.
            Some(bytes) => recent_searches::decode_stored(&String::from_utf8_lossy(bytes))
                .unwrap_or_else(|e| {
                    eprintln!("[backup] recent searches: {e}");
                    Vec::new()
                }),
            None => Vec::new(),
        };
        let hidden = match files
            .get(lj_library::hidden_tracks::HIDDEN_TRACKS_FILE_NAME)
            .and_then(Option::as_ref)
        {
            Some(bytes) => lj_library::hidden_tracks::decode(&String::from_utf8_lossy(bytes)),
            None => BTreeSet::new(),
        };
        Ok(Stores {
            playlists,
            favorites: lj_history::favorites::Favorites::new(MemoryLinesStore::new(lines(
                files,
                names::FAVORITES,
            ))),
            searches: RecentSearches::new(MemoryLinesStore::new(searches)),
            hidden,
            exclusions: SmartExclusions::new(MemoryLinesStore::new(lines(
                files,
                names::SMART_EXCLUSIONS,
            ))),
            dismissals: files
                .get(DUPLICATE_DISMISSALS_FILE)
                .and_then(Option::as_ref)
                .map(|b| String::from_utf8_lossy(b).into_owned()),
            merges: files
                .get(DUPLICATE_MERGES_FILE)
                .and_then(Option::as_ref)
                .map(|b| String::from_utf8_lossy(b).into_owned()),
        })
    }
}

/// Whether a log line is written in a format later than v6, told by its first field alone (the
/// listening history's own test: such a line is read as its v6 fields and kept verbatim).
fn is_later_history_format(line: &str) -> bool {
    line.split('|')
        .next()
        .and_then(|version| version.strip_prefix('v'))
        .is_some_and(|rest| kotlin::to_int(rest).unwrap_or(0) > 6)
}

/// Whether the listening history keeps `line` as it is: a line it cannot read (`event` is none; an
/// empty one aside, which it drops), or a later format's, unknown fields and all.
fn is_kept_history_line(line: &str, event: Option<&ListenEvent>) -> bool {
    match event {
        Some(_) => is_later_history_format(line),
        None => !line.trim().is_empty(),
    }
}

/// The log as a backup carries it: its listens, oldest first, and the lines the history keeps as
/// they are, in file order. More than `max` listens are refused, and counted for the message.
fn captured_history(
    log: &[u8],
    max: usize,
) -> Result<(Vec<BackupListen>, Vec<String>), BackupError> {
    let mut reader = ListenReader::default();
    let line_breaks = log.iter().filter(|b| **b == b'\n').count();
    let mut listens = Vec::with_capacity((line_breaks + 1).min(max));
    let mut kept = Vec::new();
    let mut held = 0;
    kotlin::jvm_lines(log, |line| {
        let event = reader.read(line);
        if is_kept_history_line(line, event.as_ref()) {
            kept.push(line.to_owned());
        }
        let Some(event) = event else { return };
        held += 1;
        if held <= max {
            listens.push(BackupListen {
                track_reference_id: event.track_id.0,
                started_at_ms: event.started_at_ms,
                played_ms: event.played_ms,
                track_duration_ms: event.track_duration_ms,
                completed: event.completed,
                skipped: event.skipped,
                shuffle_mode: event.shuffle_mode,
                listened_ms: event.listened_ms,
                origin: event.origin,
            });
        }
    });
    if held > max {
        return Err(BackupError::TooManyListens { held, max });
    }
    Ok((listens, kept))
}

/// The log a restore writes the history over: the device's, read where it is, between the
/// backup's lines that join it. What the history writes goes into `written`.
struct RestoredLog<'a> {
    before: Vec<String>,
    log: &'a [u8],
    /// Of the device's lines, only those the history keeps as they are: a replace needs no others.
    kept_only: bool,
    after: Vec<String>,
    written: Vec<u8>,
}

impl HistoryStore for RestoredLog<'_> {
    fn append(&mut self, line: &str) -> io::Result<()> {
        self.written.extend_from_slice(line.as_bytes());
        self.written.push(b'\n');
        Ok(())
    }

    fn read_each(&mut self, consume: &mut dyn FnMut(&str)) -> io::Result<()> {
        self.before.iter().for_each(|line| consume(line));
        let mut reader = ListenReader::default();
        kotlin::jvm_lines(self.log, |line| {
            if !self.kept_only || is_kept_history_line(line, reader.read(line).as_ref()) {
                consume(line);
            }
        });
        self.after.iter().for_each(|line| consume(line));
        Ok(())
    }

    fn clear(&mut self) -> io::Result<()> {
        self.written.clear();
        Ok(())
    }
}

/// Whether the playlist store reads `line` as no playlist and keeps it as it is.
fn is_unread_playlist_line(line: &str) -> bool {
    !crate::kt::is_blank(line)
        && PlaylistSerializer::parse(line)
            .filter(|p| !crate::kt::is_blank(&p.id))
            .is_none()
}

/// `line`, a later format's log line, with its track field (the second, hex) now `track`'s.
fn history_line_with_track(line: &str, track: &str) -> String {
    let mut fields = line.splitn(3, '|');
    match (fields.next(), fields.next(), fields.next()) {
        (Some(version), Some(_), Some(rest)) => {
            format!("{version}|{}|{rest}", kotlin::encode_hex(track))
        }
        _ => line.to_owned(),
    }
}

/// The backup's kept lines that join the device's `log` before a restore, those it does not hold
/// yet: the ones that go before its lines, and the ones after. A later format's line goes before,
/// under the track its listen lands on here (gone with its listen when no track here matched), so
/// the listening history keeps it for that listen, the "H" record of which the restore brings as
/// well; unless a merge finds a later format's line of that listen on the device, which then
/// stays as it is (the merge keeps the device's copy of a listen both hold). A line no build here
/// reads goes after the device's, among the lines the history keeps unread.
fn joining_history_lines(
    log: &[u8],
    kept: &[String],
    track_of: &dyn Fn(&str) -> Option<String>,
    mode: RestoreMode,
) -> (Vec<String>, Vec<String>) {
    if kept.is_empty() {
        return Default::default();
    }
    let mut own_later: HashSet<ListenEvent> = HashSet::new();
    if mode == RestoreMode::Merge {
        kotlin::jvm_lines(log, |line| {
            if is_later_history_format(line) {
                own_later.extend(ListenEvent::parse(line).map(|event| merge_key(&event)));
            }
        });
    }
    let mut joining = Vec::new();
    let mut absent: HashSet<String> = HashSet::new();
    for line in kept {
        if line.trim().is_empty() {
            continue;
        }
        let line = match ListenEvent::parse(line) {
            None => line.clone(),
            Some(mut event) if is_later_history_format(line) => {
                let line = match track_of(event.track_id.as_str()) {
                    Some(track) if track == event.track_id.as_str() => line.clone(),
                    Some(track) => {
                        event.track_id = TrackId::new(&track);
                        history_line_with_track(line, &track)
                    }
                    None => continue,
                };
                if own_later.contains(&merge_key(&event)) {
                    continue;
                }
                line
            }
            // A line this build reads in full is its "H" record already.
            Some(_) => continue,
        };
        if absent.insert(line.clone()) {
            joining.push(line);
        }
    }
    kotlin::jvm_lines(log, |line| {
        absent.remove(line);
    });
    joining
        .into_iter()
        .filter(|line| absent.contains(line))
        .partition(|line| is_later_history_format(line))
}

/// The playlist store's lines a restore starts from: the device's own, then the backup's kept
/// lines it does not hold yet (the store writes them back after its playlists).
fn playlist_lines_with_kept(current: Vec<String>, kept: &[String]) -> Vec<String> {
    let mut present: HashSet<String> = current.iter().cloned().collect();
    let mut out = current;
    for line in kept {
        if is_unread_playlist_line(line) && present.insert(line.clone()) {
            out.push(line.clone());
        }
    }
    out
}

/// The lines of `smart_exclusions.txt` a restore starts from: the device's own, then the backup's
/// kept lines it does not hold yet (the store writes them back after its exclusions).
fn exclusion_lines_with_kept(current: Vec<String>, kept: &[String]) -> Vec<String> {
    let mut present: HashSet<String> = current.iter().cloned().collect();
    let mut out = current;
    for line in lj_history::smart_exclusions::unread_lines(kept) {
        if present.insert(line.clone()) {
            out.push(line);
        }
    }
    out
}

fn distinct_tracks(mut tracks: Vec<TrackDescriptor>) -> Vec<TrackDescriptor> {
    let mut seen = HashSet::new();
    tracks.retain(|t| seen.insert(t.id.clone()));
    tracks
}

/// `capture`: the snapshot of this device, as the phone builds it. The files are let go as they
/// are read: the history is not held twice while the rest is put together.
pub fn capture<L: BackupLibrary + ?Sized>(
    mut files: Files,
    library: &mut L,
    desktop: &DesktopSettings,
    created_at_ms: i64,
) -> Result<Snapshot, BackupError> {
    let (listening_history, kept_history_lines) =
        captured_history(log(&files), MAX_HISTORY_EVENTS)?;
    files.remove(names::LISTENING_HISTORY);
    let files = &files;
    let stores = Stores::load(files)?;
    let stored_playlists = stores.playlists.all()?;
    let searches = stores.searches.recent(usize::MAX)?;
    let exclusions = stores.exclusions.load()?;
    let hearts = stores.favorites.all()?;
    // The heart times of the current hearts, in the order they were first recorded (a time of a
    // track no longer hearted is one the program drops at its first look, and is not carried),
    // and the file's lines this build does not read, as they are.
    let (times, kept_heart_time_lines) =
        favorite_times::read_lines(lines(files, names::FAVORITE_TIMES));
    let hearted: HashSet<&str> = hearts.iter().map(|id| id.as_str()).collect();
    let heart_times: Vec<(String, i64)> = times
        .iter()
        .filter(|(id, _)| hearted.contains(id.as_str()))
        .map(|(id, at)| (id.as_str().to_owned(), *at))
        .collect();
    let verdicts = dismissals::verdicts(stores.dismissals.as_deref());
    // associateByIdValue: the last track of an id wins.
    let descriptors: HashMap<String, TrackDescriptor> = library
        .all_known_tracks()?
        .into_iter()
        .map(|t| (t.id.0.clone(), t))
        .collect();
    let merges = merges::decode(stores.merges.as_deref());
    let mut referenced: Vec<Arc<str>> = Vec::new();
    let mut known: HashSet<Arc<str>> = HashSet::new();
    // The one text of an id: a playlist names a song again in every row.
    let mut shared = |id: &str| -> Arc<str> {
        if let Some(id) = known.get(id) {
            return Arc::clone(id);
        }
        let id: Arc<str> = Arc::from(id);
        known.insert(Arc::clone(&id));
        referenced.push(Arc::clone(&id));
        id
    };
    let playlists = stored_playlists
        .into_iter()
        .map(|p| BackupPlaylist {
            id: p.id.into(),
            name: p.name.into(),
            created_at_ms: p.created_at_ms,
            track_reference_ids: p.track_ids.into_iter().map(|id| shared(&id)).collect(),
            include_in_smart: p.include_in_smart,
            added_track_reference_ids: p
                .added_track_ids
                .into_iter()
                .map(|id| shared(&id))
                .collect(),
        })
        .collect();
    for event in &listening_history {
        shared(&event.track_reference_id);
    }
    for id in &stores.hidden {
        shared(id);
    }
    for id in exclusions.track_ids.iter() {
        shared(id.as_str());
    }
    let favorite_track_reference_ids = hearts.iter().map(|id| shared(id.as_str())).collect();
    let duplicate_verdicts = verdicts
        .iter()
        .map(|verdict| verdict.iter().map(|id| shared(id)).collect())
        .collect();
    // Beside a merged copy the track it went into, though no list names it: a restore that finds
    // one of the two files only has to know that the copy alone was hidden (`named_tracks`).
    for id in &stores.hidden {
        let survivor = merges.survivor(id);
        if descriptors.contains_key(&survivor) {
            shared(&survivor);
        }
    }
    let tracks = referenced
        .iter()
        .map(|id| match descriptors.get(&**id) {
            Some(d) => TrackReference {
                original_id: id.clone(),
                title: d.title.as_deref().map(Arc::from),
                artist: d.artist.as_deref().map(Arc::from),
                album: d.album.as_deref().map(Arc::from),
                duration_ms: d.duration_ms,
            },
            None => TrackReference::bare(id.clone()),
        })
        .collect();
    let snapshot = Snapshot {
        format_version: codec::FORMAT_VERSION,
        created_at_ms,
        settings: with_desktop(stored_settings(files), desktop),
        tracks,
        playlists,
        listening_history,
        recent_searches: searches,
        hidden_track_reference_ids: stores.hidden.iter().cloned().collect(),
        smart_excluded_track_reference_ids: exclusions
            .track_ids
            .iter()
            .map(|id| id.as_str().to_owned())
            .collect(),
        smart_excluded_artists: exclusions.artists.clone(),
        favorite_track_reference_ids,
        duplicate_verdicts,
        kept_history_lines,
        kept_playlist_lines: lj_library::playlist::read_lines(&text(files, PLAYLISTS_FILE_NAME))
            .into_iter()
            .filter(|line| is_unread_playlist_line(line))
            .collect(),
        kept_exclusion_lines: lj_history::smart_exclusions::unread_lines(&lines(
            files,
            names::SMART_EXCLUSIONS,
        )),
        heart_times: Some(heart_times),
        kept_heart_time_lines,
        complete: true,
        last_record: None,
    };
    codec::validate(&snapshot)?;
    Ok(snapshot)
}

/// A restore's result before it is committed: the report and the new bytes of each file.
pub struct Plan {
    pub report: RestoreReport,
    pub writes: Vec<(&'static str, Vec<u8>)>,
}

/// `mergePlaylistOccurrences`: the greater occurrence count, existing rows unmoved.
fn merge_occurrences(existing: &[String], imported: &[String]) -> Vec<String> {
    let mut remaining: HashMap<&str, usize> = HashMap::new();
    for id in existing {
        *remaining.entry(id).or_insert(0) += 1;
    }
    let mut out = existing.to_vec();
    for id in imported {
        match remaining.get_mut(id.as_str()) {
            Some(count) if *count > 0 => *count -= 1,
            _ => out.push(id.clone()),
        }
    }
    out
}

/// The id a restored playlist, the `index`-th of the backup, takes instead of `id`, which is
/// `used`: `<id>-imported-<index + 1>`, with `-1` added until it is free (`mergePlaylists`).
fn unclashing_id(id: &str, index: usize, used: &dyn Fn(&str) -> bool) -> String {
    let mut candidate = format!("{id}-imported-{}", index + 1);
    while used(&candidate) {
        candidate.push_str("-1");
    }
    candidate
}

/// `mergePlaylists`: by id first, then by a name (ignoring case) no other has taken, else new.
/// A new one takes no id of `reserved` (those of the lines this build cannot read, which stay in
/// the file beside the playlists). `placed` gets the id each imported one has in the result.
fn merge_playlists(
    existing: Vec<Playlist>,
    imported: &[Playlist],
    reserved: &HashSet<String>,
    placed: &mut HashMap<String, String>,
) -> Vec<Playlist> {
    let mut result = existing;
    let stored_index_by_id: HashMap<String, usize> = result
        .iter()
        .enumerate()
        .map(|(i, p)| (p.id.clone(), i))
        .collect();
    let mut taken: HashSet<usize> = imported
        .iter()
        .filter_map(|p| stored_index_by_id.get(&p.id).copied())
        .collect();
    for (index, playlist) in imported.iter().enumerate() {
        let stored = stored_index_by_id.get(&playlist.id).copied().or_else(|| {
            (0..result.len()).find(|i| {
                !taken.contains(i) && kotlin::equals_ignore_case(&result[*i].name, &playlist.name)
            })
        });
        if let Some(stored) = stored {
            taken.insert(stored);
            let current = &result[stored];
            placed.insert(playlist.id.clone(), current.id.clone());
            let membership = merge_occurrences(&current.track_ids, &playlist.track_ids);
            let added = reconcile_playlist_added_order(
                &merge_occurrences(&current.added_track_ids, &playlist.added_track_ids),
                &membership,
            );
            let include = current.include_in_smart || playlist.include_in_smart;
            let current = &mut result[stored];
            current.track_ids = membership;
            current.added_track_ids = added;
            current.include_in_smart = include;
        } else {
            let used: HashSet<&str> = result
                .iter()
                .map(|p| p.id.as_str())
                .chain(reserved.iter().map(String::as_str))
                .collect();
            let unique = if !used.contains(playlist.id.as_str()) {
                playlist.id.clone()
            } else {
                unclashing_id(&playlist.id, index, &|id| used.contains(id))
            };
            let mut added = playlist.clone();
            placed.insert(playlist.id.clone(), unique.clone());
            added.id = unique;
            result.push(added);
            taken.insert(result.len() - 1);
        }
    }
    result
}

/// The lines of `favorite_times.txt` a restore of the favourites leaves, over the device's
/// `current` lines, `hearts` being the favourites it leaves. The backup's times land on the track
/// its heart lands on (`track_of`: as the hearts, a merged copy's on the kept track). Two times of
/// one heart (the device's and the backup's, or two of the backup's references that land on one
/// track) keep the earlier: a heart time says when the track was first hearted, which the earlier
/// one is; it is how a duplicate merge joins them too (`FavoriteTimes::move_times`), and merging
/// the same backup again changes nothing. A replace takes the backup's times alone, for the hearts
/// it leaves; one that does not say (a phone's: it carries none) keeps the device's times of the
/// hearts that stay. The device's lines this build does not read stay, and the backup's join them
/// after, each once, in both modes, as the listening log's.
fn restored_heart_times(
    snapshot: &Snapshot,
    mode: RestoreMode,
    current: Vec<String>,
    hearts: &[String],
    track_of: &dyn Fn(&str) -> Option<String>,
) -> Vec<String> {
    let hearted: HashSet<&str> = hearts.iter().map(String::as_str).collect();
    let (device, mut unread) = favorite_times::read_lines(current);
    let mut imported: LinkedMap<TrackId, i64> = LinkedMap::new();
    for (id, at) in snapshot.heart_times.iter().flatten() {
        let Some(track) = track_of(id).filter(|t| hearted.contains(t.as_str())) else {
            continue;
        };
        let earliest = imported.get_or_insert_with(TrackId::new(&track), || *at);
        *earliest = (*earliest).min(*at);
    }
    let times: LinkedMap<TrackId, i64> = match (mode, &snapshot.heart_times) {
        (RestoreMode::Replace, Some(_)) => imported,
        (RestoreMode::Replace, None) => device
            .iter()
            .filter(|(id, _)| hearted.contains(id.as_str()))
            .map(|(id, at)| (id.clone(), *at))
            .collect(),
        (RestoreMode::Merge, _) => {
            let mut out = device;
            for (id, at) in imported.iter() {
                let earliest = out.get(id).map_or(*at, |own| (*own).min(*at));
                out.insert(id.clone(), earliest);
            }
            out
        }
    };
    let mut present: HashSet<String> = unread.iter().cloned().collect();
    for line in &snapshot.kept_heart_time_lines {
        if present.insert(line.clone()) {
            unread.push(line.clone());
        }
    }
    favorite_times::write_lines(&times, &unread)
}

/// The rows of a backed-up playlist (its reference ids) on this device (`rowsHere`). Two
/// references that lead to one track are two copies of a song of which one is left: they are one
/// row, where the first of them stood. A song the listener put in twice is one reference twice,
/// and stays twice: a track gets as many rows as the reference that names it most often.
fn rows_here<T: AsRef<str>>(
    references: &[T],
    lookup: &dyn Fn(&str) -> Option<String>,
) -> Vec<String> {
    let mut named: HashMap<&str, usize> = HashMap::new();
    let mut rows: HashMap<String, usize> = HashMap::new();
    let mut out = Vec::new();
    for reference in references {
        let reference = reference.as_ref();
        let Some(track) = lookup(reference) else {
            continue;
        };
        let times = named.entry(reference).or_insert(0);
        *times += 1;
        let held = rows.entry(track.clone()).or_insert(0);
        if *times > *held {
            *held = *times;
            out.push(track);
        }
    }
    out
}

/// `mergedFavorites`: every current heart in place, the restored ones it lacked after them.
pub fn merged_favorites(current: &[TrackId], restored: &[TrackId]) -> Vec<TrackId> {
    let mut present: HashSet<&TrackId> = current.iter().collect();
    let mut out = current.to_vec();
    for id in restored {
        if present.insert(id) {
            out.push(id.clone());
        }
    }
    out
}

/// What tells two listens apart in a merge: the record without the pick surface and personal flag,
/// which a v11 backup does not carry, and without the place it was left at, which none does. Nor
/// the track's length where an earlier version may have misread it: a listen written with the
/// wrong one is the same listen. One taken from another service has that length for what was
/// played as well.
fn merge_key(event: &ListenEvent) -> ListenEvent {
    let mut key = event.clone();
    if let Some(origin) = key.origin.as_mut() {
        origin.pick_surface = None;
        origin.personal_changed = None;
    }
    key.left_at_ms = None;
    if length_once_misread(key.track_id.as_str()) {
        if event.is_imported() {
            key.played_ms = 0;
            key.completed = false;
            key.origin = None;
        }
        key.track_duration_ms = None;
    }
    key
}

/// A listen as a merge tells it from another: by its [`merge_key`].
struct Merged(Arc<ListenEvent>);

impl Hash for Merged {
    fn hash<H: Hasher>(&self, state: &mut H) {
        // No more than this: a hash may leave out what the comparison looks at.
        self.0.track_id.hash(state);
        self.0.started_at_ms.hash(state);
    }
}

impl PartialEq for Merged {
    fn eq(&self, other: &Self) -> bool {
        self.0 == other.0 || merge_key(&self.0) == merge_key(&other.0)
    }
}

impl Eq for Merged {}

/// `mergeHistoryLog`: the union, a listen identified by its [`merge_key`] (of two copies the
/// device's stays), ordered by start (stable: the device's before the file's). Those of `imported`
/// are made one at a time, so a log brought back to its device is not held a second time.
fn merge_history(
    existing: &[Arc<ListenEvent>],
    imported: impl Iterator<Item = ListenEvent>,
) -> Vec<Arc<ListenEvent>> {
    let mut seen: HashSet<Merged> = HashSet::with_capacity(existing.len());
    let mut out: Vec<Arc<ListenEvent>> = Vec::with_capacity(existing.len());
    for event in existing.iter().cloned().chain(imported.map(Arc::new)) {
        if seen.insert(Merged(Arc::clone(&event))) {
            out.push(event);
        }
    }
    out.sort_by_key(|e| e.started_at_ms);
    out
}

fn listen_event(event: &BackupListen, track: &TrackId) -> ListenEvent {
    ListenEvent {
        track_id: track.clone(),
        started_at_ms: event.started_at_ms,
        played_ms: event.played_ms,
        track_duration_ms: event.track_duration_ms,
        completed: event.completed,
        skipped: event.skipped,
        shuffle_mode: event.shuffle_mode.clone(),
        listened_ms: event.listened_ms,
        origin: event.origin.clone(),
        left_at_ms: None,
    }
}

/// `restoreLocked`: the report and the files' new bytes for `snapshot` over `files`.
pub fn plan_restore<L: BackupLibrary + ?Sized>(
    snapshot: &Snapshot,
    mode: RestoreMode,
    sections: &Sections,
    files: &Files,
    library: &mut L,
    desktop: &DesktopSettings,
) -> Result<Plan, BackupError> {
    codec::validate(snapshot)?;
    let stores = Stores::load(files)?;
    let (sections_kept, sections_merged) = if mode == RestoreMode::Replace && !snapshot.complete {
        (
            unproven_emptying(snapshot, sections, &stores, files)?,
            cut_section(snapshot, sections, &stores, files)?,
        )
    } else {
        (Vec::new(), Vec::new())
    };
    let sections = &without(sections, &sections_kept);
    // A section a replace merges instead (`sections_merged`): the device keeps what the file
    // lacks there.
    let mode_of = |section: Section| {
        if sections_merged.contains(&section) {
            RestoreMode::Merge
        } else {
            mode
        }
    };
    let current_tracks = distinct_tracks(library.all_known_tracks()?);
    let resolver = Resolver::new(&current_tracks, &snapshot.tracks);
    let confirmed = resolver.resolve_all(&snapshot.tracks);
    // Matching none of the references is no evidence that the tracks are gone (a library that
    // did not answer): a replace that would drop them is refused before anything is applied.
    let new_sections = snapshot.carries_favorites_and_duplicate_decisions();
    let replaces_references = sections.playlists
        || sections.listening_history
        || sections.hidden_tracks
        || sections.smart_exclusions
        || (new_sections && (sections.favorites || sections.duplicate_decisions));
    let replace = mode == RestoreMode::Replace;
    if replace
        && replaces_references
        && !snapshot.tracks.is_empty()
        && confirmed.values().all(Option::is_none)
    {
        return Err(BackupError::LibraryUnavailable);
    }
    let mut resolved = confirmed;
    // The ids this device holds for tracks the library cannot show now. The lists that keep songs
    // out take such a copy as itself though another copy of its song is shown: found by its tags
    // it was taken for that one, and lost its mark.
    let mut held: HashSet<&str> = HashSet::new();
    if replace && replaces_references && resolver.ids_trusted() {
        let shown: HashSet<&str> = current_tracks.iter().map(|t| t.id.0.as_str()).collect();
        let kept_out = |id: &str| {
            snapshot.hidden_track_reference_ids.contains(id)
                || snapshot.smart_excluded_track_reference_ids.contains(id)
        };
        let unconfirmed: Vec<&str> = resolved
            .iter()
            .filter(|(id, track)| !shown.contains(**id) && (track.is_none() || kept_out(id)))
            .map(|(id, _)| *id)
            .collect();
        for id in held_on_this_device(&stores, log(files), &unconfirmed, library)? {
            held.insert(id);
            let track = resolved.entry(id).or_default();
            if track.is_none() {
                *track = Some(id.to_owned());
            }
        }
    }
    let lookup = |id: &str| -> Option<String> { resolved.get(id).cloned().flatten() };
    let kept_out_here = |id: &str| -> Option<String> {
        if held.contains(id) {
            Some(id.to_owned())
        } else {
            lookup(id)
        }
    };
    let merges = merges::decode(stores.merges.as_deref());
    let hidden_here = named_tracks(
        &snapshot.hidden_track_reference_ids,
        snapshot,
        &kept_out_here,
        &merges,
        None,
    );
    let survivor_of = merged_copy_survivors(
        &merges,
        mode_of(Section::HiddenTracks),
        sections,
        &stores,
        &current_tracks,
        &hidden_here,
    );

    let mut report = RestoreReport {
        completed_sections: Vec::new(),
        resolved_track_references: 0,
        unresolved_track_references: 0,
        playlists_applied: 0,
        listening_events_applied: 0,
        recent_searches_applied: 0,
        hidden_tracks_applied: 0,
        smart_track_exclusions_applied: 0,
        smart_artist_exclusions_applied: 0,
        favorites_applied: 0,
        duplicate_decisions_applied: 0,
        duplicate_decisions_not_kept: 0,
        settings: None,
        sections_kept,
        sections_merged: sections_merged.clone(),
    };
    let mut writes: Vec<(&'static str, Vec<u8>)> = Vec::new();

    // The ids the backup's playlists have here, and whether they are all there is.
    let mut placed: HashMap<String, String> = HashMap::new();
    let only_restored = sections.playlists && mode_of(Section::Playlists) == RestoreMode::Replace;
    if sections.playlists {
        let imported: Vec<Playlist> = snapshot
            .playlists
            .iter()
            .map(|b| Playlist {
                id: b.id.to_string(),
                name: b.name.to_string(),
                track_ids: merges::merged_list(
                    rows_here(&b.track_reference_ids, &lookup),
                    &*survivor_of,
                ),
                created_at_ms: b.created_at_ms,
                include_in_smart: b.include_in_smart,
                custom_artwork_ref: None,
                added_track_ids: merges::merged_list(
                    rows_here(&b.added_track_reference_ids, &lookup),
                    &*survivor_of,
                ),
            })
            .collect();
        let lines = playlist_lines_with_kept(
            lj_library::playlist::read_lines(&text(files, PLAYLISTS_FILE_NAME)),
            &snapshot.kept_playlist_lines,
        );
        // The ids the lines this build cannot read may hold: a playlist the merge adds takes none
        // of them, so no two lines of the file name one id.
        let unread_ids: HashSet<String> = lines
            .iter()
            .filter(|line| is_unread_playlist_line(line))
            .flat_map(|line| lj_library::playlist::ids_in_unread(line))
            .collect();
        report.playlists_applied = imported.len();
        let playlists = DefaultPlaylists::new(MemoryPlaylists { lines });
        playlists.update(|stored| match mode_of(Section::Playlists) {
            // A backup carries no cover: a playlist on this device keeps the one it has.
            RestoreMode::Replace => {
                let covers: HashMap<String, Option<String>> = stored
                    .into_iter()
                    .map(|p| (p.id, p.custom_artwork_ref))
                    .collect();
                // The device's unread lines stay beside the backup's playlists: one whose id such
                // a line may hold takes another, as a merge's new one does, so no two lines of
                // the file name one id.
                let mut used: HashSet<String> = imported
                    .iter()
                    .map(|p| p.id.clone())
                    .chain(unread_ids.iter().cloned())
                    .collect();
                imported
                    .into_iter()
                    .enumerate()
                    .map(|(index, mut p)| {
                        let own_id = p.id.clone();
                        p.custom_artwork_ref = covers.get(&p.id).cloned().flatten();
                        if unread_ids.contains(&p.id) {
                            p.id = unclashing_id(&p.id, index, &|id| used.contains(id));
                            used.insert(p.id.clone());
                        }
                        placed.insert(own_id, p.id.clone());
                        p
                    })
                    .collect()
            }
            RestoreMode::Merge => merge_playlists(stored, &imported, &unread_ids, &mut placed),
        })?;
        let lines = playlists.with_store(|s| std::mem::take(&mut s.lines));
        drop(playlists);
        writes.push((PLAYLISTS_FILE_NAME, lines.join("\n").into_bytes()));
        report.completed_sections.push(Section::Playlists);
    }

    if sections.favorites && new_sections {
        // Two references can name one track; the first, newer, keeps its place.
        let mut seen = HashSet::new();
        let imported: Vec<TrackId> = snapshot
            .favorite_track_reference_ids
            .iter()
            .filter_map(|id| lookup(id).map(|id| survivor_of(&id)))
            .filter(|id| seen.insert(id.clone()))
            .map(TrackId::new)
            .collect();
        match mode_of(Section::Favorites) {
            RestoreMode::Replace => stores.favorites.replace(&imported)?,
            RestoreMode::Merge => {
                let current = stores.favorites.all()?;
                let merged = merged_favorites(&current, &imported);
                if merged != current {
                    stores.favorites.replace(&merged)?;
                }
            }
        }
        let hearts = stores.favorites.all()?;
        writes.push((
            names::FAVORITES,
            lj_history::favorites::to_lines(&hearts)
                .join("\n")
                .into_bytes(),
        ));
        let hearts: Vec<String> = hearts.iter().map(|id| id.as_str().to_owned()).collect();
        let device_times = lines(files, names::FAVORITE_TIMES);
        let times = restored_heart_times(
            snapshot,
            mode_of(Section::Favorites),
            device_times.clone(),
            &hearts,
            &|id: &str| lookup(id).map(|id| survivor_of(&id)),
        );
        if times != device_times {
            writes.push((names::FAVORITE_TIMES, times.join("\n").into_bytes()));
        }
        report.favorites_applied = imported.len();
        report.completed_sections.push(Section::Favorites);
    }

    if sections.listening_history {
        // Where the listens of each reference land.
        let landing: HashMap<&str, TrackId> = snapshot
            .tracks
            .iter()
            .filter_map(|t| {
                let track = lookup(&t.original_id)?;
                Some((&*t.original_id, TrackId::from(survivor_of(&track))))
            })
            .collect();
        let imported = || {
            snapshot.listening_history.iter().filter_map(|e| {
                let track = landing.get(&*e.track_reference_id)?;
                Some(listen_event(e, track))
            })
        };
        // The backup's kept lines join the device's before the history reads them, so it keeps
        // them as it keeps its own.
        let track_of = |id: &str| lookup(id).map(|id| survivor_of(&id));
        let mode = mode_of(Section::ListeningHistory);
        let (before, after) =
            joining_history_lines(log(files), &snapshot.kept_history_lines, &track_of, mode);
        let history = ListeningHistory::new(RestoredLog {
            before,
            log: log(files),
            kept_only: mode == RestoreMode::Replace,
            after,
            written: Vec::new(),
        });
        report.listening_events_applied = match mode {
            RestoreMode::Replace => {
                let imported: Vec<Arc<ListenEvent>> = imported().map(Arc::new).collect();
                let count = imported.len();
                history.replace_shared(imported)?;
                count
            }
            RestoreMode::Merge => history.merge(&[], MAX_HISTORY_EVENTS, |existing, _| {
                Some(merge_history(existing, imported()))
            })?,
        };
        let written = history.with_store(|s| std::mem::take(&mut s.written));
        writes.push((names::LISTENING_HISTORY, written));
        report.completed_sections.push(Section::ListeningHistory);
    }

    if sections.recent_searches {
        match mode_of(Section::RecentSearches) {
            RestoreMode::Replace => stores.searches.replace(&snapshot.recent_searches)?,
            RestoreMode::Merge => stores.searches.merge(&snapshot.recent_searches)?,
        }
        let queries = stores.searches.recent(usize::MAX)?;
        report.recent_searches_applied = queries.len();
        writes.push((
            names::RECENT_SEARCHES,
            recent_searches::encode(&queries)?.into_bytes(),
        ));
        report.completed_sections.push(Section::RecentSearches);
    }

    if sections.hidden_tracks {
        let imported = hidden_here;
        let hidden: BTreeSet<String> = match mode_of(Section::HiddenTracks) {
            RestoreMode::Replace => imported.iter().cloned().collect(),
            RestoreMode::Merge => stores
                .hidden
                .iter()
                .chain(imported.iter())
                .cloned()
                .collect(),
        };
        writes.push((
            lj_library::hidden_tracks::HIDDEN_TRACKS_FILE_NAME,
            lj_library::hidden_tracks::encode(&hidden).into_bytes(),
        ));
        report.hidden_tracks_applied = imported.len();
        report.completed_sections.push(Section::HiddenTracks);
    }

    if sections.smart_exclusions {
        let tracks: LinkedSet<TrackId> = named_tracks(
            &snapshot.smart_excluded_track_reference_ids,
            snapshot,
            &kept_out_here,
            &merges,
            Some(&snapshot.hidden_track_reference_ids),
        )
        .iter()
        .map(TrackId::new)
        .collect();
        let artists: LinkedSet<String> = snapshot
            .smart_excluded_artists
            .iter()
            .map(|a| kotlin::trim(a))
            .filter(|a| !a.is_empty())
            .map(str::to_owned)
            .collect();
        report.smart_track_exclusions_applied = tracks.len();
        report.smart_artist_exclusions_applied = artists.len();
        let imported = SmartExclusionState {
            track_ids: tracks,
            artists,
        };
        // The backup's unread lines join the device's before the store reads them, so it keeps
        // them as it keeps its own (in both modes, as the playlists' and the log's).
        let store = MemoryLinesStore::new(exclusion_lines_with_kept(
            lines(files, names::SMART_EXCLUSIONS),
            &snapshot.kept_exclusion_lines,
        ));
        let exclusions = SmartExclusions::new(store.clone());
        match mode_of(Section::SmartExclusions) {
            RestoreMode::Replace => exclusions.replace(&imported)?,
            RestoreMode::Merge => exclusions.merge(&imported)?,
        }
        let lines = store.snapshot();
        writes.push((names::SMART_EXCLUSIONS, lines.join("\n").into_bytes()));
        report.completed_sections.push(Section::SmartExclusions);
    }

    if sections.duplicate_decisions && new_sections {
        // A verdict keeps apart the tracks it names that are here; one left with a single track
        // says nothing.
        let imported: Vec<Vec<String>> = snapshot
            .duplicate_verdicts
            .iter()
            .filter_map(|verdict| {
                let mut seen = HashSet::new();
                let ids: Vec<String> = verdict
                    .iter()
                    .filter_map(|id| lookup(id))
                    .filter(|id| seen.insert(id.clone()))
                    .collect();
                (ids.len() >= 2).then_some(ids)
            })
            .collect();
        let stored = if mode_of(Section::DuplicateDecisions) == RestoreMode::Replace {
            Vec::new()
        } else {
            dismissals::verdicts(stores.dismissals.as_deref())
        };
        let (payload, kept) = dismissals::restored(&stored, &imported);
        writes.push((DUPLICATE_DISMISSALS_FILE, payload.into_bytes()));
        report.duplicate_decisions_applied = kept;
        report.duplicate_decisions_not_kept = imported.len() - kept;
        report.completed_sections.push(Section::DuplicateDecisions);
    }

    if sections.settings {
        let mut file = snapshot.settings.clone();
        file.playlist_orders = file.playlist_orders.map(|orders| {
            orders.renamed(|id| placed.get(id).map_or(id, String::as_str).to_owned())
        });
        let restored = RestoredSettings {
            file,
            without_look: !snapshot.carries_appearance(),
            merge_lists: mode == RestoreMode::Merge,
            merge_orders: !only_restored,
        };
        let kept = kept_settings(&restored, mode, stored_settings(files), desktop);
        writes.push((BACKUP_SETTINGS_FILE, settings_document(&kept)?));
        // What the window applies is what the note left on disk says, byte for byte: a restore
        // finished by `recover` after a stop gives the window the same settings as this one.
        let pending = pending_document(&restored)?;
        let taken = pending_settings_of(&pending).ok_or_else(|| {
            BackupError::Io(io::Error::new(
                io::ErrorKind::InvalidData,
                "the restored settings do not read back",
            ))
        })?;
        writes.push((PENDING_SETTINGS_FILE, pending));
        report.settings = Some(taken);
        report.completed_sections.push(Section::Settings);
    }

    // Only what the restored sections name: the settings alone need no track, and nothing of them
    // is lost.
    let used = references_used_by(snapshot, &report.completed_sections);
    let resolved_count = used.iter().filter(|id| lookup(id).is_some()).count();
    report.resolved_track_references = resolved_count;
    report.unresolved_track_references = used.len() - resolved_count;
    Ok(Plan { report, writes })
}

/// The track references the records of `sections` name, each once (`referencesUsedBy`).
fn references_used_by<'a>(snapshot: &'a Snapshot, sections: &[Section]) -> HashSet<&'a str> {
    let mut used: HashSet<&str> = HashSet::new();
    for section in sections {
        match section {
            Section::Playlists => {
                for p in &snapshot.playlists {
                    used.extend(p.track_reference_ids.iter().map(|id| &**id));
                    used.extend(p.added_track_reference_ids.iter().map(|id| &**id));
                }
            }
            Section::ListeningHistory => used.extend(
                snapshot
                    .listening_history
                    .iter()
                    .map(|e| &*e.track_reference_id),
            ),
            Section::HiddenTracks => used.extend(
                snapshot
                    .hidden_track_reference_ids
                    .iter()
                    .map(String::as_str),
            ),
            Section::SmartExclusions => used.extend(
                snapshot
                    .smart_excluded_track_reference_ids
                    .iter()
                    .map(String::as_str),
            ),
            Section::Favorites => {
                used.extend(snapshot.favorite_track_reference_ids.iter().map(|id| &**id))
            }
            Section::DuplicateDecisions => {
                used.extend(snapshot.duplicate_verdicts.iter().flatten().map(|id| &**id))
            }
            Section::RecentSearches | Section::Settings => {}
        }
    }
    used
}

/// The record sections in the order a backup's file holds them and a restore applies them.
const RECORD_SECTIONS: [Section; 7] = [
    Section::Playlists,
    Section::Favorites,
    Section::ListeningHistory,
    Section::RecentSearches,
    Section::HiddenTracks,
    Section::SmartExclusions,
    Section::DuplicateDecisions,
];

/// Whether `sections` chooses `section` and `snapshot` speaks for it at all (the favourites and
/// the verdicts from v9).
fn chosen(snapshot: &Snapshot, sections: &Sections, section: Section) -> bool {
    let new_sections = snapshot.carries_favorites_and_duplicate_decisions();
    match section {
        Section::Playlists => sections.playlists,
        Section::Favorites => sections.favorites && new_sections,
        Section::ListeningHistory => sections.listening_history,
        Section::RecentSearches => sections.recent_searches,
        Section::HiddenTracks => sections.hidden_tracks,
        Section::SmartExclusions => sections.smart_exclusions,
        Section::DuplicateDecisions => sections.duplicate_decisions && new_sections,
        Section::Settings => sections.settings,
    }
}

/// Whether `snapshot` has anything for `section`: a record, or a kept line.
fn file_has(snapshot: &Snapshot, section: Section) -> bool {
    match section {
        Section::Playlists => {
            !snapshot.playlists.is_empty() || !snapshot.kept_playlist_lines.is_empty()
        }
        Section::Favorites => !snapshot.favorite_track_reference_ids.is_empty(),
        Section::ListeningHistory => {
            !snapshot.listening_history.is_empty() || !snapshot.kept_history_lines.is_empty()
        }
        Section::RecentSearches => !snapshot.recent_searches.is_empty(),
        Section::HiddenTracks => !snapshot.hidden_track_reference_ids.is_empty(),
        Section::SmartExclusions => {
            !snapshot.smart_excluded_track_reference_ids.is_empty()
                || !snapshot.smart_excluded_artists.is_empty()
        }
        Section::DuplicateDecisions => !snapshot.duplicate_verdicts.is_empty(),
        Section::Settings => true,
    }
}

/// Whether this device holds data in `section` (what a replace there would take away).
fn device_holds(stores: &Stores, files: &Files, section: Section) -> Result<bool, BackupError> {
    let holds_lines = |name: &str| lines(files, name).iter().any(|l| !l.trim().is_empty());
    Ok(match section {
        Section::Playlists => holds_lines(PLAYLISTS_FILE_NAME),
        Section::Favorites => !stores.favorites.all()?.is_empty(),
        Section::ListeningHistory => {
            let mut held = false;
            kotlin::jvm_lines(log(files), |line| held |= !line.trim().is_empty());
            held
        }
        Section::RecentSearches => !stores.searches.recent(usize::MAX)?.is_empty(),
        Section::HiddenTracks => !stores.hidden.is_empty(),
        Section::SmartExclusions => {
            let own = stores.exclusions.load()?;
            !own.track_ids.is_empty() || !own.artists.is_empty()
        }
        Section::DuplicateDecisions => {
            !dismissals::verdicts(stores.dismissals.as_deref()).is_empty()
        }
        Section::Settings => false,
    })
}

/// The kinds of a section's records, in the order every writer writes them ([`Snapshot::last_record`]);
/// the tracks come before them all, and the look ("K", with every kept line) before the tracks.
const LIST_RECORDS: [&str; 8] = ["P", "H", "Q", "D", "X", "A", "F", "N"];

/// Whether `snapshot`, a file that does not count its records, was read past every record of
/// `section`: its last record is of a kind written after them, so a cut, if there was one, took
/// nothing of `section`.
fn read_past(snapshot: &Snapshot, section: Section) -> bool {
    let place = |tag: &str| LIST_RECORDS.iter().position(|t| *t == tag);
    let Some(last) = snapshot.last_record.as_deref().and_then(place) else {
        return false;
    };
    LIST_RECORDS
        .iter()
        .enumerate()
        .filter(|(_, tag)| section_of_record(tag) == Some(section))
        .all(|(at, _)| at < last)
}

/// Whether `snapshot`, a file that does not count its records, shows it reached `section`: a
/// record of it, or a kept line of it ([`file_has`]) once a record of a later kind
/// ([`read_past`]) shows the cut, if any, came after. The kept lines are in the look, which is
/// read before every track and every list, whatever the cut: alone they prove nothing.
fn file_reached(snapshot: &Snapshot, section: Section) -> bool {
    let records = match section {
        Section::Playlists => !snapshot.playlists.is_empty(),
        Section::ListeningHistory => !snapshot.listening_history.is_empty(),
        _ => file_has(snapshot, section),
    };
    records || (file_has(snapshot, section) && read_past(snapshot, section))
}

/// The sections a replace from `snapshot`, a file that does not count its records, would empty
/// while this device holds data in them, in the order they are applied. Such a file cut off at the
/// end of a line reads as a whole, shorter backup: every record after the cut is gone and nothing
/// tells it. So a section the file shows nothing of ([`file_reached`]: no record, and no kept line
/// with a record of a later kind after it) is not emptied on the file's word alone; the device's
/// data in it stays.
fn unproven_emptying(
    snapshot: &Snapshot,
    sections: &Sections,
    stores: &Stores,
    files: &Files,
) -> Result<Vec<Section>, BackupError> {
    let mut kept = Vec::new();
    for section in RECORD_SECTIONS {
        if chosen(snapshot, sections, section)
            && !file_reached(snapshot, section)
            && device_holds(stores, files, section)?
        {
            kept.push(section);
        }
    }
    Ok(kept)
}

/// The section of a file's records of kind `tag`; `None` for a record of no section (the
/// tracks, which every section names, and the settings' records before them).
fn section_of_record(tag: &str) -> Option<Section> {
    Some(match tag {
        "P" => Section::Playlists,
        "H" => Section::ListeningHistory,
        "Q" => Section::RecentSearches,
        "D" => Section::HiddenTracks,
        "X" | "A" => Section::SmartExclusions,
        "F" => Section::Favorites,
        "N" => Section::DuplicateDecisions,
        _ => return None,
    })
}

/// The section a replace from `snapshot`, a file that does not count its records, merges instead:
/// the one its last record is in. Cut off at the end of a line inside that section, the file
/// reads as one with fewer of its records, which a replace would make the device's; a cut falls
/// on a section's end hardly ever, so the section is not replaced on the file's word alone, and
/// the device keeps what the file lacks there. Every section before it is whole (records of a
/// later kind follow it), every one after it has nothing in the file ([`unproven_emptying`]).
/// Only when the section is chosen, the file has something for it and this device holds data in
/// it (a merge into nothing is the replace).
fn cut_section(
    snapshot: &Snapshot,
    sections: &Sections,
    stores: &Stores,
    files: &Files,
) -> Result<Vec<Section>, BackupError> {
    let Some(section) = snapshot.last_record.as_deref().and_then(section_of_record) else {
        return Ok(Vec::new());
    };
    if chosen(snapshot, sections, section)
        && file_has(snapshot, section)
        && device_holds(stores, files, section)?
    {
        Ok(vec![section])
    } else {
        Ok(Vec::new())
    }
}

/// `sections` with each of `kept` off.
fn without(sections: &Sections, kept: &[Section]) -> Sections {
    let mut out = *sections;
    for section in kept {
        match section {
            Section::Playlists => out.playlists = false,
            Section::ListeningHistory => out.listening_history = false,
            Section::RecentSearches => out.recent_searches = false,
            Section::HiddenTracks => out.hidden_tracks = false,
            Section::SmartExclusions => out.smart_exclusions = false,
            Section::Favorites => out.favorites = false,
            Section::DuplicateDecisions => out.duplicate_decisions = false,
            Section::Settings => out.settings = false,
        }
    }
    out
}

/// `namedTracks`: the tracks a list that keeps songs out (`references` of the backup) names here.
/// A playlist row, a heart or a listen of a copy whose file is gone belongs to the copy that is
/// left, which `lookup` finds by its tags. "Not this file" does not: a hidden copy found so would
/// hide the very track its duplicates were merged into. So a reference found under another id than
/// its own does not count where the backup names that track by a reference outside this list too,
/// or where this device merged the copy into it. A reference another list keeps out (`kept_out`)
/// says nothing: the hidden copy of a song is no sign that the song itself is wanted.
fn named_tracks(
    references: &LinkedSet<String>,
    snapshot: &Snapshot,
    lookup: &dyn Fn(&str) -> Option<String>,
    merges: &MergeMap,
    kept_out: Option<&LinkedSet<String>>,
) -> LinkedSet<String> {
    let named_outside: HashSet<String> = snapshot
        .tracks
        .iter()
        .map(|track| &*track.original_id)
        .filter(|id| !references.contains(*id) && !kept_out.is_some_and(|k| k.contains(*id)))
        .filter_map(lookup)
        .collect();
    references
        .iter()
        .filter_map(|id| {
            lookup(id).filter(|track| {
                track == id || (!named_outside.contains(track) && merges.survivor(id) != *track)
            })
        })
        .collect()
}

/// `mergedCopySurvivors`: where a restored playlist row, heart or listen lands. On its own track,
/// or, for a copy a duplicate merge put into another one (`duplicate_merges.txt`), on that track:
/// a backup made before the merge names the copy, which the library still knows while it is
/// hidden, and restored as written its listens stood beside the ones the merge had moved.
///
/// A copy the library shows is a track of its own and keeps what the backup gives it. Shown is
/// read as it will be once this restore is done: a replace that brings its own hidden list
/// un-hides every copy that list does not name.
fn merged_copy_survivors<'a>(
    merges: &'a MergeMap,
    mode: RestoreMode,
    sections: &Sections,
    stores: &Stores,
    current_tracks: &[TrackDescriptor],
    hidden_here: &LinkedSet<String>,
) -> Box<dyn Fn(&str) -> String + 'a> {
    if merges.is_empty() {
        return Box::new(|id: &str| id.to_owned());
    }
    let hidden: HashSet<String> = if sections.hidden_tracks && mode == RestoreMode::Replace {
        hidden_here.iter().cloned().collect()
    } else {
        stores.hidden.iter().cloned().collect()
    };
    let shown: HashSet<String> = current_tracks
        .iter()
        .map(|t| t.id.0.clone())
        .filter(|id| !hidden.contains(id))
        .collect();
    Box::new(move |id: &str| merges.survivor_of(id, &|t| shown.contains(t)))
}

/// `heldOnThisDevice`: those of `unconfirmed` (ids the library shows no track under) that this
/// device's own lists hold today for a track the library cannot show now rather than one it can
/// prove gone.
fn held_on_this_device<'a, L: BackupLibrary + ?Sized>(
    stores: &Stores,
    log: &[u8],
    unconfirmed: &[&'a str],
    library: &mut L,
) -> Result<Vec<&'a str>, BackupError> {
    if unconfirmed.is_empty() {
        return Ok(Vec::new());
    }
    let mut held: HashSet<String> = HashSet::new();
    for playlist in stores.playlists.all()? {
        held.extend(playlist.track_ids);
        held.extend(playlist.added_track_ids);
    }
    held.extend(
        stores
            .favorites
            .all()?
            .iter()
            .map(|id| id.as_str().to_owned()),
    );
    held.extend(stores.hidden.iter().cloned());
    held.extend(
        stores
            .exclusions
            .load()?
            .track_ids
            .iter()
            .map(|id| id.as_str().to_owned()),
    );
    let mut reader = ListenReader::default();
    kotlin::jvm_lines(log, |line| {
        if let Some(event) = reader.read(line) {
            if !held.contains(event.track_id.as_str()) {
                held.insert(event.track_id.as_str().to_owned());
            }
        }
    });
    let candidates: Vec<&'a str> = unconfirmed
        .iter()
        .copied()
        .filter(|id| held.contains(*id))
        .collect();
    if candidates.is_empty() {
        return Ok(Vec::new());
    }
    let ids: Vec<lj_library::TrackId> = candidates
        .iter()
        .map(|id| lj_library::TrackId::new(*id))
        .collect();
    let gone = library.missing_track_ids(&ids)?;
    Ok(candidates
        .into_iter()
        .filter(|id| !gone.contains(&lj_library::TrackId::new(*id)))
        .collect())
}

/// The phone settings kept beside the data after a restore. `desktop` is the desktop's settings as
/// the restore began: a later change needs no place here, since a backup takes every value the
/// desktop has from the desktop itself ([`with_desktop`]).
fn kept_settings(
    restored: &RestoredSettings,
    mode: RestoreMode,
    stored: BackupSettings,
    desktop: &DesktopSettings,
) -> BackupSettings {
    let file = &restored.file;
    let mut kept = with_desktop(stored, desktop);
    if !restored.without_look {
        kept.appearance = file.appearance;
        kept.page_header_style = file.page_header_style;
        // A later build's settings this build cannot read: the file's; a merge keeps the ones
        // kept here under the keys the file does not name.
        let key = |pair: &String| pair.split('=').next().unwrap_or("").to_owned();
        let named: HashSet<String> = file.other_look_pairs.iter().map(key).collect();
        let mut pairs = match mode {
            RestoreMode::Merge => kept
                .other_look_pairs
                .iter()
                .filter(|pair| !named.contains(&key(pair)))
                .cloned()
                .collect(),
            RestoreMode::Replace => Vec::new(),
        };
        pairs.extend(file.other_look_pairs.iter().cloned());
        kept.other_look_pairs = pairs;
    }
    let levels =
        output_levels::lowest(kept.output_levels.as_deref(), file.output_levels.as_deref());
    let mut kept = with_desktop(kept, &restored.over(desktop));
    kept.output_levels = levels;
    kept
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_history_past_the_limit_is_counted_and_refused_not_cut() {
        let log = b"v3|61|1|1|2|1|0||1\nnot a listen\n\nv3|62|2|1|2|1|0||1\nv9|63|3|1|2|1|0||1|||||||new\n";
        let (listens, kept) = captured_history(log, 3).unwrap();
        assert_eq!(3, listens.len());
        assert_eq!(2, kept.len());
        match captured_history(log, 2) {
            Err(BackupError::TooManyListens { held: 3, max: 2 }) => {}
            other => panic!("{other:?}"),
        }
    }
}
