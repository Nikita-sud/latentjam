// Copyright (c) 2026 LatentJam Project
// SPDX-License-Identifier: Apache-2.0

//! The journey order checked against the golden (test support).
//!
//! A traced call's trace gives each pick's `position`, its index in the chain before
//! `JourneySequencer.order`; the call's `out.ids` are the order after it. So the chain is the
//! picks sorted by position, and the port must turn it into `out.ids`.
//!
//! Two checks per call:
//!
//! * **structural**: in every window of [`WINDOW_SIZE`], the same tracks, the last one in place,
//!   and the first one too unless the walk continued from the seed;
//! * **exact**: `JourneySequencer::order` over a rebuilt snapshot equals `out.ids`. The snapshot
//!   is rebuilt as `DefaultSimilarityEngine.snapshotLocked` builds it: every track the engine
//!   knows (`knownTracks`, in insertion order across the scenario's calls) with a current audio
//!   row, the audio rows normalised and kept as halves, the text rows normalised, descriptors
//!   from the knowledge pack or `ArtistAdapter` (foreign-script pack entities take the adapter's
//!   guess), centred as `SmartSnapshot.build` centres them.
//!
//! Two things are not reconstructable exactly here and are bracketed instead:
//!
//! * `sharesArtistWith` reads `TrackMeta.artists`, which `ArtistSets.parse` builds (not ported
//!   in this crate yet). The check runs with two stand-ins, [`ArtistRule::SameCredit`] (fewer
//!   shared artists than any credit parser finds, short of case folding) and
//!   [`ArtistRule::CreditParts`] (credits split at common separators, more), and reports both.
//! * `continuedFrom`: the seed's row is passed only when a stored walk resumed (engine state the
//!   golden does not record), so a top-up is tried without and with it.

use std::collections::{HashMap, HashSet};

use lj_analysis::index::VectorTable;
use lj_analysis::store::StoredRow;
use lj_analysis::text::{foreign_entity, ArtistKnowledge, EntityIndex, KnowledgePack};

use super::artist_adapter::ArtistAdapter;
use super::inputs::{read_vectors, VectorFile};
use super::model::{CallKind, TrackDescriptor};
use super::stream::{Library, ResolvedCall, ScenarioReplay};
use super::{Golden, Result};
use crate::chain::journey::WINDOW_SIZE;
use crate::chain::reference_space::{ReferenceSpace, ReferenceTrack, AUDIO_DIM, TEXT_DIM};
use crate::chain::{CompanionMembership, CompanionWeights, JourneySequencer};

/// How the stand-in decides that two tracks share an artist (`TrackMeta.sharesArtistWith`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum ArtistRule {
    /// The whole credit, trimmed and lower-cased, is the only key.
    SameCredit,
    /// The whole credit and its parts split at `,` `;` `/` `&` `+` and the words `and`, `feat.`,
    /// `feat`, `ft.`, `vs`, `vs.`, `with`, `x`, each trimmed and lower-cased.
    CreditParts,
}

/// The stand-in's artist keys of a credit (see [`ArtistRule`]).
pub fn artist_keys(artist: Option<&str>, rule: ArtistRule) -> Vec<String> {
    let Some(credit) = artist.map(str::trim).filter(|a| !a.is_empty()) else {
        return Vec::new();
    };
    let whole = credit.to_lowercase();
    let mut keys = vec![whole.clone()];
    if rule == ArtistRule::CreditParts {
        let mut parts: Vec<String> = Vec::new();
        let mut part: Vec<&str> = Vec::new();
        let marked: String = whole
            .chars()
            .map(|c| {
                if matches!(c, ',' | ';' | '/' | '&' | '+') {
                    '\u{1}'
                } else {
                    c
                }
            })
            .collect();
        for word in marked.split(' ') {
            for (i, piece) in word.split('\u{1}').enumerate() {
                if i > 0 {
                    parts.push(part.join(" "));
                    part.clear();
                }
                if matches!(
                    piece,
                    "and" | "feat." | "feat" | "ft." | "vs" | "vs." | "with" | "x"
                ) {
                    parts.push(part.join(" "));
                    part.clear();
                } else if !piece.is_empty() {
                    part.push(piece);
                }
            }
        }
        parts.push(part.join(" "));
        for p in parts {
            let p = p.trim().to_string();
            if !p.is_empty() && !keys.contains(&p) {
                keys.push(p);
            }
        }
    }
    keys
}

/// The assets the descriptors come from.
pub struct DescriptorSource {
    knowledge: ArtistKnowledge,
    adapter: Option<ArtistAdapter>,
}

impl DescriptorSource {
    /// The shipped pack, entity index and adapter from `lj_analysis::assets::models_dir()`;
    /// `None` when the pack or the index is missing.
    pub fn shipped() -> Option<DescriptorSource> {
        let dir = lj_analysis::assets::models_dir();
        let pack = KnowledgePack::parse(std::fs::read(dir.join("artist_knowledge.bin")).ok()?)?;
        let entities =
            EntityIndex::parse(std::fs::read(dir.join("music_entities_250k.bin")).ok()?)?;
        let adapter = std::fs::read(dir.join("artist_adapter.bin"))
            .ok()
            .and_then(|b| ArtistAdapter::parse(&b));
        Some(DescriptorSource {
            knowledge: ArtistKnowledge::new(Some(entities), Some(pack)),
            adapter,
        })
    }

    /// Whether the adapter loaded.
    pub fn has_adapter(&self) -> bool {
        self.adapter.is_some()
    }

    /// The `descriptorOf` of `DefaultSimilarityEngine.snapshotLocked` for a known track with text
    /// row `text`: a foreign-script pack entity takes the adapter's guess; otherwise the pack's
    /// descriptor, else the adapter's guess.
    pub fn descriptor(
        &self,
        track: &TrackDescriptor,
        text: Option<&[f32]>,
    ) -> (Option<Vec<f32>>, DescriptorFrom) {
        let artist = track.artist.as_deref();
        let primary = track.artists.first().map(String::as_str);
        let foreign = self
            .knowledge
            .facts(artist, primary)
            .is_some_and(|f| foreign_entity(f.language, track.title.as_deref()));
        let adapter = || text.and_then(|t| self.adapter.as_ref().and_then(|a| a.descriptor(t)));
        if foreign {
            return (adapter(), DescriptorFrom::Adapter);
        }
        match self.knowledge.descriptor(artist, primary) {
            Some(d) => (Some(d), DescriptorFrom::Pack),
            None => (adapter(), DescriptorFrom::Adapter),
        }
    }
}

/// Where a descriptor came from.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum DescriptorFrom {
    /// The knowledge pack.
    Pack,
    /// `ArtistAdapter` (or nothing when there was no text row).
    Adapter,
}

/// The rows of one library folder, prepared once: audio (normalised, halves), text (normalised)
/// and descriptors per track.
pub struct PreparedLibrary {
    audio: HashMap<String, Vec<f32>>,
    text: HashMap<String, Vec<f32>>,
    descriptors: HashMap<String, Option<Vec<f32>>>,
    /// Descriptors from the pack.
    pub from_pack: usize,
    /// Descriptors from the adapter.
    pub from_adapter: usize,
}

impl PreparedLibrary {
    /// Reads the scenario's audio and text files and computes every descriptor.
    pub fn prepare(
        golden: &Golden,
        replay: &ScenarioReplay,
        source: &DescriptorSource,
    ) -> Result<PreparedLibrary> {
        let s = &replay.scenario;
        let audio_file = read_vectors(golden, &s.files.audio.path, &s.files.audio.version)?;
        let text_file = read_vectors(golden, &s.files.text.path, &s.files.text.version)?;
        let audio = stored_rows(&replay.library, &audio_file, AUDIO_DIM, true, true);
        let text = stored_rows(&replay.library, &text_file, TEXT_DIM, false, false);
        let mut descriptors = HashMap::with_capacity(replay.library.tracks.len());
        let (mut from_pack, mut from_adapter) = (0, 0);
        for t in &replay.library.tracks {
            let (d, from) = source.descriptor(t, text.get(&t.id).map(Vec::as_slice));
            match from {
                DescriptorFrom::Pack => from_pack += 1,
                DescriptorFrom::Adapter => from_adapter += 1,
            }
            descriptors.insert(t.id.clone(), d);
        }
        Ok(PreparedLibrary {
            audio,
            text,
            descriptors,
            from_pack,
            from_adapter,
        })
    }
}

/// The rows an in-memory index holds after restoring `file`: normalised again on the way in
/// (`InMemoryVectorIndex`), kept as halves when `half`; only rows of current identity when
/// `current_only` (the audio index drops stale ones).
fn stored_rows(
    library: &Library,
    file: &VectorFile,
    dim: usize,
    half: bool,
    current_only: bool,
) -> HashMap<String, Vec<f32>> {
    let mut table = VectorTable::new(dim, half);
    let rows: Vec<&StoredRow> = if current_only {
        library
            .current_audio_rows(file)
            .into_iter()
            .map(|(_, r)| r)
            .collect()
    } else {
        file.rows.iter().collect()
    };
    let mut out = HashMap::with_capacity(rows.len());
    for r in rows {
        if table.upsert(&r.id, &r.vector).is_ok() {
            if let Some(v) = table.vector(&r.id) {
                out.insert(r.id.clone(), v);
            }
        }
    }
    out
}

/// What one call's check found.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CallCheck {
    /// The call's `seq`.
    pub seq: i64,
    /// Its kind.
    pub kind: CallKind,
    /// Whether it had companion groups.
    pub companions: bool,
    /// Whether the artist term was on (`artistRunPenalty > 0`).
    pub artist_term: bool,
    /// Every window keeps its tracks and its last (and, without `from`, first) track.
    pub structural: bool,
    /// The structural check needed the continued-walk exemption of the first pick.
    pub structural_needs_from: bool,
    /// Exact under [`ArtistRule::SameCredit`]: `Some(false)` without `from`, `Some(true)` with it,
    /// `None` when neither matched.
    pub exact_same_credit: Option<bool>,
    /// Exact under [`ArtistRule::CreditParts`], likewise.
    pub exact_credit_parts: Option<bool>,
    /// Why the exact check could not run, if it could not.
    pub skipped: Option<String>,
}

/// Every traced call of `replay` that has a full trace, checked; the exact check only with
/// `prepared` rows.
pub fn check_scenario(
    replay: &ScenarioReplay,
    prepared: Option<&PreparedLibrary>,
) -> Vec<CallCheck> {
    let mut traces: HashMap<i64, Vec<(i32, &str)>> = HashMap::new();
    for t in &replay.traces {
        traces.entry(t.seq).or_default().push((t.position, &t.pick));
    }
    let library = &replay.library;
    let mut known: Vec<usize> = Vec::new();
    let mut is_known = vec![false; library.tracks.len()];
    let mut spaces: Option<(usize, ReferenceSpace, ReferenceSpace)> = None;
    let mut out = Vec::new();
    for call in &replay.calls {
        // rememberTracks: the call's library joins the known tracks, in its order.
        for &row in &call.library_rows {
            if !is_known[row] {
                is_known[row] = true;
                known.push(row);
            }
        }
        let Some(mut picks) = traces.remove(&call.call.seq) else {
            continue;
        };
        picks.sort();
        if picks.len() != call.call.out.ids.len() {
            continue;
        }
        let chain: Vec<&str> = picks.iter().map(|p| p.1).collect();
        let expected: Vec<&str> = call.call.out.ids.iter().map(String::as_str).collect();
        let (structural, needs_from) = structural_check(&chain, &expected);
        let mut check = CallCheck {
            seq: call.call.seq,
            kind: call.call.kind,
            companions: !call.call.companion_groups.is_empty(),
            artist_term: replay.scenario.engine_config.artist_run_penalty > 0.0,
            structural,
            structural_needs_from: needs_from,
            exact_same_credit: None,
            exact_credit_parts: None,
            skipped: None,
        };
        match prepared {
            None => check.skipped = Some("no descriptor assets".into()),
            Some(p) => {
                if spaces.as_ref().is_none_or(|(n, _, _)| *n != known.len()) {
                    let strict =
                        build_space(library, &known, &is_known, call, p, ArtistRule::SameCredit);
                    let loose =
                        build_space(library, &known, &is_known, call, p, ArtistRule::CreditParts);
                    spaces = match (strict, loose) {
                        (Some(a), Some(b)) => Some((known.len(), a, b)),
                        _ => None,
                    };
                }
                match &spaces {
                    None => check.skipped = Some("no usable snapshot rows".into()),
                    Some((_, strict, loose)) => {
                        check.exact_same_credit = exact(replay, call, strict, &chain, &expected);
                        check.exact_credit_parts = exact(replay, call, loose, &chain, &expected);
                    }
                }
            }
        }
        out.push(check);
    }
    out
}

/// The snapshot stand-in over the known tracks, in insertion order, then any history track the
/// engine does not know (no metadata, no descriptor), as `snapshotLocked` appends them.
fn build_space(
    library: &Library,
    known: &[usize],
    is_known: &[bool],
    call: &ResolvedCall,
    prepared: &PreparedLibrary,
    rule: ArtistRule,
) -> Option<ReferenceSpace> {
    let mut tracks = Vec::with_capacity(known.len());
    for &row in known {
        let t = &library.tracks[row];
        let Some(audio) = prepared.audio.get(&t.id) else {
            continue;
        };
        let mut r = ReferenceTrack::new(t.id.clone(), audio.clone());
        r.text = prepared.text.get(&t.id).cloned();
        r.descriptor = prepared.descriptors.get(&t.id).cloned().flatten();
        r.artists = artist_keys(t.artist.as_deref(), rule);
        tracks.push(r);
    }
    let mut seen_history = HashSet::new();
    for e in call.history() {
        let id = e.track_id.as_str();
        if !seen_history.insert(id) || library.row_of(id).is_some_and(|row| is_known[row]) {
            continue;
        }
        if let Some(audio) = prepared.audio.get(id) {
            let mut r = ReferenceTrack::new(id.to_string(), audio.clone());
            r.text = prepared.text.get(id).cloned();
            tracks.push(r);
        }
    }
    ReferenceSpace::build(tracks)
}

/// `JourneySequencer.order` as `DefaultSimilarityEngine` calls it (judged scoring, so the
/// companions and `togetherCost = 1` join when the call has groups), without and with the seed
/// as `from`: `Some(false)` / `Some(true)` for whichever gives `expected`, `None` for neither.
fn exact(
    replay: &ScenarioReplay,
    call: &ResolvedCall,
    space: &ReferenceSpace,
    chain: &[&str],
    expected: &[&str],
) -> Option<bool> {
    let rows: Vec<usize> = chain
        .iter()
        .map(|id| space.row_of(id))
        .collect::<Option<_>>()?;
    let expected_rows: Vec<usize> = expected
        .iter()
        .map(|id| space.row_of(id))
        .collect::<Option<_>>()?;
    let config = &replay.scenario.engine_config;
    let ids: Vec<&str> = space.tracks().iter().map(|t| t.id.as_str()).collect();
    let companions = if call.call.companion_groups.is_empty() || !config.judged_scoring {
        None
    } else {
        Some(CompanionMembership::build(
            &ids,
            &call.call.companion_groups,
        ))
    };
    let together = if companions.is_some() { 1.0 } else { 0.0 };
    let run = |from: Option<usize>| {
        JourneySequencer::order(
            space,
            &rows,
            from,
            config.artist_run_penalty,
            companions.as_ref().map(|c| c as &dyn CompanionWeights),
            together,
        )
    };
    if run(None) == expected_rows {
        return Some(false);
    }
    if call.call.kind == CallKind::ContinueSmartQueue {
        if let Some(seed) = space.row_of(&call.call.seed) {
            if run(Some(seed)) == expected_rows {
                return Some(true);
            }
        }
    }
    None
}

/// Every window keeps its tracks and its last track, and its first unless the walk continued
/// (only window 0's first may move then). Returns (passes, needed the exemption).
pub fn structural_check(chain: &[&str], expected: &[&str]) -> (bool, bool) {
    if chain.len() != expected.len() {
        return (false, false);
    }
    let mut needs_from = false;
    for (w, (a, b)) in chain
        .chunks(WINDOW_SIZE)
        .zip(expected.chunks(WINDOW_SIZE))
        .enumerate()
    {
        let mut sa = a.to_vec();
        let mut sb = b.to_vec();
        sa.sort_unstable();
        sb.sort_unstable();
        if sa != sb {
            return (false, false);
        }
        if a.len() < 4 {
            if a != b && w > 0 {
                return (false, false);
            }
            continue;
        }
        if a[a.len() - 1] != b[b.len() - 1] {
            return (false, false);
        }
        if a[0] != b[0] {
            if w == 0 {
                needs_from = true;
            } else {
                return (false, false);
            }
        }
    }
    (true, needs_from)
}
