// Copyright (c) 2026 LatentJam Project
// SPDX-License-Identifier: Apache-2.0

//! Commands given while the renderer's news waits unread, and rows that will not open: single
//! cases, and tracks that open late. [`super::model_tests`] plays them at random.

use std::path::Path;

use super::tests::*;
use super::*;
use crate::transport_fade::TRANSPORT_FADE_OUT_MS;

/// Renders `frames` frames in blocks of 48 with nobody reading the news.
fn unheard(renderer: &mut SessionRenderer, frames: usize) -> Vec<f32> {
    let mut out = vec![0f32; frames * 2];
    for block in out.chunks_mut(96) {
        renderer.render(block);
    }
    left(&out)
}

fn shown<O: SourceOpener>(session: &PlaybackSession<O>) -> (bool, i32, Option<String>) {
    let now = session.now_playing_without_queue();
    (now.is_playing, now.queue_index, now.track.map(|t| t.id.0))
}

fn cause<O: SourceOpener>(
    session: &PlaybackSession<O>,
) -> Option<(String, Option<StartCause>, i64)> {
    let start = session.ledger().current()?;
    Some((start.track_id.0.clone(), start.cause, start.sequence))
}

fn broken() -> Spec {
    Spec {
        fails: true,
        ..level(480, 0.0)
    }
}

#[test]
fn a_queue_edit_just_after_a_seam_keeps_the_song_that_began() {
    let opener = TestOpener::default()
        .with("a", level(4_800, 0.1))
        .with("b", level(48_000, 0.2))
        .with("c", level(48_000, 0.3));
    let (mut session, mut renderer) = PlaybackSession::new(opener, config(false));
    session.play(vec![track("a"), track("b")], 0);
    run(&mut session, &mut renderer, 4_320, 48);
    // b begins, and the queue is edited before that is known here.
    unheard(&mut renderer, 960);
    session.edit_queue(vec![track("a"), track("b"), track("c")], 0);
    let out = left(&run(&mut session, &mut renderer, 48, 48));
    assert_eq!(out[47], 0.2);
    assert_eq!(shown(&session), (true, 1, Some("b".into())));
    assert_eq!(
        cause(&session),
        Some(("b".into(), Some(StartCause::AutoAdvance), 2))
    );
    // b once to its end, then c.
    let out = left(&run(&mut session, &mut renderer, 72_000, 48));
    let b = out.iter().filter(|s| **s == 0.2).count();
    assert_eq!(b, 48_000 - 480 - 48);
    assert_eq!(out[71_999], 0.3);
    assert_eq!(shown(&session), (true, 2, Some("c".into())));
}

#[test]
fn a_song_taken_out_of_the_queue_as_it_begins_gives_way_to_the_one_after_it() {
    for (rows, then) in [(3, Some("c")), (2, None)] {
        let opener = TestOpener::default()
            .with("a", level(4_800, 0.1))
            .with("b", level(48_000, 0.2))
            .with("c", level(48_000, 0.3));
        let (mut session, mut renderer) = PlaybackSession::new(opener, config(false));
        let mut queue = vec![track("a"), track("b"), track("c")];
        queue.truncate(rows);
        session.play(queue.clone(), 0);
        run(&mut session, &mut renderer, 4_320, 48);
        unheard(&mut renderer, 960);
        queue.remove(1);
        session.edit_queue(queue, 0);
        let out = left(&run(&mut session, &mut renderer, 14_400, 48));
        match then {
            Some(id) => {
                assert_eq!(out[14_399], 0.3);
                assert_eq!(shown(&session), (true, 1, Some(id.into())));
            }
            None => {
                assert_eq!(out[14_399], 0.0);
                assert_eq!(shown(&session), (false, 0, Some("a".into())));
            }
        }
    }
}

#[test]
fn a_move_made_as_the_last_song_ends_plays_and_says_so() {
    type Move = fn(&mut PlaybackSession<TestOpener>);
    let moves: [(&str, Move, i32); 3] = [
        ("a seek", |s| s.seek_to(50), 1),
        ("a row", |s| s.play_at(0), 0),
        ("previous", |s| s.previous(), 0),
    ];
    for (what, make, row) in moves {
        let opener = TestOpener::default()
            .with("a", level(48_000, 0.1))
            .with("b", level(48_000, 0.2));
        let (mut session, mut renderer) = PlaybackSession::new(opener, config(false));
        session.play(vec![track("a"), track("b")], 1);
        run(&mut session, &mut renderer, 47_520, 48);
        unheard(&mut renderer, 960);
        make(&mut session);
        let out = left(&run(&mut session, &mut renderer, 24_000, 48));
        assert_eq!(out[23_999], 0.1 * (row + 1) as f32, "{what}");
        let (playing, index, _) = shown(&session);
        assert_eq!((playing, index), (true, row), "{what}");
    }
}

/// The song ends while its pause still fades: a move made then stays silent, and a press of Play
/// is not lost.
#[test]
fn a_song_that_ends_under_a_pause_stays_paused_until_play() {
    for seek in [true, false] {
        let opener = TestOpener::default().with("a", level(48_000, 0.1));
        let (mut session, mut renderer) = PlaybackSession::new(opener, config(false));
        session.play(vec![track("a")], 0);
        run(&mut session, &mut renderer, 47_520, 48);
        session.pause();
        unheard(&mut renderer, 960);
        if seek {
            session.seek_to(100);
            let out = left(&run(&mut session, &mut renderer, 4_800, 48));
            assert!(out.iter().all(|s| *s == 0.0), "sounds while paused");
            assert!(!session.is_playing());
        }
        session.resume();
        let out = left(&run(&mut session, &mut renderer, 24_000, 48));
        assert_eq!(out[23_999], 0.1, "seek {seek}");
        assert!(session.is_playing(), "seek {seek}");
    }
}

/// The song ends while the one after it is being opened again.
#[test]
fn a_slow_file_behind_a_song_that_ends_still_follows_it() {
    let device = Arc::new(std::sync::Mutex::new(None));
    let opener = SlowOpener {
        inner: TestOpener::default()
            .with("a", level(4_800, 0.1))
            .with("b", level(48_000, 0.2))
            .with("c", level(48_000, 0.3)),
        device: device.clone(),
        heard: Default::default(),
    };
    let (mut session, renderer) = PlaybackSession::new(opener, config(false));
    session.play(vec![track("a"), track("b"), track("c")], 0);
    *device.lock().unwrap() = Some(renderer);
    // Opening takes 200 blocks of 48 frames: a ends meanwhile.
    session.edit_queue(vec![track("a"), track("c")], 0);
    let mut last = 0.0;
    for _ in 0..300 {
        session.poll();
        let mut block = [0f32; 96];
        device.lock().unwrap().as_mut().unwrap().render(&mut block);
        last = block[94];
    }
    assert!(last == 0.3, "{last}");
    let now = session.now_playing_without_queue();
    assert_eq!((now.is_playing, now.queue_index), (true, 1));
}

#[test]
fn a_move_onto_files_that_will_not_open_leaves_the_song_playing() {
    let opener = TestOpener::default()
        .with("x", broken())
        .with("a", level(480_000, 0.1))
        .with("y", broken());
    let (mut session, mut renderer) = PlaybackSession::new(opener, config(false));
    session.play(vec![track("x"), track("a"), track("y")], 1);
    run(&mut session, &mut renderer, 48_000, 48);
    session.skip_next();
    session.previous();
    session.play_at(2);
    let out = left(&run(&mut session, &mut renderer, 24_000, 48));
    assert!(out.iter().all(|s| *s == 0.1), "the song was cut");
    assert_eq!(shown(&session), (true, 1, Some("a".into())));
    assert_eq!(session.position_ms(), 1_500);
    // Paused, it stays paused, at its place.
    session.pause();
    run(&mut session, &mut renderer, 24_000, 48);
    let at = session.position_ms();
    session.play_at(2);
    run(&mut session, &mut renderer, 4_800, 48);
    assert_eq!(shown(&session), (false, 1, Some("a".into())));
    assert_eq!(session.position_ms(), at);
}

#[test]
fn previous_passes_over_a_broken_row_backwards() {
    let opener = TestOpener::default()
        .with("a", level(480_000, 0.1))
        .with("x", broken())
        .with("c", level(480_000, 0.3));
    let (mut session, mut renderer) = PlaybackSession::new(opener, config(false));
    session.play(vec![track("a"), track("x"), track("c")], 2);
    run(&mut session, &mut renderer, 4_800, 48);
    session.previous();
    let out = left(&run(&mut session, &mut renderer, 24_000, 48));
    assert_eq!(out[23_999], 0.1);
    assert_eq!(shown(&session), (true, 0, Some("a".into())));
}

/// A queue whose drive is not there: its place waits, and plays once the drive is back.
#[test]
fn a_place_whose_files_are_not_there_is_kept() {
    let opener = TestOpener::default();
    let (mut session, mut renderer) = PlaybackSession::new(opener, config(false));
    session.load_paused(vec![track("a"), track("b"), track("c")], 1, 700);
    session.resume();
    run(&mut session, &mut renderer, 480, 48);
    assert_eq!(shown(&session), (false, 1, Some("b".into())));
    assert_eq!(session.position_ms(), 700);
    for (id, value) in [("a", 0.1), ("b", 0.2), ("c", 0.3)] {
        let specs = &mut session.opener_mut().specs;
        specs.insert(id.into(), level(480_000, value));
    }
    session.resume();
    let out = left(&run(&mut session, &mut renderer, 48_000, 48));
    assert_eq!(out[47_999], 0.2);
    assert_eq!(session.position_ms(), 1_700);
}

#[test]
fn a_start_made_at_rest_keeps_its_cause_until_it_sounds() {
    for parked in [false, true] {
        let opener = TestOpener::default()
            .with("a", level(480_000, 0.1))
            .with("b", level(480_000, 0.2));
        let (mut session, mut renderer) = PlaybackSession::new(opener, config(false));
        session.play(vec![track("a"), track("b")], 0);
        run(&mut session, &mut renderer, 4_800, 48);
        session.pause();
        run(&mut session, &mut renderer, 24_000, 48);
        if parked {
            session.park();
        }
        session.ledger_mut().queued_by_hand(TrackId("b".into()));
        assert!(session.skip_next());
        assert_eq!(cause(&session).unwrap().0, "a", "nothing began yet");
        session.unpark();
        session.resume();
        run(&mut session, &mut renderer, 24_000, 48);
        assert_eq!(
            cause(&session),
            Some(("b".into(), Some(StartCause::SkipNext), 2)),
            "parked {parked}"
        );
        assert!(!session.ledger().is_queued_by_hand(&TrackId("b".into())));
        // A pause within it is no new start.
        session.pause();
        run(&mut session, &mut renderer, 24_000, 48);
        session.resume();
        run(&mut session, &mut renderer, 24_000, 48);
        assert_eq!(cause(&session).unwrap().2, 2);
    }
}

/// A start and a seek at once ("continue" at a moment of the song) are one start.
#[test]
fn a_seek_made_before_a_start_is_heard_keeps_its_cause() {
    let opener = TestOpener::default().with("a", level(480_000, 0.1));
    let (mut session, mut renderer) = PlaybackSession::new(opener, config(false));
    session.play(vec![track("a")], 0);
    session.seek_to(5_000);
    run(&mut session, &mut renderer, 24_000, 48);
    assert_eq!(
        cause(&session),
        Some(("a".into(), Some(StartCause::UserPick), 1))
    );
    session.seek_to(1_000);
    run(&mut session, &mut renderer, 24_000, 48);
    assert_eq!(cause(&session).unwrap().2, 1);
}

#[test]
fn a_gain_that_comes_during_a_change_by_hand_is_taken() {
    let opener = TestOpener::default()
        .with("a", level(480_000, 0.1))
        .with("b", level(480_000, 0.5));
    let (mut session, mut renderer) = PlaybackSession::new(opener, config(false));
    session.play(vec![track("a"), track("b")], 0);
    run(&mut session, &mut renderer, 4_800, 48);
    assert!(session.skip_next());
    run(&mut session, &mut renderer, 480, 48);
    session.set_track_volumes(HashMap::from([(TrackId("b".into()), 0.5)]));
    let out = left(&run(&mut session, &mut renderer, 48_000, 48));
    assert_eq!(out[47_999], 0.25);
}

/// The row that played in the queue before is no row of the new one.
#[test]
fn a_new_queue_whose_first_file_is_broken_plays_the_next() {
    let opener = TestOpener::default()
        .with("a", level(480_000, 0.1))
        .with("b", level(480_000, 0.2))
        .with("x", broken())
        .with("c", level(480_000, 0.3));
    let (mut session, mut renderer) = PlaybackSession::new(opener, config(false));
    session.play(vec![track("a"), track("b")], 1);
    run(&mut session, &mut renderer, 24_000, 48);
    session.play(vec![track("x"), track("c")], 0);
    let out = left(&run(&mut session, &mut renderer, 24_000, 48));
    assert_eq!(shown(&session), (true, 1, Some("c".into())));
    assert_eq!(out[23_999], 0.3);
}

/// The last song runs out at any moment of its pause's fade; a row picked before that is known
/// here plays.
#[test]
fn a_row_picked_as_the_song_ends_under_its_pause_plays() {
    for left_ms in 1..=TRANSPORT_FADE_OUT_MS + 2 {
        let opener = TestOpener::default()
            .with("a", level(48_000, 0.1))
            .with("b", level(480_000, 0.2));
        let (mut session, mut renderer) = PlaybackSession::new(opener, config(false));
        session.play(vec![track("b"), track("a")], 1);
        run(
            &mut session,
            &mut renderer,
            48_000 - left_ms as usize * 48,
            48,
        );
        session.pause();
        unheard(&mut renderer, 9_600);
        session.play_at(0);
        let out = left(&run(&mut session, &mut renderer, 24_000, 48));
        assert!(session.is_playing(), "{left_ms} ms before its end");
        assert_eq!(out[23_999], 0.2, "{left_ms} ms before its end");
    }
}

/// Nothing opens behind the row the queue ended on: Play starts from the top, and rests again
/// when nothing opens there either.
#[test]
fn play_after_the_end_goes_back_to_the_top_past_files_that_will_not_open() {
    for repeat in [RepeatMode::Off, RepeatMode::All] {
        let opener = TestOpener::default()
            .with("x", broken())
            .with("a", level(4_800, 0.1))
            .with("y", broken());
        let (mut session, mut renderer) = PlaybackSession::new(opener, config(false));
        session.set_repeat_mode(repeat);
        session.play(vec![track("x"), track("a"), track("y")], 0);
        if repeat == RepeatMode::All {
            // The one that opens goes round alone, until the listener wants no more of it.
            run(&mut session, &mut renderer, 24_000, 48);
            assert_eq!(shown(&session), (true, 1, Some("a".into())));
            session.set_repeat_mode(RepeatMode::Off);
            run(&mut session, &mut renderer, 9_600, 48);
            session.set_repeat_mode(RepeatMode::All);
            assert_eq!(shown(&session), (false, 1, Some("a".into())));
        } else {
            for _ in 0..2 {
                run(&mut session, &mut renderer, 9_600, 48);
                assert_eq!(shown(&session), (false, 1, Some("a".into())));
                session.resume();
                let out = left(&run(&mut session, &mut renderer, 2_400, 48));
                assert_eq!(shown(&session), (true, 1, Some("a".into())));
                assert_eq!(out[2_399], 0.1);
            }
            run(&mut session, &mut renderer, 9_600, 48);
        }
        *session.opener_mut() = TestOpener::default().with("a", broken());
        session.take_failures();
        session.resume();
        assert_eq!(shown(&session), (false, 1, Some("a".into())), "{repeat:?}");
        let failed = session.take_failures().len();
        assert!((1..=6).contains(&failed), "{failed} tries");
    }
}

/// Opens the track to follow when the test says, as another thread does.
#[derive(Default)]
struct Elsewhere {
    inner: TestOpener,
    asked: Vec<(u64, String)>,
    done: VecDeque<(u64, String)>,
}

impl Elsewhere {
    fn with(songs: &[(&str, Spec)]) -> Elsewhere {
        let with = |o: TestOpener, (id, spec): &(&str, Spec)| o.with(id, *spec);
        Elsewhere {
            inner: songs.iter().fold(TestOpener::default(), with),
            ..Elsewhere::default()
        }
    }

    /// The `n`th file asked for is open now.
    fn finish(&mut self, n: usize) {
        self.done.push_back(self.asked[n].clone());
    }

    fn asked(&self) -> Vec<&str> {
        self.asked.iter().map(|(_, id)| id.as_str()).collect()
    }
}

impl SourceOpener for Elsewhere {
    fn open(&mut self, track: &TrackDescriptor, start_ms: i64) -> lj_core::Result<OpenedSource> {
        self.inner.open(track, start_ms)
    }
    fn open_ahead(
        &mut self,
        request: u64,
        track: &TrackDescriptor,
        _after: Option<u64>,
    ) -> Option<lj_core::Result<OpenedSource>> {
        self.asked.push((request, track.id.0.clone()));
        None
    }
    fn opened_ahead(&mut self) -> Option<(u64, lj_core::Result<OpenedSource>)> {
        let (request, id) = self.done.pop_front()?;
        Some((request, self.inner.open(&track(&id), 0)))
    }
}

fn row(ids: &[&str]) -> Vec<TrackDescriptor> {
    ids.iter().map(|id| track(id)).collect()
}

#[test]
fn a_file_no_longer_wanted_is_dropped_when_it_opens() {
    let opener = Elsewhere::with(&[
        ("a", level(48_000, 0.1)),
        ("b", level(48_000, 0.2)),
        ("c", level(48_000, 0.3)),
    ]);
    let (mut session, mut renderer) = PlaybackSession::new(opener, config(false));
    session.play(row(&["a", "b", "c"]), 0);
    session.edit_queue(row(&["a", "c", "b"]), 0);
    // Changes that leave c the next song do not ask for it again.
    session.edit_queue(row(&["a", "c"]), 0);
    session.set_repeat_mode(RepeatMode::All);
    assert_eq!(session.opener_mut().asked(), ["b", "c"]);
    // The later one opens first.
    session.opener_mut().finish(1);
    session.opener_mut().finish(0);
    let out = left(&run(&mut session, &mut renderer, 72_000, 48));
    assert!(out[..48_000].iter().all(|s| *s == 0.1));
    assert!(out[48_000..].iter().all(|s| *s == 0.3), "c, with no gap");
    assert_eq!(shown(&session), (true, 1, Some("c".into())));
    // Written anew, it is.
    let before = session.opener_mut().asked.len();
    session.reread(|t| t.id.0 == "a");
    session.reread(|t| t.id.0 == "b");
    assert_eq!(session.opener_mut().asked.len(), before + 1);
}

/// The song ends while the next is being opened: it is waited for, whatever comes of it.
#[test]
fn a_song_that_opens_late_or_not_at_all() {
    for (opens, then) in [(true, 0.2), (false, 0.0)] {
        let b = if opens { level(48_000, 0.2) } else { broken() };
        let opener = Elsewhere::with(&[("a", level(4_800, 0.1)), ("b", b)]);
        let (mut session, mut renderer) = PlaybackSession::new(opener, config(false));
        session.play(row(&["a", "b"]), 0);
        run(&mut session, &mut renderer, 9_600, 48);
        assert_eq!(shown(&session), (true, 0, Some("a".into())));
        assert_eq!(session.position_ms(), 100);
        session.opener_mut().finish(0);
        let out = left(&run(&mut session, &mut renderer, 4_800, 48));
        assert_eq!(out[4_799], then);
        let row = i32::from(opens);
        assert_eq!((shown(&session).0, shown(&session).1), (opens, row));
        assert_eq!(session.take_failures().len(), usize::from(!opens));
    }
}

#[test]
fn a_song_taken_out_does_not_begin_while_the_one_after_it_opens() {
    let opener = Elsewhere::with(&[
        ("a", level(4_800, 0.1)),
        ("b", level(48_000, 0.2)),
        ("c", level(48_000, 0.3)),
    ]);
    let (mut session, mut renderer) = PlaybackSession::new(opener, config(false));
    session.play(row(&["a", "b", "c"]), 0);
    session.opener_mut().finish(0);
    run(&mut session, &mut renderer, 480, 48);
    session.edit_queue(row(&["a", "c"]), 0);
    let out = left(&run(&mut session, &mut renderer, 9_600, 48));
    assert!(!out.contains(&0.2), "b began");
    session.opener_mut().finish(1);
    let out = left(&run(&mut session, &mut renderer, 480, 48));
    assert_eq!(out[479], 0.3);
}

/// Files that fail one after another are told of together.
#[test]
fn a_row_of_broken_files_is_told_of_at_once() {
    let opener = Elsewhere::with(&[
        ("a", level(48_000, 0.1)),
        ("x", broken()),
        ("y", broken()),
        ("b", level(48_000, 0.2)),
    ]);
    let (mut session, mut renderer) = PlaybackSession::new(opener, config(false));
    session.play(row(&["a", "x", "y", "b"]), 0);
    for (n, told) in [(0, 0), (1, 0), (2, 2)] {
        session.opener_mut().finish(n);
        run(&mut session, &mut renderer, 480, 48);
        assert_eq!(session.take_failures().len(), told, "file {n}");
    }
    assert_eq!(session.opener_mut().asked(), ["x", "y", "b"]);
}

/// A drive that was away and is back: its songs play one after another again, not one per press.
#[test]
fn songs_that_were_away_follow_one_another_once_they_are_back() {
    let opener = TestOpener::default().with("a", level(4_800, 0.1));
    let (mut session, mut renderer) = PlaybackSession::new(opener, config(false));
    session.play(row(&["a", "b", "c"]), 0);
    run(&mut session, &mut renderer, 9_600, 48);
    assert_eq!(shown(&session), (false, 0, Some("a".into())));
    let specs = &mut session.opener_mut().specs;
    specs.insert("b".into(), level(4_800, 0.2));
    specs.insert("c".into(), level(48_000, 0.3));
    session.resume();
    let out = left(&run(&mut session, &mut renderer, 9_600, 48));
    assert_eq!(shown(&session), (true, 2, Some("c".into())));
    assert_eq!(out[9_599], 0.3);
}

/// Ten seconds at one level; once its file was written anew, what an open decoder reads of it is
/// noise.
struct Rewritten {
    level: f32,
    left: u64,
    written: Arc<AtomicBool>,
}

const REWRITTEN_MS: u64 = 10_000;

impl lj_core::Decoder for Rewritten {
    fn format(&self) -> PcmFormat {
        config(false).format
    }
    fn duration_ms(&self) -> Option<u64> {
        Some(REWRITTEN_MS)
    }
    fn read(&mut self, out: &mut Vec<f32>) -> lj_core::Result<usize> {
        let frames = self.left.min(1_152);
        self.left -= frames;
        let noise = self.written.load(Ordering::SeqCst);
        out.clear();
        out.resize(frames as usize * 2, if noise { -0.9 } else { self.level });
        Ok(frames as usize)
    }
    fn seek(&mut self, ms: u64) -> lj_core::Result<u64> {
        self.left = REWRITTEN_MS.saturating_sub(ms) * 48;
        Ok(ms)
    }
}

/// The songs a (0.4), whose file is written anew once the flag says so, and b (0.2).
struct Rewriting(Arc<AtomicBool>);

impl DecoderFactory for Rewriting {
    fn open(&self, path: &Path) -> lj_core::Result<Box<dyn lj_core::Decoder>> {
        let (level, written) = if path == Path::new("a") {
            (0.4, self.0.clone())
        } else {
            (0.2, Arc::default())
        };
        Ok(Box::new(Rewritten {
            level,
            left: REWRITTEN_MS * 48,
            written,
        }))
    }
}

/// Tags are saved into the song that is leaving under a crossfade, in the queue or out of it by
/// now: it falls silent, and the song that came in plays on.
#[test]
fn a_song_written_anew_as_it_fades_out_makes_no_noise() {
    for in_queue in [true, false] {
        let written = Arc::new(AtomicBool::new(false));
        let opener = DecoderOpener {
            factory: Rewriting(written.clone()),
            format: config(false).format,
            ring_frames: 4_096,
        };
        let (mut session, mut renderer) = PlaybackSession::new(opener, config(false));
        session.set_crossfade_seconds(3);
        let mut songs = row(&["a", "b"]);
        for song in &mut songs {
            song.audio_uri = Some(song.id.0.clone());
        }
        session.play(songs.clone(), 0);
        run(&mut session, &mut renderer, 360_000, 480);
        assert_eq!(shown(&session).1, 1, "half a second into the crossfade");
        if !in_queue {
            session.edit_queue(songs[1..].to_vec(), 0);
        }
        written.store(true, Ordering::SeqCst);
        session.reread(|t| t.audio_uri.as_deref() == Some("a"));
        let out = left(&run(&mut session, &mut renderer, 240_000, 480));
        assert!(out.iter().all(|s| *s >= 0.0), "noise, in queue {in_queue}");
        assert_eq!(out[239_999], 0.2, "in queue {in_queue}");
        assert_eq!(session.position_ms(), 5_500, "in queue {in_queue}");
    }
}

/// Songs of ten seconds whose files break off: each gives so many frames from where it is opened,
/// then an error. One not listed will not open.
struct BreakingOff(HashMap<String, u64>);

struct BreaksOff {
    left: u64,
    /// It ends there instead, as a whole file does.
    ends: bool,
}

impl lj_core::Decoder for BreaksOff {
    fn format(&self) -> PcmFormat {
        config(false).format
    }
    fn duration_ms(&self) -> Option<u64> {
        Some(10_000)
    }
    fn read(&mut self, out: &mut Vec<f32>) -> lj_core::Result<usize> {
        if self.left == 0 && self.ends {
            return Ok(0);
        }
        if self.left == 0 {
            return Err(lj_core::Error::Decode("broken frame".into()));
        }
        let frames = self.left.min(480);
        self.left -= frames;
        out.clear();
        out.resize(frames as usize * 2, 0.4);
        Ok(frames as usize)
    }
    fn seek(&mut self, ms: u64) -> lj_core::Result<u64> {
        Ok(ms)
    }
}

impl DecoderFactory for BreakingOff {
    fn open(&self, path: &Path) -> lj_core::Result<Box<dyn lj_core::Decoder>> {
        let left = self.0.get(&*path.to_string_lossy()).copied();
        let left = left.ok_or_else(|| lj_core::Error::Decode("no such file".into()))?;
        let ends = path.to_string_lossy().starts_with("whole");
        Ok(Box::new(BreaksOff { left, ends }))
    }
}

/// Every id of `ids` in a queue; `files` say which of them open, and how many frames each gives.
fn breaking_off(
    ids: &[&str],
    files: &[(&str, u64)],
) -> (
    PlaybackSession<DecoderOpener<BreakingOff>>,
    SessionRenderer,
    Vec<TrackDescriptor>,
) {
    let opener = DecoderOpener {
        factory: BreakingOff(files.iter().map(|(id, n)| (id.to_string(), *n)).collect()),
        format: config(false).format,
        ring_frames: 4_096,
    };
    let mut songs = row(ids);
    for song in &mut songs {
        song.audio_uri = Some(song.id.0.clone());
    }
    let (session, renderer) = PlaybackSession::new(opener, config(false));
    (session, renderer, songs)
}

/// The files break one after another and nothing plays any more: playback rests where the first
/// one broke, within the same listen, whether the queue repeats or fades, and stays there when Play
/// finds the files gone.
#[test]
fn files_that_break_in_a_row_lead_back_to_where_it_began() {
    for repeat in [RepeatMode::Off, RepeatMode::All] {
        for crossfade in [0, 3] {
            let (mut session, mut renderer, songs) =
                breaking_off(&["a", "b", "c", "d"], &[("a", 48_000), ("b", 4_800)]);
            session.set_repeat_mode(repeat);
            session.set_crossfade_seconds(crossfade);
            session.play(songs, 0);
            run(&mut session, &mut renderer, 45_600, 48);
            // The drive goes: what is open plays out, nothing opens again.
            session.opener_mut().factory.0.clear();
            // The renderer goes on to b with nobody told: a is not at its end for that.
            session.feed();
            unheard(&mut renderer, 2_880);
            session.feed();
            let at = session.position_ms();
            assert_eq!(at, 950, "{repeat:?} {crossfade}");
            run(&mut session, &mut renderer, 48, 48);
            assert_eq!(shown(&session), (true, 1, Some("b".into())));

            run(&mut session, &mut renderer, 9_600, 48);
            assert_eq!(shown(&session), (false, 0, Some("a".into())), "{repeat:?}");
            let place = session.place().unwrap();
            assert_eq!(
                (place.position_ms, place.over, place.begun),
                (at, false, true)
            );
            assert_eq!(place.duration_ms, Some(10_000));
            assert!(session.stopped_within());
            assert_eq!(cause(&session), Some(("a".into(), None, 1)));

            session.resume();
            run(&mut session, &mut renderer, 480, 48);
            assert_eq!(shown(&session), (false, 0, Some("a".into())), "{repeat:?}");
            assert_eq!(session.place(), Some(place));

            // The drive is back.
            session.opener_mut().factory.0.insert("a".into(), 48_000);
            session.resume();
            run(&mut session, &mut renderer, 4_800, 48);
            assert_eq!(shown(&session), (true, 0, Some("a".into())), "{repeat:?}");
            assert_eq!(session.position_ms(), at + 100);
            assert_eq!(cause(&session), Some(("a".into(), None, 1)));
        }
    }
}

/// The place moves with its row, and is forgotten with it.
#[test]
fn the_place_of_a_broken_file_follows_the_edits_of_the_queue() {
    for (edited, playing, ends) in [
        (vec!["c", "a", "b"], 2, ("a", 1)),
        (vec!["b", "c"], 0, ("b", 0)),
    ] {
        let (mut session, mut renderer, songs) =
            breaking_off(&["a", "b", "c"], &[("a", 9_600), ("b", 9_600)]);
        session.play(songs.clone(), 0);
        run(&mut session, &mut renderer, 12_000, 48);
        assert_eq!(shown(&session), (true, 1, Some("b".into())));
        let song = |id: &&str| songs.iter().find(|s| s.id.0 == **id).unwrap().clone();
        session.edit_queue(edited.iter().map(song).collect(), playing);
        run(&mut session, &mut renderer, 14_400, 48);
        let (id, row) = ends;
        assert_eq!(shown(&session), (false, row, Some(id.into())));
        let at = session.position_ms();
        assert!((190..=200).contains(&at), "{at}");
    }
}

/// A song that breaks after another has been heard for long is a trouble of its own.
#[test]
fn a_song_heard_for_long_after_a_broken_one_keeps_its_own_place() {
    let (mut session, mut renderer, songs) =
        breaking_off(&["a", "b"], &[("a", 4_800), ("b", 48_000 * 31)]);
    session.play(songs, 0);
    run(&mut session, &mut renderer, 48_000 * 32, 480);
    assert_eq!(shown(&session), (false, 1, Some("b".into())));
    assert_eq!(cause(&session).map(|c| c.2), Some(2));
}

/// Files that open and give nothing do not go round and round in silence.
#[test]
fn a_repeated_file_that_gives_nothing_stops() {
    for repeat in [RepeatMode::One, RepeatMode::All] {
        let (mut session, mut renderer, songs) = breaking_off(&["a", "b"], &[("a", 0), ("b", 0)]);
        session.set_repeat_mode(repeat);
        session.play(songs, 0);
        run(&mut session, &mut renderer, 4_800, 48);
        assert_eq!(shown(&session), (false, 0, Some("a".into())), "{repeat:?}");
        assert_eq!(session.position_ms(), 0);
    }
}

/// Nor do files of no length at all, which end with no error; among others they are passed over.
#[test]
fn a_repeated_file_of_no_length_stops_and_songs_beside_it_play_on() {
    for repeat in [RepeatMode::One, RepeatMode::All] {
        let files = [("whole-a", 0), ("whole-b", 0)];
        let (mut session, mut renderer, songs) = breaking_off(&["whole-a", "whole-b"], &files);
        session.set_repeat_mode(repeat);
        session.play(songs, 0);
        run(&mut session, &mut renderer, 9_600, 48);
        assert!(!session.is_playing(), "{repeat:?}");
    }
    // Nor does one that is not there at all end the round of the song beside it.
    for files in [
        &[("whole-a", 0), ("whole-b", 4_800)][..],
        &[("whole-b", 4_800)],
    ] {
        let (mut session, mut renderer, songs) = breaking_off(&["whole-a", "whole-b"], files);
        session.set_repeat_mode(RepeatMode::All);
        session.play(songs, 0);
        let out = left(&run(&mut session, &mut renderer, 48_000, 48));
        assert_eq!(shown(&session), (true, 1, Some("whole-b".into())));
        assert!(out.iter().filter(|s| **s == 0.4).count() > 40_000);
    }
}

/// A song that would not open is tried again when the queue comes round to it: its drive is back.
#[test]
fn repeat_all_tries_a_song_that_was_away_again_in_the_next_round() {
    let opener = TestOpener::default().with("a", level(4_800, 0.1));
    let (mut session, mut renderer) = PlaybackSession::new(opener, config(false));
    session.set_repeat_mode(RepeatMode::All);
    session.play(row(&["a", "b", "c"]), 0);
    run(&mut session, &mut renderer, 9_600, 48);
    assert_eq!(shown(&session).2, Some("a".into()));
    for id in ["b", "c"] {
        session
            .opener_mut()
            .specs
            .insert(id.into(), level(4_800, 0.2));
    }
    let out = left(&run(&mut session, &mut renderer, 48_000, 48));
    let heard = |level: f32| out.iter().filter(|s| **s == level).count();
    assert!(heard(0.1) > 9_600, "{} of a", heard(0.1));
    assert!(heard(0.2) > 24_000, "{} of b and c", heard(0.2));
}

/// The song playing is not faded out for a file that opens and gives nothing.
#[test]
fn a_song_does_not_fade_out_under_a_file_that_gives_nothing() {
    for next in ["x", "whole-x"] {
        let files = [("whole-a", 480_000), (next, 0), ("whole-b", 480_000)];
        let (mut session, mut renderer, songs) =
            breaking_off(&["whole-a", next, "whole-b"], &files);
        session.set_crossfade_seconds(3);
        session.play(songs, 0);
        let out = left(&run(&mut session, &mut renderer, 480_000, 480));
        assert_eq!(shown(&session), (true, 2, Some("whole-b".into())), "{next}");
        assert!(out[1_000..].iter().all(|s| *s > 0.3), "{next}");
    }
}
