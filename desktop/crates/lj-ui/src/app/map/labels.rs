// Copyright (c) 2026 LatentJam Project
// SPDX-License-Identifier: Apache-2.0

//! Region names on the map (MapLabelHierarchy.kt and MapTab.kt's label placement): coarse family
//! labels over nearby regions of one musical family at overview zoom that give way to the
//! regions' own names closer in, placed in priority order, clamped inside the view and dropped
//! where they would collide. Painting and clicking read the same placements.

use std::collections::{HashMap, HashSet};
use std::sync::Mutex;

use lj_smart::cluster::track_clustering::MIN_CLUSTER_SIZE;
use lj_smart::cluster::{LibraryWorld, LibraryWorldNameSource};
use lj_smart::text::genres;

use super::page::screen_point;

/// `MapMacroLabel`: one name over two or more nearby regions of a family, shown below `split_zoom`.
#[derive(Clone, Debug, PartialEq)]
pub struct MacroLabel {
    pub name: String,
    pub primary_region: i32,
    pub child_regions: Vec<i32>,
    pub center: [f32; 2],
    pub total_tracks: usize,
    pub split_zoom: f32,
}

const MAX_MACRO_SPATIAL_DIAMETER: f32 = 0.40;
const MIN_OVERVIEW_STANDALONE_TRACKS: usize = 25;
const MID_OVERVIEW_STANDALONE_TRACKS: usize = 15;
const TINY_STANDALONE_MIN_ZOOM: f32 = 1.85;
const MID_STANDALONE_MIN_ZOOM: f32 = 1.45;

fn distance(a: [f32; 2], b: [f32; 2]) -> f32 {
    (a[0] - b[0]).hypot(a[1] - b[1])
}

/// Kotlin's `replaceFirstChar { titlecase }`.
fn capitalized(s: &str) -> String {
    let mut chars = s.chars();
    match chars.next() {
        Some(c) => c.to_uppercase().chain(chars).collect(),
        None => String::new(),
    }
}

/// The first key with the most votes (Kotlin's `maxByOrNull` over insertion order).
fn top_vote<'a>(order: &'a [String], votes: &HashMap<String, usize>) -> Option<(&'a str, usize)> {
    let mut best: Option<(&str, usize)> = None;
    for k in order {
        let v = votes[k];
        if best.is_none_or(|(_, b)| v > b) {
            best = Some((k, v));
        }
    }
    best
}

/// `macroFamilyTitle`: the family most of a region's tracks share, as the tags spell it.
fn macro_family_title(world: &LibraryWorld) -> Option<String> {
    if world.name_source == LibraryWorldNameSource::Generic || world.semantic_title.is_some() {
        return None;
    }
    let mut order = Vec::new();
    let mut votes: HashMap<String, usize> = HashMap::new();
    let mut display: HashMap<String, String> = HashMap::new();
    for t in &world.tracks {
        for raw in genres::raw_list(t.genre.as_deref()) {
            let Some(family) = genres::normalize(Some(&raw)) else {
                continue;
            };
            let v = votes.entry(family.clone()).or_insert_with(|| {
                order.push(family.clone());
                0
            });
            *v += 1;
            if genres::alias_family(Some(&raw)).is_none() && !display.contains_key(&family) {
                display.insert(family, raw);
            }
        }
    }
    let (key, count) = top_vote(&order, &votes)?;
    let floor = MIN_CLUSTER_SIZE.max(world.tracks.len() * 35 / 100);
    if count < floor {
        return None;
    }
    Some(
        display
            .get(key)
            .cloned()
            .unwrap_or_else(|| capitalized(key)),
    )
}

/// `secondaryMacroLabel`: what sets one of two same-named families apart.
fn secondary_macro_label(macro_: &MacroLabel, regions: &[LibraryWorld]) -> Option<String> {
    let base = macro_.name.to_lowercase();
    let mut family_order = Vec::new();
    let mut family_votes: HashMap<String, usize> = HashMap::new();
    let mut family_display: HashMap<String, String> = HashMap::new();
    let mut raw_order: Vec<String> = Vec::new();
    let mut raw_votes: HashMap<String, (String, usize)> = HashMap::new();
    for &region in &macro_.child_regions {
        let Some(world) = usize::try_from(region).ok().and_then(|i| regions.get(i)) else {
            continue;
        };
        for t in &world.tracks {
            for raw in genres::raw_list(t.genre.as_deref()) {
                let lower = raw.to_lowercase();
                if let Some(family) = genres::normalize(Some(&raw)) {
                    if family != base {
                        *family_votes.entry(family.clone()).or_insert_with(|| {
                            family_order.push(family.clone());
                            0
                        }) += 1;
                        if genres::alias_family(Some(&raw)).is_none()
                            && !family_display.contains_key(&family)
                        {
                            family_display.insert(family, raw.clone());
                        }
                    }
                }
                if lower != base {
                    let e = raw_votes.entry(lower.clone()).or_insert_with(|| {
                        raw_order.push(lower);
                        (raw.clone(), 0)
                    });
                    e.1 += 1;
                }
            }
        }
    }
    if let Some((key, count)) = top_vote(&family_order, &family_votes) {
        if count >= MIN_CLUSTER_SIZE {
            return Some(
                family_display
                    .get(key)
                    .cloned()
                    .unwrap_or_else(|| capitalized(key)),
            );
        }
    }
    let mut best: Option<&(String, usize)> = None;
    for k in &raw_order {
        let v = &raw_votes[k];
        if v.1 >= MIN_CLUSTER_SIZE && best.is_none_or(|b| v.1 > b.1) {
            best = Some(v);
        }
    }
    best.map(|b| b.0.clone())
}

/// `buildMapMacroLabels`.
pub fn build_macro_labels(
    regions: &[LibraryWorld],
    centroids: &[(i32, [f32; 2])],
) -> Vec<MacroLabel> {
    if regions.len() < 2 || centroids.is_empty() {
        return Vec::new();
    }
    let center_of: HashMap<i32, [f32; 2]> = centroids.iter().copied().collect();
    struct Leaf {
        region: i32,
        center: [f32; 2],
        tracks: usize,
        key: String,
        display: String,
    }
    let mut family_order: Vec<String> = Vec::new();
    let mut by_family: HashMap<String, Vec<Leaf>> = HashMap::new();
    for (region, world) in regions.iter().enumerate() {
        let Some(&center) = center_of.get(&(region as i32)) else {
            continue;
        };
        let Some(family) = macro_family_title(world) else {
            continue;
        };
        let key = family.to_lowercase();
        by_family
            .entry(key.clone())
            .or_insert_with(|| {
                family_order.push(key.clone());
                Vec::new()
            })
            .push(Leaf {
                region: region as i32,
                center,
                tracks: world.tracks.len(),
                key,
                display: family,
            });
    }
    let mut macros = Vec::new();
    for family in &family_order {
        let mut sorted = by_family.remove(family).unwrap_or_default();
        if sorted.len() < 2 {
            continue;
        }
        sorted.sort_by_key(|l| std::cmp::Reverse(l.tracks));
        let display = sorted
            .iter()
            .find(|l| l.display != l.key)
            .unwrap_or(&sorted[0])
            .display
            .clone();
        let mut assigned = vec![false; sorted.len()];
        for seed in 0..sorted.len() {
            if assigned[seed] {
                continue;
            }
            assigned[seed] = true;
            let mut group = vec![seed];
            for cand in 0..sorted.len() {
                if assigned[cand] {
                    continue;
                }
                if group.iter().all(|&m| {
                    distance(sorted[m].center, sorted[cand].center) <= MAX_MACRO_SPATIAL_DIAMETER
                }) {
                    assigned[cand] = true;
                    group.push(cand);
                }
            }
            if group.len() < 2 {
                continue;
            }
            let total = group
                .iter()
                .map(|&i| sorted[i].tracks)
                .sum::<usize>()
                .max(1);
            let wx = group
                .iter()
                .map(|&i| sorted[i].center[0] as f64 * sorted[i].tracks as f64)
                .sum::<f64>()
                / total as f64;
            let wy = group
                .iter()
                .map(|&i| sorted[i].center[1] as f64 * sorted[i].tracks as f64)
                .sum::<f64>()
                / total as f64;
            let mut span = 0f32;
            for (a, &i) in group.iter().enumerate() {
                for &j in &group[a + 1..] {
                    span = span.max(distance(sorted[i].center, sorted[j].center));
                }
            }
            let mut children = Vec::new();
            for &i in &group {
                if !children.contains(&sorted[i].region) {
                    children.push(sorted[i].region);
                }
            }
            macros.push(MacroLabel {
                name: display.clone(),
                primary_region: sorted[group[0]].region,
                child_regions: children,
                center: [wx as f32, wy as f32],
                total_tracks: total,
                split_zoom: (0.44 / span.max(0.14)).clamp(1.65, 2.65),
            });
        }
    }
    macros.sort_by_key(|m| std::cmp::Reverse(m.total_tracks));
    let mut counts: HashMap<String, usize> = HashMap::new();
    for m in &macros {
        *counts.entry(m.name.to_lowercase()).or_default() += 1;
    }
    if counts.values().any(|&c| c > 1) {
        let mut used: HashSet<String> = macros.iter().map(|m| m.name.to_lowercase()).collect();
        let mut seen = HashSet::new();
        for m in &mut macros {
            let key = m.name.to_lowercase();
            if counts[&key] <= 1 || seen.insert(key) {
                continue;
            }
            let Some(secondary) = secondary_macro_label(m, regions) else {
                continue;
            };
            let candidate = format!("{} / {secondary}", m.name);
            if used.insert(candidate.to_lowercase()) {
                m.name = candidate;
            }
        }
    }
    macros
}

/// `standaloneMinZoom`: small and generic regions without a family label wait for closer zoom.
pub fn standalone_min_zoom(world: Option<&LibraryWorld>) -> f32 {
    match world {
        None => 1.0,
        Some(w) if w.name_source == LibraryWorldNameSource::Generic => TINY_STANDALONE_MIN_ZOOM,
        Some(w) if w.tracks.len() < MID_OVERVIEW_STANDALONE_TRACKS => TINY_STANDALONE_MIN_ZOOM,
        Some(w) if w.tracks.len() < MIN_OVERVIEW_STANDALONE_TRACKS => MID_STANDALONE_MIN_ZOOM,
        Some(_) => 1.0,
    }
}

// ----- placement -----

/// An axis-aligned box (Compose's `Rect` semantics: right and bottom exclusive).
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Rect {
    pub left: f32,
    pub top: f32,
    pub right: f32,
    pub bottom: f32,
}

impl Rect {
    pub fn new(left: f32, top: f32, width: f32, height: f32) -> Rect {
        Rect {
            left,
            top,
            right: left + width,
            bottom: top + height,
        }
    }

    pub fn contains(&self, x: f32, y: f32) -> bool {
        x >= self.left && x < self.right && y >= self.top && y < self.bottom
    }

    pub fn overlaps(&self, other: &Rect) -> bool {
        !(self.right <= other.left
            || other.right <= self.left
            || self.bottom <= other.top
            || other.bottom <= self.top)
    }

    pub fn inflate(&self, by: f32) -> Rect {
        Rect {
            left: self.left - by,
            top: self.top - by,
            right: self.right + by,
            bottom: self.bottom + by,
        }
    }

    pub fn width(&self) -> f32 {
        self.right - self.left
    }

    pub fn height(&self) -> f32 {
        self.bottom - self.top
    }
}

/// `MapLabelAnchor`: a label's centre (normalized), its padded size, the zoom it shows in, and
/// `label_id` (the region for a region's own name, `-1 - index` for a family label).
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct LabelAnchor {
    pub region: i32,
    pub centre: [f32; 2],
    pub width: f32,
    pub height: f32,
    pub label_id: i32,
    pub min_zoom: f32,
    pub max_zoom: f32,
}

impl LabelAnchor {
    pub fn new(region: i32, centre: [f32; 2], width: f32, height: f32) -> LabelAnchor {
        LabelAnchor {
            region,
            centre,
            width,
            height,
            label_id: region,
            min_zoom: 1.0,
            max_zoom: f32::INFINITY,
        }
    }
}

/// `MapLabelPlacement`.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct LabelPlacement {
    pub region: i32,
    pub bounds: Rect,
    pub label_id: i32,
}

/// The plot on screen: the map's unit box spans `scale` pixels per axis (zoom included) and is
/// offset by `pan`; labels must sit inside `view` (left, top, right, bottom).
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Frame {
    pub width: f32,
    pub height: f32,
    pub zoom: f32,
    pub pan_x: f32,
    pub pan_y: f32,
    pub view: Rect,
}

impl Frame {
    /// The phone's frame: the plot fills the view.
    pub fn plot(width: f32, height: f32, zoom: f32, pan_x: f32, pan_y: f32) -> Frame {
        Frame {
            width,
            height,
            zoom,
            pan_x,
            pan_y,
            view: Rect::new(0.0, 0.0, width, height),
        }
    }

    pub fn point(&self, x: f32, y: f32) -> (f32, f32) {
        screen_point(
            x,
            y,
            self.width,
            self.height,
            self.zoom,
            self.pan_x,
            self.pan_y,
        )
    }
}

/// `labelTopLeft`: centred on the centre, then clamped inside the view by `margin`.
pub fn label_top_left(centre: [f32; 2], w: f32, h: f32, frame: &Frame, margin: f32) -> (f32, f32) {
    let (cx, cy) = frame.point(centre[0], centre[1]);
    let v = frame.view;
    let clamp = |value: f32, lo: f32, hi: f32| value.max(lo).min(lo.max(hi));
    (
        clamp(cx - w / 2.0, v.left + margin, v.right - w - margin),
        clamp(cy - h / 2.0, v.top + margin, v.bottom - h - margin),
    )
}

/// `visibleLabelTopLeft`: none for a centre outside the view.
pub fn visible_label_top_left(
    centre: [f32; 2],
    w: f32,
    h: f32,
    frame: &Frame,
    margin: f32,
) -> Option<(f32, f32)> {
    let (cx, cy) = frame.point(centre[0], centre[1]);
    let v = frame.view;
    if !(v.left..=v.right).contains(&cx) || !(v.top..=v.bottom).contains(&cy) {
        return None;
    }
    Some(label_top_left(centre, w, h, frame, margin))
}

/// `mapLabelPlacements`: anchors in priority order, those that fit without collision.
pub fn label_placements(
    anchors: &[LabelAnchor],
    frame: &Frame,
    margin: f32,
) -> Vec<LabelPlacement> {
    let mut placements: Vec<LabelPlacement> = Vec::with_capacity(anchors.len());
    for a in anchors {
        if frame.zoom < a.min_zoom || frame.zoom >= a.max_zoom {
            continue;
        }
        let Some((x, y)) = visible_label_top_left(a.centre, a.width, a.height, frame, margin)
        else {
            continue;
        };
        let bounds = Rect::new(x, y, a.width, a.height);
        if placements
            .iter()
            .all(|p| !p.bounds.inflate(margin).overlaps(&bounds))
        {
            placements.push(LabelPlacement {
                region: a.region,
                bounds,
                label_id: a.label_id,
            });
        }
    }
    placements
}

/// `MapLabelLayout`: the placements of one anchor list, reused while the frame stays put.
#[derive(Debug)]
pub struct LabelLayout {
    anchors: Vec<LabelAnchor>,
    cache: Mutex<Option<Placed>>,
}

/// The frame and margin of the last placements, and the placements.
type Placed = (Frame, f32, std::sync::Arc<Vec<LabelPlacement>>);

impl LabelLayout {
    pub fn new(anchors: Vec<LabelAnchor>) -> LabelLayout {
        LabelLayout {
            anchors,
            cache: Mutex::new(None),
        }
    }

    pub fn anchors(&self) -> &[LabelAnchor] {
        &self.anchors
    }

    pub fn placements(&self, frame: &Frame, margin: f32) -> std::sync::Arc<Vec<LabelPlacement>> {
        let mut cache = self.cache.lock().unwrap_or_else(|e| e.into_inner());
        if let Some((f, m, p)) = cache.as_ref() {
            if f == frame && *m == margin {
                return p.clone();
            }
        }
        let p = std::sync::Arc::new(label_placements(&self.anchors, frame, margin));
        *cache = Some((*frame, margin, p.clone()));
        p
    }
}

/// `buildMapLabelAnchors`: family labels (unless the selection is one of their children), then
/// every region's own name; the selected region first, larger ones before smaller. `size_of`
/// gives a label's measured text size (none: not drawn).
#[allow(clippy::too_many_arguments)]
pub fn build_label_anchors(
    centroids: &[(i32, [f32; 2])],
    region_size: &dyn Fn(i32) -> Option<(f32, f32)>,
    macros: &[MacroLabel],
    macro_size: &dyn Fn(usize) -> Option<(f32, f32)>,
    selected: i32,
    regions: &[LibraryWorld],
    pad_w: f32,
    pad_h: f32,
) -> Vec<LabelAnchor> {
    let mut parent: HashMap<i32, &MacroLabel> = HashMap::new();
    for m in macros {
        for &c in &m.child_regions {
            parent.insert(c, m);
        }
    }
    let mut anchors: Vec<(i64, LabelAnchor)> = Vec::with_capacity(centroids.len() + macros.len());
    for (index, m) in macros.iter().enumerate() {
        if m.child_regions.contains(&selected) {
            continue;
        }
        let Some((w, h)) = macro_size(index) else {
            continue;
        };
        anchors.push((
            1_000_000 - m.total_tracks as i64,
            LabelAnchor {
                region: m.primary_region,
                centre: m.center,
                width: w + pad_w,
                height: h + pad_h,
                label_id: -1 - index as i32,
                min_zoom: 1.0,
                max_zoom: m.split_zoom,
            },
        ));
    }
    for &(region, centre) in centroids {
        let Some((w, h)) = region_size(region) else {
            continue;
        };
        let world = usize::try_from(region).ok().and_then(|i| regions.get(i));
        let min_zoom = if region == selected {
            1.0
        } else if let Some(p) = parent.get(&region) {
            p.split_zoom
        } else {
            standalone_min_zoom(world)
        };
        let tracks = world.map_or(0, |w| w.tracks.len()) as i64;
        let priority = if region == selected { 0 } else { 1_000_000 } - tracks;
        anchors.push((
            priority,
            LabelAnchor {
                region,
                centre,
                width: w + pad_w,
                height: h + pad_h,
                label_id: region,
                min_zoom,
                max_zoom: f32::INFINITY,
            },
        ));
    }
    anchors.sort_by_key(|a| a.0);
    anchors.into_iter().map(|a| a.1).collect()
}
