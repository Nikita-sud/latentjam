// Copyright (c) 2026 LatentJam Project
// SPDX-License-Identifier: Apache-2.0

//! A track's lyrics as the phone reads them (TrackLyrics.android.kt), the lines lit at a
//! position (LyricsFollowing.kt's `LyricsTimeline`) and how the list follows them
//! (`followLyrics`, NowPlayingScreen.kt's `SyncedLyricsBody`).
//!
//! The desktop reads every folder the way Android 9 and older do, with no folder to grant: a
//! `.lrc` beside the song is opened directly. The phone's "Folders with .lrc files" exist only
//! where the system hides such files (`lyricsFoldersNeedGrants`, LyricsFolders.kt:25), and they
//! only grant access to the songs' own folders; there is nothing of that kind to choose here.
//!
//! The list follows without a clock of its own: it moves when the line being sung changes (a
//! report of the player, which the window gets anyway for that change), when lyrics arrive, the
//! panel opens or the window changes size. A scroll by hand holds it for four seconds, and at the
//! end of the hold it comes back to the line being sung, new or not, as the phone does: one timer
//! for the hold's end, armed only while a hand holds the list.
//!
//! The list travels to the line as the phone's `animateScrollToItem` does, in a [`Glide`]: the
//! window's frames come only while one is under way, and a hand on the list stops it at once.

use std::io::Read;
use std::ops::Range;
use std::path::Path;

use iced::advanced::widget::operation::{self, Operation, Outcome};
use iced::advanced::widget::Id;
use iced::{Rectangle, Vector};
use lj_library::text_unicode::{normalize_unicode, UnicodeForm};
use lj_tags::sidecar_lyrics::{self, MAX_BYTES};
use lj_tags::{LyricLine, Lyrics};

/// Lines light up slightly before they are sung (LyricsFollowing.kt:79 `LYRICS_LEAD_MS`).
pub const LEAD_MS: i64 = 150;
/// A scroll by hand holds the following this long (LyricsFollowing.kt:80 `LYRICS_SCROLL_HOLD`).
pub const HOLD_MS: i64 = 4_000;
/// The line being sung sits this far down the list (NowPlayingScreen.kt
/// `LYRICS_ACTIVE_LINE_FRACTION`).
pub const ACTIVE_LINE_FRACTION: f32 = 0.35;
/// Room under the last line, so it too can come up to its place (the phone's 160 dp bottom
/// padding of the lyrics list).
pub const END_ROOM: f32 = 160.0;
/// The first lit line's id, which the list is scrolled to.
pub const LYRICS_NOW: &str = "lyrics-now";

/// The song's lyrics: embedded in its file, and a `.lrc` beside it chosen over them by
/// `SidecarLyrics.choose`. `Err` when the file itself cannot be read (the search reads it again
/// next time); a sidecar problem of any kind leaves the embedded lyrics in charge.
#[allow(clippy::result_unit_err)]
pub fn read(path: &Path) -> Result<Option<Lyrics>, ()> {
    let source = lj_tags::FileSource::open(path).map_err(|_| ())?;
    let embedded = lj_tags::read_lyrics(&source).map_err(|_| ())?;
    drop(source);
    Ok(sidecar_lyrics::choose(embedded, read_sidecar(path)))
}

/// What the lyrics panel shows: as [`read`], lyrics without a word in them being none
/// (NowPlayingScreen.kt:410).
#[allow(clippy::result_unit_err)]
pub fn read_for_panel(path: &Path) -> Result<Option<Lyrics>, ()> {
    let has_words = |l: &Lyrics| (l.lines.iter()).any(|x| !lj_tags::kt::is_blank(&x.text));
    Ok(read(path)?.filter(has_words))
}

/// [`read_for_panel`], a file that cannot be read having none.
pub fn for_panel(path: &Path) -> Option<Lyrics> {
    read_for_panel(path).ok().flatten()
}

/// macOS does not tell the two forms of a name apart: the song's own finds the file in either.
const EVERY_FORM: bool = !cfg!(target_os = "macos");

/// The names a `.lrc` beside the song `audio_file_name` may have (`SidecarLyrics.candidateNames`).
/// With `every_form` a name with marked letters is also looked for with its marks written the other
/// way, "é" as one character or as "e" and a mark: a song copied from a Mac and a `.lrc` saved
/// elsewhere differ in that, and Linux and Windows compare names character by character. The song's
/// own spelling comes first, and a name without such letters keeps its two candidates.
fn sidecar_names(audio_file_name: &str, every_form: bool) -> Vec<String> {
    let mut spellings = vec![audio_file_name.to_owned()];
    // Below U+00C0 no character is a mark, and none has another form.
    if every_form && audio_file_name.chars().any(|c| c >= '\u{C0}') {
        for form in [UnicodeForm::Nfc, UnicodeForm::Nfd] {
            let other = normalize_unicode(audio_file_name, form);
            if !spellings.contains(&other) {
                spellings.push(other);
            }
        }
    }
    (spellings.iter())
        .flat_map(|name| sidecar_lyrics::candidate_names(name))
        .collect()
}

/// Where a `.lrc` beside `audio` may be.
fn sidecar_paths(audio: &Path) -> Vec<std::path::PathBuf> {
    let (Some(dir), Some(name)) = (audio.parent(), audio.file_name()) else {
        return Vec::new();
    };
    match name.to_str() {
        Some(name) => (sidecar_names(name, EVERY_FORM).iter())
            .map(|n| dir.join(n))
            .collect(),
        // A name that is no Unicode has one spelling.
        None => ["lrc", "LRC"].map(|e| audio.with_extension(e)).to_vec(),
    }
}

/// The first `.lrc` beside `audio` that decodes, in the order of `candidateNames`
/// (TrackLyrics.android.kt:96 `readSiblingFile`): a candidate that is not a file, is larger than
/// [`MAX_BYTES`], cannot be read or decoded is passed over for the next.
pub fn read_sidecar(audio: &Path) -> Option<Lyrics> {
    sidecar_paths(audio).into_iter().find_map(|path| {
        let meta = std::fs::metadata(&path).ok()?;
        if !meta.is_file() || meta.len() > MAX_BYTES as u64 {
            return None;
        }
        sidecar_lyrics::decode(&read_at_most(&path, MAX_BYTES + 1).ok()?)
    })
}

/// One byte past the cap at most, so a file that grew past it is declined without reading it
/// all (TrackLyrics.android.kt:273 `decodeCapped`).
fn read_at_most(path: &Path, limit: usize) -> std::io::Result<Vec<u8>> {
    let mut out = Vec::new();
    std::fs::File::open(path)?
        .take(limit as u64)
        .read_to_end(&mut out)?;
    Ok(out)
}

/// Each present `.lrc` candidate's name, size and modification time beside `audio`; "" when
/// there is none (LyricsFolderDocuments.kt:97 `siblingFingerprint`). Two looks at the disk per song,
/// four for a name with marked letters.
pub fn sidecar_fingerprint(audio: &Path) -> String {
    sidecar_paths(audio)
        .into_iter()
        .filter_map(|path| {
            let m = std::fs::metadata(&path).ok()?;
            let n = path.file_name()?.to_string_lossy();
            if !m.is_file() {
                return None;
            }
            let at = m
                .modified()
                .ok()
                .and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok())
                .map_or(0, |d| d.as_millis() as i64);
            Some(format!("{n}:{}:{at}", m.len()))
        })
        .collect::<Vec<_>>()
        .join("|")
}

/// The timed lines of some lyrics, in the order they are sung (LyricsFollowing.kt:15).
pub struct Timeline<'a> {
    lines: &'a [LyricLine],
    /// (time, line) sorted by time; lines of one time keep their order.
    timed: Vec<(i64, usize)>,
}

impl<'a> Timeline<'a> {
    pub fn new(lines: &'a [LyricLine]) -> Timeline<'a> {
        let mut timed: Vec<(i64, usize)> = lines
            .iter()
            .enumerate()
            .filter_map(|(i, l)| l.time_ms.map(|t| (t, i)))
            .collect();
        timed.sort_by_key(|&(t, _)| t);
        Timeline { lines, timed }
    }

    /// The line sung at `position_ms` (lit [`LEAD_MS`] early), or `None` before the first cue.
    pub fn active_at(&self, position_ms: i64) -> Option<usize> {
        let cue = position_ms.max(0).saturating_add(LEAD_MS);
        let n = self.timed.partition_point(|&(t, _)| t <= cue);
        n.checked_sub(1).map(|i| self.timed[i].1)
    }

    /// The rows lit at `position_ms`: the active line with every line of its own time next to
    /// it, and one unstamped line right under them (a translation); several unstamped lines in
    /// a row are not one and stay unlit (LyricsFollowing.kt:39 `litAt`). Empty before the first
    /// cue.
    pub fn lit_at(&self, position_ms: i64) -> Range<usize> {
        let Some(active) = self.active_at(position_ms) else {
            return 0..0;
        };
        let Some(time) = self.lines[active].time_ms else {
            return 0..0;
        };
        let mut first = active;
        while first > 0 && self.lines[first - 1].time_ms == Some(time) {
            first -= 1;
        }
        let mut last = active;
        while last + 1 < self.lines.len() && self.lines[last + 1].time_ms == Some(time) {
            last += 1;
        }
        let unstamped = |i: usize| {
            self.lines
                .get(i)
                .is_some_and(|l| l.time_ms.is_none() && !lj_tags::kt::is_blank(&l.text))
        };
        if unstamped(last + 1) && !unstamped(last + 2) {
            last += 1;
        }
        first..last + 1
    }

    /// The positions at which the lit rows change: each cue, [`LEAD_MS`] early.
    pub fn changes(&self) -> impl Iterator<Item = i64> + '_ {
        self.timed.iter().map(|&(t, _)| t.saturating_sub(LEAD_MS))
    }
}

/// The line the list keeps in view, for timed lyrics on screen at `position_ms`.
pub fn followed(lyrics: &Lyrics, position_ms: i64) -> Option<usize> {
    if !lyrics.synced() {
        return None;
    }
    let lit = Timeline::new(&lyrics.lines).lit_at(position_ms);
    (!lit.is_empty()).then_some(lit.start)
}

/// How the list follows the song.
#[derive(Debug, Default)]
pub struct Follow {
    /// The line last followed (or passed over during a hold); `None`: aim again.
    line: Option<Option<usize>>,
    /// The scrollbar is held.
    holding: bool,
    /// When a hand last left the list (ms on the window's clock).
    touched_ms: Option<i64>,
    /// A timer for the hold's end is on its way.
    armed: bool,
    /// The hold ended: the line being sung is followed again even if it is the same.
    resume: bool,
}

/// What the end of a hold's timer leads to.
#[derive(Debug, PartialEq, Eq)]
pub enum HoldOver {
    /// The scrollbar is held, or the timer is not current: nothing (a release arms another).
    Nothing,
    /// A hand came back meanwhile: another timer, this many ms.
    Again(i64),
    /// Over: the list follows again.
    Follow,
}

/// What the list is to do now.
#[derive(Debug, PartialEq, Eq)]
pub enum Aim {
    Stay,
    /// Back to the top (new lyrics before their first line).
    Top,
    /// The line with [`LYRICS_NOW`] to its place.
    Line,
}

impl Follow {
    /// Aim again at the next look: new lyrics, the panel opened, another size.
    pub fn again(&mut self) {
        self.line = None;
        self.resume = false;
    }

    /// New lyrics: aimed again, any hold of the old ones forgotten.
    pub fn reset(&mut self) {
        // A timer on its way still comes, and finds no hold.
        let armed = self.armed;
        *self = Follow::default();
        self.armed = armed;
    }

    /// A hand on the list (`true`: the scrollbar is pressed) or leaving it (a wheel step, the
    /// scrollbar let go), at `now_ms`. Gives the ms after which the hold's end is to be looked
    /// at ([`hold_over`](Self::hold_over)), when no timer is on its way yet.
    pub fn hand(&mut self, on: bool, now_ms: i64) -> Option<i64> {
        self.holding = on;
        self.resume = false;
        if on {
            return None;
        }
        self.touched_ms = Some(now_ms);
        (!std::mem::replace(&mut self.armed, true)).then_some(HOLD_MS)
    }

    /// The timer [`hand`](Self::hand) asked for is due, at `now_ms`.
    pub fn hold_over(&mut self, now_ms: i64) -> HoldOver {
        self.armed = false;
        if self.holding {
            return HoldOver::Nothing;
        }
        let Some(touched) = self.touched_ms else {
            return HoldOver::Nothing;
        };
        let left = touched + HOLD_MS - now_ms;
        if left > 0 {
            self.armed = true;
            return HoldOver::Again(left);
        }
        self.resume = true;
        HoldOver::Follow
    }

    /// Whether a hand holds the following at `now_ms`.
    pub fn held(&self, now_ms: i64) -> bool {
        self.holding || self.touched_ms.is_some_and(|t| now_ms - t < HOLD_MS)
    }

    /// What to do with `line` being followed now. A line passed over during a hold is not
    /// followed later: the next one is.
    pub fn aim(&mut self, line: Option<usize>, now_ms: i64) -> Aim {
        let fresh = self.line.is_none();
        if std::mem::take(&mut self.resume) && !fresh && !self.held(now_ms) {
            // The hold is over: back to the line being sung (`followLyrics` scrolls to the
            // active line once the hold's time is up, LyricsFollowing.kt:66-72).
            self.line = Some(line);
            return if line.is_some() { Aim::Line } else { Aim::Stay };
        }
        if self.line == Some(line) {
            return Aim::Stay;
        }
        self.line = Some(line);
        match line {
            None if fresh => Aim::Top,
            None => Aim::Stay,
            Some(_) if self.held(now_ms) => Aim::Stay,
            Some(_) => Aim::Line,
        }
    }
}

/// The followed line's travel takes this long (Motion.kt `NAVIGATION_MS`), on Motion.kt's
/// `NavigationEasing` (`accent::navigation`): a quick start, then a smooth stop with no overshoot.
pub const GLIDE_MS: i64 = crate::theme::motion::NAVIGATION_MS as i64;

/// The list as [`follow_line`] found it laid out: its offset now, the offset that puts the line in
/// its place, and the list's height.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Aimed {
    pub shown: f32,
    pub to: f32,
    pub view: f32,
}

/// The list's travel to the followed line, on the window's steady clock (ms). Pure: it is given the time
/// and answers offsets; the window puts them on the list at its frames.
#[derive(Debug, Default, Clone, Copy, PartialEq)]
pub struct Glide {
    run: Option<Run>,
}

#[derive(Debug, Clone, Copy, PartialEq)]
struct Run {
    from: f32,
    to: f32,
    start_ms: i64,
}

impl Run {
    fn at(&self, now_ms: i64) -> f32 {
        let t = (now_ms.saturating_sub(self.start_ms)) as f32 / GLIDE_MS as f32;
        if t >= 1.0 {
            return self.to;
        }
        // Exactly where it set off (the curve's bisection lands a hair past 0).
        if t <= 0.0 {
            return self.from;
        }
        self.from + (self.to - self.from) * crate::theme::accent::navigation(t)
    }
}

impl Glide {
    /// Sets off towards `a.to` at `now_ms`: from where a travel under way is now (the list shows
    /// it, or a frame behind it: on, never back), else from where the list is. A travel longer
    /// than the list's height starts one height short of the line: no line on screen at its
    /// start would still be at its end, so the rest would be a blur and is jumped. Gives the
    /// offset to put on the list at once (that jump); `None`: the frames do it all. A step under
    /// half a pixel is no travel.
    pub fn go(&mut self, a: Aimed, now_ms: i64) -> Option<f32> {
        let shown = self.run.map_or(a.shown, |r| r.at(now_ms));
        let d = a.to - shown;
        if d.abs() < 0.5 {
            self.run = None;
            return None;
        }
        let reach = a.view.max(1.0);
        let (from, jump) = if d.abs() > reach {
            (a.to - reach.copysign(d), true)
        } else {
            (shown, false)
        };
        self.run = Some(Run {
            from,
            to: a.to,
            start_ms: now_ms,
        });
        jump.then_some(from)
    }

    /// The offset for a frame at `now_ms`; the last one (the line in its place) ends the travel.
    /// `None` with no travel under way.
    pub fn frame(&mut self, now_ms: i64) -> Option<f32> {
        let r = self.run?;
        if now_ms.saturating_sub(r.start_ms) >= GLIDE_MS {
            self.run = None;
        }
        Some(r.at(now_ms))
    }

    /// Over at once: the offset of the travel's end, if one was under way (a window out of
    /// sight has nobody to show the travel to).
    pub fn finish(&mut self) -> Option<f32> {
        self.run.take().map(|r| r.to)
    }

    /// Stopped where it is (a hand on the list, another list, the panel closed).
    pub fn stop(&mut self) {
        self.run = None;
    }

    /// A travel is under way: the window wants frames.
    pub fn running(&self) -> bool {
        self.run.is_some()
    }
}

/// Finds where the list `list` is and the offset that puts the widget `line` in it `fraction` of
/// the list's height from its top, as far as the list goes ([`Aimed`]).
pub fn follow_line(list: Id, line: Id, fraction: f32) -> impl Operation<Aimed> {
    FollowLine {
        list,
        line,
        fraction,
        inside: false,
        lists: None,
        found: None,
    }
}

struct FollowLine {
    list: Id,
    line: Id,
    fraction: f32,
    /// The traversal is inside the list.
    inside: bool,
    /// The list's bounds, its content's and its offset now.
    lists: Option<(Rectangle, Rectangle, Vector)>,
    /// The line's top in the content's coordinates.
    found: Option<f32>,
}

impl FollowLine {
    /// The list now and the offset that puts the line in its place.
    fn aimed(&self) -> Option<Aimed> {
        let ((list, content, now), top) = (self.lists?, self.found?);
        let most = (content.height - list.height).max(0.0);
        Some(Aimed {
            shown: now.y,
            to: (top - list.height * self.fraction).clamp(0.0, most),
            view: list.height,
        })
    }
}

impl Operation<Aimed> for FollowLine {
    fn traverse(&mut self, operate: &mut dyn FnMut(&mut dyn Operation<Aimed>)) {
        operate(self);
    }

    fn scrollable(
        &mut self,
        id: Option<&Id>,
        bounds: Rectangle,
        content_bounds: Rectangle,
        translation: Vector,
        _state: &mut dyn operation::Scrollable,
    ) {
        self.inside = id == Some(&self.list);
        if self.inside {
            self.lists = Some((bounds, content_bounds, translation));
        }
    }

    fn container(&mut self, id: Option<&Id>, bounds: Rectangle) {
        if self.inside && self.found.is_none() && id == Some(&self.line) {
            if let Some((_, content, _)) = self.lists {
                self.found = Some(bounds.y - content.y);
            }
        }
    }

    fn finish(&self) -> Outcome<Aimed> {
        match self.aimed() {
            Some(a) => Outcome::Some(a),
            None => Outcome::None,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn line(t: Option<i64>, text: &str) -> LyricLine {
        LyricLine {
            time_ms: t,
            text: text.to_string(),
        }
    }

    // LyricsFollowingTest.kt: aLineAndItsTranslationAreLitTogether
    #[test]
    fn a_line_and_its_translation_are_lit_together() {
        let lines = [
            line(None, "Intro"),
            line(Some(1_000), "原文"),
            line(Some(1_000), "translation of the same line"),
            line(Some(2_000), "Second"),
            line(None, "its translation, with no stamp of its own"),
            line(None, ""),
            line(Some(5_000), "Last"),
        ];
        let t = Timeline::new(&lines);
        assert_eq!(t.lit_at(1_000), 1..3);
        assert_eq!(t.lit_at(2_000), 3..5);
        assert_eq!(t.lit_at(9_000), 6..7);
        assert!(t.lit_at(0).is_empty());
    }

    // aBlockOfUnstampedLinesUnderTheLastCueIsNotLitWithIt
    #[test]
    fn a_block_of_unstamped_lines_under_the_last_cue_is_not_lit_with_it() {
        let lines = [
            line(Some(1_000), "First line of the stanza"),
            line(None, "second"),
            line(None, "third"),
            line(Some(5_000), "Last line"),
            line(None, "Written by A"),
            line(None, "Produced by B"),
            line(None, "Published by C"),
        ];
        let t = Timeline::new(&lines);
        assert_eq!(t.lit_at(1_000), 0..1);
        assert_eq!(t.lit_at(9_000), 3..4);
    }

    // seeksResolveBeforeFirstCueAcrossTranslationsAndDuplicateTimes
    #[test]
    fn seeks_resolve_before_the_first_cue_across_translations_and_duplicate_times() {
        let lines = [
            line(None, "Intro"),
            line(Some(1_000), "First"),
            line(None, "Translation"),
            line(Some(2_000), "Second"),
            line(Some(2_000), "Simultaneous"),
            line(Some(5_000), "Last"),
        ];
        let t = Timeline::new(&lines);
        assert_eq!(t.active_at(849), None);
        assert_eq!(t.active_at(850), Some(1));
        assert_eq!(t.active_at(2_000), Some(4));
        assert_eq!(t.active_at(20_000), Some(5));
        assert_eq!(t.active_at(1_100), Some(1));
    }

    // saturatedCueDoesNotOverflowAndUntimedLyricsHaveNoActiveRow
    #[test]
    fn a_saturated_cue_does_not_overflow_and_untimed_lyrics_have_no_active_row() {
        assert_eq!(Timeline::new(&[line(None, "Words")]).active_at(1_000), None);
        let lines = [line(Some(i64::MAX), "Extreme offset")];
        let t = Timeline::new(&lines);
        assert_eq!(t.active_at(0), None);
        assert_eq!(t.active_at(i64::MAX), Some(0));
    }

    #[test]
    fn the_lit_rows_change_at_each_cue_less_the_lead() {
        let lines = [line(Some(1_000), "a"), line(Some(100), "b")];
        let t = Timeline::new(&lines);
        assert_eq!(t.changes().collect::<Vec<_>>(), vec![-50, 850]);
        assert_eq!(t.active_at(849), Some(1));
        assert_eq!(t.active_at(850), Some(0));
    }

    #[test]
    fn plain_lyrics_follow_no_line() {
        let l = Lyrics {
            lines: vec![line(None, "a"), line(None, "b")],
        };
        assert_eq!(followed(&l, 10_000), None);
    }

    #[test]
    fn the_list_follows_each_new_line_and_a_hand_holds_it_four_seconds() {
        let mut f = Follow::default();
        // New lyrics before their first line: to the top, once.
        assert_eq!(f.aim(None, 0), Aim::Top);
        assert_eq!(f.aim(None, 10), Aim::Stay);
        assert_eq!(f.aim(Some(0), 20), Aim::Line);
        assert_eq!(f.aim(Some(0), 30), Aim::Stay);
        // A wheel step at 1 s: lines until 5 s are passed over.
        assert_eq!(f.hand(false, 1_000), Some(HOLD_MS));
        assert_eq!(f.aim(Some(1), 4_999), Aim::Stay);
        assert_eq!(f.aim(Some(1), 5_000), Aim::Stay);
        assert_eq!(f.aim(Some(2), 5_000), Aim::Line);
        // The scrollbar held: no following however long, then four seconds from its release.
        assert_eq!(f.hand(true, 6_000), None);
        assert_eq!(f.aim(Some(3), 60_000), Aim::Stay);
        // Armed once: the first timer is still on its way.
        assert_eq!(f.hand(false, 61_000), None);
        assert_eq!(f.aim(Some(4), 64_999), Aim::Stay);
        assert_eq!(f.aim(Some(5), 65_000), Aim::Line);
        // Another size: aimed again at once, unless held.
        f.again();
        assert_eq!(f.aim(Some(5), 65_001), Aim::Line);
        let _ = f.hand(false, 70_000);
        f.again();
        assert_eq!(f.aim(Some(5), 70_001), Aim::Stay);
        // New lyrics forget the hold.
        f.reset();
        assert_eq!(f.aim(Some(0), 70_002), Aim::Line);
    }

    fn aimed(shown: f32, to: f32) -> Aimed {
        Aimed {
            shown,
            to,
            view: 400.0,
        }
    }

    #[test]
    fn the_list_glides_to_its_line_quick_at_first_and_settles_without_overshoot() {
        let mut g = Glide::default();
        assert!(!g.running());
        assert_eq!(g.frame(0), None);
        assert_eq!(g.go(aimed(100.0, 300.0), 1_000), None);
        assert!(g.running());
        assert_eq!(g.frame(1_000), Some(100.0));
        // Past halfway in a quarter of the time (an ease-out), and never past the line.
        let quarter = g.frame(1_000 + GLIDE_MS / 4).unwrap();
        assert!(quarter > 200.0, "{quarter}");
        let mut last = 100.0;
        for ms in (1_000..1_000 + GLIDE_MS).step_by(5) {
            let y = g.frame(ms).unwrap();
            assert!(y >= last && y <= 300.0, "{ms}: {y} after {last}");
            last = y;
        }
        assert!(g.running());
        // The last frame puts it in place and asks for no more.
        assert_eq!(g.frame(1_000 + GLIDE_MS), Some(300.0));
        assert!(!g.running());
        assert_eq!(g.frame(1_000 + GLIDE_MS + 16), None);
    }

    #[test]
    fn a_new_line_mid_travel_sets_off_from_where_the_list_is_with_no_step_back() {
        let mut g = Glide::default();
        let _ = g.go(aimed(0.0, 100.0), 0);
        let here = g.frame(60).unwrap();
        assert!(here > 0.0 && here < 100.0);
        // The list's measure lags a frame behind (0 here): the travel goes on from itself.
        assert_eq!(g.go(aimed(0.0, 300.0), 60), None);
        assert_eq!(g.frame(60), Some(here));
        let mut last = here;
        for ms in (60..60 + GLIDE_MS).step_by(4) {
            let y = g.frame(ms).unwrap();
            assert!(y >= last, "{ms}: {y} after {last}");
            last = y;
        }
        assert_eq!(g.frame(60 + GLIDE_MS), Some(300.0));
        // Turned back (a seek to an earlier line) mid-way: from where it is, the other way.
        let _ = g.go(aimed(300.0, 500.0), 1_000);
        let here = g.frame(1_050).unwrap();
        assert_eq!(g.go(aimed(300.0, 200.0), 1_050), None);
        assert_eq!(g.frame(1_050), Some(here));
        assert_eq!(g.frame(1_050 + GLIDE_MS), Some(200.0));
    }

    #[test]
    fn a_travel_beyond_the_list_s_height_jumps_to_one_height_short_of_the_line() {
        let mut g = Glide::default();
        // Down, from the top to 2,000 in a list 400 high: jumps to 1,600, glides the rest.
        assert_eq!(g.go(aimed(0.0, 2_000.0), 0), Some(1_600.0));
        assert_eq!(g.frame(0), Some(1_600.0));
        assert_eq!(g.frame(GLIDE_MS), Some(2_000.0));
        // Up, the same.
        assert_eq!(g.go(aimed(2_000.0, 0.0), 0), Some(400.0));
        assert_eq!(g.frame(GLIDE_MS), Some(0.0));
        // Exactly one height: glided all the way.
        assert_eq!(g.go(aimed(0.0, 400.0), 0), None);
        assert_eq!(g.frame(0), Some(0.0));
    }

    #[test]
    fn a_glide_stops_at_a_hand_finishes_out_of_sight_and_a_sub_pixel_step_is_none() {
        let mut g = Glide::default();
        let _ = g.go(aimed(0.0, 100.0), 0);
        g.stop();
        assert!(!g.running());
        assert_eq!(g.frame(10), None);
        let _ = g.go(aimed(0.0, 100.0), 0);
        assert_eq!(g.finish(), Some(100.0));
        assert!(!g.running());
        assert_eq!(g.finish(), None);
        // Already there (another size that changes nothing): no travel, no frames.
        assert_eq!(g.go(aimed(100.0, 100.4), 0), None);
        assert!(!g.running());
    }

    // LyricsFollowingTest.kt: pausedOrLongLyricResumesAfterHoldWithoutAnotherCueEvent
    #[test]
    fn at_the_hold_s_end_the_list_comes_back_to_the_line_being_sung() {
        let mut f = Follow::default();
        assert_eq!(f.aim(Some(3), 0), Aim::Line);
        // A wheel step at 1 s, more steps at 2 s and 3 s: one timer, for 4 s.
        assert_eq!(f.hand(false, 1_000), Some(HOLD_MS));
        assert_eq!(f.hand(false, 2_000), None);
        assert_eq!(f.hand(false, 3_000), None);
        assert_eq!(f.aim(Some(3), 4_000), Aim::Stay);
        // Due at 5 s, the hold runs to 7 s: another timer for what is left.
        assert_eq!(f.hold_over(5_000), HoldOver::Again(2_000));
        assert_eq!(f.aim(Some(3), 6_000), Aim::Stay);
        // Over with the same line still sung: followed again, once.
        assert_eq!(f.hold_over(7_000), HoldOver::Follow);
        assert_eq!(f.aim(Some(3), 7_000), Aim::Line);
        assert_eq!(f.aim(Some(3), 7_100), Aim::Stay);
        // The scrollbar held when the timer comes: nothing until it is let go.
        assert_eq!(f.hand(false, 8_000), Some(HOLD_MS));
        assert_eq!(f.hand(true, 9_000), None);
        assert_eq!(f.hold_over(12_000), HoldOver::Nothing);
        assert_eq!(f.aim(Some(4), 30_000), Aim::Stay);
        assert_eq!(f.hand(false, 31_000), Some(HOLD_MS));
        assert_eq!(f.hold_over(35_000), HoldOver::Follow);
        assert_eq!(f.aim(Some(4), 35_000), Aim::Line);
        // Before the first cue there is nothing to come back to.
        assert_eq!(f.hand(false, 40_000), Some(HOLD_MS));
        assert_eq!(f.hold_over(44_000), HoldOver::Follow);
        assert_eq!(f.aim(None, 44_000), Aim::Stay);
    }
}

#[cfg(test)]
mod name_tests {
    use super::sidecar_names;

    #[test]
    fn a_name_with_marked_letters_is_also_looked_for_in_its_other_form() {
        let (composed, apart) = ("Caf\u{e9}", "Cafe\u{301}");
        for (song, other) in [(composed, apart), (apart, composed)] {
            let file = format!("{song}.mp3");
            let own = [format!("{song}.lrc"), format!("{song}.LRC")];
            let others = [format!("{other}.lrc"), format!("{other}.LRC")];
            assert_eq!(sidecar_names(&file, false), own);
            assert_eq!(sidecar_names(&file, true), [own, others].concat());
        }
        // Nothing to compose or take apart: no further file is asked for.
        for plain in ["Song", "Кафель", "東京"] {
            let own = [format!("{plain}.lrc"), format!("{plain}.LRC")];
            assert_eq!(sidecar_names(&format!("{plain}.mp3"), true), own);
        }
        assert!(sidecar_names("Caf\u{e9}.lrc", true).is_empty());
    }
}

#[cfg(all(test, unix))]
mod file_tests {
    use super::*;

    fn scratch(name: &str) -> std::path::PathBuf {
        let dir = std::env::temp_dir().join(format!("lj-lyrics-{}-{name}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).expect("scratch folder");
        dir
    }

    #[test]
    fn an_undecodable_or_oversized_lrc_gives_way_to_the_other_spelling() {
        let dir = scratch("spellings");
        let song = dir.join("Song.mp3");
        std::fs::write(&song, b"not audio").unwrap();
        // Windows-1251 without a BOM: declined.
        std::fs::write(dir.join("Song.lrc"), [0xCF, 0xF0, 0xE8, 0xE2, 0xE5, 0xF2]).unwrap();
        std::fs::write(dir.join("Song.LRC"), "[00:01.00]Hello").unwrap();
        // A case-blind folder holds one of the two names only; nothing to show then.
        let both = std::fs::read_dir(&dir).unwrap().count() == 3;
        if both {
            let l = read_sidecar(&song).expect("the second spelling");
            assert_eq!(l.lines[0].text, "Hello");
            let mut big = b"[00:01.00]".to_vec();
            big.resize(MAX_BYTES + 1, b'a');
            std::fs::write(dir.join("Song.lrc"), &big).unwrap();
            assert_eq!(read_sidecar(&song).unwrap().lines[0].text, "Hello");
        }
        // A folder of the name is no file.
        let _ = std::fs::remove_file(dir.join("Song.lrc"));
        let _ = std::fs::remove_file(dir.join("Song.LRC"));
        std::fs::create_dir(dir.join("Song.lrc")).unwrap();
        assert_eq!(read_sidecar(&song), None);
        assert_eq!(sidecar_fingerprint(&song), "");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn a_lrc_beside_a_song_whose_name_is_no_unicode_is_found() {
        use std::os::unix::ffi::OsStrExt;
        let dir = scratch("latin1");
        let name = |bytes: &[u8]| dir.join(std::ffi::OsStr::from_bytes(bytes));
        std::fs::write(name(b"caf\xe9.lrc"), "[00:01.00]Hello").unwrap();
        let song = name(b"caf\xe9.mp3");
        assert_eq!(read_sidecar(&song).unwrap().lines[0].text, "Hello");
        assert_ne!(sidecar_fingerprint(&song), "");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_lrc_named_in_the_other_spelling_of_the_songs_letters_is_found() {
        let dir = scratch("forms");
        for (n, (song, lyrics)) in [("Caf\u{e9}", "Cafe\u{301}"), ("Cafe\u{301}", "Caf\u{e9}")]
            .into_iter()
            .enumerate()
        {
            let dir = dir.join(n.to_string());
            std::fs::create_dir_all(&dir).unwrap();
            let song = dir.join(format!("{song}.mp3"));
            assert_eq!(sidecar_fingerprint(&song), "");
            std::fs::write(dir.join(format!("{lyrics}.lrc")), "[00:01.00]Hello").unwrap();
            let found = read_sidecar(&song).expect("the other spelling");
            assert_eq!(found.lines[0].text, "Hello");
            // The search reads the song again for it.
            assert_ne!(sidecar_fingerprint(&song), "");
        }
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn the_panel_shows_no_lyrics_without_a_word() {
        let dir = scratch("blank");
        let song = dir.join("Song.flac");
        std::fs::write(&song, b"not audio").unwrap();
        std::fs::write(dir.join("Song.lrc"), "[00:01.00]   \n[00:02.00]").unwrap();
        // The file reads (no tag in it), the sidecar has only blank lines.
        assert!(read(&song).is_ok());
        assert_eq!(for_panel(&song), None);
        std::fs::write(dir.join("Song.lrc"), "[00:01.00]   \n[00:02.00]Words").unwrap();
        assert!(for_panel(&song).is_some());
        let _ = std::fs::remove_dir_all(&dir);
    }
}
