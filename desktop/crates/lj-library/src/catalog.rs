// Copyright (c) 2026 LatentJam Project
// SPDX-License-Identifier: Apache-2.0

// Kotlin: library/LibraryCatalog.kt

use std::cmp::Ordering;
use std::collections::{HashMap, HashSet};
use std::ops::Range;

use lj_tags::{artist_credits, genre_tags};

use crate::group::{group_by, LinkedMap};
use crate::kt;
use crate::name_key::name_key;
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
        // semicolons. Spellings of one name ([`name_key`]) collapse to one group, shown as the
        // first of them is tagged.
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
        let artists: Vec<ArtistGroup> = group_by(credited, |(name, _)| spelling_key(name))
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

        // A multi-genre track belongs to EVERY genre it carries, once. Spellings collapse to one
        // group named by the first seen, as the artists' do.
        let mut genre_entries: Vec<(Option<String>, Track)> = Vec::with_capacity(tracks.len());
        for track in tracks {
            let split = genre_tags::split(track.genre.as_deref());
            if split.is_empty() {
                genre_entries.push((None, track.clone()));
            } else {
                let mut seen = HashSet::new();
                for name in split.into_iter().map(Some) {
                    if seen.insert(spelling_key(&name)) {
                        genre_entries.push((name, track.clone()));
                    }
                }
            }
        }
        let genres: Vec<GenreGroup> = group_by(genre_entries, |(name, _)| spelling_key(name))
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

/// [`name_key`], or the name itself where that finds nothing to read.
fn spelling_key(name: &Option<String>) -> Option<String> {
    name_key(name.as_deref()).or_else(|| name.clone())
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
    name_key(track.album.as_deref()).is_some()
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

/// What the album list takes for `track`'s album title: case, spacing, Unicode form and
/// invisible formatting set aside ([`name_key`]); `None` where it names none.
pub fn album_title_key(track: &TrackDescriptor) -> Option<String> {
    name_key(track.album.as_deref())
}

/// One album title's `tracks` as the separate releases the album list shows them as.
pub fn separate_releases(tracks: &[Track]) -> Vec<Vec<Track>> {
    match releases(tracks) {
        Some(parts) => parts.into_iter().map(|(_, g)| g).collect(),
        None => vec![tracks.to_vec()],
    }
}

/// Tells the catalog of compilations it could not see without covers: the songs of one album title
/// in one folder that name no album artist and are by several artists. Those get one
/// [`TrackDescriptor::album_artwork_uri`], a name nothing opens, and are one album by it. So that
/// they draw in no other album, every other song of such a title gets its artist's.
pub fn mark_compilations(tracks: &mut [TrackDescriptor]) {
    let titles: Vec<Option<String>> = (tracks.iter())
        .map(|t| name_key(t.album.as_deref()))
        .collect();
    // The title and folder of a song without an album artist.
    let place = |i: usize| -> Option<(&str, &str)> {
        let t = &tracks[i];
        let unnamed = t.album_artist.as_deref().is_none_or(kt::is_blank);
        let folder = (t.folder_path.as_deref()).filter(|p| unnamed && !kt::is_blank(p))?;
        Some((titles[i].as_deref()?, folder))
    };
    let mut first: HashMap<(&str, &str), String> = HashMap::new();
    let mut mixed: HashSet<(&str, &str)> = HashSet::new();
    for (i, track) in tracks.iter().enumerate() {
        let Some(at) = place(i) else { continue };
        let Some(artist) = name_key(track.artist.as_deref()) else {
            continue;
        };
        match first.get(&at) {
            Some(known) if *known == artist => {}
            Some(_) => {
                mixed.insert(at);
            }
            None => {
                first.insert(at, artist);
            }
        }
    }
    let shared: HashSet<&str> = mixed.iter().map(|at| at.0).collect();
    let names: Vec<Option<String>> = (tracks.iter().enumerate())
        .map(|(i, track)| {
            (titles[i].as_deref()).filter(|t| shared.contains(t))?;
            let folder = place(i).filter(|at| mixed.contains(at));
            Some(match folder {
                Some((_, folder)) => format!("folder:{folder}"),
                None => {
                    let owner = name_key(album_owner(track));
                    format!("artist:{}", owner.unwrap_or_default())
                }
            })
        })
        .collect();
    for (track, name) in tracks.iter_mut().zip(names) {
        if name.is_some() {
            track.album_artwork_uri = name;
        }
    }
}

/// `saved`, an album's [`AlbumGroup::key`] as an earlier build wrote it, as this build writes it:
/// its title and artist read again by today's rule. A key in no known form comes back as it is.
pub fn current_album_key(saved: &str) -> String {
    read_again(saved).unwrap_or_else(|| saved.to_owned())
}

fn read_again(saved: &str) -> Option<String> {
    /// A [`stable_component`], and what follows it.
    fn component(text: &str) -> Option<(Option<String>, &str)> {
        if let Some(rest) = text.strip_prefix("null") {
            return Some((None, rest));
        }
        let (length, rest) = text.split_once(':')?;
        let value = lj_tags::kt::take16(rest, length.parse().ok()?);
        let after = rest.strip_prefix(value.as_str())?;
        Some((Some(value), after))
    }
    let (title, rest) = component(saved.strip_prefix("album:v2:")?)?;
    let discriminator = if let Some(rest) = rest.strip_prefix(":artist:") {
        let (name, rest) = component(rest)?;
        let name = name_key(name.as_deref());
        match rest.strip_prefix(":release:") {
            None if rest.is_empty() => AlbumDiscriminator::Artist(name),
            None => return None,
            Some(rest) => {
                let (release, rest) = component(rest)?;
                AlbumDiscriminator::Release(name, release.filter(|_| rest.is_empty())?)
            }
        }
    } else {
        let (artwork, rest) = component(rest.strip_prefix(":artwork:")?)?;
        AlbumDiscriminator::Artwork(artwork.filter(|_| rest.is_empty())?)
    };
    let identity = AlbumIdentity {
        normalized_title: name_key(title.as_deref()),
        discriminator,
    };
    Some(identity.stable_key())
}

impl LibraryCatalog {
    /// The place of the album whose [`AlbumGroup::key`] is `key`, or one an earlier build saved
    /// ([`current_album_key`]). Songs that were albums of their own then (a compilation without an
    /// album artist, two spellings of one name) are in one now, so a key no album has is last
    /// looked for as the key one of an album's own songs would have been filed under.
    pub fn album_by_key(&self, key: &str) -> Option<usize> {
        let at = |key: &str| self.albums.iter().position(|a| a.key == key);
        let current = current_album_key(key);
        at(key).or_else(|| at(&current)).or_else(|| {
            let mut holds = (self.albums.iter().enumerate())
                .filter(|(_, a)| holds_track_keyed(a, &current))
                .map(|(i, _)| i);
            let only = holds.next();
            only.filter(|_| holds.next().is_none())
        })
    }
}

/// Whether `key`, an album key in today's form, is what one of this album's songs alone would be
/// filed under.
fn holds_track_keyed(album: &AlbumGroup, key: &str) -> bool {
    let Some(title) = (album.tracks.first()).and_then(|t| name_key(t.album.as_deref())) else {
        return false;
    };
    let own = |discriminator| {
        let normalized_title = Some(title.clone());
        AlbumIdentity {
            normalized_title,
            discriminator,
        }
        .stable_key()
            == key
    };
    let named = format!("album:v2:{}:", stable_component(Some(&title)));
    key.starts_with(&named)
        && album.tracks.iter().any(|t| {
            let owner = name_key(album_owner(t));
            let part = |release| own(AlbumDiscriminator::Release(owner.clone(), release));
            own(AlbumDiscriminator::Artist(owner.clone()))
                // A disc of a set, saved while each disc's folder was an album of its own, and the
                // set, saved while another copy of a song of it lay elsewhere.
                || part(folder_release(t))
                || disc_set_releases(t).into_iter().any(part)
                || album_artwork(t).is_some_and(|a| own(AlbumDiscriminator::Artwork(a.into())))
        })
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
        None => AlbumDiscriminator::Artist(name_key(album_owner(track))),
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
    for (album_title, same_title) in
        group_by(tracks.iter().cloned(), |t| name_key(t.album.as_deref()))
    {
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

        let artists = linked_set(same_title.iter().map(|t| name_key(album_owner(t))));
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
                .filter_map(|t| name_key(album_owner(t)))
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
                    let owner = name_key(album_owner(track));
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
/// leaves every place taken once. A set stored disc by disc takes no place twice and stays whole,
/// also beside another copy or edition of the title ([`with_disc_folders_joined`]). `None` keeps
/// them one album.
fn releases(tracks: &[Track]) -> Option<Vec<(String, Vec<Track>)>> {
    if !takes_a_place_twice(tracks) {
        return None;
    }
    let apart = |parts: &[(String, Vec<Track>)]| {
        parts.len() > 1 && parts.iter().all(|(_, g)| !takes_a_place_twice(g))
    };
    let folders = group_by(tracks.iter().cloned(), |t| folder_release(t));
    if apart(&folders) {
        return Some(with_disc_folders_joined(tracks, folders));
    }
    let years = group_by(tracks.iter().cloned(), |t| {
        release_key("year", t.year.map(|y| y.to_string()).as_deref())
    });
    apart(&years).then_some(years)
}

fn release_key(kind: &str, value: Option<&str>) -> String {
    format!("{kind}:{}", stable_component(value))
}

fn folder_release(track: &TrackDescriptor) -> String {
    release_key("folder", track.folder_path.as_deref())
}

/// The disc folders of one set, by the folder that holds them and what their names have in common.
fn disc_set_release(parent: &str, name: &str) -> String {
    if name.is_empty() {
        return release_key("discs", Some(parent));
    }
    // No path here has two slashes in a row, so a name is never taken for a folder.
    release_key("discs", Some(&format!("{parent}//{name}")))
}

/// Every [`disc_set_release`] the folder of `track` could be a part of.
fn disc_set_releases(track: &Track) -> Vec<String> {
    let Some(parent) = parent_folder(track.folder_path.as_deref()) else {
        return Vec::new();
    };
    let of_folder = std::slice::from_ref(track);
    (DISC_FOLDER_NAMES.iter())
        .filter_map(|name_of| Some(disc_set_release(&parent, &name_of(of_folder)?)))
        .collect()
}

/// `parts`, the tracks of one title by folder, with the discs of one set as one release again: the
/// folders side by side in one folder whose numbered tracks all state their disc, when no two of
/// them hold the same disc. Where two do, as two editions side by side or a folder of other music
/// with a copy in it, the sets are looked for by the folders' names ([`DISC_FOLDER_NAMES`]). A
/// folder whose tracks name no disc stays on its own.
fn with_disc_folders_joined(
    tracks: &[Track],
    parts: Vec<(String, Vec<Track>)>,
) -> Vec<(String, Vec<Track>)> {
    let mut set_of_part: HashMap<String, String> = HashMap::new();
    let siblings = group_by(
        parts.iter().filter(|(_, g)| state_their_discs(g)),
        |(_, g)| parent_folder(g.first().and_then(|t| t.folder_path.as_deref())),
    );
    for (parent, mut apart) in siblings {
        let Some(parent) = parent else { continue };
        for name_of in DISC_FOLDER_NAMES {
            for (name, set) in group_by(apart.iter().copied(), |(_, g)| name_of(g)) {
                let Some(name) = name.filter(|_| set.len() > 1) else {
                    continue;
                };
                let mut taken: HashSet<i32> = HashSet::new();
                let disc_taken_twice = set.iter().any(|(_, g)| {
                    let discs: HashSet<i32> = g.iter().filter_map(|t| t.disc_number).collect();
                    discs.into_iter().any(|disc| !taken.insert(disc))
                });
                if disc_taken_twice {
                    continue;
                }
                let release = disc_set_release(&parent, &name);
                for (part, _) in set {
                    set_of_part.insert(part.clone(), release.clone());
                }
            }
            apart.retain(|(part, _)| !set_of_part.contains_key(part));
        }
    }
    if set_of_part.is_empty() {
        return parts;
    }
    group_by(tracks.iter().cloned(), |t| {
        let part = folder_release(t);
        set_of_part.get(&part).cloned().unwrap_or(part)
    })
}

/// What the folders of one set have in common, tried in this order: nothing but the folder they
/// lie in; the whole name but for the disc's number ("Box CD1", "Box CD2"); the name up to that
/// number, for discs with names of their own ("CD1 - The Beginning", "CD2 - The End"). `None` for
/// a folder whose name does not tell.
const DISC_FOLDER_NAMES: [fn(&[Track]) -> Option<String>; 3] =
    [no_name, name_but_for_disc, name_up_to_disc];

fn no_name(_: &[Track]) -> Option<String> {
    Some(String::new())
}

fn name_but_for_disc(tracks: &[Track]) -> Option<String> {
    let (name, number) = disc_folder(tracks)?;
    Some(format!("{}#{}", &name[..number.start], &name[number.end..]))
}

fn name_up_to_disc(tracks: &[Track]) -> Option<String> {
    let (name, number) = disc_folder(tracks)?;
    is_disc_mark(&name, number.start).then(|| format!("{}#", &name[..number.start]))
}

/// The name of these tracks' folder, in lower case, and where their disc's number stands in it;
/// `None` when it does not.
fn disc_folder(tracks: &[Track]) -> Option<(String, Range<usize>)> {
    let mut discs = tracks.iter().filter_map(|t| t.disc_number);
    let disc = discs.next()?;
    if discs.any(|d| d != disc) {
        return None;
    }
    let disc = disc.to_string();
    let folder = plain_folder(tracks.first()?.folder_path.as_deref()?);
    let name = kt::lowercase(kt::substring_after_last(&folder, '/'));
    let mut numbers = digit_runs(&name);
    numbers.retain(|n| name[n.clone()].trim_start_matches('0') == disc);
    // In "Disc 2 of 2" the first number is the disc's; without such a word it is usually the last.
    let number = (numbers.iter())
        .find(|n| is_disc_mark(&name, n.start))
        .or(numbers.last())?
        .clone();
    Some((name, number))
}

/// Where the runs of the digits 0 to 9 stand in `name`.
fn digit_runs(name: &str) -> Vec<Range<usize>> {
    let mut runs: Vec<Range<usize>> = Vec::new();
    for (at, byte) in name.bytes().enumerate() {
        if !byte.is_ascii_digit() {
            continue;
        }
        match runs.last_mut() {
            Some(run) if run.end == at => run.end += 1,
            _ => runs.push(at..at + 1),
        }
    }
    runs
}

/// Whether what stands before `at` in `name` ends in a word for a disc.
fn is_disc_mark(name: &str, at: usize) -> bool {
    let before = name[..at].trim_end_matches(|c: char| !kt::is_letter(c));
    ["cd", "disc", "disk", "dvd"]
        .iter()
        .any(|mark| before.ends_with(mark))
}

fn state_their_discs(tracks: &[Track]) -> bool {
    let mut numbered = tracks.iter().filter(|t| t.track_number.is_some());
    let first = numbered.next();
    first.is_some_and(|t| t.disc_number.is_some()) && numbered.all(|t| t.disc_number.is_some())
}

/// `folder` with single `/` between its parts and none around them, whichever separator its system
/// uses.
fn plain_folder(folder: &str) -> String {
    let parts: Vec<&str> = (folder.split(['/', '\\']))
        .filter(|part| !part.is_empty())
        .collect();
    parts.join("/")
}

/// The folder that holds `folder`, empty for one at the top of its storage; `None` when the folder
/// is not known, or is a whole drive.
fn parent_folder(folder: Option<&str>) -> Option<String> {
    let folder = plain_folder(folder?);
    match folder.rsplit_once('/') {
        Some((parent, _)) => Some(parent.to_string()),
        None => (!folder.is_empty() && !folder.ends_with(':')).then(String::new),
    }
}

fn takes_a_place_twice(tracks: &[Track]) -> bool {
    let mut places: HashSet<(i32, i32)> = HashSet::new();
    tracks.iter().any(|t| {
        t.track_number
            .is_some_and(|n| !places.insert((t.disc_number.unwrap_or(1), n)))
    })
}
