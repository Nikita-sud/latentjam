// Copyright (c) 2026 LatentJam Project
// SPDX-License-Identifier: Apache-2.0

// Kotlin: core/library/src/commonMain/.../library (everything but tags/, which is lj-tags)

//! The library model of the phone apps, ported from their Kotlin `library` package: the catalog
//! the Songs, Albums, Artists, Genres and Folders pages show, every sort and section rule, the
//! folder tree, the auto playlists, the playlist store with its line format, and the iOS import
//! scan cache.
//!
//! Orders follow Kotlin exactly: strings compare by UTF-16 code units ([`kt::compare_utf16`]),
//! characters are classified and case-mapped as the JVM does (`Character`, JDK 21 tables), and
//! every sort is stable.

#![forbid(unsafe_code)]

pub mod album_sorting;
pub mod alphabet_fold;
pub mod auto_playlists;
pub mod catalog;
pub mod folder_sorting;
pub mod folder_tree;
mod group;
pub mod hidden_tracks;
pub mod import_scan_cache;
pub mod kt;
mod kt_chars_table;
mod kt_sigma;
mod kt_sigma_table;
pub mod m3u;
pub mod music_library;
pub mod name_key;
pub mod natural_order;
pub mod playlist;
pub mod playlist_orders;
pub mod playlist_sorting;
pub mod song_sorting;
pub mod text_unicode;
pub mod track;

pub use album_sorting::{AlbumSection, AlbumSort};
pub use auto_playlists::{AutoPlaylist, AutoPlaylistKind};
pub use catalog::{AlbumGroup, ArtistGroup, FolderGroup, GenreGroup, LibraryCatalog};
pub use folder_sorting::FolderSort;
pub use folder_tree::{FolderNode, FolderPlace, FolderTree};
pub use playlist::{
    DefaultPlaylists, FilePlaylistStore, Playlist, PlaylistStore, PlaylistTrackChange,
};
pub use playlist_orders::PlaylistSortOrders;
pub use playlist_sorting::PlaylistSort;
pub use song_sorting::{SongSection, SongSort, SongSortDirection};
pub use track::{Track, TrackDescriptor, TrackId};
