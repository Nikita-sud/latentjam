// Copyright (c) 2026 LatentJam Project
// SPDX-License-Identifier: Apache-2.0

//! The service's thread over a stand library (`LJ_SMART_GOLDEN`, else the stand folder in
//! `Documents/LJ` of the home folder; without it the stand tests pass without checking anything):
//! its rows are copied into a temporary data folder in the analysis' own files, never written in
//! the stand.

use std::sync::atomic::AtomicUsize;
use std::sync::OnceLock;

use lj_smart::chain::engine_config::AUDIO_MODEL_VERSION;
use lj_smart::cluster::LibraryWorldNameSource;
use lj_smart::engine::TEXT_INDEX_VERSION;
use lj_smart::golden::inputs::read_all;
use lj_smart::golden::Golden;

use super::*;

const STAND: &str = "L10_jazz-oldtime";

struct Stand {
    tracks: Vec<TrackDescriptor>,
    audio: Vec<StoredRow>,
    text: Vec<StoredRow>,
}

/// The first `take` tracks of the stand library and their rows; `None` without the stand.
fn stand(take: usize) -> Option<Stand> {
    let Some(golden) = Golden::locate() else {
        eprintln!("note: the stand folder is absent (set LJ_SMART_GOLDEN); skipped");
        return None;
    };
    let tracks: Vec<TrackDescriptor> =
        read_all(&golden, &format!("inputs/{STAND}/library.jsonl")).ok()?;
    let tracks: Vec<TrackDescriptor> = tracks.into_iter().take(take).collect();
    let ids: HashSet<&str> = tracks.iter().map(|t| t.id.as_str()).collect();
    let dir = golden.root().join("inputs").join(STAND);
    let rows = |file: &str, version: &str| -> Vec<StoredRow> {
        let mut store = FileStore::new(&dir, file, false);
        let snapshot = store.load_snapshot(version).unwrap().unwrap();
        snapshot
            .rows
            .into_iter()
            .filter(|r| ids.contains(r.id.as_str()))
            .collect()
    };
    let audio = rows("audio_index.ljix", AUDIO_MODEL_VERSION);
    let text = rows("text_index.ljix", TEXT_INDEX_VERSION);
    Some(Stand {
        tracks,
        audio,
        text,
    })
}

fn temp_dir(name: &str) -> PathBuf {
    let dir =
        std::env::temp_dir().join(format!("lj-map-service-test-{name}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).expect("temp dir");
    dir
}

/// The rows in the data folder, as the analysis process writes them.
fn write_rows(dir: &Path, audio: &[StoredRow], text: &[StoredRow]) {
    let mut stores = lj_analysis::library::Stores::in_dir(dir);
    stores
        .audio
        .save_snapshot(
            AUDIO_MODEL_VERSION,
            &Snapshot {
                rows: audio.to_vec(),
                failed: Vec::new(),
            },
        )
        .expect("audio rows saved");
    stores
        .text
        .save_snapshot(
            TEXT_INDEX_VERSION,
            &Snapshot {
                rows: text.to_vec(),
                failed: Vec::new(),
            },
        )
        .expect("text rows saved");
}

/// Albums by title, members in library order (enough for naming).
fn albums(tracks: &[TrackDescriptor]) -> Vec<(Option<String>, Vec<String>)> {
    let mut out: Vec<(Option<String>, Vec<String>)> = Vec::new();
    for t in tracks {
        let Some(title) = &t.album else {
            continue;
        };
        match out.iter_mut().find(|(a, _)| a.as_deref() == Some(title)) {
            Some((_, ids)) => ids.push(t.id.clone()),
            None => out.push((Some(title.clone()), vec![t.id.clone()])),
        }
    }
    out
}

type Log = Arc<Mutex<Vec<Arc<MapSnapshot>>>>;

/// A service over `dir` that logs every snapshot it publishes.
fn start(dir: &Path, tweak: impl FnOnce(&mut MapServiceConfig)) -> (MapService, Log) {
    let log: Log = Arc::new(Mutex::new(Vec::new()));
    let slot: Arc<OnceLock<MapReader>> = Arc::new(OnceLock::new());
    let mut config = MapServiceConfig::new(dir.to_path_buf());
    config.work_budget_bytes = Some(512 * 1024 * 1024);
    config.on_mains = Some(Arc::new(|| true));
    {
        let (log, slot) = (Arc::clone(&log), Arc::clone(&slot));
        config.on_change = Some(Box::new(move || {
            if let Some(r) = slot.get() {
                log.lock().unwrap().push(r.snapshot());
            }
        }));
    }
    tweak(&mut config);
    let service = MapService::start(config);
    let _ = slot.set(service.reader());
    (service, log)
}

/// Stretches a layout to seconds, so that a test can meddle with it on any computer: the layout
/// asks whether music plays before every round of its work.
fn unhurried(config: &mut MapServiceConfig) {
    config.playing = Some(Arc::new(|| {
        std::thread::sleep(Duration::from_millis(2));
        true
    }));
}

fn complete() -> AnalysisProgress {
    AnalysisProgress {
        done: 1,
        total: 1,
        running: false,
        complete: true,
    }
}

fn wait(
    service: &MapService,
    secs: u64,
    what: &str,
    done: impl Fn(&MapSnapshot) -> bool,
) -> Arc<MapSnapshot> {
    let until = Instant::now() + Duration::from_secs(secs);
    loop {
        let s = service.snapshot();
        if done(&s) {
            return s;
        }
        assert!(Instant::now() < until, "{what}: still {:?}", s.phase);
        std::thread::sleep(Duration::from_millis(10));
    }
}

fn ready(s: &MapSnapshot) -> bool {
    matches!(s.phase, MapPhase::Ready { rebuilding: false }) && s.layout.is_some()
}

fn modified(path: &Path) -> std::time::SystemTime {
    std::fs::metadata(path).unwrap().modified().unwrap()
}

#[test]
fn a_job_stops_for_a_newer_input_a_shutdown_and_its_page_closing() {
    let shared = Arc::new(Shared {
        snapshot: Mutex::new(Arc::new(MapSnapshot::default())),
        epoch: AtomicU64::new(3),
        map_active: AtomicBool::new(true),
        for_you_active: AtomicBool::new(false),
        stopping: AtomicBool::new(false),
        library: AtomicU64::new(0),
        sent: Mutex::new(Sent::default()),
    });
    let regions = Alive::new(&shared, shared.epoch.load(Ordering::Acquire), Need::Regions);
    let layout = Alive::new(&shared, shared.epoch.load(Ordering::Acquire), Need::Layout);
    assert!(regions.get() && layout.get());
    // For You open instead of the Map: the regions go on, the layout stops.
    shared.map_active.store(false, Ordering::Release);
    shared.for_you_active.store(true, Ordering::Release);
    assert!(regions.get() && !layout.get());
    shared.bump();
    assert!(!regions.get());
    let asked = Alive::new(&shared, shared.epoch.load(Ordering::Acquire), Need::Asked);
    shared.for_you_active.store(false, Ordering::Release);
    assert!(asked.get());
    shared.stopping.store(true, Ordering::Release);
    assert!(!asked.get());
}

#[test]
fn the_request_time_survives_in_its_file() {
    let dir = temp_dir("request");
    let mut f = RequestFile(dir.join(REBUILD_REQUEST_FILE));
    assert_eq!(0, f.persisted());
    f.persist(1_797_336_000_000);
    assert_eq!(1_797_336_000_000, f.persisted());
    f.persist(0);
    assert_eq!(0, f.persisted());
    assert!(!dir.join(REBUILD_REQUEST_FILE).exists());
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn an_empty_library_and_smart_off_need_no_files() {
    let dir = temp_dir("empty");
    let (service, _) = start(&dir, |_| {});
    service.set_library_descriptors(Vec::new(), Vec::new());
    service.set_pages(true, true);
    wait(&service, 10, "no library", |s| {
        s.phase == MapPhase::NoLibrary && s.revision > 0
    });
    service.set_smart_enabled(false);
    wait(&service, 10, "off", |s| s.phase == MapPhase::SmartOff);
    drop(service);
    assert_eq!(
        0,
        std::fs::read_dir(&dir).unwrap().count(),
        "nothing written"
    );
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn a_library_is_laid_out_then_shown_from_its_files_after_a_relaunch() {
    let Some(s) = stand(160) else { return };
    let dir = temp_dir("relaunch");
    write_rows(&dir, &s.audio, &s.text);
    let (service, _) = start(&dir, |_| {});
    // Nothing is read before a page opens.
    let generation = service.set_library_descriptors(s.tracks.clone(), albums(&s.tracks));
    service.set_analysis(complete());
    std::thread::sleep(Duration::from_millis(100));
    assert!(service.snapshot().layout.is_none());
    assert!(!dir.join(LAYOUT_FILE).exists());
    service.set_pages(true, false);
    let first = wait(&service, 120, "first layout", ready);
    let layout = first.layout.clone().unwrap();
    assert_eq!(
        s.audio.len(),
        layout.ids.len(),
        "every analysed track is laid out"
    );
    assert!(layout
        .xy
        .iter()
        .all(|p| (0.0..=1.0).contains(&p[0]) && (0.0..=1.0).contains(&p[1])));
    assert!(!first.worlds.is_empty(), "regions were found");
    assert_eq!(generation, first.worlds_library);
    assert_eq!(&first.worlds[..], &first.map_regions[..]);
    assert!(dir.join(LAYOUT_FILE).exists());
    assert!(
        dir.join(identity::FILE_NAME).exists(),
        "identity is on once the sound is analysed"
    );
    let written = modified(&dir.join(LAYOUT_FILE));
    drop(service);

    let (service, log) = start(&dir, |_| {});
    service.set_library_descriptors(s.tracks.clone(), albums(&s.tracks));
    service.set_analysis(complete());
    service.set_pages(true, false);
    let again = wait(&service, 60, "relaunch", ready);
    let again_layout = again.layout.clone().unwrap();
    assert_eq!(layout.ids, again_layout.ids);
    let bits = |l: &MapLayout| -> Vec<[u32; 2]> {
        l.xy.iter()
            .map(|p| [p[0].to_bits(), p[1].to_bits()])
            .collect()
    };
    assert_eq!(
        bits(&layout),
        bits(&again_layout),
        "the stored layout, bit for bit"
    );
    assert_eq!(first.worlds, again.worlds, "the regions joined, unchanged");
    assert_eq!(
        written,
        modified(&dir.join(LAYOUT_FILE)),
        "nothing was laid out again"
    );
    assert!(
        log.lock()
            .unwrap()
            .iter()
            .all(|s| s.progress.is_none_or(|p| p == 0.0)),
        "no layout ran"
    );
    drop(service);
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn the_map_says_indexing_until_the_rows_cover_the_library() {
    let Some(s) = stand(120) else { return };
    let dir = temp_dir("indexing");
    let (service, _) = start(&dir, |_| {});
    service.set_library_descriptors(s.tracks.clone(), albums(&s.tracks));
    service.set_analysis(AnalysisProgress {
        done: 0,
        total: s.tracks.len(),
        running: true,
        complete: false,
    });
    service.set_pages(true, false);
    let indexing = wait(&service, 10, "indexing", |s| {
        matches!(s.phase, MapPhase::Indexing { running: true, .. })
    });
    assert_eq!(
        MapPhase::Indexing {
            analysed: 0,
            total: s.tracks.len(),
            running: true
        },
        indexing.phase
    );
    assert!(indexing.worlds.is_empty() && indexing.layout.is_none());
    write_rows(&dir, &s.audio, &s.text);
    service.set_analysis(complete());
    let done = wait(&service, 120, "after the analysis", ready);
    assert!(!done.worlds.is_empty());
    drop(service);
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn for_you_alone_finds_the_regions_but_lays_nothing_out() {
    let Some(s) = stand(120) else { return };
    let dir = temp_dir("for-you");
    write_rows(&dir, &s.audio, &s.text);
    let (service, _) = start(&dir, |_| {});
    service.set_library_descriptors(s.tracks.clone(), albums(&s.tracks));
    service.set_analysis(complete());
    service.set_pages(false, true);
    let found = wait(&service, 120, "regions", |s| !s.worlds.is_empty());
    assert!(found.worlds_revision > 0);
    std::thread::sleep(Duration::from_millis(200));
    assert!(service.snapshot().layout.is_none());
    assert!(!dir.join(LAYOUT_FILE).exists());
    // The same playlists again change nothing; a new one renames (or not) without a new layout.
    let revision = service.snapshot().worlds_revision;
    service.set_playlists(Vec::new(), true);
    std::thread::sleep(Duration::from_millis(200));
    assert_eq!(revision, service.snapshot().worlds_revision);
    drop(service);
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn switching_smart_off_drops_the_map_and_keeps_its_files() {
    let Some(s) = stand(120) else { return };
    let dir = temp_dir("smart-off");
    write_rows(&dir, &s.audio, &s.text);
    let (service, _) = start(&dir, |_| {});
    service.set_library_descriptors(s.tracks.clone(), albums(&s.tracks));
    service.set_analysis(complete());
    service.set_pages(true, true);
    wait(&service, 120, "layout", ready);
    service.set_smart_enabled(false);
    let off = wait(&service, 10, "off", |s| s.phase == MapPhase::SmartOff);
    assert!(off.layout.is_none() && off.worlds.is_empty() && off.map_regions.is_empty());
    assert!(dir.join(LAYOUT_FILE).exists() && dir.join(identity::FILE_NAME).exists());
    // On again: the stored map comes back.
    service.set_smart_enabled(true);
    let back = wait(&service, 60, "on again", ready);
    assert!(!back.worlds.is_empty());
    drop(service);
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn corrupt_files_are_ignored_and_written_anew() {
    let Some(s) = stand(120) else { return };
    let dir = temp_dir("corrupt");
    write_rows(&dir, &s.audio, &s.text);
    for name in [
        LAYOUT_FILE,
        identity::FILE_NAME,
        FileMapRefreshStateStore::FILE_NAME,
        REBUILD_REQUEST_FILE,
    ] {
        std::fs::write(dir.join(name), b"LJIX\x00\x00\x00\x03not a map at all").unwrap();
    }
    let (service, _) = start(&dir, |_| {});
    service.set_library_descriptors(s.tracks.clone(), albums(&s.tracks));
    service.set_analysis(complete());
    service.set_pages(true, false);
    let shown = wait(&service, 120, "layout", ready);
    let stored = load_layout(&dir);
    let layout = shown.layout.clone().unwrap();
    assert_eq!(
        layout.ids.len(),
        stored.positions.len(),
        "the layout file was written anew"
    );
    assert!(stored.fingerprint.is_some());
    let bytes = std::fs::read(dir.join(identity::FILE_NAME)).unwrap();
    assert!(
        decode_identity(&bytes, &s.tracks).is_some(),
        "the identity file too"
    );
    drop(service);
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn a_newer_library_cancels_the_running_layout() {
    let Some(s) = stand(570) else { return };
    let dir = temp_dir("cancel");
    write_rows(&dir, &s.audio, &s.text);
    let (service, log) = start(&dir, unhurried);
    service.set_library_descriptors(s.tracks.clone(), albums(&s.tracks));
    service.set_analysis(complete());
    service.set_pages(true, false);
    wait(&service, 300, "layout under way", |s| {
        s.progress.is_some_and(|p| p > 0.0)
    });
    let small: Vec<TrackDescriptor> = s.tracks[..100].to_vec();
    let generation = service.set_library_descriptors(small.clone(), albums(&small));
    let done = wait(&service, 120, "the newer library's layout", |s| {
        ready(s) && s.worlds_library == generation
    });
    let ids: HashSet<&str> = small.iter().map(|t| t.id.as_str()).collect();
    let layout = done.layout.clone().unwrap();
    assert!(layout.ids.iter().all(|id| ids.contains(id.as_str())));
    assert!(
        log.lock()
            .unwrap()
            .iter()
            .filter_map(|s| s.layout.as_ref())
            .all(|l| l.ids.len() <= 100),
        "the older library's layout was never shown"
    );
    drop(service);
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn leaving_the_map_stops_its_layout() {
    let Some(s) = stand(570) else { return };
    let dir = temp_dir("leave");
    write_rows(&dir, &s.audio, &s.text);
    let (service, _) = start(&dir, unhurried);
    service.set_library_descriptors(s.tracks.clone(), albums(&s.tracks));
    service.set_analysis(complete());
    service.set_pages(true, false);
    wait(&service, 300, "layout under way", |s| {
        s.progress.is_some_and(|p| p > 0.0)
    });
    let left = Instant::now();
    service.set_pages(false, false);
    let stopped = wait(&service, 30, "stopped", |s| {
        matches!(s.phase, MapPhase::Indexing { .. })
    });
    assert!(
        left.elapsed() < Duration::from_secs(10),
        "it stopped at a cancellation point"
    );
    assert!(stopped.layout.is_none() && stopped.progress.is_none());
    assert!(
        !dir.join(LAYOUT_FILE).exists(),
        "nothing half-done was saved"
    );
    drop(service);
    let _ = std::fs::remove_dir_all(&dir);
}

/// A library whose last join left work, so that the rebuild is asked for; `None` without the stand.
fn joined_with_work_left(
    name: &str,
) -> Option<(Vec<TrackDescriptor>, std::path::PathBuf, MapService)> {
    let mut s = stand(160)?;
    // The gate wants every track analysed (or failed): tracks whose stand row was made from
    // another file (its identity) stay out.
    let analysed: HashMap<String, Option<String>> = s
        .audio
        .iter()
        .map(|r| (r.id.clone(), r.identity.clone()))
        .collect();
    s.tracks.retain(|t| {
        analysed.get(&t.id).is_some_and(|stored| {
            let mut digests = IdentityDigests::new();
            stored.as_ref().is_none_or(|stored| {
                digests.put_persisted(&t.id, stored);
                digests.matches(
                    &t.id,
                    &audio_vector_identity(
                        t.audio_uri.as_deref(),
                        t.duration_ms,
                        t.source_revision.as_deref(),
                    ),
                )
            })
        })
    });
    let dir = temp_dir(name);
    write_rows(&dir, &s.audio, &s.text);
    let (service, _) = start(&dir, |_| {});
    service.set_library_descriptors(s.tracks.clone(), albums(&s.tracks));
    service.set_analysis(complete());
    service.set_pages(false, true);
    wait(&service, 120, "regions", |s| !s.worlds.is_empty());
    drop(service);
    assert_eq!(
        0,
        stored_identity_pending(&FileRegionIdentityStore::new(&dir))
    );

    // Ten tracks are analysed again (their sound vectors move, their files are the same).
    let mut audio = s.audio.clone();
    for row in audio.iter_mut().take(10) {
        row.vector.reverse();
    }
    write_rows(&dir, &audio, &s.text);
    let (service, _) = start(&dir, |c| c.idle_rebuild_after = Duration::from_millis(200));
    service.set_library_descriptors(s.tracks.clone(), albums(&s.tracks));
    service.set_analysis(complete());
    service.set_pages(false, true);
    let until = Instant::now() + Duration::from_secs(60);
    while !dir.join(REBUILD_REQUEST_FILE).exists() {
        assert!(Instant::now() < until, "the join asked for the rebuild");
        std::thread::sleep(Duration::from_millis(10));
    }
    assert!(stored_identity_pending(&FileRegionIdentityStore::new(&dir)) > 0);
    Some((s.tracks, dir, service))
}

#[test]
fn a_join_that_leaves_work_is_rebuilt_when_the_computer_is_idle() {
    let Some((_, dir, service)) = joined_with_work_left("rebuild") else {
        return;
    };
    // Neither page open, on mains, nothing passed on: the rebuild runs.
    service.set_pages(false, false);
    let until = Instant::now() + Duration::from_secs(120);
    while dir.join(REBUILD_REQUEST_FILE).exists() {
        assert!(Instant::now() < until, "the rebuild ran");
        std::thread::sleep(Duration::from_millis(20));
    }
    assert_eq!(
        0,
        stored_identity_pending(&FileRegionIdentityStore::new(&dir))
    );
    assert!(
        dir.join(LAYOUT_FILE).exists(),
        "the rebuild laid the map out"
    );
    drop(service);
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn a_layout_takes_the_analysis_workers_and_one_thread_with_music_or_on_battery() {
    let playing = Arc::new(AtomicBool::new(false));
    let mains = Arc::new(AtomicBool::new(true));
    let reads = Arc::new(AtomicUsize::new(0));
    let threads = || LayoutThreads {
        on_mains: {
            let (mains, reads) = (mains.clone(), reads.clone());
            Arc::new(move || {
                reads.fetch_add(1, Ordering::Relaxed);
                mains.load(Ordering::Relaxed)
            })
        },
        playing: {
            let playing = playing.clone();
            Arc::new(move || playing.load(Ordering::Relaxed))
        },
        mains: Cell::new(None),
    };
    let layout = threads();
    assert_eq!(layout.now(), default_workers());
    playing.store(true, Ordering::Relaxed);
    assert_eq!(layout.now(), 1);
    playing.store(false, Ordering::Relaxed);
    for _ in 0..1000 {
        assert_eq!(layout.now(), default_workers());
    }
    assert_eq!(reads.load(Ordering::Relaxed), 1);
    mains.store(false, Ordering::Relaxed);
    assert_eq!(threads().now(), 1);
}

/// The service's worker without its thread: a rebuild is asked for, every input was long ago.
fn waiting_worker(dir: &Path, on_mains: &Arc<AtomicBool>) -> Worker {
    let shared = Arc::new(Shared {
        snapshot: Mutex::new(Arc::new(MapSnapshot::default())),
        epoch: AtomicU64::new(0),
        map_active: AtomicBool::new(false),
        for_you_active: AtomicBool::new(false),
        stopping: AtomicBool::new(false),
        library: AtomicU64::new(0),
        sent: Mutex::new(Sent::default()),
    });
    let mut config = MapServiceConfig::new(dir.to_path_buf());
    config.work_budget_bytes = Some(512 * 1024 * 1024);
    let mains = Arc::clone(on_mains);
    config.on_mains = Some(Arc::new(move || mains.load(Ordering::Relaxed)));
    config.idle_rebuild_after = IDLE;
    let mut w = Worker::new(config, shared);
    w.requests
        .requested(true, 1_000, &mut || {}, &mut w.request_file, true);
    w
}

const IDLE: Duration = Duration::from_millis(20);

fn give_tracks(w: &mut Worker, n: usize) {
    let tracks = (0..n)
        .map(|i| TrackDescriptor {
            artist: Some("One".into()),
            ..TrackDescriptor::new(format!("t{i}"))
        })
        .collect();
    give(w, tracks);
}

fn give(w: &mut Worker, tracks: Vec<TrackDescriptor>) {
    assert!(w.handle(Input::Library {
        generation: 1,
        tracks: LibraryTracks::Descriptors(tracks),
        albums: Vec::new(),
    }));
}

/// One turn of the thread after the quiet spell; when it wakes next without an input.
fn turn(w: &mut Worker) -> Option<Instant> {
    std::thread::sleep(IDLE * 2);
    w.step();
    w.next_wake()
}

#[test]
fn a_rebuild_that_cannot_run_now_does_not_keep_the_thread_awake() {
    let dir = temp_dir("idle-wait");
    let mains = Arc::new(AtomicBool::new(false));
    let mut w = waiting_worker(&dir, &mains);
    // No library yet, or an empty one: its arrival is an input.
    assert_eq!(turn(&mut w), None);
    give_tracks(&mut w, 0);
    assert_eq!(turn(&mut w), None);
    // On battery: looked at again after another quiet spell, not at once.
    give_tracks(&mut w, 3);
    let before = Instant::now();
    let next = turn(&mut w).expect("the power supply is looked at again");
    assert!(next >= before + IDLE * 3, "{:?}", next - before);
    // The analysis at work: its end is an input.
    let mut analysis = complete();
    analysis.running = true;
    assert!(w.handle(Input::Analysis(analysis)));
    assert_eq!(turn(&mut w), None);
    assert!(w.handle(Input::Analysis(complete())));
    assert!(w.next_wake().is_some());
    // Plugged in: the rebuild runs (nothing is stored to rebuild, so nothing waits after it).
    mains.store(true, Ordering::Relaxed);
    assert_eq!(turn(&mut w), None);
    assert_eq!(w.requests.requested_at_ms(), 0);
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn a_rebuild_that_was_not_ready_waits_for_an_input() {
    let dir = temp_dir("idle-not-ready");
    let row = StoredRow {
        id: "t0".into(),
        vector: vec![1.0; lj_smart::snapshot::AUDIO_DIM],
        identity: None,
    };
    write_rows(&dir, &[row], &[]);
    // The stored rows cannot be read: a folder has the name of their file.
    let manifest = std::fs::read_dir(&dir)
        .unwrap()
        .map(|e| e.unwrap().path())
        .find(|p| {
            let name = p.file_name().unwrap().to_string_lossy().into_owned();
            name.starts_with("smart_index") && name.ends_with(".manifest.bin")
        })
        .unwrap();
    std::fs::remove_file(&manifest).unwrap();
    std::fs::create_dir(&manifest).unwrap();
    let mut w = waiting_worker(&dir, &Arc::new(AtomicBool::new(true)));
    give_tracks(&mut w, 1);
    assert_eq!(turn(&mut w), None);
    assert_ne!(w.requests.requested_at_ms(), 0, "still asked for");
    assert!(w.handle(Input::Analysis(complete())));
    assert!(w.next_wake().is_some());
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn unchanged_rows_are_not_looked_at_again_at_once() {
    let dir = temp_dir("reload-wait");
    let mut w = waiting_worker(&dir, &Arc::new(AtomicBool::new(true)));
    give_tracks(&mut w, 2);
    let mut analysis = complete();
    analysis.running = true;
    analysis.complete = false;
    assert!(w.handle(Input::Analysis(analysis)));
    w.shared.map_active.store(true, Ordering::Release);
    assert!(w.handle(Input::Pages));
    w.step();
    let Some(long_ago) = Instant::now().checked_sub(RELOAD_EVERY) else {
        eprintln!("note: the computer started a moment ago; skipped");
        return;
    };
    w.vectors.as_mut().expect("the rows").loaded_at = long_ago;
    w.step();
    assert!(w.next_wake().expect("a later look") > Instant::now());
    let _ = std::fs::remove_dir_all(&dir);
}

/// `n` rows `t0`, `t1`… of values that follow no pattern.
fn noise_rows(n: usize, dim: usize, seed: u32) -> Vec<StoredRow> {
    let mut x = seed;
    let mut next = || {
        x = x.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
        (x >> 16) as f32 / 65_536.0 - 0.5
    };
    (0..n)
        .map(|i| StoredRow {
            id: format!("t{i}"),
            vector: (0..dim).map(|_| next()).collect(),
            identity: None,
        })
        .collect()
}

#[test]
fn songs_that_come_back_are_on_the_open_map() {
    let dir = temp_dir("came-back");
    let audio = noise_rows(12, lj_smart::snapshot::AUDIO_DIM, 1);
    let text = noise_rows(12, lj_smart::snapshot::TEXT_DIM, 2);
    write_rows(&dir, &audio, &text);
    let mut w = waiting_worker(&dir, &Arc::new(AtomicBool::new(true)));
    give_tracks(&mut w, 6);
    assert!(w.handle(Input::Analysis(complete())));
    w.shared.map_active.store(true, Ordering::Release);
    assert!(w.handle(Input::Pages));
    w.step();
    assert_eq!(w.coverage().map(|c| c.size()), Some(6));
    give_tracks(&mut w, 12);
    w.step();
    assert_eq!(w.coverage().map(|c| c.size()), Some(12));
    let _ = std::fs::remove_dir_all(&dir);
}

/// A change that comes while a turn reads the files, before its job begins, stops that job.
#[test]
fn a_job_does_not_begin_with_a_newer_input_waiting() {
    let dir = temp_dir("late-input");
    let audio = noise_rows(12, lj_smart::snapshot::AUDIO_DIM, 1);
    let text = noise_rows(12, lj_smart::snapshot::TEXT_DIM, 2);
    write_rows(&dir, &audio, &text);
    let mut w = waiting_worker(&dir, &Arc::new(AtomicBool::new(true)));
    let (tx, rx) = mpsc::channel();
    give_tracks(&mut w, 12);
    assert!(w.handle(Input::Analysis(complete())));
    w.shared.for_you_active.store(true, Ordering::Release);
    assert!(w.handle(Input::Pages));
    assert!(w.take_waiting(&rx));
    w.shared.bump();
    tx.send(Input::Playlists(Vec::new(), true))
        .expect("the input");
    w.step();
    assert!(w.regions_key.is_none(), "made of the old inputs");
    assert!(w.take_waiting(&rx));
    w.step();
    assert!(w.regions_key.is_some());
    let _ = std::fs::remove_dir_all(&dir);
}

/// Playlists that cannot be read are not playlists that are gone.
#[test]
fn a_region_keeps_its_playlists_name_until_the_playlists_are_read_without_it() {
    let dir = temp_dir("playlist-name");
    // Two groups of eight songs, each about one direction.
    let two_groups = |dim: usize| -> Vec<StoredRow> {
        let centres = noise_rows(2, dim, 3);
        let mut rows = noise_rows(16, dim, 4);
        for (i, row) in rows.iter_mut().enumerate() {
            for (v, c) in row.vector.iter_mut().zip(&centres[i / 8].vector) {
                *v = c + 0.1 * *v;
            }
        }
        rows
    };
    write_rows(
        &dir,
        &two_groups(lj_smart::snapshot::AUDIO_DIM),
        &two_groups(lj_smart::snapshot::TEXT_DIM),
    );
    let mut w = waiting_worker(&dir, &Arc::new(AtomicBool::new(true)));
    give_tracks(&mut w, 16);
    assert!(w.handle(Input::Analysis(complete())));
    w.shared.for_you_active.store(true, Ordering::Release);
    assert!(w.handle(Input::Pages));
    w.step();
    assert!(!w.out.worlds.is_empty(), "regions were found");
    // A playlist of exactly the first region.
    let playlist = PlaylistIdentity {
        id: "p".into(),
        name: "Gym".into(),
        track_ids: (w.out.worlds[0].tracks.iter())
            .map(|t| t.id.clone())
            .collect(),
    };
    let named = |w: &Worker| {
        (w.out.worlds.iter())
            .any(|r| r.name == "Gym" && r.name_source == LibraryWorldNameSource::Playlist)
    };
    // The regions are found anew, so that the playlist names one.
    w.identity = None;
    w.identity_store.clear();
    assert!(w.handle(Input::Playlists(vec![playlist], true)));
    w.step();
    assert!(named(&w));

    assert!(w.handle(Input::Playlists(Vec::new(), false)));
    w.step();
    assert!(named(&w), "not read");
    assert!(w.handle(Input::Playlists(Vec::new(), true)));
    w.step();
    assert!(!named(&w), "read, and gone");
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn the_same_playlists_known_to_be_all_are_a_change() {
    let dir = temp_dir("playlists-known");
    let (service, _) = start(&dir, |_| {});
    let epoch = || service.shared.epoch.load(Ordering::Acquire);
    service.set_playlists(Vec::new(), false);
    let unread = epoch();
    service.set_playlists(Vec::new(), false);
    assert_eq!(unread, epoch());
    service.set_playlists(Vec::new(), true);
    assert_ne!(unread, epoch());
    drop(service);
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn a_replaced_files_sound_finds_the_regions_again_once_the_analysis_is_over() {
    let dir = temp_dir("replaced");
    let mut audio = noise_rows(12, lj_smart::snapshot::AUDIO_DIM, 1);
    let text = noise_rows(12, lj_smart::snapshot::TEXT_DIM, 2);
    write_rows(&dir, &audio, &text);
    let mut w = waiting_worker(&dir, &Arc::new(AtomicBool::new(true)));
    give_tracks(&mut w, 12);
    assert!(w.handle(Input::Analysis(complete())));
    w.shared.for_you_active.store(true, Ordering::Release);
    assert!(w.handle(Input::Pages));
    let made_of = |w: &Worker| w.regions_key.as_ref().expect("the regions").fingerprint;
    w.step();
    let first = made_of(&w);
    let settled = w.regions_trigger;
    w.step();
    assert_eq!(w.regions_trigger, settled, "nothing changed");

    // One file has another sound now (and the store another size, whatever its clock says).
    audio[0].vector = noise_rows(1, lj_smart::snapshot::AUDIO_DIM, 3)[0]
        .vector
        .clone();
    audio.push(StoredRow {
        id: "elsewhere".into(),
        ..audio[1].clone()
    });
    write_rows(&dir, &audio, &text);
    let mut analysis = complete();
    analysis.running = true;
    analysis.complete = false;
    assert!(w.handle(Input::Analysis(analysis)));
    // As after the wait between two looks at the files.
    w.vectors = None;
    w.step();
    assert_eq!(made_of(&w), first, "not while the analysis runs");
    let now = w.coverage().expect("the rows").fingerprint();
    assert_ne!(now, first);
    assert!(w.handle(Input::Analysis(complete())));
    w.step();
    assert_eq!(made_of(&w), now);
    let _ = std::fs::remove_dir_all(&dir);
}

/// A song that cannot be read, tried again in vain: the Map is up to date again after that.
#[test]
fn the_map_is_ready_again_after_an_analysis_that_changed_nothing() {
    let dir = temp_dir("in-vain");
    let audio = noise_rows(11, lj_smart::snapshot::AUDIO_DIM, 1);
    let text = noise_rows(11, lj_smart::snapshot::TEXT_DIM, 2);
    write_rows(&dir, &audio, &text);
    let mut w = waiting_worker(&dir, &Arc::new(AtomicBool::new(true)));
    // The last one has no row of either kind.
    give_tracks(&mut w, 12);
    assert!(w.handle(Input::Analysis(complete())));
    w.shared.map_active.store(true, Ordering::Release);
    assert!(w.handle(Input::Pages));
    let is_ready = |w: &Worker| w.out.phase == MapPhase::Ready { rebuilding: false };
    w.step();
    assert!(is_ready(&w), "{:?}", w.out.phase);
    let trying = AnalysisProgress {
        running: true,
        complete: false,
        ..complete()
    };
    assert!(w.handle(Input::Analysis(trying)));
    w.step();
    assert!(!is_ready(&w));
    assert!(w.handle(Input::Analysis(complete())));
    w.step();
    assert!(is_ready(&w), "{:?}", w.out.phase);
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn a_refresh_state_that_cannot_be_written_leaves_none() {
    let dir = temp_dir("refresh-state");
    let store = FileMapRefreshStateStore::new(&dir);
    let state = |id: String| {
        MapRefreshSnapshot::new(
            "v".into(),
            fusion::LibraryVectorSource::Audio,
            1,
            vec![id, "b".into()],
            1,
            1,
            1,
            1.0,
            vec![0.0],
            vec![1.0],
            vec![0.0, 1.0],
            vec![1, 0],
            vec![1, 2],
            0,
            false,
        )
        .expect("a state")
    };
    save_refresh_state(&store, Some(&state("a".into())));
    assert!(store.load().is_some());
    save_refresh_state(&store, Some(&state("a".repeat(5_000))));
    assert!(store.load().is_none(), "the older layout's state is gone");
    let _ = std::fs::remove_dir_all(&dir);
}

/// The rebuild nobody got to in a day runs on a visit to the Map: the map there is shows
/// meanwhile, and the page has the regions found then.
#[test]
fn a_visit_a_day_later_shows_the_map_there_is_and_then_the_new_regions() {
    let Some((tracks, dir, service)) = joined_with_work_left("fallback") else {
        return;
    };
    drop(service);
    let request = dir.join(REBUILD_REQUEST_FILE);
    let asked: i64 = std::fs::read_to_string(&request)
        .unwrap()
        .trim()
        .parse()
        .unwrap();
    std::fs::write(&request, (asked - 25 * 3_600_000).to_string()).unwrap();
    let mut shown_before = false;
    let (service, _) = start(&dir, |_| {});
    service.set_library_descriptors(tracks.clone(), albums(&tracks));
    service.set_analysis(complete());
    service.set_pages(true, false);
    let until = Instant::now() + Duration::from_secs(120);
    while request.exists() {
        assert!(Instant::now() < until, "the rebuild ran");
        let there = service.reader().snapshot().layout.is_some();
        if there && request.exists() {
            shown_before = true;
        }
        std::thread::sleep(Duration::from_millis(2));
    }
    assert!(shown_before, "the map showed meanwhile");
    let same = |s: &MapSnapshot| s.map_regions[..] == s.worlds[..];
    wait(&service, 60, "the new regions on the Map", same);
    drop(service);
    let _ = std::fs::remove_dir_all(&dir);
}

/// A song that says nothing of itself never has a text row: the first map, made from the text,
/// does not wait for the whole sound analysis because of it.
#[test]
fn a_song_without_any_tags_does_not_hold_up_the_first_map() {
    let dir = temp_dir("no-tags");
    write_rows(&dir, &[], &noise_rows(11, lj_smart::snapshot::TEXT_DIM, 2));
    let mut w = waiting_worker(&dir, &Arc::new(AtomicBool::new(true)));
    let song = |i: usize| TrackDescriptor::new(format!("t{i}"));
    let told = |i: usize| TrackDescriptor {
        artist: Some("One".into()),
        ..song(i)
    };
    let running = AnalysisProgress {
        running: true,
        complete: false,
        ..complete()
    };
    assert!(w.handle(Input::Analysis(running)));
    w.shared.map_active.store(true, Ordering::Release);
    assert!(w.handle(Input::Pages));
    let indexing = |w: &Worker| matches!(w.out.phase, MapPhase::Indexing { .. });
    // One whose text is still to be made is waited for.
    give(&mut w, (0..12).map(told).collect());
    w.step();
    assert!(indexing(&w), "{:?}", w.out.phase);
    give(&mut w, (0..11).map(told).chain([song(11)]).collect());
    w.step();
    let layout = w.out.layout.clone().expect("the map of the text");
    assert_eq!(layout.ids.len(), 11);
    // A library of nothing but such songs waits for their sound.
    give(&mut w, (20..32).map(song).collect());
    w.step();
    assert!(indexing(&w), "{:?}", w.out.phase);
    let _ = std::fs::remove_dir_all(&dir);
}
