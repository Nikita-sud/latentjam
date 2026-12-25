// Copyright (c) 2026 LatentJam Project
// SPDX-License-Identifier: Apache-2.0

// Kotlin: app/LocalBackup.kt — LocalBackupSnapshot and its parts, LocalBackupCodec (encode,
// decode, validate), LocalBackupFormatException.

//! The `.ljbackup` document: UTF-8 text, one record a line, fields split by tabs. Every string
//! the listener typed is `s` and the lower-case hex of its UTF-8 bytes, `n` is "none". The first
//! record is `LATENTJAM-LOCAL-BACKUP<TAB><version>`; versions 1 to 12 are read and 12 is written.
//! The strict header, the record bounds and the reference checks refuse an arbitrary document
//! before anything is changed. A document is read and written field by field: neither it nor a
//! record of it is ever held whole.
//!
//! The desktop carries one thing more, where the phone's reader skips it: the "K" record's key
//! list (tolerant on the phone, `decodeAppearance` and `backupValue`) holds the lines of the
//! listening log, of the playlists and of the SMART exclusions that the desktop's stores keep
//! without reading them, and the pairs of a later build this one does not know, so nothing the
//! stores keep is left out of a backup and a phone's later settings come back to it. It holds the time each heart was given
//! (`favorite_times.txt`) as well, by the heart's place among the "F" records, with the lines of
//! that file this build does not read.
//!
//! The desktop's "K" list also counts the records that follow it (`record_counts`), which makes
//! them the file's end marker: a file cut short at the end of a line, which reads as a whole and
//! shorter backup, is refused ([`CutShort`]). A file without the counts (a phone's, an older
//! desktop's) reads as before, as one that does not say it is whole ([`Snapshot::complete`]).
//!
//! The "K" field is bounded (as every field, `MAX_ENCODED_FIELD_CHARS`): an export that has more
//! of those lines than fit carries what fits ([`fit_kept`]) and says how many it left out, rather
//! than refusing the backup.

use std::collections::{HashMap, HashSet};
use std::fmt;
use std::io::{self, Read, Write};
use std::sync::Arc;

use lj_history::linked::LinkedSet;
use lj_history::{ListenOrigin, ListenStart, PickSurface};

use crate::eq_presets::{self, CustomEqualizerPreset};
use crate::kt;
use crate::settings::{
    album_folders, encode_album_sort, encode_song_sort, strict_album_sort,
    strict_artist_album_sort, strict_song_sort, Appearance, BackupSettings, GroupSortOrders,
    PageHeaderStyle, PageLayout, StartPage, ThemeMode, TrackColorMode, APPEARANCE_PREFIX,
    ARTIST_ALBUM_SORTS, ARTIST_VARIETY_LEVELS, DEFAULT_ALBUM_SORT, DEFAULT_ARTIST_ALBUM_SORT,
    DEFAULT_ARTIST_VARIETY, DEFAULT_SONG_SORT, MAX_CROSSFADE_SECONDS, SMART_QUEUE_LENGTH_OPTIONS,
};
use crate::BackupError;

/// The version every export writes.
pub const FORMAT_VERSION: i32 = 12;
const LEGACY_FORMAT_VERSION: i32 = 1;
const HEADER: &str = "LATENTJAM-LOCAL-BACKUP";

// Every bound here equals the phone's of the same name (LocalBackup.kt, LocalBackupCodec), so each
// app reads what the other writes and writes nothing the other refuses: a change belongs in both.
// "Chars" are Kotlin's, UTF-16 units. More than a bound allows is refused, never cut or skipped.

/// The longest file; every one an app writes is ASCII, so also its bytes. It bounds the time and
/// the storage a file can take: the memory is bounded by the counts and [`MAX_KEPT_TEXT_CHARS`].
pub const MAX_TEXT_CHARS: usize = 1024 * 1024 * 1024;
/// The most text a snapshot holds, each distinct one counted once ([`KeptTexts`]).
pub const MAX_KEPT_TEXT_CHARS: usize = 64 * 1024 * 1024;
pub const MAX_TRACKS: usize = 200_000;
pub const MAX_PLAYLISTS: usize = 10_000;
/// The rows of all playlists together, each counted once though it is in two orders.
pub const MAX_PLAYLIST_TRACKS: usize = 2_000_000;
pub const MAX_HISTORY_EVENTS: usize = 1_000_000;
pub const MAX_SEARCHES: usize = 100;
pub const MAX_ARTIST_EXCLUSIONS: usize = 100_000;
/// `DuplicateDismissals.MAX_VERDICTS`: the finder keeps no more, so a file with more was not its.
pub const MAX_DUPLICATE_VERDICTS: usize = 2_000;
pub const MAX_DUPLICATE_VERDICT_MEMBERS: usize = 200_000;
pub const MAX_ENCODED_FIELD_CHARS: usize = 2 * 1024 * 1024 + 1;
/// The longest record (a playlist, which names each of its songs twice), its line break aside.
pub const MAX_RECORD_CHARS: usize = 128 * 1024 * 1024;
pub const MAX_RECENT_SEARCH_QUERY_CHARS: usize = 16 * 1024;
pub const MAX_RECENT_SEARCH_QUERY_BYTES: usize = 16 * 1024;

/// The version that brought favourites ("F") and duplicate decisions ("N").
pub const FIRST_VERSION_WITH_FAVORITES: i32 = 9;
/// The version that brought the look ("K") and the custom track colour mode.
pub const FIRST_VERSION_WITH_APPEARANCE: i32 = 11;
/// The version that brought a listen's pick surface and personal flag.
pub const FIRST_VERSION_WITH_PICK_SURFACE: i32 = 12;

const SMART_SWITCH_KEY: &str = "smart";
const HABITS_SWITCH_KEY: &str = "habits";
const ADAPTIVE_CROSSFADE_SWITCH_KEY: &str = "adaptive_crossfade";
const ALBUM_FOLDERS_KEY: &str = "album_folders";
const OUTPUT_LEVELS_KEY: &str = "output_levels";
const EQUALIZER_PRESETS_KEY: &str = "eq_presets";
const OUTPUT_LEVELS_CHARS: &str = "0123456789abcdef:,-";
const MAX_OUTPUT_LEVELS_CHARS: usize = 64 * 1024;
/// How the pages of the playlists and of Favorites are ordered: the hex of the phone's own stored
/// line (`PlaylistSortOrders.encode`, PlaylistSortOrders.kt), whose signs would end a "K" pair.
/// The phone's 0.9.9 does not write it and skips it, as it skips the desktop's keys below.
const PLAYLIST_ORDERS_KEY: &str = "playlist_orders";
/// At most this much of that line goes into a backup (some 2,000 playlists with an order of their
/// own), an eighth of what the whole "K" field may hold once it is hex twice over.
const MAX_PLAYLIST_ORDERS_BYTES: usize = 128 * 1024;
/// The desktop's own keys of the "K" list: the lines of the listening log and of the playlists
/// that this build keeps without reading them, each the hex of its UTF-8 bytes, joined by `,`.
/// The phone skips both keys (`backupValue` asks only for the keys it knows, `decodeAppearance`
/// drops unknown ones), so a backup that carries them still restores on the phone.
const HISTORY_KEPT_KEY: &str = "history_kept";
const PLAYLISTS_KEPT_KEY: &str = "playlists_kept";
/// The lines of `smart_exclusions.txt` that this build keeps without reading them, as the log's.
const EXCLUSIONS_KEPT_KEY: &str = "exclusions_kept";
/// The heart times, the desktop's as well: `<place>:<epoch ms>` for each heart with a time, in the
/// order the times were first recorded, joined by `,`; the place is the heart's among the "F"
/// records, from 0. Present (perhaps empty) in every backup the desktop makes, so a replace can
/// tell "no times" from a backup that does not say (a phone's). The phone skips it as the others.
const HEART_TIMES_KEY: &str = "heart_times";
/// The lines of `favorite_times.txt` that this build keeps without reading them, as the log's.
const HEART_TIMES_KEPT_KEY: &str = "heart_times_kept";
/// How many records of each kind after the "K" record the file holds, the desktop's as well:
/// `<creation time>:T<n>,P<n>,H<n>,Q<n>,D<n>,X<n>,A<n>,F<n>,N<n>`. Every record a cut at a line's
/// end can take away comes after the "K" record, so the counts are the file's end marker too: a
/// file they do not match was cut short or damaged, and is refused. The phone skips the key as
/// the others; an older desktop keeps it as a later build's pair and may write it into a backup of
/// its own, which the creation time tells apart (that backup has a time of its own): such a pair
/// speaks for another file and is set aside.
const RECORD_COUNTS_KEY: &str = "record_counts";
/// The records [`RECORD_COUNTS_KEY`] counts, in the order it lists them.
const COUNTED_RECORDS: [&str; 9] = ["T", "P", "H", "Q", "D", "X", "A", "F", "N"];
/// Every key of the "K" list this build reads; any other pair is kept as it was read.
const KNOWN_LOOK_KEYS: [&str; 22] = [
    "accent",
    "black",
    "cloud",
    "motion",
    "player",
    "shape",
    "mini",
    "left",
    "albums",
    SMART_SWITCH_KEY,
    HABITS_SWITCH_KEY,
    ADAPTIVE_CROSSFADE_SWITCH_KEY,
    ALBUM_FOLDERS_KEY,
    OUTPUT_LEVELS_KEY,
    EQUALIZER_PRESETS_KEY,
    PLAYLIST_ORDERS_KEY,
    HISTORY_KEPT_KEY,
    PLAYLISTS_KEPT_KEY,
    EXCLUSIONS_KEPT_KEY,
    HEART_TIMES_KEY,
    HEART_TIMES_KEPT_KEY,
    RECORD_COUNTS_KEY,
];

/// A document that is no backup this build can read, or a snapshot it may not write
/// (`LocalBackupFormatException`). Nothing was changed.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct FormatError(pub String);

impl fmt::Display for FormatError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.0)
    }
}

impl std::error::Error for FormatError {}

/// A backup that says, by its own record counts, that it holds more than it does: the file was
/// cut short (a copy or a download that stopped part-way) or damaged. Nothing was changed.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct CutShort(pub String);

impl fmt::Display for CutShort {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(
            f,
            "The backup file is cut short or damaged ({}), so it was refused",
            self.0
        )
    }
}

impl std::error::Error for CutShort {}

fn error<T>(message: impl Into<String>) -> Result<T, FormatError> {
    Err(FormatError(message.into()))
}

/// A portable identity hint, never an audio locator (`LocalBackupTrackReference`).
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub struct TrackReference {
    pub original_id: Arc<str>,
    pub title: Option<Arc<str>>,
    pub artist: Option<Arc<str>>,
    pub album: Option<Arc<str>>,
    pub duration_ms: Option<i64>,
}

impl TrackReference {
    /// A reference that is its id alone (the library was not readable when it was made).
    pub fn bare(id: impl Into<Arc<str>>) -> Self {
        TrackReference {
            original_id: id.into(),
            title: None,
            artist: None,
            album: None,
            duration_ms: None,
        }
    }
}

/// `LocalBackupPlaylist`: both orders by reference id; the backup carries no cover.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct BackupPlaylist {
    pub id: Arc<str>,
    pub name: Arc<str>,
    pub created_at_ms: i64,
    pub track_reference_ids: Vec<Arc<str>>,
    pub include_in_smart: bool,
    pub added_track_reference_ids: Vec<Arc<str>>,
}

impl BackupPlaylist {
    /// A playlist whose addition order is its manual order (the Kotlin default).
    pub fn new(
        id: impl Into<Arc<str>>,
        name: impl Into<Arc<str>>,
        created_at_ms: i64,
        tracks: Vec<impl Into<Arc<str>>>,
    ) -> Self {
        let tracks: Vec<Arc<str>> = tracks.into_iter().map(Into::into).collect();
        BackupPlaylist {
            id: id.into(),
            name: name.into(),
            created_at_ms,
            added_track_reference_ids: tracks.clone(),
            track_reference_ids: tracks,
            include_in_smart: false,
        }
    }
}

/// `LocalBackupListenEvent`: a listen without the place it was left at, which no backup carries.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct BackupListen {
    pub track_reference_id: Arc<str>,
    pub started_at_ms: i64,
    pub played_ms: i64,
    pub track_duration_ms: Option<i64>,
    pub completed: bool,
    pub skipped: bool,
    pub shuffle_mode: Option<Arc<str>>,
    /// v3 on.
    pub listened_ms: Option<i64>,
    /// v5 on; none for listens recorded before origins were logged.
    pub origin: Option<ListenOrigin>,
}

/// A whole backup (`LocalBackupSnapshot`). Hidden tracks, exclusions and excluded artists are
/// sets: equal in any order. A text that listens and playlist rows repeat is one text they share.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Snapshot {
    pub format_version: i32,
    pub created_at_ms: i64,
    pub settings: BackupSettings,
    pub tracks: Vec<TrackReference>,
    pub playlists: Vec<BackupPlaylist>,
    /// Oldest first.
    pub listening_history: Vec<BackupListen>,
    /// Newest first.
    pub recent_searches: Vec<String>,
    pub hidden_track_reference_ids: LinkedSet<String>,
    pub smart_excluded_track_reference_ids: LinkedSet<String>,
    pub smart_excluded_artists: LinkedSet<String>,
    /// Newest first; v9 on.
    pub favorite_track_reference_ids: Vec<Arc<str>>,
    /// The duplicate finder's "Not duplicates", oldest first; v9 on.
    pub duplicate_verdicts: Vec<Vec<Arc<str>>>,
    /// The listening log's lines this build keeps without reading them as a listen of its own: a
    /// line it cannot read at all, and a later format's line, unknown fields and all (its listen
    /// is an "H" record too). In file order; the desktop's, in the "K" list, v11 on.
    pub kept_history_lines: Vec<String>,
    /// The playlist store's lines this build cannot read, in file order; as the log's.
    pub kept_playlist_lines: Vec<String>,
    /// The lines of `smart_exclusions.txt` this build reads as no exclusion (a later build's, or
    /// a damaged one), in file order; as the log's.
    pub kept_exclusion_lines: Vec<String>,
    /// When each heart with a time was given: (its favourite's track reference id, epoch ms), in
    /// the order the times were first recorded; every id is one of
    /// [`favorite_track_reference_ids`](Self::favorite_track_reference_ids), once. `None`: the
    /// backup does not say (a phone's, or one made before the desktop carried them); the
    /// desktop's, in the "K" list, v11 on.
    pub heart_times: Option<Vec<(String, i64)>>,
    /// The lines of `favorite_times.txt` this build cannot read, in file order; as the log's.
    pub kept_heart_time_lines: Vec<String>,
    /// Whether the snapshot is known to hold every record of every section: one made in memory
    /// (a capture, [`Snapshot::empty`]), or a file whose record counts it matches. `false` for a
    /// file that does not count its records (a phone's, an older desktop's): one cut off at the end
    /// of a line reads as a shorter backup, so a replace does not let it empty a section this
    /// device holds data in.
    pub complete: bool,
    /// The kind of the last record ("P", "H", ... "N": one of a section's list) of a file that does
    /// not count its records, as read; `None` for any other (one made in memory, one that is
    /// whole, one whose last record is a track's or the settings'). A file that does not count its records and was cut off at the end of a
    /// line lost records of that kind, perhaps, but of no kind before it: every writer writes
    /// each kind's records together, in [`COUNTED_RECORDS`] order.
    pub last_record: Option<String>,
}

impl Snapshot {
    /// A snapshot that holds nothing but `settings`.
    pub fn empty(created_at_ms: i64, settings: BackupSettings) -> Snapshot {
        Snapshot {
            format_version: FORMAT_VERSION,
            created_at_ms,
            settings,
            tracks: Vec::new(),
            playlists: Vec::new(),
            listening_history: Vec::new(),
            recent_searches: Vec::new(),
            hidden_track_reference_ids: LinkedSet::new(),
            smart_excluded_track_reference_ids: LinkedSet::new(),
            smart_excluded_artists: LinkedSet::new(),
            favorite_track_reference_ids: Vec::new(),
            duplicate_verdicts: Vec::new(),
            kept_history_lines: Vec::new(),
            kept_playlist_lines: Vec::new(),
            kept_exclusion_lines: Vec::new(),
            heart_times: None,
            kept_heart_time_lines: Vec::new(),
            complete: true,
            last_record: None,
        }
    }

    /// Whether the snapshot speaks for favourites and duplicate decisions at all (v9 on).
    pub fn carries_favorites_and_duplicate_decisions(&self) -> bool {
        self.format_version >= FIRST_VERSION_WITH_FAVORITES
    }

    /// Whether it carries the look (v11 on); older files leave it as it is.
    pub fn carries_appearance(&self) -> bool {
        self.format_version >= FIRST_VERSION_WITH_APPEARANCE
    }
}

fn bit(value: bool) -> &'static str {
    if value {
        "1"
    } else {
        "0"
    }
}

/// Whether a field can carry `value`.
fn fits_a_field(value: &str) -> bool {
    !kt::longer16(value, MAX_ENCODED_FIELD_CHARS / 2)
        && value.len() <= (MAX_ENCODED_FIELD_CHARS - 1) / 2
}

fn encode_field_into(value: &str, out: &mut String) -> Result<(), FormatError> {
    if !fits_a_field(value) {
        return error("Backup field exceeds the supported size");
    }
    out.push('s');
    kt::hex_into(value, out);
    Ok(())
}

/// Hands the document to `out` field by field, so no more than one is held (`RecordWriter`).
struct Writer<W> {
    out: W,
    document: usize,
    record: usize,
    /// Whether the record has a field already.
    started: bool,
    /// The field being made, its room used again for the next.
    encoded: String,
}

impl<W: Write> Writer<W> {
    fn new(out: W) -> Self {
        Writer {
            out,
            document: 0,
            record: 0,
            started: false,
            encoded: String::new(),
        }
    }

    /// The record's next field, as it is.
    fn field(&mut self, field: &str) -> Result<(), BackupError> {
        let units = kt::len16(field);
        if units > MAX_ENCODED_FIELD_CHARS {
            return Err(FormatError("Backup field exceeds the supported size".into()).into());
        }
        self.record += units + usize::from(self.started);
        if self.record > MAX_RECORD_CHARS {
            return Err(FormatError("Backup record exceeds the supported size".into()).into());
        }
        if self.started {
            self.out.write_all(b"\t")?;
        }
        self.started = true;
        self.out.write_all(field.as_bytes())?;
        Ok(())
    }

    fn number(&mut self, value: impl fmt::Display) -> Result<(), BackupError> {
        self.field(&value.to_string())
    }

    fn bit(&mut self, value: bool) -> Result<(), BackupError> {
        self.field(bit(value))
    }

    fn nullable_long(&mut self, value: Option<i64>) -> Result<(), BackupError> {
        match value {
            Some(v) => self.number(v),
            None => self.field("n"),
        }
    }

    /// A text of the listener's ([`encode_field_into`]).
    fn text(&mut self, value: &str) -> Result<(), BackupError> {
        let mut encoded = std::mem::take(&mut self.encoded);
        encoded.clear();
        encode_field_into(value, &mut encoded)?;
        let written = self.field(&encoded);
        self.encoded = encoded;
        written
    }

    fn nullable_text(&mut self, value: Option<&str>) -> Result<(), BackupError> {
        match value {
            Some(v) => self.text(v),
            None => self.field("n"),
        }
    }

    fn end_record(&mut self) -> Result<(), BackupError> {
        self.out.write_all(b"\n")?;
        self.document += self.record + 1;
        self.record = 0;
        self.started = false;
        if self.document > MAX_TEXT_CHARS {
            return Err(FormatError("Backup exceeds the supported size".into()).into());
        }
        Ok(())
    }

    fn record(&mut self, fields: &[&str]) -> Result<(), BackupError> {
        for field in fields {
            self.field(field)?;
        }
        self.end_record()
    }

    /// A record of `tag` and one text.
    fn text_record(&mut self, tag: &str, value: &str) -> Result<(), BackupError> {
        self.field(tag)?;
        self.text(value)?;
        self.end_record()
    }
}

fn encode_switches(settings: &BackupSettings) -> String {
    let mut out = String::new();
    for (key, value) in [
        (SMART_SWITCH_KEY, settings.smart_enabled),
        (HABITS_SWITCH_KEY, settings.learn_from_habits),
        (ADAPTIVE_CROSSFADE_SWITCH_KEY, settings.adaptive_crossfade),
    ] {
        if let Some(value) = value {
            out.push_str(&format!(";{key}={value}"));
        }
    }
    out
}

fn is_output_levels(text: &str) -> bool {
    !text.is_empty()
        && text.len() <= MAX_OUTPUT_LEVELS_CHARS
        && text.chars().all(|c| OUTPUT_LEVELS_CHARS.contains(c))
}

/// `lines` as a "K" value: the hex of each line's UTF-8 bytes, joined by `,`.
fn encode_kept_lines(lines: &[String]) -> String {
    lines
        .iter()
        .map(|line| kt::hex(line))
        .collect::<Vec<_>>()
        .join(",")
}

/// The lines of a "K" value; `None` for a value no build wrote.
fn decode_kept_lines(value: &str) -> Option<Vec<String>> {
    if value.is_empty() {
        return Some(Vec::new());
    }
    value
        .split(',')
        .map(|hex| {
            let lower = hex
                .bytes()
                .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b));
            (lower && !hex.is_empty())
                .then(|| kt::payload_hex_decode(hex))
                .flatten()
        })
        .collect()
}

/// One heart time of the "K" value: the heart's place among the "F" records and the time.
fn heart_time_text(place: usize, at_ms: i64) -> String {
    format!("{place}:{at_ms}")
}

/// The places of the favourites, by reference id (the first, should one repeat).
fn favorite_places(snapshot: &Snapshot) -> HashMap<&str, usize> {
    let mut places = HashMap::new();
    for (i, id) in snapshot.favorite_track_reference_ids.iter().enumerate() {
        places.entry(&**id).or_insert(i);
    }
    places
}

/// The heart times as a "K" value ([`validate`] has checked that each names a favourite).
fn encode_heart_times(snapshot: &Snapshot, times: &[(String, i64)]) -> String {
    let places = favorite_places(snapshot);
    times
        .iter()
        .filter_map(|(id, at)| places.get(id.as_str()).map(|p| heart_time_text(*p, *at)))
        .collect::<Vec<_>>()
        .join(",")
}

/// The heart times of a "K" value, by place among `favorites`; `None` for a value no build wrote
/// (a place out of range or given twice, a number that is not one).
fn decode_heart_times(value: &str, favorites: &[Arc<str>]) -> Option<Vec<(String, i64)>> {
    if value.is_empty() {
        return Some(Vec::new());
    }
    let mut seen = HashSet::new();
    value
        .split(',')
        .map(|pair| {
            let (place, at) = pair.split_once(':')?;
            let digits = |t: &str| !t.is_empty() && t.bytes().all(|b| b.is_ascii_digit());
            let at_digits = at.strip_prefix('-').unwrap_or(at);
            if !digits(place) || !digits(at_digits) || (place.len() > 1 && place.starts_with('0')) {
                return None;
            }
            let place: usize = place.parse().ok()?;
            let at: i64 = at.parse().ok()?;
            let id = favorites.get(place)?;
            seen.insert(place).then(|| (id.to_string(), at))
        })
        .collect()
}

/// How many records of each of [`COUNTED_RECORDS`] [`encode`] writes for `snapshot`, in that
/// order: one a track, playlist, listen, search, hidden track, kept-out track, kept-out artist,
/// heart and verdict.
fn written_counts(snapshot: &Snapshot) -> [usize; 9] {
    [
        snapshot.tracks.len(),
        snapshot.playlists.len(),
        snapshot.listening_history.len(),
        snapshot.recent_searches.len(),
        snapshot.hidden_track_reference_ids.len(),
        snapshot.smart_excluded_track_reference_ids.len(),
        snapshot.smart_excluded_artists.len(),
        snapshot.favorite_track_reference_ids.len(),
        snapshot.duplicate_verdicts.len(),
    ]
}

/// The [`RECORD_COUNTS_KEY`] value of a file made at `created_at_ms` with `counts`.
fn encode_record_counts(created_at_ms: i64, counts: &[usize; 9]) -> String {
    let counts: Vec<String> = COUNTED_RECORDS
        .iter()
        .zip(counts)
        .map(|(tag, n)| format!("{tag}{n}"))
        .collect();
    format!("{created_at_ms}:{}", counts.join(","))
}

/// A [`RECORD_COUNTS_KEY`] value as read: the creation time it was written for and the counts in
/// [`COUNTED_RECORDS`] order; `None` for a value no build wrote.
fn decode_record_counts(value: &str) -> Option<(i64, [usize; 9])> {
    let (created, list) = value.split_once(':')?;
    let digits = |t: &str| !t.is_empty() && t.bytes().all(|b| b.is_ascii_digit());
    let created_digits = created.strip_prefix('-').unwrap_or(created);
    if !digits(created_digits) {
        return None;
    }
    let created: i64 = created.parse().ok()?;
    let mut counts = [0usize; 9];
    let mut pairs = list.split(',');
    for (tag, count) in COUNTED_RECORDS.iter().zip(counts.iter_mut()) {
        let n = pairs.next()?.strip_prefix(tag)?;
        if !digits(n) {
            return None;
        }
        *count = n.parse().ok()?;
    }
    pairs.next().is_none().then_some((created, counts))
}

/// A kept line as a store reads one: one line, not empty (which blank lines each store leaves
/// out is its own rule, applied when the lines are read and when they are restored).
fn is_kept_line(line: &str) -> bool {
    !line.is_empty() && !line.contains(['\n', '\r'])
}

/// A pair of the "K" list another build wrote: `key=value`, a key this build does not read.
fn is_other_look_pair(pair: &str) -> bool {
    match pair.find('=') {
        Some(at) if at > 0 => {
            let key = &pair[..at];
            !KNOWN_LOOK_KEYS.contains(&key) && !pair.contains(';')
        }
        _ => false,
    }
}

/// The look's key list of a "K" record: the appearance, then the switches, the marked folders,
/// the output levels and the saved presets as more `;key=value` pairs that 0.9.5 skips; then the
/// record counts, the lines the desktop keeps unread, and the pairs of a later build, as they
/// were read.
fn encode_look(snapshot: &Snapshot) -> String {
    let settings = &snapshot.settings;
    let mut look = settings.appearance.encode();
    look.push_str(&encode_switches(settings));
    if let Some(folders) = &settings.album_folders {
        look.push_str(&format!(
            ";{ALBUM_FOLDERS_KEY}={}",
            album_folders::encode(folders)
        ));
    }
    if let Some(levels) = settings
        .output_levels
        .as_deref()
        .filter(|l| is_output_levels(l))
    {
        look.push_str(&format!(";{OUTPUT_LEVELS_KEY}={levels}"));
    }
    if let Some(presets) = &settings.custom_equalizer_presets {
        look.push_str(&format!(
            ";{EQUALIZER_PRESETS_KEY}={}",
            eq_presets::encode(presets)
        ));
    }
    if let Some(orders) = &settings.playlist_orders {
        let line = orders.encode_within(MAX_PLAYLIST_ORDERS_BYTES);
        look.push_str(&format!(";{PLAYLIST_ORDERS_KEY}={}", kt::hex(&line)));
    }
    // The desktop's keys after every key the phone reads: the counts first, then the kept lines.
    look.push_str(&format!(
        ";{RECORD_COUNTS_KEY}={}",
        encode_record_counts(snapshot.created_at_ms, &written_counts(snapshot))
    ));
    if !snapshot.kept_history_lines.is_empty() {
        look.push_str(&format!(
            ";{HISTORY_KEPT_KEY}={}",
            encode_kept_lines(&snapshot.kept_history_lines)
        ));
    }
    if !snapshot.kept_playlist_lines.is_empty() {
        look.push_str(&format!(
            ";{PLAYLISTS_KEPT_KEY}={}",
            encode_kept_lines(&snapshot.kept_playlist_lines)
        ));
    }
    if !snapshot.kept_exclusion_lines.is_empty() {
        look.push_str(&format!(
            ";{EXCLUSIONS_KEPT_KEY}={}",
            encode_kept_lines(&snapshot.kept_exclusion_lines)
        ));
    }
    if let Some(times) = &snapshot.heart_times {
        look.push_str(&format!(
            ";{HEART_TIMES_KEY}={}",
            encode_heart_times(snapshot, times)
        ));
    }
    if !snapshot.kept_heart_time_lines.is_empty() {
        look.push_str(&format!(
            ";{HEART_TIMES_KEPT_KEY}={}",
            encode_kept_lines(&snapshot.kept_heart_time_lines)
        ));
    }
    for pair in &settings.other_look_pairs {
        if is_other_look_pair(pair) {
            look.push(';');
            look.push_str(pair);
        }
    }
    look
}

/// `LocalBackupCodec.encode`: the document for `snapshot` as one text, after [`validate`]. For a
/// small one: an export hands it to its file as it is made ([`write`]).
pub fn encode(snapshot: &Snapshot) -> Result<String, FormatError> {
    let mut out = Vec::new();
    write(snapshot, &mut out).map_err(|e| match e {
        BackupError::Format(e) => e,
        other => FormatError(other.to_string()),
    })?;
    String::from_utf8(out).map_err(|e| FormatError(e.to_string()))
}

/// `LocalBackupCodec.write`: writes the document for `snapshot` to `out` as its records are made,
/// after [`validate`], and says how long it is. A failure leaves `out` with a part of it, for the
/// caller to discard.
pub fn write(snapshot: &Snapshot, out: impl Write) -> Result<usize, BackupError> {
    validate(snapshot)?;
    let version = snapshot.format_version;
    let mut w = Writer::new(out);
    w.record(&[HEADER, &version.to_string()])?;
    w.record(&["C", &snapshot.created_at_ms.to_string()])?;
    let s = &snapshot.settings;
    w.field("S")?;
    w.field(s.theme_mode.name())?;
    w.field(s.start_page.persisted())?;
    w.field(s.track_color_mode.persisted())?;
    w.number(s.smart_queue_length)?;
    w.bit(s.save_listening_history)?;
    w.bit(s.remember_searches)?;
    if version >= 3 {
        w.bit(s.include_novelty_mixes)?;
        w.bit(s.normalize_volume)?;
        w.number(s.crossfade_seconds)?;
    }
    w.end_record()?;
    if version >= 8 {
        w.record(&["G", &s.group_sort_orders.encode()])?;
    }
    if version >= 4 {
        w.record(&["L", &s.page_layout.encode()])?;
    }
    if version >= 6 {
        w.record(&["V", &s.artist_variety.to_string()])?;
        // Written for v6 too: builds between the v6 and v7 bumps wrote it into v6 files.
        w.record(&[
            "O",
            &encode_song_sort(s.song_sort),
            &encode_album_sort(s.album_sort),
            &encode_album_sort(s.artist_album_sort),
        ])?;
    }
    if version >= FIRST_VERSION_WITH_APPEARANCE {
        let look = encode_look(snapshot);
        // An export makes them fit first (`fit_kept`); a snapshot given as it is may not.
        let kept = !snapshot.kept_history_lines.is_empty()
            || !snapshot.kept_playlist_lines.is_empty()
            || !snapshot.kept_exclusion_lines.is_empty()
            || !snapshot.kept_heart_time_lines.is_empty()
            || snapshot.heart_times.as_ref().is_some_and(|t| !t.is_empty());
        if kept && !fits_a_field(&look) {
            return Err(FormatError(
                "The kept lines and heart times are too large to fit in a backup (see fit_kept)"
                    .into(),
            )
            .into());
        }
        w.field("K")?;
        w.text(&look)?;
        w.field(s.page_header_style.persisted())?;
        w.end_record()?;
    }
    let mut tracks: Vec<&TrackReference> = snapshot.tracks.iter().collect();
    tracks.sort_by(|a, b| lj_library::kt::compare_utf16(&a.original_id, &b.original_id));
    for track in tracks {
        w.field("T")?;
        w.text(&track.original_id)?;
        w.nullable_text(track.title.as_deref())?;
        w.nullable_text(track.artist.as_deref())?;
        w.nullable_text(track.album.as_deref())?;
        w.nullable_long(track.duration_ms)?;
        w.end_record()?;
    }
    for playlist in &snapshot.playlists {
        w.field("P")?;
        w.text(&playlist.id)?;
        w.text(&playlist.name)?;
        w.number(playlist.created_at_ms)?;
        if version >= 2 {
            w.bit(playlist.include_in_smart)?;
        }
        if version >= 10 {
            w.number(playlist.track_reference_ids.len())?;
        }
        for id in &playlist.track_reference_ids {
            w.text(id)?;
        }
        if version >= 10 {
            for id in &playlist.added_track_reference_ids {
                w.text(id)?;
            }
        }
        w.end_record()?;
    }
    for event in &snapshot.listening_history {
        write_listen(&mut w, version, event)?;
    }
    for search in &snapshot.recent_searches {
        w.text_record("Q", search)?;
    }
    for (tag, set) in [
        ("D", &snapshot.hidden_track_reference_ids),
        ("X", &snapshot.smart_excluded_track_reference_ids),
    ] {
        let mut ids: Vec<&String> = set.iter().collect();
        ids.sort_by(|a, b| lj_library::kt::compare_utf16(a, b));
        for id in ids {
            w.text_record(tag, id)?;
        }
    }
    let mut artists: Vec<(&String, String)> = snapshot
        .smart_excluded_artists
        .iter()
        .map(|a| (a, lj_library::kt::lowercase(a)))
        .collect();
    artists.sort_by(|a, b| lj_library::kt::compare_utf16(&a.1, &b.1));
    for (artist, _) in artists {
        w.text_record("A", artist)?;
    }
    // Order is meaning for both: the hearts newest first, the verdicts oldest first.
    for id in &snapshot.favorite_track_reference_ids {
        w.text_record("F", id)?;
    }
    for verdict in &snapshot.duplicate_verdicts {
        w.field("N")?;
        for id in verdict {
            w.text(id)?;
        }
        w.end_record()?;
    }
    Ok(w.document)
}

fn write_listen<W: Write>(
    w: &mut Writer<W>,
    version: i32,
    event: &BackupListen,
) -> Result<(), BackupError> {
    w.field("H")?;
    w.text(&event.track_reference_id)?;
    w.number(event.started_at_ms)?;
    w.number(event.played_ms)?;
    w.nullable_long(event.track_duration_ms)?;
    w.bit(event.completed)?;
    w.bit(event.skipped)?;
    w.nullable_text(event.shuffle_mode.as_deref())?;
    if version >= 3 {
        w.nullable_long(event.listened_ms)?;
    }
    if version >= 5 {
        // A presence bit first: a legacy listen stays distinct from one with every field unknown.
        let origin = event.origin.as_ref();
        w.bit(origin.is_some())?;
        w.nullable_text(origin.and_then(|o| o.start).map(ListenStart::name))?;
        w.nullable_long(origin.and_then(|o| o.smart_plan_position).map(i64::from))?;
        w.nullable_text(origin.and_then(|o| o.parent_id.as_deref()))?;
        if version >= FIRST_VERSION_WITH_PICK_SURFACE {
            w.nullable_text(origin.and_then(|o| o.pick_surface).map(PickSurface::name))?;
            w.nullable_text(origin.and_then(|o| o.personal_changed).map(bit))?;
        }
    }
    w.end_record()
}

/// Where a document's text comes from, piece by piece.
trait Source {
    /// Puts the next piece, UTF-8, into `out` (empty), which may end inside a character; nothing
    /// at the end.
    fn next(&mut self, out: &mut Vec<u8>) -> io::Result<()>;
}

/// How much of a document is held at once.
const PIECE_BYTES: usize = 16 * 1024;

impl Source for &[u8] {
    fn next(&mut self, out: &mut Vec<u8>) -> io::Result<()> {
        let left = *self;
        let (piece, rest) = left.split_at(left.len().min(PIECE_BYTES));
        out.extend_from_slice(piece);
        *self = rest;
        Ok(())
    }
}

/// The text of a picked file from its bytes, as the phone reads it (`LocalBackupBytes`). A backup
/// is ASCII, or UTF-16 with its byte order mark when an editor saved it again; a byte above ASCII
/// is in no backup, and reads as a character that is not.
struct Document<R> {
    file: R,
    bytes: Vec<u8>,
    /// The bytes at the start of `bytes` that are not characters yet: the file's first, or half of
    /// a UTF-16 unit.
    held: usize,
    started: bool,
    /// Which byte of a UTF-16 unit is the high one; `None` for one byte a character.
    high_byte: Option<usize>,
    /// The first unit of a character of two, read without the second.
    surrogate: Option<u16>,
}

fn push_char(c: char, out: &mut Vec<u8>) {
    out.extend_from_slice(c.encode_utf8(&mut [0; 4]).as_bytes());
}

impl<R: Read> Document<R> {
    fn new(file: R) -> Self {
        Document {
            file,
            bytes: vec![0; PIECE_BYTES],
            held: 0,
            started: false,
            high_byte: None,
            surrogate: None,
        }
    }

    fn push_unit(&mut self, unit: u16, out: &mut Vec<u8>) {
        if let Some(first) = self.surrogate.take() {
            if let Some(Ok(c)) = char::decode_utf16([first, unit]).next() {
                return push_char(c, out);
            }
            push_char(char::REPLACEMENT_CHARACTER, out);
        }
        match char::from_u32(u32::from(unit)) {
            Some(c) => push_char(c, out),
            None if unit < 0xDC00 => self.surrogate = Some(unit),
            None => push_char(char::REPLACEMENT_CHARACTER, out),
        }
    }
}

impl<R: Read> Source for Document<R> {
    fn next(&mut self, out: &mut Vec<u8>) -> io::Result<()> {
        while out.is_empty() {
            let count = match self.file.read(&mut self.bytes[self.held..]) {
                Err(e) if e.kind() == io::ErrorKind::Interrupted => continue,
                read => read?,
            };
            if count == 0 {
                if self.surrogate.take().is_some() {
                    push_char(char::REPLACEMENT_CHARACTER, out);
                }
                return Ok(());
            }
            self.held += count;
            if self.held < 2 && !self.started {
                continue;
            }
            let mut at = 0;
            if !self.started {
                self.started = true;
                self.high_byte = match self.bytes[..2] {
                    [0xFF, 0xFE] => Some(1),
                    [0xFE, 0xFF] => Some(0),
                    _ => None,
                };
                at = if self.high_byte.is_some() { 2 } else { 0 };
            }
            match self.high_byte {
                None => {
                    for part in
                        self.bytes[at..self.held].chunk_by(|a, b| a.is_ascii() == b.is_ascii())
                    {
                        if part[0].is_ascii() {
                            out.extend_from_slice(part);
                        } else {
                            part.iter()
                                .for_each(|_| push_char(char::REPLACEMENT_CHARACTER, out));
                        }
                    }
                    at = self.held;
                }
                Some(high) => {
                    while at + 2 <= self.held {
                        let unit =
                            u16::from_be_bytes([self.bytes[at + high], self.bytes[at + 1 - high]]);
                        self.push_unit(unit, out);
                        at += 2;
                    }
                }
            }
            self.bytes.copy_within(at..self.held, 0);
            self.held -= at;
        }
        Ok(())
    }
}

/// How many UTF-16 units a piece of UTF-8 text is: one a character, two for one of four bytes,
/// told by its first byte, so a character cut between two pieces counts once.
fn units(piece: &[u8]) -> usize {
    if piece.is_ascii() {
        return piece.len();
    }
    piece
        .iter()
        .map(|b| match b {
            0x80..=0xBF => 0,
            0xF0.. => 2,
            _ => 1,
        })
        .sum()
}

/// Reads the records of a document field by field (`RecordReader`): neither the document nor a
/// line of it is held whole.
struct Records<S> {
    source: S,
    piece: Vec<u8>,
    at: usize,
    document: usize,
    record: usize,
    field: Vec<u8>,
    /// The line of the record being read, from 1.
    number: usize,
    /// Whether the record has a field that was not read yet.
    more: bool,
    /// Whether a line break ended the record read last.
    ends_with_line_break: bool,
    /// Why the source could not be read; the reading ends with it.
    failed: Option<io::Error>,
}

impl<S: Source> Records<S> {
    fn new(source: S) -> Self {
        Records {
            source,
            piece: Vec::new(),
            at: 0,
            document: 0,
            record: 0,
            field: Vec::new(),
            number: 0,
            more: false,
            ends_with_line_break: false,
            failed: None,
        }
    }

    /// The next piece of the document; `false` at its end.
    fn fill(&mut self) -> Result<bool, FormatError> {
        self.at = 0;
        self.piece.clear();
        if let Err(e) = self.source.next(&mut self.piece) {
            self.piece.clear();
            let told = e.to_string();
            self.failed = Some(e);
            return error(told);
        }
        self.document += units(&self.piece);
        if self.document > MAX_TEXT_CHARS {
            return error("Backup exceeds the supported size");
        }
        Ok(!self.piece.is_empty())
    }

    /// Goes to the next record and returns its first field, its tag; `None` at the end.
    fn next_record(&mut self) -> Result<Option<String>, FormatError> {
        if self.at == self.piece.len() && !self.fill()? {
            return Ok(None);
        }
        self.number += 1;
        self.record = 0;
        self.more = true;
        self.ends_with_line_break = false;
        let tag = self.next()?.to_owned();
        if tag.is_empty() && !self.more {
            return error(format!("Blank record at line {}", self.number));
        }
        Ok(Some(tag))
    }

    fn next(&mut self) -> Result<&str, FormatError> {
        if !self.more {
            return self.invalid();
        }
        self.field.clear();
        let mut length = 0;
        loop {
            if self.at == self.piece.len() && !self.fill()? {
                self.more = false;
                break;
            }
            let rest = &self.piece[self.at..];
            let end = rest.iter().position(|b| matches!(b, b'\t' | b'\n'));
            let part = &rest[..end.unwrap_or(rest.len())];
            let part_units = units(part);
            length += part_units;
            self.record += part_units;
            if self.record > MAX_RECORD_CHARS {
                return error(format!(
                    "Backup record exceeds the supported size at line {}",
                    self.number
                ));
            }
            // One more than a field may have: the line may end in CR LF.
            if length > MAX_ENCODED_FIELD_CHARS + 1 {
                return self.field_too_long();
            }
            self.field.extend_from_slice(part);
            self.at += part.len();
            if let Some(end) = end {
                if rest[end] == b'\n' {
                    self.more = false;
                    self.ends_with_line_break = true;
                }
                self.at += 1;
                self.record += 1;
                break;
            }
        }
        if !self.more && self.field.last() == Some(&b'\r') {
            self.field.pop();
            length -= 1;
        }
        if length > MAX_ENCODED_FIELD_CHARS {
            return self.field_too_long();
        }
        match std::str::from_utf8(&self.field) {
            Ok(field) => Ok(field),
            Err(_) => error(format!("Invalid record at line {}", self.number)),
        }
    }

    /// Refuses a record with more fields than were read of it.
    fn end_record(&self) -> Result<(), FormatError> {
        if self.more {
            return self.invalid();
        }
        Ok(())
    }

    fn invalid<T>(&self) -> Result<T, FormatError> {
        error(format!("Invalid record at line {}", self.number))
    }

    fn field_too_long<T>(&self) -> Result<T, FormatError> {
        error(format!(
            "Backup field exceeds the supported size at line {}",
            self.number
        ))
    }
}

/// The texts of a snapshot as it is read, each distinct one kept once (`KeptTexts`): a file names a
/// song again in every listen and playlist row. Refuses more than [`MAX_KEPT_TEXT_CHARS`] of them,
/// and more track ids than a file may describe tracks, for every id named has to be described.
#[derive(Default)]
struct KeptTexts {
    track_ids: HashSet<Arc<str>>,
    others: HashSet<Arc<str>>,
    units: usize,
}

impl KeptTexts {
    fn track_id(&mut self, text: &str) -> Result<Arc<str>, FormatError> {
        if let Some(kept) = self.track_ids.get(text) {
            return Ok(Arc::clone(kept));
        }
        if self.track_ids.len() >= MAX_TRACKS {
            return error("Too many track references");
        }
        keep_text(text, &mut self.track_ids, &mut self.units)
    }

    fn other(&mut self, text: &str) -> Result<Arc<str>, FormatError> {
        match self.others.get(text) {
            Some(kept) => Ok(Arc::clone(kept)),
            None => keep_text(text, &mut self.others, &mut self.units),
        }
    }

    fn nullable(&mut self, text: Option<String>) -> Result<Option<Arc<str>>, FormatError> {
        text.map(|text| self.other(&text)).transpose()
    }
}

fn keep_text(
    text: &str,
    texts: &mut HashSet<Arc<str>>,
    kept: &mut usize,
) -> Result<Arc<str>, FormatError> {
    *kept += kt::len16(text);
    if *kept > MAX_KEPT_TEXT_CHARS {
        return error("Backup exceeds the supported size");
    }
    let text: Arc<str> = Arc::from(text);
    texts.insert(Arc::clone(&text));
    Ok(text)
}

fn parse_bit(value: &str, label: &str) -> Result<bool, FormatError> {
    match value {
        "1" => Ok(true),
        "0" => Ok(false),
        _ => error(format!("Invalid {label}")),
    }
}

fn parse_long(value: &str, label: &str) -> Result<i64, FormatError> {
    kt::to_long(value).map_or_else(|| error(format!("Invalid {label}")), Ok)
}

fn parse_int(value: &str, label: &str) -> Result<i32, FormatError> {
    kt::to_int(value).map_or_else(|| error(format!("Invalid {label}")), Ok)
}

fn decode_nullable_long(value: &str, label: &str) -> Result<Option<i64>, FormatError> {
    if value == "n" {
        Ok(None)
    } else {
        parse_long(value, label).map(Some)
    }
}

fn decode_field(value: &str, label: &str) -> Result<String, FormatError> {
    let Some(body) = value.strip_prefix('s') else {
        return error(format!("Invalid {label}"));
    };
    if kt::longer16(value, MAX_ENCODED_FIELD_CHARS) {
        return error(format!("{label} exceeds the supported size"));
    }
    let Some(bytes) = kt::field_hex_bytes(body) else {
        return error(format!("Invalid {label}"));
    };
    String::from_utf8(bytes).map_or_else(|_| error(format!("Invalid UTF-8 in {label}")), Ok)
}

fn decode_nullable_field(value: &str, label: &str) -> Result<Option<String>, FormatError> {
    if value == "n" {
        Ok(None)
    } else {
        decode_field(value, label).map(Some)
    }
}

fn decode_origin<S: Source>(
    record: &mut Records<S>,
    version: i32,
    texts: &mut KeptTexts,
) -> Result<Option<ListenOrigin>, FormatError> {
    let present = parse_bit(record.next()?, "history origin flag")?;
    let start = decode_nullable_field(record.next()?, "history start")?;
    let position = decode_nullable_long(record.next()?, "history plan position")?;
    let parent = texts.nullable(decode_nullable_field(record.next()?, "history parent")?)?;
    let (surface, personal) = if version >= FIRST_VERSION_WITH_PICK_SURFACE {
        let surface = decode_nullable_field(record.next()?, "history pick surface")?;
        let personal = match decode_nullable_field(record.next()?, "history personal flag")? {
            Some(flag) => Some(parse_bit(&flag, "history personal flag")?),
            None => None,
        };
        (surface, personal)
    } else {
        (None, None)
    };
    if !present {
        if start.is_some()
            || position.is_some()
            || parent.is_some()
            || surface.is_some()
            || personal.is_some()
        {
            return record.invalid();
        }
        return Ok(None);
    }
    let smart_plan_position = match position {
        Some(p) if (1..=i64::from(i32::MAX)).contains(&p) => Some(p as i32),
        Some(_) => return record.invalid(),
        None => None,
    };
    Ok(Some(ListenOrigin {
        // A start or surface named by a newer build is unknown here, as in the listening log.
        start: start.as_deref().and_then(ListenStart::from_name),
        smart_plan_position,
        parent_id: parent,
        pick_surface: surface.as_deref().and_then(PickSurface::from_name),
        personal_changed: personal,
    }))
}

/// The text after `key=` in the first pair of a "K" list that starts with it.
fn look_value<'a>(look: &'a str, key: &str) -> Option<&'a str> {
    look.split(';')
        .find_map(|pair| pair.strip_prefix(key).and_then(|r| r.strip_prefix('=')))
}

/// The first pair for `key` whose value is a strict boolean.
fn look_switch(look: &str, key: &str) -> Option<bool> {
    look.split(';').find_map(|pair| {
        pair.strip_prefix(key)
            .and_then(|r| r.strip_prefix('='))
            .and_then(kt::to_boolean_strict)
    })
}

#[derive(Default)]
struct LookRecord {
    appearance: Appearance,
    style: Option<PageHeaderStyle>,
    smart: Option<bool>,
    habits: Option<bool>,
    adaptive: Option<bool>,
    folders: Option<std::collections::BTreeSet<String>>,
    levels: Option<String>,
    presets: Option<Vec<CustomEqualizerPreset>>,
    orders: Option<lj_library::PlaylistSortOrders>,
    kept_history: Vec<String>,
    kept_playlists: Vec<String>,
    kept_exclusions: Vec<String>,
    kept_heart_times: Vec<String>,
    /// The heart times' value as written: read once the "F" records are.
    heart_times: Option<String>,
    /// The record counts' value as written: checked once every record is read.
    record_counts: Option<String>,
    other: Vec<String>,
}

/// `LocalBackupCodec.decode`: the snapshot `text` holds, or why it is no backup (a file cut short
/// as well, told in the words of [`CutShort`]).
pub fn decode(text: &str) -> Result<Snapshot, FormatError> {
    match decode_records(&mut Records::new(text.as_bytes()))? {
        Ok(snapshot) => Ok(snapshot),
        Err(cut) => Err(FormatError(cut.to_string())),
    }
}

/// `readLocalBackup`: the snapshot the bytes of a picked file hold, read piece by piece, a file
/// its own record counts show cut short told apart. Nothing is known of it until all of it was
/// read and checked.
pub fn read(file: impl Read) -> Result<Snapshot, BackupError> {
    let mut records = Records::new(Document::new(file));
    let read = decode_records(&mut records);
    if let Some(e) = records.failed {
        return Err(e.into());
    }
    match read? {
        Ok(snapshot) => Ok(snapshot),
        Err(cut) => Err(BackupError::CutShort(cut)),
    }
}

/// Whether the record counts a file gives (`value`, its [`RECORD_COUNTS_KEY`]) are its own and
/// match `read`, the records read of each of [`COUNTED_RECORDS`]: `Ok(true)` when they are and
/// do, `Ok(false)` for a file that gives none or gives another file's (an older desktop's backup
/// carrying a pair it read), a [`CutShort`] when they do not match, and an error for a value no
/// build wrote.
fn check_record_counts(
    ends_with_line_break: bool,
    value: Option<&str>,
    created_at_ms: i64,
    read: [usize; 9],
) -> Result<Result<bool, CutShort>, FormatError> {
    let Some(value) = value else {
        return Ok(Ok(false));
    };
    let Some((created, counts)) = decode_record_counts(value) else {
        return error("Invalid record counts");
    };
    if created != created_at_ms {
        return Ok(Ok(false));
    }
    // The writer ends every record with a line break: a file that does not end with one lost the
    // end of its last line.
    if !ends_with_line_break {
        return Ok(Err(CutShort("its last record is not whole".to_owned())));
    }
    for ((tag, written), found) in COUNTED_RECORDS.iter().zip(counts).zip(read) {
        if written != found {
            return Ok(Err(CutShort(format!(
                "it says it holds {written} \"{tag}\" records and holds {found}"
            ))));
        }
    }
    Ok(Ok(true))
}

/// The work of [`decode`] and [`read`]: the snapshot, or a [`CutShort`] for a file that is whole in
/// its form but not in its counts, or the error of a document that is no backup.
fn decode_records<S: Source>(
    record: &mut Records<S>,
) -> Result<Result<Snapshot, CutShort>, FormatError> {
    let Some(header) = record.next_record()? else {
        return error("Backup is empty");
    };
    if header != HEADER {
        return error("Not a LatentJam local backup");
    }
    let version = parse_int(record.next()?, "format version")?;
    record.end_record()?;
    if !(LEGACY_FORMAT_VERSION..=FORMAT_VERSION).contains(&version) {
        return error(format!("Unsupported backup version: {version}"));
    }

    let mut created_at_ms: Option<i64> = None;
    let mut settings: Option<BackupSettings> = None;
    let mut page_layout: Option<PageLayout> = None;
    let mut artist_variety: Option<i32> = None;
    let mut sorts: Option<(
        crate::settings::SortChoice<lj_library::SongSort>,
        crate::settings::SortChoice<lj_library::AlbumSort>,
        crate::settings::SortChoice<lj_library::AlbumSort>,
    )> = None;
    let mut group_orders: Option<GroupSortOrders> = None;
    let mut look: Option<LookRecord> = None;
    let mut snapshot = Snapshot::empty(0, BackupSettings::phone_defaults());
    snapshot.format_version = version;
    let mut verdict_members = 0usize;
    let mut playlist_tracks = 0usize;
    let mut hidden_records = 0usize;
    let mut excluded_track_records = 0usize;
    let mut excluded_artist_records = 0usize;

    let mut texts = KeptTexts::default();
    let mut last_record: Option<String> = None;
    while let Some(tag) = record.next_record()? {
        match tag.as_str() {
            "C" => {
                if created_at_ms.is_some() {
                    return error("Duplicate creation record");
                }
                created_at_ms = Some(parse_long(record.next()?, "creation time")?);
            }
            "S" => {
                if settings.is_some() {
                    return error("Duplicate settings record");
                }
                let mut s = BackupSettings::phone_defaults();
                s.theme_mode = ThemeMode::from_name(record.next()?)
                    .map_or_else(|| error("Unknown theme"), Ok)?;
                s.start_page = StartPage::from_persisted(record.next()?)
                    .map_or_else(|| error("Unknown start page"), Ok)?;
                s.track_color_mode = TrackColorMode::from_persisted(record.next()?)
                    .map_or_else(|| error("Unknown track colour mode"), Ok)?;
                s.smart_queue_length = parse_int(record.next()?, "SMART queue length")?;
                s.save_listening_history = parse_bit(record.next()?, "save listening history")?;
                s.remember_searches = parse_bit(record.next()?, "remember searches")?;
                if version >= 3 {
                    s.include_novelty_mixes = parse_bit(record.next()?, "include novelty mixes")?;
                    s.normalize_volume = parse_bit(record.next()?, "normalize volume")?;
                    s.crossfade_seconds = parse_int(record.next()?, "crossfade seconds")?;
                }
                settings = Some(s);
            }
            "L" => {
                if version < 4 {
                    return error("Legacy backups cannot encode page layouts");
                }
                if page_layout.is_some() {
                    return error("Duplicate page layout record");
                }
                page_layout = Some(
                    PageLayout::decode(record.next()?)
                        .map_or_else(|| error("Invalid page layout"), Ok)?,
                );
            }
            "V" => {
                if version < 6 {
                    return error("Older backups cannot encode artist variety");
                }
                if artist_variety.is_some() {
                    return error("Duplicate artist variety record");
                }
                artist_variety = Some(parse_int(record.next()?, "artist variety")?);
            }
            "G" => {
                if version < 8 {
                    return error("Older backups cannot encode group sort orders");
                }
                if group_orders.is_some() {
                    return error("Duplicate group sort orders");
                }
                group_orders = Some(
                    GroupSortOrders::strict(record.next()?)
                        .map_or_else(|| error("Unknown group sort orders"), Ok)?,
                );
            }
            "O" => {
                // v6 as well as v7: an interim v6 file already carries it and keeps its orders.
                if version < 6 {
                    return error("Older backups cannot encode sort orders");
                }
                if sorts.is_some() {
                    return error("Duplicate sort order record");
                }
                let song = strict_song_sort(record.next()?)
                    .map_or_else(|| error("Unknown song sort"), Ok)?;
                let album = strict_album_sort(record.next()?)
                    .map_or_else(|| error("Unknown album sort"), Ok)?;
                let artist_album = strict_artist_album_sort(record.next()?)
                    .map_or_else(|| error("Unknown artist album sort"), Ok)?;
                sorts = Some((song, album, artist_album));
            }
            "K" => {
                if version < FIRST_VERSION_WITH_APPEARANCE {
                    return error("Older backups cannot encode appearance");
                }
                if look.is_some() {
                    return error("Duplicate appearance record");
                }
                // Tolerant: a key from a later build, or one it dropped, falls back field by field.
                let encoded = decode_field(record.next()?, "appearance")?;
                if !encoded.starts_with(APPEARANCE_PREFIX) {
                    return error("Unknown appearance");
                }
                let presets = look_value(&encoded, EQUALIZER_PRESETS_KEY).and_then(|value| {
                    if value.is_empty() {
                        Some(Vec::new())
                    } else if eq_presets::is_encoded(value) {
                        Some(eq_presets::decode(value))
                    } else {
                        None
                    }
                });
                let kept = |key: &str| match look_value(&encoded, key) {
                    None => Ok(Vec::new()),
                    Some(value) => decode_kept_lines(value)
                        .filter(|lines| lines.iter().all(|l| is_kept_line(l)))
                        .map_or_else(|| error("Invalid kept lines"), Ok),
                };
                let kept_history = kept(HISTORY_KEPT_KEY)?;
                let kept_playlists = kept(PLAYLISTS_KEPT_KEY)?;
                let kept_exclusions = kept(EXCLUSIONS_KEPT_KEY)?;
                let kept_heart_times = kept(HEART_TIMES_KEPT_KEY)?;
                let heart_times = look_value(&encoded, HEART_TIMES_KEY).map(str::to_owned);
                let record_counts = look_value(&encoded, RECORD_COUNTS_KEY).map(str::to_owned);
                let other = encoded[APPEARANCE_PREFIX.len()..]
                    .split(';')
                    .filter(|pair| is_other_look_pair(pair))
                    .map(str::to_owned)
                    .collect();
                look = Some(LookRecord {
                    kept_history,
                    kept_playlists,
                    kept_exclusions,
                    kept_heart_times,
                    heart_times,
                    record_counts,
                    other,
                    appearance: Appearance::decode(&encoded),
                    smart: look_switch(&encoded, SMART_SWITCH_KEY),
                    habits: look_switch(&encoded, HABITS_SWITCH_KEY),
                    adaptive: look_switch(&encoded, ADAPTIVE_CROSSFADE_SWITCH_KEY),
                    folders: look_value(&encoded, ALBUM_FOLDERS_KEY).map(album_folders::decode),
                    levels: look_value(&encoded, OUTPUT_LEVELS_KEY)
                        .filter(|l| is_output_levels(l))
                        .map(str::to_owned),
                    presets,
                    orders: look_value(&encoded, PLAYLIST_ORDERS_KEY)
                        .and_then(kt::payload_hex_decode)
                        .and_then(|line| lj_library::PlaylistSortOrders::read(&line)),
                    // Tolerant as well: a style from a later build is the default.
                    style: Some(PageHeaderStyle::from_persisted(record.next()?)),
                });
            }
            "T" => {
                if snapshot.tracks.len() >= MAX_TRACKS {
                    return error("Too many track references");
                }
                snapshot.tracks.push(TrackReference {
                    original_id: texts.track_id(&decode_field(record.next()?, "track id")?)?,
                    title: texts.nullable(decode_nullable_field(record.next()?, "track title")?)?,
                    artist: texts
                        .nullable(decode_nullable_field(record.next()?, "track artist")?)?,
                    album: texts.nullable(decode_nullable_field(record.next()?, "track album")?)?,
                    duration_ms: decode_nullable_long(record.next()?, "track duration")?,
                });
            }
            "P" => {
                if snapshot.playlists.len() >= MAX_PLAYLISTS {
                    return error("Too many playlists");
                }
                let id = texts.other(&decode_field(record.next()?, "playlist id")?)?;
                let name = texts.other(&decode_field(record.next()?, "playlist name")?)?;
                let created = parse_long(record.next()?, "playlist creation time")?;
                let include_in_smart =
                    version >= 2 && parse_bit(record.next()?, "playlist SMART flag")?;
                let room = MAX_PLAYLIST_TRACKS - playlist_tracks;
                // The lists grow as rows are read: the size a file claims reserves nothing.
                let mut manual = Vec::new();
                let added = if version >= 10 {
                    let Ok(count) = usize::try_from(parse_int(record.next()?, "playlist size")?)
                    else {
                        return record.invalid();
                    };
                    if count > room {
                        return error("Too many playlist entries");
                    }
                    for _ in 0..count {
                        let id = decode_field(record.next()?, "playlist track id")?;
                        manual.push(texts.track_id(&id)?);
                    }
                    let mut added = Vec::with_capacity(manual.len());
                    for _ in 0..count {
                        let id = decode_field(record.next()?, "playlist addition id")?;
                        added.push(texts.track_id(&id)?);
                    }
                    added
                } else {
                    while record.more {
                        if manual.len() >= room {
                            return error("Too many playlist entries");
                        }
                        let id = decode_field(record.next()?, "playlist track id")?;
                        manual.push(texts.track_id(&id)?);
                    }
                    manual.clone()
                };
                manual.shrink_to_fit();
                playlist_tracks += manual.len();
                snapshot.playlists.push(BackupPlaylist {
                    id,
                    name,
                    created_at_ms: created,
                    track_reference_ids: manual,
                    include_in_smart,
                    added_track_reference_ids: added,
                });
            }
            "H" => {
                if snapshot.listening_history.len() >= MAX_HISTORY_EVENTS {
                    return error("Too many history events");
                }
                let track_reference_id =
                    texts.track_id(&decode_field(record.next()?, "history track id")?)?;
                let started_at_ms = parse_long(record.next()?, "history start time")?;
                let played_ms = parse_long(record.next()?, "history played time")?;
                let track_duration_ms = decode_nullable_long(record.next()?, "history duration")?;
                let completed = parse_bit(record.next()?, "history completed flag")?;
                let skipped = parse_bit(record.next()?, "history skipped flag")?;
                let shuffle_mode = texts.nullable(decode_nullable_field(
                    record.next()?,
                    "history shuffle mode",
                )?)?;
                let listened_ms = if version >= 3 {
                    decode_nullable_long(record.next()?, "history listened time")?
                } else {
                    None
                };
                let origin = if version >= 5 {
                    decode_origin(record, version, &mut texts)?
                } else {
                    None
                };
                snapshot.listening_history.push(BackupListen {
                    track_reference_id,
                    started_at_ms,
                    played_ms,
                    track_duration_ms,
                    completed,
                    skipped,
                    shuffle_mode,
                    listened_ms,
                    origin,
                });
            }
            "Q" => {
                if snapshot.recent_searches.len() >= MAX_SEARCHES {
                    return error("Too many recent searches");
                }
                let search = decode_field(record.next()?, "recent search")?;
                texts.other(&search)?;
                snapshot.recent_searches.push(search);
            }
            "D" => {
                if hidden_records >= MAX_TRACKS {
                    return error("Too many hidden track records");
                }
                hidden_records += 1;
                let text = decode_field(record.next()?, "hidden track id")?;
                texts.track_id(&text)?;
                snapshot.hidden_track_reference_ids.insert(text);
            }
            "X" => {
                if excluded_track_records >= MAX_TRACKS {
                    return error("Too many excluded track records");
                }
                excluded_track_records += 1;
                let text = decode_field(record.next()?, "excluded track id")?;
                texts.track_id(&text)?;
                snapshot.smart_excluded_track_reference_ids.insert(text);
            }
            "A" => {
                if excluded_artist_records >= MAX_ARTIST_EXCLUSIONS {
                    return error("Too many artist exclusion records");
                }
                excluded_artist_records += 1;
                let text = decode_field(record.next()?, "excluded artist")?;
                texts.other(&text)?;
                snapshot.smart_excluded_artists.insert(text);
            }
            "F" => {
                if version < FIRST_VERSION_WITH_FAVORITES {
                    return error("Older backups cannot encode favourites");
                }
                if snapshot.favorite_track_reference_ids.len() >= MAX_TRACKS {
                    return error("Too many favourites");
                }
                let id = decode_field(record.next()?, "favourite track id")?;
                snapshot
                    .favorite_track_reference_ids
                    .push(texts.track_id(&id)?);
            }
            "N" => {
                if version < FIRST_VERSION_WITH_FAVORITES {
                    return error("Older backups cannot encode duplicate decisions");
                }
                if snapshot.duplicate_verdicts.len() >= MAX_DUPLICATE_VERDICTS {
                    return error("Too many duplicate decisions");
                }
                let mut verdict = Vec::new();
                while record.more {
                    if verdict.len() >= MAX_DUPLICATE_VERDICT_MEMBERS - verdict_members {
                        return error("Too many duplicate decision entries");
                    }
                    let id = decode_field(record.next()?, "duplicate decision track id")?;
                    verdict.push(texts.track_id(&id)?);
                }
                // A verdict keeps at least two recordings apart; one alone says nothing.
                if verdict.len() < 2 {
                    return record.invalid();
                }
                verdict_members += verdict.len();
                snapshot.duplicate_verdicts.push(verdict);
            }
            _ => {
                return error(format!("Unknown backup record at line {}", record.number));
            }
        }
        record.end_record()?;
        last_record = Some(tag);
    }

    snapshot.created_at_ms = created_at_ms.map_or_else(|| error("Missing creation record"), Ok)?;
    let mut s = settings.map_or_else(|| error("Missing settings record"), Ok)?;
    // Every writer of these versions writes the look before the lists: a file without it lost
    // every line from there on.
    if version >= FIRST_VERSION_WITH_APPEARANCE && look.is_none() {
        return Ok(Err(CutShort("it has no look record".to_owned())));
    }
    let read = [
        snapshot.tracks.len(),
        snapshot.playlists.len(),
        snapshot.listening_history.len(),
        snapshot.recent_searches.len(),
        hidden_records,
        excluded_track_records,
        excluded_artist_records,
        snapshot.favorite_track_reference_ids.len(),
        snapshot.duplicate_verdicts.len(),
    ];
    let counts = look.as_ref().and_then(|l| l.record_counts.as_deref());
    snapshot.complete = match check_record_counts(
        record.ends_with_line_break,
        counts,
        snapshot.created_at_ms,
        read,
    )? {
        Ok(complete) => complete,
        Err(cut) => return Ok(Err(cut)),
    };
    s.page_layout = page_layout.unwrap_or_default();
    s.artist_variety = artist_variety.unwrap_or(DEFAULT_ARTIST_VARIETY);
    let (song, album, artist_album) = sorts.unwrap_or((
        DEFAULT_SONG_SORT,
        DEFAULT_ALBUM_SORT,
        DEFAULT_ARTIST_ALBUM_SORT,
    ));
    s.song_sort = song;
    s.album_sort = album;
    s.artist_album_sort = artist_album;
    s.group_sort_orders = group_orders.unwrap_or_default();
    let look = look.unwrap_or_default();
    s.appearance = look.appearance;
    s.page_header_style = look.style.unwrap_or(PageHeaderStyle::Dots);
    s.smart_enabled = look.smart;
    s.learn_from_habits = look.habits;
    s.adaptive_crossfade = look.adaptive;
    s.album_folders = look.folders;
    s.output_levels = look.levels;
    s.custom_equalizer_presets = look.presets;
    s.playlist_orders = look.orders;
    s.other_look_pairs = look.other;
    snapshot.settings = s;
    snapshot.kept_history_lines = look.kept_history;
    snapshot.kept_playlist_lines = look.kept_playlists;
    snapshot.kept_exclusion_lines = look.kept_exclusions;
    // Only a file that does not count its records needs it (one that does is whole), and only a
    // record of a section's list (one of the tracks or the settings shortens no section).
    if !snapshot.complete {
        snapshot.last_record =
            last_record.filter(|tag| COUNTED_RECORDS[1..].contains(&tag.as_str()));
    }
    snapshot.kept_heart_time_lines = look.kept_heart_times;
    snapshot.heart_times = match look.heart_times {
        None => None,
        Some(value) => Some(
            decode_heart_times(&value, &snapshot.favorite_track_reference_ids)
                .map_or_else(|| error("Invalid heart times"), Ok)?,
        ),
    };
    validate(&snapshot)?;
    Ok(Ok(snapshot))
}

/// The items `kept` marks; none when it is `None`.
fn pick<T>(items: Vec<T>, kept: Option<Vec<bool>>) -> Vec<T> {
    match kept {
        None => Vec::new(),
        Some(kept) => items
            .into_iter()
            .zip(kept)
            .filter_map(|(item, keep)| keep.then_some(item))
            .collect(),
    }
}

/// The largest "K" text a field carries ([`fits_a_field`]'s bound; the look's added parts are
/// ASCII, one byte and one UTF-16 unit a character).
const MAX_LOOK_BYTES: usize = (MAX_ENCODED_FIELD_CHARS - 1) / 2;

/// Makes the kept lines and the heart times fit in the "K" field, so the backup is made whatever
/// their number: as many as fit, in a fixed order — the heart times first (data this build reads,
/// a few bytes each), then the heart times' unread lines, the playlists', the SMART exclusions',
/// and the listening log's,
/// each in its own order; one that does not fit is left out and the next ones are still tried.
/// Returns how many were left out (0 when everything fits, as almost always).
pub fn fit_kept(snapshot: &mut Snapshot) -> usize {
    if snapshot.format_version < FIRST_VERSION_WITH_APPEARANCE {
        return 0;
    }
    if fits_a_field(&encode_look(snapshot)) {
        return 0;
    }
    let times = snapshot.heart_times.take();
    let heart_lines = std::mem::take(&mut snapshot.kept_heart_time_lines);
    let playlist_lines = std::mem::take(&mut snapshot.kept_playlist_lines);
    let exclusion_lines = std::mem::take(&mut snapshot.kept_exclusion_lines);
    let history_lines = std::mem::take(&mut snapshot.kept_history_lines);
    let base = encode_look(snapshot).len();
    let mut room = MAX_LOOK_BYTES.saturating_sub(base);
    let mut left_out = 0;
    // Which items of a key fit: `;key=` once, then each item, with a comma before every one but
    // the first. `None` when not even the key fits. The key is written when an item is, or
    // always (the heart times, whose empty value says "none").
    let mut take = |key: &str, costs: Vec<usize>, always: bool| -> Option<Vec<bool>> {
        let mut used = key.len() + 2;
        if used > room {
            left_out += costs.len();
            return None;
        }
        let mut any = false;
        let kept: Vec<bool> = costs
            .iter()
            .map(|cost| {
                let cost = cost + usize::from(any);
                let fits = used + cost <= room;
                if fits {
                    used += cost;
                    any = true;
                } else {
                    left_out += 1;
                }
                fits
            })
            .collect();
        if any || always {
            room -= used;
        }
        Some(kept)
    };
    let hex_costs = |lines: &[String]| lines.iter().map(|l| 2 * l.len()).collect::<Vec<_>>();
    if let Some(times) = times {
        let places = favorite_places(snapshot);
        let costs = times
            .iter()
            .map(|(id, at)| {
                places
                    .get(id.as_str())
                    .map_or(0, |p| heart_time_text(*p, *at).len())
            })
            .collect();
        let kept = take(HEART_TIMES_KEY, costs, true);
        snapshot.heart_times = kept.is_some().then(|| pick(times, kept));
    }
    let kept = take(HEART_TIMES_KEPT_KEY, hex_costs(&heart_lines), false);
    snapshot.kept_heart_time_lines = pick(heart_lines, kept);
    let kept = take(PLAYLISTS_KEPT_KEY, hex_costs(&playlist_lines), false);
    snapshot.kept_playlist_lines = pick(playlist_lines, kept);
    let kept = take(EXCLUSIONS_KEPT_KEY, hex_costs(&exclusion_lines), false);
    snapshot.kept_exclusion_lines = pick(exclusion_lines, kept);
    let kept = take(HISTORY_KEPT_KEY, hex_costs(&history_lines), false);
    snapshot.kept_history_lines = pick(history_lines, kept);
    left_out
}

/// `LocalBackupCodec.validate`: what a snapshot must be before it is written or applied.
pub fn validate(snapshot: &Snapshot) -> Result<(), FormatError> {
    let version = snapshot.format_version;
    let s = &snapshot.settings;
    if !(LEGACY_FORMAT_VERSION..=FORMAT_VERSION).contains(&version) {
        return error("Unsupported backup version");
    }
    if snapshot.created_at_ms < 0 {
        return error("Invalid backup creation time");
    }
    if !SMART_QUEUE_LENGTH_OPTIONS.contains(&s.smart_queue_length) {
        return error("Unsupported SMART queue length");
    }
    if !(0..=MAX_CROSSFADE_SECONDS).contains(&s.crossfade_seconds) {
        return error("Unsupported crossfade duration");
    }
    if !(0..ARTIST_VARIETY_LEVELS).contains(&s.artist_variety) {
        return error("Unsupported artist variety");
    }
    if version < 6 && s.artist_variety != DEFAULT_ARTIST_VARIETY {
        return error("Older backups cannot encode artist variety");
    }
    if version < 8 && s.group_sort_orders != GroupSortOrders::default() {
        return error("Older backups cannot encode group sort orders");
    }
    if !ARTIST_ALBUM_SORTS.contains(&s.artist_album_sort.sort) {
        return error("Unsupported artist album sort");
    }
    if version < 6
        && (s.song_sort != DEFAULT_SONG_SORT
            || s.album_sort != DEFAULT_ALBUM_SORT
            || s.artist_album_sort != DEFAULT_ARTIST_ALBUM_SORT)
    {
        return error("Older backups cannot encode sort orders");
    }
    if version < FIRST_VERSION_WITH_APPEARANCE
        && (s.track_color_mode == TrackColorMode::Custom
            || s.appearance != Appearance::default()
            || s.page_header_style != PageHeaderStyle::Dots)
    {
        return error("Older backups cannot encode appearance");
    }
    if !s.appearance.is_supported() {
        return error("Unsupported appearance");
    }
    let kept = || {
        snapshot
            .kept_history_lines
            .iter()
            .chain(&snapshot.kept_playlist_lines)
            .chain(&snapshot.kept_exclusion_lines)
            .chain(&snapshot.kept_heart_time_lines)
    };
    if version < FIRST_VERSION_WITH_APPEARANCE
        && (kept().next().is_some()
            || !s.other_look_pairs.is_empty()
            || snapshot.heart_times.is_some())
    {
        return error("Older backups cannot encode kept lines");
    }
    if kept().any(|line| !is_kept_line(line)) {
        return error("Invalid kept line");
    }
    if let Some(times) = &snapshot.heart_times {
        let places = favorite_places(snapshot);
        let mut seen = HashSet::new();
        if times
            .iter()
            .any(|(id, _)| !places.contains_key(id.as_str()) || !seen.insert(id.as_str()))
        {
            return error("Invalid heart times");
        }
    }
    if s.page_layout != s.page_layout.normalized() {
        return error("Invalid page layout");
    }
    if version < 4 && s.page_layout != PageLayout::default() {
        return error("Legacy backups cannot encode page layouts");
    }
    if version < 3 && (s.include_novelty_mixes || s.normalize_volume || s.crossfade_seconds != 0) {
        return error("Legacy backups cannot encode playback processing settings");
    }
    if snapshot.tracks.len() > MAX_TRACKS {
        return error("Too many track references");
    }
    if snapshot.playlists.len() > MAX_PLAYLISTS {
        return error("Too many playlists");
    }
    if version == LEGACY_FORMAT_VERSION && snapshot.playlists.iter().any(|p| p.include_in_smart) {
        return error("Legacy backups cannot encode playlist SMART flags");
    }
    let entries: usize = snapshot
        .playlists
        .iter()
        .map(|p| p.track_reference_ids.len())
        .sum();
    if entries > MAX_PLAYLIST_TRACKS {
        return error("Too many playlist entries");
    }
    if snapshot.listening_history.len() > MAX_HISTORY_EVENTS {
        return error("Too many history events");
    }
    if snapshot.recent_searches.len() > MAX_SEARCHES {
        return error("Too many recent searches");
    }
    if snapshot.smart_excluded_artists.len() > MAX_ARTIST_EXCLUSIONS {
        return error("Too many artist exclusions");
    }

    let mut known = HashSet::with_capacity(snapshot.tracks.len());
    for track in &snapshot.tracks {
        if kt::is_blank(&track.original_id) || !known.insert(&*track.original_id) {
            return error("Track reference ids must be non-blank and unique");
        }
    }
    if snapshot
        .tracks
        .iter()
        .any(|t| t.duration_ms.is_some_and(|d| d < 0))
    {
        return error("Invalid track duration");
    }
    let mut playlist_ids = HashSet::new();
    for playlist in &snapshot.playlists {
        if kt::is_blank(&playlist.id) || !playlist_ids.insert(&*playlist.id) {
            return error("Playlist ids must be non-blank and unique");
        }
    }
    for playlist in &snapshot.playlists {
        if playlist.created_at_ms < 0
            || playlist
                .track_reference_ids
                .iter()
                .any(|id| !known.contains(&**id))
        {
            return error("Invalid playlist record");
        }
        if !same_occurrences(
            &playlist.added_track_reference_ids,
            &playlist.track_reference_ids,
        ) {
            return error("Playlist orders must contain the same occurrences");
        }
        if version < 10 && playlist.added_track_reference_ids != playlist.track_reference_ids {
            return error("Older backups cannot encode independent playlist orders");
        }
    }
    for event in &snapshot.listening_history {
        let origin = event.origin.as_ref();
        if !known.contains(&*event.track_reference_id)
            || event.started_at_ms < 0
            || event.played_ms < 0
            || event.track_duration_ms.is_some_and(|d| d < 0)
            || event.listened_ms.is_some_and(|d| d < 0)
            // The listening log's own bounds, so a restored event always reloads.
            || origin.and_then(|o| o.smart_plan_position).is_some_and(|p| p < 1)
            || origin.and_then(|o| o.parent_id.as_deref()).is_some_and(str::is_empty)
        {
            return error("Invalid listening event");
        }
    }
    if version < 5
        && snapshot
            .listening_history
            .iter()
            .any(|e| e.origin.is_some())
    {
        return error("Legacy backups cannot encode listening origins");
    }
    if version < FIRST_VERSION_WITH_PICK_SURFACE
        && snapshot.listening_history.iter().any(|e| {
            e.origin
                .as_ref()
                .is_some_and(|o| o.pick_surface.is_some() || o.personal_changed.is_some())
        })
    {
        return error("Older backups cannot encode pick surfaces");
    }
    for search in &snapshot.recent_searches {
        // The recent-search store refuses a query past these bounds; refused here, before any
        // section is applied, rather than mid-restore.
        if kt::is_blank(search)
            || kt::longer16(search, MAX_RECENT_SEARCH_QUERY_CHARS)
            || search.len() > MAX_RECENT_SEARCH_QUERY_BYTES
        {
            return error("Invalid recent search");
        }
    }
    if snapshot
        .hidden_track_reference_ids
        .iter()
        .chain(snapshot.smart_excluded_track_reference_ids.iter())
        .any(|id| !known.contains(id.as_str()))
    {
        return error("Unknown track reference");
    }
    if snapshot
        .smart_excluded_artists
        .iter()
        .any(|a| kt::is_blank(a))
    {
        return error("Excluded artists cannot be blank");
    }
    let favorites = &snapshot.favorite_track_reference_ids;
    let verdicts = &snapshot.duplicate_verdicts;
    if !snapshot.carries_favorites_and_duplicate_decisions()
        && (!favorites.is_empty() || !verdicts.is_empty())
    {
        return error("Older backups cannot encode favourites or duplicate decisions");
    }
    if favorites.len() > MAX_TRACKS {
        return error("Too many favourites");
    }
    let mut hearts = HashSet::new();
    // The store keeps each heart once; a repeat would lose which one is newer.
    if favorites
        .iter()
        .any(|id| !known.contains(&**id) || !hearts.insert(&**id))
    {
        return error("Invalid favourite record");
    }
    if verdicts.len() > MAX_DUPLICATE_VERDICTS {
        return error("Too many duplicate decisions");
    }
    if verdicts.iter().map(Vec::len).sum::<usize>() > MAX_DUPLICATE_VERDICT_MEMBERS {
        return error("Too many duplicate decision entries");
    }
    for verdict in verdicts {
        let distinct: HashSet<&str> = verdict.iter().map(|id| &**id).collect();
        if verdict.len() < 2
            || distinct.len() != verdict.len()
            || verdict.iter().any(|id| !known.contains(&**id))
        {
            return error("Invalid duplicate decision record");
        }
    }
    validate_kept_texts(snapshot)
}

/// An export is held to the bound a reading has ([`KeptTexts`]), so every file written can be read.
fn validate_kept_texts(snapshot: &Snapshot) -> Result<(), FormatError> {
    let mut kept: usize = snapshot
        .tracks
        .iter()
        .map(|t| kt::len16(&t.original_id))
        .sum();
    let mut others: HashSet<&str> = HashSet::new();
    let tracks = snapshot.tracks.iter().flat_map(|t| {
        [&t.title, &t.artist, &t.album]
            .into_iter()
            .filter_map(Option::as_deref)
    });
    let playlists = snapshot.playlists.iter().flat_map(|p| [&*p.id, &*p.name]);
    let listens = snapshot.listening_history.iter().flat_map(|e| {
        let parent = e.origin.as_ref().and_then(|o| o.parent_id.as_deref());
        e.shuffle_mode.as_deref().into_iter().chain(parent)
    });
    let rest = snapshot
        .recent_searches
        .iter()
        .chain(snapshot.smart_excluded_artists.iter())
        .map(String::as_str);
    for text in tracks.chain(playlists).chain(listens).chain(rest) {
        if others.insert(text) {
            kept += kt::len16(text);
        }
    }
    if kept > MAX_KEPT_TEXT_CHARS {
        return error("Backup exceeds the supported size");
    }
    Ok(())
}

fn same_occurrences(a: &[Arc<str>], b: &[Arc<str>]) -> bool {
    if a.len() != b.len() {
        return false;
    }
    let mut counts: HashMap<&str, i64> = HashMap::new();
    for id in a {
        *counts.entry(&**id).or_insert(0) += 1;
    }
    for id in b {
        *counts.entry(&**id).or_insert(0) -= 1;
    }
    counts.values().all(|c| *c == 0)
}
