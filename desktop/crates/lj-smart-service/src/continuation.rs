// Copyright (c) 2026 LatentJam Project
// SPDX-License-Identifier: Apache-2.0

//! The continuation (`EngineNextTrackChooser.continuation` and `smartContinuationTrack`,
//! EngineNextTrackChooser.kt:196-258): when SMART abstains, the track that keeps the music going
//! is the one not heard, or heard longest ago, never a random one, and it is labelled as not a
//! recommendation. Consecutive continuations skip the artists of the last few.

use std::borrow::Borrow;
use std::collections::{HashMap, HashSet, VecDeque};

use lj_smart::TrackDescriptor;

/// How many continuations must pass before the same artist may continue the queue again
/// (`CONTINUATION_ARTIST_SPACING`).
pub const CONTINUATION_ARTIST_SPACING: usize = 3;

/// `continuationArtistKey`: `None` for an unknown artist, which shares nothing with anybody.
fn artist_key(track: &TrackDescriptor) -> Option<String> {
    let artist = lj_history::kotlin::trim(track.artist.as_deref()?);
    (!artist.is_empty()).then(|| lj_history::kotlin::lowercase(artist))
}

/// `smartContinuationTrack(candidates, lastPlayedAtMs, avoidArtists)`: the candidate heard
/// longest ago (never heard first; library order breaks ties) whose artist is not avoided, or the
/// first such candidate when every one shares an avoided artist; `None` for no candidates.
pub fn smart_continuation_track<'a, T: Borrow<TrackDescriptor>>(
    candidates: &'a [T],
    last_played_at_ms: &HashMap<String, i64>,
    avoid_artists: &HashSet<String>,
) -> Option<&'a TrackDescriptor> {
    let mut ordered: Vec<&TrackDescriptor> = candidates.iter().map(Borrow::borrow).collect();
    // Stable: equally unheard candidates keep the library's order.
    ordered.sort_by_key(|t| last_played_at_ms.get(&t.id).copied().unwrap_or(i64::MIN));
    ordered
        .iter()
        .find(|t| artist_key(t).is_none_or(|a| !avoid_artists.contains(&a)))
        .or(ordered.first())
        .copied()
}

/// The continuation's memory of the artists it just played on with.
#[derive(Debug, Default)]
pub struct Continuations {
    recent_artists: VecDeque<String>,
}

impl Continuations {
    /// `continuation(current, recentIds, candidates)` with the history's last plays.
    pub fn next<'a, T: Borrow<TrackDescriptor>>(
        &mut self,
        candidates: &'a [T],
        last_played_at_ms: &HashMap<String, i64>,
    ) -> Option<&'a TrackDescriptor> {
        let avoid: HashSet<String> = self.recent_artists.iter().cloned().collect();
        let chosen = smart_continuation_track(candidates, last_played_at_ms, &avoid)?;
        if let Some(artist) = artist_key(chosen) {
            self.recent_artists.push_back(artist);
            while self.recent_artists.len() > CONTINUATION_ARTIST_SPACING {
                self.recent_artists.pop_front();
            }
        }
        Some(chosen)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn track(id: &str, artist: Option<&str>) -> TrackDescriptor {
        TrackDescriptor {
            artist: artist.map(str::to_string),
            ..TrackDescriptor::new(id)
        }
    }

    fn pick(
        candidates: &[TrackDescriptor],
        played: &[(&str, i64)],
        avoid: &[&str],
    ) -> Option<String> {
        let played = played.iter().map(|(i, t)| (i.to_string(), *t)).collect();
        let avoid = avoid.iter().map(|a| a.to_string()).collect();
        smart_continuation_track(candidates, &played, &avoid).map(|t| t.id.clone())
    }

    #[test]
    fn a_never_heard_track_continues_before_one_heard_long_ago() {
        let c = [track("long", None), track("never", None)];
        assert_eq!(pick(&c, &[("long", 1)], &[]).as_deref(), Some("never"));
    }

    #[test]
    fn among_heard_tracks_the_one_heard_longest_ago_continues_the_queue() {
        let c = [track("recent", None), track("older", None)];
        let p = pick(&c, &[("recent", 9_000), ("older", 1_000)], &[]);
        assert_eq!(p.as_deref(), Some("older"));
    }

    #[test]
    fn an_artist_just_continued_with_is_skipped_so_an_album_cannot_dump_itself() {
        let c = [
            track("a2", Some("Aphex Twin")),
            track("b1", Some("Boards of Canada")),
        ];
        assert_eq!(pick(&c, &[], &["aphex twin"]).as_deref(), Some("b1"));
    }

    #[test]
    fn spacing_yields_rather_than_stopping_when_every_candidate_shares_that_artist() {
        let c = [
            track("a1", Some("Aphex Twin")),
            track("a2", Some("aphex twin")),
        ];
        assert_eq!(pick(&c, &[], &["aphex twin"]).as_deref(), Some("a1"));
    }

    #[test]
    fn an_unknown_artist_is_not_treated_as_one_artist_everybody_shares() {
        let c = [track("n1", None), track("n2", None)];
        assert_eq!(pick(&c, &[], &[""]).as_deref(), Some("n1"));
    }

    #[test]
    fn an_exhausted_candidate_pool_ends_the_queue_rather_than_inventing_a_row() {
        assert_eq!(pick(&[], &[], &[]), None);
    }

    #[test]
    fn consecutive_continuations_space_an_artist_three_apart() {
        let c = [
            track("a1", Some("A")),
            track("a2", Some("A")),
            track("b1", Some("B")),
            track("c1", Some("C")),
            track("d1", Some("D")),
        ];
        let mut k = Continuations::default();
        let none = HashMap::new();
        let mut left: Vec<TrackDescriptor> = c.to_vec();
        let mut order = Vec::new();
        while let Some(t) = k.next(&left, &none).cloned() {
            order.push(t.id.clone());
            left.retain(|x| x.id != t.id);
        }
        assert_eq!(order, vec!["a1", "b1", "c1", "d1", "a2"]);
    }
}
