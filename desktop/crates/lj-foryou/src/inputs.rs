// Copyright (c) 2026 LatentJam Project
// SPDX-License-Identifier: Apache-2.0

//! The page's inputs as the phone wires them (App.kt, the For You build effect): the stats by id,
//! the discovery offers that cooled, and the impressions a shown page records.

use std::collections::{HashMap, HashSet};
use std::sync::Arc;

use lj_history::foryou::ForYouImpression;
use lj_history::linked::LinkedMap;
use lj_history::types::{TrackId, TrackStats};

use crate::rhythm::FRESH_COOLDOWN_DAYS;
use crate::sections::{ForYouPage, HERO_SECTION};
use crate::{plays_of, Stats};

/// `RECENT_EVENTS_FOR_YOU`: how many of the newest listens the page reads.
pub const RECENT_EVENTS_FOR_YOU: usize = 4000;

/// `FOR_YOU_QUEUED_EXCLUSION`: how much of the queue after the current track is not offered again.
pub const FOR_YOU_QUEUED_EXCLUSION: usize = 25;

/// The history's stats keyed for the builder (shares the ids' storage).
pub fn stats_by_id(stats: &LinkedMap<TrackId, TrackStats>) -> Stats {
    let mut out: Stats = HashMap::with_capacity(stats.len());
    for (id, s) in stats.iter() {
        out.insert(Arc::clone(&id.0), *s);
    }
    out
}

/// Discovery offers shown on one of the last [FRESH_COOLDOWN_DAYS] prior days and still unplayed
/// (`lastShownDays(before today)` filtered as App.kt does). Same-day offers never cool anything.
pub fn cooled_discoveries(
    last_shown: &HashMap<TrackId, i64>,
    stats: &Stats,
    today: i64,
) -> HashSet<String> {
    last_shown
        .iter()
        .filter(|(id, day)| {
            **day >= today - FRESH_COOLDOWN_DAYS && plays_of(stats, id.as_str()) == 0
        })
        .map(|(id, _)| id.as_str().to_owned())
        .collect()
}

/// What showing the hero and the given sections' cards on `day` records (ForYouTab's
/// `onCardShown`): the hero under "hero", each card under its row's section word and its own key.
pub fn impressions(
    page: &ForYouPage,
    hero: bool,
    sections: &[usize],
    day: i64,
) -> Vec<ForYouImpression> {
    let mut out = Vec::new();
    if hero {
        if let Some(h) = &page.hero {
            out.push(ForYouImpression {
                track_id: TrackId::new(&h.track.id),
                section: HERO_SECTION.to_owned(),
                epoch_day: day,
            });
        }
    }
    for &i in sections {
        let Some(section) = page.sections.get(i) else {
            continue;
        };
        for card in &section.cards {
            out.push(ForYouImpression {
                track_id: TrackId::new(card.impression_key()),
                section: section.kind.impression_section().to_owned(),
                epoch_day: day,
            });
        }
    }
    out
}
