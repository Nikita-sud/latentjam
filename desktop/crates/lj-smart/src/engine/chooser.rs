// Copyright (c) 2026 LatentJam Project
// SPDX-License-Identifier: Apache-2.0

//! `EngineNextTrackChooser.kt` (composeApp, `app`): the engine as the playback layer's next-track
//! chooser. SMART is a walk: a chain of [`CHAIN_LENGTH`] tracks is planned from a seed and then
//! served in order; it is replanned when it runs out, when playback lands where the plan did not
//! predict, or when the marked playlists change. A served track the queue did not take is given
//! back ([`EngineNextTrackChooser::declined`]) and served again.
//!
//! Not ported: the impression log (`SmartPlanLog`), `PersonalSignals` and the abstention
//! continuation (`continuation`, `smartContinuationTrack`), which the playback side owns.

use std::borrow::Borrow;
use std::collections::VecDeque;
use std::sync::{Arc, Mutex};

use lj_history::types::TrackId;

use super::{continues_smart_plan, QueuePlan, SmartEngine};
use crate::personal::model::PersonalModel;
use crate::personal::term::{PersonalInputs, RecencyMode};
use crate::types::{SmartHistoryEvent, TrackDescriptor};

/// `CHAIN_LENGTH`: tracks planned per chain.
pub const CHAIN_LENGTH: usize = 12;

/// `SmartChoice`: the served track and its 1-based position in the plan that chose it.
#[derive(Debug, Clone, PartialEq)]
pub struct SmartChoice {
    /// `track`.
    pub track: TrackDescriptor,
    /// `planPosition`: 1 is the plan's first track.
    pub plan_position: usize,
}

/// `SimilarityEngine.continueSmartQueue` as the chooser calls it.
pub trait QueuePlanner {
    /// `continueSmartQueue(seed, library, length, history, companionGroups, precedingTrackIds,
    /// personal)`; the library is lent, not copied.
    #[allow(clippy::too_many_arguments)]
    fn continue_smart_queue(
        &mut self,
        seed: &TrackDescriptor,
        library: &[&TrackDescriptor],
        length: i32,
        history: &[SmartHistoryEvent],
        companion_groups: &[Vec<String>],
        preceding_track_ids: &[String],
        personal: Option<PersonalInputs>,
    ) -> QueuePlan;
}

impl QueuePlanner for SmartEngine {
    fn continue_smart_queue(
        &mut self,
        seed: &TrackDescriptor,
        library: &[&TrackDescriptor],
        length: i32,
        history: &[SmartHistoryEvent],
        companion_groups: &[Vec<String>],
        preceding_track_ids: &[String],
        personal: Option<PersonalInputs>,
    ) -> QueuePlan {
        SmartEngine::continue_smart_queue(
            self,
            seed,
            library,
            length,
            history,
            companion_groups,
            preceding_track_ids,
            personal,
        )
    }
}

/// The chooser's live inputs (the constructor's lambdas in the Kotlin).
pub trait ChooserInputs {
    /// `companionGroups()`: the playlists marked "keep together in SMART".
    fn companion_groups(&self) -> Vec<Vec<String>>;
    /// `learnFromHabits()`.
    fn learn_from_habits(&self) -> bool;
    /// `library()`: SMART's library (shared: an app keeps it between presses).
    fn library(&self) -> Arc<[TrackDescriptor]>;
    /// `personalModel(library)`: the listener's evidence over `library`; `None` without one.
    fn personal_model(&mut self, library: &[TrackDescriptor]) -> Option<Arc<PersonalModel>>;
    /// `favourites().keys`: the hearts, in the favourites' order.
    fn favourites(&self) -> Vec<String>;
    /// `useFavourites()`.
    fn use_favourites(&self) -> bool;
    /// `personalPlaylists()`: the unmarked playlists.
    fn personal_playlists(&self) -> Vec<Vec<String>>;
    /// `personalArtistTerm`.
    fn personal_artist_term(&self) -> bool {
        true
    }
    /// `smartHistoryFor(history, current, clock)`: the history projected for the engine with the
    /// current track appended.
    fn smart_history(&mut self, current: &TrackDescriptor) -> Vec<SmartHistoryEvent>;
}

/// `EngineNextTrackChooser`'s plan state. Callers serialise access (`&mut self` stands for the
/// Kotlin mutex).
#[derive(Debug, Default)]
pub struct EngineNextTrackChooser {
    personal_changed: Arc<Mutex<Vec<String>>>,
    planned: VecDeque<(usize, String)>,
    expected_next: Option<String>,
    served_after: Option<String>,
    expected_preceding_ids: Vec<String>,
    planned_with_groups: Vec<Vec<String>>,
    last_served: Option<Served>,
}

/// The row served last, and `served_after` as it was before it.
#[derive(Debug)]
struct Served {
    index: usize,
    id: String,
    served_after_before: Option<String>,
}

impl EngineNextTrackChooser {
    /// A chooser with no plan.
    pub fn new() -> EngineNextTrackChooser {
        EngineNextTrackChooser::default()
    }

    /// The rows the personal term changed in the latest plan.
    pub fn personal_changed(&self) -> Vec<String> {
        self.personal_changed
            .lock()
            .map(|c| c.clone())
            .unwrap_or_default()
    }

    /// The track `id`, served last, did not join the queue (it had changed meanwhile): it is the
    /// plan's next one again, after the same track.
    pub fn declined(&mut self, id: &str) {
        let Some(served) = self.last_served.take_if(|s| s.id == id) else {
            return;
        };
        self.expected_next = self.served_after.take();
        self.served_after = served.served_after_before;
        self.planned.push_front((served.index, served.id));
    }

    /// `nextPlanned()`: the first planned id still among `candidates`, served.
    fn next_planned(
        &mut self,
        current: &TrackDescriptor,
        recent_ids: &[String],
        candidates: &[&TrackDescriptor],
    ) -> Option<SmartChoice> {
        while let Some((index, id)) = self.planned.pop_front() {
            let Some(chosen) = candidates.iter().copied().find(|t| t.id == id) else {
                continue;
            };
            self.expected_next = Some(chosen.id.clone());
            let served_after_before = self.served_after.replace(current.id.clone());
            self.last_served = Some(Served {
                index,
                id,
                served_after_before,
            });
            let mut preceding: Vec<String> = recent_ids.to_vec();
            preceding.push(current.id.clone());
            let start = preceding.len().saturating_sub(CHAIN_LENGTH);
            self.expected_preceding_ids = preceding[start..].to_vec();
            return Some(SmartChoice {
                track: chosen.clone(),
                plan_position: index + 1,
            });
        }
        None
    }

    /// `choose(current, recentIds, candidates)`: the next track, or `None` when SMART abstains.
    /// The candidates may be lent (`&TrackDescriptor`): none is copied for the plan.
    pub fn choose<T: Borrow<TrackDescriptor>>(
        &mut self,
        planner: &mut dyn QueuePlanner,
        inputs: &mut dyn ChooserInputs,
        current: &TrackDescriptor,
        recent_ids: &[String],
        candidates: &[T],
    ) -> Option<SmartChoice> {
        let candidates: Vec<&TrackDescriptor> = candidates.iter().map(Borrow::borrow).collect();
        let candidates = candidates.as_slice();
        // What was served before and not declined was taken.
        self.last_served = None;
        let same_queue = continues_smart_plan(&self.expected_preceding_ids, recent_ids);
        let on_plan = self.expected_next.as_deref() == Some(current.id.as_str())
            || self.served_after.as_deref() == Some(current.id.as_str());
        if self.expected_next.is_some() && (!on_plan || !same_queue) {
            self.planned.clear();
        }
        let groups = inputs.companion_groups();
        if groups != self.planned_with_groups {
            self.planned_with_groups = groups.clone();
            self.planned.clear();
        }
        if let Some(choice) = self.next_planned(current, recent_ids, candidates) {
            return Some(choice);
        }
        if !candidates.is_empty() {
            let _s = crate::stage::t("chooser history+library");
            let events = inputs.smart_history(current);
            let personal = if inputs.learn_from_habits() {
                let mut library = inputs.library();
                if library.is_empty() {
                    let mut own: Vec<TrackDescriptor> =
                        candidates.iter().map(|&t| t.clone()).collect();
                    own.push(current.clone());
                    library = own.into();
                }
                inputs.personal_model(&library).map(|model| {
                    let hearts = if inputs.use_favourites() {
                        let mut seen = std::collections::HashSet::new();
                        inputs
                            .favourites()
                            .into_iter()
                            .filter(|id| seen.insert(id.clone()))
                            .map(TrackId::new)
                            .collect()
                    } else {
                        Vec::new()
                    };
                    let playlists = inputs
                        .personal_playlists()
                        .into_iter()
                        .map(|p| {
                            let mut seen = std::collections::HashSet::new();
                            p.into_iter()
                                .filter(|id| seen.insert(id.clone()))
                                .map(TrackId::new)
                                .collect()
                        })
                        .collect();
                    let sink = Arc::clone(&self.personal_changed);
                    PersonalInputs {
                        model,
                        hearts,
                        playlists,
                        recency: RecencyMode::Novelty,
                        on_personal_changed: Some(Arc::new(move |ids: &[TrackId]| {
                            if let Ok(mut c) = sink.lock() {
                                *c = ids.iter().map(|id| id.0.to_string()).collect();
                            }
                        })),
                        artist_term: inputs.personal_artist_term(),
                    }
                })
            } else {
                None
            };
            drop(_s);
            if let Ok(mut c) = self.personal_changed.lock() {
                c.clear();
            }
            let plan = planner.continue_smart_queue(
                current,
                candidates,
                CHAIN_LENGTH as i32,
                &events,
                &groups,
                recent_ids,
                personal,
            );
            self.planned = plan.ids.into_iter().enumerate().collect();
            self.served_after = None;
        }
        if let Some(choice) = self.next_planned(current, recent_ids, candidates) {
            return Some(choice);
        }
        self.expected_next = None;
        self.served_after = None;
        self.expected_preceding_ids = Vec::new();
        None
    }
}
