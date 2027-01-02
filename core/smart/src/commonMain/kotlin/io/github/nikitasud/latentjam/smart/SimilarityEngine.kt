/*
 * Copyright (c) 2026 LatentJam Project
 * SPDX-License-Identifier: Apache-2.0
 */
package io.github.nikitasud.latentjam.smart

import io.github.nikitasud.latentjam.smart.cluster.LibraryVectorCoverage
import io.github.nikitasud.latentjam.smart.cluster.LibraryVectorRows
import io.github.nikitasud.latentjam.smart.cluster.LibraryVectorSpace
import io.github.nikitasud.latentjam.smart.text.nameKey
import kotlin.time.TimeSource
import kotlinx.coroutines.flow.MutableStateFlow
import kotlinx.coroutines.flow.StateFlow

/**
 * On-device next-track similarity engine ("SMART" shuffle).
 *
 * Given the current listening context, the engine returns the id of the
 * nearest-neighbor track in embedding space: tracks are encoded into
 * fixed-size vectors by a platform [EmbeddingBackend] (a CNN audio encoder in
 * production), stored in a [VectorIndex], and queried by cosine similarity.
 *
 * ### Separation of concerns — the load-bearing contract
 * This interface knows NOTHING about playback. No player, queue,
 * media-session, or media-library type may ever appear in its signatures —
 * only the engine's own value objects ([TrackDescriptor], [ListeningContext],
 * [TrackId], …). Callers observe their playback state machine however they
 * like, project it into a [ListeningContext], and apply the returned
 * [TrackId] to their queue themselves. The engine is a pure
 * question-answering service.
 *
 * ### Threading
 * All suspend functions are main-safe: implementations confine their work
 * (model loading, tensor ops, index scans) to a background dispatcher
 * internally, so calling from a UI-bound coroutine scope is fine and will
 * never jank the Compose UI. Calls are serialized internally — concurrent
 * callers queue rather than interleave.
 *
 * ### Lifecycle
 * `Uninitialized → initialize() → Ready → release() → Uninitialized`. The
 * heavy audio model is NOT part of this transition: it loads lazily inside the
 * first operation that must embed or classify, and a load failure surfaces as
 * that operation's typed error (retried on the next need) rather than as a
 * `Failed` engine — a restored index keeps serving queries regardless. The
 * engine is intended to be a process-wide singleton owned by the DI graph;
 * whoever owns the graph is responsible for calling [release] on teardown.
 */
public interface SimilarityEngine {

    /**
     * Current lifecycle state. Safe to collect or read from any thread;
     * intended for UI ("preparing smart shuffle…") and for gating callers.
     */
    public val state: StateFlow<EngineState>

    /**
     * The track library indexing is analysing right now and since when; null between batches. Lets
     * the UI name a track analysis has been waiting on far too long instead of showing a frozen bar
     * (issue #27).
     */
    public val analysing: StateFlow<TrackInAnalysis?>
        get() = NothingInAnalysis

    /**
     * True while the stored audio index could not be read this session, at launch and on its one retry before
     * indexing: it is kept on disk, nothing is analysed, and the audio vectors it holds are missing until the next
     * launch (or until analysis is rebuilt). Derived state that keeps its identity across sessions (the Map's regions,
     * its refresh state) is then not saved over. Readable from any thread; may lag a change by a moment.
     */
    public val audioIndexUnreadable: Boolean
        get() = false

    /**
     * Restores the persisted vector indexes and loads the queue-chain models
     * (scorer, text encoder). The audio encoder itself is NOT loaded here: it
     * loads lazily inside the first operation that must embed or classify, so
     * a fully indexed library launches without paying tens of MB of ONNX
     * session it may never run.
     *
     * Idempotent: calling while already [EngineState.Ready] returns success
     * immediately. The heavy work happens on the engine's background
     * dispatcher — never call-site's thread.
     *
     * @return success, or a failure whose exception is a [SmartEngineException]
     *   carrying the typed [EngineError].
     */
    public suspend fun initialize(): Result<Unit>

    /**
     * Container roots (ContainerPaths.root) that identities written by builds before 0.9.4 may name, from what the app
     * kept of them (its loudness cache); the next [synchronizeLibrary] keeps those rows instead of analysing them
     * again. A row whose file is still at its old absolute URL verifies without a root. When the container moved and
     * no root was kept (on iOS the loudness cache stays empty with volume normalisation and crossfade off, the
     * defaults), nothing names the old root and those rows are analysed once more. A no-op where no file lives in an
     * app container.
     */
    public suspend fun rememberLegacyContainerRoots(roots: Collection<String>) {}

    /**
     * Reconciles both persisted indexes with the currently visible library.
     *
     * Call this after a library scan and before indexing chunks. Changed identities among the
     * supplied rows are always invalidated. When [pruneMissing] is true, tracks absent from the
     * argument are also removed; pass false for a partial/ambiguous scan (for example while media
     * permission is unavailable) so it cannot erase durable rows or remembered audio failures.
     *
     * [notShown] are tracks on the device that [library] leaves out because the listener hid them or switched their
     * source off. Their rows are kept like a listed track's, so showing them again analyses nothing anew; they are
     * never offered, and nothing SMART measures a queue against includes them.
     *
     * @return number of stale audio fingerprints removed
     */
    public suspend fun synchronizeLibrary(
        library: List<TrackDescriptor>,
        pruneMissing: Boolean = true,
        notShown: Set<TrackId> = emptySet(),
    ): Int

    /**
     * Tells the engine which tracks on the device the library does not show (LibraryScan.notShown), without a
     * library to reconcile: what [synchronizeLibrary] learns, for a caller that has not synchronized yet. Their rows
     * are restored with the index, so until the engine is told, a plan made from history would read a hidden track's
     * row again. Call it before [initialize] wherever a plan can follow with no [synchronizeLibrary] first (playback
     * resumed with no screen open), and before the first pass's [initialize]. [complete] false: the scan saw only
     * part of the device, so [notShown] adds to what is already out of sight.
     */
    public suspend fun setNotShown(notShown: Set<TrackId>, complete: Boolean = true): Unit = Unit

    /**
     * Re-keys audio vectors across verified tag-only writes, before [synchronizeLibrary] would
     * discard them for their file's new revision. A carry-over settles when its track appears in
     * [library] with a revision other than its old one. It applies when the stored vector was made
     * from that old revision and the file is exactly the expected length; otherwise the track is
     * re-analysed as usual. One whose track still shows the old revision stays unsettled: the
     * rescan has not landed yet.
     */
    public suspend fun carryOverAudio(
        library: List<TrackDescriptor>,
        carryOvers: List<AudioCarryOver>,
    ): AudioCarryOverResult = AudioCarryOverResult(emptySet(), emptySet())

    /**
     * Embeds and indexes the given tracks, replacing any previous vector for
     * the same [TrackId] (upsert semantics). Requires [EngineState.Ready].
     *
     * This is the expensive, batch side of the engine (decode + CNN forward
     * pass per track in production) and is expected to be driven by a
     * background scheduler (WorkManager / BGTaskScheduler), not by playback.
     * Per-track failures do not abort the batch; they are reported in the
     * returned [IndexReport].
     */
    public suspend fun indexLibrary(tracks: List<TrackDescriptor>): IndexReport

    /**
     * Performs the same in-memory work as [indexLibrary], but permits the durable snapshot to be
     * coalesced with later batches through [persistPendingAnalysis].
     *
     * Intended only for a long-running scheduler that supplies its own bounded checkpoint cadence.
     * The default keeps the ordinary durable-per-call contract, so alternate implementations stay
     * safe without opting into deferred persistence.
     */
    public suspend fun stageLibraryIndex(tracks: List<TrackDescriptor>): IndexReport =
        indexLibrary(tracks)

    /**
     * [stageLibraryIndex], told which tracks the next call will bring: a backend may start decoding them while this
     * chunk is installed and checkpointed, so the decoders never sit idle between chunks (docs/analysis-094-plan.md
     * P4). What is stored, and in which order, is exactly [stageLibraryIndex]'s.
     */
    public suspend fun stageLibraryIndex(tracks: List<TrackDescriptor>, upcoming: List<TrackDescriptor>): IndexReport =
        stageLibraryIndex(tracks)

    /**
     * Clears durable invalid-audio markers for [ids], making those unchanged tracks eligible for
     * the next [indexLibrary] call again.
     *
     * This is the explicit user-retry seam. Merely restarting a background indexing job must not
     * silently defeat the failure cache, while a visible Retry action must be able to recover from
     * a codec/platform update or an earlier misclassification without requiring the media to be
     * edited. The cleared snapshot is persisted before this method returns.
     *
     * @return number of remembered track failures cleared
     */
    public suspend fun retryFailedTracks(ids: List<TrackId>): Int

    /**
     * Returns the nearest neighbor of [ListeningContext.seed] among indexed
     * tracks, excluding the seed itself, [ListeningContext.recentTrackIds],
     * and [ListeningContext.excludedTrackIds].
     *
     * If the seed track is already indexed its stored vector is reused;
     * otherwise the backend embeds it on the fly. Never throws for expected
     * conditions — all outcomes are values of [NextTrackResult].
     */
    public suspend fun nextTrack(context: ListeningContext): NextTrackResult

    /**
     * How many of [ids] still need an audio embedding — the cheap "is there any indexing work"
     * question, so launch paths can decide whether a foreground service and its notification
     * are warranted before committing to them. An unchanged track with a remembered local decode
     * failure is not work until its descriptor identity changes. Callers synchronize the current
     * library first so those identities can be reconciled. Never touches the backend.
     */
    public suspend fun missingFromIndex(ids: List<TrackId>): Int

    /**
     * [missingFromIndex] for callers that hold the descriptors but did not synchronize the library into this
     * engine first — a background job in a fresh process. A remembered decode failure is judged against [tracks]
     * themselves, so it does not count as work there either.
     */
    public suspend fun missingFromIndexOf(tracks: List<TrackDescriptor>): Int = missingFromIndex(tracks.map { it.id })

    /**
     * The stored embedding for [trackId], or `null` if it is not indexed.
     *
     * Exposed so the UI can express a track's position in latent space —
     * similar-sounding tracks land near each other, so a colour derived from
     * this vector is a visual echo of the similarity model itself.
     */
    public suspend fun embedding(trackId: TrackId): FloatArray?

    /**
     * The [k] tracks whose stored audio embedding is closest to [trackId]'s, best first, without it; empty when the
     * track is not indexed yet. The SMART ranker's audio retriever (R1) and ladder rung.
     */
    public suspend fun audioNeighbours(trackId: TrackId, k: Int): List<ScoredTrack> = emptyList()

    /**
     * e = the universal semantic head's energy.high − energy.low on [trackId]'s stored A0 vector (PLAN_AUDIO_ON §8.8),
     * cached per track; null when not computed yet or not indexed.
     */
    public suspend fun energy(trackId: TrackId): Double? = null

    /**
     * How naturally [to] follows [from], for sizing the crossfade between them ([TransitionFit]).
     * Reads the stored analysis only: no model runs. Null when either track is not analysed yet.
     */
    public suspend fun transitionFit(from: TrackId, to: TrackId): TransitionFit? = null

    /**
     * The stored audio vectors and e of [ids] in one read (audit 05 #5): what the SMART ranker plans a press with,
     * read at once instead of one engine call per track. Tracks not indexed are absent.
     */
    public suspend fun audioRows(ids: Collection<TrackId>): AudioRows =
        AudioRows(ids.mapNotNull { id -> embedding(id)?.let { id to it } }.toMap(), ids.mapNotNull { id -> energy(id)?.let { id to it } }.toMap())

    /**
     * The stored audio vectors of [tracks], to be read in place instead of copied out: what [embedding] would copy, for a
     * caller that goes through a whole library (the duplicate finder). A row keeps reading the same floats whatever
     * becomes of its track afterwards, on any thread and without the engine. Tracks not indexed are absent, and so are
     * those whose file has been replaced since: what is stored is the sound of another recording until the next sync.
     */
    public suspend fun storedAudioRows(tracks: Collection<TrackDescriptor>): Map<TrackId, StoredVectorRow> =
        tracks.mapNotNull { track -> embedding(track.id)?.let { track.id to ArrayVectorRow(it) } }.toMap()

    /**
     * Computes e for every indexed track that lacks it (the restored library's one-time backfill, and new rows after
     * indexing): loads only the small semantic head, never the audio encoder. Returns how many it added.
     */
    public suspend fun ensureEnergies(): Int = 0

    /** Indexed tracks and how many of them have e (the coverage gate: the two must match). */
    public suspend fun energyCoverage(): Pair<Int, Int> = 0 to 0

    /**
     * Whether the audio store refused the index's last snapshot as too large to keep: analysed work
     * then lasts only as long as the process. Lock-free, so a system event can read it at once.
     */
    public fun audioEnvelopeRefused(): Boolean = false

    /**
     * The remembered audio failures among [tracks], as a chunk's phase 1 would report them, without staging anything:
     * a paused or waiting pass still lists them (docs/analysis-094-plan.md 1e-min, "The failure list while gated").
     */
    public suspend fun rememberedAudioFailures(tracks: List<TrackDescriptor>): Map<TrackId, EngineError> = emptyMap()

    /**
     * Loads the audio model now if it is not loaded, as the next [stageLibraryIndex] with a track to analyse would:
     * a caller that marks tracks as "being analysed" calls it first, so that the load is not part of that. A failed
     * load is not reported here; the staging call reports it per track, as before.
     */
    public suspend fun prepareAudioAnalysis(): Unit = Unit

    /** Battery Saver (2e): [slow] analysis decodes one track at a time; the vectors are the same. */
    public fun setAnalysisPacing(slow: Boolean): Unit = Unit

    /**
     * Remembers [tracks] as failed audio until Retry, as a deterministic failure is: the app's retry ledger hands over
     * a file whose analysis timed out three times (D2). A track indexed meanwhile, or changed, is left alone.
     */
    public suspend fun rememberAudioFailures(tracks: List<TrackDescriptor>): Unit = Unit

    /**
     * Builds the strongest covered, one-shot vector space for library-level My Mixes.
     *
     * The engine reads its audio and metadata indexes under one lock and writes directly into one
     * owned row matrix. This avoids exposing mutable index state and avoids materializing two full
     * defensive snapshots beside the fused output on large libraries.
     */
    public suspend fun libraryMixVectors(ids: List<TrackId>): LibraryVectorSpace?

    /**
     * Which tracks [libraryMixVectors] would cover, and from which modality, without building the
     * rows.
     *
     * For callers that only need the population — a cached-layout check, a track-count ceiling, a
     * mappable-set filter. Building a space to read `trackIds` off it allocates
     * `trackIds.size × dim` floats and normalises every one of them; on an 877-track library that
     * is 4.7 MB per call, discarded unread. The selection is shared with the build, so the two
     * cannot disagree about which tracks are covered.
     */
    public suspend fun libraryMixCoverage(ids: List<TrackId>): LibraryVectorCoverage?

    /**
     * The rows [libraryMixVectors] would build, read on demand rather than held.
     *
     * For a single sequential consumer such as the Map's streamed PCA, which needs every row
     * several times but never all at once: at 10,000 tracks this avoids a 54 MB matrix. Each row
     * equals the corresponding row of [libraryMixVectors]' space bit for bit. The engine lock is
     * taken per chunk, not for the whole read, so callers must check
     * [LibraryVectorRows.keepsPopulation] after their last read and discard the result when it is
     * false. Vectors may still have moved under the read ([LibraryVectorRows.isCurrent]), so what
     * they build belongs under [LibraryVectorRows.fingerprint], never a fingerprint taken later.
     *
     * The default serves rows from a built space, so it saves nothing; [DefaultSimilarityEngine]
     * reads its indexes instead.
     */
    public suspend fun libraryMixRows(ids: List<TrackId>): LibraryVectorRows? =
        libraryMixVectors(ids)?.let(LibraryVectorRows::of)

    /**
     * Rows for the 2D projection only. The same population and raw fingerprint as [libraryMixRows],
     * with a separately versioned balance of audio and metadata. Alternate engines can use their
     * existing mix geometry when a projection-specific fusion is unavailable.
     */
    public suspend fun libraryLayoutRows(ids: List<TrackId>): LibraryVectorRows? = libraryMixRows(ids)

    /**
     * Builds mix vectors and batches the corresponding audio fingerprints through the universal
     * semantic head under the same engine lock.
     *
     * The semantics map may be sparse when audio is unavailable or the optional head cannot run;
     * clustering remains usable through [LibraryMixFeatures.vectorSpace].
     */
    public suspend fun libraryMixFeatures(
        ids: List<TrackId>,
        /** Explicitly permits loading the audio model to fill optional semantic classifications. */
        loadMissingSemantics: Boolean = false,
    ): LibraryMixFeatures?

    /**
     * Encodes any missing metadata-text vectors for [library], and persists them.
     *
     * Cheap and idempotent — tracks that already have one are skipped — but not free on a cold
     * library, so callers should run it in the background rather than in front of a SMART press.
     * Separate from [indexLibrary] because audio embedding is expensive enough to stay
     * user-initiated, while this can simply happen.
     *
     * @return how many vectors were added
     */
    public suspend fun ensureMetadataVectors(library: List<TrackDescriptor>): Int

    /**
     * Performs the same in-memory work as [ensureMetadataVectors], while allowing a scheduler to
     * combine several small interactive batches into one durable snapshot checkpoint.
     *
     * The default delegates to the durable operation. Implementations that defer the write must
     * retain dirty state until [persistPendingAnalysis] returns successfully.
     */
    public suspend fun stageMetadataVectors(library: List<TrackDescriptor>): Int =
        ensureMetadataVectors(library)

    /**
     * Persists all analysis mutations staged since the last successful checkpoint.
     *
     * Idempotent and main-safe. A scheduler should call this at a bounded interval and at every
     * normal-completion or cancellation boundary. The default is a no-op because the default
     * staging methods above already persist each call.
     */
    public suspend fun persistPendingAnalysis(): Unit = Unit

    /**
     * A snapshot of every stored metadata-text vector, by track.
     *
     * Exposed for callers that want to reason about the SHAPE of a library rather than about one
     * neighbourhood of it — clustering it into regions, for instance. Taken under the engine's own
     * lock and copied, because [VectorIndex] implementations are not thread-safe and background
     * indexing may be writing into this one at the time.
     *
     * Empty when the platform has no text encoder, or before [initialize].
     */
    public suspend fun metadataVectors(): Map<TrackId, FloatArray>

    /**
     * The stored metadata vectors of [ids] only, in [metadataVectors]' form: what the SMART ranker reads in batches
     * instead of copying the whole library's vectors for every plan. Tracks without one are absent.
     */
    public suspend fun metadataRows(ids: Collection<TrackId>): Map<TrackId, FloatArray> {
        val wanted = ids.toHashSet()
        return metadataVectors().filterKeys { it in wanted }
    }

    /** Open the optional text encoder when Search becomes visible. Never starts the engine or indexes a track. */
    public suspend fun warmSearch() {}

    /**
     * Finds tracks whose trusted metadata embedding is closest to free-form [query] text.
     *
     * Intended as the semantic half of a hybrid search: callers keep exact title/artist/album
     * matching first, then use these hits to expand intent queries such as "90s dance". The same
     * small on-device text encoder and precomputed index used by SMART are reused; no audio decode,
     * network request, or additional model is involved.
     */
    public suspend fun semanticSearch(query: String, limit: Int = 50): List<ScoredTrack>

    /** Whether this platform and model support sound queries, independent of indexing and SMART state. */
    public val supportsSoundSearch: Boolean
        get() = false

    /**
     * Ranks visible, already analysed tracks by the sound described in [query]. An empty result
     * means that there is nothing to search yet or nothing found; null, that the search itself failed and may
     * be tried again. No audio is decoded.
     */
    public suspend fun soundSearch(query: String, limit: Int = 50): List<ScoredTrack>? = emptyList()

    /**
     * Starts a new SMART queue: a coherent walk of up to [length] tracks from [seed].
     * A previous plan ending at this track never changes the new queue's intent or exclusions.
     * Automatic queue top-ups use [continueSmartQueue] to carry the preceding plan's walk.
     *
     * This is not [nextTrack] repeated. The walk carries state — how far it has drifted from the
     * seed, which artists and titles it has already used, how much the energy jumped last hop — and
     * that state is what keeps a queue coherent instead of letting it wander into whatever happens
     * to sit nearest at each step.
     *
     * @param library every track the queue may draw from; unindexed ones are ignored
     * @return track ids in play order, excluding [seed]; empty when SMART cannot run
     */
    public suspend fun smartQueue(
        seed: TrackDescriptor,
        library: List<TrackDescriptor>,
        length: Int,
        /** Oldest-first, device-local observations; empty preserves the exact cold-start path. */
        history: List<SmartHistoryEvent> = emptyList(),
        /**
         * Track groups the listener explicitly asked to keep together (opted-in playlists),
         * passed as bare id sets — the engine stays ignorant of what a playlist is. Empty
         * preserves the exact shipped chain.
         */
        companionGroups: List<Set<TrackId>> = emptyList(),
    ): List<TrackId>

    /**
     * The artist identity SMART's queues count [track] under for habits: the primary of its credit as the artist list
     * resolves it when the engine uses one ([SmartEngineConfig.artistSets]), else the display-string key.
     */
    public fun artistKeyOf(track: TrackDescriptor): String = HabitSlots.artistKey(track)

    /**
     * Prepares the library-wide SMART work a first press would otherwise go without (the hub penalty when it is computed
     * in the background), off the press path. Holds nothing it did not hold before; a no-op where there is nothing to do.
     */
    public suspend fun warmSmart() {}

    /** Forgets the continuation walks remembered from earlier plans, so the next press starts afresh (offline comparisons). */
    public suspend fun forgetWalks() {}

    /** Every artist key SMART counts [track] under (its whole credit when the engine resolves artist lists). */
    public fun artistKeysOf(track: TrackDescriptor): List<String> = listOf(artistKeyOf(track)).filter(String::isNotEmpty)

    /**
     * The test "Don't recommend artist" [names] (credits as the library shows them) put on a track: whether any of them
     * hides it. By default the display credit must be one, in any spelling the library files under it ([nameKey]); an engine that resolves artist lists also matches by
     * artist keys and whole credit segments. Build it once per set of names and test every track with it.
     */
    public fun artistExclusion(names: Collection<String>): (TrackDescriptor) -> Boolean {
        val wanted = names.mapNotNull { it.trim().takeIf(String::isNotEmpty) }
        if (wanted.isEmpty()) return { false }
        val keys = wanted.mapNotNullTo(HashSet(), ::nameKey)
        return { track ->
            val credit = track.artist?.trim()?.takeIf(String::isNotEmpty)
            credit != null && (wanted.any { it.equals(credit, ignoreCase = true) } || nameKey(credit) in keys)
        }
    }

    /**
     * Extends a SMART queue from its last planned track [seed]. When a matching walk is still
     * available, it carries the preceding plan's intent and recent picks into this plan; otherwise
     * it starts from [seed]. [precedingTrackIds] are the queue's recent tracks immediately before
     * [seed], oldest first, so a stale plan cannot be resumed merely by choosing its last track
     * ([continuesSmartPlan] decides against the plan's own rows, and lets the listener's queue edits
     * through). After the listener removed or moved the queue's last rows, or the app discarded the
     * queue's future to replan it, [seed] is an earlier track of the walk: it resumes as it stood
     * there. A track it picked after [seed] that [library] offers again was discarded to replan and
     * may be planned again; one it does not offer (still queued, or removed) stays spent and counts
     * as played. [library] contains only tracks available to append to the queue, so the caller
     * keeps out what is queued and what the listener removed from this queue — that is what keeps a
     * removed track from coming back.
     *
     * User-initiated starts use [smartQueue], even if their seed ended a previous plan. The default
     * delegates there so engines without continuation support retain their existing behavior.
     */
    public suspend fun continueSmartQueue(
        seed: TrackDescriptor,
        library: List<TrackDescriptor>,
        length: Int,
        history: List<SmartHistoryEvent> = emptyList(),
        companionGroups: List<Set<TrackId>> = emptyList(),
        precedingTrackIds: List<TrackId> = emptyList(),
    ): List<TrackId> = smartQueue(seed, library, length, history, companionGroups)

    /**
     * [continueSmartQueue] with the listener's personal term ([PersonalInputs]): recency and, with "Learn from my habits",
     * habits and priors as a tie-breaker within the core's margin (PLAN_PERSONAL). Engines without it ignore [personal].
     */
    public suspend fun continueSmartQueue(
        seed: TrackDescriptor,
        library: List<TrackDescriptor>,
        length: Int,
        history: List<SmartHistoryEvent>,
        companionGroups: List<Set<TrackId>>,
        precedingTrackIds: List<TrackId>,
        personal: io.github.nikitasud.latentjam.smart.personal.PersonalInputs?,
    ): List<TrackId> = continueSmartQueue(seed, library, length, history, companionGroups, precedingTrackIds)

    /**
     * How strongly SMART avoids several tracks in a row by one artist, for plans requested from now on (the
     * listener's setting; see SmartEngineConfig.artistRunPenalty). Engines without SMART ignore it.
     */
    public fun setArtistRunPenalty(penalty: Float) {}

    /**
     * Deletes audio and metadata vectors from memory and durable storage without unloading models.
     * The next automatic indexing pass can rebuild them from the still-local library.
     */
    public suspend fun clearAnalysis()

    /**
     * Releases the model and clears the index, returning the engine to
     * [EngineState.Uninitialized]. The engine may be [initialize]d again
     * afterwards. Safe to call in any state.
     */
    public suspend fun release()
}

/**
 * Whether a queue that still ends at the track a SMART plan expected is the queue that plan was made
 * for, not a new start that happens to end there. [plannedBefore] are the tracks that preceded that
 * track when it was planned or served, [queuedBefore] the queue's tracks before it now, oldest first
 * (the `precedingTrackIds` of [SimilarityEngine.continueSmartQueue]). The engine resumes a walk by
 * this rule, and the app's queue top-up keeps its own cached plan by the same one.
 *
 * One track in both is enough, wherever it sits now. Between top-ups the listener removes and moves
 * upcoming tracks, Play next inserts one right after the playing track (inside a short queue's
 * window), and a planned slot that was no longer eligible never reached the queue: none of that is a
 * new queue, yet each shifts the window. Order is ignored on purpose: a move reorders the shared
 * tracks, while one coincidentally shared track is always in order, so an order check would refuse
 * real edits without telling a coincidence apart. A new start has nothing before its seed (SMART
 * playback starts from the picked track alone), so an empty window never continues a plan.
 */
public fun continuesSmartPlan(plannedBefore: List<TrackId>, queuedBefore: List<TrackId>): Boolean {
    if (plannedBefore.isEmpty() || queuedBefore.isEmpty()) return false
    val planned = plannedBefore.toHashSet()
    return queuedBefore.any { it in planned }
}

/** [SimilarityEngine.analysing]: the track being analysed, from [started]. */
public class TrackInAnalysis(
    public val trackId: TrackId,
    public val started: TimeSource.Monotonic.ValueTimeMark,
)

private val NothingInAnalysis: StateFlow<TrackInAnalysis?> = MutableStateFlow(null)

/** [SimilarityEngine.audioRows]: stored audio vectors and e by track. */
public class AudioRows(public val vectors: Map<TrackId, FloatArray>, public val energies: Map<TrackId, Double>)
