// Copyright (c) 2026 LatentJam Project
// SPDX-License-Identifier: Apache-2.0

//! When this listener plays what (port of `ForYouRhythm.kt`, composeApp): the four phases of a
//! day, the daypart row, the demotion and retirement of offers not taken, the rotation of unheard
//! offers, the current phase ("on repeat"), its deep cuts, the one far pick and the familiarity
//! sandwich. Pure folds over the event log the page already reads.

use std::collections::{HashMap, HashSet};
use std::sync::Arc;

use lj_history::types::{ListenEvent, TrackStats};
use lj_smart::cluster::LibraryWorld;
use lj_smart::TrackDescriptor;

use crate::{cmp_id, plays_of, Stats};

/// The four listening phases of a day (`ForYouDaypart`).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum ForYouDaypart {
    Morning,
    Day,
    Evening,
    Night,
}

impl ForYouDaypart {
    /// The Kotlin constant's name.
    pub fn name(self) -> &'static str {
        match self {
            ForYouDaypart::Morning => "MORNING",
            ForYouDaypart::Day => "DAY",
            ForYouDaypart::Evening => "EVENING",
            ForYouDaypart::Night => "NIGHT",
        }
    }
}

/// `daypartOf`: 6-11 morning, 12-17 day, 18-23 evening, else night.
pub fn daypart_of(hour: i32) -> ForYouDaypart {
    match hour {
        6..=11 => ForYouDaypart::Morning,
        12..=17 => ForYouDaypart::Day,
        18..=23 => ForYouDaypart::Evening,
        _ => ForYouDaypart::Night,
    }
}

/// `DAYPART_MIN_EVENTS`: in-phase events below which the row stays silent.
pub const DAYPART_MIN_EVENTS: usize = 25;
/// `DAYPART_ROW_TRACKS`.
pub const DAYPART_ROW_TRACKS: usize = 12;
/// `DAYPART_FRESH_SLOTS`: unheard slots of the daypart row.
pub const DAYPART_FRESH_SLOTS: usize = 4;
/// `FRESH_COOLDOWN_DAYS`: days an unheard offer rests after being shown and ignored.
pub const FRESH_COOLDOWN_DAYS: i64 = 3;
/// `DEMOTION_DAYS`: how long a shown-and-ignored offer steps behind the others.
pub const DEMOTION_DAYS: i64 = 7;
/// `RETIRE_AFTER_SHOWN_DAYS`.
pub const RETIRE_AFTER_SHOWN_DAYS: usize = 3;
/// `RETIREMENT_DAYS`.
pub const RETIREMENT_DAYS: i64 = 60;

/// One track's standing inside one daypart (`DaypartAffinity`).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct DaypartAffinity {
    pub weight: i32,
    pub plays: i32,
}

/// `daypartAffinity`: completions count double, skips nothing.
pub fn daypart_affinity(
    events: &[Arc<ListenEvent>],
    daypart: ForYouDaypart,
    hour_of: &dyn Fn(i64) -> i32,
) -> HashMap<Arc<str>, DaypartAffinity> {
    let mut affinity: HashMap<Arc<str>, DaypartAffinity> = HashMap::new();
    for event in events {
        if daypart_of(hour_of(event.started_at_ms)) != daypart || event.skipped {
            continue;
        }
        let entry = affinity
            .entry(Arc::clone(&event.track_id.0))
            .or_insert(DaypartAffinity {
                weight: 0,
                plays: 0,
            });
        entry.weight += if event.completed { 2 } else { 1 };
        entry.plays += 1;
    }
    affinity
}

/// `daypartEventCount`: every event in the daypart, skips included.
pub fn daypart_event_count(
    events: &[Arc<ListenEvent>],
    daypart: ForYouDaypart,
    hour_of: &dyn Fn(i64) -> i32,
) -> usize {
    events
        .iter()
        .filter(|e| daypart_of(hour_of(e.started_at_ms)) == daypart)
        .count()
}

/// `daypartRow`: the phase's proven tracks (a stable head, a tail rotating by `day_index`) plus
/// [`DAYPART_FRESH_SLOTS`] unheard tracks from the worlds the phase lives in, round-robin, the far
/// pick last; [`familiarity_sandwich`]-ordered. `recently_played` stays out of the proven slots,
/// `ignored` (proven tracks shown and not played since, with the day) steps behind the rest.
#[allow(clippy::too_many_arguments)]
pub fn daypart_row<'a>(
    affinity: &HashMap<Arc<str>, DaypartAffinity>,
    by_id: &HashMap<&'a str, &'a TrackDescriptor>,
    worlds: &'a [LibraryWorld],
    stats: &Stats,
    used: &HashSet<&str>,
    day_index: i64,
    cooled: &HashSet<&str>,
    recently: &HashSet<&str>,
    ignored: &HashMap<&str, i64>,
    far_pick: Option<&'a TrackDescriptor>,
) -> Vec<&'a TrackDescriptor> {
    let mut ranked: Vec<(&'a str, i32)> = affinity
        .iter()
        .filter_map(|(id, a)| {
            let (&key, _) = by_id.get_key_value(&**id)?;
            (!used.contains(key) && !recently.contains(key)).then_some((key, a.weight))
        })
        .collect();
    ranked.sort_by(|a, b| b.1.cmp(&a.1).then_with(|| cmp_id(a.0, b.0)));
    let proven = demote_ignored(ranked.into_iter().map(|(k, _)| k).collect(), |k| {
        ignored.get(k).copied()
    });
    if proven.is_empty() {
        return Vec::new();
    }
    let proven_target = DAYPART_ROW_TRACKS - DAYPART_FRESH_SLOTS;
    let head_size = proven_target / 2;
    let window: Vec<&'a str> = if proven.len() <= proven_target {
        proven
    } else {
        let tail_pool = &proven[head_size..];
        let step = (proven_target - head_size) as i64;
        let mut w: Vec<&'a str> = proven[..head_size].to_vec();
        for i in 0..(proven_target - head_size) {
            let at = (i as i64 + day_index * step).rem_euclid(tail_pool.len() as i64);
            w.push(tail_pool[at as usize]);
        }
        w
    };

    // The daypart's worlds by where its weighted plays live, heaviest first (stable).
    let mut world_affinity: Vec<(&'a LibraryWorld, i32)> = worlds
        .iter()
        .map(|w| {
            let sum = w
                .tracks
                .iter()
                .map(|t| affinity.get(t.id.as_str()).map_or(0, |a| a.weight))
                .sum();
            (w, sum)
        })
        .filter(|(_, s)| *s > 0)
        .collect();
    world_affinity.sort_by_key(|a| std::cmp::Reverse(a.1));

    let far =
        far_pick.filter(|f| !used.contains(f.id.as_str()) && by_id.contains_key(f.id.as_str()));
    let fresh_slots = if far.is_none() {
        DAYPART_FRESH_SLOTS
    } else {
        DAYPART_FRESH_SLOTS - 1
    };
    let mut fresh: Vec<&'a TrackDescriptor> = Vec::with_capacity(DAYPART_FRESH_SLOTS);
    let mut fresh_seen: HashSet<&'a str> = HashSet::new();
    if let Some(f) = far {
        fresh_seen.insert(f.id.as_str());
    }
    let mut queues: Vec<std::vec::IntoIter<&'a TrackDescriptor>> = world_affinity
        .iter()
        .filter_map(|(world, _)| {
            let unheard: Vec<&'a TrackDescriptor> = world
                .tracks
                .iter()
                .filter(|t| {
                    let id = t.id.as_str();
                    !used.contains(id)
                        && !fresh_seen.contains(id)
                        && plays_of(stats, id) == 0
                        && by_id.contains_key(id)
                })
                .collect();
            if unheard.is_empty() {
                None
            } else {
                Some(fresh_rotation_order(&unheard, cooled, day_index).into_iter())
            }
        })
        .collect();
    while fresh.len() < fresh_slots {
        let mut added = false;
        for queue in queues.iter_mut() {
            if fresh.len() >= fresh_slots {
                break;
            }
            for candidate in queue.by_ref() {
                if fresh_seen.insert(candidate.id.as_str()) {
                    fresh.push(candidate);
                    added = true;
                    break;
                }
            }
        }
        if !added {
            break;
        }
    }
    if let Some(f) = far {
        if !fresh.is_empty() {
            fresh.push(f);
        }
    }

    let rank: HashMap<&str, usize> = window.iter().enumerate().map(|(i, id)| (*id, i)).collect();
    let mut tracks: Vec<&'a TrackDescriptor> = window
        .iter()
        .filter_map(|id| by_id.get(id).copied())
        .collect();
    tracks.extend(fresh);
    familiarity_sandwich(
        &tracks,
        stats,
        Some(&|t: &TrackDescriptor| rank.get(t.id.as_str()).copied().unwrap_or(usize::MAX)),
    )
}

/// `demoteIgnored`: keeps the ranking, the ignored offers (those `shown_day` answers with the
/// day they were last shown) behind the rest, the one shown longest ago first (ties keep their
/// ranking).
pub fn demote_ignored<T: Copy>(ordered: Vec<T>, shown_day: impl Fn(T) -> Option<i64>) -> Vec<T> {
    let mut kept = Vec::with_capacity(ordered.len());
    let mut demoted: Vec<(T, i64)> = Vec::new();
    for x in ordered {
        match shown_day(x) {
            Some(day) => demoted.push((x, day)),
            None => kept.push(x),
        }
    }
    demoted.sort_by_key(|(_, day)| *day);
    kept.extend(demoted.into_iter().map(|(x, _)| x));
    kept
}

/// `retiredUntil`: the local day until which an unheard track is retired from "never played".
pub fn retired_until(shown_days: &[i64]) -> Option<i64> {
    let mut days = shown_days.to_vec();
    days.sort_unstable();
    days.dedup();
    let mut count = 0;
    let mut until: Option<i64> = None;
    for day in days {
        if until.is_some_and(|u| day < u) {
            continue;
        }
        count += 1;
        if count == RETIRE_AFTER_SHOWN_DAYS {
            until = Some(day + RETIREMENT_DAYS);
            count = 0;
        }
    }
    until
}

/// `freshRotationOrder`: the strangers rotated by `day_index`, then the cooled repeats.
pub fn fresh_rotation_order<'a>(
    pool: &[&'a TrackDescriptor],
    cooled: &HashSet<&str>,
    day_index: i64,
) -> Vec<&'a TrackDescriptor> {
    let newcomers: Vec<&'a TrackDescriptor> = pool
        .iter()
        .copied()
        .filter(|t| !cooled.contains(t.id.as_str()))
        .collect();
    if newcomers.is_empty() {
        return pool.to_vec();
    }
    let n = newcomers.len() as i64;
    let start = day_index.rem_euclid(n);
    let mut out: Vec<&'a TrackDescriptor> = (0..n)
        .map(|i| newcomers[(start + i).rem_euclid(n) as usize])
        .collect();
    out.extend(
        pool.iter()
            .copied()
            .filter(|t| cooled.contains(t.id.as_str())),
    );
    out
}

// ------------------------------------------------------------------ binge

/// A phase the listener is visibly in right now (`Binge`).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Binge {
    pub artist_key: String,
    pub artist_name: String,
    pub recent_plays: i32,
}

/// `BINGE_WINDOW_MS`.
pub const BINGE_WINDOW_MS: i64 = 7 * 24 * 60 * 60 * 1000;
/// `BINGE_MIN_PLAYS`.
pub const BINGE_MIN_PLAYS: i32 = 10;
/// `BINGE_MIN_SHARE`.
pub const BINGE_MIN_SHARE: f64 = 0.12;
/// `BINGE_MIN_LIFT`.
pub const BINGE_MIN_LIFT: f64 = 3.0;
/// `BINGE_MIN_BASELINE_MS`.
pub const BINGE_MIN_BASELINE_MS: i64 = 14 * 24 * 60 * 60 * 1000;

/// `currentBinge`: the artist with the largest lift over their own baseline among those past the
/// volume and share floors, once the log is old enough for a baseline.
pub fn current_binge(
    events: &[Arc<ListenEvent>],
    now_ms: i64,
    artist_of: &dyn Fn(&str) -> Option<String>,
    artist_key_of: &dyn Fn(&str) -> String,
    log_start_ms: Option<i64>,
) -> Option<Binge> {
    let cutoff = now_ms - BINGE_WINDOW_MS;
    let oldest = [events.iter().map(|e| e.started_at_ms).min(), log_start_ms]
        .into_iter()
        .flatten()
        .min()?;
    if cutoff - oldest < BINGE_MIN_BASELINE_MS {
        return None;
    }
    // key -> (display name, plays), in first-seen order like the Kotlin HashMap's use here (the
    // order never decides: the pick below is fully ordered).
    let mut recent: HashMap<String, (String, i32)> = HashMap::new();
    let mut recent_total = 0i32;
    let mut baseline: HashMap<String, i32> = HashMap::new();
    let mut baseline_total = 0i32;
    for event in events {
        if event.skipped {
            continue;
        }
        let Some(artist) =
            artist_of(event.track_id.as_str()).filter(|a| !lj_library::kt::is_blank(a))
        else {
            continue;
        };
        let key = artist_key_of(&artist);
        if event.started_at_ms > cutoff {
            let name = phase_artist_name(&artist, &key);
            let entry = recent.entry(key).or_insert((String::new(), 0));
            let keep_prior = entry.1 > 0 && utf16_len(&entry.0) <= utf16_len(&name);
            if !keep_prior {
                entry.0 = name;
            }
            entry.1 += 1;
            recent_total += 1;
        } else {
            *baseline.entry(key).or_insert(0) += 1;
            baseline_total += 1;
        }
    }
    if recent_total == 0 {
        return None;
    }
    let mut best: Vec<(&String, &(String, i32), f64)> = recent
        .iter()
        .filter(|(_, v)| v.1 >= BINGE_MIN_PLAYS)
        .filter(|(_, v)| f64::from(v.1) / f64::from(recent_total) >= BINGE_MIN_SHARE)
        .map(|(k, v)| {
            let share = f64::from(v.1) / f64::from(recent_total);
            let base_share = if baseline_total == 0 {
                0.0
            } else {
                f64::from(baseline.get(k).copied().unwrap_or(0)) / f64::from(baseline_total)
            };
            let lift = if base_share == 0.0 {
                f64::INFINITY
            } else {
                share / base_share
            };
            (k, v, lift)
        })
        .filter(|(_, _, lift)| *lift >= BINGE_MIN_LIFT)
        .collect();
    best.sort_by(|a, b| {
        b.2.total_cmp(&a.2)
            .then_with(|| b.1 .1.cmp(&a.1 .1))
            .then_with(|| cmp_id(a.0, b.0))
    });
    let (key, (name, plays), _) = best.into_iter().next()?;
    Some(Binge {
        artist_key: key.clone(),
        artist_name: name.clone(),
        recent_plays: *plays,
    })
}

fn utf16_len(s: &str) -> usize {
    s.encode_utf16().count()
}

/// `phaseArtistName`: the part of the credit its key stands for when a featured guest follows.
fn phase_artist_name(credit: &str, key: &str) -> String {
    let trimmed = lj_library::kt::trim(credit);
    let lower = lj_library::kt::lowercase(trimmed);
    if key.is_empty() || utf16_len(&lower) != utf16_len(trimmed) || !lower.starts_with(key) {
        return trimmed.to_string();
    }
    let rest = lower[key.len()..].trim_start_matches(lj_library::kt::is_whitespace);
    let featured = rest.starts_with("feat") || rest.starts_with("ft.") || rest.starts_with("ft ");
    if !featured {
        return trimmed.to_string();
    }
    // `trimmed.take(key.length)`: the first key-length UTF-16 units of the credit.
    let units = utf16_len(key);
    let mut taken = 0;
    let mut end = trimmed.len();
    for (i, c) in trimmed.char_indices() {
        if taken >= units {
            end = i;
            break;
        }
        taken += c.len_utf16();
    }
    lj_library::kt::trim(&trimmed[..end]).to_string()
}

/// `bingeDeepCuts`: the binged artist's unheard tracks, strangers before cooled repeats, those
/// sharing a world with what the phase played first, then by album and id.
#[allow(clippy::too_many_arguments)]
pub fn binge_deep_cuts<'a>(
    binge: &Binge,
    library: &'a [TrackDescriptor],
    events: &[Arc<ListenEvent>],
    stats: &Stats,
    worlds: &[LibraryWorld],
    now_ms: i64,
    used: &HashSet<&str>,
    cooled: &HashSet<&str>,
    artist_key_of: &dyn Fn(&str) -> String,
) -> Vec<&'a TrackDescriptor> {
    let cutoff = now_ms - BINGE_WINDOW_MS;
    let played: HashSet<&str> = events
        .iter()
        .filter(|e| e.started_at_ms > cutoff && !e.skipped)
        .map(|e| e.track_id.as_str())
        .collect();
    let phase_worlds: HashSet<&str> = worlds
        .iter()
        .filter(|w| w.tracks.iter().any(|t| played.contains(t.id.as_str())))
        .flat_map(|w| w.tracks.iter().map(|t| t.id.as_str()))
        .collect();
    let mut cuts: Vec<&'a TrackDescriptor> = library
        .iter()
        .filter(|t| {
            !used.contains(t.id.as_str())
                && plays_of(stats, &t.id) == 0
                && t.artist.as_deref().is_some_and(|a| {
                    !lj_library::kt::is_blank(a) && artist_key_of(a) == binge.artist_key
                })
        })
        .collect();
    cuts.sort_by(|a, b| {
        let ac = cooled.contains(a.id.as_str());
        let bc = cooled.contains(b.id.as_str());
        ac.cmp(&bc)
            .then_with(|| {
                phase_worlds
                    .contains(b.id.as_str())
                    .cmp(&phase_worlds.contains(a.id.as_str()))
            })
            .then_with(|| {
                cmp_id(
                    a.ranking_album().unwrap_or(""),
                    b.ranking_album().unwrap_or(""),
                )
            })
            .then_with(|| cmp_id(&a.id, &b.id))
    });
    cuts
}

// --------------------------------------------------------------- wildcard

/// `WILDCARD_DORMANT_MS`: the mature dormancy ceiling.
pub const WILDCARD_DORMANT_MS: i64 = 30 * 24 * 60 * 60 * 1000;
/// `WILDCARD_MIN_DORMANT_MS`.
pub const WILDCARD_MIN_DORMANT_MS: i64 = 5 * 24 * 60 * 60 * 1000;
/// `WILDCARD_MIN_COMPLETIONS`.
pub const WILDCARD_MIN_COMPLETIONS: i32 = 5;

/// The far pick and the loved track that vouches for it (`Wildcard`).
#[derive(Clone, Copy, Debug)]
pub struct Wildcard<'a> {
    pub pick: &'a TrackDescriptor,
    pub anchor: &'a TrackDescriptor,
}

/// `wildcard`: one unheard track from a loved world with no recent plays, rotating daily.
pub fn wildcard<'a>(
    worlds: &'a [LibraryWorld],
    stats: &Stats,
    now_ms: i64,
    used: &HashSet<&str>,
    day_index: i64,
    cooled: &HashSet<&str>,
) -> Option<Wildcard<'a>> {
    let oldest = stats.values().map(|s| s.last_played_at_ms).min()?;
    let dormant_ms = ((now_ms - oldest) / 2).clamp(WILDCARD_MIN_DORMANT_MS, WILDCARD_DORMANT_MS);
    struct Candidate<'a> {
        anchor: &'a TrackDescriptor,
        unheard: Vec<&'a TrackDescriptor>,
        last_played: i64,
    }
    let loved: Vec<Candidate<'a>> = worlds
        .iter()
        .filter_map(|world| {
            let mut completions = 0i32;
            let mut last_played = 0i64;
            let mut best_anchor: Option<&'a TrackDescriptor> = None;
            let mut best_completions = 0i32;
            for track in &world.tracks {
                let Some(s) = stats.get(track.id.as_str()) else {
                    continue;
                };
                completions = completions.wrapping_add(s.completions);
                if s.last_played_at_ms > last_played {
                    last_played = s.last_played_at_ms;
                }
                if s.completions > best_completions {
                    best_completions = s.completions;
                    best_anchor = Some(track);
                }
            }
            let anchor = best_anchor?;
            if completions < WILDCARD_MIN_COMPLETIONS
                || last_played > now_ms - WILDCARD_MIN_DORMANT_MS
            {
                return None;
            }
            let unheard: Vec<&'a TrackDescriptor> = world
                .tracks
                .iter()
                .filter(|t| !used.contains(t.id.as_str()) && plays_of(stats, &t.id) == 0)
                .collect();
            if unheard.is_empty() {
                return None;
            }
            Some(Candidate {
                anchor,
                unheard,
                last_played,
            })
        })
        .collect();
    if loved.is_empty() {
        return None;
    }
    let cutoff = now_ms - dormant_ms;
    let dormant: Vec<&Candidate<'a>> = loved.iter().filter(|c| c.last_played <= cutoff).collect();
    let pool: Vec<&Candidate<'a>> = if dormant.is_empty() {
        // `minBy`: the first of the quietest.
        let mut quietest = &loved[0];
        for c in &loved[1..] {
            if c.last_played < quietest.last_played {
                quietest = c;
            }
        }
        vec![quietest]
    } else {
        dormant
    };
    let candidate = pool[day_index.rem_euclid(pool.len() as i64) as usize];
    Some(Wildcard {
        pick: fresh_rotation_order(&candidate.unheard, cooled, day_index)[0],
        anchor: candidate.anchor,
    })
}

// --------------------------------------------------------------- ordering

/// `familiarity`: plays plus completions.
fn familiarity(stats: &Stats, id: &str) -> i32 {
    stats
        .get(id)
        .map_or(0, |s: &TrackStats| s.plays.wrapping_add(s.completions))
}

/// `familiaritySandwich`: opens on the strongest anchor and alternates with discoveries while
/// both last; leftover discoveries at the tail. `anchor_rank` orders the anchors when given,
/// familiarity otherwise.
pub fn familiarity_sandwich<'a>(
    tracks: &[&'a TrackDescriptor],
    stats: &Stats,
    anchor_rank: Option<&dyn Fn(&TrackDescriptor) -> usize>,
) -> Vec<&'a TrackDescriptor> {
    let by_anchor_order = |list: &[&'a TrackDescriptor]| -> Vec<&'a TrackDescriptor> {
        let mut v = list.to_vec();
        match anchor_rank {
            Some(rank) => v.sort_by_key(|t| rank(t)),
            None => v.sort_by_key(|t| std::cmp::Reverse(familiarity(stats, &t.id))),
        }
        v
    };
    if tracks.len() <= 2 {
        return by_anchor_order(tracks);
    }
    let (known, unknown): (Vec<&'a TrackDescriptor>, Vec<&'a TrackDescriptor>) = tracks
        .iter()
        .copied()
        .partition(|t| plays_of(stats, &t.id) > 0);
    if unknown.is_empty() || known.is_empty() {
        return by_anchor_order(tracks);
    }
    let mut anchors = by_anchor_order(&known).into_iter();
    let mut discoveries = unknown.into_iter();
    let mut out = Vec::with_capacity(tracks.len());
    let mut take_anchor = true;
    let (mut a_left, mut d_left) = (anchors.len(), discoveries.len());
    while a_left > 0 || d_left > 0 {
        let next = if a_left == 0 || (d_left > 0 && !take_anchor) {
            d_left -= 1;
            discoveries.next()
        } else {
            a_left -= 1;
            anchors.next()
        };
        out.extend(next);
        take_anchor = !take_anchor;
    }
    out
}
