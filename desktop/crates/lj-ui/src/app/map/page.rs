// Copyright (c) 2026 LatentJam Project
// SPDX-License-Identifier: Apache-2.0

//! What the Map draws (MapTab.kt's `MapPage`, `MapDot`, `MapDotIndex` and its pure helpers): one
//! dot per laid-out track, the regions behind them with their names, label centres and macro
//! labels, and the listening facts the lenses paint. Built off the window's thread when the
//! layout, the regions, the library or the listening history change; the geometry is kept when
//! only the listening changed (`MapPageCache`).
//!
//! Coordinates: the service's layout is the phone's normalized box. The page re-normalizes it to
//! the box around the dots (`x`, `y` in `0..=1` of that box) and keeps the box's `aspect`, so the
//! canvas fits the cloud with one scale on both axes instead of stretching it to the canvas as
//! the phone does (a desktop canvas is wide; a stretched map reads as squashed).

use std::collections::{HashMap, HashSet};
use std::sync::{Arc, Mutex};

use lj_history::library_stats::{LibraryListening, RegionListening};
use lj_history::linked::LinkedMap;
use lj_history::types::{TrackId as HistoryId, TrackStats};
use lj_smart::cluster::{LibraryWorld, LibraryWorldNameSource, LibraryWorldSemanticTitle};
use lj_smart_service::map::{MapLayout, MapSnapshot};

use super::labels::{build_macro_labels, MacroLabel};

/// [`MapDot::region`] of a track no region claimed (`MapDot.NO_REGION`).
pub const NO_REGION: i32 = -1;

/// No library song behind a dot (a track the layout has that the library lost).
pub const NO_SONG: u32 = u32::MAX;

/// One track's position and listening signal (`MapDot`).
#[derive(Clone, Debug, PartialEq)]
pub struct MapDot {
    pub id: Arc<str>,
    pub x: f32,
    pub y: f32,
    /// The region that claimed this track, or [`NO_REGION`].
    pub region: i32,
    pub plays: i32,
    pub skip_rate: f32,
    /// The starts that were not skipped: what the Plays lens shades by.
    pub listens: i32,
    /// The library song (`Lib::songs` index), [`NO_SONG`] when there is none.
    pub song: u32,
}

impl MapDot {
    pub fn claimed(&self) -> bool {
        self.region != NO_REGION
    }

    pub fn song(&self) -> Option<usize> {
        (self.song != NO_SONG).then_some(self.song as usize)
    }
}

// ----- the transform shared by drawing, hit tests and labels -----

/// `screenPoint`: where a normalized point lands on a `width` × `height` plot zoomed and panned.
pub fn screen_point(
    x: f32,
    y: f32,
    width: f32,
    height: f32,
    zoom: f32,
    pan_x: f32,
    pan_y: f32,
) -> (f32, f32) {
    (x * width * zoom + pan_x, y * height * zoom + pan_y)
}

/// `MapViewport`: zoom and pan (plot pixels). The phone's viewport, kept with its tests; the
/// desktop's own is [`super::view`].
#[cfg(test)]
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct MapViewport {
    pub zoom: f32,
    pub pan_x: f32,
    pub pan_y: f32,
}

/// The phone's zoom range.
pub const MIN_ZOOM: f32 = 1.0;
pub const MAX_ZOOM: f32 = 6.0;

/// `transformMapViewport`: keeps the point under `centroid` fixed while zooming by `gesture_zoom`,
/// moves by `pan`, then keeps the map covering its plot.
#[cfg(test)]
pub fn transform_map_viewport(
    current: MapViewport,
    centroid: (f32, f32),
    pan: (f32, f32),
    gesture_zoom: f32,
    width: f32,
    height: f32,
) -> MapViewport {
    let zoom = (current.zoom * gesture_zoom).clamp(MIN_ZOOM, MAX_ZOOM);
    let ratio = zoom / current.zoom;
    let clamp = |v: f32, lo: f32| v.max(lo).min(0.0);
    MapViewport {
        zoom,
        pan_x: clamp(
            centroid.0 - (centroid.0 - current.pan_x) * ratio + pan.0,
            width * (1.0 - zoom),
        ),
        pan_y: clamp(
            centroid.1 - (centroid.1 - current.pan_y) * ratio + pan.1,
            height * (1.0 - zoom),
        ),
    }
}

/// `nearest`: the dot nearest `tap` within `hit_radius_px`, by a full scan (the reference the
/// indexed search below is checked against).
#[cfg(test)]
#[allow(clippy::too_many_arguments)]
pub fn nearest(
    dots: &[MapDot],
    tap: (f32, f32),
    width: f32,
    height: f32,
    zoom: f32,
    pan_x: f32,
    pan_y: f32,
    hit_radius_px: f32,
) -> Option<usize> {
    let mut best = None;
    let mut best_distance = f32::MAX;
    for (i, dot) in dots.iter().enumerate() {
        let (x, y) = screen_point(dot.x, dot.y, width, height, zoom, pan_x, pan_y);
        let d = (x - tap.0).powi(2) + (y - tap.1).powi(2);
        if d < best_distance {
            best_distance = d;
            best = Some(i);
        }
    }
    best.filter(|_| best_distance < hit_radius_px * hit_radius_px)
}

/// `nearestRegionTo`: the region whose centre an unclaimed dot sits closest to (selection only).
pub fn nearest_region_to(dot: &MapDot, centroids: &[(i32, [f32; 2])]) -> Option<i32> {
    let mut best: Option<(i32, f32)> = None;
    for (region, c) in centroids {
        let d = (dot.x - c[0]).powi(2) + (dot.y - c[1]).powi(2);
        if best.is_none_or(|(_, b)| d < b) {
            best = Some((*region, d));
        }
    }
    best.map(|(r, _)| r)
}

/// `largestRegionCentroids`: the median centre of each of the `limit` largest regions (claimed
/// dots only), largest first; equal sizes keep their first-seen order.
pub fn largest_region_centroids(dots: &[MapDot], limit: usize) -> Vec<(i32, [f32; 2])> {
    let mut order: Vec<i32> = Vec::new();
    let mut members: HashMap<i32, (Vec<f32>, Vec<f32>)> = HashMap::new();
    for d in dots.iter().filter(|d| d.claimed()) {
        let e = members.entry(d.region).or_insert_with(|| {
            order.push(d.region);
            (Vec::new(), Vec::new())
        });
        e.0.push(d.x);
        e.1.push(d.y);
    }
    // Stable: ties keep first-seen order (Kotlin's sortedByDescending).
    order.sort_by_key(|r| std::cmp::Reverse(members[r].0.len()));
    order
        .into_iter()
        .take(limit)
        .map(|r| {
            let (xs, ys) = members.remove(&r).unwrap_or_default();
            (r, [median(xs), median(ys)])
        })
        .collect()
}

/// The middle value, averaging the two middle ones of an even count.
fn median(mut values: Vec<f32>) -> f32 {
    if values.is_empty() {
        return 0.0;
    }
    values.sort_by(f32::total_cmp);
    let m = values.len() / 2;
    if values.len() % 2 == 1 {
        values[m]
    } else {
        (values[m - 1] + values[m]) / 2.0
    }
}

/// `regionDisplayNames`: semantic titles localized, generic regions called `discovery`, and every
/// repeated name (case and outer spaces ignored) numbered in region order, never colliding with a
/// literal numbered name.
pub fn region_display_names(
    regions: &[LibraryWorld],
    discovery: &str,
    semantic: &HashMap<LibraryWorldSemanticTitle, String>,
) -> Vec<String> {
    let base: Vec<String> = regions
        .iter()
        .map(|w| {
            match w.semantic_title {
                Some(t) => semantic
                    .get(&t)
                    .map_or(w.name.as_str(), String::as_str)
                    .to_string(),
                None if w.name_source == LibraryWorldNameSource::Generic => discovery.to_string(),
                None => w.name.clone(),
            }
            .trim()
            .to_string()
        })
        .collect();
    let mut counts: HashMap<String, usize> = HashMap::new();
    for n in &base {
        *counts.entry(n.to_lowercase()).or_default() += 1;
    }
    let mut ordinals: HashMap<String, usize> = HashMap::new();
    let mut used: HashSet<String> = HashSet::new();
    base.into_iter()
        .map(|name| {
            let key = name.to_lowercase();
            if counts[&key] == 1 {
                used.insert(key);
                return name;
            }
            let mut ordinal = ordinals.get(&key).copied().unwrap_or(0);
            let candidate = loop {
                ordinal += 1;
                let c = format!("{name} {ordinal}");
                let lower = c.to_lowercase();
                if !counts.contains_key(&lower) && !used.contains(&lower) {
                    break c;
                }
            };
            ordinals.insert(key, ordinal);
            used.insert(candidate.to_lowercase());
            candidate
        })
        .collect()
}

/// `unplayedHeadlineRegion`: the darkest region when it is named and still holds unplayed tracks.
pub fn unplayed_headline_region<'a>(
    listening: &'a LibraryListening,
    names: &[String],
) -> Option<&'a RegionListening> {
    let region = listening.darkest_region?;
    if names
        .get(usize::try_from(region).ok()?)
        .is_none_or(|n| n.trim().is_empty())
    {
        return None;
    }
    listening
        .regions
        .iter()
        .find(|r| r.region == region)
        .filter(|r| r.never_played > 0)
}

/// `regionAccessibilityActions` without the phone's platform cap: the regions the panel can
/// honestly select (those with listening data and a name), each once, in listening order. The
/// region selector and Tab walk this list.
pub fn region_choices(listening: &LibraryListening, names: &[String]) -> Vec<i32> {
    let mut seen = HashSet::new();
    listening
        .regions
        .iter()
        .map(|r| r.region)
        .filter(|&r| {
            usize::try_from(r)
                .ok()
                .and_then(|i| names.get(i))
                .is_some_and(|n| !n.trim().is_empty())
                && seen.insert(r)
        })
        .collect()
}

/// `mapFocusPending`: whether the "Show on the Map" request numbered `request` is still to be
/// acted on; `applied` is the last that was.
pub fn map_focus_pending(request: u64, applied: u64) -> bool {
    request != applied
}

// ----- the spatial index -----

const GRID_SIDE: usize = 16;

/// `MapDotIndex`: a 16 × 16 grid over the normalized box. Queries keep the original dot order (so
/// overlapping marks keep their paint order); a pan within the same cells reuses the last answer.
pub struct DotIndex {
    offsets: Vec<u32>,
    entries: Vec<u32>,
    all: Arc<[u32]>,
    cache: Mutex<Option<CellsSeen>>,
}

/// The cell range of the last query and its answer.
type CellsSeen = ([usize; 4], Arc<[u32]>);

impl std::fmt::Debug for DotIndex {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "DotIndex({} dots)", self.all.len())
    }
}

fn cell(value: f32) -> usize {
    // Kotlin's toInt: toward zero, NaN to 0; then coerced into the grid.
    ((value * GRID_SIDE as f32) as i64).clamp(0, GRID_SIDE as i64 - 1) as usize
}

impl DotIndex {
    pub fn new(dots: &[MapDot]) -> DotIndex {
        let valid: Vec<u32> = (0..dots.len() as u32)
            .filter(|&i| dots[i as usize].x.is_finite() && dots[i as usize].y.is_finite())
            .collect();
        let bucket = |d: &MapDot| cell(d.y) * GRID_SIDE + cell(d.x);
        let mut offsets = vec![0u32; GRID_SIDE * GRID_SIDE + 1];
        for &i in &valid {
            offsets[bucket(&dots[i as usize]) + 1] += 1;
        }
        for i in 1..offsets.len() {
            offsets[i] += offsets[i - 1];
        }
        let mut next = offsets.clone();
        let mut entries = vec![0u32; valid.len()];
        for &i in &valid {
            let b = bucket(&dots[i as usize]);
            entries[next[b] as usize] = i;
            next[b] += 1;
        }
        DotIndex {
            offsets,
            entries,
            all: Arc::from(valid),
            cache: Mutex::new(None),
        }
    }

    /// `visibleIndices` on a `width` × `height` canvas that is the plot itself.
    pub fn visible_indices(
        &self,
        width: f32,
        height: f32,
        zoom: f32,
        pan_x: f32,
        pan_y: f32,
        padding: f32,
    ) -> Arc<[u32]> {
        self.visible_in(
            [0.0, 0.0, width, height],
            width,
            height,
            zoom,
            pan_x,
            pan_y,
            padding,
        )
    }

    /// Candidates for the dots whose circles (up to `padding` wide) reach into `area` (left, top,
    /// right, bottom, in plot pixels; wider than the plot when the canvas has room around it).
    #[allow(clippy::too_many_arguments)]
    pub fn visible_in(
        &self,
        area: [f32; 4],
        width: f32,
        height: f32,
        zoom: f32,
        pan_x: f32,
        pan_y: f32,
        padding: f32,
    ) -> Arc<[u32]> {
        if width <= 0.0 || height <= 0.0 || zoom <= 0.0 || area[2] <= area[0] {
            return Arc::from(Vec::new());
        }
        let left = cell((area[0] - pan_x - padding) / (width * zoom));
        let top = cell((area[1] - pan_y - padding) / (height * zoom));
        let right = cell((area[2] - pan_x + padding) / (width * zoom));
        let bottom = cell((area[3] - pan_y + padding) / (height * zoom));
        if left == 0 && top == 0 && right == GRID_SIDE - 1 && bottom == GRID_SIDE - 1 {
            return self.all.clone();
        }
        let key = [left, top, right, bottom];
        let mut cache = self.cache.lock().unwrap_or_else(|e| e.into_inner());
        if let Some((k, v)) = cache.as_ref() {
            if *k == key {
                return v.clone();
            }
        }
        let mut visible = Vec::new();
        for row in top..=bottom {
            let start = self.offsets[row * GRID_SIDE + left] as usize;
            let end = self.offsets[row * GRID_SIDE + right + 1] as usize;
            visible.extend_from_slice(&self.entries[start..end]);
        }
        visible.sort_unstable();
        let v: Arc<[u32]> = Arc::from(visible);
        *cache = Some((key, v.clone()));
        v
    }

    /// [`nearest`] through the grid: the same answer (the lower index on a tie, as the scan's
    /// strict comparison keeps), looking only at the cells within reach.
    #[allow(clippy::too_many_arguments)]
    pub fn nearest(
        &self,
        dots: &[MapDot],
        tap: (f32, f32),
        width: f32,
        height: f32,
        zoom: f32,
        pan_x: f32,
        pan_y: f32,
        hit_radius_px: f32,
    ) -> Option<usize> {
        if width <= 0.0 || height <= 0.0 || zoom <= 0.0 {
            return None;
        }
        let sx = width * zoom;
        let sy = height * zoom;
        let left = cell((tap.0 - hit_radius_px - pan_x) / sx);
        let right = cell((tap.0 + hit_radius_px - pan_x) / sx);
        let top = cell((tap.1 - hit_radius_px - pan_y) / sy);
        let bottom = cell((tap.1 + hit_radius_px - pan_y) / sy);
        let mut best: Option<(usize, f32)> = None;
        for row in top..=bottom {
            let start = self.offsets[row * GRID_SIDE + left] as usize;
            let end = self.offsets[row * GRID_SIDE + right + 1] as usize;
            for &i in &self.entries[start..end] {
                let i = i as usize;
                let d = &dots[i];
                let (x, y) = screen_point(d.x, d.y, width, height, zoom, pan_x, pan_y);
                let dist = (x - tap.0).powi(2) + (y - tap.1).powi(2);
                let better = match best {
                    None => true,
                    Some((bi, bd)) => dist < bd || (dist == bd && i < bi),
                };
                if better {
                    best = Some((i, dist));
                }
            }
        }
        best.filter(|&(_, d)| d < hit_radius_px * hit_radius_px)
            .map(|(i, _)| i)
    }
}

// ----- the page -----

/// What stays while only the listening changes: positions, membership, names, label centres,
/// macro labels, the grid (`MapPageGeometry`).
#[derive(Debug)]
pub struct Geometry {
    /// Where each dot is (re-normalized to the box around the cloud), its region and its song.
    pub xy: Vec<[f32; 2]>,
    pub ids: Vec<Arc<str>>,
    pub region_of: Vec<i32>,
    pub songs: Vec<u32>,
    /// Width over height of the box around the cloud.
    pub aspect: f32,
    pub names: Vec<String>,
    pub regions: Arc<[LibraryWorld]>,
    /// Library songs of each region, in the world's order (its representative first).
    pub region_songs: Vec<Arc<[usize]>>,
    pub centroids: Vec<(i32, [f32; 2])>,
    pub macros: Vec<MacroLabel>,
    pub outside: usize,
    pub index: DotIndex,
    /// Dot of each track id.
    pub by_id: HashMap<Arc<str>, u32>,
}

/// The page as drawn (`MapPage`): the geometry and this moment's listening facts.
#[derive(Debug)]
pub struct MapModel {
    /// Unique to this page: what a picture or the labels were made for.
    pub serial: u64,
    pub geometry: Arc<Geometry>,
    pub dots: Vec<MapDot>,
    pub listening: LibraryListening,
}

impl MapModel {
    pub fn names(&self) -> &[String] {
        &self.geometry.names
    }

    pub fn name(&self, region: i32) -> &str {
        usize::try_from(region)
            .ok()
            .and_then(|i| self.geometry.names.get(i))
            .map_or("", String::as_str)
    }

    /// `largestRegion`: the region with the most tracks (0 when none).
    pub fn largest_region(&self) -> i32 {
        let mut best: Option<&RegionListening> = None;
        for r in &self.listening.regions {
            if best.is_none_or(|b| r.track_count > b.track_count) {
                best = Some(r);
            }
        }
        best.map_or(0, |r| r.region)
    }

    pub fn region(&self, region: i32) -> Option<&RegionListening> {
        self.listening.regions.iter().find(|r| r.region == region)
    }

    pub fn dot_of(&self, id: &str) -> Option<usize> {
        self.geometry.by_id.get(id).map(|&i| i as usize)
    }
}

/// Builds the geometry: the layout's points re-normalized to their box, each tagged with the
/// region that claimed it (region ids are indices into `worlds`) and its library song.
pub fn geometry(
    layout: &MapLayout,
    worlds: &Arc<[LibraryWorld]>,
    songs: &dyn Fn(&str) -> Option<usize>,
    discovery: &str,
) -> Geometry {
    let n = layout.ids.len().min(layout.xy.len());
    let mut region_of_id: HashMap<&str, i32> = HashMap::new();
    for (i, w) in worlds.iter().enumerate() {
        for t in &w.tracks {
            region_of_id.entry(t.id.as_str()).or_insert(i as i32);
        }
    }
    // The box around the finite points; a point (or none) gets a unit box around it.
    let (mut x0, mut y0, mut x1, mut y1) = (f32::MAX, f32::MAX, f32::MIN, f32::MIN);
    for p in layout.xy.iter().take(n) {
        if p[0].is_finite() && p[1].is_finite() {
            x0 = x0.min(p[0]);
            x1 = x1.max(p[0]);
            y0 = y0.min(p[1]);
            y1 = y1.max(p[1]);
        }
    }
    if x0 > x1 {
        (x0, y0, x1, y1) = (0.0, 0.0, 1.0, 1.0);
    }
    // A thin cloud still gets some height (and width): a fifth of the other side at least.
    let (mut bw, mut bh) = (x1 - x0, y1 - y0);
    let floor = bw.max(bh) * 0.2;
    if bw.max(bh) <= 1e-6 {
        (bw, bh) = (1.0, 1.0);
    } else {
        bw = bw.max(floor);
        bh = bh.max(floor);
    }
    let (cx, cy) = ((x0 + x1) / 2.0, (y0 + y1) / 2.0);
    let xy: Vec<[f32; 2]> = layout
        .xy
        .iter()
        .take(n)
        .map(|p| [(p[0] - cx) / bw + 0.5, (p[1] - cy) / bh + 0.5])
        .collect();
    let ids: Vec<Arc<str>> = layout
        .ids
        .iter()
        .take(n)
        .map(|s| Arc::from(s.as_str()))
        .collect();
    let region_of: Vec<i32> = ids
        .iter()
        .map(|id| region_of_id.get(&**id).copied().unwrap_or(NO_REGION))
        .collect();
    let song_of: Vec<u32> = ids
        .iter()
        .map(|id| songs(id).map_or(NO_SONG, |s| s as u32))
        .collect();
    let by_id = ids
        .iter()
        .enumerate()
        .map(|(i, id)| (id.clone(), i as u32))
        .collect();
    let names = region_display_names(worlds, discovery, &HashMap::new());
    let region_songs = worlds
        .iter()
        .map(|w| w.tracks.iter().filter_map(|t| songs(&t.id)).collect())
        .collect();
    let plain: Vec<MapDot> = (0..n)
        .map(|i| MapDot {
            id: ids[i].clone(),
            x: xy[i][0],
            y: xy[i][1],
            region: region_of[i],
            plays: 0,
            skip_rate: 0.0,
            listens: 0,
            song: song_of[i],
        })
        .collect();
    let centroids = largest_region_centroids(&plain, usize::MAX);
    let macros = build_macro_labels(worlds, &centroids);
    let outside = plain.iter().filter(|d| !d.claimed()).count();
    let index = DotIndex::new(&plain);
    Geometry {
        xy,
        ids,
        region_of,
        songs: song_of,
        aspect: (bw / bh).clamp(0.2, 5.0),
        names,
        regions: worlds.clone(),
        region_songs,
        centroids,
        macros,
        outside,
        index,
        by_id,
    }
}

/// The page over `geometry` with the listening `stats` (`MapPageCache.page`).
pub fn model(geometry: Arc<Geometry>, stats: &LinkedMap<HistoryId, TrackStats>) -> MapModel {
    let g = &geometry;
    let dots: Vec<MapDot> = (0..g.ids.len())
        .map(|i| {
            let s = stats.get(&HistoryId(g.ids[i].clone()));
            MapDot {
                id: g.ids[i].clone(),
                x: g.xy[i][0],
                y: g.xy[i][1],
                region: g.region_of[i],
                plays: s.map_or(0, |s| s.plays),
                skip_rate: match s {
                    Some(s) if s.plays != 0 => s.skips as f32 / s.plays as f32,
                    _ => 0.0,
                },
                listens: s.map_or(0, |s| s.listens),
                song: g.songs[i],
            }
        })
        .collect();
    // Region membership as the listening facts count it: every claimed member of a region,
    // drawn or not, keyed by the region's index.
    let mut region_of: LinkedMap<HistoryId, i32> = LinkedMap::new();
    for (i, w) in g.regions.iter().enumerate() {
        for t in &w.tracks {
            region_of.insert(HistoryId::new(&t.id), i as i32);
        }
    }
    let listening = lj_history::library_stats::summarize(&region_of, stats);
    static SERIAL: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(1);
    MapModel {
        serial: SERIAL.fetch_add(1, std::sync::atomic::Ordering::Relaxed),
        geometry,
        dots,
        listening,
    }
}

/// What a snapshot holds that the page is built from, compared by identity, never by value.
/// Weak references: they keep no layout or library alive, yet no other one can take the same
/// address while the key is held.
#[derive(Clone, Debug)]
pub struct GeometryKey {
    layout: std::sync::Weak<MapLayout>,
    worlds: std::sync::Weak<[LibraryWorld]>,
    library: std::sync::Weak<crate::app::library::Lib>,
}

impl PartialEq for GeometryKey {
    fn eq(&self, o: &Self) -> bool {
        self.layout.ptr_eq(&o.layout)
            && self.worlds.ptr_eq(&o.worlds)
            && self.library.ptr_eq(&o.library)
    }
}

impl GeometryKey {
    pub fn of(
        snapshot: &MapSnapshot,
        library: &Arc<crate::app::library::Lib>,
    ) -> Option<GeometryKey> {
        let layout = snapshot.layout.as_ref()?;
        Some(GeometryKey {
            layout: Arc::downgrade(layout),
            worlds: Arc::downgrade(&snapshot.map_regions),
            library: Arc::downgrade(library),
        })
    }
}
