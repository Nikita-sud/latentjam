// Copyright (c) 2026 LatentJam Project
// SPDX-License-Identifier: Apache-2.0

// Loops index several parallel arrays in the Kotlin's order.
#![allow(clippy::needless_range_loop)]

//! `RegionIdentity.kt` and `RegionIdentityState.kt` (`core/smart/.../smart/cluster`), with the
//! file store of `FileRegionIdentityStore.kt` (`androidMain`): regions that keep their id, colour
//! and name while the library changes. Between rebuilds a new or changed track [`join`]s the
//! nearest region; at a rebuild [`rediscover`] matches the fresh worlds to the old regions by
//! settled membership. Rows are streamed from [`LibraryVectorRows`] one pass at a time.
//!
//! The snapshot's bytes ([`encode`] / [`decode`], "RLJI" format 3) are the app's, byte for byte.
//! Floats as in the Kotlin (`f32` centroids and cosines); rows are read, hashed and compared on the
//! [`Work`]'s threads and added up in row order. Where the Kotlin iterates a
//! `HashMap<Int, _>` and the order shows in the result, the JVM's order is reproduced.

use std::collections::{HashMap, HashSet};
use std::fs;
use std::io::Write;
use std::path::{Path, PathBuf};
use std::sync::Mutex;

use lj_map::kt::library_vector_rows::{LibraryVectorRows, CHUNK_ROWS};
use lj_smart_kernels::{add_assign, anchor_dots_1, transpose_anchors, LANES};

use super::library_worlds::{
    LibraryWorld, LibraryWorldContent, LibraryWorldNameSource, LibraryWorldSemanticTitle,
};
use super::track_clustering::{kotlin_float_compare, Cancelled, MIN_CLUSTER_SIZE};
use super::work::{own, Work};
use crate::TrackDescriptor;

/// `RegionIdentity.DELTA`: how much closer (cosine to the centroids) a settled track's new region
/// must be before it moves.
pub const DELTA: f32 = 0.2;

/// `RegionIdentity.NAME_LOST`: the stored name of a region that lost its playlist's and waits for a
/// world of its own to name it. Never shown: the app has its own text for
/// [`LibraryWorldNameSource::Generic`], as for a region that was found without a name, which keeps
/// that.
pub(crate) const NAME_LOST: &str = "Unnamed mix";

/// `IdentityRegion`: one region with a stable identity; `world` is what it shows.
#[derive(Clone, Debug, PartialEq)]
pub struct IdentityRegion {
    /// `id`.
    pub id: i32,
    /// `colour`.
    pub colour: i32,
    /// `world`.
    pub world: LibraryWorld,
    /// `centroid`: unit mean of the members' rows.
    pub centroid: Vec<f32>,
    /// `floor`: the members' 5th-percentile cosine to the centroid; a joining track must clear it.
    pub floor: f32,
}

/// `RegionIdentity.initial`: fresh identities for a first discovery, ids and colours in world
/// order (a world none of whose tracks has a row is dropped).
pub fn initial<'a>(
    worlds: &[LibraryWorld],
    rows: &mut LibraryVectorRows<'_>,
    work: impl Into<Work<'a>>,
) -> Result<Vec<IdentityRegion>, Cancelled> {
    let work = work.into();
    let centroids = centroids(&WorldGroups::of(worlds), rows, work)?;
    initial_around(worlds, centroids, rows, work)
}

/// [`initial`] with the worlds' [`centroids`] already found.
pub(crate) fn initial_around(
    worlds: &[LibraryWorld],
    centroids: Vec<Centroid>,
    rows: &mut LibraryVectorRows<'_>,
    work: Work<'_>,
) -> Result<Vec<IdentityRegion>, Cancelled> {
    let stats = with_floors(&WorldGroups::of(worlds), centroids, rows, work)?;
    Ok(stats
        .into_iter()
        .enumerate()
        .filter_map(|(w, s)| {
            s.map(|(centroid, floor)| IdentityRegion {
                id: w as i32,
                colour: w as i32,
                world: worlds[w].clone(),
                centroid,
                floor,
            })
        })
        .collect())
}

/// `RegionIdentity.join`: adds `changed` tracks to the region with the nearest centroid when they
/// clear its floor; a changed track that clears none leaves its region; tracks not in `present`
/// are dropped. Centroids and floors are kept.
pub fn join<'a>(
    regions: &[IdentityRegion],
    changed: &[TrackDescriptor],
    present: &HashSet<String>,
    rows: &mut LibraryVectorRows<'_>,
    work: impl Into<Work<'a>>,
) -> Result<Vec<IdentityRegion>, Cancelled> {
    let work = work.into();
    let changed_ids: HashSet<&str> = changed.iter().map(|t| t.id.as_str()).collect();
    // associate: the last row of a repeated id.
    let ids = rows.shared_track_ids();
    let row_of: HashMap<&str, usize> = ids
        .iter()
        .enumerate()
        .map(|(i, id)| (id.as_str(), i))
        .collect();
    let directions = Directions::of(regions.iter().map(|r| r.centroid.as_slice()));
    let known: Vec<&TrackDescriptor> = changed
        .iter()
        .filter(|t| row_of.contains_key(t.id.as_str()))
        .collect();
    let which: Vec<usize> = known.iter().map(|t| row_of[t.id.as_str()]).collect();
    let mut added: HashMap<i32, Vec<TrackDescriptor>> = HashMap::new();
    let mut tracks = known.into_iter();
    each_row(
        rows,
        work,
        &which,
        |_, row| directions.nearest(row, |_| true),
        |_, _, (nearest, cos)| {
            let track = tracks.next().expect("a track for each row");
            if let Some(best) = nearest.map(|r: usize| &regions[r]) {
                if cos >= best.floor {
                    added.entry(best.id).or_default().push(track.clone());
                }
            }
        },
    )?;
    Ok(regions
        .iter()
        .filter_map(|r| {
            let mut tracks: Vec<TrackDescriptor> = r
                .world
                .tracks
                .iter()
                .filter(|t| present.contains(&t.id) && !changed_ids.contains(t.id.as_str()))
                .cloned()
                .collect();
            if let Some(more) = added.get(&r.id) {
                tracks.extend(more.iter().cloned());
            }
            if tracks.is_empty() {
                return None;
            }
            Some(IdentityRegion {
                id: r.id,
                colour: r.colour,
                world: showing(&r.world, tracks),
                centroid: r.centroid.clone(),
                floor: r.floor,
            })
        })
        .collect())
}

/// `world.copy(tracks = tracks)`.
pub(crate) fn showing(world: &LibraryWorld, tracks: Vec<TrackDescriptor>) -> LibraryWorld {
    LibraryWorld {
        name: world.name.clone(),
        tracks,
        name_source: world.name_source,
        content: world.content,
        semantic_title: world.semantic_title,
        blend_families: world.blend_families.clone(),
    }
}

/// A `LinkedHashMap<Int, MutableList<TrackDescriptor>>`.
#[derive(Default)]
struct Linked<'t> {
    keys: Vec<i32>,
    lists: HashMap<i32, Vec<&'t TrackDescriptor>>,
}

impl<'t> Linked<'t> {
    fn push(&mut self, key: i32, track: &'t TrackDescriptor) {
        self.lists
            .entry(key)
            .or_insert_with(|| {
                self.keys.push(key);
                Vec::new()
            })
            .push(track);
    }

    fn retain_non_empty(&mut self) {
        let lists = &self.lists;
        self.keys.retain(|k| !lists[k].is_empty());
        self.lists.retain(|_, v| !v.is_empty());
    }
}

/// The iteration order of a `java.util.HashMap<Integer, _>` whose keys were inserted in
/// `inserted` order (no removal before the last insertion): by bucket (`h ^ h >>> 16` masked by
/// the table size the map grew to), then insertion order within a bucket.
fn java_int_map_order(inserted: &[usize]) -> Vec<usize> {
    let mut capacity = 16usize;
    while inserted.len() as f64 > capacity as f64 * 0.75 {
        capacity *= 2;
    }
    let bucket = |k: usize| {
        let h = k as u32;
        ((h ^ (h >> 16)) as usize) & (capacity - 1)
    };
    let mut order: Vec<(usize, usize, usize)> = inserted
        .iter()
        .enumerate()
        .map(|(i, &k)| (bucket(k), i, k))
        .collect();
    order.sort();
    order.into_iter().map(|(_, _, k)| k).collect()
}

/// `RegionIdentity.rediscover`: the regions after a full rediscovery (`worlds`, today's discovery
/// of the current library); see the Kotlin for the four rules. `next_id` is the first id a new
/// region may take (the snapshot's high-water mark; `None` for [`next_id`] of `previous`).
///
/// A name taken from a playlist is kept only while a playlist is called that (`playlist_names`,
/// trimmed; `None` when not known): renamed or deleted, the region takes the name its world has
/// now, or, where none is matched to it, the neutral one until a world is.
#[allow(clippy::too_many_arguments)]
pub fn rediscover<'a>(
    previous: &[IdentityRegion],
    worlds: &[LibraryWorld],
    settled: &HashSet<String>,
    rows: &mut LibraryVectorRows<'_>,
    delta: f32,
    min_size: usize,
    work: impl Into<Work<'a>>,
    next_id_floor: Option<i32>,
    playlist_names: Option<&HashSet<String>>,
) -> Result<Vec<IdentityRegion>, Cancelled> {
    let work = work.into();
    let centroids = centroids(&WorldGroups::of(worlds), rows, work)?;
    rediscover_around(
        previous,
        worlds,
        &centroids,
        settled,
        rows,
        delta,
        min_size,
        work,
        next_id_floor,
        playlist_names,
    )
}

/// [`rediscover`] with the worlds' [`centroids`] already found.
#[allow(clippy::too_many_arguments)]
pub(crate) fn rediscover_around(
    previous: &[IdentityRegion],
    worlds: &[LibraryWorld],
    world_centroids: &[Centroid],
    settled: &HashSet<String>,
    rows: &mut LibraryVectorRows<'_>,
    delta: f32,
    min_size: usize,
    work: Work<'_>,
    next_id_floor: Option<i32>,
    playlist_names: Option<&HashSet<String>>,
) -> Result<Vec<IdentityRegion>, Cancelled> {
    let next_id_floor = next_id_floor.unwrap_or_else(|| next_id(previous));
    let mut old_of: HashMap<&str, i32> = HashMap::new();
    for r in previous {
        for t in &r.world.tracks {
            old_of.insert(t.id.as_str(), r.id);
        }
    }
    let mut pairs: Vec<(usize, usize, i32)> = Vec::new();
    for (w, world) in worlds.iter().enumerate() {
        let mut counts: HashMap<i32, usize> = HashMap::new();
        for t in &world.tracks {
            if settled.contains(&t.id) {
                if let Some(&r) = old_of.get(t.id.as_str()) {
                    *counts.entry(r).or_insert(0) += 1;
                }
            }
        }
        for (r, c) in counts {
            pairs.push((c, w, r));
        }
    }
    pairs.sort_by(|a, b| b.0.cmp(&a.0).then(a.1.cmp(&b.1)).then(a.2.cmp(&b.2)));
    let mut match_of: HashMap<usize, i32> = HashMap::new();
    let mut used: HashSet<i32> = HashSet::new();
    for (_, w, r) in pairs {
        if !match_of.contains_key(&w) && !used.contains(&r) {
            match_of.insert(w, r);
            used.insert(r);
        }
    }
    let by_id: HashMap<i32, &IdentityRegion> = previous.iter().map(|r| (r.id, r)).collect();

    let mut world_of: HashMap<&str, usize> = HashMap::new();
    for (w, world) in worlds.iter().enumerate() {
        for t in &world.tracks {
            world_of.insert(t.id.as_str(), w);
        }
    }
    let mut contested: HashSet<&str> = HashSet::new();
    for (&id, &w) in &world_of {
        let Some(&old) = old_of.get(id) else {
            continue;
        };
        if settled.contains(id)
            && Some(old) != match_of.get(&w).copied()
            && by_id.contains_key(&old)
        {
            contested.insert(id);
        }
    }
    let ids = rows.shared_track_ids();
    // The rows whose track is in `of`.
    let rows_of = |of: &HashSet<&str>| -> Vec<usize> {
        (0..ids.len())
            .filter(|&i| of.contains(ids[i].as_str()))
            .collect()
    };
    let mut stays: HashSet<String> = HashSet::new();
    each_row(
        rows,
        work,
        &rows_of(&contested),
        |i, row| {
            let id = ids[i].as_str();
            let new_cos = world_centroids[world_of[id]]
                .as_ref()
                .map_or(-2.0, |c| cosine(row, c));
            let old_cos = cosine(row, &by_id[&old_of[id]].centroid);
            new_cos - old_cos <= delta
        },
        |i, _, stay| {
            if stay {
                stays.insert(ids[i].clone());
            }
        },
    )?;

    let mut members = Linked::default();
    let mut leftovers: HashMap<usize, Vec<&TrackDescriptor>> = HashMap::new();
    let mut leftover_keys: Vec<usize> = Vec::new();
    let mut placed: HashSet<&str> = HashSet::new();
    for (w, world) in worlds.iter().enumerate() {
        let target = match_of.get(&w).copied();
        for t in &world.tracks {
            if stays.contains(&t.id) {
                members.push(old_of[t.id.as_str()], t);
            } else if let Some(target) = target {
                members.push(target, t);
            } else {
                leftovers
                    .entry(w)
                    .or_insert_with(|| {
                        leftover_keys.push(w);
                        Vec::new()
                    })
                    .push(t);
            }
            placed.insert(t.id.as_str());
        }
    }
    for r in previous {
        for t in &r.world.tracks {
            if settled.contains(&t.id) && !placed.contains(t.id.as_str()) {
                members.push(r.id, t);
            }
        }
    }
    let leftover_order = java_int_map_order(&leftover_keys);

    let unsettled: HashSet<&str> = world_of
        .keys()
        .copied()
        .filter(|id| !settled.contains(*id) || !old_of.contains_key(id))
        .collect();
    if !unsettled.is_empty() {
        let core_ids: Vec<i32> = members
            .keys
            .iter()
            .copied()
            .filter(|id| by_id.contains_key(id))
            .collect();
        let core_groups = WorldGroups::new(core_ids.iter().map(|id| {
            members.lists[id]
                .iter()
                .map(|t| t.id.as_str())
                .filter(|id| !unsettled.contains(id))
        }));
        let cores = centroids(&core_groups, rows, work)?;
        // A core without a row has no direction; the zeros in its place are passed over.
        let none = vec![0.0f32; rows.dim()];
        let directions = Directions::of(cores.iter().map(|c| c.as_deref().unwrap_or(&none)));
        let mut move_to: HashMap<String, i32> = HashMap::new();
        each_row(
            rows,
            work,
            &rows_of(&unsettled),
            |i, row| {
                let (best, best_cos) = directions.nearest(row, |k| cores[k].is_some());
                let world_cos = world_of
                    .get(ids[i].as_str())
                    .and_then(|&w| world_centroids[w].as_ref())
                    .map_or(-2.0, |c| cosine(row, c));
                best.filter(|&best| {
                    best_cos > world_cos && best_cos >= by_id[&core_ids[best]].floor
                })
            },
            |i, _, best| {
                if let Some(best) = best {
                    move_to.insert(ids[i].clone(), core_ids[best]);
                }
            },
        )?;
        if !move_to.is_empty() {
            let mut moved: Vec<(i32, &TrackDescriptor)> = Vec::new();
            for key in &members.keys {
                let list = members.lists.get_mut(key).expect("kept key");
                take_moved(list, &move_to, &mut moved);
            }
            for w in &leftover_order {
                if let Some(list) = leftovers.get_mut(w) {
                    take_moved(list, &move_to, &mut moved);
                }
            }
            for (id, t) in moved {
                members.push(id, t);
            }
            members.retain_non_empty();
            leftovers.retain(|_, v| !v.is_empty());
        }
    }

    for w in &leftover_order {
        let Some(rest) = leftovers.get(w) else {
            continue;
        };
        if rest.len() >= min_size {
            continue;
        }
        let rest = leftovers.remove(w).expect("present");
        for t in rest {
            if let Some(&old) = old_of.get(t.id.as_str()) {
                if settled.contains(&t.id) && by_id.contains_key(&old) {
                    members.push(old, t);
                }
            }
        }
    }

    let mut new_id = next_id_floor.max(next_id(previous));
    let world_matching: HashMap<i32, &LibraryWorld> =
        match_of.iter().map(|(&w, &id)| (id, &worlds[w])).collect();
    let mut final_ids = Vec::new();
    let mut final_worlds: Vec<LibraryWorld> = Vec::new();
    let mut colours = Vec::new();
    for key in &members.keys {
        let Some(old) = by_id.get(key) else {
            continue;
        };
        final_ids.push(*key);
        colours.push(old.colour);
        let tracks = members.lists[key].iter().map(|&t| t.clone()).collect();
        final_worlds.push(if !name_gone(&old.world, playlist_names) {
            showing(&old.world, tracks)
        } else if let Some(world) = world_matching.get(key) {
            showing(world, tracks)
        } else {
            // The world these tracks are in stands for another region, whose name need not be
            // true of them.
            LibraryWorld {
                name: NAME_LOST.to_string(),
                tracks,
                name_source: LibraryWorldNameSource::Generic,
                content: old.world.content,
                semantic_title: None,
                blend_families: Vec::new(),
            }
        });
    }
    for (w, world) in worlds.iter().enumerate() {
        let Some(rest) = leftovers.get(&w) else {
            continue;
        };
        if rest.len() >= min_size {
            final_ids.push(new_id);
            colours.push(new_id);
            new_id += 1;
            final_worlds.push(showing(world, rest.iter().map(|&t| t.clone()).collect()));
        }
    }
    let groups = WorldGroups::of(&final_worlds);
    let centroids = centroids(&groups, rows, work)?;
    let stats = with_floors(&groups, centroids, rows, work)?;
    let mut out: Vec<IdentityRegion> = stats
        .into_iter()
        .zip(final_worlds)
        .enumerate()
        .filter_map(|(i, (s, world))| {
            s.map(|(centroid, floor)| IdentityRegion {
                id: final_ids[i],
                colour: colours[i],
                world,
                centroid,
                floor,
            })
        })
        .collect();
    out.sort_by_key(|r| r.id);
    Ok(out)
}

/// Whether `world` is named after a playlist and none is called that now; never while the
/// playlists are not known (`None`).
fn playlist_gone(world: &LibraryWorld, playlist_names: Option<&HashSet<String>>) -> bool {
    world.name_source == LibraryWorldNameSource::Playlist
        && playlist_names.is_some_and(|names| !names.contains(&world.name))
}

/// Whether a region is still named after a playlist that is gone: only a rediscovery renames it.
pub(crate) fn any_playlist_gone(
    regions: &[IdentityRegion],
    playlist_names: Option<&HashSet<String>>,
) -> bool {
    regions
        .iter()
        .any(|r| playlist_gone(&r.world, playlist_names))
}

/// `nameGone`: `world`'s name is not to be kept, or was lost earlier with no world to name it then.
fn name_gone(world: &LibraryWorld, playlist_names: Option<&HashSet<String>>) -> bool {
    playlist_gone(world, playlist_names)
        || (world.name_source == LibraryWorldNameSource::Generic && world.name == NAME_LOST)
}

/// `list.removeAll { t -> moveTo[t.id]?.also { moved += it to t } != null }`.
fn take_moved<'t>(
    list: &mut Vec<&'t TrackDescriptor>,
    move_to: &HashMap<String, i32>,
    moved: &mut Vec<(i32, &'t TrackDescriptor)>,
) {
    list.retain(|t| match move_to.get(&t.id) {
        Some(&to) => {
            moved.push((to, *t));
            false
        }
        None => true,
    });
}

/// `RegionIdentity.nextId`: one more than the highest id.
pub fn next_id(regions: &[IdentityRegion]) -> i32 {
    regions.iter().map(|r| r.id).max().unwrap_or(-1) + 1
}

/// `RegionIdentity.hashes`: every row's [`row_hash`], in the rows' id order.
pub fn hashes<'a>(
    rows: &mut LibraryVectorRows<'_>,
    work: impl Into<Work<'a>>,
) -> Result<Vec<i64>, Cancelled> {
    let which: Vec<usize> = (0..rows.size()).collect();
    let mut out = Vec::with_capacity(which.len());
    each_row(
        rows,
        work.into(),
        &which,
        |_, row| row_hash(row),
        |_, _, hash| out.push(hash),
    )?;
    Ok(out)
}

/// `MapRefreshRows.hash`: FNV-1a 64 over a raw fused row's float bits.
pub fn row_hash(row: &[f32]) -> i64 {
    let mut h: i64 = -0x340d631b7bdddcdb;
    for v in row {
        h ^= i64::from(v.to_bits());
        h = h.wrapping_mul(0x100000001b3);
    }
    h
}

/// A group's unit centroid; `None` when none of its members has a row.
pub(crate) type Centroid = Option<Vec<f32>>;
type Summary = Option<(Vec<f32>, f32)>;

/// Groups of tracks to summarize: a track in two of them counts in the first (`groupIndex`).
pub(crate) struct WorldGroups<'t> {
    group_of: HashMap<&'t str, usize>,
    sizes: Vec<usize>,
}

impl<'t> WorldGroups<'t> {
    /// The worlds' tracks.
    pub(crate) fn of(worlds: &'t [LibraryWorld]) -> WorldGroups<'t> {
        WorldGroups::new(
            worlds
                .iter()
                .map(|w| w.tracks.iter().map(|t| t.id.as_str())),
        )
    }

    fn new<G: Iterator<Item = &'t str>>(groups: impl Iterator<Item = G>) -> WorldGroups<'t> {
        let mut out = WorldGroups {
            group_of: HashMap::new(),
            sizes: Vec::new(),
        };
        for (g, tracks) in groups.enumerate() {
            let mut size = 0;
            for id in tracks {
                out.group_of.entry(id).or_insert(g);
                size += 1;
            }
            out.sizes.push(size);
        }
        out
    }

    /// The rows of any group's tracks, and the group of each.
    fn rows(&self, ids: &[String]) -> (Vec<usize>, Vec<usize>) {
        ids.iter()
            .enumerate()
            .filter_map(|(i, id)| self.group_of.get(id.as_str()).map(|&g| (i, g)))
            .unzip()
    }
}

/// The second half of `summarize`: per group, its centroid and its members' 5th-percentile cosine
/// to it.
fn with_floors(
    groups: &WorldGroups<'_>,
    centroids: Vec<Centroid>,
    rows: &mut LibraryVectorRows<'_>,
    work: Work<'_>,
) -> Result<Vec<Summary>, Cancelled> {
    let ids = rows.shared_track_ids();
    let (which, _) = groups.rows(&ids);
    let group = |i: usize| groups.group_of[ids[i].as_str()];
    let mut cosines: Vec<Vec<f32>> = groups
        .sizes
        .iter()
        .map(|&n| Vec::with_capacity(n))
        .collect();
    each_row(
        rows,
        work,
        &which,
        |i, row| centroids[group(i)].as_ref().map(|c| cosine(row, c)),
        |i, _, cos| {
            // `cosines[g][filled[g]++]`: never more than the group's size.
            let g = group(i);
            if let Some(cos) = cos.filter(|_| cosines[g].len() < groups.sizes[g]) {
                cosines[g].push(cos);
            }
        },
    )?;
    Ok(centroids
        .into_iter()
        .zip(cosines)
        .map(|(c, mut cos)| {
            let c = c?;
            if cos.is_empty() {
                return None;
            }
            cos.sort_by(|a, b| kotlin_float_compare(*a, *b));
            let at = (cos.len() as f64 * 0.05) as usize;
            Some((c, cos[at]))
        })
        .collect())
}

/// `centroids`: per group, the unit sum of its members' rows.
pub(crate) fn centroids(
    groups: &WorldGroups<'_>,
    rows: &mut LibraryVectorRows<'_>,
    work: Work<'_>,
) -> Result<Vec<Centroid>, Cancelled> {
    let (which, of) = groups.rows(&rows.shared_track_ids());
    let mut sums = Sums::new(groups, rows.dim());
    let mut of = of.into_iter();
    each_row(
        rows,
        work,
        &which,
        |_, _| (),
        |_, row, ()| sums.add(of.next().expect("a group for each row"), row),
    )?;
    Ok(sums.centroids())
}

/// [`hashes`] and [`centroids`], the rows read once.
pub(crate) fn hashes_and_centroids(
    groups: &WorldGroups<'_>,
    rows: &mut LibraryVectorRows<'_>,
    work: Work<'_>,
) -> Result<(Vec<i64>, Vec<Centroid>), Cancelled> {
    let ids = rows.shared_track_ids();
    let which: Vec<usize> = (0..rows.size()).collect();
    let mut sums = Sums::new(groups, rows.dim());
    let mut hashes = Vec::with_capacity(which.len());
    each_row(
        rows,
        work,
        &which,
        |_, row| row_hash(row),
        |i, row, hash| {
            hashes.push(hash);
            if let Some(&g) = groups.group_of.get(ids[i].as_str()) {
                sums.add(g, row);
            }
        },
    )?;
    Ok((hashes, sums.centroids()))
}

/// Each group's running sum of rows.
struct Sums {
    sums: Vec<Centroid>,
    dim: usize,
}

impl Sums {
    fn new(groups: &WorldGroups<'_>, dim: usize) -> Sums {
        Sums {
            sums: vec![None; groups.sizes.len()],
            dim,
        }
    }

    fn add(&mut self, group: usize, row: &[f32]) {
        add_assign(
            self.sums[group].get_or_insert_with(|| vec![0.0; self.dim]),
            row,
        );
    }

    fn centroids(mut self) -> Vec<Centroid> {
        for acc in self.sums.iter_mut().flatten() {
            let mut norm = 0.0f32;
            for v in acc.iter() {
                norm += v * v;
            }
            norm = norm.sqrt();
            if norm > 0.0 {
                for v in acc.iter_mut() {
                    *v /= norm;
                }
            }
        }
        self.sums
    }
}

/// One pass over the rows `which`: `of(row, values)` on any thread, then `take(row, values, _)`
/// with its answer on the calling one, in the order of `which`.
fn each_row<T: Send + Default>(
    rows: &mut LibraryVectorRows<'_>,
    work: Work<'_>,
    which: &[usize],
    of: impl Fn(usize, &[f32]) -> T + Sync,
    mut take: impl FnMut(usize, &[f32], T),
) -> Result<(), Cancelled> {
    let dim = rows.dim();
    let Some(read) = rows.shared() else {
        // Rows that can only be read in turn.
        let mut row = vec![0.0f32; dim];
        for (k, &i) in which.iter().enumerate() {
            if k % CHUNK_ROWS == 0 {
                work.check()?;
            }
            rows.read(i, &mut row);
            let value = of(i, &row);
            take(i, &row, value);
        }
        return Ok(());
    };
    const LOT: usize = 16;
    let mut values = vec![0.0f32; CHUNK_ROWS.min(which.len()) * dim];
    for which in which.chunks(CHUNK_ROWS) {
        let mut answers: Vec<T> = which.iter().map(|_| T::default()).collect();
        let lots: Vec<Mutex<(&mut [f32], &mut [T])>> = values
            .chunks_mut(LOT * dim)
            .zip(answers.chunks_mut(LOT))
            .map(Mutex::new)
            .collect();
        work.rows(which.len(), LOT, 1, |lot| {
            let (values, answers) = &mut *own(&lots[lot.start / LOT]);
            for ((&i, row), answer) in which[lot]
                .iter()
                .zip(values.chunks_exact_mut(dim))
                .zip(answers.iter_mut())
            {
                read(i, row);
                *answer = of(i, row);
            }
        })?;
        drop(lots);
        for ((&i, row), answer) in which.iter().zip(values.chunks_exact(dim)).zip(answers) {
            take(i, row, answer);
        }
    }
    Ok(())
}

/// Unit centroids side by side, to measure one row against all of them.
struct Directions {
    groups: Vec<f32>,
    count: usize,
}

impl Directions {
    fn of<'c>(centroids: impl Iterator<Item = &'c [f32]>) -> Directions {
        let centroids: Vec<&[f32]> = centroids.collect();
        let dim = centroids.first().map_or(0, |c| c.len());
        Directions {
            groups: transpose_anchors(&centroids.concat(), dim),
            count: centroids.len(),
        }
    }

    /// The first centroid with the largest [`cosine`] to `row` among those `has` keeps, and that
    /// cosine; `(None, -2)` when none is above -2.
    fn nearest(&self, row: &[f32], has: impl Fn(usize) -> bool) -> (Option<usize>, f32) {
        let (mut best, mut best_cos) = (None, -2.0f32);
        let nn = squares(row);
        for (g, group) in self.groups.chunks_exact(LANES * row.len()).enumerate() {
            for (l, dot) in anchor_dots_1(row, group, row.len()).into_iter().enumerate() {
                let k = g * LANES + l;
                let cos = over_length(dot, nn);
                if k < self.count && has(k) && cos > best_cos {
                    best_cos = cos;
                    best = Some(k);
                }
            }
        }
        (best, best_cos)
    }
}

/// `cosine`: of a row and a unit centroid; -2 for a zero row.
pub fn cosine(row: &[f32], unit_centroid: &[f32]) -> f32 {
    let mut dot = 0.0f32;
    let mut nn = 0.0f32;
    for (&v, &c) in row.iter().zip(&unit_centroid[..row.len()]) {
        dot += v * c;
        nn += v * v;
    }
    over_length(dot, nn)
}

fn squares(row: &[f32]) -> f32 {
    let mut nn = 0.0f32;
    for &v in row {
        nn += v * v;
    }
    nn
}

/// A dot over the length of its row, whose squares add up to `nn`.
fn over_length(dot: f32, nn: f32) -> f32 {
    if nn > 0.0 {
        dot / nn.sqrt()
    } else {
        -2.0
    }
}

/// `RegionIdentitySnapshot`: the regions, and per track of the library they were last brought up
/// to date with: its row hash, its tag hash, and whether its vector (`pending`) or only its tags
/// (`tag_pending`) changed since the last rediscovery.
#[derive(Clone, Debug, PartialEq)]
pub struct RegionIdentitySnapshot {
    /// `inputVersion`: the caller's version of the inputs.
    pub input_version: String,
    /// `ids`.
    pub ids: Vec<String>,
    /// `hashes`.
    pub hashes: Vec<i64>,
    /// `pending`.
    pub pending: Vec<bool>,
    /// `regions`.
    pub regions: Vec<IdentityRegion>,
    /// `nextId`: the next new region's id.
    pub next_id: i32,
    /// `context`: the caller's non-vector inputs.
    pub context: String,
    /// `tagHashes`.
    pub tag_hashes: Vec<i64>,
    /// `tagPending`.
    pub tag_pending: Vec<bool>,
}

impl RegionIdentitySnapshot {
    /// The Kotlin constructor with its defaults (`nextId` from the regions, empty context, zero tag
    /// hashes, nothing tag-pending).
    pub fn new(
        input_version: String,
        ids: Vec<String>,
        hashes: Vec<i64>,
        pending: Vec<bool>,
        regions: Vec<IdentityRegion>,
    ) -> RegionIdentitySnapshot {
        let n = ids.len();
        let next = next_id(&regions);
        RegionIdentitySnapshot {
            input_version,
            ids,
            hashes,
            pending,
            regions,
            next_id: next,
            context: String::new(),
            tag_hashes: vec![0; n],
            tag_pending: vec![false; n],
        }
        .checked()
    }

    /// The Kotlin `init` check.
    ///
    /// # Panics
    /// Unless there is one hash, tag hash and pending flag per track.
    pub fn checked(self) -> RegionIdentitySnapshot {
        let n = self.ids.len();
        assert!(
            self.hashes.len() == n
                && self.pending.len() == n
                && self.tag_hashes.len() == n
                && self.tag_pending.len() == n,
            "One hash, tag hash and pending flag per track"
        );
        self
    }

    /// `pendingCount`: tracks that owe the rebuild.
    pub fn pending_count(&self) -> usize {
        (0..self.ids.len())
            .filter(|&i| self.pending[i] || self.tag_pending[i])
            .count()
    }
}

const MAGIC: i32 = 0x494A4C52;
const FORMAT: i32 = 3;
const MAX_STRING: i32 = 1 << 20;

/// `RegionIdentityCodec.encode`.
///
/// # Panics
/// When the centroids are not all of one width.
pub fn encode(snapshot: &RegionIdentitySnapshot) -> Vec<u8> {
    let mut out: Vec<u8> = Vec::with_capacity(1 << 16);
    let int = |out: &mut Vec<u8>, v: i32| out.extend_from_slice(&v.to_le_bytes());
    let long = |out: &mut Vec<u8>, v: i64| out.extend_from_slice(&v.to_le_bytes());
    let string = |out: &mut Vec<u8>, v: &str| {
        out.extend_from_slice(&(v.len() as i32).to_le_bytes());
        out.extend_from_slice(v.as_bytes());
    };
    int(&mut out, MAGIC);
    int(&mut out, FORMAT);
    string(&mut out, &snapshot.input_version);
    int(&mut out, snapshot.next_id);
    string(&mut out, &snapshot.context);
    int(&mut out, snapshot.ids.len() as i32);
    let mut index: HashMap<&str, usize> = HashMap::with_capacity(snapshot.ids.len() * 2);
    for (i, id) in snapshot.ids.iter().enumerate() {
        string(&mut out, id);
        long(&mut out, snapshot.hashes[i]);
        long(&mut out, snapshot.tag_hashes[i]);
        out.push(u8::from(snapshot.pending[i]) | (u8::from(snapshot.tag_pending[i]) << 1));
        index.insert(id, i);
    }
    int(&mut out, snapshot.regions.len() as i32);
    let dim = snapshot.regions.first().map_or(0, |r| r.centroid.len());
    int(&mut out, dim as i32);
    for r in &snapshot.regions {
        assert!(r.centroid.len() == dim, "Centroids of one width");
        int(&mut out, r.id);
        int(&mut out, r.colour);
        int(&mut out, r.floor.to_bits() as i32);
        for v in &r.centroid {
            int(&mut out, v.to_bits() as i32);
        }
        let w = &r.world;
        string(&mut out, &w.name);
        string(&mut out, w.name_source.name());
        string(&mut out, w.content.name());
        string(&mut out, w.semantic_title.map_or("", |t| t.name()));
        int(&mut out, w.blend_families.len() as i32);
        for f in &w.blend_families {
            string(&mut out, f);
        }
        let members: Vec<usize> = w
            .tracks
            .iter()
            .filter_map(|t| index.get(t.id.as_str()).copied())
            .collect();
        int(&mut out, members.len() as i32);
        for m in members {
            int(&mut out, m as i32);
        }
    }
    let checksum = fnv(&out);
    long(&mut out, checksum);
    out
}

/// `RegionIdentityCodec.decode`: `None` on any mismatch; a member `descriptor_of` does not know
/// keeps a bare descriptor.
pub fn decode(
    bytes: &[u8],
    descriptor_of: &dyn Fn(&str) -> Option<TrackDescriptor>,
) -> Option<RegionIdentitySnapshot> {
    if bytes.len() < 16 {
        return None;
    }
    let body = bytes.len() - 8;
    let stored = Reader { bytes, at: body }.long()?;
    if stored != fnv(&bytes[..body]) {
        return None;
    }
    let mut r = Reader { bytes, at: 0 };
    if r.int()? != MAGIC || r.int()? != FORMAT {
        return None;
    }
    let input_version = r.string()?;
    let next = r.int()?;
    let context = r.string()?;
    let n = r.count(body)?;
    let mut ids = Vec::with_capacity(n);
    let (mut hashes, mut tags) = (Vec::with_capacity(n), Vec::with_capacity(n));
    let (mut pending, mut tag_pending) = (Vec::with_capacity(n), Vec::with_capacity(n));
    for _ in 0..n {
        ids.push(r.string()?);
        hashes.push(r.long()?);
        tags.push(r.long()?);
        let flags = r.byte()?;
        pending.push(flags & 1 != 0);
        tag_pending.push(flags & 2 != 0);
    }
    let count = r.count(body)?;
    let dim = r.count(body)?;
    let mut regions = Vec::with_capacity(count.min(1 << 16));
    for _ in 0..count {
        let id = r.int()?;
        let colour = r.int()?;
        let floor = f32::from_bits(r.int()? as u32);
        let mut centroid = Vec::with_capacity(dim.min(1 << 16));
        for _ in 0..dim {
            centroid.push(f32::from_bits(r.int()? as u32));
        }
        let name = r.string()?;
        let name_source = LibraryWorldNameSource::from_name(&r.string()?)?;
        let content = LibraryWorldContent::from_name(&r.string()?)?;
        let semantic = r.string()?;
        let semantic_title = if semantic.is_empty() {
            None
        } else {
            Some(LibraryWorldSemanticTitle::from_name(&semantic)?)
        };
        // mapTo(LinkedHashSet): repeats once, first position.
        let family_count = r.int()?;
        let mut families: Vec<String> = Vec::new();
        for _ in 0..family_count.max(0) {
            let f = r.string()?;
            if !families.contains(&f) {
                families.push(f);
            }
        }
        let member_count = r.int()?;
        let mut tracks = Vec::new();
        for _ in 0..member_count.max(0) {
            let m = r.int()?;
            if m < 0 || m as usize >= n {
                return None;
            }
            let id = &ids[m as usize];
            tracks.push(descriptor_of(id).unwrap_or_else(|| TrackDescriptor::new(id.clone())));
        }
        if tracks.is_empty() {
            return None;
        }
        regions.push(IdentityRegion {
            id,
            colour,
            world: LibraryWorld {
                name,
                tracks,
                name_source,
                content,
                semantic_title,
                blend_families: families,
            },
            centroid,
            floor,
        });
    }
    if r.at != body {
        return None;
    }
    let next = next.max(next_id(&regions));
    Some(RegionIdentitySnapshot {
        input_version,
        ids,
        hashes,
        pending,
        regions,
        next_id: next,
        context,
        tag_hashes: tags,
        tag_pending,
    })
}

/// FNV-1a 64 over bytes (the codec's checksum).
fn fnv(bytes: &[u8]) -> i64 {
    let mut h: i64 = -0x340d631b7bdddcdb;
    for &b in bytes {
        h = (h ^ i64::from(b)).wrapping_mul(0x100000001b3);
    }
    h
}

/// The codec's `Reader`: every read bounds-checked (the Kotlin's exceptions are `None`).
struct Reader<'a> {
    bytes: &'a [u8],
    at: usize,
}

impl Reader<'_> {
    fn take(&mut self, n: usize) -> Option<&[u8]> {
        let end = self.at.checked_add(n)?;
        let out = self.bytes.get(self.at..end)?;
        self.at = end;
        Some(out)
    }

    fn byte(&mut self) -> Option<u8> {
        Some(self.take(1)?[0])
    }

    fn int(&mut self) -> Option<i32> {
        Some(i32::from_le_bytes(self.take(4)?.try_into().ok()?))
    }

    fn long(&mut self) -> Option<i64> {
        Some(i64::from_le_bytes(self.take(8)?.try_into().ok()?))
    }

    /// `require(x in 0..body)`.
    fn count(&mut self, body: usize) -> Option<usize> {
        let v = self.int()?;
        (v >= 0 && v as usize <= body).then_some(v as usize)
    }

    /// `decodeToString`: malformed UTF-8 becomes U+FFFD, as on the JVM.
    fn string(&mut self) -> Option<String> {
        let len = self.int()?;
        if !(0..=MAX_STRING).contains(&len) {
            return None;
        }
        Some(String::from_utf8_lossy(self.take(len as usize)?).into_owned())
    }
}

/// `FileRegionIdentityStore.FILE_NAME`.
pub const FILE_NAME: &str = "map_region_identity.bin";
const MAX_BYTES: u64 = 64 * 1024 * 1024;

/// `FileRegionIdentityStore`: the snapshot's bytes in one file, written to a temporary file,
/// synced, then renamed over it.
#[derive(Clone, Debug)]
pub struct FileRegionIdentityStore {
    directory: PathBuf,
    file_name: String,
}

impl FileRegionIdentityStore {
    /// A store of [`FILE_NAME`] in `directory`.
    pub fn new(directory: impl Into<PathBuf>) -> FileRegionIdentityStore {
        FileRegionIdentityStore {
            directory: directory.into(),
            file_name: FILE_NAME.to_string(),
        }
    }

    fn file(&self) -> PathBuf {
        self.directory.join(&self.file_name)
    }

    fn temp(&self) -> PathBuf {
        self.directory.join(format!("{}.tmp", self.file_name))
    }

    /// `load`: the bytes, or `None` when the file is missing, too large or unreadable.
    pub fn load(&self) -> Option<Vec<u8>> {
        let target = self.file();
        let meta = fs::metadata(&target).ok()?;
        if !meta.is_file() || meta.len() > MAX_BYTES {
            return None;
        }
        fs::read(&target).ok()
    }

    /// `save`: atomically replaces the file.
    pub fn save(&self, bytes: &[u8]) -> std::io::Result<()> {
        fs::create_dir_all(&self.directory)?;
        let staging = self.temp();
        let written = (|| {
            let mut file = fs::File::create(&staging)?;
            file.write_all(bytes)?;
            lj_core::atomic_file::sync(&file)?;
            drop(file);
            fs::rename(&staging, self.file())
        })();
        // Half a file would keep the room it took on a disk that has none.
        if written.is_err() {
            let _ = fs::remove_file(&staging);
        }
        written
    }

    /// `clear`.
    pub fn clear(&self) {
        let _ = fs::remove_file(self.file());
        let _ = fs::remove_file(self.temp());
    }

    /// The directory the store writes to.
    pub fn directory(&self) -> &Path {
        &self.directory
    }
}

/// The default minimum region size of [`rediscover`].
pub const MIN_REGION_SIZE: usize = MIN_CLUSTER_SIZE;

#[cfg(test)]
#[path = "region_identity_tests.rs"]
mod tests;
