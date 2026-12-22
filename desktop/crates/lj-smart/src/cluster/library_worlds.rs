// Copyright (c) 2026 LatentJam Project
// SPDX-License-Identifier: Apache-2.0

//! `LibraryWorlds.kt` (`core/smart/.../smart/cluster`): a region of the library with something to
//! call it ([`LibraryWorld`] and its enums), and the `LibraryWorlds` object as free functions:
//! [`discover`] (the production overload: average linkage within the work budget, k-means
//! otherwise) and its explicit-k and vector-map variants, the confidence trim, the content
//! routes, the evidence-based naming, the disambiguation of colliding names and
//! [`named_after_groups`].
//!
//! Every tie-break of the Kotlin is kept: `LinkedHashMap` insertion orders, `maxByOrNull` keeping
//! the first maximum, stable sorts, and `Int`-against-`Float` share gates computed in `f32`.

use std::collections::{HashMap, HashSet};

use lj_map::kt::library_vector_fusion::LibraryVectorSpace;

use super::average_linkage;
use super::map_memory_budget;
use super::track_clustering::{self, kotlin_float_compare, kotlin_max, Cancelled, TrackCluster};
use super::track_semantics::{SemanticLabel, TrackSemantics};
use super::work::Work;
use super::world_naming_groups::WorldNamingGroups;
use crate::kt::strings::{equals_ignore_case, is_letter_or_digit_unit, lowercase, trim};
use crate::text::genres;
use crate::TrackDescriptor;

/// Which member fact produced [`LibraryWorld::name`] (`LibraryWorldNameSource`).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum LibraryWorldNameSource {
    Genre,
    Artist,
    Semantic,
    Generic,
    /// The listener's own playlist that contains most of the region.
    Playlist,
    /// An album (one artist's release) holding most of it.
    Album,
    /// A shared first-release decade.
    Decade,
    /// Two styles jointly describing at least two thirds of the region.
    GenreBlend,
    /// The two largest followings, joined with "+" and marked as a mix.
    MajorFamilies,
    /// One style followed by at least half of the region.
    LeadingStyle,
}

impl LibraryWorldNameSource {
    /// The Kotlin constant's name.
    pub fn name(self) -> &'static str {
        match self {
            LibraryWorldNameSource::Genre => "GENRE",
            LibraryWorldNameSource::Artist => "ARTIST",
            LibraryWorldNameSource::Semantic => "SEMANTIC",
            LibraryWorldNameSource::Generic => "GENERIC",
            LibraryWorldNameSource::Playlist => "PLAYLIST",
            LibraryWorldNameSource::Album => "ALBUM",
            LibraryWorldNameSource::Decade => "DECADE",
            LibraryWorldNameSource::GenreBlend => "GENRE_BLEND",
            LibraryWorldNameSource::MajorFamilies => "MAJOR_FAMILIES",
            LibraryWorldNameSource::LeadingStyle => "LEADING_STYLE",
        }
    }

    /// The constant of a Kotlin name.
    pub fn from_name(name: &str) -> Option<LibraryWorldNameSource> {
        use LibraryWorldNameSource as S;
        [
            S::Genre,
            S::Artist,
            S::Semantic,
            S::Generic,
            S::Playlist,
            S::Album,
            S::Decade,
            S::GenreBlend,
            S::MajorFamilies,
            S::LeadingStyle,
        ]
        .into_iter()
        .find(|s| s.name() == name)
    }
}

/// Mutually exclusive content route that keeps non-music out of ordinary mixes
/// (`LibraryWorldContent`).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum LibraryWorldContent {
    Music,
    Spoken,
    SoundEffects,
    Novelty,
    Unknown,
}

impl LibraryWorldContent {
    /// The Kotlin constant's name.
    pub fn name(self) -> &'static str {
        match self {
            LibraryWorldContent::Music => "MUSIC",
            LibraryWorldContent::Spoken => "SPOKEN",
            LibraryWorldContent::SoundEffects => "SOUND_EFFECTS",
            LibraryWorldContent::Novelty => "NOVELTY",
            LibraryWorldContent::Unknown => "UNKNOWN",
        }
    }

    /// The constant of a Kotlin name.
    pub fn from_name(name: &str) -> Option<LibraryWorldContent> {
        use LibraryWorldContent as C;
        [C::Music, C::Spoken, C::SoundEffects, C::Novelty, C::Unknown]
            .into_iter()
            .find(|c| c.name() == name)
    }
}

/// Stable presentation key for semantic names; the app localises it (`LibraryWorldSemanticTitle`).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum LibraryWorldSemanticTitle {
    MemeViralAudio,
    SoundEffects,
    SpokenAudio,
    Instrumental,
}

impl LibraryWorldSemanticTitle {
    /// The Kotlin constant's name.
    pub fn name(self) -> &'static str {
        match self {
            LibraryWorldSemanticTitle::MemeViralAudio => "MEME_VIRAL_AUDIO",
            LibraryWorldSemanticTitle::SoundEffects => "SOUND_EFFECTS",
            LibraryWorldSemanticTitle::SpokenAudio => "SPOKEN_AUDIO",
            LibraryWorldSemanticTitle::Instrumental => "INSTRUMENTAL",
        }
    }

    /// The constant of a Kotlin name.
    pub fn from_name(name: &str) -> Option<LibraryWorldSemanticTitle> {
        use LibraryWorldSemanticTitle as T;
        [
            T::MemeViralAudio,
            T::SoundEffects,
            T::SpokenAudio,
            T::Instrumental,
        ]
        .into_iter()
        .find(|t| t.name() == name)
    }
}

/// A region of the library, with something to call it (`LibraryWorld`). Members are ordered by
/// centrality, the nearest member supporting the name first; a world always has one.
#[derive(Clone, Debug, PartialEq)]
pub struct LibraryWorld {
    pub name: String,
    pub tracks: Vec<TrackDescriptor>,
    pub name_source: LibraryWorldNameSource,
    pub content: LibraryWorldContent,
    pub semantic_title: Option<LibraryWorldSemanticTitle>,
    /// The style families the name claims (`blendFamilies`), first-seen order.
    pub blend_families: Vec<String>,
}

impl LibraryWorld {
    /// `LibraryWorld(name, tracks)` with the Kotlin defaults (`GENRE`, `UNKNOWN`, no semantic
    /// title, no families).
    ///
    /// # Panics
    /// When `tracks` is empty ("A world with no tracks is not a world").
    pub fn new(name: impl Into<String>, tracks: Vec<TrackDescriptor>) -> LibraryWorld {
        assert!(!tracks.is_empty(), "A world with no tracks is not a world");
        LibraryWorld {
            name: name.into(),
            tracks,
            name_source: LibraryWorldNameSource::Genre,
            content: LibraryWorldContent::Unknown,
            semantic_title: None,
            blend_families: Vec::new(),
        }
    }

    /// The same world named from another fact.
    pub fn with_source(mut self, source: LibraryWorldNameSource) -> LibraryWorld {
        self.name_source = source;
        self
    }

    /// The same world on another content route.
    pub fn with_content(mut self, content: LibraryWorldContent) -> LibraryWorld {
        self.content = content;
        self
    }

    /// The same world with a semantic title.
    pub fn with_semantic_title(mut self, title: LibraryWorldSemanticTitle) -> LibraryWorld {
        self.semantic_title = Some(title);
        self
    }

    /// The most central admitted track: the card's cover and SMART's seed (`representative`).
    pub fn representative(&self) -> &TrackDescriptor {
        &self.tracks[0]
    }

    /// `supportsName`: whether `track` can stand in for the medoid as a fresher cover without
    /// contradicting the name.
    pub fn supports_name(&self, track: &TrackDescriptor) -> bool {
        let representative = self.representative();
        let base = match self.name_source {
            LibraryWorldNameSource::Genre => {
                let own = genres::name_families(representative.genre.as_deref());
                let same_genre = genres::name_families(track.genre.as_deref())
                    .iter()
                    .any(|f| own.contains(f));
                let representative_decade = world_decade(representative);
                let name_claims_decade = representative_decade.is_some_and(|d| {
                    self.name.ends_with(&format!("{d}s")) && self.disambiguation_suffix().is_none()
                });
                same_genre && (!name_claims_decade || world_decade(track) == representative_decade)
            }
            LibraryWorldNameSource::Artist => {
                let key = world_artist_key(track);
                key.is_some() && key == world_artist_key(representative)
            }
            LibraryWorldNameSource::GenreBlend
            | LibraryWorldNameSource::MajorFamilies
            | LibraryWorldNameSource::LeadingStyle => genres::name_families(track.genre.as_deref())
                .iter()
                .any(|f| self.blend_families.contains(f)),
            LibraryWorldNameSource::Decade => {
                let decade = world_decade(track);
                decade.is_some() && decade == world_decade(representative)
            }
            LibraryWorldNameSource::Semantic
            | LibraryWorldNameSource::Generic
            | LibraryWorldNameSource::Playlist
            | LibraryWorldNameSource::Album => true,
        };
        base && self.supports_disambiguation_qualifier(track)
    }

    /// `disambiguationSuffix`: the subgenre or artist qualifier the naming appended after " • ",
    /// or `None` for an undisambiguated title.
    pub fn disambiguation_suffix(&self) -> Option<&str> {
        if matches!(
            self.name_source,
            LibraryWorldNameSource::Generic
                | LibraryWorldNameSource::Playlist
                | LibraryWorldNameSource::Album
        ) || !self.name.contains(" \u{2022} ")
        {
            return None;
        }
        let at = self.name.rfind(" \u{2022} ")?;
        let suffix = &self.name[at + " \u{2022} ".len()..];
        if suffix == "Mix" {
            return None;
        }
        let representative = self.representative();
        if self.name_source == LibraryWorldNameSource::Genre {
            if let Some(d) = world_decade(representative) {
                if suffix == format!("{d}s") {
                    return None;
                }
            }
        }
        if genres::raw_set(representative.genre.as_deref())
            .iter()
            .any(|g| equals_ignore_case(g, &self.name))
        {
            return None;
        }
        Some(suffix)
    }

    fn supports_disambiguation_qualifier(&self, track: &TrackDescriptor) -> bool {
        let Some(suffix) = self.disambiguation_suffix() else {
            return true;
        };
        let suffix_lower = lowercase(suffix);
        let representative = self.representative();
        if genres::raw_set(representative.genre.as_deref()).contains(&suffix_lower) {
            return genres::raw_set(track.genre.as_deref()).contains(&suffix_lower);
        }
        if world_artist_key(representative).is_some()
            && representative
                .artist
                .as_deref()
                .is_some_and(|a| equals_ignore_case(trim(a), suffix))
        {
            return world_artist_key(track) == world_artist_key(representative);
        }
        true
    }
}

/// `TrackDescriptor.worldDecade`: the first-release year, else the edition's, as a decade.
fn world_decade(track: &TrackDescriptor) -> Option<i32> {
    let valid = |y: Option<i32>| y.filter(|y| (1900..=2099).contains(y));
    valid(track.original_year)
        .or_else(|| valid(track.year))
        .map(|y| y / 10 * 10)
}

/// `TrackDescriptor.worldArtistKey`: the lower-cased display credit, unless it names nobody.
fn world_artist_key(track: &TrackDescriptor) -> Option<String> {
    let key = lowercase(trim(track.artist.as_deref()?));
    match key.as_str() {
        "" | "unknown" | "<unknown>" | "various artists" => None,
        _ => Some(key),
    }
}

/// `TARGET_TRACKS_PER_MIX`.
pub const TARGET_TRACKS_PER_MIX: usize = 60;
/// `MAX_MIXES`.
pub const MAX_MIXES: usize = 16;
/// `GROUP_NAME_CONTAINMENT`: the share of a world one named group must hold to name it.
pub const GROUP_NAME_CONTAINMENT: f64 = 0.45;
/// `MIN_SHARE`: the share of a region a genre, decade or artist must cover to be its title.
pub const MIN_SHARE: f32 = 0.6;
/// `MAJOR_FAMILY_SIDE_SHARE`.
pub const MAJOR_FAMILY_SIDE_SHARE: f32 = 0.1;
/// `MAJOR_FAMILIES_COVERAGE`.
pub const MAJOR_FAMILIES_COVERAGE: f32 = 0.5;
/// `MIN_ASSIGNMENT_MARGIN`.
pub const MIN_ASSIGNMENT_MARGIN: f32 = 0.04;
/// `MIN_CENTROID_SIMILARITY`.
pub const MIN_CENTROID_SIMILARITY: f32 = 0.0;
/// `MIN_RELATIVE_CENTROID_SIMILARITY`.
pub const MIN_RELATIVE_CENTROID_SIMILARITY: f32 = 0.20;
/// `MIN_RELATIVE_ASSIGNMENT_MARGIN`.
pub const MIN_RELATIVE_ASSIGNMENT_MARGIN: f32 = 0.15;

const MIN_NON_MUSIC_ROUTING_SCORE: f32 = 0.16;
const MIN_NON_MUSIC_TO_MUSIC_RATIO: f32 = 1.05;

const SPECIAL_CONTENT_ROUTES: [LibraryWorldContent; 3] = [
    LibraryWorldContent::Novelty,
    LibraryWorldContent::SoundEffects,
    LibraryWorldContent::Spoken,
];

const NOVELTY_MARKERS: [&str; 8] = [
    "meme",
    "tiktok",
    "tik tok",
    "viral audio",
    "green screen",
    "goofy ahh",
    "parody",
    "ai cover",
];

const EFFECT_MARKERS: [&str; 5] = [
    "sound effect",
    "sound effects",
    "sfx",
    "ringtone",
    "notification sound",
];

/// `SemanticGenre`.
#[derive(Clone, Copy, Debug, PartialEq)]
struct SemanticGenre {
    label: SemanticLabel,
    display_name: &'static str,
    threshold: f32,
}

/// `SEMANTIC_GENRES`: the only broad-genre decisions of the head calibrated to 0.80 precision.
const SEMANTIC_GENRES: [SemanticGenre; 2] = [
    SemanticGenre {
        label: SemanticLabel::GenreElectronic,
        display_name: "Electronic",
        threshold: 0.592_411_6,
    },
    SemanticGenre {
        label: SemanticLabel::GenreHipHop,
        display_name: "Hip-Hop",
        threshold: 0.550_026_4,
    },
];

/// Semantic scores by track id (the Kotlin `Map<TrackId, TrackSemantics>`).
pub type SemanticsById = HashMap<String, TrackSemantics>;

/// `LibraryWorlds.namedAfterGroups(worlds, groups, minContainment, albums)`: renames a world
/// whose tracks lie mostly inside one playlist (then album) after it. Admission by containment;
/// the winner by Jaccard, then specificity, then input order; each group names at most one world
/// and each world takes at most one name. Then [`disambiguate_music_worlds`].
pub fn named_after_groups(
    worlds: Vec<LibraryWorld>,
    groups: &[(String, HashSet<String>)],
    min_containment: f64,
    albums: &[(String, HashSet<String>)],
) -> Vec<LibraryWorld> {
    if worlds.is_empty() || groups.is_empty() && albums.is_empty() {
        return worlds;
    }
    struct Claim {
        world_index: usize,
        group_name: String,
        normalized_name: String,
        source: LibraryWorldNameSource,
        jaccard: f64,
        specificity: f64,
        input_order: usize,
    }
    let named: Vec<(&(String, HashSet<String>), LibraryWorldNameSource)> = groups
        .iter()
        .map(|g| (g, LibraryWorldNameSource::Playlist))
        .chain(albums.iter().map(|g| (g, LibraryWorldNameSource::Album)))
        .collect();
    let mut claims = Vec::new();
    let mut input_order = 0usize;
    for (world_index, world) in worlds.iter().enumerate() {
        for &((group_name, members), source) in &named {
            let display_name = trim(group_name);
            let normalized_name = lowercase(display_name);
            if display_name.is_empty() || members.is_empty() {
                continue;
            }
            let inside = world
                .tracks
                .iter()
                .filter(|t| members.contains(&t.id))
                .count();
            let containment = inside as f64 / world.tracks.len() as f64;
            if containment >= min_containment {
                let union = world.tracks.len() + members.len() - inside;
                claims.push(Claim {
                    world_index,
                    group_name: display_name.to_string(),
                    normalized_name,
                    source,
                    jaccard: inside as f64 / union as f64,
                    specificity: inside as f64 / members.len() as f64,
                    input_order,
                });
            }
            input_order += 1;
        }
    }
    claims.sort_by(|a, b| {
        kotlin_double_compare(b.jaccard, a.jaccard)
            .then(kotlin_double_compare(b.specificity, a.specificity))
            .then(a.input_order.cmp(&b.input_order))
    });
    let mut renamed = worlds;
    let mut taken_worlds = HashSet::new();
    let mut taken_names = HashSet::new();
    for claim in claims {
        if taken_worlds.contains(&claim.world_index) || taken_names.contains(&claim.normalized_name)
        {
            continue;
        }
        taken_worlds.insert(claim.world_index);
        taken_names.insert(claim.normalized_name);
        let world = &mut renamed[claim.world_index];
        world.name = claim.group_name;
        world.name_source = claim.source;
        world.semantic_title = None;
        world.blend_families = Vec::new();
    }
    disambiguate_music_worlds(renamed, track_clustering::MIN_CLUSTER_SIZE)
}

/// `namedAfterGroups(worlds, groups: WorldNamingGroups, minContainment)`.
pub fn named_after_naming_groups(
    worlds: Vec<LibraryWorld>,
    groups: &WorldNamingGroups,
    min_containment: f64,
) -> Vec<LibraryWorld> {
    named_after_groups(worlds, &groups.playlists, min_containment, &groups.albums)
}

/// `discover(library, vectors, dim, semantics)`: k-means at [`recommended_k`] of the usable,
/// distinct vectors.
pub fn discover_vectors(
    library: &[TrackDescriptor],
    vectors: &HashMap<String, Vec<f32>>,
    dim: usize,
    semantics: &SemanticsById,
) -> Vec<LibraryWorld> {
    let mut seen = HashSet::new();
    let usable = library
        .iter()
        .filter(|t| seen.insert(t.id.as_str()))
        .filter(|t| {
            vectors
                .get(&t.id)
                .is_some_and(|v| track_clustering::is_usable_vector(v, dim))
        })
        .count();
    discover_vectors_k(
        library,
        vectors,
        dim,
        recommended_k(usable),
        track_clustering::MIN_CLUSTER_SIZE,
        semantics,
    )
}

/// `discover(library, vectors, dim, k, minSize, semantics)`.
///
/// # Panics
/// When `min_size` is 0.
pub fn discover_vectors_k(
    library: &[TrackDescriptor],
    vectors: &HashMap<String, Vec<f32>>,
    dim: usize,
    k: usize,
    min_size: usize,
    semantics: &SemanticsById,
) -> Vec<LibraryWorld> {
    assert!(
        min_size > 0,
        "Minimum world size must be positive, got {min_size}"
    );
    if library.is_empty() || vectors.is_empty() {
        return Vec::new();
    }
    let ids: Vec<String> = library.iter().map(|t| t.id.clone()).collect();
    let clusters = track_clustering::cluster(
        &ids,
        vectors,
        dim,
        k,
        min_size,
        track_clustering::DEFAULT_ITERATIONS,
    );
    worlds(library, &clusters, min_size, semantics)
}

/// `discover(library, vectorSpace, semantics, isActive, workBudgetBytes)`: the production
/// overload. Average linkage (75/25 audio/metadata, cut 0.75) when the space is within
/// [`average_linkage::MAX_LIBRARY_TRACKS`] and its work fits `work_budget_bytes`
/// (`i64::MAX` for no budget); k-means at [`recommended_k`] otherwise. Consumes the space's rows.
pub fn discover<'a>(
    library: &[TrackDescriptor],
    vector_space: &mut LibraryVectorSpace,
    semantics: &SemanticsById,
    work: impl Into<Work<'a>>,
    work_budget_bytes: i64,
) -> Result<Vec<LibraryWorld>, Cancelled> {
    let work = work.into();
    if library.is_empty() || vector_space.size() == 0 {
        return Ok(Vec::new());
    }
    let clusters = if vector_space.size() <= average_linkage::MAX_LIBRARY_TRACKS
        && map_memory_budget::region_work_bytes(vector_space.size(), vector_space.dim())
            <= work_budget_bytes
    {
        average_linkage::cluster(
            vector_space,
            track_clustering::MIN_CLUSTER_SIZE,
            work,
            average_linkage::MAX_TRACKS,
        )?
    } else {
        track_clustering::cluster_space(
            vector_space,
            recommended_k(vector_space.size()),
            track_clustering::MIN_CLUSTER_SIZE,
            track_clustering::DEFAULT_ITERATIONS,
            work,
        )?
    };
    Ok(worlds(
        library,
        &clusters,
        track_clustering::MIN_CLUSTER_SIZE,
        semantics,
    ))
}

/// `discover(library, vectorSpace, k, minSize, semantics)`: k-means at an explicit `k`.
///
/// # Panics
/// When `min_size` is 0.
pub fn discover_k(
    library: &[TrackDescriptor],
    vector_space: &mut LibraryVectorSpace,
    k: usize,
    min_size: usize,
    semantics: &SemanticsById,
) -> Vec<LibraryWorld> {
    assert!(
        min_size > 0,
        "Minimum world size must be positive, got {min_size}"
    );
    if library.is_empty() || vector_space.size() == 0 {
        return Vec::new();
    }
    let clusters = track_clustering::cluster_space(
        vector_space,
        k,
        min_size,
        track_clustering::DEFAULT_ITERATIONS,
        &|| true,
    )
    .expect("never cancelled");
    worlds(library, &clusters, min_size, semantics)
}

/// `worlds`: confident members of each cluster, routed by content; music named per cluster,
/// each special route gathered once across clusters; largest first.
fn worlds(
    library: &[TrackDescriptor],
    clusters: &[TrackCluster],
    min_size: usize,
    semantics: &SemanticsById,
) -> Vec<LibraryWorld> {
    // associateBy: the last descriptor of a repeated id wins.
    let by_id: HashMap<&str, &TrackDescriptor> =
        library.iter().map(|t| (t.id.as_str(), t)).collect();
    let mut music_worlds = Vec::new();
    let mut special_groups: Vec<Vec<Vec<TrackDescriptor>>> = vec![Vec::new(); 3];
    for cluster in clusters {
        let tracks: Vec<&TrackDescriptor> = confident_members(cluster)
            .into_iter()
            .filter_map(|id| by_id.get(id).copied())
            .collect();
        if tracks.len() < min_size {
            continue;
        }
        let mut music = Vec::new();
        let mut routed: [Vec<TrackDescriptor>; 3] = Default::default();
        for track in tracks {
            match content_route(track, semantics.get(&track.id)) {
                LibraryWorldContent::Music => music.push(track.clone()),
                content => {
                    let at = SPECIAL_CONTENT_ROUTES
                        .iter()
                        .position(|&c| c == content)
                        .expect("a special route");
                    routed[at].push(track.clone());
                }
            }
        }
        if music.len() >= min_size {
            music_worlds.push(named_music_world(music, semantics, min_size));
        }
        for (at, members) in routed.into_iter().enumerate() {
            if !members.is_empty() {
                special_groups[at].push(members);
            }
        }
    }
    let mut special_worlds = Vec::new();
    for (at, content) in SPECIAL_CONTENT_ROUTES.iter().enumerate() {
        let mut groups: Vec<(usize, Vec<TrackDescriptor>)> =
            std::mem::take(&mut special_groups[at])
                .into_iter()
                .enumerate()
                .collect();
        groups.sort_by(|a, b| b.1.len().cmp(&a.1.len()).then(a.0.cmp(&b.0)));
        if groups.iter().map(|g| g.1.len()).sum::<usize>() < min_size {
            continue;
        }
        let tracks: Vec<TrackDescriptor> = groups.into_iter().flat_map(|g| g.1).collect();
        if let Some(world) = semantic_world(*content, tracks) {
            special_worlds.push(world);
        }
    }
    let mut all = disambiguate_music_worlds(music_worlds, min_size);
    all.extend(special_worlds);
    all.sort_by_key(|w| std::cmp::Reverse(w.tracks.len()));
    all
}

/// `semanticWorld`.
fn semantic_world(
    content: LibraryWorldContent,
    tracks: Vec<TrackDescriptor>,
) -> Option<LibraryWorld> {
    let (name, title) = match content {
        LibraryWorldContent::Novelty => (
            "Meme & Viral Audio",
            LibraryWorldSemanticTitle::MemeViralAudio,
        ),
        LibraryWorldContent::SoundEffects => {
            ("Sound Effects", LibraryWorldSemanticTitle::SoundEffects)
        }
        LibraryWorldContent::Spoken => ("Spoken Audio", LibraryWorldSemanticTitle::SpokenAudio),
        LibraryWorldContent::Music | LibraryWorldContent::Unknown => return None,
    };
    Some(
        LibraryWorld::new(name, tracks)
            .with_source(LibraryWorldNameSource::Semantic)
            .with_content(content)
            .with_semantic_title(title),
    )
}

/// `namedMusicWorld`.
fn named_music_world(
    tracks: Vec<TrackDescriptor>,
    semantics: &SemanticsById,
    min_size: usize,
) -> LibraryWorld {
    let label = name(tracks, semantics, min_size);
    LibraryWorld {
        name: label.text,
        tracks: label.tracks,
        name_source: label.source,
        content: LibraryWorldContent::Music,
        semantic_title: label.semantic_title,
        blend_families: label.blend_families,
    }
    .checked()
}

impl LibraryWorld {
    fn checked(self) -> LibraryWorld {
        assert!(
            !self.tracks.is_empty(),
            "A world with no tracks is not a world"
        );
        self
    }
}

/// `confidentMembers`: drops boundary members (small margin to a rival centroid, or weak
/// affinity to their own) of a k-means cluster; a hierarchy cluster has no evidence and keeps all.
pub fn confident_members(cluster: &TrackCluster) -> Vec<&str> {
    let evidence = &cluster.memberships;
    if evidence.is_empty() || evidence.iter().all(|m| m.assignment_margin == 2.0) {
        return cluster.members.iter().map(String::as_str).collect();
    }
    let strongest_similarity = evidence
        .iter()
        .map(|m| m.centroid_similarity)
        .reduce(kotlin_max)
        .expect("non-empty");
    let similarity_floor = kotlin_max(
        MIN_CENTROID_SIMILARITY,
        strongest_similarity * MIN_RELATIVE_CENTROID_SIMILARITY,
    );
    let mut sorted_margins: Vec<f32> = evidence.iter().map(|m| m.assignment_margin).collect();
    sorted_margins.sort_by(|a, b| kotlin_float_compare(*a, *b));
    let median_margin = sorted_margins[sorted_margins.len() / 2];
    let margin_floor = kotlin_max(
        MIN_ASSIGNMENT_MARGIN,
        median_margin * MIN_RELATIVE_ASSIGNMENT_MARGIN,
    );
    evidence
        .iter()
        .filter(|m| {
            m.centroid_similarity >= similarity_floor && m.assignment_margin >= margin_floor
        })
        .map(|m| m.track_id.as_str())
        .collect()
}

/// `contentRoute`: one exclusive route per track. Novelty and effect words in the tags win; the
/// head's speech and effects scores must clear a floor and dominate its music score.
pub fn content_route(
    track: &TrackDescriptor,
    semantics: Option<&TrackSemantics>,
) -> LibraryWorldContent {
    let metadata = normalized_metadata(track);
    if contains_any_phrase(&metadata, &NOVELTY_MARKERS) {
        return LibraryWorldContent::Novelty;
    }
    if contains_any_phrase(&metadata, &EFFECT_MARKERS) {
        return LibraryWorldContent::SoundEffects;
    }
    let Some(semantics) = semantics else {
        return LibraryWorldContent::Music;
    };
    let music = semantics.probability(SemanticLabel::Music);
    let speech = semantics.probability(SemanticLabel::Speech);
    let effects = semantics.probability(SemanticLabel::SoundEffects);
    let speech_dominates_music =
        speech >= MIN_NON_MUSIC_ROUTING_SCORE && speech > music * MIN_NON_MUSIC_TO_MUSIC_RATIO;
    let effects_dominate_music =
        effects >= MIN_NON_MUSIC_ROUTING_SCORE && effects > music * MIN_NON_MUSIC_TO_MUSIC_RATIO;
    if speech_dominates_music && speech > effects {
        LibraryWorldContent::Spoken
    } else if effects_dominate_music && effects > speech {
        LibraryWorldContent::SoundEffects
    } else {
        LibraryWorldContent::Music
    }
}

/// `normalizedMetadata`: title, artist, album and genre, lower-cased, punctuation as one space.
fn normalized_metadata(track: &TrackDescriptor) -> String {
    let parts: Vec<&str> = [
        track.title.as_deref(),
        track.artist.as_deref(),
        track.ranking_album(),
        track.genre.as_deref(),
    ]
    .into_iter()
    .flatten()
    .map(trim)
    .filter(|s| !s.is_empty())
    .collect();
    let raw = lowercase(&parts.join(" "));
    let mut out = String::with_capacity(raw.len());
    let mut after_separator = true;
    for character in raw.chars() {
        if is_letter_or_digit_unit(character) {
            out.push(character);
            after_separator = false;
        } else if !after_separator {
            out.push(' ');
            after_separator = true;
        }
    }
    trim(&out).to_string()
}

fn contains_any_phrase(text: &str, markers: &[&str]) -> bool {
    let padded = format!(" {text} ");
    markers
        .iter()
        .any(|marker| padded.contains(&format!(" {marker} ")))
}

/// `recommendedK`: about one mix per [`TARGET_TRACKS_PER_MIX`] usable tracks, within
/// `DEFAULT_K..=MAX_MIXES`, but never more than one per `MIN_CLUSTER_SIZE` tracks.
pub fn recommended_k(track_count: usize) -> usize {
    let target = ((track_count.max(1) - 1) / TARGET_TRACKS_PER_MIX + 1)
        .clamp(track_clustering::DEFAULT_K, MAX_MIXES);
    let viable = (track_count / track_clustering::MIN_CLUSTER_SIZE).max(1);
    target.min(viable)
}

/// `NamedGenre` keyed by the lower-cased raw value (a `LinkedHashMap` from `toMap`: the first
/// position of a key, the last value written to it).
#[derive(Clone, Debug)]
struct NamedGenre {
    key: String,
    display: String,
    family: String,
}

/// `NameFacts`.
struct NameFacts {
    track: TrackDescriptor,
    raw_genres: Vec<NamedGenre>,
    families: Vec<String>,
    artist: Option<String>,
    decade: Option<i32>,
    semantic_genre: Option<SemanticGenre>,
}

impl NameFacts {
    fn raw(&self, key: &str) -> Option<&NamedGenre> {
        self.raw_genres.iter().find(|g| g.key == key)
    }

    fn has_family(&self, family: &str) -> bool {
        self.families.iter().any(|f| f == family)
    }
}

/// `WorldName`.
struct WorldName {
    text: String,
    source: LibraryWorldNameSource,
    tracks: Vec<TrackDescriptor>,
    semantic_title: Option<LibraryWorldSemanticTitle>,
    blend_families: Vec<String>,
}

/// A `LinkedHashMap<K, Int>` of votes.
struct Votes<K> {
    entries: Vec<(K, usize)>,
}

impl<K: PartialEq + Clone> Votes<K> {
    fn new() -> Votes<K> {
        Votes {
            entries: Vec::new(),
        }
    }

    fn add(&mut self, key: &K) {
        match self.entries.iter_mut().find(|(k, _)| k == key) {
            Some((_, count)) => *count += 1,
            None => self.entries.push((key.clone(), 1)),
        }
    }

    /// `entries.filter(keep).maxByOrNull { value }?.key`: the first of the largest.
    fn max_key(&self, keep: impl Fn(usize) -> bool) -> Option<K> {
        let mut best: Option<&(K, usize)> = None;
        for entry in self.entries.iter().filter(|e| keep(e.1)) {
            if best.is_none_or(|b| entry.1 > b.1) {
                best = Some(entry);
            }
        }
        best.map(|e| e.0.clone())
    }

    /// `entries.filter(keep).sortedByDescending { value }` (stable).
    fn ranked(&self, keep: impl Fn(usize) -> bool) -> Vec<(K, usize)> {
        let mut out: Vec<(K, usize)> = self.entries.iter().filter(|e| keep(e.1)).cloned().collect();
        out.sort_by_key(|e| std::cmp::Reverse(e.1));
        out
    }
}

/// `mostCommonEntry`: the most frequent value and its count, ties to the first seen.
fn most_common_entry<K: PartialEq + Clone>(values: impl Iterator<Item = K>) -> Option<(K, usize)> {
    let mut votes = Votes::new();
    for v in values {
        votes.add(&v);
    }
    let mut best: Option<(K, usize)> = None;
    for (value, count) in votes.entries {
        if best.as_ref().is_none_or(|b| count > b.1) {
            best = Some((value, count));
        }
    }
    best
}

/// `name`: the title a region's members support, and the members the title keeps (in their
/// centrality order, the nearest supporting member first).
fn name(tracks: Vec<TrackDescriptor>, semantics: &SemanticsById, min_size: usize) -> WorldName {
    let facts: Vec<NameFacts> = tracks
        .iter()
        .map(|track| {
            let mut raw_genres: Vec<NamedGenre> = Vec::new();
            for raw in genres::raw_list(track.genre.as_deref()) {
                let Some(family) = genres::normalize(Some(&raw)) else {
                    continue;
                };
                let key = lowercase(&raw);
                let genre = NamedGenre {
                    key: key.clone(),
                    display: raw,
                    family,
                };
                match raw_genres.iter_mut().find(|g| g.key == key) {
                    Some(existing) => *existing = genre,
                    None => raw_genres.push(genre),
                }
            }
            let mut families: Vec<String> = Vec::new();
            for g in &raw_genres {
                if !families.contains(&g.family) {
                    families.push(g.family.clone());
                }
            }
            NameFacts {
                track: track.clone(),
                raw_genres,
                families,
                artist: world_artist_key(track),
                decade: world_decade(track),
                semantic_genre: dominant_semantic_genre(semantics.get(&track.id)),
            }
        })
        .collect();
    let total = facts.len();
    let supported = |count: usize| count >= min_size && count as f32 >= total as f32 * MIN_SHARE;
    let named =
        |text: String, source: LibraryWorldNameSource, members: Vec<&NameFacts>| WorldName {
            text,
            source,
            tracks: members.into_iter().map(|f| f.track.clone()).collect(),
            semantic_title: None,
            blend_families: Vec::new(),
        };
    let leading_first = |representative: &TrackDescriptor| -> Vec<TrackDescriptor> {
        let mut out = vec![representative.clone()];
        out.extend(tracks.iter().filter(|t| t.id != representative.id).cloned());
        out
    };

    let mut family_votes: Votes<String> = Votes::new();
    for fact in &facts {
        for family in &fact.families {
            family_votes.add(family);
        }
    }
    if let Some(family) = family_votes.max_key(supported) {
        let mut raw_votes: Votes<String> = Votes::new();
        for fact in &facts {
            for genre in &fact.raw_genres {
                if genre.family == family {
                    raw_votes.add(&genre.key);
                }
            }
        }
        let exact_genre = raw_votes.max_key(supported);
        let genre_facts: Vec<&NameFacts> = facts
            .iter()
            .filter(|f| match &exact_genre {
                Some(key) => f.raw(key).is_some(),
                None => f.has_family(&family),
            })
            .collect();
        let genre = match &exact_genre {
            Some(key) => genre_facts[0].raw(key).expect("voted").display.clone(),
            None => display_family(&family),
        };
        let decade = most_common_entry(genre_facts.iter().filter_map(|f| f.decade))
            .filter(|e| supported(e.1))
            .map(|e| e.0);
        return match decade {
            Some(decade) => named(
                format!("{genre} \u{2022} {decade}s"),
                LibraryWorldNameSource::Genre,
                genre_facts
                    .into_iter()
                    .filter(|f| f.decade == Some(decade))
                    .collect(),
            ),
            None => named(genre, LibraryWorldNameSource::Genre, genre_facts),
        };
    }

    if let Some(artist) = most_common_entry(facts.iter().filter_map(|f| f.artist.clone()))
        .filter(|e| supported(e.1))
        .map(|e| e.0)
    {
        let members: Vec<&NameFacts> = facts
            .iter()
            .filter(|f| f.artist.as_deref() == Some(artist.as_str()))
            .collect();
        let display = trim(members[0].track.artist.as_deref().unwrap_or("")).to_string();
        return named(
            format!("{display} \u{2022} Mix"),
            LibraryWorldNameSource::Artist,
            members,
        );
    }

    if let Some(genre) = most_common_entry(facts.iter().filter_map(|f| f.semantic_genre))
        .filter(|e| supported(e.1))
        .map(|e| e.0)
    {
        return named(
            genre.display_name.to_string(),
            LibraryWorldNameSource::Semantic,
            facts
                .iter()
                .filter(|f| f.semantic_genre == Some(genre))
                .collect(),
        );
    }

    // Two styles jointly covering two thirds of the region, each with its own following.
    let blend_candidates: Vec<(String, usize)> = family_votes
        .ranked(|v| v >= min_size && v as f32 >= total as f32 * 0.15)
        .into_iter()
        .take(8)
        .collect();
    let mut best_blend: Option<Vec<String>> = None;
    let mut best_coverage = 0usize;
    let mut best_balance = 0usize;
    for left in 0..blend_candidates.len() {
        for right in left + 1..blend_candidates.len() {
            let first = &blend_candidates[left].0;
            let second = &blend_candidates[right].0;
            let (mut first_only, mut second_only, mut coverage) = (0usize, 0usize, 0usize);
            for fact in &facts {
                let in_first = fact.has_family(first);
                let in_second = fact.has_family(second);
                if in_first || in_second {
                    coverage += 1;
                }
                if in_first && !in_second {
                    first_only += 1;
                }
                if in_second && !in_first {
                    second_only += 1;
                }
            }
            let balance = first_only.min(second_only);
            if coverage * 3 < total * 2 || balance < min_size || balance * 10 < total {
                continue;
            }
            if coverage > best_coverage || coverage == best_coverage && balance > best_balance {
                best_blend = Some(vec![first.clone(), second.clone()]);
                best_coverage = coverage;
                best_balance = balance;
            }
        }
    }
    if let Some(families) = best_blend {
        let representative = &facts
            .iter()
            .find(|f| f.families.iter().any(|x| families.contains(x)))
            .expect("a blend has members")
            .track;
        return WorldName {
            text: families
                .iter()
                .map(|f| display_family(f))
                .collect::<Vec<_>>()
                .join(" / "),
            source: LibraryWorldNameSource::GenreBlend,
            tracks: leading_first(representative),
            semantic_title: None,
            blend_families: families,
        };
    }

    // The two largest followings, when each has its own members and together they cover half.
    let major_candidates: Vec<(String, usize)> = family_votes
        .ranked(|v| v >= min_size)
        .into_iter()
        .take(2)
        .collect();
    if major_candidates.len() == 2 {
        let first = &major_candidates[0].0;
        let second = &major_candidates[1].0;
        let (mut first_only, mut second_only, mut covered) = (0usize, 0usize, 0usize);
        for fact in &facts {
            let in_first = fact.has_family(first);
            let in_second = fact.has_family(second);
            if in_first || in_second {
                covered += 1;
            }
            if in_first && !in_second {
                first_only += 1;
            }
            if in_second && !in_first {
                second_only += 1;
            }
        }
        let side = (total as f32 * MAJOR_FAMILY_SIDE_SHARE) as usize;
        if first_only >= min_size
            && second_only >= min_size
            && first_only >= side
            && second_only >= side
            && covered as f32 >= total as f32 * MAJOR_FAMILIES_COVERAGE
        {
            let families = vec![first.clone(), second.clone()];
            let representative = &facts
                .iter()
                .find(|f| f.families.iter().any(|x| families.contains(x)))
                .expect("a pair has members")
                .track;
            return WorldName {
                text: format!(
                    "{} \u{2022} Mix",
                    families
                        .iter()
                        .map(|f| display_family(f))
                        .collect::<Vec<_>>()
                        .join(" + ")
                ),
                source: LibraryWorldNameSource::MajorFamilies,
                tracks: leading_first(representative),
                semantic_title: None,
                blend_families: families,
            };
        }
    }

    // One style covering what the pair above needs together.
    let coverage_gate =
        |v: usize| v >= min_size && v as f32 >= total as f32 * MAJOR_FAMILIES_COVERAGE;
    if let Some(leading) = family_votes.max_key(coverage_gate) {
        let members: Vec<&NameFacts> = facts.iter().filter(|f| f.has_family(&leading)).collect();
        let mut raw_votes: Votes<String> = Votes::new();
        for fact in &members {
            for genre in &fact.raw_genres {
                if genre.family == leading {
                    raw_votes.add(&genre.key);
                }
            }
        }
        let text = match raw_votes.max_key(coverage_gate) {
            Some(key) => members
                .iter()
                .find_map(|f| f.raw(&key))
                .expect("voted")
                .display
                .clone(),
            None => display_family(&leading),
        };
        let representative = &members[0].track;
        return WorldName {
            text: format!("{text} \u{2022} Mix"),
            source: LibraryWorldNameSource::LeadingStyle,
            tracks: leading_first(representative),
            semantic_title: None,
            blend_families: vec![leading],
        };
    }

    if let Some(decade) = most_common_entry(facts.iter().filter_map(|f| f.decade))
        .filter(|e| supported(e.1))
        .map(|e| e.0)
    {
        return named(
            format!("{decade}s"),
            LibraryWorldNameSource::Decade,
            facts.iter().filter(|f| f.decade == Some(decade)).collect(),
        );
    }

    WorldName {
        text: "Discovery mix".to_string(),
        source: LibraryWorldNameSource::Generic,
        tracks,
        semantic_title: None,
        blend_families: Vec::new(),
    }
}

/// `disambiguateMusicWorlds`: when distinct regions resolve to the same title, appends a supported
/// subgenre or artist qualifier (largest region first), without loosening any gate.
pub fn disambiguate_music_worlds(worlds: Vec<LibraryWorld>, min_size: usize) -> Vec<LibraryWorld> {
    let base_worlds: Vec<LibraryWorld> = worlds
        .into_iter()
        .map(|mut world| {
            if let Some(suffix) = world.disambiguation_suffix().map(str::to_string) {
                let tail = format!(" \u{2022} {suffix}");
                if let Some(stripped) = world.name.strip_suffix(&tail) {
                    world.name = stripped.to_string();
                }
            }
            world
        })
        .collect();
    let mut counts: HashMap<String, usize> = HashMap::new();
    for world in &base_worlds {
        if world.name_source != LibraryWorldNameSource::Generic {
            *counts.entry(lowercase(&world.name)).or_insert(0) += 1;
        }
    }
    if counts.values().all(|&c| c <= 1) {
        return base_worlds;
    }
    let mut used_names: HashSet<String> = base_worlds.iter().map(|w| lowercase(&w.name)).collect();
    let mut order: Vec<usize> = (0..base_worlds.len())
        .filter(|&i| {
            let world = &base_worlds[i];
            !matches!(
                world.name_source,
                LibraryWorldNameSource::Generic
                    | LibraryWorldNameSource::Playlist
                    | LibraryWorldNameSource::Album
            ) && counts[&lowercase(&world.name)] > 1
                && !world.name.contains(" \u{2022} ")
        })
        .collect();
    order.sort_by(|&a, &b| {
        base_worlds[b]
            .tracks
            .len()
            .cmp(&base_worlds[a].tracks.len())
            .then(a.cmp(&b))
    });
    let mut result = base_worlds;
    for index in order {
        let qualifiers = disambiguation_qualifiers(&result[index], min_size);
        let world = &mut result[index];
        let Some(chosen) = qualifiers.into_iter().find(|q| {
            !used_names.contains(&lowercase(&format!(
                "{} \u{2022} {}",
                world.name, q.display
            )))
        }) else {
            continue;
        };
        let updated = format!("{} \u{2022} {}", world.name, chosen.display);
        used_names.insert(lowercase(&updated));
        if let Some(at) = world.tracks.iter().position(|t| chosen.matches(t)) {
            if world.tracks[at].id != world.tracks[0].id {
                let representative = world.tracks[at].clone();
                let mut reordered = vec![representative.clone()];
                reordered.extend(
                    world
                        .tracks
                        .iter()
                        .filter(|t| t.id != representative.id)
                        .cloned(),
                );
                world.tracks = reordered;
            }
        }
        world.name = updated;
    }
    result
}

/// `DisambiguationQualifier`.
struct DisambiguationQualifier {
    display: String,
    raw_genre_lower: Option<String>,
    artist_key: Option<String>,
}

impl DisambiguationQualifier {
    fn matches(&self, track: &TrackDescriptor) -> bool {
        if let Some(raw) = &self.raw_genre_lower {
            genres::raw_set(track.genre.as_deref()).contains(raw)
        } else if let Some(key) = &self.artist_key {
            world_artist_key(track).as_deref() == Some(key.as_str())
        } else {
            false
        }
    }
}

/// `disambiguationQualifiers`: subgenres held by a fifth of the region (at least `min_size`),
/// then artists with at least `min_size` tracks, each most common first.
fn disambiguation_qualifiers(
    world: &LibraryWorld,
    min_size: usize,
) -> Vec<DisambiguationQualifier> {
    let floor = min_size.max(world.tracks.len() / 5);
    let base_lower = lowercase(&world.name);
    let mut raw_genre_counts: Vec<(String, String, usize)> = Vec::new();
    let mut artist_counts: Vec<(String, String, usize)> = Vec::new();
    let bump = |counts: &mut Vec<(String, String, usize)>, key: String, display: &str| match counts
        .iter_mut()
        .find(|e| e.0 == key)
    {
        Some(entry) => entry.2 += 1,
        None => counts.push((key, display.to_string(), 1)),
    };
    for track in &world.tracks {
        for raw in genres::raw_list(track.genre.as_deref()) {
            let lower = lowercase(&raw);
            if lower == base_lower {
                continue;
            }
            bump(&mut raw_genre_counts, lower, &raw);
        }
        if let Some(key) = world_artist_key(track) {
            if world.name_source != LibraryWorldNameSource::Artist {
                let display = trim(track.artist.as_deref().unwrap_or(""));
                bump(&mut artist_counts, key, display);
            }
        }
    }
    let mut genre_candidates: Vec<(String, String, usize)> = raw_genre_counts
        .into_iter()
        .filter(|e| e.2 >= floor)
        .collect();
    genre_candidates.sort_by_key(|e| std::cmp::Reverse(e.2));
    let mut artist_candidates: Vec<(String, String, usize)> = artist_counts
        .into_iter()
        .filter(|e| e.2 >= min_size)
        .collect();
    artist_candidates.sort_by_key(|e| std::cmp::Reverse(e.2));
    genre_candidates
        .into_iter()
        .map(|(lower, display, _)| DisambiguationQualifier {
            display,
            raw_genre_lower: Some(lower),
            artist_key: None,
        })
        .chain(
            artist_candidates
                .into_iter()
                .map(|(key, display, _)| DisambiguationQualifier {
                    display,
                    raw_genre_lower: None,
                    artist_key: Some(key),
                }),
        )
        .collect()
}

/// `displayFamily`: `replaceFirstChar { if (it.isLowerCase()) it.titlecase() else it.toString() }`.
fn display_family(family: &str) -> String {
    let mut chars = family.chars();
    let Some(first) = chars.next() else {
        return String::new();
    };
    if !first.is_lowercase() {
        return family.to_string();
    }
    let mut out = kotlin_titlecase(first);
    out.push_str(chars.as_str());
    out
}

/// Kotlin's `Char.titlecase()`: the digraphs' own title case, otherwise the upper case, whose
/// tail is lower-cased when it is more than one character (U+0149 excepted).
fn kotlin_titlecase(c: char) -> String {
    match c {
        '\u{01C4}'..='\u{01C6}' => return '\u{01C5}'.to_string(),
        '\u{01C7}'..='\u{01C9}' => return '\u{01C8}'.to_string(),
        '\u{01CA}'..='\u{01CC}' => return '\u{01CB}'.to_string(),
        '\u{01F1}'..='\u{01F3}' => return '\u{01F2}'.to_string(),
        _ => {}
    }
    let upper: String = c.to_uppercase().collect();
    if upper.chars().count() > 1 {
        if c == '\u{0149}' {
            return upper;
        }
        let mut chars = upper.chars();
        let head = chars.next().expect("non-empty");
        let mut out = head.to_string();
        out.push_str(&lowercase(chars.as_str()));
        return out;
    }
    lj_library::kt::uppercase_char(c).to_string()
}

/// `dominantSemanticGenre`: the higher-scoring calibrated genre, if it clears its threshold.
fn dominant_semantic_genre(semantics: Option<&TrackSemantics>) -> Option<SemanticGenre> {
    let semantics = semantics?;
    let mut best: Option<SemanticGenre> = None;
    for genre in SEMANTIC_GENRES {
        let p = semantics.probability(genre.label);
        if best.is_none_or(|b| {
            kotlin_float_compare(p, semantics.probability(b.label)) == std::cmp::Ordering::Greater
        }) {
            best = Some(genre);
        }
    }
    best.filter(|g| semantics.probability(g.label) >= g.threshold)
}

/// `Double.compareTo`.
fn kotlin_double_compare(a: f64, b: f64) -> std::cmp::Ordering {
    match (a.is_nan(), b.is_nan()) {
        (true, true) => std::cmp::Ordering::Equal,
        (true, false) => std::cmp::Ordering::Greater,
        (false, true) => std::cmp::Ordering::Less,
        (false, false) => a.total_cmp(&b),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn track(
        id: &str,
        genre: Option<&str>,
        artist: Option<&str>,
        year: Option<i32>,
    ) -> TrackDescriptor {
        TrackDescriptor {
            genre: genre.map(str::to_string),
            artist: artist.map(str::to_string),
            year,
            ..TrackDescriptor::new(id)
        }
    }

    #[test]
    fn a_genre_world_takes_covers_of_its_own_family_only() {
        let world = LibraryWorld::new("Rock", vec![track("r", Some("Rock"), None, None)]);
        assert!(world.supports_name(&track("c", Some("Rock"), None, None)));
        assert!(!world.supports_name(&track("j", Some("Jazz"), None, None)));
        assert!(!world.supports_name(&track("u", None, None, None)));
    }

    #[test]
    fn a_decade_in_the_name_binds_the_cover_to_it() {
        let world = LibraryWorld::new(
            "Rock \u{2022} 1990s",
            vec![track("r", Some("Rock"), None, Some(1994))],
        );
        assert_eq!(world.disambiguation_suffix(), None);
        assert!(world.supports_name(&track("a", Some("Rock"), None, Some(1999))));
        assert!(!world.supports_name(&track("b", Some("Rock"), None, Some(2004))));
    }

    #[test]
    fn an_artist_qualifier_binds_the_cover_to_that_artist() {
        let world = LibraryWorld::new(
            "Rock \u{2022} Muse",
            vec![track("r", Some("Rock"), Some("Muse"), None)],
        );
        assert_eq!(world.disambiguation_suffix(), Some("Muse"));
        assert!(world.supports_name(&track("a", Some("Rock"), Some(" muse "), None)));
        assert!(!world.supports_name(&track("b", Some("Rock"), Some("Queen"), None)));
    }

    #[test]
    fn an_artist_world_needs_a_named_artist() {
        let world = LibraryWorld::new("Muse", vec![track("r", None, Some("Muse"), None)])
            .with_source(LibraryWorldNameSource::Artist);
        assert!(world.supports_name(&track("a", None, Some("MUSE"), None)));
        assert!(!world.supports_name(&track("b", None, Some("Various Artists"), None)));
    }

    #[test]
    fn generic_playlist_and_album_names_take_any_cover() {
        for source in [
            LibraryWorldNameSource::Generic,
            LibraryWorldNameSource::Playlist,
            LibraryWorldNameSource::Album,
            LibraryWorldNameSource::Semantic,
        ] {
            let world =
                LibraryWorld::new("x \u{2022} y", vec![track("r", Some("Rock"), None, None)])
                    .with_source(source);
            assert!(
                world.supports_name(&track("j", Some("Jazz"), None, None)),
                "{source:?}"
            );
        }
    }

    #[test]
    fn a_blend_takes_either_family() {
        let mut world = LibraryWorld::new(
            "Rock + Pop \u{2022} Mix",
            vec![track("r", Some("Rock"), None, None)],
        )
        .with_source(LibraryWorldNameSource::GenreBlend);
        world.blend_families = vec!["rock".into(), "pop".into()];
        assert!(world.supports_name(&track("p", Some("Pop"), None, None)));
        assert!(!world.supports_name(&track("j", Some("Jazz"), None, None)));
    }

    #[test]
    fn names_round_trip() {
        for s in ["GENRE", "MAJOR_FAMILIES", "LEADING_STYLE"] {
            assert_eq!(
                LibraryWorldNameSource::from_name(s).map(|x| x.name()),
                Some(s)
            );
        }
        assert_eq!(
            LibraryWorldContent::from_name("SOUND_EFFECTS").map(|x| x.name()),
            Some("SOUND_EFFECTS")
        );
        assert_eq!(
            LibraryWorldSemanticTitle::from_name("SPOKEN_AUDIO").map(|x| x.name()),
            Some("SPOKEN_AUDIO")
        );
    }
}

#[cfg(test)]
#[path = "library_worlds_tests.rs"]
pub(crate) mod discover_tests;

#[cfg(test)]
#[path = "library_world_naming_tests.rs"]
mod naming_tests;

#[cfg(test)]
#[path = "genre_blend_worlds_tests.rs"]
mod genre_blend_tests;
