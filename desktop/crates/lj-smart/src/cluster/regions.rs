// Copyright (c) 2026 LatentJam Project
// SPDX-License-Identifier: Apache-2.0

//! The library's regions as the app refreshes them: `LibraryRegionsService.kt`,
//! `RegionIdentityKeeper.kt`, `RegionIdentityFlag` (`MapRefreshFlag.kt`) and the Map's
//! `mapFallbackRegions` / `mapFallbackShouldApply` (`MapTab.kt`), all in `composeApp/.../app`.
//!
//! Pure and synchronous: [`refresh`] runs on whatever thread calls it (never the UI thread; it
//! clusters the whole library, on more threads when the caller's [`Work`] allows them) and polls its
//! `is_active` between chunks. The app's state holder, its
//! memory gate and its "same inputs, skip" cache stay with the caller; what the keeper held in
//! memory and on disk is passed in ([`RegionsInput::previous_identity`]) and handed back
//! ([`RegionsOutput::identity`]) for the caller to keep ([`FileRegionIdentityStore`]).
//!
//! [`FileRegionIdentityStore`]: super::region_identity::FileRegionIdentityStore

use std::collections::{HashMap, HashSet};

use lj_map::kt::library_vector_fusion::{LibraryVectorSource, LibraryVectorSpace};
use lj_map::kt::library_vector_rows::LibraryVectorRows;

use super::library_worlds::{
    self, LibraryWorld, LibraryWorldNameSource, SemanticsById, GROUP_NAME_CONTAINMENT,
};
use super::region_identity::{self as identity, RegionIdentitySnapshot, WorldGroups, DELTA};
use super::track_clustering::{Cancelled, MIN_CLUSTER_SIZE};
use super::work::Work;
use super::world_naming_groups::WorldNamingGroups;
use super::{average_linkage, map_memory_budget};
use crate::kt::strings::trim;
use crate::TrackDescriptor;

/// `LibraryLayout.VERSION`: the Map layout's identity, part of the identity snapshot's version.
pub const LAYOUT_CACHE_VERSION: &str = "tsne-p20-pca50-v2";

/// `LibraryLayoutRefresh.MAX_SHARE`: above this share of changed tracks a join gives way to a
/// rediscovery.
pub const MAX_CHANGED_SHARE: f64 = 0.25;

/// `MapRefreshFlag.DEFAULT`: the Map refresh (and so region identity) is on by default.
pub const MAP_REFRESH_DEFAULT: bool = true;

/// `RegionIdentityFlag.enabled(refreshEnabled, switchedOff)`: identity follows the refresh switch
/// and can be switched off alone.
pub fn region_identity_enabled(refresh_enabled: bool, switched_off: bool) -> bool {
    refresh_enabled && !switched_off
}

/// `MapRefreshFlag.inputVersion(source, dim)` with the default layout version.
pub fn input_version(source: LibraryVectorSource, dim: usize) -> String {
    format!("{LAYOUT_CACHE_VERSION}|{}|{dim}|refresh-v2", source.name())
}

/// `PlaylistPresentationIdentity`: the playlist fields that can change a region's name.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PlaylistIdentity {
    /// `id`.
    pub id: String,
    /// `name`.
    pub name: String,
    /// `trackIds`, in playlist order.
    pub track_ids: Vec<String>,
}

/// What the playlists are called, as a region is named after one
/// ([`library_worlds::named_after_naming_groups`] trims them): for [`RegionsInput::playlist_names`].
pub fn playlist_names(playlists: &[PlaylistIdentity]) -> HashSet<String> {
    playlists
        .iter()
        .map(|p| trim(&p.name).to_string())
        .collect()
}

/// FNV-1a 64 over UTF-16 code units, as the keeper hashes a Kotlin string; written piece by
/// piece, so the text itself is never put together.
struct FnvUtf16(i64);

impl FnvUtf16 {
    fn new() -> FnvUtf16 {
        FnvUtf16(-0x340d631b7bdddcdb)
    }
}

impl std::fmt::Write for FnvUtf16 {
    fn write_str(&mut self, text: &str) -> std::fmt::Result {
        for c in text.encode_utf16() {
            self.0 = (self.0 ^ i64::from(c)).wrapping_mul(0x100000001b3);
        }
        Ok(())
    }
}

fn fnv_utf16(text: &str) -> i64 {
    let mut h = FnvUtf16::new();
    let _ = std::fmt::Write::write_str(&mut h, text);
    h.0
}

/// A Kotlin `List<String>.toString()`: `[a, b]`.
fn kotlin_list(items: &[String]) -> String {
    format!("[{}]", items.join(", "))
}

/// A Kotlin nullable in a string template.
struct KotlinOpt<'a, T>(&'a Option<T>);

impl<T: std::fmt::Display> std::fmt::Display for KotlinOpt<'_, T> {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self.0 {
            Some(value) => value.fmt(f),
            None => f.write_str("null"),
        }
    }
}

/// `RegionIdentityKeeper.context`: the discovery's non-vector inputs as a short stable string
/// (FNV-1a 64 of their Kotlin text, in hex).
pub fn identity_context(
    playlists: &[PlaylistIdentity],
    include_novelty_mixes: bool,
    metadata_ready: bool,
    audio_ready: bool,
) -> String {
    let list: Vec<String> = playlists
        .iter()
        .map(|p| {
            format!(
                "PlaylistPresentationIdentity(id={}, name={}, trackIds={})",
                p.id,
                p.name,
                kotlin_list(&p.track_ids)
            )
        })
        .collect();
    let text = format!(
        "{}|{include_novelty_mixes}|{metadata_ready}|{audio_ready}",
        kotlin_list(&list)
    );
    format!("{:x}", fnv_utf16(&text) as u64)
}

/// `WorldTrackIdentity.toString()` (`worldIdentity()`): the tags discovery reads.
fn write_world_identity(out: &mut impl std::fmt::Write, t: &TrackDescriptor) -> std::fmt::Result {
    write!(
        out,
        "WorldTrackIdentity(id=TrackId(value={}), title={}, artist={}, album={}, genre={}, \
         year={}, originalYear={}, albumArtist={}, artists=[",
        t.id,
        KotlinOpt(&t.title),
        KotlinOpt(&t.artist),
        KotlinOpt(&t.album),
        KotlinOpt(&t.genre),
        KotlinOpt(&t.year),
        KotlinOpt(&t.original_year),
        KotlinOpt(&t.album_artist),
    )?;
    for (i, artist) in t.artists.iter().enumerate() {
        out.write_str(if i > 0 { ", " } else { "" })?;
        out.write_str(artist)?;
    }
    out.write_str("])")
}

/// `RegionIdentityKeeper.tagHashes`: per track, FNV-1a 64 of its world identity ("null" for a
/// track the library does not hold).
fn tag_hashes(
    ids: &[String],
    descriptor_of: &HashMap<&str, &TrackDescriptor>,
    work: Work<'_>,
) -> Result<Vec<i64>, Cancelled> {
    let mut out = vec![0i64; ids.len()];
    work.fill(&mut out, 1, 256, 0, |first, out| {
        for (id, out) in ids[first..].iter().zip(out) {
            *out = descriptor_of
                .get(id.as_str())
                .map_or_else(|| fnv_utf16("null"), |t| track_tag_hash(t));
        }
    })?;
    Ok(out)
}

/// One track's tag hash as the keeper stores it: FNV-1a 64 of its `worldIdentity()` text.
pub fn track_tag_hash(track: &TrackDescriptor) -> i64 {
    let mut h = FnvUtf16::new();
    let _ = write_world_identity(&mut h, track);
    h.0
}

/// `associateBy { it.id }`: the last track of a repeated id.
fn descriptor_map(library: &[TrackDescriptor]) -> HashMap<&str, &TrackDescriptor> {
    library.iter().map(|t| (t.id.as_str(), t)).collect()
}

/// Decodes stored identity bytes against today's library (members carry today's tags);
/// `None` for anything corrupt, short or of another format.
pub fn decode_identity(
    bytes: &[u8],
    library: &[TrackDescriptor],
) -> Option<RegionIdentitySnapshot> {
    let by_id = descriptor_map(library);
    identity::decode(bytes, &|id| by_id.get(id).map(|t| (*t).clone()))
}

/// `RegionIdentityKeeper.worlds`: in id order; members carry today's tags.
fn identity_worlds(
    regions: &[identity::IdentityRegion],
    descriptor_of: &HashMap<&str, &TrackDescriptor>,
) -> Vec<LibraryWorld> {
    let mut sorted: Vec<&identity::IdentityRegion> = regions.iter().collect();
    sorted.sort_by_key(|r| r.id);
    sorted
        .into_iter()
        .map(|r| {
            let today = |t: &TrackDescriptor| {
                (*descriptor_of.get(t.id.as_str()).copied().unwrap_or(t)).clone()
            };
            identity::showing(&r.world, r.world.tracks.iter().map(today).collect())
        })
        .collect()
}

/// What a join or rediscovery hands back: the worlds, the snapshot to keep, and whether tracks
/// still owe the deferred rebuild (`MapRebuild.requested`).
struct Kept {
    worlds: Vec<LibraryWorld>,
    snapshot: RegionIdentitySnapshot,
    rebuild_wanted: bool,
}

/// The rows read for the identity, and their hashes once taken.
struct Rows<'r> {
    rows: LibraryVectorRows<'r>,
    hashes: Option<Vec<i64>>,
}

/// `RegionIdentityKeeper.join`: `None` when the regions must be rediscovered (no valid snapshot,
/// other inputs, or more than [`MAX_CHANGED_SHARE`] of the library changed).
fn keeper_join(
    library: &[TrackDescriptor],
    held: &mut Rows<'_>,
    source: LibraryVectorSource,
    context: &str,
    previous: &RegionIdentitySnapshot,
    work: Work<'_>,
) -> Result<Option<Kept>, Cancelled> {
    let rows = &mut held.rows;
    if rows.source() != source {
        return Ok(None);
    }
    let version = input_version(rows.source(), rows.dim());
    let descriptor_of = descriptor_map(library);
    if previous.input_version != version || previous.context != context {
        return Ok(None);
    }
    let hashes = &*held.hashes.insert(identity::hashes(rows, work)?);
    let ids: Vec<String> = rows.track_ids().to_vec();
    let tags = tag_hashes(&ids, &descriptor_of, work)?;
    let before: HashMap<&str, usize> = previous
        .ids
        .iter()
        .enumerate()
        .map(|(i, id)| (id.as_str(), i))
        .collect();
    let present: HashSet<String> = ids.iter().cloned().collect();
    let mut changed = Vec::new();
    let mut pending = vec![false; ids.len()];
    let mut tag_pending = vec![false; ids.len()];
    for (i, id) in ids.iter().enumerate() {
        match before.get(id.as_str()) {
            Some(&at) if previous.hashes[at] == hashes[i] => {
                pending[i] = previous.pending[at];
                tag_pending[i] = previous.tag_pending[at] || previous.tag_hashes[at] != tags[i];
            }
            _ => {
                // A new vector rejoins; a tag edit alone keeps the track where it is.
                changed.push(
                    descriptor_of
                        .get(id.as_str())
                        .map_or_else(|| TrackDescriptor::new(id.clone()), |t| (*t).clone()),
                );
                pending[i] = true;
            }
        }
    }
    let removed = previous
        .ids
        .iter()
        .filter(|id| !present.contains(*id))
        .count();
    if (changed.len() + removed) as f64 > MAX_CHANGED_SHARE * ids.len() as f64 {
        return Ok(None);
    }
    let regions = if changed.is_empty() && removed == 0 {
        previous.regions.clone()
    } else {
        identity::join(&previous.regions, &changed, &present, rows, work)?
    };
    let next_id = previous.next_id.max(identity::next_id(&regions));
    let worlds = identity_worlds(&regions, &descriptor_of);
    let snapshot = RegionIdentitySnapshot {
        input_version: version,
        ids,
        hashes: hashes.clone(),
        pending,
        regions,
        next_id,
        context: context.to_string(),
        tag_hashes: tags,
        tag_pending,
    }
    .checked();
    let rebuild_wanted = snapshot.pending_count() > 0;
    Ok(Some(Kept {
        worlds,
        snapshot,
        rebuild_wanted,
    }))
}

/// `RegionIdentityKeeper.rediscover`: `named` matched to the previous regions when a snapshot of
/// the same input version exists, fresh identities otherwise; nothing is pending afterwards.
#[allow(clippy::too_many_arguments)]
fn keeper_rediscover(
    library: &[TrackDescriptor],
    held: Rows<'_>,
    source: LibraryVectorSource,
    named: &[LibraryWorld],
    context: &str,
    previous: Option<&RegionIdentitySnapshot>,
    playlist_names: Option<&HashSet<String>>,
    work: Work<'_>,
) -> Result<Option<Kept>, Cancelled> {
    let Rows { mut rows, hashes } = held;
    let rows = &mut rows;
    if rows.source() != source {
        return Ok(None);
    }
    let version = input_version(rows.source(), rows.dim());
    let descriptor_of = descriptor_map(library);
    let previous = previous.filter(|p| p.input_version == version);
    let groups = WorldGroups::of(named);
    let (hashes, centroids) = match hashes {
        Some(hashes) => (hashes, identity::centroids(&groups, rows, work)?),
        None => identity::hashes_and_centroids(&groups, rows, work)?,
    };
    let ids: Vec<String> = rows.track_ids().to_vec();
    let tags = tag_hashes(&ids, &descriptor_of, work)?;
    let regions = match previous {
        None => identity::initial_around(named, centroids, rows, work)?,
        Some(previous) => {
            let at: HashMap<&str, usize> = previous
                .ids
                .iter()
                .enumerate()
                .map(|(i, id)| (id.as_str(), i))
                .collect();
            let mut settled = HashSet::new();
            for (i, id) in ids.iter().enumerate() {
                let Some(&j) = at.get(id.as_str()) else {
                    continue;
                };
                // Same vector and not changed since the last rediscovery: settled.
                if previous.hashes[j] == hashes[i] && !previous.pending[j] {
                    settled.insert(id.clone());
                }
            }
            identity::rediscover_around(
                &previous.regions,
                named,
                &centroids,
                &settled,
                rows,
                DELTA,
                MIN_CLUSTER_SIZE,
                work,
                Some(previous.next_id),
                playlist_names,
            )?
        }
    };
    let next_id = previous
        .map_or(0, |p| p.next_id)
        .max(identity::next_id(&regions));
    let n = ids.len();
    let worlds = identity_worlds(&regions, &descriptor_of);
    let snapshot = RegionIdentitySnapshot {
        input_version: version,
        ids,
        hashes,
        pending: vec![false; n],
        regions,
        next_id,
        context: context.to_string(),
        tag_hashes: tags,
        tag_pending: vec![false; n],
    };
    Ok(Some(Kept {
        worlds,
        snapshot,
        rebuild_wanted: false,
    }))
}

/// Which clustering a discovery used (the app logs it for its device checks).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum DiscoveryPath {
    /// Average linkage: the library fits [`average_linkage::MAX_LIBRARY_TRACKS`] and the budget.
    AverageLinkage,
    /// Spherical k-means: the fallback for a large library or a tight budget.
    KMeans,
}

/// How [`refresh`] produced its worlds.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum RegionsOutcome {
    /// The stored regions took the changed tracks in; no discovery ran.
    Joined,
    /// A discovery ran (and, with identity on, was matched to the stored regions).
    Discovered(DiscoveryPath),
}

/// What [`refresh`] reads. The caller builds `space` with
/// [`library_vector_fusion::build`](lj_map::kt::library_vector_fusion::build) over `library`'s ids
/// (the engine's `libraryMixFeatures`); `rows` re-reads the same population for identity (the
/// engine's `libraryMixRows`), or `None` when it cannot.
pub struct RegionsInput<'a> {
    /// The loaded library, in library order.
    pub library: &'a [TrackDescriptor],
    /// The fused space discovery clusters (consumed).
    pub space: LibraryVectorSpace,
    /// The semantic head's output per track; empty when no semantics source exists.
    pub semantics: &'a SemanticsById,
    /// The listener's playlists, in their order (names a region; part of the identity context).
    pub playlists: &'a [PlaylistIdentity],
    /// What all the playlists there are are called ([`playlist_names`]): a region named after one
    /// that is not among them loses the name. `None` where they could not all be read: no region
    /// loses its name for that.
    pub playlist_names: Option<&'a HashSet<String>>,
    /// The library's albums as `LibraryCatalog.build(library).albums` lists them: title and
    /// member ids in album order.
    pub albums: &'a [(Option<String>, Vec<String>)],
    /// The listener's novelty-mix preference (part of the identity context).
    pub include_novelty_mixes: bool,
    /// Readiness tiers (part of the identity context).
    pub metadata_ready: bool,
    /// See `metadata_ready`.
    pub audio_ready: bool,
    /// Bytes discovery may use (`availableMapWorkBytes`); `i64::MAX` for no limit.
    pub work_budget_bytes: i64,
    /// `RegionIdentityFlag.enabled && audioReady && !audioIndexUnreadable`.
    pub identity_enabled: bool,
    /// The last snapshot (in memory, or [`decode_identity`] of the stored bytes).
    pub previous_identity: Option<RegionIdentitySnapshot>,
    /// A full rebuild: no join, always a fresh discovery.
    pub rebuild: bool,
}

/// What [`refresh`] produced.
#[derive(Debug)]
pub struct RegionsOutput {
    /// The named worlds, ready for For You and the Map.
    pub worlds: Vec<LibraryWorld>,
    /// How they were produced.
    pub outcome: RegionsOutcome,
    /// The snapshot to keep and store ([`identity::encode`]); `None` when identity was off or
    /// its rows were unavailable (keep the previous one then).
    pub identity: Option<RegionIdentitySnapshot>,
    /// Tracks changed since the last rediscovery: the caller should schedule a rebuild.
    pub rebuild_wanted: bool,
}

/// `LibraryRegionsService.refresh`, without the app's caches: joins the stored regions when
/// identity is on and little changed, else discovers, names the worlds after playlists and
/// albums ([`WorldNamingGroups`]) and, with identity on, matches them to the stored regions.
///
/// `rows` is asked once at most when it answers, and only when the identity needs it; what it
/// gives must stay as it is until the refresh ends.
pub fn refresh<'r, 'w>(
    input: RegionsInput<'_>,
    rows: &mut dyn FnMut() -> Option<LibraryVectorRows<'r>>,
    work: impl Into<Work<'w>>,
) -> Result<RegionsOutput, Cancelled> {
    let work = work.into();
    let RegionsInput {
        library,
        mut space,
        semantics,
        playlists,
        playlist_names,
        albums,
        include_novelty_mixes,
        metadata_ready,
        audio_ready,
        work_budget_bytes,
        identity_enabled,
        previous_identity,
        rebuild,
    } = input;
    let source = space.source();
    let context = identity_context(
        playlists,
        include_novelty_mixes,
        metadata_ready,
        audio_ready,
    );
    let mut held = None;
    let mut rows = || rows().map(|rows| Rows { rows, hashes: None });
    // A snapshot of other inputs cannot be joined, whatever the rows are. Nor can one with the name
    // of a playlist that is gone: it may have been made while the playlists could not be read.
    let joinable = previous_identity.as_ref().filter(|p| {
        identity_enabled
            && !rebuild
            && p.context == context
            && p.input_version == input_version(source, space.dim())
            && !identity::any_playlist_gone(&p.regions, playlist_names)
    });
    if let Some(previous) = joinable {
        held = rows();
        if let Some(held) = &mut held {
            if let Some(kept) = keeper_join(library, held, source, &context, previous, work)? {
                return Ok(RegionsOutput {
                    worlds: kept.worlds,
                    outcome: RegionsOutcome::Joined,
                    identity: Some(kept.snapshot),
                    rebuild_wanted: kept.rebuild_wanted,
                });
            }
        }
    }
    let path = if space.size() <= average_linkage::MAX_LIBRARY_TRACKS
        && map_memory_budget::region_work_bytes(space.size(), space.dim()) <= work_budget_bytes
    {
        DiscoveryPath::AverageLinkage
    } else {
        DiscoveryPath::KMeans
    };
    let discovered =
        library_worlds::discover(library, &mut space, semantics, work, work_budget_bytes)?;
    drop(space);
    // Counted over the tracks that exist and over real albums only.
    let ids: HashSet<String> = library.iter().map(|t| t.id.clone()).collect();
    let playlist_groups: Vec<(String, Vec<String>)> = playlists
        .iter()
        .map(|p| (p.name.clone(), p.track_ids.clone()))
        .collect();
    let by_id = descriptor_map(library);
    let album_groups: Vec<(Option<String>, Vec<&TrackDescriptor>)> = albums
        .iter()
        .map(|(title, members)| {
            (
                title.clone(),
                members
                    .iter()
                    .filter_map(|id| by_id.get(id.as_str()).copied())
                    .collect(),
            )
        })
        .collect();
    let naming = WorldNamingGroups::of(&ids, &playlist_groups, &album_groups);
    let named =
        library_worlds::named_after_naming_groups(discovered, &naming, GROUP_NAME_CONTAINMENT);
    let outcome = RegionsOutcome::Discovered(path);
    if identity_enabled {
        if let Some(held) = held.or_else(&mut rows) {
            if let Some(kept) = keeper_rediscover(
                library,
                held,
                source,
                &named,
                &context,
                previous_identity.as_ref(),
                playlist_names,
                work,
            )? {
                return Ok(RegionsOutput {
                    worlds: kept.worlds,
                    outcome,
                    identity: Some(kept.snapshot),
                    rebuild_wanted: kept.rebuild_wanted,
                });
            }
        }
    }
    Ok(RegionsOutput {
        worlds: named,
        outcome,
        identity: None,
        rebuild_wanted: false,
    })
}

/// `mapFallbackShouldApply`: the Map may use [`map_fallback_regions`] only once discovery has
/// reported on exactly this library and found nothing.
pub fn map_fallback_should_apply(
    worlds: &[LibraryWorld],
    world_library_ids: &[String],
    loaded_ids: &[String],
) -> bool {
    worlds.is_empty() && world_library_ids == loaded_ids
}

/// `mapFallbackRegions`: one generic "Discovery mix" region over every laid-out track the
/// library holds; nothing when they share none.
pub fn map_fallback_regions(
    library: &[TrackDescriptor],
    laid_out_ids: &[String],
) -> Vec<LibraryWorld> {
    let by_id = descriptor_map(library);
    let tracks: Vec<TrackDescriptor> = laid_out_ids
        .iter()
        .filter_map(|id| by_id.get(id.as_str()).map(|t| (*t).clone()))
        .collect();
    if tracks.is_empty() {
        return Vec::new();
    }
    vec![LibraryWorld {
        name_source: LibraryWorldNameSource::Generic,
        ..LibraryWorld::new("Discovery mix", tracks)
    }]
}

#[cfg(test)]
#[path = "regions_tests.rs"]
mod tests;
