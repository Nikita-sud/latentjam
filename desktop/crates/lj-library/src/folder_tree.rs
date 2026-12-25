// Copyright (c) 2026 LatentJam Project
// SPDX-License-Identifier: Apache-2.0

// Kotlin: library/FolderTree.kt, library/FolderTreeLookup.kt

use std::cmp::Ordering;
use std::collections::{HashMap, HashSet};
use std::sync::Arc;

use crate::catalog::folder_track_order;
use crate::folder_sorting::TrackOrder;
use crate::group::LinkedMap;
use crate::kt;
use crate::song_sorting::{sort_key, SongSortDirection};
use crate::track::Track;

/// Where a track's folder is: the storage volume and its path under that volume's root,
/// `/`-separated without leading or trailing slashes ("" for the volume's root itself).
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub struct FolderPlace {
    pub volume: Option<String>,
    pub path: String,
}

/// One folder of the [`FolderTree`]: the folders and tracks directly inside it. Only folders that
/// hold a track somewhere below them exist.
///
/// `key` is `volume:path` (the library root above several volumes is ""); it outlives a rescan.
/// `folders` are in ascending name order; `tracks` in the tree's track order.
#[derive(Debug)]
pub struct FolderNode {
    pub key: String,
    pub volume: Option<String>,
    pub path: String,
    pub folders: Vec<Arc<FolderNode>>,
    pub tracks: Vec<Track>,
    pub is_library_root: bool,
    /// Tracks in this folder and every folder below it.
    pub track_count: usize,
}

impl FolderNode {
    fn new(
        key: String,
        volume: Option<String>,
        path: String,
        folders: Vec<Arc<FolderNode>>,
        tracks: Vec<Track>,
        is_library_root: bool,
    ) -> FolderNode {
        let track_count = tracks.len() + folders.iter().map(|f| f.track_count).sum::<usize>();
        FolderNode {
            key,
            volume,
            path,
            folders,
            tracks,
            is_library_root,
            track_count,
        }
    }

    /// The folder's own name, its last path segment; "" for a volume's root and the library root.
    pub fn name(&self) -> &str {
        kt::substring_after_last(&self.path, '/')
    }

    /// True for the root of one storage volume.
    pub fn is_volume_root(&self) -> bool {
        !self.is_library_root && self.path.is_empty()
    }

    /// Subfolders in the tab's `direction`; the library root keeps its volumes in their fixed order.
    pub fn folders_in(&self, direction: SongSortDirection) -> Vec<Arc<FolderNode>> {
        if direction == SongSortDirection::Ascending || self.is_library_root {
            self.folders.clone()
        } else {
            self.folders.iter().rev().cloned().collect()
        }
    }

    /// Every track in this folder and below it, in the order a folder plays: its own tracks
    /// before its subfolders', the subfolders in `direction`.
    pub fn all_tracks(&self, direction: SongSortDirection) -> Vec<Track> {
        fn visit(node: &FolderNode, direction: SongSortDirection, out: &mut Vec<Track>) {
            out.extend(node.tracks.iter().cloned());
            for folder in node.folders_in(direction) {
                visit(&folder, direction, out);
            }
        }
        let mut out = Vec::with_capacity(self.track_count);
        visit(self, direction, &mut out);
        out
    }
}

/// The library as a file explorer shows it: storage volumes, the folders inside them and the
/// tracks inside each folder. The root is one volume's root when every track is on one volume, or
/// a library root listing the volumes when they are on several.
#[derive(Debug)]
pub struct FolderTree {
    pub root: Arc<FolderNode>,
    nodes: HashMap<String, Arc<FolderNode>>,
}

/// Android's name for the device's own shared storage, which comes first among volumes.
pub const PRIMARY_VOLUME: &str = "external_primary";

/// The `storage_volume` of a folder that only looks like one of Android's mount points: it is
/// where it says it is, on a volume nobody named. See [`desktop_volume`].
const NOT_MOUNTED: &str = "\0";

/// The `storage_volume` for a folder of a desktop computer, where `/storage/Rock` and
/// `/mnt/sdcard` are folders like any other.
pub fn desktop_volume(folder_path: &str) -> Option<&'static str> {
    locate(None, Some(folder_path)).volume.map(|_| NOT_MOUNTED)
}

/// The key of the library root above several volumes.
pub const LIBRARY_ROOT_KEY: &str = "";

const KEY_SEPARATOR: char = ':';

/// The key of the folder at `path` on `volume`.
pub fn key_of(volume: Option<&str>, path: &str) -> String {
    format!("{}{KEY_SEPARATOR}{path}", volume.unwrap_or(""))
}

impl FolderTree {
    /// True when the root lists several storage volumes rather than one volume's folders.
    pub fn spans_volumes(&self) -> bool {
        self.root.is_library_root && !self.root.folders.is_empty()
    }

    /// The folder with this key, or `None` when the library holds no such folder now.
    pub fn node(&self, key: &str) -> Option<&Arc<FolderNode>> {
        self.nodes.get(key)
    }

    /// The folder at `key`, or else its nearest enclosing folder still in the tree, or else the root.
    pub fn nearest(&self, key: Option<&str>) -> Arc<FolderNode> {
        let Some(key) = key else {
            return self.root.clone();
        };
        if let Some(node) = self.nodes.get(key) {
            return node.clone();
        }
        let Some(separator) = key.find(KEY_SEPARATOR) else {
            return self.root.clone();
        };
        let volume = &key[..separator];
        let mut path = &key[separator + 1..];
        while !path.is_empty() {
            path = kt::substring_before_last(path, '/', "");
            if let Some(node) = self.nodes.get(&format!("{volume}{KEY_SEPARATOR}{path}")) {
                return node.clone();
            }
        }
        self.root.clone()
    }

    /// The folders from the root down to `node`, both included: what a breadcrumb shows.
    pub fn trail(&self, node: &Arc<FolderNode>) -> Vec<Arc<FolderNode>> {
        if Arc::ptr_eq(node, &self.root) {
            return vec![self.root.clone()];
        }
        let mut trail = Vec::new();
        if self.root.is_library_root {
            trail.push(self.root.clone());
        }
        let volume = node.volume.as_deref().unwrap_or("");
        if let Some(n) = self.nodes.get(&format!("{volume}{KEY_SEPARATOR}")) {
            trail.push(n.clone());
        }
        if !node.path.is_empty() {
            let segments: Vec<&str> = node.path.split('/').collect();
            for end in 1..=segments.len() {
                let key = format!("{volume}{KEY_SEPARATOR}{}", segments[..end].join("/"));
                if let Some(n) = self.nodes.get(&key) {
                    trail.push(n.clone());
                }
            }
        }
        trail
    }

    /// The tree of `tracks` in folder order (Kotlin's default `trackOrder`).
    pub fn build(tracks: &[Track]) -> FolderTree {
        FolderTree::build_with(tracks, &folder_track_order)
    }

    /// The tree of `tracks`, each folder's own tracks in `track_order`.
    pub fn build_with(tracks: &[Track], track_order: &TrackOrder) -> FolderTree {
        // volume -> folder path -> the tracks directly in it, in input order.
        let mut by_volume: LinkedMap<Option<String>, LinkedMap<String, Vec<Track>>> =
            LinkedMap::new();
        for track in tracks {
            let place = locate(
                track.storage_volume.as_deref(),
                track.folder_path.as_deref(),
            );
            by_volume
                .get_or_insert_with(place.volume, LinkedMap::new)
                .get_or_insert_with(place.path, Vec::new)
                .push(track.clone());
        }
        let mut entries = by_volume.into_entries();
        entries.sort_by(|a, b| {
            volume_rank(a.0.as_deref())
                .cmp(&volume_rank(b.0.as_deref()))
                .then_with(|| {
                    kt::compare_utf16(a.0.as_deref().unwrap_or(""), b.0.as_deref().unwrap_or(""))
                })
        });
        let mut nodes = HashMap::new();
        let mut name_keys = NameKeys::default();
        let volume_roots: Vec<Arc<FolderNode>> = entries
            .into_iter()
            .map(|(volume, folders)| {
                volume_root(volume, folders, &mut nodes, &mut name_keys, track_order)
            })
            .collect();
        let root = if volume_roots.len() == 1 {
            volume_roots.into_iter().next().expect("one volume")
        } else {
            let root = Arc::new(FolderNode::new(
                LIBRARY_ROOT_KEY.to_string(),
                None,
                String::new(),
                volume_roots,
                Vec::new(),
                true,
            ));
            nodes.insert(LIBRARY_ROOT_KEY.to_string(), root.clone());
            root
        };
        FolderTree { root, nodes }
    }

    /// `tracks` in the order their folders play them: by volume, then by folder path with a
    /// folder's own tracks before its subfolders' and folder names in `direction`, then in
    /// `track_order` within a folder.
    pub fn in_play_order(
        tracks: &[Track],
        direction: SongSortDirection,
        track_order: &TrackOrder,
    ) -> Vec<Track> {
        let mut name_keys = NameKeys::default();
        struct PlayPlace {
            track: Track,
            volume_rank: u8,
            volume: String,
            segments: Vec<usize>,
        }
        let mut keyed: Vec<PlayPlace> = tracks
            .iter()
            .map(|track| {
                let place = locate(
                    track.storage_volume.as_deref(),
                    track.folder_path.as_deref(),
                );
                let segments = if place.path.is_empty() {
                    Vec::new()
                } else {
                    place.path.split('/').map(|s| name_keys.index(s)).collect()
                };
                PlayPlace {
                    track: track.clone(),
                    volume_rank: volume_rank(place.volume.as_deref()),
                    volume: place.volume.unwrap_or_default(),
                    segments,
                }
            })
            .collect();
        keyed.sort_by(|l, r| {
            l.volume_rank
                .cmp(&r.volume_rank)
                .then_with(|| kt::compare_utf16(&l.volume, &r.volume))
                .then_with(|| compare_segments(&name_keys, &l.segments, &r.segments, direction))
                .then_with(|| track_order(&l.track, &r.track))
        });
        keyed.into_iter().map(|p| p.track).collect()
    }

    /// Whether the tree of `tracks` has a folder with this key, in one pass and without building
    /// it: true exactly when `FolderTree::build(tracks).node(key)` is some.
    pub fn holds_folder(tracks: &[Track], key: &str) -> bool {
        if key == LIBRARY_ROOT_KEY {
            // The root lists volumes rather than folders unless every track is on one volume.
            let volumes: HashSet<Option<String>> = tracks
                .iter()
                .map(|t| locate(t.storage_volume.as_deref(), t.folder_path.as_deref()).volume)
                .collect();
            return volumes.len() != 1;
        }
        tracks.iter().any(|track| {
            let place = locate(
                track.storage_volume.as_deref(),
                track.folder_path.as_deref(),
            );
            let volume_root = key_of(place.volume.as_deref(), "");
            let Some(path) = key.strip_prefix(volume_root.as_str()) else {
                return false;
            };
            // Every folder above a track's own is a node too, the volume's root included.
            path.is_empty()
                || place.path == path
                || place
                    .path
                    .strip_prefix(path)
                    .is_some_and(|rest| rest.starts_with('/'))
        })
    }

    /// Whether the folder with this key holds tracks of its own: true exactly when
    /// `FolderTree::build(tracks).node(key)` has tracks.
    pub fn holds_tracks_in(tracks: &[Track], key: &str) -> bool {
        tracks.iter().any(|track| {
            let place = locate(
                track.storage_volume.as_deref(),
                track.folder_path.as_deref(),
            );
            key_of(place.volume.as_deref(), &place.path) == key
        })
    }
}

/// The volume and path a track's folder is at. A path that still begins with the mount point of
/// a volume loses it: `storage/emulated/0`, `storage/self/primary` and `mnt/sdcard` are the
/// device's own storage, `storage/<id>` and `mnt/media_rw/<id>` the volume with that id. A bare
/// leading `sdcard` is a mount point only when `volume` is unknown. A known `volume` always wins.
pub fn locate(volume: Option<&str>, folder_path: Option<&str>) -> FolderPlace {
    let normalized = folder_path.unwrap_or("").replace('\\', "/");
    let segments: Vec<&str> = normalized.split('/').filter(|s| !s.is_empty()).collect();
    if volume == Some(NOT_MOUNTED) {
        return FolderPlace {
            volume: None,
            path: segments.join("/"),
        };
    }
    match mount_of(&segments, volume.is_some()) {
        None => FolderPlace {
            volume: volume.map(str::to_string),
            path: segments.join("/"),
        },
        Some((mount, taken)) => FolderPlace {
            volume: Some(volume.map_or(mount, str::to_string)),
            path: segments[taken..].join("/"),
        },
    }
}

/// The volume a leading mount point names and how many segments it takes.
fn mount_of(segments: &[&str], volume_known: bool) -> Option<(String, usize)> {
    let first = *segments.first()?;
    let second = segments.get(1).copied();
    let third = segments.get(2).copied();
    if first == "storage"
        && second == Some("emulated")
        && third.is_some_and(|t| t.chars().all(kt::is_digit))
    {
        return Some((PRIMARY_VOLUME.to_string(), 3));
    }
    if first == "storage" && second == Some("self") && third == Some("primary") {
        return Some((PRIMARY_VOLUME.to_string(), 3));
    }
    if first == "mnt" && second == Some("sdcard") {
        return Some((PRIMARY_VOLUME.to_string(), 2));
    }
    if first == "mnt" && second == Some("media_rw") {
        if let Some(third) = third {
            return Some((kt::lowercase(third), 3));
        }
    }
    if first == "storage" {
        if let Some(second) = second {
            if second != "emulated" && second != "self" && (!volume_known || is_volume_id(second)) {
                return Some((kt::lowercase(second), 2));
            }
        }
    }
    if first == "sdcard" && !volume_known {
        return Some((PRIMARY_VOLUME.to_string(), 1));
    }
    None
}

/// A FAT/exFAT volume serial as Android mounts it: `1A2B-3C4D`.
fn is_volume_id(text: &str) -> bool {
    let b = text.as_bytes();
    b.len() == 9
        && b[4] == b'-'
        && b[..4].iter().all(u8::is_ascii_hexdigit)
        && b[5..].iter().all(u8::is_ascii_hexdigit)
}

/// The device's own storage first, every other volume next, a volume nobody named last.
fn volume_rank(volume: Option<&str>) -> u8 {
    match volume {
        Some(PRIMARY_VOLUME) => 0,
        None => 2,
        Some(_) => 1,
    }
}

/// Folder names keyed once: the flat folder list's name order, the raw name breaking ties.
#[derive(Default)]
struct NameKeys {
    index: HashMap<String, usize>,
    keys: Vec<(String, String)>, // (sort key, name)
}

impl NameKeys {
    fn index(&mut self, name: &str) -> usize {
        if let Some(&i) = self.index.get(name) {
            return i;
        }
        let i = self.keys.len();
        self.keys.push((sort_key(Some(name)), name.to_string()));
        self.index.insert(name.to_string(), i);
        i
    }

    fn compare(&self, a: usize, b: usize) -> Ordering {
        if a == b {
            return Ordering::Equal;
        }
        let (x, y) = (&self.keys[a], &self.keys[b]);
        kt::compare_utf16(&x.0, &y.0).then_with(|| kt::compare_utf16(&x.1, &y.1))
    }
}

fn compare_segments(
    keys: &NameKeys,
    left: &[usize],
    right: &[usize],
    direction: SongSortDirection,
) -> Ordering {
    for (&l, &r) in left.iter().zip(right) {
        let compared = keys.compare(l, r);
        if compared != Ordering::Equal {
            return match direction {
                SongSortDirection::Ascending => compared,
                SongSortDirection::Descending => compared.reverse(),
            };
        }
    }
    // A folder's own tracks come before anything in its subfolders, in either direction.
    left.len().cmp(&right.len())
}

fn volume_root(
    volume: Option<String>,
    folders: LinkedMap<String, Vec<Track>>,
    nodes: &mut HashMap<String, Arc<FolderNode>>,
    name_keys: &mut NameKeys,
    track_order: &TrackOrder,
) -> Arc<FolderNode> {
    let entries = folders.into_entries();
    // Every folder that holds a track, and every folder above one, is a node.
    let mut children: HashMap<String, Vec<String>> = HashMap::new();
    let mut seen_children: HashSet<String> = HashSet::new();
    for (path, _) in &entries {
        let mut child = path.clone();
        while !child.is_empty() {
            let parent = kt::substring_before_last(&child, '/', "").to_string();
            if !seen_children.insert(child.clone()) {
                break;
            }
            children.entry(parent.clone()).or_default().push(child);
            child = parent;
        }
    }
    let folders: HashMap<String, Vec<Track>> = entries.into_iter().collect();
    build_node(
        "",
        volume.as_deref(),
        &folders,
        &children,
        nodes,
        name_keys,
        track_order,
    )
}

fn build_node(
    path: &str,
    volume: Option<&str>,
    folders: &HashMap<String, Vec<Track>>,
    children: &HashMap<String, Vec<String>>,
    nodes: &mut HashMap<String, Arc<FolderNode>>,
    name_keys: &mut NameKeys,
    track_order: &TrackOrder,
) -> Arc<FolderNode> {
    let mut subfolder_paths: Vec<(&String, usize)> = children
        .get(path)
        .map(|c| {
            c.iter()
                .map(|child| (child, name_keys.index(kt::substring_after_last(child, '/'))))
                .collect()
        })
        .unwrap_or_default();
    subfolder_paths.sort_by(|a, b| name_keys.compare(a.1, b.1));
    let subfolders: Vec<Arc<FolderNode>> = subfolder_paths
        .into_iter()
        .map(|(child, _)| {
            build_node(
                child,
                volume,
                folders,
                children,
                nodes,
                name_keys,
                track_order,
            )
        })
        .collect();
    let mut own: Vec<Track> = folders.get(path).cloned().unwrap_or_default();
    own.sort_by(|a, b| track_order(a, b));
    let node = Arc::new(FolderNode::new(
        key_of(volume, path),
        volume.map(str::to_string),
        path.to_string(),
        subfolders,
        own,
        false,
    ));
    nodes.insert(node.key.clone(), node.clone());
    node
}
