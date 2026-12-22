// Copyright (c) 2026 LatentJam Project
// SPDX-License-Identifier: Apache-2.0

//! The page against the phone's own builder, page for page. Ignored: run with `-- --ignored` and `LJ_FORYOU_GOLDEN` naming a
//! folder of `<library>.txt` dumps written by a host test of the Kotlin app over the SMART golden
//! stand libraries (found as the SMART golden tests find them);
//! `desktop/tools/phone-outputs/run.sh <dir> foryou` makes it as `<dir>/foryou`.
//!
//! Each dump holds the library's tracks (to check both sides read the same descriptors), the
//! regions it handed the builder, and 14 days of pages, each built with the impressions the pages
//! before it recorded, in Europe/Berlin; a "-phase" dump adds a week-long one-artist phase and an
//! unfinished long recording to the history first. This file renders the Rust pages in the same text and
//! compares them line for line.

use std::collections::HashMap;
use std::fmt::Write as _;
use std::path::{Path, PathBuf};

use lj_foryou::inputs::{cooled_discoveries, impressions, stats_by_id, RECENT_EVENTS_FOR_YOU};
use lj_foryou::{
    BuildOptions, ForYouCaption, ForYouKicker, ForYouPage, ForYouPlaylist, ForYouShownHistory,
};
use lj_history::files::MemoryLinesStore;
use lj_history::foryou::ForYouImpressions;
use lj_history::types::ListenEvent;
use lj_history::{ListeningHistory, MemoryHistoryStore};
use lj_library::playlist::{DefaultPlaylists, PlaylistStore};
use lj_smart::cluster::{LibraryWorld, LibraryWorldNameSource};
use lj_smart::golden::stream::Library;
use lj_smart::golden::Golden;
use lj_smart::TrackDescriptor;

const DAY: i64 = 24 * 60 * 60 * 1000;
const HOUR: i64 = 60 * 60 * 1000;

/// Days since 1970-01-01 of a civil date (Howard Hinnant's algorithm).
fn days_from_civil(y: i64, m: i64, d: i64) -> i64 {
    let y = if m <= 2 { y - 1 } else { y };
    let era = y.div_euclid(400);
    let yoe = y - era * 400;
    let mp = (m + 9) % 12;
    let doy = (153 * mp + 2) / 5 + d - 1;
    let doe = yoe * 365 + yoe / 4 - yoe / 100 + doy;
    era * 146_097 + doe - 719_468
}

/// The last Sunday of a month at 01:00 UTC (the EU's switch instant).
fn last_sunday_1utc(year: i64, month: i64) -> i64 {
    let next = if month == 12 {
        days_from_civil(year + 1, 1, 1)
    } else {
        days_from_civil(year, month + 1, 1)
    };
    let last = next - 1;
    // 1970-01-01 was a Thursday: weekday 0 = Thursday, so Sunday is 3.
    let back = (last - 3).rem_euclid(7);
    (last - back) * DAY + HOUR
}

/// Europe/Berlin's offset at an instant (CET, CEST between the EU switch instants).
fn berlin_offset(ms: i64) -> i64 {
    let days = ms.div_euclid(DAY);
    // The year of the instant (close enough near the switches, which are far from New Year).
    let z = days + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z - era * 146_097;
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let m = if mp < 10 { mp + 3 } else { mp - 9 };
    let y = yoe + era * 400 + i64::from(m <= 2);
    if ms >= last_sunday_1utc(y, 3) && ms < last_sunday_1utc(y, 10) {
        2 * HOUR
    } else {
        HOUR
    }
}

fn local_day(ms: i64) -> i64 {
    (ms + berlin_offset(ms)).div_euclid(DAY)
}

fn local_hour(ms: i64) -> i32 {
    ((ms + berlin_offset(ms)).rem_euclid(DAY) / HOUR) as i32
}

fn esc(s: Option<&str>) -> String {
    match s {
        None => "-".into(),
        Some(s) => s
            .replace('\\', "\\\\")
            .replace('\n', "\\n")
            .replace('\t', "\\t"),
    }
}

fn opt(v: Option<i64>) -> String {
    v.map_or("null".into(), |v| v.to_string())
}

struct MemoryPlaylists(Vec<String>);

impl PlaylistStore for MemoryPlaylists {
    fn read(&mut self) -> std::io::Result<Vec<String>> {
        Ok(self.0.clone())
    }
    fn write(&mut self, _lines: &[String]) -> std::io::Result<()> {
        Ok(())
    }
}

fn render_page(out: &mut String, page: &ForYouPage) {
    if let Some(h) = &page.hero {
        let kicker = match h.kicker {
            ForYouKicker::Resume => "Resume".to_owned(),
            ForYouKicker::NeverPlayed => "NeverPlayed".to_owned(),
            ForYouKicker::PlayedTimes(n) => format!("PlayedTimes({n})"),
        };
        writeln!(
            out,
            "hero\t{}\t{kicker}\t{}",
            esc(Some(&h.track.id)),
            opt(h.resume_at_ms)
        )
        .unwrap();
    }
    for s in &page.sections {
        writeln!(
            out,
            "section\t{}\t{}\t{}",
            s.kind.name(),
            s.daypart.map_or("-", |d| d.name()),
            esc(s.subject.as_deref())
        )
        .unwrap();
        for c in &s.cards {
            let caption = match &c.caption {
                None => "-".to_owned(),
                Some(ForYouCaption::PlayedBefore(n)) => format!("PlayedBefore({n})"),
                Some(ForYouCaption::TrackCount(n)) => format!("TrackCount({n})"),
                Some(ForYouCaption::LeftTurnFrom(t)) => format!("LeftTurnFrom({})", esc(Some(t))),
            };
            let col = c.collection.as_ref().map_or("-".to_owned(), |col| {
                format!(
                    "{}|{}|{}|{}",
                    esc(Some(&col.title)),
                    esc(Some(&col.key)),
                    esc(col.playlist_id.as_deref()),
                    col.tracks
                        .iter()
                        .map(|t| t.id.as_str())
                        .collect::<Vec<_>>()
                        .join(",")
                )
            });
            writeln!(
                out,
                "card\t{}\t{caption}\t{col}\t{}",
                esc(Some(&c.track.id)),
                opt(c.resume_at_ms)
            )
            .unwrap();
        }
    }
}

fn run(golden: &Golden, dump_dir: &Path, name: &str, phase: bool) -> (usize, usize) {
    let file = if phase {
        format!("{name}-phase.txt")
    } else {
        format!("{name}.txt")
    };
    let dump = std::fs::read_to_string(dump_dir.join(&file)).expect("the Kotlin dump");
    let lib = Library::read(golden, &format!("inputs/{name}/library.jsonl"))
        .unwrap_or_else(|e| panic!("{e}"));
    let dir = golden.root().join("inputs").join(name);
    let log: Vec<String> = std::fs::read_to_string(dir.join("full/listening_history.log"))
        .unwrap()
        .lines()
        .filter(|l| !l.is_empty())
        .map(str::to_owned)
        .collect();
    let history = ListeningHistory::new(MemoryHistoryStore::new(log));
    let clock0 = history.recent_events(1).unwrap()[0].started_at_ms + 60_000;
    let library: Vec<TrackDescriptor> = lib
        .tracks
        .iter()
        .enumerate()
        .map(|(i, t)| {
            let i = i as i64;
            TrackDescriptor {
                added_at_ms: Some(clock0 - ((i * 37) % 120) * DAY - (i % 24) * HOUR),
                ..t.clone()
            }
        })
        .collect();
    if phase {
        // A phase and an unfinished long recording: the most-tracked artist's first track fourteen
        // times in the last week, then one track left at five of twenty minutes.
        let mut counts: Vec<(&str, usize)> = Vec::new();
        for t in &library {
            if let Some(a) = t.artist.as_deref() {
                match counts.iter_mut().find(|(k, _)| *k == a) {
                    Some(entry) => entry.1 += 1,
                    None => counts.push((a, 1)),
                }
            }
        }
        let mut top = counts[0];
        for &c in &counts[1..] {
            if c.1 > top.1 {
                top = c;
            }
        }
        let binged = library
            .iter()
            .find(|t| t.artist.as_deref() == Some(top.0))
            .unwrap();
        for n in 1..=14 {
            let at = clock0 - 60_000 - (15 - n) * 11 * HOUR;
            history
                .record(ListenEvent::new(
                    binged.id.as_str(),
                    at,
                    180_000,
                    Some(180_000),
                    true,
                    false,
                ))
                .unwrap();
        }
        let left = &library[library.len() / 2];
        history
            .record(ListenEvent::new(
                left.id.as_str(),
                clock0 - 30 * 60_000,
                300_000,
                Some(1_200_000),
                false,
                false,
            ))
            .unwrap();
    }
    let playlist_lines: Vec<String> = std::fs::read_to_string(dir.join("full/playlists.txt"))
        .unwrap()
        .lines()
        .map(str::to_owned)
        .collect();
    let playlists: Vec<ForYouPlaylist> = DefaultPlaylists::new(MemoryPlaylists(playlist_lines))
        .all()
        .unwrap()
        .into_iter()
        .map(|p| ForYouPlaylist {
            id: p.id,
            name: p.name,
            track_ids: p.track_ids,
        })
        .collect();
    let by_id: HashMap<&str, &TrackDescriptor> =
        library.iter().map(|t| (t.id.as_str(), t)).collect();
    let mut worlds: Vec<LibraryWorld> = Vec::new();
    let mut mine = String::new();
    for t in &library {
        writeln!(
            mine,
            "track\t{}\t{}\t{}\t{}\t{}\t{}\t{}",
            esc(Some(&t.id)),
            esc(t.title.as_deref()),
            esc(t.artist.as_deref()),
            esc(t.album.as_deref()),
            esc(t.album_artist.as_deref()),
            esc(t.ranking_album()),
            opt(t.added_at_ms)
        )
        .unwrap();
    }
    for line in dump.lines().filter(|l| l.starts_with("world\t")) {
        let f: Vec<&str> = line.split('\t').collect();
        let tracks = f[3].split(',').map(|id| by_id[id].clone()).collect();
        let source = match f[2] {
            "GENERIC" => LibraryWorldNameSource::Generic,
            "ARTIST" => LibraryWorldNameSource::Artist,
            _ => LibraryWorldNameSource::Genre,
        };
        worlds.push(LibraryWorld::new(f[1], tracks).with_source(source));
        mine.push_str(line);
        mine.push('\n');
    }
    writeln!(mine, "clock0\t{clock0}").unwrap();
    let stats = stats_by_id(&history.stats().unwrap());
    let recent = history.recent_listens(RECENT_EVENTS_FOR_YOU).unwrap();
    let first = history.first_listen_at_ms().unwrap();
    let journal = ForYouImpressions::new(MemoryLinesStore::new(Vec::new()));
    for d in 0..if phase { 7 } else { 14 } {
        let now = clock0 + d * DAY + ((d * 7) % 24) * HOUR;
        let today = local_day(now);
        let cooled = cooled_discoveries(&journal.last_shown_days(today).unwrap(), &stats, today);
        let shown = ForYouShownHistory::from(
            &journal.shown_days_by_section(today).unwrap(),
            &stats,
            today,
        );
        let mut o = BuildOptions::new(&local_hour, &local_day);
        o.playlists = playlists.clone();
        o.worlds = &worlds;
        o.cooled_discoveries = cooled;
        o.revisit_shown_days = shown.revisit;
        o.daypart_shown_days = shown.daypart;
        o.retired_discoveries = shown.retired;
        o.log_start_ms = first;
        let page = lj_foryou::build(&library, &stats, &recent, now, &o);
        writeln!(mine, "page\t{d}\t{now}\t{today}\t{}", local_hour(now)).unwrap();
        render_page(&mut mine, &page);
        let all: Vec<usize> = (0..page.sections.len()).collect();
        journal
            .record(&impressions(&page, true, &all, today))
            .unwrap();
    }
    let theirs: Vec<&str> = dump.lines().collect();
    let ours: Vec<&str> = mine.lines().collect();
    for (i, (a, b)) in theirs.iter().zip(&ours).enumerate() {
        assert_eq!(
            a,
            b,
            "{name}: line {} differs (Kotlin first, Rust second)",
            i + 1
        );
    }
    assert_eq!(theirs.len(), ours.len(), "{name}: line counts differ");
    let pages = ours.iter().filter(|l| l.starts_with("page\t")).count();
    let cards = ours.iter().filter(|l| l.starts_with("card\t")).count();
    (pages, cards)
}

#[test]
#[ignore = "needs LJ_FORYOU_GOLDEN, outputs of the Kotlin app, and the stand"]
fn the_page_matches_the_phone_builder_day_after_day() {
    let dump_dir = std::env::var_os("LJ_FORYOU_GOLDEN").expect("LJ_FORYOU_GOLDEN is not set");
    let dump_dir = PathBuf::from(dump_dir);
    let golden = Golden::locate().expect("the SMART golden folder");
    for name in [
        "L03_hiphop-beats",
        "L05_folk-songwriter",
        "L08_eclectic",
        "L10_jazz-oldtime",
    ] {
        for phase in [false, true] {
            let (pages, cards) = run(&golden, &dump_dir, name, phase);
            let variant = if phase { " (phase)" } else { "" };
            eprintln!("{name}{variant}: {pages} pages, {cards} cards identical");
        }
    }
}
