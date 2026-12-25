// Copyright (c) 2026 LatentJam Project
// SPDX-License-Identifier: Apache-2.0

//! A scan that another one takes the place of.

use std::fs;
use std::path::Path;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{mpsc, Arc, Condvar, Mutex};
use std::thread::JoinHandle;
use std::time::{Duration, Instant, UNIX_EPOCH};

use super::tests::temp_dir;
use super::{walk, Library, ScanEvent, ScanResult, CACHE_FILE};
use crate::reach::ReachBuilder;
use crate::traits::{AppDirs, TagReader};
use crate::{Result, TagInfo};

/// Far more than anything here takes: only a scan that is stuck reaches it.
const LIMIT: Duration = Duration::from_secs(60);

#[derive(Default)]
struct Inside {
    /// How many more held files may be read.
    free: usize,
    waiting: usize,
    /// Names of the files read to the end.
    read: Vec<String>,
}

/// Reads of files with `held` in their name wait until they are let through.
struct Gate {
    held: &'static str,
    inside: Mutex<Inside>,
    moved: Condvar,
}

impl Gate {
    fn new(held: &'static str) -> Arc<Gate> {
        Arc::new(Gate {
            held,
            inside: Mutex::default(),
            moved: Condvar::new(),
        })
    }

    fn let_through(&self, n: usize) {
        self.inside.lock().unwrap().free += n;
        self.moved.notify_all();
    }

    fn wait_for_a_held_read(&self) {
        let inside = self.inside.lock().unwrap();
        let (inside, late) = self
            .moved
            .wait_timeout_while(inside, LIMIT, |i| i.waiting == 0)
            .unwrap();
        drop(inside);
        assert!(!late.timed_out(), "no read began");
    }

    fn read_names(&self) -> Vec<String> {
        self.inside.lock().unwrap().read.clone()
    }
}

impl TagReader for Gate {
    fn read(&self, path: &Path) -> Result<TagInfo> {
        let name = path.file_name().unwrap().to_string_lossy().into_owned();
        let mut inside = self.inside.lock().unwrap();
        if name.contains(self.held) {
            inside.waiting += 1;
            self.moved.notify_all();
            while inside.free == 0 {
                inside = self.moved.wait(inside).unwrap();
            }
            inside.free -= 1;
            inside.waiting -= 1;
        }
        inside.read.push(name.clone());
        Ok(TagInfo {
            title: Some(format!("T {name}")),
            duration_ms: 1000,
            ..Default::default()
        })
    }
}

fn start(lib: &Library, reader: &Arc<Gate>) -> (JoinHandle<()>, mpsc::Receiver<ScanEvent>) {
    let (tx, rx) = mpsc::channel();
    let scan = lib.start_scan(reader.clone(), move |e| {
        let _ = tx.send(e);
    });
    (scan, rx)
}

/// The first event `pick` takes. Progress is told all the time, so the limit is for all of them.
fn wait_for<T>(rx: &mpsc::Receiver<ScanEvent>, pick: impl Fn(ScanEvent) -> Option<T>) -> T {
    let start = Instant::now();
    loop {
        assert!(start.elapsed() < LIMIT, "the scan is stuck");
        if let Some(t) = pick(rx.recv_timeout(LIMIT).expect("the scan tells nothing")) {
            return t;
        }
    }
}

fn wait_for_done(rx: &mpsc::Receiver<ScanEvent>, n: usize) {
    wait_for(rx, |e| {
        matches!(e, ScanEvent::Progress(p) if p.done >= n).then_some(())
    });
}

fn wait_for_result(rx: &mpsc::Receiver<ScanEvent>) -> ScanResult {
    wait_for(rx, |e| match e {
        ScanEvent::Finished(r) => Some(*r),
        ScanEvent::Progress(_) => None,
    })
}

/// Whether a scan that has ended told so.
fn told_finished(rx: &mpsc::Receiver<ScanEvent>) -> bool {
    rx.try_iter().any(|e| matches!(e, ScanEvent::Finished(_)))
}

#[test]
fn a_replaced_scan_stops_and_what_it_read_is_not_read_again() {
    const NEW: usize = 40;
    // `read_tags_parallel` has at most this many threads.
    const THREADS: usize = 8;
    let root = temp_dir("replaced");
    let dirs = AppDirs {
        data: root.join("data"),
        cache: root.join("cache"),
    };
    let music = root.join("music");
    fs::create_dir_all(&music).unwrap();
    let known = music.join("known.mp3");
    fs::write(&known, b"x").unwrap();
    let mut lib = Library::open(&dirs);
    lib.add_folder(music.clone()).unwrap();
    let reader = Gate::new("");
    reader.let_through(1);
    let (scan, events) = start(&lib, &reader);
    scan.join().unwrap();
    assert!(told_finished(&events));

    // Changed, and last in the order of reading.
    fs::write(&known, b"longer").unwrap();
    for i in 0..NEW {
        let song = music.join(format!("{i:02}.mp3"));
        fs::write(&song, b"x").unwrap();
        let f = fs::File::options().write(true).open(&song).unwrap();
        f.set_modified(UNIX_EPOCH + Duration::from_secs(1000))
            .unwrap();
    }
    reader.let_through(3);
    let (first, first_events) = start(&lib, &reader);
    wait_for_done(&first_events, 3);
    let by_first = reader.read_names()[1..].to_vec();
    assert_eq!(by_first.len(), 3);

    let (second, second_events) = start(&lib, &reader);
    // It has the three from the cache, though the first scan's threads still wait in their reads.
    wait_for_done(&second_events, 3);
    // What the first scan did not come to is still in the cache.
    let cache = fs::read_to_string(dirs.cache.join(CACHE_FILE)).unwrap();
    assert!(cache.contains("T known.mp3"));

    reader.let_through(1000);
    let r = wait_for_result(&second_events);
    first.join().unwrap();
    second.join().unwrap();
    assert!(!told_finished(&first_events));
    assert!(!told_finished(&second_events), "told once");
    assert_eq!(r.tracks.len(), NEW + 1);
    assert_eq!((r.stats.from_cache, r.stats.tags_read), (3, NEW - 3 + 1));
    let read = reader.read_names();
    for name in &by_first {
        assert_eq!(read.iter().filter(|n| *n == name).count(), 1, "{name}");
    }
    // The first scan ended the reads it was in and began no other.
    assert!(read.len() <= 1 + 3 + THREADS + r.stats.tags_read);
    // New songs in a known folder: added now, not at their files' own time.
    for t in r.tracks.iter().filter(|t| t.path != known) {
        assert!(t.added_ms > 1_000_000, "{}", t.title);
    }
    let _ = fs::remove_dir_all(root);
}

/// The last folder taken off the list: nothing takes the scan's place, and it ends all the same.
#[test]
fn a_scan_stopped_for_good_ends_and_keeps_what_it_read() {
    let root = temp_dir("stopped");
    let dirs = AppDirs {
        data: root.join("data"),
        cache: root.join("cache"),
    };
    let music = root.join("music");
    fs::create_dir_all(&music).unwrap();
    for i in 0..40 {
        fs::write(music.join(format!("{i:02}.mp3")), b"x").unwrap();
    }
    let mut lib = Library::open(&dirs);
    lib.add_folder(music).unwrap();
    let reader = Gate::new("");
    reader.let_through(3);
    let (scan, events) = start(&lib, &reader);
    wait_for_done(&events, 3);
    let first = reader.read_names();
    lib.stop_scan();
    reader.let_through(1000);
    scan.join().unwrap();
    assert!(!told_finished(&events));
    assert!(reader.read_names().len() <= 3 + 8);
    let cache = fs::read_to_string(dirs.cache.join(CACHE_FILE)).unwrap();
    assert!(first.iter().all(|n| cache.contains(&format!("T {n}"))));
    let _ = fs::remove_dir_all(root);
}

/// A folder on a dead share: a read in it never ends. With the folder off the list the next scan
/// ends all the same, and the stuck one, should it ever go on, writes nothing over its cache.
#[test]
fn a_stuck_scan_does_not_hold_up_the_next() {
    let root = temp_dir("stuck");
    let dirs = AppDirs {
        data: root.join("data"),
        cache: root.join("cache"),
    };
    let (share, music) = (root.join("share"), root.join("music"));
    for (dir, name) in [(&share, "dead.mp3"), (&music, "a.mp3")] {
        fs::create_dir_all(dir).unwrap();
        fs::write(dir.join(name), b"x").unwrap();
    }
    let mut lib = Library::open(&dirs);
    lib.add_folder(share.clone()).unwrap();
    lib.add_folder(music.clone()).unwrap();
    let reader = Gate::new("dead");
    let (first, first_events) = start(&lib, &reader);
    reader.wait_for_a_held_read();

    lib.remove_folder(&share).unwrap();
    let (second, second_events) = start(&lib, &reader);
    let r = wait_for_result(&second_events);
    second.join().unwrap();
    assert_eq!(r.tracks.len(), 1);
    assert_eq!(r.tracks[0].path, music.join("a.mp3"));
    let cache = fs::read(dirs.cache.join(CACHE_FILE)).unwrap();

    reader.let_through(1);
    first.join().unwrap();
    assert!(!told_finished(&first_events));
    assert_eq!(fs::read(dirs.cache.join(CACHE_FILE)).unwrap(), cache);
    let _ = fs::remove_dir_all(root);
}

#[test]
fn a_stopped_walk_goes_no_further() {
    let root = temp_dir("stopped-walk");
    fs::create_dir_all(root.join("c")).unwrap();
    for name in ["a.mp3", "b.mp3", "c/d.mp3"] {
        fs::write(root.join(name), b"x").unwrap();
    }
    let found = |stop_at_first: bool| {
        let stop = AtomicBool::new(false);
        let mut n = 0;
        walk(&root, &stop, &mut ReachBuilder::default(), &mut |_| {
            n += 1;
            stop.store(stop_at_first, Ordering::Relaxed);
        });
        n
    };
    assert_eq!((found(false), found(true)), (3, 1));
    let _ = fs::remove_dir_all(root);
}
