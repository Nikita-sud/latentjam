// Copyright (c) 2026 LatentJam Project
// SPDX-License-Identifier: Apache-2.0

//! The scanned tracks as the window browses them: lj-library's catalog (albums, artists, genres)
//! and its sort orders, built off the window's thread whenever a scan finishes.

use std::collections::{HashMap, HashSet};
use std::sync::Arc;

use lj_library::album_sorting;
use lj_library::song_sorting::{self, bucket};
use lj_library::{AlbumSort, LibraryCatalog, SongSort, SongSortDirection};

use crate::covers::FileKey;

/// One scanned file, as the window needs it.
#[derive(Clone, Debug)]
pub struct Song {
    /// Its place in [`Lib::core`].
    pub core: usize,
    pub title: String,
    /// "A, B" for the list; [`Lib::core`] has the individuals.
    pub artist: String,
    pub album: Option<String>,
    pub duration_ms: i64,
    pub key: FileKey,
    /// The album's key in the catalog.
    pub album_key: Option<String>,
}

/// The library, derived. Shared and immutable; a new scan builds a new one.
pub struct Lib {
    pub core: Arc<[lj_core::Track]>,
    pub songs: Vec<Song>,
    pub catalog: LibraryCatalog,
    /// lj-library id → index in [`songs`](Self::songs) (and in `core`: they are the same order).
    pub by_id: HashMap<String, usize>,
    /// Album key → index in `catalog.albums`.
    pub album_index: HashMap<String, usize>,
    /// Artist name → index in `catalog.artists`.
    pub artist_index: HashMap<String, usize>,
    /// lj-library's view of every song, in `core`'s order.
    pub tracks: Vec<lj_library::Track>,
    /// The folders, by name (the Folders page's default order).
    pub tree: Arc<lj_library::FolderTree>,
}

impl Default for Lib {
    fn default() -> Lib {
        Lib {
            core: Arc::from(Vec::new()),
            songs: Vec::new(),
            catalog: LibraryCatalog::default(),
            by_id: HashMap::new(),
            album_index: HashMap::new(),
            artist_index: HashMap::new(),
            tracks: Vec::new(),
            tree: Arc::new(lj_library::FolderTree::build(&[])),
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
    let parent = t.path.parent()?.to_string_lossy().into_owned();
    let place = lj_library::folder_tree::locate(None, Some(&parent));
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

fn descriptor(t: &lj_core::Track, album_folders: &HashSet<String>) -> lj_library::TrackDescriptor {
    let artist = t.artist_line();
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
    lj_library::TrackDescriptor {
        id: lj_library::TrackId(t.id.0.clone()),
        title: Some(t.title.clone()),
        artist: (!artist.is_empty()).then_some(artist),
        album,
        genre: t.genre.clone(),
        duration_ms: Some(t.duration_ms as i64),
        audio_uri: Some(t.path.to_string_lossy().into_owned()),
        // The window reads covers from the files themselves; the catalog only uses this to tell
        // same-named albums apart, which the album artist does as well.
        artwork_uri: None,
        // The scanner keeps no "added" time: the file's modification time stands in for both.
        added_at_ms: Some(t.mtime_ms),
        folder_path: t.path.parent().map(|p| p.to_string_lossy().into_owned()),
        year: t.year,
        artists: t.artists.clone(),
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
    /// Builds everything; seconds of work for a large library, so never on the window's thread.
    #[cfg(test)]
    pub fn build(core: Arc<[lj_core::Track]>) -> Lib {
        Lib::build_with(core, &HashSet::new())
    }

    /// With the folders marked "show as an album".
    pub fn build_with(core: Arc<[lj_core::Track]>, album_folders: &HashSet<String>) -> Lib {
        let tracks: Vec<lj_library::Track> = core
            .iter()
            .map(|t| Arc::new(descriptor(t, album_folders)))
            .collect();
        let catalog = LibraryCatalog::build(&tracks, None);
        let tree = Arc::new(lj_library::FolderTree::build(&tracks));
        let by_id: HashMap<String, usize> = core
            .iter()
            .enumerate()
            .map(|(i, t)| (t.id.0.clone(), i))
            .collect();
        let mut album_of: HashMap<usize, String> = HashMap::new();
        let mut album_index = HashMap::new();
        for (ai, a) in catalog.albums.iter().enumerate() {
            album_index.insert(a.key.clone(), ai);
            for t in &a.tracks {
                if let Some(&i) = by_id.get(&t.id.0) {
                    album_of.insert(i, a.key.clone());
                }
            }
        }
        let artist_index = catalog
            .artists
            .iter()
            .enumerate()
            .filter_map(|(i, a)| a.name.clone().map(|n| (n, i)))
            .collect();
        let songs = core
            .iter()
            .enumerate()
            .map(|(i, t)| Song {
                core: i,
                title: t.title.clone(),
                artist: t.artist_line(),
                album: tracks[i].album.clone(),
                duration_ms: t.duration_ms as i64,
                key: FileKey::of(&t.path, t.file_size, t.mtime_ms),
                album_key: album_of.remove(&i),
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
        }
    }

    pub fn index_of(&self, t: &lj_library::Track) -> Option<usize> {
        self.by_id.get(&t.id.0).copied()
    }

    /// Song indices of catalog tracks.
    pub fn indices(&self, tracks: &[lj_library::Track]) -> Vec<usize> {
        tracks.iter().filter_map(|t| self.index_of(t)).collect()
    }

    /// The first artist of a song that has a page.
    pub fn artist_of(&self, song: usize) -> Option<usize> {
        let t = self.core.get(song)?;
        t.artists
            .iter()
            .find_map(|a| self.artist_index.get(a).copied())
            .or_else(|| self.artist_index.get(&t.artist_line()).copied())
    }
}

/// A list with letter headers, laid out for the virtual list.
#[derive(Clone, Debug, Default)]
pub struct Sections<T> {
    pub items: Vec<Item<T>>,
    /// The position of every T in `items`.
    pub rows: Vec<usize>,
    /// (letter, position in `items`) of each header.
    pub letters: Vec<(String, usize)>,
}

#[derive(Clone, Debug)]
pub enum Item<T> {
    Header(String),
    /// The `n`th T of the list.
    Row(usize, T),
    /// A folder row above a folder's tracks (an index into the page's folders); not a row of
    /// the selection.
    Folder(usize),
}

impl<T> Sections<T> {
    pub fn from_groups(groups: Vec<(String, Vec<T>)>) -> Sections<T> {
        let mut s = Sections {
            items: Vec::new(),
            rows: Vec::new(),
            letters: Vec::new(),
        };
        s.push_groups(groups);
        s
    }

    /// Folder rows first (`folders` of them), then the groups.
    pub fn with_folders(folders: usize, groups: Vec<(String, Vec<T>)>) -> Sections<T> {
        let mut s = Sections {
            items: (0..folders).map(Item::Folder).collect(),
            rows: Vec::new(),
            letters: Vec::new(),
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

    pub fn count(&self) -> usize {
        self.rows.len()
    }
}

/// The Tracks page in its sort order: song indices under letter headers.
pub fn track_sections(lib: &Lib, by: SongSort, dir: SongSortDirection) -> Sections<usize> {
    let tracks: Vec<lj_library::Track> = all_tracks(lib);
    let groups = song_sorting::sections(&tracks, by, dir)
        .into_iter()
        .map(|s| (s.bucket, lib.indices(&s.tracks)))
        .collect();
    Sections::from_groups(groups)
}

fn all_tracks(lib: &Lib) -> Vec<lj_library::Track> {
    lib.catalog.songs.clone()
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

/// Artists or genres under the letters of their names (the catalog's own order).
pub fn name_sections(names: impl Iterator<Item = Option<String>>) -> Sections<usize> {
    let mut groups: Vec<(String, Vec<usize>)> = Vec::new();
    for (i, n) in names.enumerate() {
        let b = bucket(n.as_deref());
        match groups.last_mut() {
            Some((last, list)) if *last == b => list.push(i),
            _ => groups.push((b, vec![i])),
        }
    }
    Sections::from_groups(groups)
}

/// Case-insensitive search over title, artist and album; the best matches (title starts with the
/// query) first.
pub fn search(lib: &Lib, query: &str) -> Vec<usize> {
    let q = query.trim().to_lowercase();
    if q.is_empty() {
        return Vec::new();
    }
    let mut hits: Vec<(u8, usize)> = lib
        .songs
        .iter()
        .enumerate()
        .filter_map(|(i, s)| {
            let title = s.title.to_lowercase();
            let rank = if title.starts_with(&q) {
                0
            } else if title.contains(&q) {
                1
            } else if s.artist.to_lowercase().contains(&q) {
                2
            } else if s
                .album
                .as_deref()
                .is_some_and(|a| a.to_lowercase().contains(&q))
            {
                3
            } else {
                return None;
            };
            Some((rank, i))
        })
        .collect();
    hits.sort_by_key(|h| h.0);
    hits.into_iter().map(|h| h.1).collect()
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
            album: Some(album.to_string()),
            album_artist: None,
            track_number: Some(n),
            disc_number: None,
            year: Some(1988),
            genre: Some("Rock".to_string()),
            duration_ms: 200_000,
            file_size: 1,
            mtime_ms: n as i64,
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
    fn a_folder_shown_as_an_album_names_untagged_songs() {
        let mut a = track("One", "X", "", 1);
        a.album = None;
        a.path = PathBuf::from("/m/Loose Tapes/one.mp3");
        let mut b = track("Two", "X", "Tagged", 2);
        b.path = PathBuf::from("/m/Loose Tapes/two.mp3");
        let core: Arc<[lj_core::Track]> = Arc::from(vec![a.clone(), b]);
        let plain = Lib::build(core.clone());
        assert_eq!(plain.songs[0].album, None);
        let key = folder_key(&a).unwrap();
        let marked = Lib::build_with(core, &HashSet::from([key]));
        assert_eq!(marked.songs[0].album.as_deref(), Some("Loose Tapes"));
        assert_eq!(marked.songs[1].album.as_deref(), Some("Tagged"));
        assert!(marked.tree.node(&folder_key(&a).unwrap()).is_some());
    }

    #[test]
    fn folder_rows_come_first_and_are_not_selection_rows() {
        let s = Sections::with_folders(2, vec![(String::new(), vec![7usize, 8])]);
        assert!(matches!(s.items[0], Item::Folder(0)));
        assert_eq!(s.count(), 2);
        assert_eq!(s.rows, [2, 3]);
    }

    #[test]
    fn catalog_and_indices() {
        let l = lib();
        assert_eq!(l.catalog.albums.len(), 3);
        assert_eq!(l.songs[1].album_key, l.songs[2].album_key);
        assert!(l.artist_of(0).is_some());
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

    #[test]
    fn search_ranks_title_starts_first() {
        let l = lib();
        let hits = search(&l, "a");
        assert_eq!(l.songs[hits[0]].title, "Apple");
        assert_eq!(search(&l, "кино").len(), 1);
        assert!(search(&l, "  ").is_empty());
    }
}
