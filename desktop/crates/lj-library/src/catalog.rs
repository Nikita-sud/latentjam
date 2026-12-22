// Copyright (c) 2026 LatentJam Project
// SPDX-License-Identifier: Apache-2.0

// Kotlin: library/LibraryCatalog.kt

use std::cmp::Ordering;
use std::collections::{HashMap, HashSet};

use lj_tags::{artist_credits, genre_tags};

use crate::group::{group_by, LinkedMap};
use crate::kt;
use crate::natural_order::compare_natural;
use crate::song_sorting::sort_key;
use crate::track::{Track, TrackDescriptor, TrackId};

/// An album as grouped from track metadata.
///
/// `key` is a stable grouping key derived from normalized album metadata. Artwork is used only
/// to disambiguate same-named albums by different artists.
#[derive(Clone, Debug, PartialEq)]
pub struct AlbumGroup {
    pub key: String,
    pub title: Option<String>,
    pub artist: Option<String>,
    pub artwork_uri: Option<String>,
    pub tracks: Vec<Track>,
}

/// An artist as grouped from track metadata. `album_count` is how many of the catalog's albums
/// hold at least one of `tracks`.
#[derive(Clone, Debug, PartialEq)]
pub struct ArtistGroup {
    pub name: Option<String>,
    pub tracks: Vec<Track>,
    pub album_count: usize,
}

/// A genre as grouped from track metadata (`None` = untagged tracks).
#[derive(Clone, Debug, PartialEq)]
pub struct GenreGroup {
    pub name: Option<String>,
    pub tracks: Vec<Track>,
}

/// A storage/source folder. `path` is the stable grouping key; `name` is its last segment.
#[derive(Clone, Debug, PartialEq)]
pub struct FolderGroup {
    pub path: String,
    pub name: String,
    pub tracks: Vec<Track>,
}

/// The whole library, grouped for browsing. Pure derivation from the flat track list.
///
/// Sorting: albums by title (multi-track albums first, then single-track ones), artists, genres
/// and folders by name (case-insensitive), unknown buckets last; an album's tracks in release
/// order ([`in_album_order`]), a folder's in folder order ([`in_folder_order`]), every other
/// group's tracks by title. A track that names no album is in no album.
#[derive(Clone, Debug, PartialEq, Default)]
pub struct LibraryCatalog {
    pub songs: Vec<Track>,
    pub albums: Vec<AlbumGroup>,
    pub artists: Vec<ArtistGroup>,
    pub genres: Vec<GenreGroup>,
    pub folders: Vec<FolderGroup>,
}

const DEFAULT_FOLDER: &str = "Music";

/// Sorts after every real name.
const UNKNOWN_LAST: &str = "\u{FFFF}";

impl LibraryCatalog {
    /// Groups `tracks`. `is_known_artist` confirms names an artist list knows, so a display
    /// credit is split where it names several artists (see `lj_tags::artist_credits`).
    pub fn build(
        tracks: &[Track],
        is_known_artist: Option<&dyn Fn(&str) -> bool>,
    ) -> LibraryCatalog {
        // Keyed once up front: lowercase allocates, and the comparators only compare.
        let mut title_keys: HashMap<&TrackId, String> = HashMap::with_capacity(tracks.len());
        for track in tracks {
            let key = match &track.title {
                Some(title) => kt::lowercase(title),
                None => UNKNOWN_LAST.to_string(),
            };
            title_keys.insert(&track.id, key);
        }
        let by_title = |list: Vec<Track>| -> Vec<Track> {
            let mut keyed: Vec<(Track, &str)> = list
                .into_iter()
                .map(|t| {
                    let key = title_keys.get(&t.id).map_or(UNKNOWN_LAST, String::as_str);
                    (t, key)
                })
                .collect();
            keyed.sort_by(|a, b| kt::compare_utf16(a.1, b.1));
            keyed.into_iter().map(|(t, _)| t).collect()
        };

        // Real albums first, then the one-track pseudo-albums, each block alphabetical. A track that
        // names no album is in none.
        let albums: Vec<AlbumGroup> = album_groups(tracks)
            .into_iter()
            .filter(|(identity, _)| identity.normalized_title.is_some())
            .map(|(identity, grouped)| {
                let ordered = in_album_order(&grouped);
                AlbumGroup {
                    key: identity.stable_key(),
                    title: grouped.iter().find_map(|t| t.album.clone()),
                    artist: grouped
                        .iter()
                        .find_map(|t| t.album_artist.clone().filter(|a| !kt::is_blank(a)))
                        .or_else(|| grouped.iter().find_map(|t| t.artist.clone())),
                    artwork_uri: ordered.iter().find_map(|t| t.artwork_uri.clone()),
                    tracks: ordered,
                }
            })
            .collect();
        let albums = sorted_by_keys(
            albums,
            |a| (a.tracks.len() < 2, sort_key(a.title.as_deref())),
            |x, y| x.0.cmp(&y.0).then_with(|| kt::compare_utf16(&x.1, &y.1)),
        );

        // The album each track landed in, so an artist's album count is the albums of that
        // artist's own tracks.
        let mut album_keys_by_track: HashMap<&TrackId, &str> = HashMap::with_capacity(tracks.len());
        for album in &albums {
            for track in &album.tracks {
                album_keys_by_track.insert(&track.id, album.key.as_str());
            }
        }

        // A collaboration belongs to EVERY credited artist: the tags' ARTISTS list when read,
        // else the display credit split where an artist list confirms it, without one only at
        // semicolons. Casing differences collapse to one group.
        let mut display_credits: HashMap<&str, Vec<String>> = HashMap::new();
        let mut credited: Vec<(Option<String>, Track)> = Vec::with_capacity(tracks.len());
        for track in tracks {
            if !track.artists.is_empty() {
                for name in &track.artists {
                    credited.push((Some(name.clone()), track.clone()));
                }
            } else if let Some(artist) = track.artist.as_deref() {
                let credits = display_credits
                    .entry(artist)
                    .or_insert_with(|| artist_credits::of(&[], Some(artist), is_known_artist));
                for name in credits.iter() {
                    credited.push((Some(name.clone()), track.clone()));
                }
            } else {
                credited.push((None, track.clone()));
            }
        }
        let artists: Vec<ArtistGroup> =
            group_by(credited, |(name, _)| name.as_deref().map(kt::lowercase))
                .into_iter()
                .map(|(_, entries)| {
                    let name = entries.first().and_then(|e| e.0.clone());
                    let artist_tracks = distinct(entries.into_iter().map(|e| e.1));
                    let album_count = artist_tracks
                        .iter()
                        .filter_map(|t| album_keys_by_track.get(&t.id))
                        .collect::<HashSet<_>>()
                        .len();
                    ArtistGroup {
                        name,
                        tracks: by_title(artist_tracks),
                        album_count,
                    }
                })
                .collect();
        let artists = sorted_by_keys(
            artists,
            |a| sort_key(a.name.as_deref()),
            |x, y| kt::compare_utf16(x, y),
        );

        // A multi-genre track belongs to EVERY genre it carries. Casing differences collapse to
        // one group named by the first spelling seen.
        let mut genre_entries: Vec<(Option<String>, Track)> = Vec::with_capacity(tracks.len());
        for track in tracks {
            let split = genre_tags::split(track.genre.as_deref());
            if split.is_empty() {
                genre_entries.push((None, track.clone()));
            } else {
                for name in split {
                    genre_entries.push((Some(name), track.clone()));
                }
            }
        }
        let genres: Vec<GenreGroup> = group_by(genre_entries, |(name, _)| {
            name.as_deref().map(kt::lowercase)
        })
        .into_iter()
        .map(|(_, entries)| {
            let name = entries.first().and_then(|e| e.0.clone());
            GenreGroup {
                name,
                tracks: by_title(entries.into_iter().map(|e| e.1).collect()),
            }
        })
        .collect();
        let genres = sorted_by_keys(
            genres,
            |g| sort_key(g.name.as_deref()),
            |x, y| kt::compare_utf16(x, y),
        );

        let folders: Vec<FolderGroup> =
            group_by(tracks.iter().cloned(), |t| match &t.folder_path {
                Some(path) => path.trim_matches('/').to_string(),
                None => DEFAULT_FOLDER.to_string(),
            })
            .into_iter()
            .map(|(path, grouped)| FolderGroup {
                name: kt::substring_after_last(&path, '/').to_string(),
                tracks: in_folder_order(&grouped),
                path,
            })
            .collect();
        let folders = sorted_by_keys(
            folders,
            |f| (sort_key(Some(&f.name)), sort_key(Some(&f.path))),
            |x, y| kt::compare_utf16(&x.0, &y.0).then_with(|| kt::compare_utf16(&x.1, &y.1)),
        );

        LibraryCatalog {
            songs: tracks.to_vec(),
            albums,
            artists,
            genres,
            folders,
        }
    }
}

/// A stable sort by a key computed once per element.
fn sorted_by_keys<T, K>(
    items: Vec<T>,
    key: impl Fn(&T) -> K,
    compare: impl Fn(&K, &K) -> Ordering,
) -> Vec<T> {
    let mut keyed: Vec<(T, K)> = items
        .into_iter()
        .map(|item| {
            let k = key(&item);
            (item, k)
        })
        .collect();
    keyed.sort_by(|a, b| compare(&a.1, &b.1));
    keyed.into_iter().map(|(item, _)| item).collect()
}

/// Kotlin's `distinct()` over descriptors: the first of each equal value.
fn distinct(tracks: impl Iterator<Item = Track>) -> Vec<Track> {
    let mut seen: HashSet<Track> = HashSet::new();
    tracks.filter(|t| seen.insert(t.clone())).collect()
}

/// Release order: disc, then track number, as the tags state them. A disc number is assumed to
/// be 1 when only the track is tagged. Tracks without a number follow the numbered ones by title
/// in natural order ("Chapter 2" before "Chapter 10").
pub fn in_album_order(tracks: &[Track]) -> Vec<Track> {
    let mut places: Vec<(&Track, bool, i32, i32, String)> = tracks
        .iter()
        .map(|t| {
            (
                t,
                t.track_number.is_none(),
                t.disc_number.unwrap_or(1),
                t.track_number.unwrap_or(0),
                sort_key(t.title.as_deref()),
            )
        })
        .collect();
    places.sort_by(|a, b| {
        a.1.cmp(&b.1)
            .then(a.2.cmp(&b.2))
            .then(a.3.cmp(&b.3))
            .then_with(|| compare_natural(&a.4, &b.4))
    });
    places.into_iter().map(|p| p.0.clone()).collect()
}

/// Folder order: disc, then track number (numbered tracks first, a missing disc counting as 1),
/// then the file name in natural order, then the title, then the id.
pub fn in_folder_order(tracks: &[Track]) -> Vec<Track> {
    let mut sorted = tracks.to_vec();
    sorted.sort_by(|a, b| folder_track_order(a, b));
    sorted
}

/// [`in_folder_order`] as a comparator (Kotlin's `FOLDER_TRACK_ORDER`).
pub fn folder_track_order(left: &TrackDescriptor, right: &TrackDescriptor) -> Ordering {
    left.track_number
        .is_none()
        .cmp(&right.track_number.is_none())
        .then(
            left.disc_number
                .unwrap_or(1)
                .cmp(&right.disc_number.unwrap_or(1)),
        )
        .then(
            left.track_number
                .unwrap_or(0)
                .cmp(&right.track_number.unwrap_or(0)),
        )
        .then_with(|| {
            compare_natural(
                left.file_name.as_deref().unwrap_or(""),
                right.file_name.as_deref().unwrap_or(""),
            )
        })
        .then_with(|| {
            kt::compare_utf16(
                &sort_key(left.title.as_deref()),
                &sort_key(right.title.as_deref()),
            )
        })
        .then_with(|| kt::compare_utf16(&left.id.0, &right.id.0))
}

/// The year an album came out: the year most of its tracks state, the earliest on a tie, `None`
/// when none states one. A track's original year wins over its edition year.
pub fn release_year(tracks: &[Track]) -> Option<i32> {
    let mut counts: Vec<(i32, usize)> = Vec::new();
    let mut index: HashMap<i32, usize> = HashMap::new();
    for year in tracks.iter().filter_map(|t| t.original_year.or(t.year)) {
        match index.get(&year) {
            Some(&at) => counts[at].1 += 1,
            None => {
                index.insert(year, counts.len());
                counts.push((year, 1));
            }
        }
    }
    counts
        .into_iter()
        .min_by(|a, b| b.1.cmp(&a.1).then(a.0.cmp(&b.0)))
        .map(|(year, _)| year)
}

/// The year an album shows: [`release_year`] when at least half of the tracks that state a year
/// agree on it. The Year sort has to put a compilation of many years somewhere; saying that year
/// on it would be wrong (AlbumYear.kt).
pub fn album_year(tracks: &[Track]) -> Option<i32> {
    let year = release_year(tracks)?;
    let years = || tracks.iter().filter_map(|t| t.original_year.or(t.year));
    (years().filter(|&y| y == year).count() * 2 >= years().count()).then_some(year)
}

/// Whether `track` names an album the Albums tab would file it under by title.
pub fn has_album_title(track: &TrackDescriptor) -> bool {
    normalized_key(track.album.as_deref()).is_some()
}

/// `tracks` split into the albums [`LibraryCatalog::build`] lists them as, each album's tracks in
/// `tracks`' order, the albums in the order their titles first come.
pub fn albums_of(tracks: &[Track]) -> Vec<Vec<Track>> {
    album_groups(tracks).into_iter().map(|(_, g)| g).collect()
}

/// The album each of `tracks` is filed under, by that album's key; a track without an album
/// title has no entry.
pub fn album_keys(tracks: &[Track]) -> HashMap<TrackId, String> {
    let mut keys = HashMap::new();
    for (identity, grouped) in album_groups(tracks) {
        if identity.normalized_title.is_none() {
            continue;
        }
        let key = identity.stable_key();
        for track in grouped {
            keys.insert(track.id.clone(), key.clone());
        }
    }
    keys
}

/// What the album list takes for `track`'s album title: case, spacing and invisible formatting
/// set aside; `None` where it names none.
pub fn album_title_key(track: &TrackDescriptor) -> Option<String> {
    normalized_key(track.album.as_deref())
}

/// One album title's `tracks` as the separate releases the album list shows them as.
pub fn separate_releases(tracks: &[Track]) -> Vec<Vec<Track>> {
    match releases(tracks) {
        Some(parts) => parts.into_iter().map(|(_, g)| g).collect(),
        None => vec![tracks.to_vec()],
    }
}

/// Album grouping is structural: concatenating title, artist and artwork with a delimiter makes
/// valid metadata containing it collide.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
struct AlbumIdentity {
    normalized_title: Option<String>,
    discriminator: AlbumDiscriminator,
}

#[derive(Clone, Debug, PartialEq, Eq, Hash)]
enum AlbumDiscriminator {
    Artist(Option<String>),
    Artwork(String),
    Release(Option<String>, String),
}

impl AlbumIdentity {
    /// A collision-free public string.
    fn stable_key(&self) -> String {
        let title = stable_component(self.normalized_title.as_deref());
        match &self.discriminator {
            AlbumDiscriminator::Artist(name) => {
                format!(
                    "album:v2:{title}:artist:{}",
                    stable_component(name.as_deref())
                )
            }
            AlbumDiscriminator::Artwork(uri) => {
                format!("album:v2:{title}:artwork:{}", stable_component(Some(uri)))
            }
            AlbumDiscriminator::Release(name, release) => format!(
                "album:v2:{title}:artist:{}:release:{}",
                stable_component(name.as_deref()),
                stable_component(Some(release))
            ),
        }
    }
}

/// Length-prefixing (in UTF-16 units, as Kotlin counts) makes any punctuation unambiguous.
fn stable_component(value: Option<&str>) -> String {
    match value {
        Some(v) => format!("{}:{}", kt::len16(v), v),
        None => "null".to_string(),
    }
}

/// Tab, line feed, vertical tab, form feed, carriage return, and Unicode's separators (Zs, Zl,
/// Zp), as the phone reads an album's title since 0.9.9 (`isKeySpace`): one spaced with a no-break
/// space is the same album.
fn is_key_space(c: char) -> bool {
    matches!(
        c,
        '\t' | '\n' | '\u{0B}' | '\u{0C}' | '\r' | ' ' | '\u{A0}' | '\u{1680}' | '\u{2000}'
            ..='\u{200A}' | '\u{2028}' | '\u{2029}' | '\u{202F}' | '\u{205F}' | '\u{3000}'
    )
}

/// Kotlin's `normalizedKey()`: zero-width formatting dropped, trimmed, runs of [`is_key_space`]
/// made one space, lowercased; `None` when nothing is left.
fn normalized_key(value: Option<&str>) -> Option<String> {
    let value = value?;
    let filtered: String = value
        .chars()
        .filter(|c| !matches!(c, '\u{200B}' | '\u{200C}' | '\u{200D}' | '\u{FEFF}'))
        .collect();
    let trimmed = kt::trim(&filtered);
    let mut spaced = String::with_capacity(trimmed.len());
    let mut in_run = false;
    for c in trimmed.chars() {
        if is_key_space(c) {
            if !in_run {
                spaced.push(' ');
                in_run = true;
            }
        } else {
            spaced.push(c);
            in_run = false;
        }
    }
    let lowered = kt::lowercase(&spaced);
    (!lowered.is_empty()).then_some(lowered)
}

/// Whose album a track belongs to: its album artist when tagged, otherwise its artist.
fn album_owner(track: &TrackDescriptor) -> Option<&str> {
    track
        .album_artist
        .as_deref()
        .filter(|a| !kt::is_blank(a))
        .or(track.artist.as_deref())
}

/// The album's artwork, never a song's own cover.
fn album_artwork(track: &TrackDescriptor) -> Option<&str> {
    track
        .album_artwork_uri
        .as_deref()
        .or(track.artwork_uri.as_deref())
}

fn album_discriminator(track: &TrackDescriptor) -> AlbumDiscriminator {
    match album_artwork(track) {
        Some(uri) => AlbumDiscriminator::Artwork(uri.to_string()),
        None => AlbumDiscriminator::Artist(normalized_key(album_owner(track))),
    }
}

/// Kotlin's `toSet()` of the non-null values: distinct, in first-seen order.
fn linked_set(values: impl Iterator<Item = Option<String>>) -> Vec<String> {
    let mut seen = HashSet::new();
    let mut out = Vec::new();
    for v in values.flatten() {
        if seen.insert(v.clone()) {
            out.push(v);
        }
    }
    out
}

/// Builds album groups without treating a cache-file URI as album identity: one album artist (or,
/// untagged, one artist) + one normalized title is one album; same-titled albums of several
/// artists join on a shared cover, else stay apart by cover or artist.
fn album_groups(tracks: &[Track]) -> Vec<(AlbumIdentity, Vec<Track>)> {
    let mut result: LinkedMap<AlbumIdentity, Vec<Track>> = LinkedMap::new();
    for (album_title, same_title) in group_by(tracks.iter().cloned(), |t| {
        normalized_key(t.album.as_deref())
    }) {
        if album_title.is_none() {
            for (discriminator, grouped) in group_by(same_title, |t| album_discriminator(t)) {
                result.put(
                    AlbumIdentity {
                        normalized_title: None,
                        discriminator,
                    },
                    grouped,
                );
            }
            continue;
        }

        let artists = linked_set(same_title.iter().map(|t| normalized_key(album_owner(t))));
        let artwork = linked_set(
            same_title
                .iter()
                .map(|t| album_artwork(t).map(str::to_string)),
        );
        if artists.len() <= 1 {
            let artist = artists.first().cloned();
            match releases(&same_title) {
                None => result.put(
                    AlbumIdentity {
                        normalized_title: album_title.clone(),
                        discriminator: AlbumDiscriminator::Artist(artist),
                    },
                    same_title,
                ),
                Some(parts) => {
                    for (release, grouped) in parts {
                        result.put(
                            AlbumIdentity {
                                normalized_title: album_title.clone(),
                                discriminator: AlbumDiscriminator::Release(artist.clone(), release),
                            },
                            grouped,
                        );
                    }
                }
            }
        } else if artwork.len() == 1 {
            // One cover among several artists is a compilation's shared artwork, and a coverless
            // track of that title is a file of it that lost its cover, unless the cover is carried
            // by ONE artist's tracks and the coverless track is by someone else AND lies in a
            // folder where no track has the cover: that is someone else's album of the same title.
            let shared = AlbumIdentity {
                normalized_title: album_title.clone(),
                discriminator: AlbumDiscriminator::Artwork(artwork[0].clone()),
            };
            let covered: Vec<&Track> = same_title
                .iter()
                .filter(|t| album_artwork(t).is_some())
                .collect();
            let covered_owners: HashSet<String> = covered
                .iter()
                .filter_map(|t| normalized_key(album_owner(t)))
                .collect();
            let folder_of = |t: &TrackDescriptor| -> Option<(String, String)> {
                t.folder_path
                    .as_deref()
                    .filter(|p| !kt::is_blank(p))
                    .map(|p| (t.storage_volume.clone().unwrap_or_default(), p.to_string()))
            };
            let covered_folders: HashSet<(String, String)> =
                covered.iter().filter_map(|t| folder_of(t)).collect();
            let (joined, apart): (Vec<Track>, Vec<Track>) =
                same_title.into_iter().partition(|track| {
                    let owner = normalized_key(album_owner(track));
                    album_artwork(track).is_some()
                        || covered_owners.len() != 1
                        || owner.is_none()
                        || owner.as_ref().is_some_and(|o| covered_owners.contains(o))
                        || folder_of(track).is_some_and(|f| covered_folders.contains(&f))
                });
            result.put(shared, joined);
            for (discriminator, grouped) in group_by(apart, |t| album_discriminator(t)) {
                result.put(
                    AlbumIdentity {
                        normalized_title: album_title.clone(),
                        discriminator,
                    },
                    grouped,
                );
            }
        } else {
            for (discriminator, grouped) in group_by(same_title, |t| album_discriminator(t)) {
                result.put(
                    AlbumIdentity {
                        normalized_title: album_title.clone(),
                        discriminator,
                    },
                    grouped,
                );
            }
        }
    }
    result.into_entries()
}

/// One artist's releases that share a title: both number their tracks from one, so a disc and
/// track number taken twice gives them away. They separate by folder, else by year, whichever
/// leaves every place taken once. `None` keeps them one album.
fn releases(tracks: &[Track]) -> Option<Vec<(String, Vec<Track>)>> {
    if !takes_a_place_twice(tracks) {
        return None;
    }
    type ReleaseOf = fn(&TrackDescriptor) -> Option<String>;
    let keys: [(&str, ReleaseOf); 2] = [
        ("folder", |t| t.folder_path.clone()),
        ("year", |t| t.year.map(|y| y.to_string())),
    ];
    for (kind, release) in keys {
        let parts = group_by(tracks.iter().cloned(), |t| {
            format!("{kind}:{}", stable_component(release(t).as_deref()))
        });
        if parts.len() > 1 && parts.iter().all(|(_, g)| !takes_a_place_twice(g)) {
            return Some(parts);
        }
    }
    None
}

fn takes_a_place_twice(tracks: &[Track]) -> bool {
    let mut places: HashSet<(i32, i32)> = HashSet::new();
    tracks.iter().any(|t| {
        t.track_number
            .is_some_and(|n| !places.insert((t.disc_number.unwrap_or(1), n)))
    })
}
