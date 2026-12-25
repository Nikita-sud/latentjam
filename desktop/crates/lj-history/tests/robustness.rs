// Copyright (c) 2026 LatentJam Project
// SPDX-License-Identifier: Apache-2.0

//! Damaged files and interrupted writes: every reader survives garbage without panicking, never
//! loses a line the damage did not touch, and a crash mid-write leaves the old file or the new one.

use std::fs;
use std::io;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::Arc;

use lj_history::files::{self, FileHistoryStore, LinesFile, LinesStore};
use lj_history::history::{HistoryStore, ListeningHistory};
use lj_history::smart_log::{self, FileSmartLogStore, SmartImpressionLog};
use lj_history::types::{ListenEvent, ListenOrigin, ListenStart, PickSurface, TrackId};
use lj_history::{
    favorite_times, favorites, foryou, recent_searches, smart_exclusions, smart_presses,
};

static COUNTER: AtomicUsize = AtomicUsize::new(0);

struct TempDir(PathBuf);

impl TempDir {
    fn new(name: &str) -> Self {
        let path = std::env::temp_dir().join(format!(
            "lj-history-robust-{}-{}-{}",
            std::process::id(),
            name,
            COUNTER.fetch_add(1, Ordering::SeqCst)
        ));
        let _ = fs::remove_dir_all(&path);
        fs::create_dir_all(&path).unwrap();
        TempDir(path)
    }

    fn join(&self, name: &str) -> PathBuf {
        self.0.join(name)
    }
}

impl Drop for TempDir {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

/// xorshift64*: deterministic, so a failure names its seed.
struct Rng(u64);

impl Rng {
    fn next(&mut self) -> u64 {
        self.0 ^= self.0 >> 12;
        self.0 ^= self.0 << 25;
        self.0 ^= self.0 >> 27;
        self.0.wrapping_mul(0x2545_f491_4f6c_dd1d)
    }

    fn below(&mut self, n: usize) -> usize {
        (self.next() % n as u64) as usize
    }
}

fn event(rng: &mut Rng, index: usize) -> ListenEvent {
    let ids = ["a", "b|c", "трек", "🎵", "x\ny", "", "z"];
    let start = 1_600_000_000_000 + index as i64 * 200_000;
    let mut e = ListenEvent::new(
        ids[rng.below(ids.len())],
        start,
        rng.below(300_000) as i64,
        if rng.below(4) == 0 {
            None
        } else {
            Some(240_000)
        },
        rng.below(2) == 0,
        rng.below(3) == 0,
    );
    if rng.below(2) == 0 {
        e = e.with_shuffle_mode(["OFF", "ON", "SMART"][rng.below(3)]);
    }
    if rng.below(3) != 0 {
        e = e.with_listened_ms(rng.below(300_000) as i64);
    }
    if rng.below(2) == 0 {
        let mut origin = ListenOrigin::new(
            {
                let start = ListenStart::ALL[rng.below(6)];
                (rng.below(5) != 0).then_some(start)
            },
            if rng.below(3) == 0 {
                Some(rng.below(20) as i32 + 1)
            } else {
                None
            },
            if rng.below(2) == 0 {
                Some("playlist:7")
            } else {
                None
            },
        );
        if rng.below(3) == 0 {
            origin.pick_surface = Some(PickSurface::ALL[rng.below(5)]);
        }
        e = e.with_origin(origin);
        if e.played_ms > 0 && rng.below(3) == 0 {
            e.left_at_ms = Some(rng.below(e.played_ms as usize) as i64);
        }
    }
    e
}

fn garbage(rng: &mut Rng, length: usize) -> Vec<u8> {
    let alphabet: &[u8] = b"v12345|0abcdef\r\n\xff\xfe\xc3-+ ";
    (0..length)
        .map(|_| alphabet[rng.below(alphabet.len())])
        .collect()
}

#[test]
fn listen_lines_round_trip_and_random_text_never_panics() {
    let mut rng = Rng(0x9e37_79b9_7f4a_7c15);
    for index in 0..5_000 {
        let e = event(&mut rng, index);
        assert_eq!(ListenEvent::parse(&e.serialize()), Some(e));
    }
    for _ in 0..50_000 {
        let length = rng.below(80);
        let line = String::from_utf8_lossy(&garbage(&mut rng, length)).into_owned();
        let _ = ListenEvent::parse(&line);
        let _ = smart_log::parse(&line);
        let _ = recent_searches::decode(&line);
    }
}

/// Writes a valid log, damages some lines, and checks that every untouched line still loads.
#[test]
fn thousands_of_damaged_logs_keep_every_intact_line() {
    let dir = TempDir::new("damaged");
    let mut rng = Rng(42);
    for round in 0..2_000 {
        let count = 1 + rng.below(40);
        let events: Vec<ListenEvent> = (0..count).map(|i| event(&mut rng, i)).collect();
        let mut lines: Vec<Vec<u8>> = events.iter().map(|e| e.serialize().into_bytes()).collect();
        let mut damaged = vec![false; count];
        for _ in 0..rng.below(4) {
            let victim = rng.below(count);
            damaged[victim] = true;
            let line = &mut lines[victim];
            match rng.below(4) {
                0 => line.truncate(rng.below(line.len() + 1)),
                1 => {
                    let at = rng.below(line.len() + 1);
                    let junk = {
                        let n = 1 + rng.below(6);
                        garbage(&mut rng, n)
                    };
                    line.splice(at..at, junk);
                }
                2 if !line.is_empty() => {
                    let at = rng.below(line.len());
                    line[at] = garbage(&mut rng, 1)[0];
                }
                _ => {
                    *line = {
                        let n = rng.below(30);
                        garbage(&mut rng, n)
                    }
                }
            }
        }
        let mut bytes = Vec::new();
        for line in &lines {
            bytes.extend_from_slice(line);
            bytes.push(b'\n');
        }
        // A torn tail: the last record cut short without its line feed.
        if rng.below(3) == 0 {
            let cut = rng.below(lines[count - 1].len() + 1);
            bytes.truncate(bytes.len() - 1 - (lines[count - 1].len() - cut));
            damaged[count - 1] = true;
        }
        let path = dir.join(&format!("log-{round}"));
        fs::write(&path, &bytes).unwrap();
        let history = ListeningHistory::new(FileHistoryStore::new(&path));
        let loaded = history.all_events().unwrap();
        let mut found = 0;
        for (index, e) in events.iter().enumerate() {
            if damaged[index] {
                continue;
            }
            let position = loaded[found..].iter().position(|l| **l == *e);
            let position = position.unwrap_or_else(|| panic!("round {round}: line {index} lost"));
            found += position + 1;
        }
        // A new listen after the damage is never glued to a torn fragment.
        let fresh = event(&mut rng, 99);
        history.record(fresh.clone()).unwrap();
        let reloaded = ListeningHistory::new(FileHistoryStore::new(&path));
        assert_eq!(
            **reloaded.all_events().unwrap().last().unwrap(),
            fresh,
            "round {round}"
        );
    }
}

#[test]
fn every_small_store_reads_random_bytes_without_panicking() {
    let dir = TempDir::new("small");
    let mut rng = Rng(7);
    for round in 0..1_000 {
        let length = rng.below(400);
        let bytes = garbage(&mut rng, length);
        // Sprinkle valid-looking prefixes, so the parsers get past their first check.
        let mut text = bytes.clone();
        for prefix in [
            &b"ft1|61|"[..],
            b"p1|61|",
            b"v1|61|s|",
            b"T:61\nA:",
            b"si1|1|q|0|1|t|1|",
        ] {
            if rng.below(3) == 0 {
                text.splice(0..0, prefix.iter().copied());
            }
        }
        let path = dir.join(&format!("store-{round}"));
        fs::write(&path, &text).unwrap();
        let _ = favorites::Favorites::new(LinesFile::new(&path)).all();
        let _ = favorite_times::FavoriteTimes::new(LinesFile::new(&path)).all();
        let _ = smart_presses::SmartPresses::new(LinesFile::new(&path)).peek("a");
        let _ = smart_exclusions::SmartExclusions::new(LinesFile::new(&path)).load();
        let _ = foryou::ForYouImpressions::new(LinesFile::new(&path)).last_shown_days(i64::MAX);
        let _ = recent_searches::RecentSearches::new(recent_searches::RecentSearchFile::new(&path))
            .recent(8);
        let log = SmartImpressionLog::new(FileSmartLogStore::new(&path));
        log.for_each_line(&mut |line| {
            let _ = smart_log::parse(line);
        })
        .unwrap();
    }
}

/// A store whose writer fails after some bytes, as a crash or a full disk would stop it.
fn failing_replace(path: &Path, after: usize) -> io::Result<()> {
    files::atomic_replace(path, |writer| {
        writer.write_all(&b"new contents that never land\n".repeat(100)[..after])?;
        Err(io::Error::other("disk full"))
    })
}

#[test]
fn an_interrupted_rewrite_leaves_the_old_file_and_no_temporary() {
    let dir = TempDir::new("rewrite");
    let path = dir.join(files::names::LISTENING_HISTORY);
    let mut store = FileHistoryStore::new(&path);
    let events: Vec<ListenEvent> = (0..20)
        .map(|i| ListenEvent::new("t", 1_600_000_000_000 + i, 1, None, true, false))
        .collect();
    for e in &events {
        store.append(&e.serialize()).unwrap();
    }
    let before = fs::read(&path).unwrap();
    let names_in = |dir: &Path| -> Vec<String> {
        let mut names: Vec<String> = fs::read_dir(dir)
            .unwrap()
            .map(|e| e.unwrap().file_name().to_string_lossy().into_owned())
            .collect();
        names.sort();
        names
    };
    for after in [0, 1, 37, 2_000] {
        assert!(failing_replace(&path, after).is_err());
        assert_eq!(fs::read(&path).unwrap(), before, "cut after {after} bytes");
        assert_eq!(
            names_in(&dir.0),
            [files::names::LISTENING_HISTORY],
            "no temporary is left"
        );
    }
    // The temporary an earlier build left when it died mid-rewrite (every rewrite then used this
    // one name) is ignored on read. While fresh it is left (that build may still be at it, on a
    // folder whose lock the system cannot keep); once nothing wrote to it for an hour, the next
    // rewrite removes it.
    let earlier = dir.join(".listening_history.log.tmp");
    fs::write(&earlier, b"v3|half").unwrap();
    let history = ListeningHistory::new(FileHistoryStore::new(&path));
    assert_eq!(history.all_events().unwrap().len(), 20);
    history.replace(events[..10].to_vec()).unwrap();
    assert!(earlier.exists(), "a fresh one stays");
    let two_hours_ago = std::time::SystemTime::now() - std::time::Duration::from_secs(2 * 60 * 60);
    fs::File::options()
        .write(true)
        .open(&earlier)
        .unwrap()
        .set_modified(two_hours_ago)
        .unwrap();
    history.replace(events[..5].to_vec()).unwrap();
    assert_eq!(
        names_in(&dir.0),
        [files::names::LISTENING_HISTORY],
        "an old one goes"
    );
    let reloaded = ListeningHistory::new(FileHistoryStore::new(&path));
    assert_eq!(reloaded.all_events().unwrap().len(), 5);
}

#[test]
fn a_failed_rewrite_of_a_small_list_keeps_the_old_list() {
    let dir = TempDir::new("small-rewrite");
    let path = dir.join(files::names::FAVORITES);
    let mut store = LinesFile::new(&path);
    store.write(&["a".to_owned(), "b".to_owned()]).unwrap();
    assert!(failing_replace(&path, 10).is_err());
    assert_eq!(store.read().unwrap(), ["a", "b"]);
    assert_eq!(
        fs::read(&path).unwrap(),
        b"a\nb",
        "joined by a line feed, none at the end"
    );
}

#[test]
fn torn_tails_cost_only_the_fragment_in_every_appending_file() {
    let dir = TempDir::new("torn");
    // The listening log.
    let log = dir.join(files::names::LISTENING_HISTORY);
    let first = ListenEvent::new("a", 1_600_000_000_000, 5, None, false, true);
    let second = ListenEvent::new("b", 1_600_000_100_000, 5, None, false, true);
    let mut text = first.serialize();
    text.push('\n');
    text.push_str(&second.serialize()[..7]);
    fs::write(&log, &text).unwrap();
    let history = ListeningHistory::new(FileHistoryStore::new(&log));
    history.record(second.clone()).unwrap();
    let events = ListeningHistory::new(FileHistoryStore::new(&log))
        .all_events()
        .unwrap();
    assert_eq!(
        events.iter().map(|e| (**e).clone()).collect::<Vec<_>>(),
        [first, second]
    );

    // The For You journal.
    let journal = dir.join(files::names::FORYOU_IMPRESSIONS);
    let impressions = foryou::ForYouImpressions::new(LinesFile::new(&journal));
    let offer = |id: &str, day| foryou::ForYouImpression {
        track_id: TrackId::new(id),
        section: "daypart".into(),
        epoch_day: day,
    };
    impressions.record(&[offer("a", 1)]).unwrap();
    impressions.record(&[offer("b", 1)]).unwrap();
    let mut bytes = fs::read(&journal).unwrap();
    bytes.extend_from_slice(b"v1|6");
    fs::write(&journal, &bytes).unwrap();
    let reopened = foryou::ForYouImpressions::new(LinesFile::new(&journal));
    reopened.record(&[offer("c", 2)]).unwrap();
    let days = foryou::ForYouImpressions::new(LinesFile::new(&journal))
        .last_shown_days(9)
        .unwrap();
    assert_eq!(days.len(), 3);

    // The SMART log: the torn line is skipped when read and closed before the next append.
    let smart = dir.join(files::names::SMART_IMPRESSIONS);
    fs::write(&smart, b"sf1|1|t|1\nsf1|2|t").unwrap();
    let log = SmartImpressionLog::new(FileSmartLogStore::new(&smart));
    let mut lines = Vec::new();
    log.for_each_line(&mut |l| lines.push(l.to_owned()))
        .unwrap();
    assert_eq!(lines, ["sf1|1|t|1"]);
    log.record_favorites(&[smart_log::SmartFavoriteEvent {
        at_ms: 3,
        track: "u".into(),
        favourite: false,
    }]);
    lines.clear();
    log.for_each_line(&mut |l| lines.push(l.to_owned()))
        .unwrap();
    assert_eq!(lines, ["sf1|1|t|1", "sf1|2|t", "sf1|3|u|0"]);
}

#[test]
fn a_store_that_fails_part_of_the_time_never_corrupts_memory() {
    struct Flaky {
        inner: lj_history::MemoryHistoryStore,
        calls: Arc<AtomicUsize>,
    }
    impl HistoryStore for Flaky {
        fn append(&mut self, line: &str) -> io::Result<()> {
            if self.calls.fetch_add(1, Ordering::SeqCst) % 3 == 2 {
                return Err(io::Error::other("flaky"));
            }
            self.inner.append(line)
        }
        fn read_each(&mut self, consume: &mut dyn FnMut(&str)) -> io::Result<()> {
            self.inner.read_each(consume)
        }
        fn clear(&mut self) -> io::Result<()> {
            self.inner.clear()
        }
    }
    let inner = lj_history::MemoryHistoryStore::default();
    let history = ListeningHistory::new(Flaky {
        inner: inner.clone(),
        calls: Arc::default(),
    });
    let mut rng = Rng(3);
    for i in 0..300 {
        let _ = history.record(event(&mut rng, i));
    }
    // What memory holds is exactly what the store holds.
    let on_disk: Vec<String> = inner.snapshot();
    let in_memory: Vec<String> = history
        .all_events()
        .unwrap()
        .iter()
        .map(|e| e.serialize())
        .collect();
    assert_eq!(on_disk, in_memory);
    assert_eq!(in_memory.len(), 200);
}
