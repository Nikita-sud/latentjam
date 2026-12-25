// Copyright (c) 2026 LatentJam Project
// SPDX-License-Identifier: Apache-2.0

// Kotlin: VorbisComments.kt (VorbisEntry, VorbisComments, VorbisFieldValues, VorbisFields,
// toSnapshot)

use crate::checksums::Crc32;
use crate::kt;
use crate::tag_facts;
use crate::tag_model::{
    CoverInfo, CreditedArtists, OriginalDate, OriginalDates, TagEdits, TagFormat, TagNumbers,
    TagSnapshot,
};
use crate::tag_values::JoinedValues;
use crate::tag_verification::ORIGINAL_ENTRY;
use crate::track_numbers;

/// One `KEY=value` comment, kept as its original bytes.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct VorbisEntry {
    pub raw: Vec<u8>,
    separator: Option<usize>,
}

impl VorbisEntry {
    pub fn new(raw: Vec<u8>) -> VorbisEntry {
        let separator = raw.iter().position(|&b| b == b'=');
        VorbisEntry { raw, separator }
    }

    pub fn is_well_formed(&self) -> bool {
        self.separator.is_some_and(|s| s > 0)
    }

    /// Field name, upper-cased: Vorbis field names are case-insensitive.
    pub fn key(&self) -> String {
        let end = self.separator.unwrap_or(0);
        kt::uppercase(&kt::decode_utf8(self.raw.get(..end).unwrap_or(&[])))
    }

    pub fn value(&self) -> String {
        let start = self.separator.map_or(self.raw.len(), |s| s + 1);
        kt::decode_utf8(self.raw.get(start..).unwrap_or(&[]))
    }

    /// This entry saying `value` instead, its key spelled exactly as it was.
    pub fn with_value(&self, value: &str) -> VorbisEntry {
        // Kotlin: raw.copyOfRange(0, separator + 1); a missing separator is -1 there, so nothing.
        let keep = self.separator.map_or(0, |s| s + 1);
        let mut raw = self.raw.get(..keep).unwrap_or(&[]).to_vec();
        raw.extend_from_slice(value.as_bytes());
        VorbisEntry::new(raw)
    }

    pub fn of(key: &str, value: &str) -> VorbisEntry {
        VorbisEntry::new(format!("{key}={value}").into_bytes())
    }
}

/// A Vorbis comment block: vendor string, then entries. No framing bit.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct VorbisComments {
    pub vendor: Vec<u8>,
    pub entries: Vec<VorbisEntry>,
}

impl VorbisComments {
    pub fn encode(&self) -> Vec<u8> {
        let size =
            8 + self.vendor.len() + self.entries.iter().map(|e| 4 + e.raw.len()).sum::<usize>();
        let mut out = Vec::with_capacity(size);
        // Kotlin writes `size` as an Int: the low 32 bits.
        out.extend_from_slice(&(self.vendor.len() as u32).to_le_bytes());
        out.extend_from_slice(&self.vendor);
        out.extend_from_slice(&(self.entries.len() as u32).to_le_bytes());
        for entry in &self.entries {
            out.extend_from_slice(&(entry.raw.len() as u32).to_le_bytes());
            out.extend_from_slice(&entry.raw);
        }
        out
    }

    /// The block starting at `offset` and the offset just past it; `None` when it does not add up.
    pub fn decode(bytes: &[u8], offset: usize) -> Option<(VorbisComments, usize)> {
        let mut p = offset;
        let le32 = |p: &mut usize| -> Option<i64> {
            let x = bytes.get(*p..*p + 4)?;
            *p += 4;
            Some(i64::from(u32::from_le_bytes([x[0], x[1], x[2], x[3]])))
        };
        let take = |p: &mut usize, length: i64| -> Option<Vec<u8>> {
            if length > bytes.len() as i64 - *p as i64 {
                return None;
            }
            let end = *p + length as usize;
            let out = bytes.get(*p..end)?.to_vec();
            *p = end;
            Some(out)
        };
        let vendor_length = le32(&mut p)?;
        let vendor = take(&mut p, vendor_length)?;
        let count = le32(&mut p)?;
        if count > (bytes.len() as i64 - p as i64) / 4 {
            return None;
        }
        let mut entries = Vec::with_capacity(count as usize);
        for _ in 0..count {
            let length = le32(&mut p)?;
            let entry = VorbisEntry::new(take(&mut p, length)?);
            if !entry.is_well_formed() {
                return None;
            }
            entries.push(entry);
        }
        Some((VorbisComments { vendor, entries }, p))
    }
}

/// What a comment block says, in the editor's terms.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct VorbisFieldValues {
    pub title: Option<String>,
    pub artist: Option<String>,
    pub album: Option<String>,
    pub album_artist: Option<String>,
    pub genre: Option<String>,
    pub year: Option<String>,
    pub track_number: Option<i32>,
    pub track_total: Option<i32>,
    pub disc_number: Option<i32>,
    pub disc_total: Option<i32>,
    pub lyrics: Option<String>,
    pub artists: Vec<String>,
    pub original_dates: Vec<OriginalDate>,
}

const TITLE: &str = "TITLE";
const ARTIST: &str = "ARTIST";
const ARTISTS: &str = "ARTISTS";
const ALBUM: &str = "ALBUM";
const ALBUM_ARTIST: &str = "ALBUMARTIST";
const GENRE: &str = "GENRE";
const DATE: &str = "DATE";
const TRACK_NUMBER: &str = "TRACKNUMBER";
const TRACK_TOTAL: &str = "TRACKTOTAL";
const DISC_NUMBER: &str = "DISCNUMBER";
const DISC_TOTAL: &str = "DISCTOTAL";
const LYRICS: &str = "LYRICS";
const ORIGINAL_YEAR: &str = "ORIGINALYEAR";
const ORIGINAL_KEYS: [&str; 2] = ["ORIGINALDATE", ORIGINAL_YEAR];

/// Other names the same field is found under.
fn aliases(key: &str) -> &'static [&'static str] {
    match key {
        ALBUM_ARTIST => &["ALBUM ARTIST", "ALBUM_ARTIST"],
        DATE => &["YEAR"],
        TRACK_TOTAL => &["TOTALTRACKS"],
        DISC_TOTAL => &["TOTALDISCS"],
        LYRICS => &["UNSYNCEDLYRICS", "UNSYNCED LYRICS"],
        _ => &[],
    }
}

/// Every name whose value the editor owns; anything else is preserved untouched.
pub const MANAGED: [&str; 19] = [
    TITLE,
    ARTIST,
    ARTISTS,
    ALBUM,
    ALBUM_ARTIST,
    GENRE,
    DATE,
    TRACK_NUMBER,
    TRACK_TOTAL,
    DISC_NUMBER,
    DISC_TOTAL,
    LYRICS,
    "ALBUM ARTIST",
    "ALBUM_ARTIST",
    "YEAR",
    "TOTALTRACKS",
    "TOTALDISCS",
    "UNSYNCEDLYRICS",
    "UNSYNCED LYRICS",
];

fn names(key: &str) -> Vec<&str> {
    let mut out = vec![key];
    out.extend_from_slice(aliases(key));
    out
}

fn original_date_of(key: &str, entry: &VorbisEntry) -> OriginalDate {
    OriginalDate {
        value: entry.value(),
        year_only: key == ORIGINAL_YEAR,
    }
}

/// The fields as the library takes them: those of [`read_fields`], but the first album artist alone.
/// Albums are told apart by that name, as on the phone; a list would part one from its other songs.
pub fn read_first_values(entries: &[VorbisEntry]) -> VorbisFieldValues {
    VorbisFieldValues {
        album_artist: names(ALBUM_ARTIST)
            .into_iter()
            .find_map(|name| stored_values(entries, name).into_iter().next()),
        ..read_fields(entries)
    }
}

/// The editor's fields read from Vorbis comment entries, shared by FLAC, Opus and Vorbis.
pub fn read_fields(entries: &[VorbisEntry]) -> VorbisFieldValues {
    let keyed: Vec<(String, &VorbisEntry)> = entries.iter().map(|e| (e.key(), e)).collect();
    let all = |key: &str| -> Vec<String> {
        names(key)
            .into_iter()
            .flat_map(|name| {
                keyed
                    .iter()
                    .filter(move |(k, _)| k == name)
                    .map(|(_, e)| e.value())
            })
            .filter(|v| !v.is_empty())
            .collect()
    };
    let first = |key: &str| all(key).into_iter().next();
    let joined = |key: &str| {
        let j = all(key).join("; ");
        (!j.is_empty()).then_some(j)
    };
    let track_raw = first(TRACK_NUMBER);
    let disc_raw = first(DISC_NUMBER);
    VorbisFieldValues {
        title: first(TITLE),
        artist: joined(ARTIST),
        album: first(ALBUM),
        album_artist: joined_by_name(entries, ALBUM_ARTIST).into_iter().next(),
        genre: joined(GENRE),
        year: first(DATE),
        track_number: track_numbers::parse(track_raw.as_deref()),
        track_total: track_numbers::parse(first(TRACK_TOTAL).as_deref())
            .or_else(|| embedded_total(track_raw.as_deref())),
        disc_number: track_numbers::parse(disc_raw.as_deref()),
        disc_total: track_numbers::parse(first(DISC_TOTAL).as_deref())
            .or_else(|| embedded_total(disc_raw.as_deref())),
        lyrics: first(LYRICS)
            .map(|l| kt::trim(&l).to_string())
            .filter(|l| !l.is_empty()),
        artists: all(ARTISTS)
            .iter()
            .flat_map(|a| tag_facts::split_artists(a))
            .collect(),
        original_dates: keyed
            .iter()
            .filter(|(k, _)| ORIGINAL_KEYS.contains(&k.as_str()))
            .map(|(k, e)| original_date_of(k, e))
            .collect(),
    }
}

/// The inventory entry of a comment the editor does not own.
pub fn inventory_entry(entry: &VorbisEntry) -> String {
    let name = format!("comment:{}", Crc32::of(&entry.raw));
    if ORIGINAL_KEYS.contains(&entry.key().as_str()) {
        format!("{ORIGINAL_ENTRY}{name}")
    } else {
        name
    }
}

/// True for a name whose value the editor owns.
pub fn is_managed(key: &str) -> bool {
    MANAGED.contains(&key)
}

/// `edits` applied to `entries`: Kotlin's `VorbisFields.apply`.
pub fn apply_fields(entries: &[VorbisEntry], edits: &TagEdits) -> Vec<VorbisEntry> {
    let mut out = entries.to_vec();
    out = set(&out, TITLE, edits.title.as_deref());
    // As the snapshot reads it: a list that credits nobody ("ARTISTS=") is no list.
    let had_artists = out
        .iter()
        .any(|e| e.key() == ARTISTS && !tag_facts::split_artists(&e.value()).is_empty());
    out = set_joined(&out, ARTIST, edits.artist.as_deref(), false);
    if let Some(artist) = &edits.artist {
        if had_artists {
            out = set_many(&out, ARTISTS, &CreditedArtists::from_display(artist));
        }
    }
    out = set(&out, ALBUM, edits.album.as_deref());
    out = set_album_artist(&out, edits.album_artist.as_deref());
    out = set_joined(&out, GENRE, edits.genre.as_deref(), true);
    let old_year = read_fields(entries).year;
    out = set(&out, DATE, edits.year.as_deref());
    if edits.original_follows_year {
        out = out
            .into_iter()
            .map(|entry| {
                let key = entry.key();
                if !ORIGINAL_KEYS.contains(&key.as_str()) {
                    return entry;
                }
                match OriginalDates::moved(
                    &original_date_of(&key, &entry),
                    old_year.as_deref(),
                    edits.year.as_deref(),
                ) {
                    Some(v) => entry.with_value(&v),
                    None => entry,
                }
            })
            .collect();
    }
    out = numbers(
        &out,
        TRACK_NUMBER,
        TRACK_TOTAL,
        edits.track_number.as_deref(),
        edits.track_total.as_deref(),
    );
    out = numbers(
        &out,
        DISC_NUMBER,
        DISC_TOTAL,
        edits.disc_number.as_deref(),
        edits.disc_total.as_deref(),
    );
    let lyrics = edits.lyrics.as_deref().map(kt::trim);
    out = set_lyrics(&out, lyrics);
    out
}

fn stored_values(entries: &[VorbisEntry], key: &str) -> Vec<String> {
    entries
        .iter()
        .filter(|e| e.key() == key)
        .map(VorbisEntry::value)
        .filter(|v| !v.is_empty())
        .collect()
}

/// The values of `key` joined with "; ", for each of its names that says something. Programs write
/// the album artist under two names for the sake of others, so the names' values are not one list.
fn joined_by_name(entries: &[VorbisEntry], key: &str) -> Vec<String> {
    names(key)
        .into_iter()
        .map(|name| stored_values(entries, name).join("; "))
        .filter(|v| !v.is_empty())
        .collect()
}

/// [`set`] for the album artist, which reads as the first name's values joined with "; ": entries
/// that read as `value` under each of their names are kept.
fn set_album_artist(entries: &[VorbisEntry], value: Option<&str>) -> Vec<VorbisEntry> {
    let stored = joined_by_name(entries, ALBUM_ARTIST);
    if !stored.is_empty() && stored.iter().all(|v| Some(v.as_str()) == value) {
        return entries.to_vec();
    }
    set(entries, ALBUM_ARTIST, value)
}

/// [`set`] for a field read as its values joined with "; ".
fn set_joined(
    entries: &[VorbisEntry],
    key: &str,
    value: Option<&str>,
    separate: bool,
) -> Vec<VorbisEntry> {
    let stored = stored_values(entries, key);
    if let Some(v) = value {
        if !v.is_empty() && stored.join("; ") == v {
            return entries.to_vec();
        }
    }
    let values = value
        .filter(|_| separate && stored.len() > 1)
        .and_then(JoinedValues::of);
    match values {
        None => set(entries, key, value),
        Some(values) => set_many(entries, key, &values),
    }
}

/// [`set`] for the lyrics, which read trimmed: a lone entry that reads as `value` is kept.
fn set_lyrics(entries: &[VorbisEntry], value: Option<&str>) -> Vec<VorbisEntry> {
    let doomed = names(LYRICS);
    let stored: Vec<&VorbisEntry> = entries
        .iter()
        .filter(|e| doomed.contains(&e.key().as_str()))
        .collect();
    if let Some(v) = value {
        if !v.is_empty()
            && stored.len() == 1
            && stored[0].key() == LYRICS
            && kt::trim(&stored[0].value()) == v
        {
            return entries.to_vec();
        }
    }
    set(entries, LYRICS, value)
}

/// `None` keeps; "" removes; anything else becomes the single value of `key`.
fn set(entries: &[VorbisEntry], key: &str, value: Option<&str>) -> Vec<VorbisEntry> {
    match value {
        None => entries.to_vec(),
        Some("") => set_many(entries, key, &[]),
        Some(v) => set_many(entries, key, &[v.to_string()]),
    }
}

/// Replaces every entry of `key` (and its aliases) with `values`, at the first one's position.
fn set_many(entries: &[VorbisEntry], key: &str, values: &[String]) -> Vec<VorbisEntry> {
    let doomed = names(key);
    let is_doomed = |e: &VorbisEntry| doomed.contains(&e.key().as_str());
    // Entries that already are exactly these values, in this order, stay where they are.
    let existing: Vec<&VorbisEntry> = entries.iter().filter(|e| is_doomed(e)).collect();
    if existing.len() == values.len()
        && existing
            .iter()
            .zip(values)
            .all(|(e, v)| e.key() == key && &e.value() == v)
    {
        return entries.to_vec();
    }
    let mut out = Vec::with_capacity(entries.len() + values.len());
    let mut placed = false;
    for entry in entries {
        if !is_doomed(entry) {
            out.push(entry.clone());
            continue;
        }
        if !placed {
            out.extend(values.iter().map(|v| reuse(entries, key, v)));
            placed = true;
        }
    }
    if !placed {
        out.extend(values.iter().map(|v| reuse(entries, key, v)));
    }
    out
}

/// An existing `key` entry already saying `value` is kept byte for byte.
fn reuse(entries: &[VorbisEntry], key: &str, value: &str) -> VorbisEntry {
    entries
        .iter()
        .find(|e| e.key() == key && e.value() == value)
        .cloned()
        .unwrap_or_else(|| VorbisEntry::of(key, value))
}

/// The value [`read_fields`] takes for a field of one value.
fn first_value(entries: &[VorbisEntry], key: &str) -> Option<String> {
    names(key)
        .into_iter()
        .find_map(|name| stored_values(entries, name).into_iter().next())
}

fn numbers(
    entries: &[VorbisEntry],
    number_key: &str,
    total_key: &str,
    number: Option<&str>,
    total: Option<&str>,
) -> Vec<VorbisEntry> {
    if number.is_none() && total.is_none() {
        return entries.to_vec();
    }
    let current_raw = first_value(entries, number_key);
    let embedded = embedded_total(current_raw.as_deref());
    let total_names = names(total_key);
    let totals: Vec<&VorbisEntry> = entries
        .iter()
        .filter(|e| total_names.contains(&e.key().as_str()))
        .collect();
    // An empty or a zero one is no total: the pair's own is then the one that is read.
    let own_total = track_numbers::parse(first_value(entries, total_key).as_deref());
    // A half that already reads as the requested number ("03" for 3) is left as written.
    let same_number = match number {
        Some(n) if !n.is_empty() => {
            entries.iter().filter(|e| e.key() == number_key).count() == 1
                && track_numbers::parse(current_raw.as_deref()) == TagNumbers::strict(n)
        }
        _ => false,
    };
    let same_total = match total {
        Some(t) if !t.is_empty() => {
            let wanted = TagNumbers::strict(t);
            if own_total.is_some() {
                totals.len() == 1 && totals[0].key() == total_key && own_total == wanted
            } else {
                embedded == wanted
            }
        }
        _ => false,
    };
    numbers_changed(
        entries,
        number_key,
        total_key,
        if same_number { None } else { number },
        if same_total { None } else { total },
    )
}

fn numbers_changed(
    entries: &[VorbisEntry],
    number_key: &str,
    total_key: &str,
    number: Option<&str>,
    total: Option<&str>,
) -> Vec<VorbisEntry> {
    if number.is_none() && total.is_none() {
        return entries.to_vec();
    }
    let current_raw = first_value(entries, number_key);
    let embedded = embedded_total(current_raw.as_deref());
    let own_total = track_numbers::parse(first_value(entries, total_key).as_deref());
    let mut out = entries.to_vec();
    if let Some(n) = number {
        out = set(&out, number_key, Some(n));
        // "3/12" carried its total inside; keep it when the total itself was not edited.
        if total.is_none() && own_total.is_none() {
            if let Some(e) = embedded {
                out = set(&out, total_key, Some(&e.to_string()));
            }
        }
    } else if let Some(raw) = current_raw.as_deref().filter(|r| r.contains('/')) {
        // The total is about to live in its own field: the pair must not keep a stale copy. What
        // stands for the number and is none ("A1", a side of a record) stays as written.
        let kept = match track_numbers::parse(Some(raw)) {
            Some(parsed) => parsed.to_string(),
            None => kt::trim(kt::substring_before(raw, '/')).to_string(),
        };
        out = set(&out, number_key, Some(&kept));
    }
    if let Some(t) = total {
        out = set(&out, total_key, Some(t));
    }
    out
}

fn embedded_total(pair: Option<&str>) -> Option<i32> {
    let after = kt::substring_after(pair?, '/', "");
    if after.is_empty() {
        return None;
    }
    track_numbers::parse(Some(&after))
}

impl VorbisFieldValues {
    pub fn to_snapshot(
        self,
        format: TagFormat,
        version: &str,
        cover: Option<CoverInfo>,
        other_pictures: i32,
        next_cover: Option<CoverInfo>,
        pictures: Vec<i64>,
    ) -> TagSnapshot {
        TagSnapshot {
            title: self.title,
            artist: self.artist,
            album: self.album,
            album_artist: self.album_artist,
            genre: self.genre,
            year: self.year,
            track_number: self.track_number,
            track_total: self.track_total,
            disc_number: self.disc_number,
            disc_total: self.disc_total,
            lyrics: self.lyrics,
            cover,
            other_pictures,
            next_cover,
            pictures,
            artists: self.artists,
            original_dates: self.original_dates,
            ..TagSnapshot::new(format, version)
        }
    }
}
