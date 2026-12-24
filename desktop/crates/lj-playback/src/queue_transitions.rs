// Copyright (c) 2026 LatentJam Project
// SPDX-License-Identifier: Apache-2.0

//! Pure queue rules shared by the player back ends: splices, resume plans, source-order
//! bookkeeping, SMART history windows, shuffle permutations, load and error-recovery walks.
//! Port of `PlaybackQueueTransitions.kt`.

use std::collections::{HashMap, HashSet};

use crate::model::{
    RepeatMode, ShuffleMode, TrackDescriptor, TrackId, PREVIOUS_RESTART_THRESHOLD_MS,
};

/// A queue reorder together with the row that must remain current.
#[derive(Clone, Debug, PartialEq)]
pub struct PlaybackQueueOrder {
    pub tracks: Vec<TrackDescriptor>,
    pub current_index: i32,
}

/// Non-current rows to splice around a player's already-loaded current item.
#[derive(Clone, Debug, PartialEq)]
pub struct PlaybackQueueSplice {
    pub before_current: Vec<TrackDescriptor>,
    pub current: TrackDescriptor,
    pub after_current: Vec<TrackDescriptor>,
}

/// Plans a playlist replacement that never removes or reloads the current media item, so its
/// decoder state, position and play-when-ready survive while SMART's queue is exchanged for
/// source order (or the other way round). None when the current index is not a row.
pub fn playback_queue_splice(order: &PlaybackQueueOrder) -> Option<PlaybackQueueSplice> {
    let i = index_in(order.current_index, order.tracks.len())?;
    Some(PlaybackQueueSplice {
        before_current: order.tracks[..i].to_vec(),
        current: order.tracks[i].clone(),
        after_current: order.tracks[i + 1..].to_vec(),
    })
}

/// Physical permutation installed after the persisted ON traversal is materialised as the queue.
pub fn restored_on_identity_traversal(queue_size: i32) -> Vec<i32> {
    (0..queue_size.max(0)).collect()
}

/// Keeps the exact occurrence after filtering; if it was removed, selects the next surviving row.
pub fn retained_queue_index(
    rows: &[TrackDescriptor],
    current_index: i32,
    retained_ids: &HashSet<TrackId>,
) -> i32 {
    let remaining = rows.iter().filter(|r| retained_ids.contains(&r.id)).count() as i32;
    if remaining == 0 {
        return -1;
    }
    let take = current_index.clamp(0, rows.len() as i32) as usize;
    let preceding = rows[..take]
        .iter()
        .filter(|r| retained_ids.contains(&r.id))
        .count() as i32;
    preceding.min(remaining - 1)
}

/// The row playback goes to when its own is taken out of the queue, and whether it plays there.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct RowAfterRemoval {
    pub index: i32,
    pub keeps_playing: bool,
}

/// Taking the playing row out of the queue behaves like that track ending. With a row after it,
/// that row now lies in its place and plays. With none, the queue has ended: under repeat-all it
/// starts over at the first row, otherwise it stops, resting on the last row that is left (it used
/// to start that row from 0:00, so removing the last playing track brought the one before back).
///
/// `survivors_before` is how many staying rows lay before the removed one (also where the row after
/// it now lies); `size_after` is the queue's size once it is gone (at least 1).
pub fn row_after_removing_current(
    size_after: i32,
    survivors_before: i32,
    repeat_all: bool,
) -> RowAfterRemoval {
    if survivors_before < size_after {
        RowAfterRemoval {
            index: survivors_before.max(0),
            keeps_playing: true,
        }
    } else if repeat_all {
        RowAfterRemoval {
            index: 0,
            keeps_playing: true,
        }
    } else {
        RowAfterRemoval {
            index: size_after.wrapping_sub(1).max(0),
            keeps_playing: false,
        }
    }
}

/// The row (as the queue shows it before the removal) a player is sent to before its own row goes.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct MoveBeforeRemoval {
    pub row: i32,
    pub keeps_playing: bool,
}

/// For a player that moves on by itself when its current row is removed (Media3): the move to make
/// first where its own would be wrong; None where its own is right. Its own follows its "next row",
/// which under repeat one is the removed row itself, and after the last row without repeat-all is
/// none: it then ends resting on the first row, so removing the playing track stopped the music and
/// showed the first track. The row is the one [`row_after_removing_current`] names.
///
/// `current` is the playing row among `size` rows; `removed` says which of them go.
pub fn move_before_removing_current(
    size: i32,
    current: i32,
    removed: impl Fn(i32) -> bool,
    repeat: RepeatMode,
) -> Option<MoveBeforeRemoval> {
    if !(0..size).contains(&current) || !removed(current) {
        return None;
    }
    if let Some(next) = (current + 1..size).find(|&i| !removed(i)) {
        return if repeat == RepeatMode::One {
            Some(MoveBeforeRemoval {
                row: next,
                keeps_playing: true,
            })
        } else {
            None
        };
    }
    if repeat == RepeatMode::All {
        return None;
    }
    let last = (0..current).rev().find(|&i| !removed(i))?;
    Some(MoveBeforeRemoval {
        row: last,
        keeps_playing: false,
    })
}

/// Complete launch-resume inputs shared by the player back ends.
#[derive(Clone, Debug, PartialEq)]
pub struct PlaybackResumePlan {
    pub live_queue: Vec<TrackDescriptor>,
    pub source_queue: Vec<TrackDescriptor>,
    pub current_index: i32,
    pub smart_continuation_ids: HashSet<TrackId>,
    pub smart_plan_positions: HashMap<TrackId, i32>,
}

/// Keeps a persisted SMART queue separate from its canonical source during launch restore.
///
/// Sessions written before source persistence pass `None` for `source_queue` and fall back to the
/// live queue. An explicitly empty source stays empty, so deleting every original playlist row
/// cannot turn a generated SMART tail into the new source. Both lists are copied.
pub fn playback_resume_plan(
    live_queue: &[TrackDescriptor],
    current_index: i32,
    source_queue: Option<&[TrackDescriptor]>,
    smart_continuation_ids: &HashSet<TrackId>,
    smart_plan_positions: &HashMap<TrackId, i32>,
) -> PlaybackResumePlan {
    let stable_live = live_queue.to_vec();
    let stable_source = match source_queue {
        Some(source) => source.to_vec(),
        None => stable_live.clone(),
    };
    // Row labels describe the saved live queue only: a deleted or source-only row keeps none.
    let live_ids: HashSet<&TrackId> = stable_live.iter().map(|t| &t.id).collect();
    let current_index = if stable_live.is_empty() {
        -1
    } else {
        current_index.clamp(0, stable_live.len() as i32 - 1)
    };
    let smart_continuation_ids = smart_continuation_ids
        .iter()
        .filter(|id| live_ids.contains(id))
        .cloned()
        .collect();
    let smart_plan_positions = smart_plan_positions
        .iter()
        .filter(|(id, _)| live_ids.contains(id))
        .map(|(id, p)| (id.clone(), *p))
        .collect();
    PlaybackResumePlan {
        live_queue: stable_live,
        source_queue: stable_source,
        current_index,
        smart_continuation_ids,
        smart_plan_positions,
    }
}

/// Restores source order without inventing a different current track.
///
/// A manual or SMART-generated current item need not belong to `source`. Then it stays at the
/// playhead and the source follows it; coercing a missing lookup to index zero would make state
/// claim the first source row while the back end keeps playing `current`.
pub fn source_order_keeping_current(
    source: &[TrackDescriptor],
    current: &TrackDescriptor,
) -> PlaybackQueueOrder {
    match source.iter().position(|t| t.id == current.id) {
        Some(i) => PlaybackQueueOrder {
            tracks: source.to_vec(),
            current_index: i as i32,
        },
        None => {
            let mut tracks = Vec::with_capacity(source.len() + 1);
            tracks.push(current.clone());
            tracks.extend(source.iter().filter(|t| t.id != current.id).cloned());
            PlaybackQueueOrder {
                tracks,
                current_index: 0,
            }
        }
    }
}

/// The two user-facing ways to extend the durable OFF/ON source queue.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum SourceQueueInsertion {
    PlayNext,
    Append,
}

/// Incorporates a manual queue command into the source order future mode changes use.
///
/// Play Next inserts a new row after the current source row (or appends when current is external);
/// Add to Queue appends it. An id already present is a no-op: one queue row is one track identity,
/// otherwise SMART-to-OFF reconstruction could manufacture duplicates. The source comes back with
/// duplicate ids removed (first occurrence kept).
pub fn source_queue_after_manual_insert(
    source: &[TrackDescriptor],
    current_id: Option<&TrackId>,
    track: &TrackDescriptor,
    insertion: SourceQueueInsertion,
) -> Vec<TrackDescriptor> {
    source_queue_after_manual_inserts(source, current_id, std::slice::from_ref(track), insertion)
}

/// [`source_queue_after_manual_insert`] for several tracks at once, which stay in their order.
pub fn source_queue_after_manual_inserts(
    source: &[TrackDescriptor],
    current_id: Option<&TrackId>,
    tracks: &[TrackDescriptor],
    insertion: SourceQueueInsertion,
) -> Vec<TrackDescriptor> {
    let mut seen = HashSet::new();
    let mut new = |t: &&TrackDescriptor| seen.insert(t.id.clone());
    let mut stable: Vec<TrackDescriptor> = source.iter().filter(&mut new).cloned().collect();
    let added: Vec<TrackDescriptor> = tracks.iter().filter(&mut new).cloned().collect();
    let current_index = current_id.and_then(|id| stable.iter().position(|t| &t.id == id));
    let insert_at = match current_index {
        Some(i) if insertion == SourceQueueInsertion::PlayNext => i + 1,
        _ => stable.len(),
    };
    stable.splice(insert_at..insert_at, added);
    stable
}

/// Applies a visible queue reorder to the canonical source. Under OFF every visible row is the
/// source, so its new order is adopted; ON shows a shuffled traversal and SMART generated rows,
/// so neither may rewrite the natural source order.
pub fn source_queue_after_visible_reorder(
    source: &[TrackDescriptor],
    visible_queue: &[TrackDescriptor],
    mode: ShuffleMode,
) -> Vec<TrackDescriptor> {
    match mode {
        ShuffleMode::On | ShuffleMode::Smart => source.to_vec(),
        ShuffleMode::Off => visible_queue.to_vec(),
    }
}

/// The traversal through the current row (the shuffle history kept when SMART takes over), or
/// nothing when the current row cannot be resolved. Uses the traversal, not physical indices:
/// truncating physical indices forgets played rows or keeps future rows as fake history.
pub fn traversal_history_through_current<T: Clone>(rows: &[T], current_row_index: i32) -> Vec<T> {
    match index_in(current_row_index, rows.len()) {
        Some(i) => rows[..=i].to_vec(),
        None => Vec::new(),
    }
}

/// What entering SMART keeps of the outgoing queue, and therefore bans from being recommended
/// (everything queued is excluded from the candidate pool). Bounded to the immediate window
/// whatever the outgoing mode: rows above the current one are usually not played history (the
/// source layout under OFF, a fresh permutation under ON), and keeping them bloated the queue to
/// library size and barred those rows from recommendation for the session.
pub fn smart_retained_history<T: Clone>(
    traversal: &[T],
    current_row_index: i32,
    recent_window: i32,
) -> Vec<T> {
    let history = traversal_history_through_current(traversal, current_row_index);
    let n = recent_window.wrapping_add(1);
    assert!(n >= 0, "Requested element count {n} is less than zero.");
    let skip = history.len().saturating_sub(n as usize);
    history[skip..].to_vec()
}

/// Drops only the unplayed SMART future when recommendation policy changes. A missing back-end
/// index still keeps the first queued seed: a non-empty SMART queue always has one current-or-cued
/// row, and invalidation must never leave an empty transport.
pub fn smart_history_through_current<T: Clone>(rows: &[T], current_row_index: i32) -> Vec<T> {
    if rows.is_empty() {
        return Vec::new();
    }
    let keep_through = index_in(current_row_index, rows.len()).unwrap_or(0);
    rows[..=keep_through].to_vec()
}

/// The last row a SMART policy change keeps: the current one, or, while rows of a curated start are
/// still ahead, the last of them (the listener chose those rows; a moved slider must not delete the
/// rest of a For You row). `curated_tail_id` is the curated start's last row id; `id_at` reads a
/// row's id.
pub fn smart_future_keep_through<'a>(
    row_count: i32,
    current_row_index: i32,
    curated_tail_id: Option<&str>,
    id_at: impl Fn(i32) -> &'a str,
) -> i32 {
    let current = if (0..row_count).contains(&current_row_index) {
        current_row_index
    } else {
        0
    };
    let Some(tail) = curated_tail_id else {
        return current;
    };
    let mut index = row_count.wrapping_sub(1);
    while index > current {
        if id_at(index) == tail {
            return index;
        }
        index -= 1;
    }
    current
}

/// The rows a SMART policy change removes, as indices of `ids` from the last one down (so each stays
/// valid while the ones after it go): every row after `keep_through` except those the listener put
/// in the queue by hand (Play next, Add to queue, a row they moved). A policy change says what SMART
/// plans from here on; it does not take back what the listener asked to hear.
pub fn smart_future_rows_to_drop<S: AsRef<str>>(
    ids: &[S],
    keep_through: i32,
    queued_by_hand: impl Fn(&str) -> bool,
) -> Vec<i32> {
    let first = keep_through.wrapping_add(1);
    let mut out = Vec::new();
    let mut index = ids.len() as i32 - 1;
    while index >= first {
        if !queued_by_hand(ids[index as usize].as_ref()) {
            out.push(index);
        }
        index -= 1;
    }
    out
}

/// Whether a restored or active SMART queue is short enough to need another chooser call.
pub fn smart_queue_needs_top_up(queue_size: i32, current_index: i32, lookahead: i32) -> bool {
    queue_size > 0
        && (0..queue_size).contains(&current_index)
        && queue_size - 1 - current_index < lookahead.max(1)
}

/// Bounded forward recovery candidates after a back end fails its current media item. The failed
/// item is never returned; repeat-all may wrap, but every other row appears at most once, so a
/// queue of only unreadable files cannot loop forever. `traversal_order` None is natural order
/// (Kotlin's default argument); an order that is not a permutation also falls back to natural.
pub fn playback_error_recovery_traversal(
    queue_size: i32,
    failed_index: i32,
    repeat_all: bool,
    traversal_order: Option<&[i32]>,
) -> Vec<i32> {
    // Kotlin builds the default `IntArray(queueSize)` before the body runs.
    assert!(
        traversal_order.is_some() || queue_size >= 0,
        "NegativeArraySizeException: {queue_size}"
    );
    if queue_size <= 1 || !(0..queue_size).contains(&failed_index) {
        return Vec::new();
    }
    let natural: Vec<i32> = (0..queue_size).collect();
    let stable: &[i32] = match traversal_order {
        Some(order) if is_permutation(order, queue_size) => order,
        _ => &natural,
    };
    let Some(failed_position) = stable.iter().position(|&i| i == failed_index) else {
        return Vec::new();
    };
    let size = queue_size as usize;
    let mut result = Vec::with_capacity(size - 1);
    for offset in 1..size {
        let position = failed_position + offset;
        if position >= size && !repeat_all {
            break;
        }
        result.push(stable[position % size]);
    }
    result
}

/// The next physical row an error chain tries: identities that already failed are skipped, which
/// stays right across row removals and reordering.
pub fn next_playback_error_recovery_index(
    media_ids: &[String],
    failed_index: i32,
    repeat_all: bool,
    traversal_order: &[i32],
    failed_ids: &HashSet<String>,
) -> Option<i32> {
    index_in(failed_index, media_ids.len())?;
    playback_error_recovery_traversal(
        media_ids.len() as i32,
        failed_index,
        repeat_all,
        Some(traversal_order),
    )
    .into_iter()
    .find(|&candidate| !failed_ids.contains(&media_ids[candidate as usize]))
}

/// Source-order replacement needed when a back end leaves shuffle for OFF. SMART owns and truncates
/// the live queue, so clearing a shuffle flag cannot recover the source rows it removed; ON also
/// asks for one, since a restored ON session may have materialised its traversal physically.
pub fn source_order_for_shuffle_transition(
    previous_mode: ShuffleMode,
    requested_mode: ShuffleMode,
    source: &[TrackDescriptor],
    current: Option<&TrackDescriptor>,
) -> Option<PlaybackQueueOrder> {
    match current {
        Some(current)
            if previous_mode != ShuffleMode::Off && requested_mode == ShuffleMode::Off =>
        {
            Some(source_order_keeping_current(source, current))
        }
        _ => None,
    }
}

/// State captured right before SMART's chooser runs.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SmartAppendGuard {
    pub queue_generation: i64,
    pub queue_size: i32,
    pub tail_id: TrackId,
}

/// True only when a recommendation still belongs to the queue it was computed for: a play request,
/// shuffle change, manual edit or eligibility refresh can replace the inputs while it runs.
pub fn can_commit_smart_append(
    mode: ShuffleMode,
    queue_generation: i64,
    queue: &[TrackDescriptor],
    guard: &SmartAppendGuard,
    chosen_id: &TrackId,
) -> bool {
    mode == ShuffleMode::Smart
        && queue_generation == guard.queue_generation
        && queue.len() as i32 == guard.queue_size
        && queue.last().map(|t| &t.id) == Some(&guard.tail_id)
        && !queue.iter().any(|t| &t.id == chosen_id)
}

/// Bounded candidate order for a back-end load attempt. Each row appears at most once, also with
/// `wrap`, so an entirely unreadable queue always ends.
///
/// Panics with "direction must be -1 or 1" for any other direction (Kotlin `require`).
pub fn playback_queue_traversal(
    queue_size: i32,
    start_index: i32,
    direction: i32,
    wrap: bool,
) -> Vec<i32> {
    assert!(
        direction == -1 || direction == 1,
        "direction must be -1 or 1"
    );
    if queue_size <= 0 {
        return Vec::new();
    }
    let in_range = |i: i32| (0..queue_size).contains(&i);
    let restart = if direction > 0 { 0 } else { queue_size - 1 };
    let mut index = start_index;
    if !in_range(index) {
        if !wrap {
            return Vec::new();
        }
        index = restart;
    }
    let mut traversal = Vec::with_capacity(queue_size as usize);
    while (traversal.len() as i32) < queue_size && in_range(index) {
        traversal.push(index);
        index += direction;
        if wrap && !in_range(index) {
            index = restart;
        }
    }
    traversal
}

/// Materialises a back end's linked traversal (`first` plus `next(index)`, as Media3 exposes
/// shuffle) as one bounded permutation. Any malformed chain (out of range, a repeat) falls back to
/// natural order.
pub fn bounded_queue_order(
    queue_size: i32,
    first_index: i32,
    mut next_index: impl FnMut(i32) -> i32,
) -> Vec<i32> {
    if queue_size <= 0 {
        return Vec::new();
    }
    let size = queue_size as usize;
    let mut seen = vec![false; size];
    let mut order = Vec::with_capacity(size);
    let mut index = first_index;
    for position in 0..size {
        if !(0..queue_size).contains(&index) || seen[index as usize] {
            return (0..queue_size).collect();
        }
        seen[index as usize] = true;
        order.push(index);
        if position < size - 1 {
            index = next_index(index);
        }
    }
    order
}

/// A fresh shuffled session has no played prefix: rotate the random path to its selected seed.
/// An invalid order becomes natural order; a missing selection leaves the order as it is.
pub fn shuffle_order_starting_at(
    existing_order: &[i32],
    current_media_item_index: i32,
) -> Vec<i32> {
    let size = existing_order.len();
    let order: Vec<i32> = if is_permutation(existing_order, size as i32) {
        existing_order.to_vec()
    } else {
        (0..size as i32).collect()
    };
    match order.iter().position(|&i| i == current_media_item_index) {
        Some(start) if start > 0 => (0..size).map(|k| order[(start + k) % size]).collect(),
        _ => order,
    }
}

/// Queue rows plus their indices in the player's physical playlist.
#[derive(Clone, Debug, PartialEq)]
pub struct PlaybackQueueSnapshot<T> {
    pub rows: Vec<T>,
    pub media_item_indices: Vec<i32>,
    pub current_row_index: i32,
}

/// Descriptor recovered from a platform session before the app's full library is available.
/// None for a blank media id (Kotlin `isBlank`); a duration of 0 or less becomes unknown.
#[allow(clippy::too_many_arguments)]
pub fn provisional_track_descriptor(
    media_id: &str,
    title: Option<&str>,
    artist: Option<&str>,
    album: Option<&str>,
    genre: Option<&str>,
    duration_ms: Option<i64>,
    audio_uri: Option<&str>,
    artwork_uri: Option<&str>,
    year: Option<i32>,
) -> Option<TrackDescriptor> {
    if media_id.chars().all(is_kotlin_whitespace) {
        return None;
    }
    Some(TrackDescriptor {
        title: title.map(str::to_string),
        artist: artist.map(str::to_string),
        album: album.map(str::to_string),
        genre: genre.map(str::to_string),
        duration_ms: duration_ms.filter(|&d| d > 0),
        audio_uri: audio_uri.map(str::to_string),
        artwork_uri: artwork_uri.map(str::to_string),
        year,
        ..TrackDescriptor::new(TrackId(media_id.to_string()))
    })
}

/// Projects physical playlist entries into the order the transport traverses. `None` entries (and
/// out-of-range indices) are left out together with their media index, which keeps
/// `current_row_index` aligned when an old session holds an id the library no longer resolves.
pub fn playback_queue_snapshot<T: Clone>(
    physical_rows: &[Option<T>],
    traversal_order: &[i32],
    current_media_item_index: i32,
) -> PlaybackQueueSnapshot<T> {
    let mut rows = Vec::with_capacity(physical_rows.len());
    let mut media_item_indices = Vec::with_capacity(physical_rows.len());
    for &media_item_index in traversal_order {
        let row =
            index_in(media_item_index, physical_rows.len()).and_then(|i| physical_rows[i].as_ref());
        if let Some(row) = row {
            rows.push(row.clone());
            media_item_indices.push(media_item_index);
        }
    }
    let current_row_index = media_item_indices
        .iter()
        .position(|&i| i == current_media_item_index)
        .map_or(-1, |p| p as i32);
    PlaybackQueueSnapshot {
        rows,
        media_item_indices,
        current_row_index,
    }
}

/// Extends a valid shuffle permutation so an item appended physically (at index `size`) is
/// traversed next, keeping every other relative position (ExoPlayer's own insert picks a random
/// position, which is not Play Next). With no current item the new index goes last; an invalid
/// order becomes natural order first.
pub fn shuffle_order_appending_next(
    existing_order: &[i32],
    current_media_item_index: i32,
) -> Vec<i32> {
    let size = existing_order.len();
    let mut order: Vec<i32> = if is_permutation(existing_order, size as i32) {
        existing_order.to_vec()
    } else {
        (0..size as i32).collect()
    };
    let insert_at = match order.iter().position(|&i| i == current_media_item_index) {
        Some(p) => p + 1,
        None => size,
    };
    order.insert(insert_at, size as i32);
    order
}

/// Reorders traversal only, keeping physical occurrence indices and the loaded current item.
pub fn shuffle_order_moving_row(
    existing_order: &[i32],
    from_media_item_index: i32,
    to_media_item_index: i32,
) -> Vec<i32> {
    let from = existing_order
        .iter()
        .position(|&i| i == from_media_item_index);
    let to = existing_order
        .iter()
        .position(|&i| i == to_media_item_index);
    let mut out = existing_order.to_vec();
    if let (Some(from), Some(to)) = (from, to) {
        if from != to {
            let moved = out.remove(from);
            out.insert(to, moved);
        }
    }
    out
}

/// Whether a file-player segment was consumed to its end and must restart rather than resume.
pub fn should_restart_consumed_segment(paused_frame: i64, file_length: i64) -> bool {
    file_length >= 0 && paused_frame >= file_length
}

/// A file player's playhead in frames. `played_frames` is what its node reports since the segment
/// began, None when it reports nothing (paused, not rendering yet, or the system stopped the graph
/// under a playing track). `last_rendered_frame` is the last frame it did report since it was cued
/// or paused, None when none: where a stopped graph really is, while `paused_frame` is only where
/// it was last cued or paused. Kept within the file.
pub fn playhead_frame(
    played_frames: Option<i64>,
    segment_start_frame: i64,
    paused_frame: i64,
    last_rendered_frame: Option<i64>,
    file_length: i64,
) -> i64 {
    let frame = match played_frames {
        Some(played) => segment_start_frame.wrapping_add(played),
        None => last_rendered_frame.unwrap_or(paused_frame),
    };
    frame.clamp(0, file_length.max(0))
}

/// What became of loading one queue row into the player.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum RowLoad {
    Loaded,
    /// The file is not there or cannot be read (moved, deleted, damaged).
    Unreadable,
    /// The file is there and this device cannot decode it.
    Unsupported,
    /// The row was never tried: the audio output could not start. Not the row's fault.
    NoOutput,
}

/// Loads the first of `candidates` that opens, with `load`, and says whether one did. A row whose
/// file is at fault is passed over and handed to `unplayable` (with whether its format is the
/// reason). An output that cannot start is no row's fault and every later row would meet it too:
/// that row is loaded once more, paused, and later rows are loaded paused as well, instead of the
/// whole queue being tried and given up one row at a time.
pub fn load_first_playable_row(
    candidates: &[i32],
    auto_play: bool,
    mut load: impl FnMut(i32, bool) -> RowLoad,
    mut unplayable: impl FnMut(i32, bool),
) -> bool {
    let mut play = auto_play;
    for &index in candidates {
        let mut result = load(index, play);
        if result == RowLoad::NoOutput && play {
            play = false;
            result = load(index, false);
        }
        match result {
            RowLoad::Loaded => return true,
            RowLoad::Unreadable => unplayable(index, false),
            RowLoad::Unsupported => unplayable(index, true),
            // Not even a paused cue: nothing a later row could change.
            RowLoad::NoOutput => return false,
        }
    }
    false
}

/// True only for an end or notification callback issued by the still-current playback item.
pub fn is_current_playback_item_generation(expected: i64, current: i64) -> bool {
    expected == current
}

/// Manual Previous follows queue order (repeat-all wraps), or restarts the current row past
/// [`PREVIOUS_RESTART_THRESHOLD_MS`]. -1 when the current index is not a row.
pub fn previous_playback_queue_index(
    queue_size: i32,
    current_index: i32,
    position_ms: i64,
    repeat_mode: RepeatMode,
) -> i32 {
    if !(0..queue_size).contains(&current_index) {
        return -1;
    }
    if position_ms > PREVIOUS_RESTART_THRESHOLD_MS {
        return current_index;
    }
    if current_index > 0 {
        return current_index - 1;
    }
    if repeat_mode == RepeatMode::All {
        queue_size - 1
    } else {
        current_index
    }
}

/// `index` as a usize when it names one of `len` rows.
fn index_in(index: i32, len: usize) -> Option<usize> {
    if index >= 0 && (index as usize) < len {
        Some(index as usize)
    } else {
        None
    }
}

/// Whether `order` holds each of `0 until size` exactly once.
fn is_permutation(order: &[i32], size: i32) -> bool {
    if size < 0 || order.len() != size as usize {
        return false;
    }
    let mut seen = vec![false; order.len()];
    for &i in order {
        if !(0..size).contains(&i) || seen[i as usize] {
            return false;
        }
        seen[i as usize] = true;
    }
    true
}

/// Kotlin's `Char.isWhitespace`: Java whitespace or a space separator. Unlike Rust's
/// `char::is_whitespace` it counts U+001C..U+001F and not U+0085.
fn is_kotlin_whitespace(c: char) -> bool {
    (c.is_whitespace() && c != '\u{85}') || ('\u{1C}'..='\u{1F}').contains(&c)
}

#[cfg(test)]
mod tests;
