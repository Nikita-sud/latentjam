// Copyright (c) 2026 LatentJam Project
// SPDX-License-Identifier: Apache-2.0

//! Where the time of the analysis goes around the model: measurement only, nothing in the crate
//! changes. Std only (the system's own calls for CPU time).
//!
//! ```text
//! path_bench stages <folder> [reps]   one thread: per track and window, the stages of
//!                                     `AudioSession::embed` (open, seek, read, mono, resample,
//!                                     model, pool), wall and thread-CPU time and allocations,
//!                                     one CSV line per track; checked bit for bit against embed
//! path_bench opens <folder>           per file, each decoder of the open chain tried alone
//! path_bench text <tracks>            the text side: string, tokens, encoder run, index_text
//! path_bench vectors <folder>         per file, a hash of the sound vector's bits (compare builds)
//! path_bench store <dir>              the stored tables in <dir> (written by smart_scale): load,
//!                                     one more track's save, the text save, the energies
//! ```
//!
//! The model run is timed as one opaque box (`AudioSession::run_window`); the stages around it
//! repeat `decode::decode_from` step for step with the crate's public functions.

use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering::Relaxed};
use std::time::Instant;

use lj_analysis::audio::decode::{block_to_mono, open, source_needed, CodecKind};
use lj_analysis::audio::pcm::resample_linear;
use lj_analysis::audio::{
    is_usable_embedding, l2_normalize_in_place, repeat, use_window, window_starts_ms, AudioModel,
    WindowUse, EMBEDDING_DIM, INFERENCE_GAINS, SAMPLE_RATE, WINDOW_SAMPLES,
};
use lj_analysis::library::{Library, Track};

// ---- CPU time and allocations --------------------------------------------------------------

#[cfg(unix)]
mod cpu {
    #[repr(C)]
    struct Timespec {
        sec: i64,
        nsec: i64,
    }
    extern "C" {
        fn clock_gettime(clock: i32, ts: *mut Timespec) -> i32;
    }
    #[cfg(target_os = "macos")]
    const CLOCK_PROCESS_CPUTIME_ID: i32 = 12;
    #[cfg(target_os = "macos")]
    const CLOCK_THREAD_CPUTIME_ID: i32 = 16;
    #[cfg(not(target_os = "macos"))]
    const CLOCK_PROCESS_CPUTIME_ID: i32 = 2;
    #[cfg(not(target_os = "macos"))]
    const CLOCK_THREAD_CPUTIME_ID: i32 = 3;

    fn ns(clock: i32) -> u64 {
        let mut ts = Timespec { sec: 0, nsec: 0 };
        // SAFETY: a valid out pointer to a C `struct timespec` (two 64-bit fields on 64-bit targets).
        unsafe { clock_gettime(clock, &mut ts) };
        ts.sec as u64 * 1_000_000_000 + ts.nsec as u64
    }
    pub fn thread_ns() -> u64 {
        ns(CLOCK_THREAD_CPUTIME_ID)
    }
    pub fn process_ns() -> u64 {
        ns(CLOCK_PROCESS_CPUTIME_ID)
    }
}

#[cfg(windows)]
mod cpu {
    #[repr(C)]
    #[derive(Default)]
    struct FileTime {
        low: u32,
        high: u32,
    }
    type Times = unsafe extern "system" fn(
        isize,
        *mut FileTime,
        *mut FileTime,
        *mut FileTime,
        *mut FileTime,
    ) -> i32;
    #[link(name = "kernel32")]
    extern "system" {
        fn GetCurrentProcess() -> isize;
        fn GetCurrentThread() -> isize;
        fn GetProcessTimes(
            p: isize,
            creation: *mut FileTime,
            exit: *mut FileTime,
            kernel: *mut FileTime,
            user: *mut FileTime,
        ) -> i32;
        fn GetThreadTimes(
            t: isize,
            creation: *mut FileTime,
            exit: *mut FileTime,
            kernel: *mut FileTime,
            user: *mut FileTime,
        ) -> i32;
    }
    /// Kernel + user time in ns; the system counts it in units of 100 ns.
    fn ns(times: Times, handle: isize) -> u64 {
        let (mut c, mut e, mut k, mut u): (FileTime, FileTime, FileTime, FileTime) =
            Default::default();
        // SAFETY: valid out pointers; a pseudo handle needs no closing.
        unsafe { times(handle, &mut c, &mut e, &mut k, &mut u) };
        let units = |t: &FileTime| ((t.high as u64) << 32) | t.low as u64;
        (units(&k) + units(&u)) * 100
    }
    pub fn thread_ns() -> u64 {
        // SAFETY: no arguments; the pseudo handle of this thread.
        ns(GetThreadTimes, unsafe { GetCurrentThread() })
    }
    pub fn process_ns() -> u64 {
        // SAFETY: as above, of this process.
        ns(GetProcessTimes, unsafe { GetCurrentProcess() })
    }
}

/// This thread's CPU time in ns (user and system).
fn thread_cpu_ns() -> u64 {
    cpu::thread_ns()
}

/// The process's CPU time in ns (every thread).
fn process_cpu_ns() -> u64 {
    cpu::process_ns()
}

struct Counting;
static COUNT: AtomicBool = AtomicBool::new(false);
static ALLOCS: AtomicU64 = AtomicU64::new(0);
static BYTES: AtomicU64 = AtomicU64::new(0);

// SAFETY: every call goes to the system allocator unchanged; only counters are added.
unsafe impl std::alloc::GlobalAlloc for Counting {
    unsafe fn alloc(&self, l: std::alloc::Layout) -> *mut u8 {
        if COUNT.load(Relaxed) {
            ALLOCS.fetch_add(1, Relaxed);
            BYTES.fetch_add(l.size() as u64, Relaxed);
        }
        // SAFETY: the caller's contract is the system allocator's.
        unsafe { std::alloc::System.alloc(l) }
    }
    unsafe fn dealloc(&self, p: *mut u8, l: std::alloc::Layout) {
        // SAFETY: as above.
        unsafe { std::alloc::System.dealloc(p, l) }
    }
    unsafe fn realloc(&self, p: *mut u8, l: std::alloc::Layout, n: usize) -> *mut u8 {
        if COUNT.load(Relaxed) {
            ALLOCS.fetch_add(1, Relaxed);
            BYTES.fetch_add(n as u64, Relaxed);
        }
        // SAFETY: as above.
        unsafe { std::alloc::System.realloc(p, l, n) }
    }
}

#[global_allocator]
static A: Counting = Counting;

/// Wall ns, CPU ns, allocations, allocated bytes of one stage, summed.
#[derive(Default, Clone, Copy)]
struct Cost {
    wall: u64,
    cpu: u64,
    allocs: u64,
    bytes: u64,
}

impl Cost {
    fn add(&mut self, o: Cost) {
        self.wall += o.wall;
        self.cpu += o.cpu;
        self.allocs += o.allocs;
        self.bytes += o.bytes;
    }
}

fn timed<T>(cost: &mut Cost, f: impl FnOnce() -> T) -> T {
    let (a0, b0) = (ALLOCS.load(Relaxed), BYTES.load(Relaxed));
    let c0 = thread_cpu_ns();
    let w0 = Instant::now();
    let r = f();
    cost.add(Cost {
        wall: w0.elapsed().as_nanos() as u64,
        cpu: thread_cpu_ns() - c0,
        allocs: ALLOCS.load(Relaxed) - a0,
        bytes: BYTES.load(Relaxed) - b0,
    });
    r
}

fn rss_mb() -> f64 {
    std::process::Command::new("ps")
        .args(["-o", "rss=", "-p", &std::process::id().to_string()])
        .output()
        .ok()
        .and_then(|o| String::from_utf8(o.stdout).ok())
        .and_then(|t| t.trim().parse::<f64>().ok())
        .map_or(0.0, |kb| kb / 1024.0)
}

fn files_in(folder: &Path) -> Vec<PathBuf> {
    let mut files: Vec<PathBuf> = std::fs::read_dir(folder)
        .expect("the folder")
        .map(|e| e.unwrap().path())
        .filter(|p| {
            p.is_file()
                && !p
                    .file_name()
                    .is_some_and(|n| n.to_string_lossy().starts_with('.'))
        })
        .collect();
    files.sort();
    files
}

// ---- stages ---------------------------------------------------------------------------------

const STAGES: [&str; 9] = [
    "open", "seek", "read", "mono", "resample", "cover", "model", "pool", "install",
];

#[derive(Default)]
struct Track1 {
    c: [Cost; 9],
    windows: usize,
    runs: usize,
    /// Every window opens the file anew.
    anew: bool,
}

/// A track's decoder kept from one window for the next (as `TrackWindows` keeps it).
type Kept = Option<(Box<dyn lj_core::Decoder>, CodecKind, i64)>;

/// One window along `TrackWindows::window` + `try_window`, stage by stage.
#[allow(clippy::too_many_arguments)]
fn window(
    path: &Path,
    start_ms: i64,
    may_be_short: bool,
    session: &mut lj_analysis::audio::AudioSession<'_>,
    t: &mut Track1,
    pooled: &mut [f32],
    kept: &mut Kept,
) {
    let (mut decoder, kind) = match kept.take() {
        Some((d, k, last)) if start_ms > 0 && start_ms > last => (d, k),
        _ => {
            let opened = timed(&mut t.c[0], || open(path));
            let Ok(Some(o)) = opened else {
                eprintln!("{}: no decoder", path.display());
                return;
            };
            o
        }
    };
    let format = decoder.format();
    let rate = format.sample_rate;
    let channels = usize::from(format.channels);
    if start_ms > 0 {
        timed(&mut t.c[1], || decoder.seek(start_ms as u64)).expect("seek");
    }
    let needed = source_needed(WINDOW_SAMPLES, rate, SAMPLE_RATE);
    let mut source: Vec<f32> = timed(&mut t.c[2], || Vec::with_capacity(needed + 8192));
    let mut block = Vec::new();
    let mut scratch = Vec::new();
    while source.len() < needed {
        let n = timed(&mut t.c[2], || decoder.read(&mut block));
        match n {
            Ok(0) => break,
            Ok(_) => {
                let m = timed(&mut t.c[3], || {
                    block_to_mono(&block, channels, kind, &mut scratch)
                });
                timed(&mut t.c[3], || source.extend(m));
            }
            Err(e) => {
                eprintln!("{}: {e}", path.display());
                break;
            }
        }
    }
    let (mut waveform, valid) = timed(&mut t.c[4], || {
        resample_linear(&source, rate, SAMPLE_RATE, WINDOW_SAMPLES)
    });
    drop(timed(&mut t.c[2], || source));
    if !t.anew {
        *kept = Some((decoder, kind, start_ms));
    }
    let keep = timed(&mut t.c[5], || {
        match use_window(valid, waveform.len(), may_be_short) {
            WindowUse::AsDecoded => true,
            WindowUse::Repeated => {
                repeat(&mut waveform, valid);
                true
            }
            WindowUse::Dropped => false,
        }
    });
    if !keep {
        return;
    }
    let mut applied = 1f32;
    for &target in &INFERENCE_GAINS {
        let scale = target / applied;
        if scale != 1.0 {
            timed(&mut t.c[5], || {
                waveform.iter_mut().for_each(|s| *s *= scale)
            });
        }
        applied = target;
        let e = timed(&mut t.c[6], || session.run_window(&waveform)).expect("model");
        t.runs += 1;
        let ok = timed(&mut t.c[7], || {
            e.len() == EMBEDDING_DIM && is_usable_embedding(&e)
        });
        if ok {
            timed(&mut t.c[7], || {
                for (p, x) in pooled.iter_mut().zip(&e) {
                    *p += *x;
                }
            });
            t.windows += 1;
            return;
        }
    }
}

fn kind_name(k: CodecKind) -> &'static str {
    match k {
        CodecKind::PlatformInteger => "int",
        CodecKind::PlatformFloat => "float",
        CodecKind::PlatformLossy => "lossy",
        CodecKind::AppOwned => "app",
    }
}

fn stages(folder: &Path, reps: usize) {
    let models = lj_analysis::assets::models_dir();
    let model = AudioModel::load(&models.join(lj_analysis::assets::AUDIO_MODEL)).expect("model");
    let mut session = model.session();
    let data = std::env::temp_dir().join(format!("lj-path-bench-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&data);
    let mut library = Library::open_dir(&data);
    let files = files_in(folder);
    // One warm-up track: the session's buffers and the page cache.
    if let Some(f) = files.first() {
        let d = lj_analysis::audio::decode::probe_duration_ms(f)
            .ok()
            .flatten()
            .map(|d| d as i64);
        let _ = session.embed(f, d, &mut || true);
    }
    print!("file,format,kind,channels,rate,duration_s,bytes,windows,runs,probe_ms");
    for s in STAGES {
        print!(",{s}_wall_ms,{s}_cpu_ms,{s}_allocs,{s}_alloc_mb");
    }
    println!(",total_wall_ms,total_cpu_ms,bit_equal,rss_mb");
    for rep in 0..reps {
        for (i, f) in files.iter().enumerate() {
            let mut probe = Cost::default();
            let duration = timed(&mut probe, || {
                lj_analysis::audio::decode::probe_duration_ms(f)
                    .ok()
                    .flatten()
                    .map(|d| d as i64)
            });
            let (kind, channels, rate) = match open(f) {
                Ok(Some((d, k))) => (k, d.format().channels, d.format().sample_rate),
                _ => continue,
            };
            let single = lj_analysis::identity::is_single_window(duration);
            // As `TrackWindows` does: AAC and Matroska open anew, whatever the file is called.
            let mut t = Track1 {
                anew: lj_codec_aac::open(f).is_ok() || lj_codec_mkv::open(f).is_ok(),
                ..Track1::default()
            };
            COUNT.store(true, Relaxed);
            let w0 = Instant::now();
            let c0 = thread_cpu_ns();
            let mut pooled = vec![0f32; EMBEDDING_DIM];
            let mut kept = None;
            for start in window_starts_ms(duration) {
                window(
                    f,
                    start,
                    single,
                    &mut session,
                    &mut t,
                    &mut pooled,
                    &mut kept,
                );
            }
            timed(&mut t.c[2], || drop(kept));
            let ok = timed(&mut t.c[7], || l2_normalize_in_place(&mut pooled));
            let track = Track {
                id: format!("r{rep}-{i}"),
                path: Some(f.clone()),
                duration_ms: duration,
                source_revision: Some("1".into()),
                ..Track::default()
            };
            let _ = library.plan(std::slice::from_ref(&track));
            timed(&mut t.c[8], || library.install(&track, Ok(pooled.clone())));
            let total_wall = w0.elapsed().as_nanos() as u64;
            let total_cpu = thread_cpu_ns() - c0;
            COUNT.store(false, Relaxed);
            // The crate's own path over the same file: the same vector, bit for bit.
            let reference = session.embed(f, duration, &mut || true);
            let equal = matches!(&reference, Ok(Ok(v)) if ok && v.iter().zip(&pooled).all(|(a, b)| a.to_bits() == b.to_bits()));
            let name = f.file_name().unwrap().to_string_lossy();
            let format = name.split('-').next().unwrap_or("?");
            print!(
                "{name},{format},{},{channels},{rate},{:.1},{},{},{},{:.3}",
                kind_name(kind),
                duration.unwrap_or(0) as f64 / 1000.0,
                std::fs::metadata(f).map_or(0, |m| m.len()),
                t.windows,
                t.runs,
                probe.wall as f64 / 1e6,
            );
            for c in &t.c {
                print!(
                    ",{:.3},{:.3},{},{:.3}",
                    c.wall as f64 / 1e6,
                    c.cpu as f64 / 1e6,
                    c.allocs,
                    c.bytes as f64 / 1048576.0
                );
            }
            println!(
                ",{:.3},{:.3},{equal},{:.0}",
                total_wall as f64 / 1e6,
                total_cpu as f64 / 1e6,
                rss_mb()
            );
        }
    }
    // The in-memory rows of every track, saved once as a pass's last save does.
    let t0 = Instant::now();
    let c0 = process_cpu_ns();
    library.persist().expect("saved");
    eprintln!(
        "persist of {} rows: {:.1} ms wall, {:.1} ms cpu",
        library.counts()[0],
        t0.elapsed().as_secs_f64() * 1e3,
        (process_cpu_ns() - c0) as f64 / 1e6
    );
    let _ = std::fs::remove_dir_all(&data);
}

// ---- the open chain --------------------------------------------------------------------------

type Opener = fn(&Path) -> lj_core::Result<Box<dyn lj_core::Decoder>>;

fn opens(folder: &Path) {
    let chain: [(&str, Opener); 7] = [
        ("codecs", lj_codecs::open),
        ("alac", lj_codec_alac::open),
        ("vorbis", lj_codec_vorbis::open),
        ("opus", lj_codec_opus::open),
        ("mkv", lj_codec_mkv::open),
        ("aac", lj_codec_aac::open),
        ("mp3", lj_codec_mp3::open),
    ];
    println!("file,decoder,ok,wall_ms,cpu_ms,allocs,alloc_mb");
    for f in files_in(folder) {
        let name = f.file_name().unwrap().to_string_lossy().into_owned();
        for (label, o) in chain {
            let mut c = Cost::default();
            COUNT.store(true, Relaxed);
            let r = timed(&mut c, || o(&f));
            COUNT.store(false, Relaxed);
            let ok = r.is_ok();
            drop(r);
            println!(
                "{name},{label},{ok},{:.3},{:.3},{},{:.3}",
                c.wall as f64 / 1e6,
                c.cpu as f64 / 1e6,
                c.allocs,
                c.bytes as f64 / 1048576.0
            );
            if ok {
                break;
            }
        }
        let mut c = Cost::default();
        COUNT.store(true, Relaxed);
        let r = timed(&mut c, || open(&f));
        COUNT.store(false, Relaxed);
        drop(r);
        println!(
            "{name},chain(decode::open),true,{:.3},{:.3},{},{:.3}",
            c.wall as f64 / 1e6,
            c.cpu as f64 / 1e6,
            c.allocs,
            c.bytes as f64 / 1048576.0
        );
    }
}

// ---- text -----------------------------------------------------------------------------------

const GENRES: [&str; 8] = [
    "Electronic",
    "Rock",
    "Jazz",
    "Hip-Hop",
    "Classical",
    "Pop",
    "Folk",
    "Ambient",
];
const WORDS: [&str; 16] = [
    "night", "river", "golden", "echo", "summer", "glass", "motion", "blue", "fire", "paper",
    "silent", "city", "dream", "north", "velvet", "storm",
];

/// Synthetic tags: invented artists and titles (no listener's library).
fn synthetic_tracks(n: usize) -> Vec<Track> {
    (0..n)
        .map(|i| {
            let w = |k: usize| WORDS[(i * 7 + k * 5) % WORDS.len()];
            Track {
                id: format!("text-{i}"),
                path: Some(PathBuf::from(format!("/synthetic/{i}.flac"))),
                duration_ms: Some(200_000),
                source_revision: Some("1".into()),
                title: Some(format!("{} {} {}", w(0), w(1), i % 97)),
                artist: Some(format!("The {} {}", w(2), w(3))),
                artists: vec![format!("The {} {}", w(2), w(3))],
                genre: Some(GENRES[i % GENRES.len()].into()),
                year: Some(1970 + (i % 50) as i32),
                ..Track::default()
            }
        })
        .collect()
}

fn median(v: &mut [f64]) -> (f64, f64, f64) {
    v.sort_by(|a, b| a.total_cmp(b));
    let n = v.len();
    (v[n / 10], v[n / 2], v[(n * 9) / 10])
}

fn text(n: usize) {
    let dir = lj_analysis::assets::models_dir();
    let t0 = Instant::now();
    let knowledge = lj_analysis::scheduler::load_knowledge(&dir);
    eprintln!(
        "knowledge load: {:.1} ms, rss {:.0} MB",
        t0.elapsed().as_secs_f64() * 1e3,
        rss_mb()
    );
    let t0 = Instant::now();
    let encoder = lj_analysis::text::TextEncoder::new(
        &std::fs::read(dir.join(lj_analysis::assets::TEXT_MODEL)).unwrap(),
        &std::fs::read_to_string(dir.join(lj_analysis::assets::TEXT_VOCAB)).unwrap(),
    )
    .expect("encoder");
    eprintln!(
        "text encoder load: {:.1} ms, rss {:.0} MB",
        t0.elapsed().as_secs_f64() * 1e3,
        rss_mb()
    );
    let tracks = synthetic_tracks(n);
    let k = knowledge.as_deref();
    let (mut s_ms, mut tok_ms, mut enc_ms, mut sess_ms, mut tokens) =
        (Vec::new(), Vec::new(), Vec::new(), Vec::new(), Vec::new());
    let mut session = encoder.session();
    for t in &tracks {
        let w = Instant::now();
        let s = t.text_string(k, true);
        let _ = t.text_string(k, false);
        s_ms.push(w.elapsed().as_secs_f64() * 1e3);
        let w = Instant::now();
        let ids = encoder.tokenizer().encode(&s);
        tok_ms.push(w.elapsed().as_secs_f64() * 1e3);
        tokens.push(ids.len() as f64);
        let w = Instant::now();
        let v = session.encode(&s);
        enc_ms.push(w.elapsed().as_secs_f64() * 1e3);
        assert!(v.is_some());
    }
    for _ in 0..200 {
        let w = Instant::now();
        let s = encoder.session();
        drop(s);
        sess_ms.push(w.elapsed().as_secs_f64() * 1e3);
    }
    let p = |name: &str, v: &mut Vec<f64>| {
        let (a, b, c) = median(v);
        println!("{name:<44} p10 {a:8.4}  median {b:8.4}  p90 {c:8.4}");
    };
    println!("text side over {n} synthetic tracks (ms per call):");
    p("text_string x2 (with + without artist)", &mut s_ms);
    p("tokenizer.encode", &mut tok_ms);
    p("session.encode (tokens + model + pool)", &mut enc_ms);
    p("encoder.session() (search makes one a query)", &mut sess_ms);
    p("tokens per string", &mut tokens);
    // The pass's own path: index_text in chunks of 64, both tables, the encode cache.
    let data = std::env::temp_dir().join(format!("lj-path-text-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&data);
    let mut library = Library::open_dir(&data);
    let mut session = encoder.session();
    let w = Instant::now();
    let c0 = process_cpu_ns();
    let mut added = 0;
    for chunk in tracks.chunks(64) {
        added += library.index_text(chunk, &mut session, k);
    }
    let wall = w.elapsed().as_secs_f64() * 1e3;
    println!(
        "index_text over {n} tracks: {added} rows, {wall:.0} ms wall ({:.3} ms a track), {:.0} ms cpu",
        wall / n as f64,
        (process_cpu_ns() - c0) as f64 / 1e6
    );
    let w = Instant::now();
    library.persist().expect("saved");
    println!(
        "persist of the two text tables ({n} rows each): {:.1} ms",
        w.elapsed().as_secs_f64() * 1e3
    );
    let _ = std::fs::remove_dir_all(&data);
}

// ---- store ----------------------------------------------------------------------------------

fn listing(dir: &Path) -> Vec<(String, u64, std::time::SystemTime)> {
    let mut v: Vec<_> = std::fs::read_dir(dir)
        .unwrap()
        .filter_map(|e| e.ok())
        .map(|e| {
            let m = e.metadata().unwrap();
            (
                e.file_name().to_string_lossy().into_owned(),
                m.len(),
                m.modified().unwrap(),
            )
        })
        .collect();
    v.sort();
    v
}

fn changed(
    before: &[(String, u64, std::time::SystemTime)],
    after: &[(String, u64, std::time::SystemTime)],
) -> (usize, u64) {
    let mut files = 0;
    let mut bytes = 0;
    for a in after {
        if !before.contains(a) {
            files += 1;
            bytes += a.1;
        }
    }
    (files, bytes)
}

fn unit(seed: u64, dim: usize) -> Vec<f32> {
    let mut s = seed | 1;
    let mut v: Vec<f32> = (0..dim)
        .map(|_| {
            s ^= s << 13;
            s ^= s >> 7;
            s ^= s << 17;
            (s >> 40) as f32 / (1u64 << 24) as f32 - 0.5
        })
        .collect();
    let n = v.iter().map(|x| x * x).sum::<f32>().sqrt();
    v.iter_mut().for_each(|x| *x /= n);
    v
}

fn store(dir: &Path) {
    let before = listing(dir);
    let on_disk: u64 = before.iter().map(|f| f.1).sum();
    let rss0 = rss_mb();
    let w = Instant::now();
    let c0 = process_cpu_ns();
    let mut library = Library::open_dir(dir);
    let load = w.elapsed().as_secs_f64() * 1e3;
    let load_cpu = (process_cpu_ns() - c0) as f64 / 1e6;
    let c = library.counts();
    println!(
        "load: {load:.1} ms wall, {load_cpu:.1} ms cpu, {:.1} MB in {} files, rows {c:?}, rss {rss0:.0} -> {:.0} MB",
        on_disk as f64 / 1048576.0,
        before.len(),
        rss_mb()
    );
    // One more analysed track, saved as the pass's periodic save does.
    let mut times = Vec::new();
    for k in 0..5u64 {
        let t = Track {
            id: format!("bench-new-{k}"),
            path: Some(PathBuf::from(format!("/synthetic/new-{k}.flac"))),
            duration_ms: Some(200_000),
            source_revision: Some("1".into()),
            title: Some(format!("new {k}")),
            genre: Some("Rock".into()),
            ..Track::default()
        };
        let _ = library.plan(std::slice::from_ref(&t));
        let w = Instant::now();
        library.install(&t, Ok(unit(k + 7, EMBEDDING_DIM)));
        let install = w.elapsed().as_secs_f64() * 1e3;
        let b = listing(dir);
        let w = Instant::now();
        let c0 = process_cpu_ns();
        library.persist().expect("saved");
        let ms = w.elapsed().as_secs_f64() * 1e3;
        let (files, bytes) = changed(&b, &listing(dir));
        println!(
            "one more sound row #{k}: install {install:.3} ms; persist {ms:.1} ms wall, {:.1} ms cpu, {files} files ({:.2} MB) written",
            (process_cpu_ns() - c0) as f64 / 1e6,
            bytes as f64 / 1048576.0
        );
        times.push(ms);
    }
    // A text row too (the text tables are saved whole while they fit one file).
    let models = lj_analysis::assets::models_dir();
    let encoder = lj_analysis::text::TextEncoder::new(
        &std::fs::read(models.join(lj_analysis::assets::TEXT_MODEL)).unwrap(),
        &std::fs::read_to_string(models.join(lj_analysis::assets::TEXT_VOCAB)).unwrap(),
    )
    .expect("encoder");
    let mut session = encoder.session();
    for k in 0..3u64 {
        let t = Track {
            id: format!("bench-text-{k}"),
            path: Some(PathBuf::from(format!("/synthetic/text-{k}.flac"))),
            duration_ms: Some(200_000),
            title: Some(format!("a new title {k}")),
            artist: Some("Nobody".into()),
            genre: Some("Jazz".into()),
            ..Track::default()
        };
        library.index_text(std::slice::from_ref(&t), &mut session, None);
        let b = listing(dir);
        let w = Instant::now();
        library.persist().expect("saved");
        let ms = w.elapsed().as_secs_f64() * 1e3;
        let (files, bytes) = changed(&b, &listing(dir));
        println!(
            "one more text row #{k}: persist {ms:.1} ms, {files} files ({:.2} MB) written",
            bytes as f64 / 1048576.0
        );
    }
    let w = Instant::now();
    library.persist().expect("saved");
    println!(
        "persist with nothing changed: {:.3} ms",
        w.elapsed().as_secs_f64() * 1e3
    );
    // The energies at the end of a pass (the head over the rows without one).
    let head = lj_analysis::semantic::SemanticHead::new(
        &std::fs::read(models.join(lj_analysis::assets::SEMANTIC_HEAD)).unwrap(),
    )
    .expect("head");
    let mut hs = head.session();
    let b = listing(dir);
    let w = Instant::now();
    let added = library.ensure_energies(&mut hs);
    let ms = w.elapsed().as_secs_f64() * 1e3;
    let (files, bytes) = changed(&b, &listing(dir));
    println!(
        "ensure_energies: {added} added, {ms:.1} ms (with its save: {files} files, {:.2} MB)",
        bytes as f64 / 1048576.0
    );
    // An fsync alone on this disk, for scale (a 1 MB file, sync_all = F_FULLFSYNC on macOS).
    let probe = dir.join("bench-fsync-probe.tmp");
    let mut fs = Vec::new();
    for _ in 0..10 {
        let w = Instant::now();
        let mut f = std::fs::File::create(&probe).unwrap();
        std::io::Write::write_all(&mut f, &vec![7u8; 1 << 20]).unwrap();
        f.sync_all().unwrap();
        fs.push(w.elapsed().as_secs_f64() * 1e3);
    }
    let _ = std::fs::remove_file(&probe);
    let (a, b, c) = median(&mut fs);
    println!("write 1 MB + sync_all: p10 {a:.2} median {b:.2} p90 {c:.2} ms");
}

/// Each file's sound vector through `AudioSession::embed`, as an FNV-1a hash of its bits: two
/// builds (other optimisation levels, say) compare by their output.
fn vectors(folder: &Path) {
    let models = lj_analysis::assets::models_dir();
    let model = AudioModel::load(&models.join(lj_analysis::assets::AUDIO_MODEL)).expect("model");
    let mut session = model.session();
    for f in files_in(folder) {
        let d = lj_analysis::audio::decode::probe_duration_ms(&f)
            .ok()
            .flatten()
            .map(|d| d as i64);
        let hash = match session.embed(&f, d, &mut || true) {
            Ok(Ok(v)) => v.iter().fold(0xcbf2_9ce4_8422_2325u64, |h, x| {
                (h ^ u64::from(x.to_bits())).wrapping_mul(0x0000_0100_0000_01b3)
            }),
            _ => 0,
        };
        println!("{} {hash:016x}", f.file_name().unwrap().to_string_lossy());
    }
}

fn main() {
    let args: Vec<String> = std::env::args().collect();
    match args.get(1).map(String::as_str) {
        Some("vectors") => vectors(Path::new(&args[2])),
        Some("stages") => stages(
            Path::new(&args[2]),
            args.get(3).and_then(|r| r.parse().ok()).unwrap_or(1),
        ),
        Some("opens") => opens(Path::new(&args[2])),
        Some("text") => text(args.get(2).and_then(|n| n.parse().ok()).unwrap_or(2000)),
        Some("store") => store(Path::new(&args[2])),
        _ => {
            eprintln!("usage: path_bench stages <folder> [reps] | opens <folder> | text <n> | store <dir>");
            std::process::exit(2);
        }
    }
}
