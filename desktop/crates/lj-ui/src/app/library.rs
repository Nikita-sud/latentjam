// Copyright (c) 2026 LatentJam Project
// SPDX-License-Identifier: Apache-2.0

//! The scanned tracks as the window browses them: lj-library's catalog (albums, artists, genres)
//! and its sort orders, built off the window's thread whenever a scan finishes.

use std::collections::{HashMap, HashSet};
use std::sync::Arc;

use lj_library::album_sorting;
use lj_library::name_key::name_key;
use lj_library::song_sorting::{bucket, follows_in_title_order, sort_key, SongOrders};
use lj_library::{AlbumGroup, AlbumSort, LibraryCatalog, SongSort, SongSortDirection};

use lj_tags::artist_credits;

use crate::covers::FileKey;

/// One scanned file, as the window needs it beside [`Lib::core`] and [`Lib::tracks`] (its names
/// are read from those: [`Lib::title`], [`Lib::artist`], [`Lib::album`]).
#[derive(Clone, Debug)]
pub struct Song {
    /// Its place in [`Lib::core`].
    pub core: usize,
    pub duration_ms: i64,
    pub key: FileKey,
    /// The album's place in the catalog's albums.
    album: Option<u32>,
}

/// Song positions by id: the id's hash to its position, the id itself read from [`Lib::core`]
/// (a map holding a copy of every id was a copy of every path).
pub struct Ids {
    core: Arc<[lj_core::Track]>,
    state: std::collections::hash_map::RandomState,
    by_hash: HashMap<u64, usize>,
    /// Ids whose hash another id has already (all but never).
    clashes: HashMap<String, usize>,
}

impl Ids {
    fn new(core: Arc<[lj_core::Track]>) -> Ids {
        use std::hash::BuildHasher;
        let state = std::collections::hash_map::RandomState::new();
        let mut by_hash = HashMap::with_capacity(core.len());
        let mut clashes = HashMap::new();
        for (i, t) in core.iter().enumerate() {
            let h = state.hash_one(t.id.0.as_str());
            match by_hash.entry(h) {
                std::collections::hash_map::Entry::Vacant(e) => {
                    e.insert(i);
                }
                std::collections::hash_map::Entry::Occupied(e) => {
                    // The same id twice keeps its last place, as a map by id would.
                    if core[*e.get()].id == t.id {
                        *e.into_mut() = i;
                    } else {
                        clashes.insert(t.id.0.clone(), i);
                    }
                }
            }
        }
        Ids {
            core,
            state,
            by_hash,
            clashes,
        }
    }

    pub fn get(&self, id: &str) -> Option<&usize> {
        use std::hash::BuildHasher;
        let h = self.state.hash_one(id);
        match self.by_hash.get(&h) {
            Some(i) if self.core[*i].id.0 == id => Some(i),
            _ => self.clashes.get(id),
        }
    }

    pub fn contains_key(&self, id: &str) -> bool {
        self.get(id).is_some()
    }
}

/// The library, derived. Shared and immutable; a new scan builds a new one.
pub struct Lib {
    pub core: Arc<[lj_core::Track]>,
    pub songs: Vec<Song>,
    pub catalog: LibraryCatalog,
    /// lj-library id → index in [`songs`](Self::songs) (and in `core`: they are the same order).
    pub by_id: Ids,
    /// Album key → index in `catalog.albums`.
    pub album_index: HashMap<String, usize>,
    /// Artist name in lower case, as the catalog joins them → index in `catalog.artists`.
    artist_index: HashMap<String, usize>,
    /// lj-library's view of every song, in `core`'s order.
    pub tracks: Vec<lj_library::Track>,
    /// The folders, by name (the Folders page's default order).
    pub tree: Arc<lj_library::FolderTree>,
    /// The Tracks page in every sort and direction, as positions in `core`: a page opened or a
    /// sort changed on the window's thread only copies one of them.
    pub orders: SongOrders,
    /// Which build of this run it is (`rebuild_library`): each is made on a thread of its own,
    /// and one begun earlier may be ready later.
    pub build: u64,
}

impl Default for Lib {
    fn default() -> Lib {
        let core: Arc<[lj_core::Track]> = Arc::from(Vec::new());
        Lib {
            core: core.clone(),
            songs: Vec::new(),
            catalog: LibraryCatalog::default(),
            by_id: Ids::new(core),
            album_index: HashMap::new(),
            artist_index: HashMap::new(),
            tracks: Vec::new(),
            tree: Arc::new(lj_library::FolderTree::build(&[])),
            orders: SongOrders::default(),
            build: 0,
        }
    }
}

impl std::fmt::Debug for Lib {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "Lib({} songs)", self.songs.len())
    }
}

/// The key of the folder a file is in, as the folder tree names it.
pub fn folder_key(t: &lj_core::Track) -> Option<String> {
    use lj_library::folder_tree::desktop_volume;
    let parent = t.path.parent()?.to_string_lossy().into_owned();
    let place = lj_library::folder_tree::locate(desktop_volume(&parent), Some(&parent));
    Some(lj_library::folder_tree::key_of(
        place.volume.as_deref(),
        &place.path,
    ))
}

/// The folder's own name, for a song of a folder shown as an album.
fn folder_name(t: &lj_core::Track) -> Option<String> {
    t.path
        .parent()?
        .file_name()
        .map(|n| n.to_string_lossy().into_owned())
}

pub(super) fn descriptor(
    t: &lj_core::Track,
    album_folders: &HashSet<String>,
) -> lj_library::TrackDescriptor {
    let artist = t.credit_line();
    // In a folder marked "show as an album", a song whose tags name no album takes the folder's
    // name (AlbumFolders.kt); every other song keeps what its tags say.
    let album = match &t.album {
        Some(a) if !a.trim().is_empty() => Some(a.clone()),
        _ if !album_folders.is_empty()
            && folder_key(t).is_some_and(|k| album_folders.contains(&k)) =>
        {
            folder_name(t)
        }
        a => a.clone(),
    };
    let folder_path = t.path.parent().map(|p| p.to_string_lossy().into_owned());
    lj_library::TrackDescriptor {
        id: lj_library::TrackId(t.id.0.clone()),
        title: Some(t.title.clone()),
        artist: name_key(Some(&artist)).is_some().then_some(artist),
        album,
        genre: t.genre.clone(),
        duration_ms: Some(t.duration_ms as i64),
        // Not kept: nothing reads a catalog track's file from it (playback is given `core`'s
        // tracks), and it was one more copy of every path.
        audio_uri: None,
        // The window reads covers from the files themselves; the catalog only uses this to tell
        // same-named albums apart, which the album artist does as well, and `mark_compilations`.
        artwork_uri: None,
        added_at_ms: Some(t.added_ms),
        storage_volume: (folder_path.as_deref())
            .and_then(lj_library::folder_tree::desktop_volume)
            .map(str::to_string),
        folder_path,
        year: t.year,
        original_year: t.original_year,
        // One credit is not a list of artists; `Lib::build_with` splits it.
        artists: match t.credit.is_none() && t.artists.len() == 1 {
            true => Vec::new(),
            false => (t.artists.iter())
                .filter(|a| name_key(Some(a.as_str())).is_some())
                .cloned()
                .collect(),
        },
        size_bytes: Some(t.file_size as i64),
        file_name: t.path.file_name().map(|n| n.to_string_lossy().into_owned()),
        track_number: t.track_number.map(|n| n as i32),
        disc_number: t.disc_number.map(|n| n as i32),
        album_artist: t.album_artist.clone(),
        modified_at_ms: Some(t.mtime_ms),
        ..Default::default()
    }
}

impl Lib {
    /// These songs as the player takes them.
    pub fn descriptors(&self, songs: &[usize]) -> Vec<lj_player::TrackDescriptor> {
        songs
            .iter()
            .filter_map(|&i| self.core.get(i))
            .map(lj_player::TrackDescriptor::from)
            .collect()
    }

    /// Builds everything; seconds of work for a large library, so never on the window's thread.
    #[cfg(test)]
    pub fn build(core: Arc<[lj_core::Track]>) -> Lib {
        Lib::build_with(core, &HashSet::new(), None)
    }

    /// With the folders marked "show as an album", and the test for a known artist's name that
    /// splits a credit of several.
    pub fn build_with(
        core: Arc<[lj_core::Track]>,
        album_folders: &HashSet<String>,
        is_known_artist: Option<&dyn Fn(&str) -> bool>,
    ) -> Lib {
        let mut tracks: Vec<_> = core.iter().map(|t| descriptor(t, album_folders)).collect();
        // Each credit is split once, here, for everything that asks who a song is by.
        let mut split: HashMap<&str, Vec<String>> = HashMap::new();
        for (t, d) in core.iter().zip(&mut tracks) {
            if let (true, [credit]) = (d.artists.is_empty(), &t.artists[..]) {
                let names = split
                    .entry(credit)
                    .or_insert_with(|| match name_key(Some(credit)) {
                        Some(_) => artist_credits::of(&[], Some(credit), is_known_artist),
                        // A tag of spaces names nobody.
                        None => Vec::new(),
                    });
                d.artists = names.clone();
            }
        }
        lj_library::catalog::mark_compilations(&mut tracks);
        let tracks: Vec<lj_library::Track> = tracks.into_iter().map(Arc::new).collect();
        let catalog = LibraryCatalog::build(&tracks, None);
        let tree = Arc::new(lj_library::FolderTree::build(&tracks));
        // The catalog's songs are `tracks` in the same order, so positions in `tracks` are
        // positions in `core`.
        let orders = SongOrders::new(&tracks);
        let by_id = Ids::new(core.clone());
        let mut album_of: Vec<Option<u32>> = vec![None; core.len()];
        let mut album_index = HashMap::new();
        for (ai, a) in catalog.albums.iter().enumerate() {
            album_index.insert(a.key.clone(), ai);
            for t in &a.tracks {
                if let Some(&i) = by_id.get(&t.id.0) {
                    album_of[i] = Some(ai as u32);
                }
            }
        }
        let artist_index = catalog
            .artists
            .iter()
            .enumerate()
            .filter_map(|(i, a)| Some((name_key(a.name.as_deref())?, i)))
            .collect();
        let songs = core
            .iter()
            .enumerate()
            .map(|(i, t)| Song {
                core: i,
                duration_ms: t.duration_ms as i64,
                key: FileKey::of(&t.path, t.file_size, t.mtime_ms),
                album: album_of[i],
            })
            .collect();
        Lib {
            core,
            songs,
            catalog,
            by_id,
            album_index,
            artist_index,
            tracks,
            tree,
            orders,
            build: 0,
        }
    }

    /// Song `i`'s title.
    pub fn title(&self, i: usize) -> &str {
        self.core.get(i).map_or("", |t| t.title.as_str())
    }

    /// Song `i`'s artists as the tags credit them ("A feat. B"), empty when none is known.
    pub fn artist(&self, i: usize) -> &str {
        self.tracks
            .get(i)
            .and_then(|t| t.artist.as_deref())
            .unwrap_or("")
    }

    /// Song `i`'s album as the catalog files it (a folder shown as an album names the songs
    /// whose tags name none).
    pub fn album(&self, i: usize) -> Option<&str> {
        self.tracks.get(i).and_then(|t| t.album.as_deref())
    }

    /// The catalog key of song `i`'s album.
    pub fn album_key(&self, i: usize) -> Option<String> {
        let a = self.songs.get(i)?.album?;
        self.catalog.albums.get(a as usize).map(|a| a.key.clone())
    }

    pub fn index_of(&self, t: &lj_library::Track) -> Option<usize> {
        self.by_id.get(&t.id.0).copied()
    }

    /// Song indices of catalog tracks.
    pub fn indices(&self, tracks: &[lj_library::Track]) -> Vec<usize> {
        tracks.iter().filter_map(|t| self.index_of(t)).collect()
    }

    /// The artist `tag` names on a page ([`Page::Artist`](super::Page::Artist)).
    pub fn artist_at(&self, tag: Option<&str>) -> Option<usize> {
        match tag {
            Some(name) => self.artist_named(name),
            None => self.catalog.artists.iter().position(|a| a.name.is_none()),
        }
    }

    /// The genre `tag` names on a page; the catalog joins the spellings of a name.
    pub fn genre_at(&self, tag: Option<&str>) -> Option<usize> {
        let genres = &self.catalog.genres;
        let exact = genres.iter().position(|g| g.name.as_deref() == tag);
        exact.or_else(|| {
            let key = name_key(tag)?;
            (genres.iter()).position(|g| name_key(g.name.as_deref()).as_ref() == Some(&key))
        })
    }

    /// What a page of artist `i` is named by; `None` for the songs that name no artist.
    pub fn artist_tag(&self, i: usize) -> Option<String> {
        self.catalog.artists.get(i)?.name.clone()
    }

    pub fn genre_tag(&self, i: usize) -> Option<String> {
        self.catalog.genres.get(i)?.name.clone()
    }

    /// The artist's page.
    pub fn artist_named(&self, name: &str) -> Option<usize> {
        self.artist_index.get(&name_key(Some(name))?).copied()
    }

    /// The pages of a song's artists, in the order it is credited to them.
    pub fn artists_of(&self, song: usize) -> Vec<usize> {
        let mut found = Vec::new();
        for name in self.tracks.get(song).iter().flat_map(|t| &t.artists) {
            if let Some(i) = self.artist_named(name).filter(|i| !found.contains(i)) {
                found.push(i);
            }
        }
        found
    }
}

/// A list with letter headers, laid out for the virtual list.
#[derive(Clone, Debug, Default)]
pub struct Sections<T> {
    pub items: Vec<Item<T>>,
    /// The position of every row in `items`.
    pub rows: Vec<usize>,
    /// (letter, position in `items`) of each header.
    pub letters: Vec<(String, usize)>,
    /// How many of the rows, the first ones, are folders.
    pub folders: usize,
}

#[derive(Clone, Debug)]
pub enum Item<T> {
    Header(String),
    /// An album's title over its songs, on an artist's page.
    Chapter(String),
    /// The `n`th row of the list.
    Row(usize, T),
    /// A folder row above a folder's tracks (an index into the page's folders, and its place
    /// among the rows).
    Folder(usize),
}

impl<T> Sections<T> {
    pub fn from_groups(groups: Vec<(String, Vec<T>)>) -> Sections<T> {
        let mut s = Sections {
            items: Vec::new(),
            rows: Vec::new(),
            letters: Vec::new(),
            folders: 0,
        };
        s.push_groups(groups);
        s
    }

    /// Folder rows first (`folders` of them), then the groups.
    pub fn with_folders(folders: usize, groups: Vec<(String, Vec<T>)>) -> Sections<T> {
        let mut s = Sections {
            items: (0..folders).map(Item::Folder).collect(),
            rows: (0..folders).collect(),
            letters: Vec::new(),
            folders,
        };
        s.push_groups(groups);
        s
    }

    fn push_groups(&mut self, groups: Vec<(String, Vec<T>)>) {
        let s = self;
        for (letter, list) in groups {
            if !letter.is_empty() {
                s.letters.push((letter.clone(), s.items.len()));
                s.items.push(Item::Header(letter));
            }
            for t in list {
                let n = s.rows.len();
                s.rows.push(s.items.len());
                s.items.push(Item::Row(n, t));
            }
        }
    }

    /// Whole groups under a title each, without letters.
    fn chapters(groups: Vec<(String, Vec<T>)>) -> Sections<T> {
        let mut s = Sections::from_groups(Vec::new());
        for (title, list) in groups {
            s.items.push(Item::Chapter(title));
            s.push_groups(vec![(String::new(), list)]);
        }
        s
    }

    pub fn count(&self) -> usize {
        self.rows.len()
    }

    /// Row `n`.
    pub fn row(&self, n: usize) -> Option<&Item<T>> {
        self.items.get(*self.rows.get(n)?)
    }

    /// What the rows stand for, in order (folders are not among them).
    pub fn values(&self) -> impl Iterator<Item = &T> {
        self.items.iter().filter_map(|it| match it {
            Item::Row(_, v) => Some(v),
            _ => None,
        })
    }
}

/// `songs` as one flat list; with the letters to jump to when its titles run A to Z, which
/// they do in some lists only (`trackRailModeFor`).
pub fn song_list(lib: &Lib, songs: Vec<usize>) -> Sections<usize> {
    let mut letters: Vec<(String, usize)> = Vec::new();
    let mut before: Option<String> = None;
    for (at, &i) in songs.iter().enumerate() {
        let title = lib.tracks[i].title.as_deref();
        let key = sort_key(title);
        if before.is_some_and(|b| !follows_in_title_order(&b, &key)) {
            letters.clear();
            break;
        }
        before = Some(key);
        let b = bucket(title);
        if letters.last().is_none_or(|(last, _)| *last != b) {
            letters.push((b, at));
        }
    }
    let mut s = Sections::from_groups(vec![(String::new(), songs)]);
    s.letters = letters;
    s
}

/// `tracks` by title, with their letters to jump to: picked from the order the library build
/// worked out, so a genre of half the library opens at once.
pub fn title_sections(lib: &Lib, tracks: &[lj_library::Track]) -> Sections<usize> {
    let mut wanted = vec![false; lib.core.len()];
    for i in lib.indices(tracks) {
        wanted[i] = true;
    }
    let mut songs = Vec::with_capacity(tracks.len());
    let mut letters = Vec::new();
    for (letter, list) in lib
        .orders
        .sections(SongSort::Title, SongSortDirection::Ascending)
    {
        let at = songs.len();
        songs.extend(list.iter().map(|&i| i as usize).filter(|&i| wanted[i]));
        if songs.len() > at {
            letters.push((letter.clone(), at));
        }
    }
    let mut s = Sections::from_groups(vec![(String::new(), songs)]);
    s.letters = letters;
    s
}

/// An artist's songs, an album after the other in the order chosen, each album in its own
/// (`artistAlbumSections`). The chapters are the Albums page's own albums: two releases of one title
/// are two, and so are the artist's own "Live" and another's "Live" they are a guest on. Songs of
/// no album close the page. One album alone has no title over it.
pub fn artist_sections(
    lib: &Lib,
    tracks: &[lj_library::Track],
    by: AlbumSort,
    dir: SongSortDirection,
) -> Sections<usize> {
    // The song's album as judged over the whole library, which these songs alone cannot tell.
    let album_of = |t: &lj_library::Track| lib.songs.get(lib.index_of(t)?)?.album;
    let mut chapters: Vec<(Option<u32>, Vec<lj_library::Track>)> = Vec::new();
    let mut place: HashMap<Option<u32>, usize> = HashMap::new();
    for t in tracks {
        let album = album_of(t);
        let at = *place.entry(album).or_insert(chapters.len());
        if at == chapters.len() {
            chapters.push((album, Vec::new()));
        }
        chapters[at].1.push(t.clone());
    }
    let mut albums: Vec<AlbumGroup> = (chapters.into_iter())
        .map(|(album, songs)| AlbumGroup {
            key: String::new(),
            title: album.and(songs[0].album.clone()),
            artist: None,
            artwork_uri: None,
            tracks: lj_library::catalog::in_album_order(&songs),
        })
        .collect();
    // Two discs of one title and year can be two chapters: disc 1 comes before disc 2.
    albums.sort_by_key(|a| a.tracks.first().and_then(|t| t.disc_number).unwrap_or(1));
    for (n, a) in albums.iter_mut().enumerate() {
        // The last word of the sort: albums equal in all else stay as they are here.
        a.key = format!("{n:010}");
    }
    let mut albums = album_sorting::sort(&albums, by, dir);
    albums.sort_by_key(|a| a.title.is_none());
    if albums.len() < 2 {
        let songs = albums.first().map(|a| lib.indices(&a.tracks));
        return song_list(lib, songs.unwrap_or_default());
    }
    let unknown = crate::strings::unknown_album();
    let mut s = Sections::chapters(
        (albums.iter())
            .map(|a| {
                let title = a.title.clone().unwrap_or_else(|| unknown.to_string());
                (title, lib.indices(&a.tracks))
            })
            .collect(),
    );
    if by == AlbumSort::Title {
        let heads = (s.items.iter().enumerate())
            .filter(|(_, it)| matches!(it, Item::Chapter(_)))
            .map(|(at, _)| at);
        for (a, at) in albums.iter().zip(heads).filter(|(a, _)| a.title.is_some()) {
            let b = bucket(a.title.as_deref());
            if s.letters.last().is_none_or(|(last, _)| *last != b) {
                s.letters.push((b, at));
            }
        }
    }
    s
}

/// The Tracks page in its sort order: song indices under letter headers, copied from the order
/// the library build worked out ([`Lib::orders`]).
pub fn track_sections(lib: &Lib, by: SongSort, dir: SongSortDirection) -> Sections<usize> {
    let groups = lib
        .orders
        .sections(by, dir)
        .iter()
        .map(|(bucket, list)| (bucket.clone(), list.iter().map(|&i| i as usize).collect()))
        .collect();
    Sections::from_groups(groups)
}

/// The Albums page: album indices under letter headers.
pub fn album_sections(
    lib: &Lib,
    by: AlbumSort,
    dir: SongSortDirection,
) -> Vec<(String, Vec<usize>)> {
    album_sorting::sections(&lib.catalog.albums, by, dir)
        .into_iter()
        .map(|s| {
            let ids = s
                .albums
                .iter()
                .filter_map(|a| lib.album_index.get(&a.key).copied())
                .collect();
            (s.bucket, ids)
        })
        .collect()
}

/// A direction from its stored form.
pub fn direction(descending: bool) -> SongSortDirection {
    if descending {
        SongSortDirection::Descending
    } else {
        SongSortDirection::Ascending
    }
}

/// Artists or genres under the letters of their names: the catalog's own order, or turned
/// round, with those that have no name to sort by last in both (GroupSortOrders.kt).
pub fn name_sections<'a>(
    names: impl Iterator<Item = Option<&'a str>>,
    descending: bool,
) -> Sections<usize> {
    let mut lettered: Vec<(usize, String)> = names.map(bucket).enumerate().collect();
    if descending {
        let (mut named, unknown): (Vec<_>, Vec<_>) =
            lettered.into_iter().partition(|(_, b)| b != "?");
        named.reverse();
        named.extend(unknown);
        lettered = named;
    }
    let mut groups: Vec<(String, Vec<usize>)> = Vec::new();
    for (i, b) in lettered {
        match groups.last_mut() {
            Some((last, list)) if *last == b => list.push(i),
            _ => groups.push((b, vec![i])),
        }
    }
    Sections::from_groups(groups)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::path::PathBuf;

    fn track(title: &str, artist: &str, album: &str, n: u32) -> lj_core::Track {
        lj_core::Track {
            id: lj_core::TrackId(format!("/m/{title}.mp3")),
            path: PathBuf::from(format!("/m/{title}.mp3")),
            title: title.to_string(),
            artists: vec![artist.to_string()],
            credit: None,
            album: Some(album.to_string()),
            album_artist: None,
            track_number: Some(n),
            disc_number: None,
            year: Some(1988),
            original_year: None,
            genre: Some("Rock".to_string()),
            duration_ms: 200_000,
            file_size: 1,
            mtime_ms: n as i64,
            added_ms: n as i64,
        }
    }

    fn lib() -> Lib {
        Lib::build(Arc::from(vec![
            track("Группа крови", "Кино", "Группа крови", 1),
            track("Apple", "Beta", "First", 2),
            track("Avocado", "Beta", "First", 1),
            track("Banana", "Gamma", "Second", 1),
        ]))
    }

    #[test]
    fn names_run_z_to_a_with_the_nameless_still_last() {
        let names = [Some("Abba"), Some("Ann"), Some("Bob"), Some("!!!"), None];
        let shown = |descending| -> Vec<usize> {
            (name_sections(names.into_iter(), descending).items.iter())
                .filter_map(|it| match it {
                    Item::Row(_, i) => Some(*i),
                    _ => None,
                })
                .collect()
        };
        assert_eq!(shown(false), [0, 1, 2, 3, 4]);
        assert_eq!(shown(true), [2, 1, 0, 3, 4]);
        let letters = name_sections(names.into_iter(), true).letters;
        let letters: Vec<&str> = letters.iter().map(|(l, _)| l.as_str()).collect();
        assert_eq!(letters, ["B", "A", "?"]);
    }

    #[test]
    fn a_folder_shown_as_an_album_names_untagged_songs() {
        let mut a = track("One", "X", "", 1);
        a.album = None;
        a.path = PathBuf::from("/m/Loose Tapes/one.mp3");
        let mut b = track("Two", "X", "Tagged", 2);
        b.path = PathBuf::from("/m/Loose Tapes/two.mp3");
        let core: Arc<[lj_core::Track]> = Arc::from(vec![a.clone(), b]);
        let plain = Lib::build(core.clone());
        assert_eq!(plain.album(0), None);
        let key = folder_key(&a).unwrap();
        let marked = Lib::build_with(core, &HashSet::from([key]), None);
        assert_eq!(marked.album(0), Some("Loose Tapes"));
        assert_eq!(marked.album(1), Some("Tagged"));
        assert!(marked.tree.node(&folder_key(&a).unwrap()).is_some());
    }

    /// An artist tag of spaces is none: the song is with those that name no artist.
    #[test]
    fn a_blank_artist_is_no_artist() {
        let blank = track("One", "  ", "First", 1);
        let unseen = track("Two", "\u{200B}", "First", 2);
        let mut listed = track("Three", "Beta", "First", 3);
        listed.artists.push(" ".into());
        let l = Lib::build(Arc::from(vec![blank, unseen, listed]));
        assert_eq!((l.artist(0), l.artist(1)), ("", ""));
        assert!(l.artists_of(0).is_empty() && l.artists_of(1).is_empty());
        let names: Vec<_> = (l.catalog.artists.iter())
            .map(|a| (a.name.as_deref(), a.tracks.len()))
            .collect();
        assert_eq!(names.len(), 2, "{names:?}");
        assert!(names.contains(&(Some("Beta"), 1)) && names.contains(&(None, 2)));
    }

    /// Android's mount points are folders like any other here.
    #[test]
    fn folders_named_as_androids_mounts_keep_their_names() {
        let mut core = Vec::new();
        for (n, folder) in [
            "storage/Rock",
            "storage/Jazz",
            "storage/jazz",
            "mnt/sdcard/A",
        ]
        .iter()
        .enumerate()
        {
            let mut t = track(&format!("Song {n}"), "X", "", n as u32 + 1);
            t.path = PathBuf::from(format!("/{folder}/{n}.mp3"));
            core.push(t);
        }
        let lib = Lib::build(Arc::from(core.clone()));
        for (t, folder) in core.iter().zip(["Rock", "Jazz", "jazz", "A"]) {
            let node = lib.tree.node(&folder_key(t).unwrap()).expect(folder);
            assert_eq!((node.name(), node.tracks.len()), (folder, 1));
        }
        assert_eq!(lib.tree.root.path, "");
        assert_eq!(lib.tree.root.folders.len(), 2, "mnt and storage");
    }

    /// The chapters of the artist's page by title, A to Z: each title with its songs' titles.
    fn chapters(l: &Lib, artist: &str) -> Vec<(String, Vec<String>)> {
        let artist = &l.catalog.artists[l.artist_named(artist).unwrap()];
        let (by, dir) = (AlbumSort::Title, SongSortDirection::Ascending);
        let mut out: Vec<(String, Vec<String>)> = Vec::new();
        for item in &artist_sections(l, &artist.tracks, by, dir).items {
            match item {
                Item::Chapter(title) => out.push((title.clone(), Vec::new())),
                Item::Row(_, i) => out.last_mut().unwrap().1.push(l.title(*i).to_owned()),
                _ => {}
            }
        }
        out
    }

    /// The artist's own "Live" and the "Live" of another they are a guest on are two albums on the
    /// Albums page and in the count over the artist's page, so they are two chapters of it.
    #[test]
    fn an_artists_page_has_the_albums_of_the_albums_page() {
        let song = |title: &str, by: &str, n: u32| {
            let mut t = track(title, by, "Live", n);
            t.album_artist = Some(by.to_owned());
            t
        };
        let mut guest = song("y9", "Y", 9);
        guest.artists.push("X".into());
        let mut loose = track("loose", "X", " ", 1);
        loose.year = None;
        let songs = vec![
            song("x1", "X", 1),
            song("x2", "X", 2),
            song("y1", "Y", 1),
            guest,
            loose,
        ];
        let l = Lib::build(Arc::from(songs));
        assert_eq!(l.catalog.albums.len(), 2);
        let x = &l.catalog.artists[l.artist_named("X").unwrap()];
        assert_eq!(x.album_count, 2);
        let mut shown = chapters(&l, "X");
        let last = shown.pop().unwrap();
        assert_eq!(
            last,
            (
                crate::strings::unknown_album().to_string(),
                vec!["loose".into()]
            )
        );
        shown.sort();
        let live = |songs: &[&str]| {
            let songs = songs.iter().map(|s| s.to_string()).collect();
            ("Live".to_string(), songs)
        };
        assert_eq!(shown, [live(&["x1", "x2"]), live(&["y9"])]);
    }

    /// Two discs that stay two albums (they lie in folders of their own, and a copy of one lies in a
    /// third) stand in the order of their discs, whichever title comes first.
    #[test]
    fn disc_one_stands_before_disc_two_on_an_artists_page() {
        let song = |title: &str, disc: u32| {
            let mut t = track(title, "X", "Box", 1);
            t.path = PathBuf::from(format!("/m/{title}/{title}/song.mp3"));
            t.id = lj_core::TrackId(t.path.to_string_lossy().into_owned());
            t.disc_number = Some(disc);
            t
        };
        let songs = vec![song("Alpha", 2), song("Beta", 1), song("Gamma", 2)];
        let l = Lib::build(Arc::from(songs));
        assert_eq!(l.catalog.albums.len(), 3);
        let shown: Vec<String> = chapters(&l, "X").into_iter().flat_map(|c| c.1).collect();
        assert_eq!(shown, ["Beta", "Alpha", "Gamma"]);
    }

    #[test]
    fn folder_rows_come_first_and_are_not_selection_rows() {
        let s = Sections::with_folders(2, vec![(String::new(), vec![7usize, 8])]);
        assert!(matches!(s.items[0], Item::Folder(0)));
        assert_eq!((s.count(), s.folders), (4, 2));
        assert_eq!(s.rows, [0, 1, 2, 3]);
        assert!(matches!(s.row(3), Some(Item::Row(3, 8))));
    }

    #[test]
    fn catalog_and_indices() {
        let l = lib();
        assert_eq!(l.catalog.albums.len(), 3);
        assert_eq!(l.album_key(1), l.album_key(2));
        assert!(l.album_key(1).is_some());
        assert_eq!(l.artists_of(0).len(), 1);
    }

    /// One credit names several artists where the list of artists knows them, and at a semicolon
    /// without it; the row shows the credit as it was written.
    #[test]
    fn a_credit_is_split_where_its_names_are_known() {
        let mut listed = track("Listed", "Sting", "", 4);
        listed.artists.push("Shaggy".into());
        listed.credit = Some("Sting feat. Shaggy".into());
        let core: Arc<[lj_core::Track]> = Arc::from(vec![
            track("Two", "Sting & Shaggy", "", 1),
            track("Band", "Earth, Wind & Fire", "", 2),
            track("Semicolon", "Sting; Shaggy", "", 3),
            listed,
        ]);
        let known = |name: &str| {
            ["sting", "shaggy", "earth, wind & fire"].contains(&name.to_lowercase().as_str())
        };
        let names = |l: &Lib| -> Vec<Vec<String>> {
            let pages = |i| l.artists_of(i).into_iter().filter_map(|a| l.artist_tag(a));
            (0..4).map(|i| pages(i).collect()).collect()
        };
        let both = ["Sting", "Shaggy"];
        let l = Lib::build_with(core.clone(), &HashSet::new(), Some(&known));
        assert_eq!(
            names(&l),
            [&both[..], &["Earth, Wind & Fire"], &both, &both]
        );
        assert_eq!(l.catalog.artists.len(), 3);
        assert_eq!(
            (l.artist(0), l.artist(3)),
            ("Sting & Shaggy", "Sting feat. Shaggy")
        );
        let stats = crate::app::stats::catalog(&l);
        assert_eq!(
            stats[&lj_history::types::TrackId::new(&core[0].id.0)].artists,
            both
        );

        let l = Lib::build_with(core, &HashSet::new(), None);
        let whole = [
            &["Sting & Shaggy"][..],
            &["Earth, Wind & Fire"],
            &both,
            &both,
        ];
        assert_eq!(names(&l), whole);
    }

    /// Songs of several artists that name no album artist are one album where they lie in one
    /// folder; everything else is filed, and named, as before.
    #[test]
    fn a_compilation_in_one_folder_is_one_album() {
        let song = |path: &str, artist: &str, album: &str, by: Option<&str>| {
            let mut t = track(path, artist, album, 1);
            t.track_number = None;
            t.album_artist = by.map(str::to_owned);
            t
        };
        let l = Lib::build(Arc::from(vec![
            song("Mix/1", "A", "Hits", None),
            song("Mix/2", "B", " hits ", None),
            song("Mix/3", "C", "Hits", None),
            song("Queen/CD1/1", "Queen", "Hits", Some("Queen")),
            song("Queen/CD2/1", "Queen", "Hits", Some("Queen")),
            song("D/1", "D", "Hits", None),
            song("D2/1", "D", "Hits", None),
            song("Live A/1", "A", "Live", None),
            song("Live B/1", "B", "Live", None),
            song("Box/CD1/1", "X", "Box", Some("X")),
            song("Box/CD2/1", "X with Y", "Box", Some("X")),
            song("Duo/1", "X", "Duo", None),
            song("Duo/2", "X feat. Y", "Duo", None),
        ]));
        let of = |i| l.album_key(i).unwrap();
        for same in [&[0usize, 1, 2][..], &[3, 4], &[5, 6], &[9, 10], &[11, 12]] {
            assert!(same.iter().all(|&i| of(i) == of(same[0])), "{same:?}");
        }
        assert_eq!(l.catalog.albums.len(), 7);
        // An album whose title no compilation shares keeps the key it had.
        for i in [7, 8, 9] {
            assert!(of(i).contains(":artist:"), "{}", of(i));
        }
        assert!(l.catalog.albums.iter().all(|a| a.artwork_uri.is_none()));
    }

    /// "é" in one character or two, and stray spaces, are one name: shown as the first song has it.
    #[test]
    fn a_name_in_two_spellings_is_one_artist_genre_and_album() {
        let mut a = track("1", "Beyonc\u{e9}", "D\u{e9}j\u{e0} Vu", 1);
        let mut b = track("2", "Beyonce\u{301} ", "De\u{301}ja\u{300}  Vu", 2);
        a.genre = Some("\u{c9}lectro; E\u{301}lectro".into());
        b.genre = Some("E\u{301}lectro".into());
        let l = Lib::build(Arc::from(vec![a, b]));
        let c = &l.catalog;
        assert_eq!((c.artists.len(), c.genres.len(), c.albums.len()), (1, 1, 1));
        assert_eq!(c.genres[0].tracks.len(), 2);
        assert_eq!(l.artist_tag(0).as_deref(), Some("Beyonc\u{e9}"));
        assert_eq!(l.artist_named("Beyonce\u{301}"), Some(0));
        assert_eq!(l.genre_at(Some("E\u{301}lectro")), Some(0));
        assert_eq!(
            (l.artist_named("Beyonce"), l.genre_at(Some("Electro"))),
            (None, None)
        );
        assert_eq!((l.artists_of(0), l.artists_of(1)), (vec![0], vec![0]));
    }

    #[test]
    fn track_sections_have_letters() {
        let l = lib();
        let s = track_sections(&l, SongSort::Title, SongSortDirection::Ascending);
        let letters: Vec<&str> = s.letters.iter().map(|(l, _)| l.as_str()).collect();
        assert_eq!(letters, ["A", "B", "Г"]);
        assert_eq!(s.count(), 4);
        // Rows point at items.
        for (n, &pos) in s.rows.iter().enumerate() {
            assert!(matches!(s.items[pos], Item::Row(m, _) if m == n));
        }
        // Date sorts: one unlabeled block.
        let d = track_sections(&l, SongSort::Recent, SongSortDirection::Descending);
        assert!(d.letters.is_empty());
        assert_eq!(d.items.len(), 4);
    }

    /// The Tracks page as it was laid out before the orders were worked out in the library
    /// build: lj-library's `sections` over the catalog's songs, mapped back by id.
    fn track_sections_sorted_now(
        lib: &Lib,
        by: SongSort,
        dir: SongSortDirection,
    ) -> Sections<usize> {
        let groups = lj_library::song_sorting::sections(&lib.catalog.songs, by, dir)
            .into_iter()
            .map(|s| (s.bucket, lib.indices(&s.tracks)))
            .collect();
        Sections::from_groups(groups)
    }

    #[test]
    fn precomputed_track_orders_equal_sorting_on_the_spot() {
        // Names with ties, missing parts, articles, marked letters, digits, several scripts.
        let names = [
            "",
            "The Beatles",
            "beatles",
            "Élan",
            "elan",
            "Elan",
            "10 Years",
            "9 Lives",
            "Кино",
            "кино",
            "東京",
            "بحر نور",
            "שלום",
            "a",
            "A",
            "  ",
            "-Zed",
            "Zebra",
            "ß",
            "ss",
        ];
        let mut core = Vec::new();
        let mut x: u64 = 7;
        let mut next = |n: usize| {
            x ^= x << 13;
            x ^= x >> 7;
            x ^= x << 17;
            (x % n as u64) as usize
        };
        for i in 0..400 {
            let mut t = track(&format!("t{i}"), "", "", 1);
            t.title = names[next(names.len())].to_string();
            t.artists = match next(4) {
                0 => Vec::new(),
                1 => vec![names[next(names.len())].to_string()],
                _ => vec![
                    names[next(names.len())].to_string(),
                    names[next(names.len())].to_string(),
                ],
            };
            t.mtime_ms = next(9) as i64 - 2;
            t.added_ms = t.mtime_ms;
            t.path = PathBuf::from(format!("/m/{}/{i}.mp3", next(5)));
            t.id = lj_core::TrackId(t.path.to_string_lossy().into_owned());
            core.push(t);
        }
        let lib = Lib::build(Arc::from(core));
        for by in SongSort::ALL {
            for dir in SongSortDirection::ALL {
                let want = track_sections_sorted_now(&lib, by, dir);
                let got = track_sections(&lib, by, dir);
                assert_eq!(want.letters, got.letters, "{by:?} {dir:?}");
                assert_eq!(want.rows, got.rows, "{by:?} {dir:?}");
                let rows = |s: &Sections<usize>| -> Vec<usize> {
                    s.items
                        .iter()
                        .filter_map(|it| match it {
                            Item::Row(_, i) => Some(*i),
                            _ => None,
                        })
                        .collect()
                };
                assert_eq!(rows(&want), rows(&got), "{by:?} {dir:?}");
            }
        }
    }
}
