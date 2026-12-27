// Copyright (c) 2026 LatentJam Project
// SPDX-License-Identifier: Apache-2.0

//! The Map and the library's regions on a thread of their own, at a lowered priority: the
//! phone's region refresh (`LibraryRegionsService.kt`, `RegionIdentityKeeper.kt`, the For You /
//! Map effect of App.kt 1257-1295), the Map page's layout (`rememberMapPageModel` in
//! AppMapPage.kt, `MapPageCache.kt`, `loadMapLayoutOrEmpty` / `saveMapLayoutBestEffort` in
//! AppPageModels.kt) and the deferred full rebuild (`MapRebuild.kt`), over the rows the analysis
//! process stored. The window reads a [`MapSnapshot`]; nothing here blocks it, the sound or SMART.
//!
//! When it works, as the phone does:
//! - nothing while "Use SMART" is off: what it held goes, the files stay;
//! - the regions only while the For You page or the Map is open, and once the analysis has
//!   covered the library's text or sound (`metadataVectorsReady` / `audioVectorsReady`);
//! - the layout only while the Map is open, after the regions;
//! - the deferred full rebuild when a refresh or a join left work: see [`MapService`] for the
//!   desktop's reading of the phone's "charging and idle".
//!
//! A newer input that changes the work (the library, the playlists, "Use SMART", the analysis
//! finishing, a rebuild asked for) or leaving the page it serves cancels a running job at its
//! next cancellation point; the job runs again from the newest inputs.
//!
//! What is kept between jobs: the rows (only while one of the two pages is open: the phone's
//! engine holds them always; some 34 MB at 10,000 tracks), the regions, the shown layout
//! (`MapPageCache`) and the region identity. The fused space (54 MB at 10,000) exists only while
//! the regions are found, as on the phone.

use std::cell::Cell;
use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::mpsc::{self, Receiver, RecvTimeoutError, Sender};
use std::sync::{Arc, Mutex, PoisonError};
use std::thread::JoinHandle;
use std::time::{Duration, Instant};

use lj_analysis::identity::{audio_failure_identity, audio_vector_identity, IdentityDigests};
use lj_analysis::index::VectorTable;
use lj_analysis::scheduler::default_workers;
use lj_analysis::store::{FileStore, IndexStore, Snapshot, StoredRow};
use lj_map::kt::layout_progress::{Control, LayoutProgress};
use lj_map::kt::library_layout::{self, LayoutError, StoredLibraryLayout, MAX_TRACKS};
use lj_map::kt::library_layout_refresh::{self, MapLayoutResult};
use lj_map::kt::library_layout_store::{layout_entries, load_stored_layout, StoredEntries};
use lj_map::kt::library_vector_fusion::{self as fusion, LibraryVectorCoverage, VectorIndex};
use lj_map::kt::library_vector_rows::{rows_from_indexes, LibraryVectorRows, SharedIndex};
use lj_map::kt::map_embedding_backend::map_memory_budget;
use lj_map::kt::map_rebuild::{
    after_page_layout, rebuild_gate, refresh_input_version, stored_from_points, MapLayoutCache,
    MapRebuildOutcome, MapRebuildRequests, PageFollowUp, RebuildInputs, RequestTimeStore,
    MAP_REFRESH_ENABLED,
};
use lj_map::kt::map_refresh_state::{
    FileMapRefreshStateStore, MapRefreshSnapshot, MapRefreshStateStore,
};
use lj_map::kt::workers::Workers;
use lj_smart::cluster::region_identity::{self as identity, FileRegionIdentityStore};
use lj_smart::cluster::regions::{
    self, decode_identity, map_fallback_regions, map_fallback_should_apply,
    region_identity_enabled, track_tag_hash, PlaylistIdentity, RegionsInput,
};
use lj_smart::cluster::{Cancelled, LibraryWorld, Work};
use lj_smart::TrackDescriptor;

use crate::descriptor::smart_descriptor;
use crate::map::{MapLayout, MapPhase, MapSnapshot};
use crate::service::{stores_signature, RELOAD_EVERY};

/// The layout's file in the data folder: the phone's IndexStore format ("LJIX"), filed under
/// [`library_layout::cache_version`].
pub const LAYOUT_FILE: &str = "map_layout.bin";
/// When the deferred rebuild was first asked for (the phone keeps it in its settings,
/// `mapRebuildRequestedAtMs`): epoch milliseconds as text.
pub const REBUILD_REQUEST_FILE: &str = "map_rebuild_requested_at.txt";
/// Progress reaches the window at most this often (four times a second); a change of phase at
/// once.
pub const PUBLISH_EVERY: Duration = Duration::from_millis(250);
/// `MAP_LAYOUT_REUSE` (AppMapPage.kt): while the analysis runs, a layout computed this recently
/// for the same tracks is shown again although the vectors moved.
pub const LAYOUT_REUSE: Duration = Duration::from_secs(5 * 60);
/// The desktop's "idle" for the deferred rebuild: this long without an input from the window.
pub const IDLE_REBUILD_AFTER: Duration = Duration::from_secs(60);
/// The power supply is read at most this often while a rebuild that needs mains runs
/// (`MapRebuild.POWER_CHECK_EVERY`).
const POWER_CHECK_EVERY: Duration = Duration::from_secs(5);
/// The fused space's width (`LibraryRegionsService`'s `4L * coverage.size * 1344`).
const FUSED_DIM: usize = 1344;
const RESERVE: i64 = 8 * 1024 * 1024;

/// The analysis' progress as the map reads it (`AutomaticIndexingState`).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct AnalysisProgress {
    /// Tracks with a sound vector…
    pub done: usize,
    /// …of the tracks the library shows.
    pub total: usize,
    /// At work (or about to be).
    pub running: bool,
    /// Everything that can be analysed is (`indexing.complete`).
    pub complete: bool,
}

impl AnalysisProgress {
    /// The analysis service's status as the map reads it.
    pub fn of(status: &lj_app_analysis::Status) -> AnalysisProgress {
        AnalysisProgress {
            done: status.done,
            total: status.total,
            running: status.active(),
            complete: status.state == lj_app_analysis::State::Done,
        }
    }
}

/// What the service is built with.
pub struct MapServiceConfig {
    /// The app's data folder: the analysis' store files, and the map's own files.
    pub data_dir: PathBuf,
    /// Told after every new [`MapSnapshot`] (at most [`PUBLISH_EVERY`] apart while a layout
    /// reports progress).
    pub on_change: Option<Box<dyn Fn() + Send>>,
    /// The bytes the map's work may use (`availableMapWorkBytes`); `None`: [`desktop_budget`].
    pub work_budget_bytes: Option<i64>,
    /// Whether the computer runs on mains power; `None`: the system's answer (a computer without
    /// a battery is on mains).
    pub on_mains: Option<Arc<dyn Fn() -> bool + Send + Sync>>,
    /// Whether music plays: the layout then keeps to one thread, as the analysis does. `None`:
    /// never.
    pub playing: Option<Arc<dyn Fn() -> bool + Send + Sync>>,
    /// The clock in epoch milliseconds; `None` is the system's.
    pub clock: Option<Arc<dyn Fn() -> i64 + Send + Sync>>,
    /// See [`IDLE_REBUILD_AFTER`].
    pub idle_rebuild_after: Duration,
}

impl MapServiceConfig {
    /// A service over `data_dir` with the system's power, clock and memory.
    pub fn new(data_dir: PathBuf) -> MapServiceConfig {
        MapServiceConfig {
            data_dir,
            on_change: None,
            work_budget_bytes: None,
            on_mains: None,
            playing: None,
            clock: None,
            idle_rebuild_after: IDLE_REBUILD_AFTER,
        }
    }
}

/// The desktop's map work budget: a quarter of the memory this process may use, between 256 MiB
/// and 1 GiB (512 MiB when unknown). The phone measures its free heap (256-512 MB in all); a
/// computer has more, and a quarter leaves the player, SMART and the analysis their share. At
/// 10,000 tracks the regions need some 76 MB besides the fused space and the layout some 80 MB,
/// so any computer takes the phone's preferred paths (average linkage, streamed layout).
pub fn desktop_budget() -> i64 {
    const MIB: i64 = 1024 * 1024;
    lj_platform::memory::usable_memory().map_or(512 * MIB, |m| {
        (i64::try_from(m / 4).unwrap_or(i64::MAX)).clamp(256 * MIB, 1024 * MIB)
    })
}

enum LibraryTracks {
    Tracks(Arc<[lj_core::Track]>),
    Descriptors(Vec<TrackDescriptor>),
}

enum Input {
    Library {
        generation: u64,
        tracks: LibraryTracks,
        albums: Vec<(Option<String>, Vec<String>)>,
    },
    Analysis(AnalysisProgress),
    Smart(bool),
    /// The playlists, and whether they are all there are.
    Playlists(Vec<PlaylistIdentity>, bool),
    Pages,
    Rebuild,
    Shutdown,
}

/// What the window last passed on, so only a change goes on (and only some changes cancel).
#[derive(Default)]
struct Sent {
    analysis: Option<AnalysisProgress>,
    smart: Option<bool>,
    playlists: Option<(Vec<PlaylistIdentity>, bool)>,
    pages: Option<(bool, bool)>,
}

struct Shared {
    snapshot: Mutex<Arc<MapSnapshot>>,
    /// Bumped by every input that changes the work: a running job compares it with its own.
    epoch: AtomicU64,
    map_active: AtomicBool,
    for_you_active: AtomicBool,
    stopping: AtomicBool,
    library: AtomicU64,
    sent: Mutex<Sent>,
}

impl Shared {
    fn bump(&self) {
        self.epoch.fetch_add(1, Ordering::AcqRel);
    }
}

/// A cheap handle that reads the newest snapshot (for a thread that must not keep the service
/// alive).
#[derive(Clone)]
pub struct MapReader(Arc<Shared>);

impl MapReader {
    pub fn snapshot(&self) -> Arc<MapSnapshot> {
        Arc::clone(
            &self
                .0
                .snapshot
                .lock()
                .unwrap_or_else(PoisonError::into_inner),
        )
    }
}

/// The running service. Dropping it ends the thread (a running job stops at its next
/// cancellation point).
///
/// The deferred full rebuild (`MapRebuild`): the phone runs it from its scheduler on external
/// power while the device is idle, and in-app on a Map visit on external power once a request is
/// a day old. Here it runs when the computer is on mains, the analysis is not running, neither
/// the Map nor For You is open and the window passed nothing on for [`IDLE_REBUILD_AFTER`]
/// (the desktop's "idle"); also on a Map visit on mains once the request is a day old, as the
/// phone's fallback; and at once when asked ([`Self::request_rebuild`]). A rebuild that needs
/// mains stops when the power goes to battery; an idle one also when a page opens.
pub struct MapService {
    tx: Sender<Input>,
    shared: Arc<Shared>,
    thread: Mutex<Option<JoinHandle<()>>>,
}

impl MapService {
    /// Starts the thread. Nothing is read until the library arrives and a page is open.
    pub fn start(config: MapServiceConfig) -> MapService {
        let (tx, rx) = mpsc::channel();
        let shared = Arc::new(Shared {
            snapshot: Mutex::new(Arc::new(MapSnapshot::default())),
            epoch: AtomicU64::new(0),
            map_active: AtomicBool::new(false),
            for_you_active: AtomicBool::new(false),
            stopping: AtomicBool::new(false),
            library: AtomicU64::new(0),
            sent: Mutex::new(Sent::default()),
        });
        let s = Arc::clone(&shared);
        let thread = std::thread::Builder::new()
            .name("map".into())
            .spawn(move || {
                // The map is derived work: the sound, the window and SMART keep their priority.
                lj_platform::prio::lower_this_thread();
                Worker::new(config, s).run(&rx);
            })
            .expect("the map thread starts");
        MapService {
            tx,
            shared,
            thread: Mutex::new(Some(thread)),
        }
    }

    /// The newest snapshot.
    pub fn snapshot(&self) -> Arc<MapSnapshot> {
        self.reader().snapshot()
    }

    /// A handle that reads the snapshot without keeping the service alive.
    pub fn reader(&self) -> MapReader {
        MapReader(Arc::clone(&self.shared))
    }

    /// The library the window shows (hidden tracks left out), in its order, and its albums as
    /// the catalog lists them (title, member ids in album order: `LibraryCatalog.albums`).
    /// Returns the library's generation, which [`MapSnapshot::worlds_library`] names.
    pub fn set_library(
        &self,
        tracks: Arc<[lj_core::Track]>,
        albums: Vec<(Option<String>, Vec<String>)>,
    ) -> u64 {
        self.library(LibraryTracks::Tracks(tracks), albums)
    }

    /// A library already in SMART's descriptors (the stand libraries the checks replay).
    pub fn set_library_descriptors(
        &self,
        tracks: Vec<TrackDescriptor>,
        albums: Vec<(Option<String>, Vec<String>)>,
    ) -> u64 {
        self.library(LibraryTracks::Descriptors(tracks), albums)
    }

    fn library(&self, tracks: LibraryTracks, albums: Vec<(Option<String>, Vec<String>)>) -> u64 {
        let generation = self.shared.library.fetch_add(1, Ordering::AcqRel) + 1;
        self.shared.bump();
        self.send(Input::Library {
            generation,
            tracks,
            albums,
        });
        generation
    }

    /// The analysis' progress (cheap: only a change goes on; only its finishing cancels).
    pub fn set_analysis(&self, progress: AnalysisProgress) {
        let mut sent = self.sent();
        if sent.analysis == Some(progress) {
            return;
        }
        if sent.analysis.map(|a| a.complete) != Some(progress.complete) {
            self.shared.bump();
        }
        sent.analysis = Some(progress);
        drop(sent);
        self.send(Input::Analysis(progress));
    }

    /// "Use SMART" (`smartEnabled`): off, nothing is read, computed or held.
    pub fn set_smart_enabled(&self, enabled: bool) {
        let mut sent = self.sent();
        if sent.smart == Some(enabled) {
            return;
        }
        sent.smart = Some(enabled);
        drop(sent);
        self.shared.bump();
        self.send(Input::Smart(enabled));
    }

    /// The listener's playlists, in their order (`PlaylistPresentationIdentity`): they name
    /// regions. `complete`: they are all there are. Where they could not (all) be read, no region
    /// loses the name of a playlist that is not among them.
    pub fn set_playlists(&self, playlists: Vec<PlaylistIdentity>, complete: bool) {
        let mut sent = self.sent();
        let same = |(p, c): &(Vec<PlaylistIdentity>, bool)| *p == playlists && *c == complete;
        if sent.playlists.as_ref().is_some_and(same) {
            return;
        }
        sent.playlists = Some((playlists.clone(), complete));
        drop(sent);
        self.shared.bump();
        self.send(Input::Playlists(playlists, complete));
    }

    /// Which of the two pages is open (`mapPageActive`, `forYouPageActive`). Leaving the Map
    /// cancels its layout; leaving both cancels the regions.
    pub fn set_pages(&self, map: bool, for_you: bool) {
        let mut sent = self.sent();
        if sent.pages == Some((map, for_you)) {
            return;
        }
        sent.pages = Some((map, for_you));
        drop(sent);
        self.shared.map_active.store(map, Ordering::Release);
        self.shared.for_you_active.store(for_you, Ordering::Release);
        self.send(Input::Pages);
    }

    /// Runs the full rebuild now (regions rediscovered, the layout built afresh), when the
    /// analysis is not running.
    pub fn request_rebuild(&self) {
        self.shared.bump();
        self.send(Input::Rebuild);
    }

    fn sent(&self) -> std::sync::MutexGuard<'_, Sent> {
        self.shared
            .sent
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
    }

    fn send(&self, input: Input) {
        let _ = self.tx.send(input);
    }

    /// Ends the thread and waits for it.
    pub fn shutdown(&self) {
        self.shared.stopping.store(true, Ordering::Release);
        self.send(Input::Shutdown);
        let thread = self
            .thread
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .take();
        if let Some(t) = thread {
            let _ = t.join();
        }
    }
}

impl Drop for MapService {
    fn drop(&mut self) {
        self.shutdown();
    }
}

/// A vector table as the fusion reads it (halves widened to floats, as the engine hands them out).
struct TableIndex(VectorTable);

impl VectorIndex for TableIndex {
    fn vector(&self, id: &str) -> Option<Vec<f32>> {
        self.0.vector(id)
    }
}

type Signature = Vec<(String, u64, Option<std::time::SystemTime>)>;

/// The stored rows, read as the engine reads them.
struct Vectors {
    audio: Arc<TableIndex>,
    text: Arc<TableIndex>,
    /// Ids whose stored failure still matches the file (`audioFailures`).
    failed: HashSet<String>,
    /// The audio store could not be read (`audioIndexUnreadable`).
    unreadable: bool,
    signature: Signature,
    /// When the files were last read, or last found unchanged.
    loaded_at: Instant,
    generation: u64,
}

/// The library as the map reads it.
struct Lib {
    generation: u64,
    tracks: Arc<[TrackDescriptor]>,
    ids: Arc<[String]>,
    albums: Vec<(Option<String>, Vec<String>)>,
    /// FNV of every track's world identity (`descriptorIdentity`).
    tags: i64,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
struct Readiness {
    metadata: bool,
    audio: bool,
}

/// `LibraryWorldsKey` plus the readiness and novelty the phone compares beside it.
#[derive(Clone, Debug, PartialEq)]
struct RegionsKey {
    ids: Arc<[String]>,
    tags: i64,
    source: &'static str,
    fingerprint: i64,
    playlists: Vec<PlaylistIdentity>,
    playlists_complete: bool,
    readiness: Readiness,
}

/// What the Map's effect is keyed on (AppMapPage.kt), with the vectors as the desktop reads them.
#[derive(Clone, Debug, PartialEq)]
struct LayoutKey {
    library: u64,
    vectors: u64,
    worlds: u64,
    readiness: Readiness,
    rebuild: u64,
    visit: u64,
    discovery_failed: bool,
}

/// The persisted request time (`AppSettings.read/writeMapRebuildRequestedAtMs`).
struct RequestFile(PathBuf);

impl RequestTimeStore for RequestFile {
    fn persisted(&mut self) -> i64 {
        std::fs::read_to_string(&self.0)
            .ok()
            .and_then(|s| s.trim().parse().ok())
            .unwrap_or(0)
    }

    fn persist(&mut self, epoch_ms: i64) {
        if epoch_ms == 0 {
            let _ = std::fs::remove_file(&self.0);
        } else {
            let _ = lj_core::atomic_file::write(&self.0, epoch_ms.to_string().as_bytes());
        }
    }
}

/// What the window reads, as the worker last set it.
struct Out {
    shared: Arc<Shared>,
    on_change: Option<Box<dyn Fn() + Send>>,
    phase: MapPhase,
    layout: Option<Arc<MapLayout>>,
    worlds: Arc<[LibraryWorld]>,
    worlds_library: u64,
    worlds_revision: u64,
    map_regions: Arc<[LibraryWorld]>,
    progress: Option<f32>,
    last: Instant,
}

impl Out {
    /// Publishes what changed; a progress-only change at most every [`PUBLISH_EVERY`].
    fn publish(&mut self, progress_only: bool) {
        if progress_only && self.last.elapsed() < PUBLISH_EVERY {
            return;
        }
        let mut current = self
            .shared
            .snapshot
            .lock()
            .unwrap_or_else(PoisonError::into_inner);
        let same = current.phase == self.phase
            && current.progress == self.progress
            && current.worlds_library == self.worlds_library
            && current.worlds_revision == self.worlds_revision
            && Arc::ptr_eq(&current.worlds, &self.worlds)
            && Arc::ptr_eq(&current.map_regions, &self.map_regions)
            && match (&current.layout, &self.layout) {
                (None, None) => true,
                (Some(a), Some(b)) => Arc::ptr_eq(a, b),
                _ => false,
            };
        if same {
            return;
        }
        *current = Arc::new(MapSnapshot {
            revision: current.revision + 1,
            phase: self.phase.clone(),
            layout: self.layout.clone(),
            worlds: Arc::clone(&self.worlds),
            worlds_library: self.worlds_library,
            worlds_revision: self.worlds_revision,
            map_regions: Arc::clone(&self.map_regions),
            progress: self.progress,
        });
        drop(current);
        self.last = Instant::now();
        if let Some(f) = &self.on_change {
            f();
        }
    }

    fn set_phase(&mut self, phase: MapPhase) {
        self.phase = phase;
        self.publish(false);
    }

    fn set_worlds(&mut self, worlds: Vec<LibraryWorld>, library: u64) {
        if *self.worlds != worlds[..] {
            self.worlds = worlds.into();
            self.worlds_revision += 1;
        }
        self.worlds_library = library;
    }
}

struct Worker {
    data_dir: PathBuf,
    budget: i64,
    on_mains: Arc<dyn Fn() -> bool + Send + Sync>,
    playing: Arc<dyn Fn() -> bool + Send + Sync>,
    clock: Arc<dyn Fn() -> i64 + Send + Sync>,
    idle_after: Duration,
    shared: Arc<Shared>,
    /// The epoch of the inputs taken so far: a job begun with an input still waiting is one of
    /// old inputs, and stops at once.
    epoch: u64,
    out: Out,
    lib: Option<Lib>,
    analysis: Option<AnalysisProgress>,
    smart: bool,
    playlists: Vec<PlaylistIdentity>,
    playlists_complete: bool,
    pages: (bool, bool),
    /// Bumped whenever a page opens (the effects' keys).
    visits: u64,
    /// The last input, or the last try of the idle rebuild.
    last_input: Instant,
    /// The idle rebuild could not run with what there is: it waits for an input.
    idle_not_ready: bool,
    vectors: Option<Vectors>,
    vectors_loaded: u64,
    coverage: Option<((u64, u64), Option<LibraryVectorCoverage>)>,
    readiness: Option<Readiness>,
    // The regions (`LibraryWorldsState`, `RegionIdentityKeeper.current`).
    regions_trigger: u64,
    regions_done: Option<u64>,
    /// The generation of the rows the regions were last settled for.
    regions_vectors: u64,
    regions_key: Option<RegionsKey>,
    worlds_ids: Option<Arc<[String]>>,
    discovery_failed: bool,
    memory_limited: bool,
    identity: Option<identity::RegionIdentitySnapshot>,
    identity_store: FileRegionIdentityStore,
    // The layout (`MapPageCache`) and the rebuild (`MapRebuild`).
    cache: MapLayoutCache,
    layout_key: Option<LayoutKey>,
    refresh_store: FileMapRefreshStateStore,
    requests: MapRebuildRequests,
    request_file: RequestFile,
    rebuild_asked: bool,
}

/// What a running job checks: no newer input, no shutdown, and its page still open.
struct Alive {
    shared: Arc<Shared>,
    epoch: u64,
    need: Need,
}

#[derive(Clone, Copy)]
enum Need {
    /// The regions: the Map or For You open.
    Regions,
    /// The layout: the Map open.
    Layout,
    /// An asked-for rebuild: nothing but newer inputs.
    Asked,
}

impl Alive {
    fn new(shared: &Arc<Shared>, epoch: u64, need: Need) -> Alive {
        Alive {
            shared: Arc::clone(shared),
            epoch,
            need,
        }
    }

    fn get(&self) -> bool {
        let s = &self.shared;
        if s.stopping.load(Ordering::Acquire) || s.epoch.load(Ordering::Acquire) != self.epoch {
            return false;
        }
        let map = s.map_active.load(Ordering::Acquire);
        match self.need {
            Need::Regions => map || s.for_you_active.load(Ordering::Acquire),
            Need::Layout => map,
            Need::Asked => true,
        }
    }
}

fn now_ms() -> i64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |d| d.as_millis() as i64)
}

/// The threads the regions and a layout may use, by the analysis' rule: its number of workers
/// ([`default_workers`]), one while music plays or the computer runs on battery.
struct LayoutThreads {
    on_mains: Arc<dyn Fn() -> bool + Send + Sync>,
    playing: Arc<dyn Fn() -> bool + Send + Sync>,
    /// The power supply as last read: at most every [`POWER_CHECK_EVERY`].
    mains: Cell<Option<(Instant, bool)>>,
}

impl LayoutThreads {
    fn now(&self) -> usize {
        if (self.playing)() {
            return 1;
        }
        let mains = match self.mains.get() {
            Some((read, mains)) if read.elapsed() < POWER_CHECK_EVERY => mains,
            _ => {
                let mains = (self.on_mains)();
                self.mains.set(Some((Instant::now(), mains)));
                mains
            }
        };
        if mains {
            default_workers()
        } else {
            1
        }
    }

    fn workers<'a>(now: &'a dyn Fn() -> usize) -> Workers<'a> {
        Workers {
            most: default_workers(),
            now: Some(now),
            on_start: Some(lj_platform::prio::lower_this_thread),
        }
    }
}

/// The system's answer: on mains unless a battery says otherwise.
fn system_on_mains() -> bool {
    lj_platform::power::power().is_none_or(|p| !p.on_battery)
}

/// FNV-1a 64 over values (the descriptor identity, compared rather than kept).
fn fnv(values: impl Iterator<Item = i64>) -> i64 {
    let mut h: i64 = -0x340d_631b_7bdd_dcdb;
    for v in values {
        h = (h ^ v).wrapping_mul(0x0000_0100_0000_01b3);
    }
    h
}

/// `IndexStore.loadMapLayoutOrEmpty()`: the stored layout, or an empty one for anything missing,
/// foreign or corrupt.
fn load_layout(dir: &Path) -> StoredLibraryLayout {
    let mut store = FileStore::new(dir, LAYOUT_FILE, false);
    load_stored_layout(&mut |version: &str| -> Option<StoredEntries> {
        match store.load_snapshot(version) {
            Ok(Some(s)) => Some(s.rows.into_iter().map(|r| (r.id, r.vector)).collect()),
            Ok(None) => None,
            Err(e) => {
                eprintln!("[map] could not load the cached map layout: {e}");
                None
            }
        }
    })
}

/// `IndexStore.saveMapLayoutBestEffort`: a failed write is logged; the layout in memory stays.
fn save_layout(dir: &Path, points: &[library_layout::LayoutPoint], fingerprint: i64) {
    let entries = match layout_entries(points, (fingerprint >= 0).then_some(fingerprint)) {
        Ok(e) => e,
        Err(e) => {
            eprintln!("[map] could not save the derived map layout: {e}");
            return;
        }
    };
    let rows = entries
        .into_iter()
        .map(|(id, v)| StoredRow {
            id,
            vector: v.to_vec(),
            identity: None,
        })
        .collect();
    let mut store = FileStore::new(dir, LAYOUT_FILE, false);
    if let Err(e) = store.save_snapshot(
        library_layout::cache_version(),
        &Snapshot {
            rows,
            failed: Vec::new(),
        },
    ) {
        eprintln!("[map] could not save the derived map layout: {e:?}");
    }
}

/// Keeps the refresh state of the layout just saved. One that cannot be written leaves none (an
/// older one describes another layout): the next change rebuilds, and nothing is tried again
/// before it.
fn save_refresh_state(store: &FileMapRefreshStateStore, snapshot: Option<&MapRefreshSnapshot>) {
    if let Some(s) = snapshot {
        match store.save(s) {
            Ok(()) => return,
            Err(e) => eprintln!("[map] the refresh state could not be saved: {e}"),
        }
    }
    if let Err(e) = store.clear() {
        eprintln!("[map] the old refresh state could not be removed: {e}");
    }
}

impl Worker {
    fn new(config: MapServiceConfig, shared: Arc<Shared>) -> Worker {
        let dir = config.data_dir;
        Worker {
            budget: config.work_budget_bytes.unwrap_or_else(desktop_budget),
            on_mains: config.on_mains.unwrap_or_else(|| Arc::new(system_on_mains)),
            playing: config.playing.unwrap_or_else(|| Arc::new(|| false)),
            clock: config.clock.unwrap_or_else(|| Arc::new(now_ms)),
            idle_after: config.idle_rebuild_after,
            out: Out {
                shared: Arc::clone(&shared),
                on_change: config.on_change,
                phase: MapPhase::NoLibrary,
                layout: None,
                worlds: Arc::from(Vec::new()),
                worlds_library: 0,
                worlds_revision: 0,
                map_regions: Arc::from(Vec::new()),
                progress: None,
                last: Instant::now(),
            },
            epoch: shared.epoch.load(Ordering::Acquire),
            shared,
            lib: None,
            analysis: None,
            smart: true,
            playlists: Vec::new(),
            playlists_complete: false,
            pages: (false, false),
            visits: 0,
            last_input: Instant::now(),
            idle_not_ready: false,
            vectors: None,
            vectors_loaded: 0,
            coverage: None,
            readiness: None,
            regions_trigger: 1,
            regions_done: None,
            regions_vectors: 0,
            regions_key: None,
            worlds_ids: None,
            discovery_failed: false,
            memory_limited: false,
            identity: None,
            identity_store: FileRegionIdentityStore::new(&dir),
            cache: MapLayoutCache::default(),
            layout_key: None,
            refresh_store: FileMapRefreshStateStore::new(&dir),
            requests: MapRebuildRequests::default(),
            request_file: RequestFile(dir.join(REBUILD_REQUEST_FILE)),
            rebuild_asked: false,
            data_dir: dir,
        }
    }

    fn run(mut self, rx: &Receiver<Input>) {
        self.resume_pending();
        loop {
            let input = match self.next_wake() {
                None => rx.recv().map_err(|_| RecvTimeoutError::Disconnected),
                Some(at) => rx.recv_timeout(at.saturating_duration_since(Instant::now())),
            };
            match input {
                Ok(input) => {
                    if !self.handle(input) {
                        return;
                    }
                }
                Err(RecvTimeoutError::Timeout) => {}
                Err(RecvTimeoutError::Disconnected) => return,
            }
            if !self.take_waiting(rx) {
                return;
            }
            self.step();
        }
    }

    /// Takes the inputs that wait; false when one of them ends the thread. The epoch is read
    /// before each look: an input that comes after the last one stops what is begun without it.
    fn take_waiting(&mut self, rx: &Receiver<Input>) -> bool {
        loop {
            self.epoch = self.shared.epoch.load(Ordering::Acquire);
            match rx.try_recv() {
                Ok(input) => {
                    if !self.handle(input) {
                        return false;
                    }
                }
                Err(_) => return true,
            }
        }
    }

    /// `MapRebuild.resumePending`: once per start, a rebuild the stored state still asks for.
    fn resume_pending(&mut self) {
        let store = &self.refresh_store;
        let identity_store = &self.identity_store;
        let now = (self.clock)();
        let enabled = MAP_REFRESH_ENABLED && self.smart;
        self.requests.resume_pending::<()>(
            now,
            enabled,
            &mut || Ok(store.load().map(|s| (s.changed_since_full, s.stale))),
            &mut || Ok(stored_identity_pending(identity_store)),
            &mut || {},
            &mut self.request_file,
        );
    }

    /// When the loop wakes without an input: the deferred reload of new rows, the idle rebuild.
    fn next_wake(&self) -> Option<Instant> {
        let mut at: Option<Instant> = None;
        let mut take = |t: Instant| at = Some(at.map_or(t, |a| a.min(t)));
        if let Some(v) = &self.vectors {
            if self.analysis.is_some_and(|a| a.running) {
                take(v.loaded_at + RELOAD_EVERY);
            }
        }
        if self.idle_rebuild_waits() && self.pages == (false, false) {
            take(self.last_input + self.idle_after);
        }
        at
    }

    fn handle(&mut self, input: Input) -> bool {
        self.last_input = Instant::now();
        self.idle_not_ready = false;
        match input {
            Input::Shutdown => return false,
            Input::Library {
                generation,
                tracks,
                albums,
            } => {
                let tracks: Arc<[TrackDescriptor]> = match tracks {
                    LibraryTracks::Tracks(t) => t.iter().map(smart_descriptor).collect(),
                    LibraryTracks::Descriptors(d) => d.into(),
                };
                let ids: Arc<[String]> = tracks.iter().map(|t| t.id.clone()).collect();
                let tags = fnv(tracks.iter().map(track_tag_hash));
                // The rows held are those of the songs there were: one that is back (its drive was
                // away) has its row in files that did not change.
                let gained = self.lib.as_ref().is_some_and(|old| {
                    let old: HashSet<&str> = old.ids.iter().map(String::as_str).collect();
                    ids.iter().any(|id| !old.contains(id.as_str()))
                });
                if gained {
                    self.vectors = None;
                }
                self.lib = Some(Lib {
                    generation,
                    tracks,
                    ids,
                    albums,
                    tags,
                });
                self.coverage = None;
                self.regions_trigger += 1;
            }
            Input::Analysis(a) => self.analysis = Some(a),
            Input::Smart(on) => {
                self.smart = on;
                self.regions_trigger += 1;
            }
            Input::Playlists(p, complete) => {
                self.playlists = p;
                self.playlists_complete = complete;
                self.regions_trigger += 1;
            }
            Input::Pages => {
                let pages = (
                    self.shared.map_active.load(Ordering::Acquire),
                    self.shared.for_you_active.load(Ordering::Acquire),
                );
                if pages != self.pages && (pages.0 || pages.1) {
                    // The effects restart with their keys: a cheap check when nothing changed.
                    self.regions_trigger += 1;
                    if pages.0 && !self.pages.0 {
                        self.visits += 1;
                    }
                }
                self.pages = pages;
            }
            Input::Rebuild => self.rebuild_asked = true,
        }
        true
    }

    fn stopping(&self) -> bool {
        self.shared.stopping.load(Ordering::Acquire)
    }

    /// Does what the inputs ask for, in the phone's order.
    fn step(&mut self) {
        if self.stopping() {
            return;
        }
        if !self.smart {
            self.smart_off();
            return;
        }
        let Some(lib) = &self.lib else {
            return;
        };
        if lib.tracks.is_empty() {
            self.vectors = None;
            self.out.layout = None;
            self.out.map_regions = Arc::from(Vec::new());
            self.out.progress = None;
            self.out.set_phase(MapPhase::NoLibrary);
            return;
        }
        let (map, for_you) = self.pages;
        if self.rebuild_asked {
            self.rebuild_asked = false;
            self.run_rebuild("asked", Need::Asked);
        }
        if !map && !for_you {
            if self.idle_rebuild_waits() && self.last_input.elapsed() >= self.idle_after {
                if (self.on_mains)() {
                    let outcome = self.run_rebuild("idle", Need::Regions);
                    self.idle_not_ready = matches!(
                        outcome,
                        MapRebuildOutcome::NotReady | MapRebuildOutcome::Failed
                    );
                }
                // Whatever came of it, and on battery too, the next try waits for another quiet
                // spell.
                self.last_input = Instant::now();
            }
            // Only the two pages read the rows: the memory goes back while neither is open.
            self.vectors = None;
            self.coverage = None;
            if !matches!(self.out.phase, MapPhase::Ready { .. }) {
                let phase = self.indexing_phase();
                self.out.set_phase(phase);
            }
            return;
        }
        self.ensure_vectors();
        let ready = self.readiness();
        if self.readiness != Some(ready) {
            self.readiness = Some(ready);
            self.regions_trigger += 1;
        }
        // A replaced file's new sound changes the rows and nothing else. While the analysis runs
        // they change all the time: the regions wait for its end.
        let rows = self.vectors.as_ref().map_or(0, |v| v.generation);
        if self.regions_vectors != rows && !self.analysis.is_some_and(|a| a.running) {
            self.regions_trigger += 1;
        }
        if !ready.metadata && !ready.audio {
            let phase = self.indexing_phase();
            self.out.set_phase(phase);
            // The analysis may end with nothing new (a file tried again in vain): the layout is
            // still to say that it is ready then.
            self.layout_key = None;
            return;
        }
        let alive = Alive::new(&self.shared, self.epoch, Need::Regions);
        if self.regions(ready, false, &|| alive.get()).is_err() {
            return;
        }
        if map {
            self.layout(ready);
            // The map there is shows meanwhile; then what the rebuild found.
            if self.fallback_due(ready) {
                let trigger = self.requests.next_fallback();
                self.run_rebuild(&trigger, Need::Layout);
                self.layout(ready);
            }
        }
    }

    /// Whether the rebuild nobody got to in a day is due on this visit to the Map.
    fn fallback_due(&mut self, ready: Readiness) -> bool {
        MAP_REFRESH_ENABLED
            && ready.audio
            && matches!(self.out.phase, MapPhase::Ready { .. })
            && self
                .requests
                .fallback_due((self.clock)(), (self.on_mains)())
    }

    /// "Use SMART" off: no worlds are shown, so none are kept (App.kt 4730-4740).
    fn smart_off(&mut self) {
        self.vectors = None;
        self.coverage = None;
        self.identity = None;
        self.regions_key = None;
        self.regions_done = None;
        self.worlds_ids = None;
        self.layout_key = None;
        self.cache = MapLayoutCache::default();
        self.out.layout = None;
        self.out.set_worlds(Vec::new(), 0);
        self.out.map_regions = Arc::from(Vec::new());
        self.out.progress = None;
        self.out.set_phase(MapPhase::SmartOff);
    }

    fn indexing_phase(&self) -> MapPhase {
        let total = self.lib.as_ref().map_or(0, |l| l.tracks.len());
        match self.analysis {
            Some(a) => MapPhase::Indexing {
                analysed: a.done,
                total: if a.total > 0 { a.total } else { total },
                running: a.running,
            },
            None => MapPhase::Indexing {
                analysed: self.vectors.as_ref().map_or(0, |v| {
                    let lib = self.lib.as_ref();
                    lib.map_or(0, |l| {
                        l.ids.iter().filter(|id| v.audio.0.contains(id)).count()
                    })
                }),
                total,
                running: false,
            },
        }
    }

    /// Reads the stored rows when none are held or the files changed: at once after the
    /// analysis stopped, at most every [`RELOAD_EVERY`] while it runs (as SMART does).
    fn ensure_vectors(&mut self) {
        if let Some(v) = &mut self.vectors {
            let running = self.analysis.is_some_and(|a| a.running);
            if running && v.loaded_at.elapsed() < RELOAD_EVERY {
                return;
            }
            if stores_signature(&self.data_dir) == v.signature {
                v.loaded_at = Instant::now();
                return;
            }
        }
        // The old tables go first: never two copies at once.
        self.vectors = None;
        self.coverage = None;
        let Some(lib) = &self.lib else {
            return;
        };
        self.vectors_loaded += 1;
        self.vectors = Some(load_vectors(
            &self.data_dir,
            &lib.tracks,
            self.vectors_loaded,
        ));
    }

    /// `metadataVectorsReady` / `audioVectorsReady`: the analysis says it is complete, or the
    /// stored rows already cover the library (a relaunch shows the map before the analysis has
    /// looked again).
    fn readiness(&self) -> Readiness {
        let (Some(lib), Some(v)) = (&self.lib, &self.vectors) else {
            return Readiness::default();
        };
        let audio_rows = lib
            .ids
            .iter()
            .all(|id| v.audio.0.contains(id) || v.failed.contains(id));
        let audio = self.analysis.is_some_and(|a| a.complete) || audio_rows;
        // A song that tells nothing of itself never has a text row, and does not hold up the rest.
        let mut any = false;
        let metadata = audio
            || lib.tracks.iter().all(|t| {
                let row = v.text.0.contains(&t.id);
                any |= row;
                row || tells_nothing(t)
            }) && any;
        Readiness { metadata, audio }
    }

    /// `engine.libraryMixCoverage(loadedIds)`, kept until the library or the rows change.
    fn coverage(&mut self) -> Option<LibraryVectorCoverage> {
        let lib = self.lib.as_ref()?;
        let v = self.vectors.as_ref()?;
        let key = (lib.generation, v.generation);
        if let Some((k, c)) = &self.coverage {
            if *k == key {
                return c.clone();
            }
        }
        let c = fusion::coverage(
            &lib.ids,
            &*v.audio,
            Some(&*v.text),
            lj_smart::snapshot::AUDIO_DIM,
            lj_smart::snapshot::TEXT_DIM,
        );
        self.coverage = Some((key, c.clone()));
        c
    }

    /// The regions are as good as the rows held now allow, for the inputs up to `trigger`.
    fn regions_settled(&mut self, trigger: u64) {
        self.regions_done = Some(trigger);
        self.regions_vectors = self.vectors.as_ref().map_or(0, |v| v.generation);
    }

    /// `LibraryRegionsService.refresh`: the worlds for the library unless they were found from the
    /// same inputs; `Err` when cancelled.
    fn regions(
        &mut self,
        ready: Readiness,
        rebuild: bool,
        alive: &dyn Fn() -> bool,
    ) -> Result<(), Cancelled> {
        if !rebuild && self.regions_done == Some(self.regions_trigger) {
            return Ok(());
        }
        let trigger = self.regions_trigger;
        let Some(coverage) = self.coverage() else {
            // No row covers the library: nothing to cluster (the phone returns quietly).
            self.regions_settled(trigger);
            return Ok(());
        };
        let (Some(lib), Some(v)) = (&self.lib, &self.vectors) else {
            return Ok(());
        };
        let key = RegionsKey {
            ids: Arc::clone(&lib.ids),
            tags: lib.tags,
            source: coverage.source().name(),
            fingerprint: coverage.fingerprint(),
            playlists: self.playlists.clone(),
            playlists_complete: self.playlists_complete,
            readiness: ready,
        };
        if !rebuild && self.regions_key.as_ref() == Some(&key) {
            // A refused newer population must not hide reusable regions (the phone's comment).
            self.memory_limited = false;
            self.worlds_ids = Some(Arc::clone(&lib.ids));
            let generation = lib.generation;
            self.out.worlds_library = generation;
            self.out.publish(false);
            self.regions_settled(trigger);
            return Ok(());
        }
        self.memory_limited = self.budget < 4 * coverage.size() as i64 * FUSED_DIM as i64 + RESERVE;
        if self.memory_limited {
            self.regions_settled(trigger);
            if self.pages.0 {
                self.out.set_phase(MapPhase::MemoryLimited);
            }
            return Ok(());
        }
        let identity_on =
            region_identity_enabled(MAP_REFRESH_ENABLED, false) && ready.audio && !v.unreadable;
        let previous = match self.identity.clone() {
            Some(p) => Some(p),
            None => self
                .identity_store
                .load()
                .and_then(|b| decode_identity(&b, &lib.tracks)),
        };
        let Some(space) = fusion::build(
            &lib.ids,
            &*v.audio,
            Some(&*v.text),
            lj_smart::snapshot::AUDIO_DIM,
            lj_smart::snapshot::TEXT_DIM,
        ) else {
            self.regions_settled(trigger);
            return Ok(());
        };
        if self.pages.0 && self.out.layout.is_none() {
            // Finding the regions is the first part of a first map: say so.
            self.out.progress = Some(0.0);
            self.out.set_phase(MapPhase::Building {
                fraction: 0.0,
                since_ms: (self.clock)(),
            });
        }
        let started = Instant::now();
        let semantics = HashMap::new();
        let (audio, text): (SharedIndex<'static>, SharedIndex<'static>) =
            (v.audio.clone(), v.text.clone());
        let ids = Arc::clone(&lib.ids);
        let mut rows = || -> Option<LibraryVectorRows<'static>> {
            rows_from_indexes(
                &ids,
                audio.clone(),
                Some(text.clone()),
                lj_smart::snapshot::AUDIO_DIM,
                lj_smart::snapshot::TEXT_DIM,
            )
        };
        let threads = self.layout_threads();
        let now = || threads.now();
        let playlist_names = self
            .playlists_complete
            .then(|| regions::playlist_names(&self.playlists));
        let out = regions::refresh(
            RegionsInput {
                library: &lib.tracks,
                space,
                semantics: &semantics,
                playlists: &self.playlists,
                playlist_names: playlist_names.as_ref(),
                albums: &lib.albums,
                include_novelty_mixes: false,
                metadata_ready: ready.metadata,
                audio_ready: ready.audio,
                work_budget_bytes: self.budget - 4 * coverage.size() as i64 * FUSED_DIM as i64,
                identity_enabled: identity_on,
                previous_identity: previous.clone(),
                rebuild,
            },
            &mut rows,
            Work::alone(alive).with_workers(LayoutThreads::workers(&now)),
        )?;
        eprintln!(
            "[map] {} regions ({:?}, {} tracks, rebuild={rebuild}, identity={identity_on}) in {} ms",
            out.worlds.len(),
            out.outcome,
            coverage.size(),
            started.elapsed().as_millis()
        );
        match out.identity {
            Some(snapshot) => {
                // A failed write only costs one rediscovery after the next start.
                if let Err(e) = self.identity_store.save(&identity::encode(&snapshot)) {
                    eprintln!("[map] the region identity could not be saved: {e}");
                }
                self.identity = Some(snapshot);
            }
            None => self.identity = previous,
        }
        if out.rebuild_wanted {
            let now = (self.clock)();
            self.requests
                .requested(false, now, &mut || {}, &mut self.request_file, true);
        }
        let generation = lib.generation;
        self.worlds_ids = Some(Arc::clone(&lib.ids));
        self.out.set_worlds(out.worlds, generation);
        self.out.publish(false);
        self.regions_key = Some(key);
        self.regions_settled(trigger);
        self.discovery_failed = false;
        Ok(())
    }

    /// The Map page's effect (`rememberMapPageModel`): the regions it draws, then the layout from
    /// memory, disk or a computation.
    fn layout(&mut self, ready: Readiness) {
        let Some(coverage) = self.coverage() else {
            return;
        };
        if coverage.size() > MAX_TRACKS {
            self.out.set_phase(MapPhase::TooLarge {
                tracks: coverage.size(),
            });
            return;
        }
        if self.memory_limited {
            self.out.set_phase(MapPhase::MemoryLimited);
            return;
        }
        let Some(lib) = &self.lib else {
            return;
        };
        let current: &[LibraryWorld] = if self.worlds_ids.as_deref() == Some(&lib.ids[..]) {
            &self.out.worlds
        } else {
            &[]
        };
        let worlds_ids: &[String] = self.worlds_ids.as_deref().unwrap_or(&[]);
        let regions: Arc<[LibraryWorld]> =
            if map_fallback_should_apply(current, worlds_ids, &lib.ids) {
                map_fallback_regions(&lib.tracks, coverage.track_ids()).into()
            } else if current.is_empty() {
                Arc::from(Vec::new())
            } else {
                Arc::clone(&self.out.worlds)
            };
        if regions.is_empty() {
            self.out.map_regions = regions;
            let phase = if self.discovery_failed {
                MapPhase::Unavailable {
                    reason: "the regions could not be found".into(),
                }
            } else {
                self.indexing_phase()
            };
            self.out.set_phase(phase);
            return;
        }
        let key = LayoutKey {
            library: lib.generation,
            vectors: self.vectors.as_ref().map_or(0, |v| v.generation),
            worlds: self.out.worlds_revision,
            readiness: ready,
            rebuild: self.requests.revision(),
            visit: self.visits,
            discovery_failed: self.discovery_failed,
        };
        if self.layout_key.as_ref() == Some(&key) && !Arc::ptr_eq(&regions, &self.out.map_regions) {
            self.out.map_regions = regions;
            self.out.publish(false);
            return;
        }
        if self.layout_key.as_ref() == Some(&key) {
            return;
        }
        let stable = self.out.phase.clone();
        let source = coverage.source();
        let alive = Alive::new(&self.shared, self.epoch, Need::Layout);
        let is_active = || alive.get();
        let dir = self.data_dir.clone();
        let mut cache = std::mem::take(&mut self.cache);
        let reuse = if ready.audio {
            Duration::ZERO
        } else {
            LAYOUT_REUSE
        };
        let revision = self.requests.revision();
        let built = cache.layout(
            coverage.track_ids(),
            coverage.fingerprint(),
            &mut || Ok(load_layout(&dir)),
            &mut |previous| self.compute_layout(previous, &coverage, ready, &is_active),
            reuse,
            Some(source.name()),
            revision,
        );
        self.cache = cache;
        self.out.progress = None;
        match built {
            Ok(Some(stored)) => {
                let ids: Arc<[String]> = coverage.track_ids().to_vec().into();
                let xy: Arc<[[f32; 2]]> = ids
                    .iter()
                    .map(|id| stored.positions.get(id).copied().unwrap_or([0.5, 0.5]))
                    .collect();
                let layout = MapLayout { ids, xy, source };
                let same = self.out.layout.as_deref() == Some(&layout);
                if !same {
                    self.out.layout = Some(Arc::new(layout));
                }
                self.out.map_regions = regions;
                self.layout_key = Some(key);
                self.out.set_phase(MapPhase::Ready { rebuilding: false });
            }
            Ok(None) => {
                // The population changed while the rows were read: the next change re-runs it.
                self.layout_key = Some(key);
                self.out.set_phase(stable);
            }
            Err(LayoutError::Cancelled(_)) => {
                let phase = match stable {
                    MapPhase::Building { .. } => self.indexing_phase(),
                    MapPhase::Ready { .. } => MapPhase::Ready { rebuilding: false },
                    other => other,
                };
                self.out.set_phase(phase);
            }
            Err(LayoutError::TooLarge { tracks }) => {
                self.layout_key = Some(key);
                self.out.set_phase(MapPhase::TooLarge { tracks });
            }
            Err(LayoutError::Unavailable(u)) => {
                self.layout_key = Some(key);
                eprintln!("[map] the layout is unavailable: {u}");
                let phase = if u.memory_limited {
                    MapPhase::MemoryLimited
                } else if matches!(stable, MapPhase::Ready { .. }) {
                    // A warm page keeps showing.
                    MapPhase::Ready { rebuilding: false }
                } else {
                    MapPhase::Unavailable { reason: u.reason }
                };
                self.out.set_phase(phase);
            }
        }
    }

    fn layout_threads(&self) -> LayoutThreads {
        LayoutThreads {
            on_mains: Arc::clone(&self.on_mains),
            playing: Arc::clone(&self.playing),
            mains: Cell::new(None),
        }
    }

    /// The page's `compute`: refresh or full build (`MapRefreshFlag` on once the analysis is
    /// over), saved best effort, the rebuild told what is left.
    fn compute_layout(
        &mut self,
        previous: &StoredLibraryLayout,
        coverage: &LibraryVectorCoverage,
        ready: Readiness,
        is_active: &dyn Fn() -> bool,
    ) -> Result<Option<StoredLibraryLayout>, LayoutError> {
        // A first map's clock started with its regions.
        let since = match self.out.phase {
            MapPhase::Building { since_ms, .. } => since_ms,
            _ => (self.clock)(),
        };
        self.out.progress = Some(0.0);
        let transient = match self.out.phase {
            MapPhase::Ready { .. } => MapPhase::Ready { rebuilding: true },
            _ => MapPhase::Building {
                fraction: 0.0,
                since_ms: since,
            },
        };
        self.out.set_phase(transient);
        let n = coverage.size();
        let streamed = map_memory_budget::projection_streamed_bytes(
            n,
            FUSED_DIM,
            library_layout::EXPERIMENTAL_BACKEND,
        );
        if self.budget < streamed {
            return Err(LayoutError::Unavailable(
                lj_map::kt::map_embedding_backend::MapComputationUnavailable::insufficient_memory(),
            ));
        }
        let (Some(lib), Some(v)) = (&self.lib, &self.vectors) else {
            return Ok(None);
        };
        let rows_of = || {
            rows_from_indexes(
                &lib.ids,
                v.audio.clone() as SharedIndex<'static>,
                Some(v.text.clone() as SharedIndex<'static>),
                lj_smart::snapshot::AUDIO_DIM,
                lj_smart::snapshot::TEXT_DIM,
            )
            .filter(|r| r.track_ids() == coverage.track_ids() && r.source() == coverage.source())
        };
        let refresh_on = MAP_REFRESH_ENABLED && ready.audio && !v.unreadable;
        let artists: HashMap<&str, Option<&str>> = lib
            .tracks
            .iter()
            .map(|t| (t.id.as_str(), t.artist.as_deref()))
            .collect();
        let artist_of = |id: &str| artists.get(id).copied().flatten().map(str::to_string);
        let threads = self.layout_threads();
        let out = &mut self.out;
        let mut active = || is_active();
        let mut progress = |p: LayoutProgress| {
            out.progress = Some(p.fraction);
            if let MapPhase::Building { since_ms, .. } = out.phase {
                out.phase = MapPhase::Building {
                    fraction: p.fraction,
                    since_ms,
                };
            }
            out.publish(true);
        };
        let now = || threads.now();
        let mut control =
            Control::new(&mut active, &mut progress).with_workers(LayoutThreads::workers(&now));
        let (points, snapshot, follow_up) = if refresh_on {
            let Some(mut rows) = rows_of() else {
                return Ok(None);
            };
            let input_version = refresh_input_version(rows.source(), rows.dim());
            let stored = self.refresh_store.load();
            let refreshed = match &stored {
                Some(state) => library_layout_refresh::refresh(
                    &mut rows,
                    &previous.positions,
                    state,
                    &input_version,
                    &mut control,
                    false,
                    Some(&artist_of),
                )?,
                None => None,
            };
            drop(stored);
            let result: Option<MapLayoutResult> = match refreshed {
                Some(r) => Some(r),
                // A refresh consumed nothing it cannot re-read: the rows again from the start.
                None => match rows_of() {
                    None => None,
                    Some(mut fresh) => library_layout_refresh::build(
                        &mut fresh,
                        &previous.positions,
                        &input_version,
                        &mut control,
                        self.budget,
                    )?,
                },
            };
            match result {
                None => return Ok(None),
                Some(r) => {
                    let follow_up = after_page_layout(&r);
                    (r.points, r.snapshot, Some(follow_up))
                }
            }
        } else {
            let Some(mut rows) = rows_of() else {
                return Ok(None);
            };
            match library_layout::compute(
                &mut rows,
                &previous.positions,
                &mut control,
                self.budget,
            )? {
                None => return Ok(None),
                Some(points) => (points, None, None),
            }
        };
        if !is_active() {
            return Err(LayoutError::Cancelled("Map cancelled"));
        }
        save_layout(&self.data_dir, &points, coverage.fingerprint());
        if refresh_on {
            // Written after the layout it describes.
            save_refresh_state(&self.refresh_store, snapshot.as_ref());
        }
        match follow_up {
            Some(PageFollowUp::BuiltInPage) => {
                let pending = self.identity_pending();
                self.requests
                    .built_in_page::<()>(Ok(pending), &mut self.request_file);
            }
            Some(PageFollowUp::Requested { stale }) => {
                let now = (self.clock)();
                self.requests
                    .requested(stale, now, &mut || {}, &mut self.request_file, true);
            }
            Some(PageFollowUp::None) | None => {}
        }
        Ok(Some(stored_from_points(&points, coverage.fingerprint())))
    }

    /// Regions waiting for their identity (`RegionIdentityKeeper.pendingCount`).
    fn identity_pending(&self) -> usize {
        match &self.identity {
            Some(s) => s.pending_count(),
            None => stored_identity_pending(&self.identity_store),
        }
    }

    /// Whether the asked-for rebuild waits only for a quiet spell on mains. What else it may lack
    /// (a library, the end of the analysis) comes as an input, so no time is waited for then.
    fn idle_rebuild_waits(&self) -> bool {
        self.requests.requested_at_ms() != 0
            && self.smart
            && !self.idle_not_ready
            && self.lib.as_ref().is_some_and(|l| !l.tracks.is_empty())
            && !self.analysis.is_some_and(|a| a.running)
    }

    /// `MapRebuild.run`: the rebuild, then what is left waiting.
    fn run_rebuild(&mut self, trigger: &str, need: Need) -> MapRebuildOutcome {
        let started = Instant::now();
        let at_start = self.requests.run_started();
        let outcome = self.rebuild(need);
        let outcome = self
            .requests
            .run_finished(outcome, at_start, &mut self.request_file);
        eprintln!(
            "[map] rebuild ({trigger}): {outcome:?} in {} ms",
            started.elapsed().as_millis()
        );
        outcome
    }

    /// `MapRebuild.rebuild`: regions rediscovered with identity, then a full layout build that
    /// rewrites the refresh state.
    fn rebuild(&mut self, need: Need) -> MapRebuildOutcome {
        let threads = self.layout_threads();
        let shared = Arc::clone(&self.shared);
        let epoch = self.epoch;
        let needs_mains = !matches!(need, Need::Asked);
        let idle = matches!(need, Need::Regions);
        let power = Mutex::new((Instant::now(), true));
        let on_mains = Arc::clone(&self.on_mains);
        let alive = || {
            if shared.stopping.load(Ordering::Acquire)
                || shared.epoch.load(Ordering::Acquire) != epoch
            {
                return false;
            }
            if idle
                && (shared.map_active.load(Ordering::Acquire)
                    || shared.for_you_active.load(Ordering::Acquire))
            {
                return false;
            }
            if needs_mains {
                let mut p = power.lock().unwrap_or_else(PoisonError::into_inner);
                if p.0.elapsed() >= POWER_CHECK_EVERY {
                    *p = (Instant::now(), on_mains());
                }
                return p.1;
            }
            true
        };
        if !self.smart {
            return MapRebuildOutcome::NotReady;
        }
        let running = self.analysis.is_some_and(|a| a.running);
        if !running {
            self.ensure_vectors();
        }
        let layout_state = self
            .refresh_store
            .load()
            .map(|s| (s.changed_since_full, s.stale));
        let identity_pending = self.identity_pending();
        let coverage = if running { None } else { self.coverage() };
        let (scanned, missing_audio) = match (&self.lib, &self.vectors) {
            (Some(l), Some(v)) => (
                l.ids.len(),
                l.ids
                    .iter()
                    .filter(|id| !v.audio.0.contains(id) && !v.failed.contains(*id))
                    .count(),
            ),
            (Some(l), None) => (l.ids.len(), l.ids.len()),
            _ => (0, 0),
        };
        let gate = rebuild_gate(&RebuildInputs {
            refresh_enabled: MAP_REFRESH_ENABLED,
            smart_enabled: self.smart,
            indexing_running: running,
            engine_ready: self.vectors.as_ref().is_some_and(|v| !v.unreadable),
            layout: layout_state,
            identity_pending,
            scanned,
            missing_audio,
            coverage: coverage.as_ref().map(LibraryVectorCoverage::size),
        });
        if let Err(outcome) = gate {
            return outcome;
        }
        let Some(coverage) = coverage else {
            return MapRebuildOutcome::NotReady;
        };
        let ready = Readiness {
            metadata: true,
            audio: true,
        };
        self.regions_trigger += 1;
        if self.regions(ready, true, &alive).is_err() {
            return MapRebuildOutcome::Cancelled;
        }
        if !alive() {
            return MapRebuildOutcome::Cancelled;
        }
        let n = coverage.size();
        let streamed = map_memory_budget::projection_streamed_bytes(
            n,
            FUSED_DIM,
            library_layout::EXPERIMENTAL_BACKEND,
        );
        if self.budget < streamed {
            return MapRebuildOutcome::NotReady;
        }
        let (Some(lib), Some(v)) = (&self.lib, &self.vectors) else {
            return MapRebuildOutcome::NotReady;
        };
        let Some(mut rows) = rows_from_indexes(
            &lib.ids,
            v.audio.clone() as SharedIndex<'static>,
            Some(v.text.clone() as SharedIndex<'static>),
            lj_smart::snapshot::AUDIO_DIM,
            lj_smart::snapshot::TEXT_DIM,
        ) else {
            return MapRebuildOutcome::NotReady;
        };
        if rows.track_ids() != coverage.track_ids() || rows.source() != coverage.source() {
            return MapRebuildOutcome::NotReady;
        }
        let previous = load_layout(&self.data_dir).positions;
        let input_version = refresh_input_version(rows.source(), rows.dim());
        let mut active = || alive();
        let mut progress = |_: LayoutProgress| {};
        let now = || threads.now();
        let mut control =
            Control::new(&mut active, &mut progress).with_workers(LayoutThreads::workers(&now));
        let built = library_layout_refresh::build(
            &mut rows,
            &previous,
            &input_version,
            &mut control,
            self.budget,
        );
        let result = match built {
            Ok(Some(r)) => r,
            Ok(None) => return MapRebuildOutcome::NotReady,
            Err(LayoutError::Cancelled(_)) => return MapRebuildOutcome::Cancelled,
            Err(e) => {
                eprintln!("[map] rebuild failed: {e}");
                return MapRebuildOutcome::Failed;
            }
        };
        if !alive() {
            return MapRebuildOutcome::Cancelled;
        }
        // The old map stays until both files are written: layout first, then its state.
        save_layout(&self.data_dir, &result.points, coverage.fingerprint());
        save_refresh_state(&self.refresh_store, result.snapshot.as_ref());
        if result.points.is_empty() {
            return MapRebuildOutcome::NotReady;
        }
        MapRebuildOutcome::Done
    }
}

/// The analysis has no text of the track to make a vector from (`textString` is blank). What the
/// artist pack knows does not count: without an artist it knows nothing.
fn tells_nothing(t: &TrackDescriptor) -> bool {
    lj_analysis::kotlin_is_blank(&lj_analysis::text::metadata_string(
        t.genre.as_deref(),
        t.artist.as_deref(),
        t.title.as_deref(),
        t.year,
        t.original_year,
        t.language.as_deref(),
        None,
        None,
        true,
    ))
}

/// The stored identity's pending count, decoded for the count only.
fn stored_identity_pending(store: &FileRegionIdentityStore) -> usize {
    store
        .load()
        .and_then(|b| identity::decode(&b, &|id| Some(TrackDescriptor::new(id.to_string()))))
        .map_or(0, |s| s.pending_count())
}

/// The audio and trusted text rows of `library` as the engine holds them after
/// `synchronizeLibrary`: audio rows as halves, a row whose file changed since dropped (its
/// identity), text rows as floats. Rows of other tracks are not kept.
fn load_vectors(dir: &Path, library: &[TrackDescriptor], generation: u64) -> Vectors {
    let signature = stores_signature(dir);
    let stores = lj_analysis::library::Stores::in_dir(dir);
    let (mut audio_store, mut text_store) = (stores.audio, stores.text);
    let current: HashMap<&str, &TrackDescriptor> =
        library.iter().map(|t| (t.id.as_str(), t)).collect();
    let version = lj_smart::chain::engine_config::AUDIO_MODEL_VERSION;
    let mut audio = VectorTable::new(lj_smart::snapshot::AUDIO_DIM, true);
    let rows = |store: &mut Box<dyn IndexStore + Send>, version: &str, dim: usize| {
        store.stored_rows(version, dim).min(library.len())
    };
    audio.reserve(rows(&mut audio_store, version, audio.dim()));
    let mut digests = IdentityDigests::new();
    let loaded = audio_store.load_rows(version, &mut |id, vector, stored| {
        let Some(t) = current.get(id.as_str()) else {
            return;
        };
        if audio.contains(&id) {
            return;
        }
        // `synchronizeLibrary`: a row made from another file is not this track's.
        if let Some(stored) = &stored {
            digests.put_persisted(&id, stored);
            let now = audio_vector_identity(
                t.audio_uri.as_deref(),
                t.duration_ms,
                t.source_revision.as_deref(),
            );
            if !digests.matches(&id, &now) {
                return;
            }
        }
        let _ = audio.upsert(&id, &vector);
    });
    let (unreadable, failed) = match loaded {
        Ok(Some(failed)) => {
            let mut digests = IdentityDigests::new();
            let failed: HashSet<String> = failed
                .into_iter()
                .filter(|(id, identity)| {
                    let Some(t) = current.get(id.as_str()) else {
                        return false;
                    };
                    digests.put_persisted(id, identity);
                    digests.matches(
                        id,
                        &audio_failure_identity(
                            t.audio_uri.as_deref(),
                            t.duration_ms,
                            t.source_revision.as_deref(),
                        ),
                    )
                })
                .map(|(id, _)| id)
                .collect();
            (false, failed)
        }
        Ok(None) => {
            audio.clear();
            (false, HashSet::new())
        }
        Err(e) => {
            eprintln!("[map] the stored sound rows could not be read: {e}");
            audio.clear();
            (true, HashSet::new())
        }
    };
    let mut text = VectorTable::new(lj_smart::snapshot::TEXT_DIM, false);
    let text_version = lj_smart::engine::TEXT_INDEX_VERSION;
    text.reserve(rows(&mut text_store, text_version, text.dim()));
    let restored = text_store.load_rows(text_version, &mut |id, v, _| {
        if current.contains_key(id.as_str()) {
            let _ = text.upsert(&id, &v);
        }
    });
    if !matches!(restored, Ok(Some(_))) {
        text.clear();
    }
    audio.shrink_to_fit();
    text.shrink_to_fit();
    Vectors {
        audio: Arc::new(TableIndex(audio)),
        text: Arc::new(TableIndex(text)),
        failed,
        unreadable,
        signature,
        loaded_at: Instant::now(),
        generation,
    }
}

#[cfg(test)]
#[path = "map_service_tests.rs"]
mod tests;
