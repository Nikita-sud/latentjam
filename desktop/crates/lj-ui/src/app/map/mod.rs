// Copyright (c) 2026 LatentJam Project
// SPDX-License-Identifier: Apache-2.0

//! The Map page (MapTab.kt, AppMapPage.kt, App.kt's region actions): the library as a field of
//! dots laid out by sound, its regions named, a lens that shades the dots by listening, and the
//! selected region's card.
//!
//! The layout and the regions come from the map service as a [`MapSnapshot`]
//! ([`App::map_snapshot`]); the page builds what it draws from it off the window's thread
//! ([`page`]), again when the layout, the regions, the library or the listening history
//! changed and the page is in view. The dots are one picture ([`raster`]) drawn on a worker;
//! labels, rings and the hovered track are drawn over it by the canvas. While the map is still,
//! nothing here runs and nothing asks for a frame.
//!
//! Desktop additions to the phone's page: the pointer (drag to pan, wheel and Ctrl+wheel to
//! zoom, two-finger scroll pans, a card for the dot under the pointer, a double click plays from
//! that track, a right click opens the track's menu), the keyboard, and a ring on the playing
//! track.

pub mod labels;
pub mod lens;
pub mod page;
pub mod present;
pub mod raster;
#[cfg(test)]
mod tests;
pub mod view;

use std::cell::RefCell;
use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::Arc;
use std::time::Duration;

use iced::{Point, Rectangle, Size, Task};
use lj_history::files::{names, FileHistoryStore};
use lj_player::{Command, QueueSource, QueueSourceKind, TrackDescriptor as Row};
use lj_smart::cluster::LibraryWorldSemanticTitle;
use lj_smart_service::map::{MapPhase, MapSnapshot};
use lj_smart_service::PlannedQueue;

use super::{Act, App, Message, Page};
use crate::strings as s;
use crate::theme::Type;
use crate::ui::menu::{Entry, Item};
use labels::{build_label_anchors, Frame, LabelLayout, LabelPlacement};
use lens::MapLens;
use page::{Geometry, GeometryKey, MapModel};
use raster::{Job, Picture, Worker};
use view::{Plot, Viewport};

/// Reach of a click or the pointer around a dot (logical pixels): a pointer is precise, the
/// phone's 24 dp are a finger's.
pub const HIT_PX: f32 = 10.0;
/// `LABEL_EDGE_MARGIN_DP`.
pub const LABEL_MARGIN: f32 = 6.0;
/// The labels' padding (the phone's 10 × 4 dp around labelLarge) and widest text.
pub const LABEL_PAD: (f32, f32) = (20.0, 8.0);
pub const LABEL_MAX_TEXT: f32 = 190.0;
pub const LABEL_TYPE: Type = Type::new(13.0, 18.0, crate::theme::MEDIUM);
pub const MACRO_TYPE: Type = Type::new(13.0, 18.0, crate::theme::SEMIBOLD);
/// A key's or a button's zoom.
const STEP_ZOOM: f32 = 1.5;
/// A key's pan, as a share of the canvas.
const KEY_PAN: f32 = 0.12;
/// How long a moving view waits for the next step before its picture is drawn.
const SETTLE: Duration = Duration::from_millis(120);
/// "Show on the Map" zooms in at least this far.
const FOCUS_ZOOM: f32 = 2.5;
/// The most tracks the map draws (`library_layout::MAX_TRACKS`, the phone's cap).
pub const MAP_MAX_TRACKS: usize = 10_000;

/// The page's messages.
#[derive(Clone, Debug)]
pub enum Mp {
    /// The map service's newest snapshot.
    Snapshot(Arc<MapSnapshot>),
    /// A page built off the window's thread (its build number).
    Built(u64, Option<Arc<MapModel>>),
    Lens(MapLens),
    /// A region chosen from the region list, by its representative track: the page may have been
    /// built again under the open list, with its regions numbered anew.
    Select(Arc<str>),
    /// The region list, under its button.
    RegionMenu(Rectangle),
    /// The canvas' size.
    Canvas(Size),
    /// The map moved by (dx, dy) pixels (a drag, a two-finger scroll).
    Pan(f32, f32),
    /// Zoom by a factor around a canvas point.
    Zoom(Point, f32),
    /// Zoom by a factor around the canvas' centre (buttons, keys).
    ZoomBy(f32),
    Reset,
    /// A drag ended: the picture can be drawn at once.
    Settle,
    Hover(Option<u32>),
    /// A click on a dot (the phone's tap).
    Click(u32),
    /// A click on a label: its region.
    Label(i32),
    /// Desktop: a double click plays the dot's region from its track.
    Double(u32),
    /// A right click on a dot: the track's menu, at this window point.
    Context(u32, Point),
    Picture(Box<Picture>),
    PlayRegion,
    PlayUnheard,
    OpenRegion,
    SmartRegion,
    /// SMART's plan from a region: the start's number, the player's starts then, the seed, the
    /// region's name when it was asked for, the plan.
    Planned(Box<(u64, u64, Row, String, Option<PlannedQueue>)>),
    /// "Show on the Map": a track id.
    Focus(Arc<str>),
    Key(Key),
    /// Pause or continue the analysis from the page.
    Analysis(bool),
    /// Tries the stopped analysis again.
    AnalysisAgain,
}

/// The page's keys.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Key {
    /// Pan by (x, y) steps.
    Pan(f32, f32),
    ZoomIn,
    ZoomOut,
    Reset,
    /// The next region (true: the one before).
    Region(bool),
    /// Plays the selected region.
    Enter,
}

/// Counts of the work done, for the tests and the frame report.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Counters {
    pub builds: u32,
    pub pictures_asked: u32,
    pub pictures_drawn: u32,
}

/// The labels measured for one page and selection.
pub struct LabelSet {
    pub model: u64,
    pub selected: i32,
    /// The fonts `text` was shaped with.
    fonts: iced::advanced::graphics::text::Version,
    pub layout: LabelLayout,
    /// Shaped text by label id (a region's id, or `-1 - index` for a family label).
    pub text: HashMap<i32, crate::ui::widgets::clip::Para>,
}

#[derive(Default)]
pub struct MapState {
    pub snapshot: Arc<MapSnapshot>,
    pub model: Option<Arc<MapModel>>,
    geometry: Option<(GeometryKey, Arc<Geometry>)>,
    /// What the shown page was built from, and the build in flight.
    built: Option<(GeometryKey, (u64, i64))>,
    pending: Option<(u64, GeometryKey, (u64, i64))>,
    /// The layout that has none of the library's songs.
    of_others: Option<GeometryKey>,
    generation: u64,
    lens: MapLens,
    saved_region: Option<i32>,
    /// The track whose region was chosen (`selectionAnchor`): the choice outlives a rebuild
    /// that numbers regions anew.
    anchor: Option<Arc<str>>,
    /// The region a click on a dot outside every region chose, so the card can say why.
    pub outside_hint: Option<i32>,
    pub view: Viewport,
    pub canvas: Size,
    pub hover: Option<u32>,
    pub focus: Option<Arc<str>>,
    focus_request: u64,
    focus_applied: u64,
    worker: Option<Worker>,
    next_job: u64,
    settle: Duration,
    asked: Option<(raster::Look, Viewport)>,
    pub picture: Option<Picture>,
    /// Pictures are drawn on the window's thread (the picture tests).
    pub draw_here: bool,
    pub counters: Counters,
    labels: RefCell<Option<Arc<LabelSet>>>,
    /// Where the canvas was last drawn in the window (the picture tests read pixels by it).
    #[cfg(test)]
    pub drawn_at: std::cell::Cell<iced::Point>,
}

impl std::fmt::Debug for MapState {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("MapState")
            .field("view", &self.view)
            .field("canvas", &self.canvas)
            .finish_non_exhaustive()
    }
}

pub fn mp(m: Mp) -> Message {
    Message::Map(m)
}

/// What the build reads.
struct Inputs {
    snapshot: Arc<MapSnapshot>,
    data: PathBuf,
    geometry: Option<Arc<Geometry>>,
    /// The regions' words in the window's language (looked up here, on the window's thread).
    discovery_label: String,
    semantic_labels: HashMap<LibraryWorldSemanticTitle, String>,
}

fn build(i: Inputs) -> Option<Arc<MapModel>> {
    let layout = i.snapshot.layout.as_ref()?;
    let geometry = match i.geometry {
        Some(g) => g,
        None => Arc::new(page::geometry(
            layout,
            &i.snapshot.map_regions,
            &i.discovery_label,
            &i.semantic_labels,
        )),
    };
    let history = lj_history::ListeningHistory::new(FileHistoryStore::in_directory(&i.data));
    let stats = match history.stats() {
        Ok(s) => s,
        Err(e) => {
            eprintln!("[map] cannot read the listening history: {e}");
            Default::default()
        }
    };
    Some(Arc::new(page::model(geometry, &stats)))
}

impl MapState {
    /// The lens shown: the chosen one while the listening supports it, else Worlds.
    pub fn lens(&self) -> MapLens {
        match &self.model {
            Some(m)
                if lens::available_lenses(&m.listening, lens::MIN_EVENTS_FOR_STATS)
                    .contains(&self.lens) =>
            {
                self.lens
            }
            _ => MapLens::Worlds,
        }
    }

    /// The selected region (`selectedRegion`): the anchor track's region, else the one chosen,
    /// else the largest.
    pub fn selected(&self) -> i32 {
        let Some(m) = &self.model else {
            return 0;
        };
        if let Some(r) = self
            .anchor
            .as_ref()
            .and_then(|id| m.dot_of(id))
            .map(|i| &m.dots[i])
            .filter(|d| d.claimed())
            .map(|d| d.region)
        {
            return r;
        }
        self.saved_region
            .filter(|r| m.listening.regions.iter().any(|x| x.region == *r))
            .unwrap_or_else(|| m.largest_region())
    }

    /// The region that holds this track.
    fn region_with(&self, id: &str) -> Option<i32> {
        let regions = &self.model.as_ref()?.geometry.regions;
        let at = regions
            .iter()
            .position(|w| w.tracks.iter().any(|t| t.id == id))?;
        i32::try_from(at).ok()
    }

    fn select(&mut self, region: i32) {
        self.saved_region = Some(region);
        self.anchor = self
            .model
            .as_ref()
            .and_then(|m| m.dots.iter().find(|d| d.region == region))
            .map(|d| d.id.clone());
    }

    pub fn plot(&self) -> Option<Plot> {
        let m = self.model.as_ref()?;
        let plot = Plot::new(self.canvas.width, self.canvas.height, m.geometry.aspect);
        (!plot.is_empty()).then_some(plot)
    }

    pub fn frame(&self) -> Option<Frame> {
        Some(self.plot()?.frame(self.view))
    }

    /// The dot of the focused track ("Show on the Map").
    pub fn focus_dot(&self) -> Option<usize> {
        self.model.as_ref()?.dot_of(self.focus.as_deref()?)
    }

    /// The labels for the page and selection shown, measured once.
    pub fn labels(&self) -> Option<Arc<LabelSet>> {
        let m = self.model.as_ref()?;
        let key = m.serial;
        let selected = self.selected();
        let fonts = crate::ui::widgets::clip::font_version();
        if let Some(l) = self.labels.borrow().as_ref() {
            if l.model == key && l.selected == selected && l.fonts == fonts {
                return Some(l.clone());
            }
        }
        let g = &m.geometry;
        let mut text = HashMap::new();
        for &(region, _) in &g.centroids {
            let name = m.name(region);
            if !name.trim().is_empty() {
                text.insert(
                    region,
                    crate::ui::widgets::clip::line(name, LABEL_TYPE, LABEL_MAX_TEXT),
                );
            }
        }
        for (i, macro_) in g.macros.iter().enumerate() {
            text.insert(
                -1 - i as i32,
                crate::ui::widgets::clip::line(&macro_.name, MACRO_TYPE, LABEL_MAX_TEXT),
            );
        }
        let size = |id: i32| {
            use iced::advanced::text::Paragraph as _;
            text.get(&id).map(|p: &crate::ui::widgets::clip::Para| {
                let b = p.min_bounds();
                (b.width.ceil(), LABEL_TYPE.line)
            })
        };
        let anchors = build_label_anchors(
            &g.centroids,
            &|r| size(r),
            &g.macros,
            &|i| size(-1 - i as i32),
            selected,
            &g.regions,
            LABEL_PAD.0,
            LABEL_PAD.1,
        );
        let set = Arc::new(LabelSet {
            model: key,
            selected,
            fonts,
            layout: LabelLayout::new(anchors),
            text,
        });
        *self.labels.borrow_mut() = Some(set.clone());
        Some(set)
    }

    /// The labels on screen now.
    pub fn placements(&self) -> Arc<Vec<LabelPlacement>> {
        match (self.labels(), self.frame()) {
            (Some(l), Some(f)) => l.layout.placements(&f, LABEL_MARGIN),
            _ => Arc::new(Vec::new()),
        }
    }

    /// The region a family label stands for when it is clicked: the selected one when it is
    /// among its children, else its largest.
    pub fn label_selected(&self, label: &LabelPlacement) -> bool {
        let selected = self.selected();
        if label.label_id < 0 {
            self.model
                .as_ref()
                .and_then(|m| m.geometry.macros.get((-1 - label.label_id) as usize))
                .is_some_and(|m| m.child_regions.contains(&selected))
        } else {
            label.region == selected
        }
    }

    /// The dot under a canvas point.
    pub fn dot_at(&self, at: Point) -> Option<u32> {
        let m = self.model.as_ref()?;
        let f = self.frame()?;
        m.geometry
            .index
            .nearest(
                &m.dots,
                (at.x, at.y),
                f.width,
                f.height,
                f.zoom,
                f.pan_x,
                f.pan_y,
                HIT_PX,
            )
            .map(|i| i as u32)
    }

    /// The label under a canvas point: its region.
    pub fn label_at(&self, at: Point) -> Option<i32> {
        self.placements()
            .iter()
            .find(|p| p.bounds.contains(at.x, at.y))
            .map(|p| p.region)
    }

    /// The regions in the order the region list and Tab walk them.
    pub fn choices(&self) -> Vec<i32> {
        match &self.model {
            Some(m) => page::region_choices(&m.listening, m.names()),
            None => Vec::new(),
        }
    }
}

impl App {
    /// The map service's newest snapshot.
    pub fn map_snapshot(&self) -> Arc<MapSnapshot> {
        self.map.snapshot.clone()
    }

    /// The page is open and on screen.
    pub fn map_in_view(&self) -> bool {
        self.page == Page::Map
            && !self.page_hidden()
            && self
                .x
                .window_shown
                .load(std::sync::atomic::Ordering::Relaxed)
    }

    /// The listening log's size and time: they move with every change of it.
    pub(super) fn history_mark(&self) -> (u64, i64) {
        let log = self.deps.dirs.data.join(names::LISTENING_HISTORY);
        std::fs::metadata(&log).map_or((0, 0), |m| {
            let at = m
                .modified()
                .ok()
                .and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok())
                .map_or(0, |d| d.as_millis() as i64);
            (m.len(), at)
        })
    }

    /// The accent at rest: a picture is not drawn again for every step of a fade.
    pub fn map_accent(&self) -> iced::Color {
        let settled = self
            .fade
            .at(std::time::Instant::now() + Duration::from_secs(3600));
        settled.paints(&self.look.p).ink
    }

    /// The dots' colours: neutral ink, the accent, the warm ramp's colour.
    pub fn map_palette(&self) -> raster::Palette {
        let p = &self.look.p;
        // The phone's onSurfaceVariant @ 0.76 sits next to a saturated primary; next to the
        // desktop's paler accent the rest of the map steps further back.
        let neutral = iced::Color {
            a: if p.dark { 0.5 } else { 0.55 },
            ..p.dim
        };
        raster::palette(neutral, self.map_accent(), p.err)
    }

    /// The page shows the analysis' progress: its status is wanted at once.
    pub fn map_indexing(&self) -> bool {
        self.page == Page::Map
            && !self.page_hidden()
            && self.map.model.is_none()
            && matches!(self.map_phase(), MapPhase::Indexing { .. })
    }

    fn map_look(&self) -> Option<raster::Look> {
        let m = self.map.model.as_ref()?;
        Some(raster::Look {
            model: m.serial,
            lens: self.map.lens(),
            selected: self.map.selected(),
            palette: self.map_palette(),
            plot: self.map.plot()?,
            scale: self.scale,
        })
    }

    /// Builds the page when its inputs changed and asks for the picture of the view: called
    /// after every message, a few comparisons when nothing changed.
    pub fn sync_map(&mut self) -> Task<Message> {
        if !self.map_in_view() {
            // Off screen the dots' picture is let go (at 2x on a 1280-point window it is 17 MB,
            // zoomed in 38 MB, and its texture as much again): the worker draws it again in a
            // few milliseconds when the page comes back.
            if self.map.picture.is_some() || self.map.asked.is_some() {
                self.map.picture = None;
                self.map.asked = None;
            }
            return Task::none();
        }
        if !self.smart_available() {
            return Task::none();
        }
        let snapshot = self.map_snapshot();
        self.drop_map_of_other_songs();
        let mut tasks = Vec::new();
        let key = GeometryKey::of(&snapshot, &self.lib);
        if let Some(key) = key.filter(|key| self.map_is_of_these_songs(&snapshot, key)) {
            let mark = self.history_mark();
            let want = (key.clone(), mark);
            let current = self.map.built.as_ref() == Some(&want);
            let in_flight = self
                .map
                .pending
                .as_ref()
                .is_some_and(|(_, k, m)| *k == want.0 && *m == want.1);
            if !current && !in_flight {
                self.map.generation += 1;
                let generation = self.map.generation;
                self.map.pending = Some((generation, key.clone(), mark));
                self.map.counters.builds += 1;
                let geometry = self
                    .map
                    .geometry
                    .as_ref()
                    .filter(|(k, _)| *k == key)
                    .map(|(_, g)| g.clone());
                let inputs = self.map_inputs(snapshot, geometry);
                tasks.push(super::extra::run_blocking(
                    move || build(inputs),
                    move |m| mp(Mp::Built(generation, m)),
                ));
            }
        }
        tasks.push(self.ask_picture());
        Task::batch(tasks)
    }

    /// A map none of whose songs is in the library (another folder was chosen) shows nothing: it
    /// gives way to what the page says until there is one of the songs there are.
    fn drop_map_of_other_songs(&mut self) {
        let of_others = (self.map.model.as_ref()).is_some_and(|m| self.none_there(&m.geometry.ids));
        if of_others {
            let m = &mut self.map;
            m.model = None;
            m.geometry = None;
            m.built = None;
            m.pending = None;
            m.picture = None;
            m.asked = None;
            m.hover = None;
        }
    }

    /// Whether the snapshot's layout has any song of the library; looked at once per layout and
    /// library.
    fn map_is_of_these_songs(&mut self, snapshot: &MapSnapshot, key: &GeometryKey) -> bool {
        if self.map.of_others.as_ref() == Some(key) {
            return false;
        }
        let strange = (snapshot.layout.as_ref()).is_some_and(|l| self.none_there(&l.ids));
        self.map.of_others = strange.then(|| key.clone());
        !strange
    }

    fn none_there<S: AsRef<str>>(&self, ids: &[S]) -> bool {
        !ids.is_empty() && !(ids.iter()).any(|id| self.lib.by_id.contains_key(id.as_ref()))
    }

    fn map_inputs(&self, snapshot: Arc<MapSnapshot>, geometry: Option<Arc<Geometry>>) -> Inputs {
        Inputs {
            snapshot,
            data: self.deps.dirs.data.clone(),
            geometry,
            discovery_label: s::for_you_discovery_mix().to_string(),
            semantic_labels: super::foryou::semantic_mix_labels(),
        }
    }

    /// Asks for the picture of the view when the one at hand is not it.
    fn ask_picture(&mut self) -> Task<Message> {
        let (Some(model), Some(look)) = (self.map.model.clone(), self.map_look()) else {
            return Task::none();
        };
        let view = self.map.view;
        if self.map.asked.as_ref() == Some(&(look.clone(), view)) {
            return Task::none();
        }
        self.map.asked = Some((look.clone(), view));
        self.map.next_job += 1;
        self.map.counters.pictures_asked += 1;
        let job = Job {
            id: self.map.next_job,
            model,
            look,
            view,
            settle: std::mem::take(&mut self.map.settle),
        };
        if self.map.draw_here {
            let picture = raster::draw(&job);
            self.map.counters.pictures_drawn += 1;
            self.map.picture = Some(picture);
            return Task::none();
        }
        let mut task = Task::none();
        if self.map.worker.is_none() {
            let (worker, pictures) = Worker::start();
            self.map.worker = Some(worker);
            task = Task::run(pictures, |p| mp(Mp::Picture(Box::new(p))));
        }
        if let Some(w) = &self.map.worker {
            if !w.send(job) {
                self.map.worker = None;
            }
        }
        task
    }

    pub fn update_map(&mut self, m: Mp) -> Task<Message> {
        match m {
            Mp::Snapshot(snapshot) => {
                self.map.snapshot = snapshot;
                Task::none()
            }
            Mp::Built(generation, model) => {
                let Some((g, key, mark)) = self.map.pending.take() else {
                    return Task::none();
                };
                if g != generation {
                    self.map.pending = Some((g, key, mark));
                    return Task::none();
                }
                if let Some(model) = model {
                    self.map.geometry = Some((key.clone(), model.geometry.clone()));
                    let fresh = self
                        .map
                        .model
                        .as_ref()
                        .is_none_or(|old| !Arc::ptr_eq(&old.geometry, &model.geometry));
                    self.map.model = Some(model);
                    if fresh {
                        self.map.hover = None;
                        self.map.view = self
                            .map
                            .plot()
                            .map_or(Viewport::HOME, |p| p.clamp(self.map.view));
                    }
                    self.map.built = Some((key, mark));
                    self.apply_focus();
                }
                Task::none()
            }
            Mp::Lens(l) => {
                self.map.lens = l;
                Task::none()
            }
            Mp::Select(rep) => {
                self.menu = None;
                // In no region now: nothing.
                if let Some(r) = self.map.region_with(&rep) {
                    self.map.outside_hint = None;
                    self.pick_region(r);
                }
                Task::none()
            }
            Mp::Label(r) => {
                self.map.outside_hint = None;
                self.pick_region(r);
                Task::none()
            }
            Mp::RegionMenu(anchor) => {
                let entries = self.map_region_menu();
                self.open_under(entries, 300.0, anchor, false);
                Task::none()
            }
            Mp::Canvas(size) => {
                self.map.canvas = size;
                if let Some(p) = self.map.plot() {
                    self.map.view = p.clamp(self.map.view);
                }
                self.apply_focus();
                Task::none()
            }
            Mp::Pan(dx, dy) => {
                if let Some(p) = self.map.plot() {
                    self.map.view = p.pan(self.map.view, dx, dy);
                    self.map.settle = SETTLE;
                }
                Task::none()
            }
            Mp::Zoom(at, factor) => {
                if let Some(p) = self.map.plot() {
                    self.map.view = p.zoom_at(self.map.view, (at.x, at.y), factor);
                    self.map.settle = SETTLE;
                }
                Task::none()
            }
            Mp::ZoomBy(factor) => {
                if let Some(p) = self.map.plot() {
                    let c = (p.width / 2.0, p.height / 2.0);
                    self.map.view = p.zoom_at(self.map.view, c, factor);
                }
                Task::none()
            }
            Mp::Reset => {
                self.map.view = Viewport::HOME;
                Task::none()
            }
            Mp::Settle => {
                // The last request waited; a new one with no wait replaces it.
                self.map.asked = None;
                Task::none()
            }
            Mp::Hover(h) => {
                self.map.hover = h;
                Task::none()
            }
            Mp::Click(dot) => {
                self.menu = None;
                let Some(m) = self.map.model.clone() else {
                    return Task::none();
                };
                let Some(d) = m.dots.get(dot as usize) else {
                    return Task::none();
                };
                let region = if d.claimed() {
                    Some(d.region)
                } else {
                    page::nearest_region_to(d, &m.geometry.centroids)
                };
                self.map.outside_hint = region.filter(|_| !d.claimed());
                if let Some(r) = region {
                    self.pick_region(r);
                }
                Task::none()
            }
            Mp::Double(dot) => {
                let Some(m) = self.map.model.clone() else {
                    return Task::none();
                };
                let Some(d) = m.dots.get(dot as usize) else {
                    return Task::none();
                };
                let Some(song) = self.map_song(d) else {
                    return Task::none();
                };
                let songs = self.songs_of_region(&m, d.region);
                match songs.iter().position(|&x| x == song) {
                    Some(at) => {
                        let name = m.name(d.region).to_string();
                        self.map_play(songs, at, name);
                    }
                    None => self.map_play(Arc::from([song]), 0, s::tab_map().to_string()),
                }
                Task::none()
            }
            Mp::Context(dot, at) => {
                let song = self
                    .map
                    .model
                    .as_ref()
                    .and_then(|m| m.dots.get(dot as usize))
                    .and_then(|d| self.map_song(d));
                if let Some(song) = song {
                    let entries = self.track_menu(Arc::from([song]), 0);
                    self.open_at(entries, 260.0, at);
                }
                Task::none()
            }
            Mp::Picture(p) => {
                self.map.counters.pictures_drawn += 1;
                // One finished after the page was left is not kept.
                if !self.map_in_view() {
                    return Task::none();
                }
                if self.map.picture.as_ref().is_none_or(|old| p.id > old.id) {
                    self.map.picture = Some(*p);
                }
                Task::none()
            }
            Mp::PlayRegion => {
                if let Some((songs, name)) = self.map_region_songs() {
                    self.map_play(songs, 0, name);
                }
                Task::none()
            }
            Mp::PlayUnheard => {
                let Some(m) = self.map.model.clone() else {
                    return Task::none();
                };
                let region = self.map.selected();
                // The page's own play counts: the dots are the listening as the lens shows it.
                let unheard: Arc<[usize]> = m
                    .dots
                    .iter()
                    .filter(|d| d.region == region && d.plays == 0)
                    .filter_map(|d| self.map_song(d))
                    .collect();
                if !unheard.is_empty() {
                    self.map_play(unheard, 0, m.name(region).to_string());
                }
                Task::none()
            }
            Mp::OpenRegion => {
                let Some((songs, name)) = self.map_region_songs() else {
                    return Task::none();
                };
                let Some(rep) = self.map_representative() else {
                    return Task::none();
                };
                let key = format!("map:{rep}");
                self.fy.mix = Some((key.clone(), name, self.ids(&songs).into()));
                self.update(Message::Go(Page::Mix(key)))
            }
            Mp::SmartRegion => self.map_smart_region(),
            Mp::Planned(p) => {
                let (launch, seen, seed, name, plan) = *p;
                // A newer planned start, or music the listener started while SMART planned, wins.
                if launch != self.launch || seen != self.ps.user_starts {
                    return Task::none();
                }
                let from = QueueSource::named(QueueSourceKind::Map, name);
                // SMART switched off meanwhile: as For You's planned starts.
                if !self.settings.smart_enabled {
                    self.play_library_from(from, seed, None, Some(seen));
                    return Task::none();
                }
                let (rest, positions) = match plan {
                    Some(plan) => (plan.tracks, plan.positions),
                    None => (Vec::new(), HashMap::new()),
                };
                let mut tracks = Vec::with_capacity(rest.len() + 1);
                tracks.push(seed);
                tracks.extend(rest);
                self.start_from(Some(from));
                self.send(Command::PlayPlanned {
                    tracks,
                    index: 0,
                    positions,
                    resume_at_ms: None,
                    unless_started_since: Some(seen),
                    // "SMART from here" says SMART: the player shows that mode, as after the
                    // track menu's "SMART from here".
                    smart_mode: true,
                });
                Task::none()
            }
            Mp::Focus(id) => {
                self.map.focus = Some(id);
                self.map.focus_request += 1;
                let go = self.update(Message::Go(Page::Map));
                self.apply_focus();
                go
            }
            Mp::Key(k) => self.map_key(k),
            Mp::AnalysisAgain => self.update(Message::X(super::extra::X::AnalysisAgain)),
            Mp::Analysis(pause) => self.update(Message::X(super::extra::X::AnalysisPause(pause))),
        }
    }

    /// Selects the focused track's region and brings its dot into view, once per request: when the
    /// page has the map and its size, which at the first visit comes after the map.
    fn apply_focus(&mut self) {
        if !page::map_focus_pending(self.map.focus_request, self.map.focus_applied) {
            return;
        }
        let Some(m) = self.map.model.clone() else {
            return;
        };
        let Some(i) = self.map.focus_dot() else {
            return;
        };
        let Some(p) = self.map.plot() else {
            return;
        };
        self.map.focus_applied = self.map.focus_request;
        let d = &m.dots[i];
        if d.claimed() {
            self.map.outside_hint = None;
            self.pick_region(d.region);
        }
        self.map.view = p.centred_on(self.map.view, d.x, d.y, FOCUS_ZOOM);
    }

    /// Region `r` is what the keys act on now, not the queue's row.
    fn pick_region(&mut self, r: i32) {
        self.map.select(r);
        self.queue_sel = None;
    }

    fn map_key(&mut self, k: Key) -> Task<Message> {
        let Some(p) = self.map.plot() else {
            return Task::none();
        };
        match k {
            Key::Pan(x, y) => {
                let step = KEY_PAN * p.width.min(p.height);
                // The map moves the other way: the view goes where the arrow points.
                self.map.view = p.pan(self.map.view, -x * step, -y * step);
                Task::none()
            }
            Key::ZoomIn => self.update_map(Mp::ZoomBy(STEP_ZOOM)),
            Key::ZoomOut => self.update_map(Mp::ZoomBy(1.0 / STEP_ZOOM)),
            Key::Reset => self.update_map(Mp::Reset),
            Key::Region(back) => {
                let choices = self.map.choices();
                if choices.is_empty() {
                    return Task::none();
                }
                let at = choices.iter().position(|&r| r == self.map.selected());
                let n = choices.len();
                let next = match (at, back) {
                    (Some(i), false) => (i + 1) % n,
                    (Some(i), true) => (i + n - 1) % n,
                    (None, false) => 0,
                    (None, true) => n - 1,
                };
                self.map.outside_hint = None;
                self.pick_region(choices[next]);
                Task::none()
            }
            Key::Enter => {
                if self.map.lens() == MapLens::NeverPlayed {
                    self.update_map(Mp::PlayUnheard)
                } else {
                    self.update_map(Mp::PlayRegion)
                }
            }
        }
    }

    /// The page's own key, when the Map is the page in front and shows a map, not a message.
    pub fn map_key_for(
        &self,
        key: &iced::keyboard::Key,
        mods: iced::keyboard::Modifiers,
    ) -> Option<Key> {
        if self.page != Page::Map
            || self.page_hidden()
            || self.menu.is_some()
            || self.x.dialog.is_some()
            || !self.map_shown()
        {
            return None;
        }
        // Enter plays the queue's row when that was picked last.
        super::keys::map_key(key, mods, cfg!(target_os = "macos"))
            .filter(|k| *k != Key::Enter || self.queue_in_hand().is_none())
    }

    fn map_region_menu(&self) -> Vec<Entry<Act>> {
        let Some(m) = &self.map.model else {
            return Vec::new();
        };
        let selected = self.map.selected();
        m.listening
            .regions
            .iter()
            .filter_map(|r| {
                let world = m.geometry.regions.get(usize::try_from(r.region).ok()?)?;
                let rep = Arc::from(world.representative().id.as_str());
                Some(Entry::Item(Item {
                    label: m.name(r.region).to_string(),
                    icon: None,
                    hint: Some(s::map_region_size(r.track_count.max(0) as usize)),
                    action: Some(Act::Map(Mp::Select(rep))),
                    danger: false,
                    check: r.region == selected,
                    submenu: None,
                }))
            })
            .collect()
    }

    /// The selected region's songs and name.
    fn map_region_songs(&self) -> Option<(Arc<[usize]>, String)> {
        let m = self.map.model.as_ref()?;
        let region = self.map.selected();
        let songs = self.songs_of_region(m, region);
        (!songs.is_empty()).then(|| (songs, m.name(region).to_string()))
    }

    /// The song of a dot in the library as it is now, if it is still there.
    pub fn map_song(&self, d: &page::MapDot) -> Option<usize> {
        self.lib.by_id.get(&d.id).copied()
    }

    /// The songs of region `r` the library has now, its representative first.
    fn songs_of_region(&self, m: &MapModel, r: i32) -> Arc<[usize]> {
        let world = usize::try_from(r)
            .ok()
            .and_then(|r| m.geometry.regions.get(r));
        (world.iter().flat_map(|w| w.tracks.iter()))
            .filter_map(|t| self.lib.by_id.get(&t.id).copied())
            .collect()
    }

    /// The selected region's representative track id.
    fn map_representative(&self) -> Option<String> {
        let m = self.map.model.as_ref()?;
        let region = usize::try_from(self.map.selected()).ok()?;
        Some(m.geometry.regions.get(region)?.representative().id.clone())
    }

    fn map_play(&mut self, songs: Arc<[usize]>, index: usize, from: String) {
        if songs.is_empty() {
            return;
        }
        self.start_from(Some(QueueSource::named(QueueSourceKind::Map, from)));
        let index = index.min(songs.len() - 1);
        self.send_songs(&songs, move |tracks| Command::PlayTracks { tracks, index });
    }

    /// `onSmartFromRegion`: SMART plans from the region's representative, then it and the plan
    /// play, unless the listener started other music meanwhile.
    fn map_smart_region(&mut self) -> Task<Message> {
        let (Some(rep), Some(model)) = (self.map_representative(), &self.map.model) else {
            return Task::none();
        };
        // The region of now: another may be selected when the plan comes.
        let name = model.name(self.map.selected()).to_string();
        let Some(&song) = self.lib.by_id.get(&rep) else {
            return Task::none();
        };
        let seed = Row::from(&self.lib.core[song]);
        let launch = self.next_launch();
        let seen = self.ps.user_starts;
        let smart = self.deps.smart.clone();
        let length = self.settings.smart_queue_length;
        super::extra::run_blocking(
            move || smart.plan_queue(&rep, length),
            move |plan| {
                let (seed, name) = (seed.clone(), name.clone());
                mp(Mp::Planned(Box::new((launch, seen, seed, name, plan))))
            },
        )
    }

    /// The page draws the map: one was built, and the phase is not one with a message in its
    /// place (an older map stays while a new one is worked out).
    pub fn map_shown(&self) -> bool {
        self.map.model.is_some()
            && matches!(
                self.map_phase(),
                MapPhase::Ready { .. } | MapPhase::Building { .. } | MapPhase::Indexing { .. }
            )
    }

    /// What the page shows instead of the map, or `None` when the map is there.
    pub fn map_phase(&self) -> MapPhase {
        if !self.settings.smart_enabled {
            return MapPhase::SmartOff;
        }
        self.map.snapshot.phase.clone()
    }
}

#[cfg(test)]
impl App {
    /// Builds the page from the snapshot now, on this thread, and draws its pictures here from
    /// then on (the picture tests and the frame measurements).
    pub fn map_build_now(&mut self) {
        self.map.draw_here = true;
        let snapshot = self.map_snapshot();
        let Some(key) = GeometryKey::of(&snapshot, &self.lib) else {
            return;
        };
        let mark = self.history_mark();
        let model = build(self.map_inputs(snapshot, None));
        self.map.generation += 1;
        let generation = self.map.generation;
        self.map.pending = Some((generation, key, mark));
        let _ = self.update_map(Mp::Built(generation, model));
        let _ = self.ask_picture();
    }
}
