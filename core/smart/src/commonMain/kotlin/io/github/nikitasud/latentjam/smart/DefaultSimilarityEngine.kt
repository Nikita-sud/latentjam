/*
 * Copyright (c) 2026 LatentJam Project
 * SPDX-License-Identifier: Apache-2.0
 */
package io.github.nikitasud.latentjam.smart

import io.github.nikitasud.latentjam.smart.chain.ChainTuning
import io.github.nikitasud.latentjam.smart.chain.Rerank
import io.github.nikitasud.latentjam.smart.chain.BatchDotProducts
import io.github.nikitasud.latentjam.smart.chain.CentredRows
import io.github.nikitasud.latentjam.smart.chain.ChainWalk
import io.github.nikitasud.latentjam.smart.chain.HubPass
import io.github.nikitasud.latentjam.smart.chain.CompanionMembership
import io.github.nikitasud.latentjam.smart.chain.JourneySequencer
import io.github.nikitasud.latentjam.smart.chain.MetadataFallbackQueue
import io.github.nikitasud.latentjam.smart.chain.PersonalTerm
import io.github.nikitasud.latentjam.smart.chain.PickTrace
import io.github.nikitasud.latentjam.smart.chain.PredictorRuntime
import io.github.nikitasud.latentjam.smart.chain.QueueClasses
import io.github.nikitasud.latentjam.smart.chain.ThemePool
import io.github.nikitasud.latentjam.smart.chain.SmartChain
import io.github.nikitasud.latentjam.smart.chain.SmartSnapshot
import io.github.nikitasud.latentjam.smart.chain.SmartTrack
import io.github.nikitasud.latentjam.smart.chain.TrackMeta
import io.github.nikitasud.latentjam.smart.chain.applyLibraryEnergy
import io.github.nikitasud.latentjam.smart.cluster.LibraryLayout
import io.github.nikitasud.latentjam.smart.cluster.LibraryVectorCoverage
import io.github.nikitasud.latentjam.smart.cluster.LibraryVectorRows
import io.github.nikitasud.latentjam.smart.cluster.LibraryVectorFusion
import io.github.nikitasud.latentjam.smart.cluster.LibraryVectorSpace
import io.github.nikitasud.latentjam.smart.chain.MetadataRerank
import io.github.nikitasud.latentjam.smart.text.ScriptLanguage
import io.github.nikitasud.latentjam.smart.text.ArtistFacts
import io.github.nikitasud.latentjam.smart.text.ArtistKnowledge
import io.github.nikitasud.latentjam.smart.text.EntityAliases
import io.github.nikitasud.latentjam.smart.text.ArtistSets
import io.github.nikitasud.latentjam.smart.text.CreditSegments
import io.github.nikitasud.latentjam.smart.text.KnownArtists
import io.github.nikitasud.latentjam.smart.text.TextEncoder
import io.github.nikitasud.latentjam.smart.text.TrustedMetadata
import kotlinx.coroutines.CancellationException
import kotlinx.coroutines.CoroutineDispatcher
import kotlinx.coroutines.CoroutineScope
import kotlinx.coroutines.Job
import kotlinx.coroutines.SupervisorJob
import kotlinx.coroutines.launch
import kotlinx.coroutines.NonCancellable
import kotlinx.coroutines.flow.MutableStateFlow
import kotlinx.coroutines.flow.StateFlow
import kotlinx.coroutines.flow.asStateFlow
import kotlinx.coroutines.sync.Mutex
import kotlin.concurrent.Volatile
import kotlin.time.TimeSource
import kotlinx.coroutines.sync.withLock
import kotlinx.coroutines.withContext
import kotlinx.coroutines.yield

/**
 * The one production [SimilarityEngine]: orchestrates a platform
 * [EmbeddingBackend] and a [VectorIndex], nothing more.
 *
 * ### Concurrency model
 * Two layers, both required:
 * 1. [dispatcher] — a background dispatcher (single-parallelism in the DI
 *    graph) that keeps model loading, inference, and index scans off the
 *    caller's thread. This is the "never blocks the Compose UI" guarantee.
 * 2. [mutex] — serializes whole OPERATIONS. A single-parallelism dispatcher
 *    alone only serializes between suspension points; without the mutex, a
 *    `nextTrack` could interleave into the middle of an `indexLibrary` batch
 *    while it awaits an `embed`. The mutex makes each public call atomic.
 *
 * Construct via the Koin module ([io.github.nikitasud.latentjam.smart.di.smartEngineModule])
 * or directly in tests; `internal` because the type is an implementation
 * detail — callers depend on [SimilarityEngine] only.
 */
internal class DefaultSimilarityEngine(
    private val backend: EmbeddingBackend,
    private val index: VectorIndex,
    private val store: IndexStore,
    private val config: SmartEngineConfig,
    private val dispatcher: CoroutineDispatcher,
    // The chain's inputs. All optional: a missing one costs queue quality rather than failing.
    // The app binds no predictor since 0.8.1; tests pass one in to exercise the chain's model path.
    private val predictor: PredictorRuntime? = null,
    private val textEncoder: TextEncoder? = null,
    /** Teacher knowledge about artists for the chain's descriptor space; absent, the space stays empty. */
    private val artistKnowledge: ArtistKnowledge? = null,
    private val textIndex: VectorIndex? = null,
    private val textStore: IndexStore? = null,
    private val clock: SmartClock = SmartClock.Unknown,
    private val batchDotProducts: BatchDotProducts = BatchDotProducts.Portable,
    /** Where e (PLAN_AUDIO_ON §8.8) persists: one-float rows keyed with the audio vector's identity; null = memory only. */
    private val energyStore: IndexStore? = null,
    /**
     * Where indexing runs its (blocking, native) inference: a thread of its own, so [dispatcher] stays free for the
     * reads SMART plans make meanwhile.
     */
    private val inferenceDispatcher: CoroutineDispatcher = dispatcher,
    /** Where a snapshot keeps the rows it computes (Android: mapped scratch files, off the Java heap). */
    private val scratchRows: RowStoreFactory = RowStoreFactory.Heap,
    /** Where the [SmartEngineConfig.backgroundHub] pass computes, so its products never hold [dispatcher]. */
    private val hubDispatcher: CoroutineDispatcher = dispatcher,
    /** STAND ONLY, with [SmartEngineConfig.engineB]: artist-free text vectors for the semantic z's text half. */
    private val semanticText: Map<TrackId, FloatArray>? = null,
    /** On-device store for Engine B's artist-free semantic text vectors (`includeArtist = false`). */
    private val semTextStore: IndexStore? = null,
    /** On-device index for Engine B's artist-free semantic text vectors (Android: mapped off the Java heap). */
    semTextIndex: VectorIndex? = null,
) : SimilarityEngine {

    private val mutex = Mutex()

    /**
     * Serialises the native backend (load, embed, classify, close). Audio indexing runs inference under this lock
     * alone, never under [mutex], so reads (embedding, audioNeighbours, energy: the SMART ranker's audio inputs) are
     * never stuck behind a chunk of inference. Lock order is always [mutex] then [inference], and indexing never holds
     * both.
     */
    private val inference = Mutex()

    /** Whether [backend] takes [inference] per unit of inference itself; then embeds run without the engine's hold. */
    private val backendLocksInference: Boolean = backend.takeInferenceLock(inference)

    /** [block] (an [EmbeddingBackend.embed] or [EmbeddingBackend.embedEach]) under [inference], unless the backend locks itself. */
    private suspend fun <T> embedding(block: suspend () -> T): T =
        if (backendLocksInference) block() else inference.withLock { block() }

    /**
     * Advances when the index is cleared or released: inference results from an older generation are dropped, and a
     * chunk still inferring stops after its current track. Written under [mutex]; read by that chunk without it.
     */
    @Volatile
    private var generation = 0L

    @Volatile
    private var artistRunPenalty = config.artistRunPenalty.coerceAtLeast(0f)

    override fun setArtistRunPenalty(penalty: Float) {
        artistRunPenalty = penalty.coerceAtLeast(0f)
    }
    private val mutableState = MutableStateFlow<EngineState>(EngineState.Uninitialized)
    private val knownTracks = TrackTable()

    /**
     * Tracks on the device that the library does not show (hidden, or of a source switched off), as the last
     * [synchronizeLibrary] or [setNotShown] named them. Their analysis is kept, so showing them again analyses nothing anew, and that is
     * all: they are in no snapshot, search result, transition sample or count, exactly as when it was dropped.
     */
    private var notShownIds: Set<TrackId> = emptySet()

    override suspend fun setNotShown(notShown: Set<TrackId>, complete: Boolean): Unit = withContext(dispatcher) {
        mutex.withLock {
            // In any state: told before initialize, the restored rows are out of sight from the first plan on.
            val outOfSight = if (complete) notShown else notShownIds + notShown
            if (outOfSight != notShownIds) {
                notShownIds = outOfSight
                // What the snapshot, the transition sample and the count read changed, though no row did.
                indexRevision++
                snapshotCache = null
                if (mutableState.value is EngineState.Ready) {
                    mutableState.value = EngineState.Ready(indexedCount = shownVectors())
                }
            }
        }
    }

    /** Stored audio vectors of the tracks the library shows: what [EngineState.Ready] counts. */
    private fun shownVectors(): Int =
        if (notShownIds.isEmpty()) index.size else index.size - notShownIds.count { it in index }
    /** Identity of the descriptor used to create each in-memory/persisted audio vector (as digests). */
    private val audioVectorIdentities = IdentityDigests()
    /** Track-local audio failures that should not wake the model again for unchanged media. */
    private val audioFailureIdentities = IdentityDigests()
    /** Identity of the descriptor used to create each in-memory/persisted metadata vector. */
    private val textVectorIdentities = IdentityDigests()
    /** Engine B's artist-free metadata-text index and identities (kept separate so Search/adapter retain artist). */
    private val semTextIndex: VectorIndex? = if (config.engineB && semanticText == null) {
        semTextIndex ?: InMemoryVectorIndex(
            dim = TextEncoder.TEXT_DIM,
            store = scratchRows.create(TextEncoder.TEXT_DIM, "sem_text"),
        )
    } else {
        null
    }
    private val semTextVectorIdentities = IdentityDigests()
    private var semTextCoverageCache: SemTextCoverage? = null
    private var snapshotEngineB: Boolean = false

    /**
     * How far [semTextIndex] covers the tracks the engine knows at [indexRevision]: [expected] shown tracks have a
     * non-blank artist-free string, and [current] of them hold the row of that exact string. Cold upgrades from 0.9.6
     * stay on Engine A until 80 % of [expected] (and at least two rows where [expected] >= 2, so encoding a single seed
     * on press does not flip early) are staged; once active, single-track imports, tag edits or unencodable stragglers
     * neither drop the library back to Engine A nor clear saved queue continuations, and [currentSemTextRow] withholds
     * stale or blank rows per track.
     */
    private class SemTextCoverage(val revision: Long, val expected: Int, val current: Int) {
        fun ready(alreadyActive: Boolean): Boolean {
            if (expected == 0) return true
            if (alreadyActive && current >= minOf(expected, MIN_AUDIO_CORPUS_FLOOR)) return true
            return current * 5 >= expected * 4 && current >= minOf(expected, 2)
        }
    }

    private fun semTextCoverageLocked(): SemTextCoverage {
        semTextCoverageCache?.takeIf { it.revision == indexRevision }?.let { return it }
        val target = semTextIndex
        var expected = 0
        var current = 0
        for (track in knownTracks.values()) {
            if (track.id in notShownIds) continue
            val text = track.semanticTextString()
            if (text.isNotBlank()) {
                expected++
                if (target != null && track.id in target &&
                    semTextVectorIdentities.matches(track.id, track.semanticTextVectorIdentity())
                ) {
                    current++
                }
            }
        }
        return SemTextCoverage(indexRevision, expected, current).also { semTextCoverageCache = it }
    }

    private fun engineBReadyLocked(): Boolean =
        config.engineB && (semanticText != null || (semTextIndex != null && semTextCoverageLocked().ready(snapshotEngineB)))
    /**
     * In-memory mutations remain dirty until the corresponding snapshot save returns normally.
     * This matters after an I/O failure: the next operation may find every vector already present,
     * but it must still retry the snapshot rather than treating the batch as fully persisted.
     */
    private var audioIndexDirty = false
    private var textIndexDirty = false
    private var semTextIndexDirty = false
    /**
     * Envelope refusals remembered per store, so a pass that outgrew a durable snapshot envelope
     * stops rebuilding (and re-reporting) the same unstorable snapshot at every checkpoint — see
     * [EnvelopeRefusal].
     */
    private val audioEnvelopeRefusal = EnvelopeRefusal()

    /** [audioEnvelopeRefusal] is outstanding, for [audioEnvelopeRefused]'s lock-free read. */
    @Volatile
    private var audioEnvelopeRefusedNow = false
    private val textEnvelopeRefusal = EnvelopeRefusal()
    private val semTextEnvelopeRefusal = EnvelopeRefusal()
    private var indexRevision = 0L
    private var transitionSample: Pair<Long, List<TrackId>>? = null
    /**
     * A stored index that could not be READ this session (out of memory, an I/O error — not damage): it stays on disk
     * untouched — nothing is saved over it and nothing re-embeds the library — and the read is retried once, before the
     * next indexing pass (then at the next launch). A press (its queue, its audio read) also reads it again when one is due (at most
     * [RESTORE_RETRIES] times, [RESTORE_RETRY_GAP] after the last failure: a launch's own peak is what usually failed
     * it); those reads never use up the indexing pass's one retry. SMART meanwhile works without those vectors.
     */
    private var audioRestoreFailed = false
    private var audioRestoreRetried = false

    /** Set once the one retry could not read the stored audio index either; read without the lock (see the interface). */
    @Volatile
    private var audioIndexUnreadableNow = false

    override val audioIndexUnreadable: Boolean
        get() = audioIndexUnreadableNow
    /** Reads of the unreadable stored index made by presses ([planAudioQueue], [audioRows]); never the indexing pass's one retry. */
    private var pressRestoreRetries = 0
    /** How long after a failed read a press's retry is due (tests shorten it). */
    internal var restoreRetryGap: kotlin.time.Duration = RESTORE_RETRY_GAP
    private var audioRestoreFailedAt: kotlin.time.TimeMark? = null
    private var snapshotCache: SnapshotCache? = null

    /**
     * Bumped by every change to the audio index's rows (an upsert, a removal, a restore, a clear), and only by those: the
     * hub penalty reads nothing else, so a snapshot rebuilt for a tag or text change keeps its hub.
     */
    private var audioRevision = 0L

    /** [SmartEngineConfig.backgroundHub]: the last hub penalty the background pass finished, for exactly its rows. */
    private var hubCache: HubCache? = null
    private var hubJob: Job? = null
    private var hubJobKey: HubKey? = null
    /** When the background hub pass last failed; a cached stand-in is retried [HUB_RETRY_AFTER] later. */
    @Volatile private var hubFailedAt: TimeSource.Monotonic.ValueTimeMark? = null
    private val hubScope = CoroutineScope(SupervisorJob() + hubDispatcher)
    private var mixCoverageCache: MixCoverageCache? = null
    private var predictorLoaded = false
    // Null until a request actually needs a live encoder. Stored text rows are independent of it.
    private var textEncoderLoaded: Boolean? = null
    private var textEncoderFailedAt: kotlin.time.TimeMark? = null
    /** How long after a failed load the text encoder is tried again (tests shorten it). */
    internal var textEncoderRetryGap: kotlin.time.Duration = TEXT_ENCODER_RETRY_GAP
    private val textStatus: String
        get() = when (textEncoderLoaded) {
            true -> "ready"
            false -> "unavailable"
            null -> if (textEncoder == null) "unavailable" else "lazy"
        }

    /**
     * Called with mutex held. A missing model must not be reopened for every track in a batch, but a load that
     * failed for want of memory must not cost the search until the app restarts either.
     */
    private suspend fun ensureTextEncoder(): Boolean {
        if (textEncoderLoaded == true) return true
        textEncoderFailedAt?.let { if (it.elapsedNow() < textEncoderRetryGap) return false }
        val encoder = textEncoder ?: return false
        val ready = try {
            encoder.load().getOrThrow()
            true
        } catch (cancelled: CancellationException) {
            throw cancelled
        } catch (_: Throwable) {
            false
        }
        textEncoderLoaded = ready
        textEncoderFailedAt = if (ready) null else TimeSource.Monotonic.markNow()
        return ready
    }
    private var audioModelLoaded = false
    private var semanticModelLoaded = false
    private val semanticCache = LinkedHashMap<TrackId, TrackSemantics>()
    /** e per indexed track, and the audio-vector identity it was computed from. */
    private val energies = HashMap<TrackId, Float>()
    private val energyIdentities = HashMap<TrackId, String>()

    override val state: StateFlow<EngineState> = mutableState.asStateFlow()

    private val mutableAnalysing = MutableStateFlow<TrackInAnalysis?>(null)
    override val analysing: StateFlow<TrackInAnalysis?> = mutableAnalysing.asStateFlow()

    override suspend fun initialize(): Result<Unit> = withContext(dispatcher) {
        mutex.withLock {
            // Idempotent: a Ready engine stays Ready; nothing is reloaded.
            if (mutableState.value is EngineState.Ready) return@withLock Result.success(Unit)
            mutableState.value = EngineState.Initializing
            restorePersistedIndex()
            restoreEnergies()
            // The chain's models are best-effort: a missing predictor or text encoder costs
            // queue quality, not the ability to shuffle, so none of this can fail startup.
            predictorLoaded = predictor?.let {
                runCatching { it.load().getOrThrow() }.isSuccess
            } ?: false
            if (textIndex != null && textIndex.size == 0) {
                // Same as the audio restore: a cancelled metadata load must surface, never latch
                // Ready(0) over a snapshot that is still on disk.
                val restored = try {
                    textStore?.loadRows(TEXT_INDEX_VERSION) { id, vector, identity ->
                        runCatching { textIndex.adopt(id, vector) }
                            .onSuccess { identity?.let { textVectorIdentities.putPersisted(id, it) } }
                    }
                } catch (cancelled: CancellationException) {
                    textIndex.clear()
                    textVectorIdentities.clear()
                    throw cancelled
                } catch (failure: Throwable) {
                    // Unlike the audio index, the metadata vectors are a quick, deterministic re-encode: this
                    // session encodes them again (as a fresh install does) rather than going without them.
                    println("SMART: the stored metadata index could not be read now (${restoreCause(failure)}); encoding again")
                    null
                }
                if (restored == null) {
                    textIndex.clear()
                    textVectorIdentities.clear()
                }
            }
            if (semTextIndex != null && semTextIndex.size == 0) {
                val restored = try {
                    semTextStore?.loadRows(SEM_TEXT_INDEX_VERSION) { id, vector, identity ->
                        if (identity != null) {
                            runCatching { semTextIndex.adopt(id, vector) }
                                .onSuccess { semTextVectorIdentities.putPersisted(id, identity) }
                        }
                    }
                } catch (cancelled: CancellationException) {
                    semTextIndex.clear()
                    semTextVectorIdentities.clear()
                    throw cancelled
                } catch (failure: Throwable) {
                    println("SMART: the stored Engine B semantic text index could not be read now (${restoreCause(failure)}); encoding again")
                    null
                }
                if (restored == null) {
                    semTextIndex.clear()
                    semTextVectorIdentities.clear()
                }
                if (semTextIndex.size > 0) {
                    indexRevision++
                    snapshotCache = null
                }
            }
            mutableState.value = EngineState.Ready(indexedCount = shownVectors())
            println(
                "SMART: models audio=lazy, " +
                    "scorer=${if (predictorLoaded) "ready" else "unavailable"}, " +
                    "text=$textStatus",
            )
            Result.success(Unit)
        }
    }

    /**
     * Loads the audio encoder on first need instead of at [initialize]: a fully indexed library
     * answers every query from stored vectors, so launches must not pay tens of MB of ONNX
     * session for a model they may never run. Failures are returned to the operation that needed
     * the model, never latched into [state] — the next operation retries the load, and the
     * persisted index keeps serving queries in the meantime.
     *
     * Only ever called with [mutex] held, which is what makes the unguarded flag safe.
     */
    private suspend fun ensureAudioModel(): Result<Unit> {
        if (audioModelLoaded) return Result.success(Unit)
        return inference.withLock { backend.loadModel() }.onSuccess {
            audioModelLoaded = true
            println("SMART: audio model loaded on first use")
        }
    }

    /** Loads the small semantic head without paying for the audio encoder on restored libraries. */
    private suspend fun ensureSemanticModel(): Result<Unit> {
        if (semanticModelLoaded) return Result.success(Unit)
        return inference.withLock { backend.loadSemanticModel() }.onSuccess {
            semanticModelLoaded = true
            println("SMART: semantic model loaded for mix classification")
        }
    }

    override suspend fun indexLibrary(tracks: List<TrackDescriptor>): IndexReport =
        indexLibrary(tracks, persistAfterBatch = true)

    override suspend fun stageLibraryIndex(tracks: List<TrackDescriptor>): IndexReport =
        indexLibrary(tracks, persistAfterBatch = false)

    override suspend fun stageLibraryIndex(tracks: List<TrackDescriptor>, upcoming: List<TrackDescriptor>): IndexReport =
        indexLibrary(tracks, persistAfterBatch = false, upcoming = upcoming)

    private suspend fun indexLibrary(
        tracks: List<TrackDescriptor>,
        persistAfterBatch: Boolean,
        upcoming: List<TrackDescriptor> = emptyList(),
    ): IndexReport = withContext(dispatcher) {
        // Phase 1, under the engine lock: partition, remember known failures, load the model.
        val prepared = mutex.withLock {
            rememberTracks(tracks)
            // A stored index this session could not read is read again first (once); while it still cannot be, nothing
            // is embedded (re-analysing the library over a file that is fine would only be overwritten work).
            if (audioRestoreFailed && !audioRestoreRetried) {
                restorePersistedIndex()
                // Counted only once the read returned: one cancelled mid-read (a new indexing request) is tried again.
                audioRestoreRetried = true
                audioIndexUnreadableNow = audioRestoreFailed
                if (!audioRestoreFailed) restoreEnergiesAfterALateRead()
            }
            if (mutableState.value !is EngineState.Ready || audioRestoreFailed) return@withLock null
            // Resumability: tracks already in the index keep their embedding. A file that the
            // decoder could not open is also skipped while its exact content identity is
            // unchanged. This partition happens before ensureAudioModel(), which is the key to
            // keeping one permanently bad file from waking the lazy model on every launch.
            val alreadyIndexed = tracks.filter { it.id in index }
            val rememberedFailures = tracks.filter { track ->
                track.id !in index && hasRememberedAudioFailure(track)
            }
            val rememberedFailureIds = rememberedFailures.mapTo(HashSet()) { it.id }
            // A descriptor with no playable URI is a deterministic track-local miss that can be
            // remembered without loading the model even once (notably protected Music.app rows).
            val missingAudio = tracks.filter { track ->
                track.id !in index &&
                    track.id !in rememberedFailureIds &&
                    track.audioUri == null
            }
            val missingAudioIds = missingAudio.mapTo(HashSet()) { it.id }
            val toEmbed = tracks.filter {
                it.id !in index && it.id !in rememberedFailureIds && it.id !in missingAudioIds
            }
            val errors = LinkedHashMap<TrackId, EngineError>()
            rememberedFailures.forEach { track ->
                errors[track.id] = EngineError.InvalidAudio()
            }
            missingAudio.forEach { track ->
                errors[track.id] = EngineError.InvalidAudio("No audio URI")
                rememberAudioFailure(track)
            }
            val modelFailure = if (toEmbed.isEmpty()) {
                null // Nothing to embed — the audio model stays unloaded.
            } else {
                ensureAudioModel().exceptionOrNull()?.toEngineError()
            }
            if (modelFailure != null) for (track in toEmbed) errors[track.id] = modelFailure
            // What the next chunk's phase 1 would embed as things stand: only a hint, which that phase 1 decides again.
            val upcomingToEmbed = if (modelFailure == null) {
                upcoming.filter { it.id !in index && it.audioUri != null && !hasRememberedAudioFailure(it) }
            } else {
                emptyList()
            }
            PreparedIndexing(alreadyIndexed, errors, if (modelFailure == null) toEmbed else emptyList(), generation, upcomingToEmbed)
        } ?: return@withContext IndexReport(indexed = 0, failed = tracks.size, errors = tracks.associate { it.id to EngineError.ModelUnavailable })
        // Phase 2, outside the engine lock: inference only (decoding and the model), results kept aside.
        val results = ArrayList<Pair<TrackDescriptor, Result<FloatArray>>>(prepared.toEmbed.size)
        var stalled = false
        if (prepared.toEmbed.isNotEmpty()) {
            fun analysingFrom(position: Int) {
                mutableAnalysing.value = prepared.toEmbed.getOrNull(position)
                    ?.let { TrackInAnalysis(it.id, TimeSource.Monotonic.markNow()) }
            }
            try {
                embedding {
                    analysingFrom(0)
                    // The upcoming tracks go only to a backend that can use them; without any, 0.9.3's call.
                    withContext(inferenceDispatcher) { backend.embedEachWith(prepared.toEmbed, prepared.upcoming) { track, result ->
                        results += track to result
                        // Cleared or released meanwhile: phase 3 drops every result, so the rest is not worth decoding.
                        if (generation != prepared.generation) throw StaleChunk()
                        analysingFrom(results.size)
                        // Let foreground dispatchers run between independent tracks.
                        yield()
                    } }
                }
            } catch (_: StaleChunk) {
                // Phase 3 sees the new generation and keeps nothing.
            } catch (halted: AnalysisStalled) {
                // The backend stopped the chunk: what it got to is installed below, the rest was not tried.
                stalled = true
                println("SMART: analysis stalled (${halted.message})")
            } finally {
                mutableAnalysing.value = null
            }
        }
        // Phase 3, under the engine lock again: install what is still wanted, encode text, persist.
        mutex.withLock {
            val errors = prepared.errors
            var indexed = 0
            // A clear or release invalidates the whole chunk. Never reopen the text model,
            // checkpoint a stale batch or put a released engine back into Ready.
            if (prepared.generation != generation || mutableState.value !is EngineState.Ready) {
                return@withLock IndexReport(indexed = 0, failed = errors.size, errors = errors, stalled = stalled)
            }
            for ((track, result) in results) {
                // A track removed or changed meanwhile (sync, rescan) keeps no stale vector.
                if (knownTracks[track.id]?.audioVectorIdentity() != track.audioVectorIdentity()) continue
                result.fold(
                    onSuccess = { vector ->
                        seedTimeouts.remove(track.id)
                        val rejection = validateAndUpsert(track, vector)
                        if (rejection == null) indexed++ else errors[track.id] = rejection
                    },
                    onFailure = { throwable ->
                        val error = throwable.toEngineError()
                        errors[track.id] = error
                        if (error is EngineError.InvalidAudio) {
                            rememberAudioFailure(track)
                        } else {
                            forgetAudioFailure(track.id)
                        }
                    },
                )
            }
            val alreadyIndexed = prepared.alreadyIndexed
            // Text is encoded here rather than at query time: the encoder costs milliseconds per track,
            // but a whole library of it would stall the first SMART press for seconds.
            //
            // Over ALL tracks, not just the ones needing audio: the two indexes fill independently,
            // so a library already embedded before text encoding existed still gets its vectors.
            for (track in tracks) {
                // A rescan can remove tracks or edit tags while their audio is being decoded.
                val current = knownTracks[track.id] ?: continue
                indexTextVector(current)
                indexSemanticTextVector(current)
                yield()
            }
            // Persist dirty work even when this invocation added nothing. A previous save may have
            // failed after the vectors were installed in memory, so `indexed == 0` is not proof
            // that the durable snapshot is current.
            if (persistAfterBatch) {
                persistAudioIndex()
                persistTextIndex()
                persistSemTextIndex()
            }
            mutableState.value = EngineState.Ready(indexedCount = shownVectors())
            IndexReport(
                indexed = indexed,
                failed = errors.size,
                skipped = alreadyIndexed.size,
                errors = errors,
                stalled = stalled,
            )
        }
    }

    override suspend fun retryFailedTracks(ids: List<TrackId>): Int = withContext(dispatcher) {
        mutex.withLock {
            if (mutableState.value !is EngineState.Ready) return@withLock 0
            var cleared = 0
            ids.forEach(seedTimeouts::remove)
            for (id in ids.toSet()) {
                if (audioFailureIdentities.remove(id)) {
                    audioIndexDirty = true
                    cleared++
                }
            }
            // Persist before returning so cancellation of the replacement indexing job cannot
            // resurrect the old marker on process restart.
            persistAudioIndex()
            cleared
        }
    }

    override suspend fun carryOverAudio(
        library: List<TrackDescriptor>,
        carryOvers: List<AudioCarryOver>,
    ): AudioCarryOverResult = withContext(dispatcher) {
        mutex.withLock {
            val none = AudioCarryOverResult(emptySet(), emptySet())
            if (carryOvers.isEmpty() || mutableState.value !is EngineState.Ready) return@withLock none
            val byId = library.associateBy { it.id }
            val applied = HashSet<TrackId>()
            val settled = HashSet<TrackId>()
            for (carry in carryOvers) {
                val track = byId[carry.trackId] ?: continue
                // The last write is not read yet. The library may show one of the saves before it, though, and the
                // vector be under another: all of them are the same audio.
                val awaited = track.sourceRevision in carry.revisions
                if (!awaited) settled += carry.trackId
                val unchanged = carry.trackId in index && carry.revisions.any { revision ->
                    // The identity the vector was made under, had the file kept that revision.
                    val previous = track.copy(sourceRevision = revision)
                    // Recorded container-relative, or (a build before 0.9.4) with the absolute URL: see legacyUris.
                    revision != track.sourceRevision &&
                        (sequenceOf(previous.audioVectorIdentity()) + legacyUris(track).map { previous.audioVectorIdentity(it) })
                            .any { audioVectorIdentities.matches(carry.trackId, it) }
                }
                if (unchanged && (awaited || track.sizeBytes == carry.newLength)) {
                    rekeyAudioVector(track)
                    applied += carry.trackId
                }
            }
            if (applied.isNotEmpty()) {
                audioIndexDirty = true
                // The next sync writes the scores, after the index: their tokens must not get ahead of it.
                energiesMoved = true
                persistAudioIndex()
            }
            AudioCarryOverResult(applied, settled)
        }
    }

    override suspend fun synchronizeLibrary(
        library: List<TrackDescriptor>,
        pruneMissing: Boolean,
        notShown: Set<TrackId>,
    ): Int =
        withContext(dispatcher) {
            mutex.withLock {
                if (mutableState.value !is EngineState.Ready) return@withLock 0
                adoptMovedContainerIdentities(library)
                val liveIds = library.mapTo(HashSet(library.size)) { it.id }
                // A track that is only out of sight is still on the device: dropping its rows as a deleted track's
                // had a folder switched back on, or a track un-hidden, analysed all over again. A partial scan
                // lists only part of them, and so takes none away.
                val named = if (notShown.any(liveIds::contains)) notShown - liveIds else notShown
                val outOfSight = if (pruneMissing) named else (notShownIds + named) - liveIds
                if (outOfSight != notShownIds) {
                    notShownIds = outOfSight
                    // What the snapshot, the transition sample and the count read changed, though no row did.
                    indexRevision++
                    snapshotCache = null
                }
                fun onDevice(id: TrackId): Boolean = id in liveIds || id in outOfSight
                // ids(), not entries(): a copy of every vector only to read its key would be a
                // second index at every launch.
                val staleAudio = if (pruneMissing) {
                    index.ids().filterNot(::onDevice)
                } else {
                    emptyList()
                }
                val staleText = if (pruneMissing) {
                    textIndex?.ids()?.filterNot(::onDevice).orEmpty()
                } else {
                    emptyList()
                }
                val staleSemText = if (pruneMissing) {
                    semTextIndex?.ids()?.filterNot(::onDevice).orEmpty()
                } else {
                    emptyList()
                }
                val staleAudioFailures = if (pruneMissing) {
                    audioFailureIdentities.ids().filterNot(::onDevice)
                } else {
                    emptyList()
                }

                // Compare against the identity persisted WITH each vector, not against
                // knownTracks: that map is intentionally empty after process death. Missing
                // identity means a legacy vector-only snapshot and is a conservative cache miss.
                val changedText = library.mapNotNull { track ->
                    track.id.takeIf { id ->
                        textIndex?.contains(id) == true &&
                            !textVectorIdentities.matches(id, track.textVectorIdentity())
                    }
                }
                val changedSemText = library.mapNotNull { track ->
                    track.id.takeIf { id ->
                        semTextIndex?.contains(id) == true &&
                            !semTextVectorIdentities.matches(id, track.semanticTextVectorIdentity())
                    }
                }
                val changedAudio = library.mapNotNull { track ->
                    track.id.takeIf { id ->
                        id in index && !audioVectorIdentities.matches(id, track.audioVectorIdentity())
                    }
                }
                val changedAudioFailures = library.mapNotNull { track ->
                    track.id.takeIf { id ->
                        id in audioFailureIdentities && !audioFailureIdentities.matches(id, track.audioFailureIdentity())
                    }
                }

                staleAudio.forEach(index::remove)
                staleText.forEach { textIndex?.remove(it) }
                staleSemText.forEach { semTextIndex?.remove(it) }
                changedAudio.forEach(index::remove)
                changedText.forEach { textIndex?.remove(it) }
                changedSemText.forEach { semTextIndex?.remove(it) }
                (staleAudio + changedAudio).forEach(audioVectorIdentities::remove)
                (staleAudioFailures + changedAudioFailures).forEach(audioFailureIdentities::remove)
                (staleText + changedText).forEach(textVectorIdentities::remove)
                (staleSemText + changedSemText).forEach(semTextVectorIdentities::remove)
                (staleAudio + changedAudio).forEach(semanticCache::remove)
                (staleAudio + changedAudio).forEach { energies.remove(it); energyIdentities.remove(it) }
                if (pruneMissing) {
                    val beforeKnown = knownTracks.size
                    knownTracks.retainAll(liveIds::contains)
                    if (knownTracks.size != beforeKnown) semTextCoverageCache = null
                }

                if (
                    staleAudio.isNotEmpty() || changedAudio.isNotEmpty() ||
                    staleAudioFailures.isNotEmpty() || changedAudioFailures.isNotEmpty()
                ) {
                    audioIndexDirty = true
                }
                if (staleText.isNotEmpty() || changedText.isNotEmpty()) textIndexDirty = true
                if (staleSemText.isNotEmpty() || changedSemText.isNotEmpty()) semTextIndexDirty = true
                if (
                    staleAudio.isNotEmpty() ||
                    staleText.isNotEmpty() ||
                    staleSemText.isNotEmpty() ||
                    changedAudio.isNotEmpty() ||
                    changedText.isNotEmpty() ||
                    changedSemText.isNotEmpty()
                ) {
                    indexRevision++
                    snapshotCache = null
                }
                if (staleAudio.isNotEmpty() || changedAudio.isNotEmpty()) audioRevision++
                // Also retries an earlier failed save when reconciliation itself made no change.
                // Cache invalidation above precedes I/O because a failed save must not make the
                // already-mutated in-memory indexes appear to have their previous revision.
                persistAudioIndex()
                persistTextIndex()
                persistSemTextIndex()
                if (energiesMoved && !audioIndexDirty) {
                    energiesMoved = false
                    persistEnergies()
                }
                rememberTracks(library)
                shareLibraryIds()
                mutableState.value = EngineState.Ready(indexedCount = shownVectors())
                (staleAudio + changedAudio).distinct().size
            }
        }

    override suspend fun nextTrack(context: ListeningContext): NextTrackResult = withContext(dispatcher) {
        mutex.withLock {
            if (mutableState.value !is EngineState.Ready) {
                return@withLock NextTrackResult.Failure(EngineError.ModelUnavailable)
            }
            if (index.size == 0) {
                return@withLock NextTrackResult.Failure(EngineError.NotIndexed)
            }

            val seed = context.seed
            // Prefer the stored vector — no inference cost (and no model load) for indexed seeds.
            val seedVector = index.vector(seed.id)
                ?: run {
                    if (hasRememberedAudioFailure(seed)) {
                        return@withLock NextTrackResult.Failure(EngineError.InvalidAudio())
                    }
                    // D1: a seed whose embed timed out this session is not waited on again by a press; the pass
                    // retries it (and its retry ledger decides when to give up).
                    if (seed.audioVectorIdentity() == seedTimeouts[seed.id]) {
                        return@withLock NextTrackResult.Failure(EngineError.AudioUnavailable("Seed analysis timed out earlier"))
                    }
                    if (seed.audioUri.isNullOrBlank()) {
                        rememberAudioFailure(seed)
                        persistAudioIndex()
                        return@withLock NextTrackResult.Failure(
                            EngineError.InvalidAudio("No audio URI"),
                        )
                    }
                    ensureAudioModel().onFailure { throwable ->
                        return@withLock NextTrackResult.Failure(throwable.toEngineError())
                    }
                    embedding { backend.embed(seed) }.getOrElse { throwable ->
                        val error = throwable.toEngineError()
                        if (error is EngineError.InvalidAudio) {
                            rememberAudioFailure(seed)
                            persistAudioIndex()
                        }
                        if (error.isAnalysisTimeout()) seedTimeouts[seed.id] = seed.audioVectorIdentity()
                        return@withLock NextTrackResult.Failure(error)
                    }
                }
            if (seedVector.size != config.embeddingDim) {
                return@withLock NextTrackResult.Failure(
                    EngineError.BackendFailure(
                        "Backend produced a ${seedVector.size}-dim vector for ${seed.id.value}, " +
                            "expected ${config.embeddingDim}",
                    ),
                )
            }

            val excluded = buildSet {
                add(seed.id)
                addAll(context.recentTrackIds)
                addAll(context.excludedTrackIds)
                // Out of sight is never offered, here as in a plan.
                addAll(notShownIds)
            }
            val best = index.nearest(query = seedVector, k = 1, exclude = excluded).firstOrNull()
                ?: return@withLock NextTrackResult.NoCandidates
            NextTrackResult.Match(trackId = best.trackId, similarity = best.score)
        }
    }

    override suspend fun missingFromIndex(ids: List<TrackId>): Int = withContext(dispatcher) {
        mutex.withLock {
            ids.count { id ->
                id !in index && knownTracks[id]?.let { !hasRememberedAudioFailure(it) } != false
            }
        }
    }

    override suspend fun missingFromIndexOf(tracks: List<TrackDescriptor>): Int = withContext(dispatcher) {
        mutex.withLock {
            tracks.count { track -> track.id !in index && !hasRememberedAudioFailure(knownTracks[track.id] ?: track) }
        }
    }

    override suspend fun embedding(trackId: TrackId): FloatArray? = withContext(dispatcher) {
        mutex.withLock { index.vector(trackId) }
    }

    override suspend fun energy(trackId: TrackId): Double? = withContext(dispatcher) {
        mutex.withLock { energies[trackId]?.toDouble() }
    }

    override suspend fun transitionFit(from: TrackId, to: TrackId): TransitionFit? = withContext(dispatcher) {
        mutex.withLock {
            val outgoing = index.vector(from) ?: return@withLock null
            val incoming = index.vector(to) ?: return@withLock null
            val sample = transitionSampleLocked().filter { it != from && it != to }
            val others = FloatArray(sample.size)
            var count = 0
            for (id in sample) {
                val similarity = index.vector(id)?.let { transitionCosine(outgoing, it) } ?: continue
                if (similarity.isFinite()) others[count++] = similarity
            }
            val closeness = closenessPercentile(transitionCosine(outgoing, incoming), others.copyOf(count))
                ?: return@withLock null
            val spread = interquartileRange(sample.mapNotNull { energies[it]?.toDouble() }.toDoubleArray())
            TransitionFit(
                closeness = closeness,
                energyGap = energyGap(energies[from]?.toDouble(), energies[to]?.toDouble(), spread),
            )
        }
    }

    /**
     * The library tracks a transition is placed against: a fixed random [TRANSITION_SAMPLE_SIZE] of
     * the audio index, redrawn only when the index changes, so a seam reads the same each time.
     */
    private fun transitionSampleLocked(): List<TrackId> {
        transitionSample?.takeIf { it.first == indexRevision }?.let { return it.second }
        val drawn = index.ids().filterNot(notShownIds::contains).sortedBy { it.value }
            .shuffled(kotlin.random.Random(TRANSITION_SAMPLE_SEED))
            .take(TRANSITION_SAMPLE_SIZE)
        transitionSample = indexRevision to drawn
        return drawn
    }

    /**
     * One short lock acquisition for the whole press, on the caller's thread (not the engine dispatcher, which may be
     * running other work): indexing's inference never holds this lock, so the read waits at most for a bookkeeping
     * step, never for an encoder batch (audits 05 #2 / #5).
     */
    override suspend fun audioRows(ids: Collection<TrackId>): AudioRows = mutex.withLock {
        retryRestoreIfDue()
        val vectors = HashMap<TrackId, FloatArray>(ids.size * 2)
        val es = HashMap<TrackId, Double>(ids.size * 2)
        for (id in ids) {
            index.vector(id)?.let { vectors[id] = it }
            energies[id]?.let { es[id] = it.toDouble() }
        }
        AudioRows(vectors, es)
    }

    /** Only the rows' places are looked up under the lock, some at a time; a stored row is never written again. */
    override suspend fun storedAudioRows(tracks: Collection<TrackDescriptor>): Map<TrackId, StoredVectorRow> {
        val rows = HashMap<TrackId, StoredVectorRow>(tracks.size * 2)
        for (part in tracks.chunked(ROWS_PER_HOLD)) {
            mutex.withLock {
                for (track in part) {
                    val row = index.storedRow(track.id) ?: continue
                    val ofThisFile = audioVectorIdentities.matches(track.id, track.audioVectorIdentity()) ||
                        legacyUris(track).any { audioVectorIdentities.matches(track.id, track.audioVectorIdentity(it)) }
                    if (ofThisFile) rows[track.id] = row
                }
            }
        }
        return rows
    }

    override fun audioEnvelopeRefused(): Boolean = audioEnvelopeRefusedNow

    override suspend fun rememberAudioFailures(tracks: List<TrackDescriptor>): Unit = withContext(dispatcher) {
        mutex.withLock {
            if (mutableState.value !is EngineState.Ready) return@withLock
            for (track in tracks) {
                if (track.id in index) continue
                if (knownTracks[track.id]?.audioVectorIdentity() != track.audioVectorIdentity()) continue
                rememberAudioFailure(track)
            }
            // Durable at once: the app's ledger has already let go of these tracks.
            persistForPlayback("audio", ::persistAudioIndex)
        }
    }

    /** Seeds whose embed timed out in this process, by their vector identity (D1); cleared when the pass analyses them. */
    private val seedTimeouts = HashMap<TrackId, String>()

    override fun setAnalysisPacing(slow: Boolean): Unit = backend.setAnalysisPacing(slow)

    override suspend fun prepareAudioAnalysis(): Unit = withContext(dispatcher) {
        mutex.withLock {
            // Only where indexing itself would load it (see indexLibrary's phase 1).
            if (mutableState.value is EngineState.Ready && !audioRestoreFailed) ensureAudioModel()
        }
    }

    override suspend fun rememberedAudioFailures(tracks: List<TrackDescriptor>): Map<TrackId, EngineError> =
        withContext(dispatcher) {
            mutex.withLock {
                if (mutableState.value !is EngineState.Ready) return@withLock emptyMap()
                tracks.filter { it.id !in index && hasRememberedAudioFailure(it) }
                    .associate { it.id to EngineError.InvalidAudio() }
            }
        }

    override suspend fun energyCoverage(): Pair<Int, Int> = withContext(dispatcher) {
        mutex.withLock { index.size to energies.size }
    }

    override suspend fun ensureEnergies(): Int = withContext(dispatcher) {
        mutex.withLock {
            if (mutableState.value !is EngineState.Ready) return@withLock 0
            val missing = audioVectorIdentities.ids().filter { it !in energies }
            if (missing.isEmpty() || ensureSemanticModel().isFailure) return@withLock 0
            var added = 0
            try {
                for (batch in missing.chunked(SEMANTIC_BATCH_SIZE)) {
                    val rows = batch.mapNotNull { id -> index.vector(id)?.let { id to it } }
                    val outputs = inference.withLock { backend.classify(rows.map { it.second }) }.getOrNull()?.takeIf { it.size == rows.size } ?: continue
                    for (r in rows.indices) {
                        val out = outputs[r]
                        if (out.size <= ENERGY_HIGH_INDEX) continue
                        val e = out[ENERGY_HIGH_INDEX] - out[ENERGY_LOW_INDEX]
                        if (!e.isFinite()) continue
                        energies[rows[r].first] = e
                        audioVectorIdentities.tokenFor(rows[r].first)?.let { energyIdentities[rows[r].first] = it }
                        added++
                    }
                    yield()
                }
            } finally {
                // Also when cancelled part-way: the scores already added stay in memory and are not missing next time.
                if (added > 0) {
                    // The snapshot reads these scores (withEnergy) but is keyed on the index and the semantic cache only.
                    snapshotCache = null
                    withContext(NonCancellable) { persistEnergies() }
                }
            }
            added
        }
    }

    private suspend fun restoreEnergies() {
        val stored = runCatching { energyStore?.loadSnapshot(energyVersion(config.modelVersion)) }.getOrNull() ?: return
        for ((id, v) in stored.entries) {
            // Only e computed from the vector the index holds now.
            val identity = stored.identities[id] ?: continue
            if (v.size != 1 || !v[0].isFinite() || !audioVectorIdentities.matchesStored(id, identity)) continue
            energies[id] = v[0]
            energyIdentities[id] = identity
        }
    }

    /**
     * The stored scores for an index read after the launch (the pass's retry, a press's): at launch none of them
     * matched a vector, so none was taken, and the energy term stayed off until the head ran over the library again.
     */
    private suspend fun restoreEnergiesAfterALateRead() {
        restoreEnergies()
        // The snapshot reads these scores (withEnergy) but is keyed on the index and the semantic cache only.
        snapshotCache = null
    }

    private suspend fun persistEnergies() {
        // As the index itself: while the stored one cannot be read, the scores in memory are those of the few rows
        // embedded since, and saved they replaced the whole library's, which the head then had to compute again.
        if (audioRestoreFailed) return
        val target = energyStore ?: return
        runCatching {
            target.saveSnapshot(
                energyVersion(config.modelVersion),
                StoredIndexSnapshot(
                    entries = energies.mapValues { (_, e) -> floatArrayOf(e) },
                    identities = energyIdentities.toMap(),
                ),
            )
        }
    }

    override suspend fun audioNeighbours(trackId: TrackId, k: Int): List<ScoredTrack> = withContext(dispatcher) {
        mutex.withLock {
            if (k <= 0) return@withLock emptyList()
            val vector = index.vector(trackId) ?: return@withLock emptyList()
            runCatching { index.nearest(vector, k, exclude = notShownIds + trackId) }.getOrDefault(emptyList())
        }
    }

    override suspend fun libraryMixVectors(ids: List<TrackId>): LibraryVectorSpace? =
        withContext(dispatcher) {
            mutex.withLock {
                if (mutableState.value !is EngineState.Ready) return@withLock null
                LibraryVectorFusion.buildFromIndexes(
                    ids = ids,
                    audio = index,
                    metadata = textIndex,
                    audioDim = config.embeddingDim,
                    metadataDim = TextEncoder.TEXT_DIM,
                ).also { rememberMixCoverage(ids, it) }
            }
        }

    override suspend fun libraryMixCoverage(ids: List<TrackId>): LibraryVectorCoverage? =
        withContext(dispatcher) {
            mutex.withLock {
                if (mutableState.value !is EngineState.Ready) return@withLock null
                mixCoverageLocked(ids)
            }
        }

    override suspend fun libraryMixRows(ids: List<TrackId>): LibraryVectorRows? =
        libraryRows(ids, LibraryVectorFusion.METADATA_WEIGHT)

    override suspend fun libraryLayoutRows(ids: List<TrackId>): LibraryVectorRows? =
        libraryRows(ids, LibraryLayout.METADATA_WEIGHT)

    private suspend fun libraryRows(ids: List<TrackId>, metadataWeight: Float): LibraryVectorRows? =
        withContext(dispatcher) {
            mutex.withLock {
                if (mutableState.value !is EngineState.Ready) return@withLock null
                val coverage = mixCoverageLocked(ids) ?: return@withLock null
                val writer = LibraryVectorFusion.rowWriter(
                    coverage = coverage,
                    metadataWeight = metadataWeight,
                    audioDim = config.embeddingDim,
                    metadataDim = TextEncoder.TEXT_DIM,
                )
                val trackIds = coverage.trackIds
                val requested = ids.toList()
                LibraryVectorRows(
                    trackIds = trackIds,
                    dim = writer.dim,
                    source = coverage.source,
                    fingerprint = coverage.fingerprint,
                    // One chunk per lock: SMART waits at most one chunk, never the whole pass.
                    readChunk = { start, count, out ->
                        withContext(dispatcher) {
                            mutex.withLock {
                                for (slot in 0 until count) {
                                    writer.write(trackIds[start + slot], index, textIndex, out, slot * writer.dim)
                                }
                            }
                        }
                    },
                    // Cached while the revision is unchanged; otherwise one hashing pass.
                    verify = {
                        withContext(dispatcher) {
                            mutex.withLock {
                                mutableState.value is EngineState.Ready &&
                                    mixCoverageLocked(requested)?.fingerprint == coverage.fingerprint
                            }
                        }
                    },
                    verifyPopulation = {
                        withContext(dispatcher) {
                            mutex.withLock {
                                mutableState.value is EngineState.Ready &&
                                    mixCoverageLocked(requested)?.let { now ->
                                        now.source == coverage.source && now.trackIds == trackIds
                                    } == true
                            }
                        }
                    },
                )
            }
        }

    /** [libraryMixCoverage] with [mutex] already held. */
    private fun mixCoverageLocked(ids: List<TrackId>): LibraryVectorCoverage? {
        mixCoverageCache?.takeIf { it.revision == indexRevision && it.requestedIds == ids }
            ?.let { return it.coverage }
        return LibraryVectorFusion.coverageFromIndexes(
            ids = ids,
            audio = index,
            metadata = textIndex,
            audioDim = config.embeddingDim,
            metadataDim = TextEncoder.TEXT_DIM,
        ).also { coverage ->
            mixCoverageCache = MixCoverageCache(indexRevision, ids.toList(), coverage)
        }
    }

    override suspend fun libraryMixFeatures(
        ids: List<TrackId>,
        loadMissingSemantics: Boolean,
    ): LibraryMixFeatures? =
        withContext(dispatcher) {
            mutex.withLock {
                if (mutableState.value !is EngineState.Ready) return@withLock null
                val vectorSpace = LibraryVectorFusion.buildFromIndexes(
                    ids = ids,
                    audio = index,
                    metadata = textIndex,
                    audioDim = config.embeddingDim,
                    metadataDim = TextEncoder.TEXT_DIM,
                ) ?: return@withLock null
                rememberMixCoverage(ids, vectorSpace)
                val requested = ids.distinct()
                val missing = requested.mapNotNull { id ->
                    if (id in semanticCache) return@mapNotNull null
                    index.storedRow(id)?.let { id to it }
                }
                // Semantic routing is optional decoration for library worlds. Never wake the
                // heavyweight audio model solely to rebuild a background Map/For You page: a
                // fully restored library (or one containing only remembered bad files) must keep
                // lazy loading intact. If real embedding/query work already loaded the model,
                // opportunistically fill the process cache on this or a later call.
                val shouldLoadSemantics = missing.isNotEmpty() &&
                    (loadMissingSemantics || audioModelLoaded)
                val semanticsAvailable = semanticModelLoaded ||
                    (shouldLoadSemantics && ensureSemanticModel().isSuccess)
                if (semanticsAvailable) cacheSemantics(missing)
                LibraryMixFeatures(
                    vectorSpace = vectorSpace,
                    semantics = requested.mapNotNull { id ->
                        semanticCache[id]?.let { id to it }
                    }.toMap(LinkedHashMap()),
                )
            }
        }

    override suspend fun ensureMetadataVectors(library: List<TrackDescriptor>): Int =
        ensureMetadataVectors(library, persistAfterBatch = true)

    override suspend fun stageMetadataVectors(library: List<TrackDescriptor>): Int =
        ensureMetadataVectors(library, persistAfterBatch = false)

    private suspend fun ensureMetadataVectors(
        library: List<TrackDescriptor>,
        persistAfterBatch: Boolean,
    ): Int = withContext(dispatcher) {
        mutex.withLock {
            if (mutableState.value !is EngineState.Ready) return@withLock 0
            rememberTracks(library)
            var added = 0
            for (track in library) {
                val addedText = indexTextVector(track)
                val addedSem = indexSemanticTextVector(track)
                if (addedText || addedSem) added++
                yield()
            }
            // Also retries metadata that was installed before an earlier save failure when
            // this is the ordinary durable operation. A staged scheduler checkpoints it with
            // persistPendingAnalysis instead.
            if (persistAfterBatch) {
                persistTextIndex()
                persistSemTextIndex()
            }
            added
        }
    }

    override suspend fun persistPendingAnalysis(): Unit = withContext(dispatcher) {
        mutex.withLock {
            // Dirty flags are cleared only after their store returns normally. If either save
            // fails, this (or any later durable operation) retries exactly the outstanding work.
            persistAudioIndex()
            persistTextIndex()
            persistSemTextIndex()
        }
    }

    override suspend fun metadataVectors(): Map<TrackId, FloatArray> = withContext(dispatcher) {
        mutex.withLock { textIndex?.entries().orEmpty() }
    }

    override suspend fun metadataRows(ids: Collection<TrackId>): Map<TrackId, FloatArray> = withContext(dispatcher) {
        mutex.withLock {
            val index = textIndex ?: return@withLock emptyMap()
            val out = HashMap<TrackId, FloatArray>(ids.size * 2)
            for (id in ids) index.vector(id)?.let { out[id] = it }
            out
        }
    }

    override suspend fun warmSearch() {
        withContext(dispatcher) {
            mutex.withLock {
                // A release can win the lock after Search observed Ready. The first query
                // and this warm-up share the same load, regardless of which gets here first.
                if (mutableState.value !is EngineState.Ready) return@withLock
                if ((textIndex?.size ?: 0) > 0 || (supportsSoundSearch && !audioRestoreFailed && index.size > 0)) {
                    ensureTextEncoder()
                }
            }
        }
    }

    override suspend fun semanticSearch(query: String, limit: Int): List<ScoredTrack> =
        withContext(dispatcher) {
            mutex.withLock {
                if (limit <= 0 || query.isBlank() || mutableState.value !is EngineState.Ready) {
                    return@withLock emptyList()
                }
                val encoder = textEncoder ?: return@withLock emptyList()
                val target = textIndex ?: return@withLock emptyList()
                if (target.size == 0 || !ensureTextEncoder()) return@withLock emptyList()
                val vector = runCatching { encoder.encode(query.trim()) }.getOrNull()
                    ?.takeIf { it.size == TextEncoder.TEXT_DIM && it.all(Float::isFinite) }
                    ?: return@withLock emptyList()
                target.nearest(vector, limit, exclude = notShownIds)
            }
        }

    override val supportsSoundSearch: Boolean
        get() = config.modelVersion == AUDIO_MODEL_VERSION && config.embeddingDim == AUDIO_EMBEDDING_DIM &&
            textEncoder?.supportsSoundSearch == true

    override suspend fun soundSearch(query: String, limit: Int): List<ScoredTrack>? =
        withContext(dispatcher) {
            mutex.withLock {
                if (limit <= 0 || query.isBlank() || !supportsSoundSearch ||
                    mutableState.value !is EngineState.Ready || audioRestoreFailed || index.size == 0
                ) return@withLock emptyList()
                if (!ensureTextEncoder()) return@withLock null
                try {
                    val vector = textEncoder?.encodeAudioQuery(query.trim()) ?: return@withLock null
                    if (vector.size != config.embeddingDim ||
                        vector.sumOf { it.toDouble() * it } !in 0.997..1.003
                    ) return@withLock null
                    index.nearest(vector, minOf(limit, index.size), exclude = notShownIds)
                } catch (cancelled: CancellationException) {
                    throw cancelled
                } catch (_: Exception) {
                    null
                }
            }
        }

    override suspend fun smartQueue(
        seed: TrackDescriptor,
        library: List<TrackDescriptor>,
        length: Int,
        history: List<SmartHistoryEvent>,
        companionGroups: List<Set<TrackId>>,
    ): List<TrackId> = planQueue(seed, library, length, history, companionGroups, continueWalk = false)

    override suspend fun continueSmartQueue(
        seed: TrackDescriptor,
        library: List<TrackDescriptor>,
        length: Int,
        history: List<SmartHistoryEvent>,
        companionGroups: List<Set<TrackId>>,
        precedingTrackIds: List<TrackId>,
    ): List<TrackId> = planQueue(
        seed, library, length, history, companionGroups, continueWalk = true, precedingTrackIds = precedingTrackIds,
    )

    override suspend fun continueSmartQueue(
        seed: TrackDescriptor,
        library: List<TrackDescriptor>,
        length: Int,
        history: List<SmartHistoryEvent>,
        companionGroups: List<Set<TrackId>>,
        precedingTrackIds: List<TrackId>,
        personal: io.github.nikitasud.latentjam.smart.personal.PersonalInputs?,
    ): List<TrackId> = planQueue(
        seed, library, length, history, companionGroups, continueWalk = true, precedingTrackIds = precedingTrackIds,
        personal = personal,
    )

    /**
     * [planAudioQueue], except that a plan the heap has no room for is the queue a cold index gets. The snapshot build
     * already answers so; the walk after it (its pool, the personal term, the sequencer) allocates too, and an Error
     * from there reached playback, which catches only exceptions, and ended the process during a press.
     */
    private suspend fun planQueue(
        seed: TrackDescriptor,
        library: List<TrackDescriptor>,
        length: Int,
        history: List<SmartHistoryEvent>,
        companionGroups: List<Set<TrackId>>,
        continueWalk: Boolean,
        precedingTrackIds: List<TrackId> = emptyList(),
        personal: io.github.nikitasud.latentjam.smart.personal.PersonalInputs? = null,
    ): List<TrackId> = try {
        planAudioQueue(seed, library, length, history, companionGroups, continueWalk, precedingTrackIds, personal)
    } catch (exhausted: Error) {
        // Only the heap running out (which common Kotlin cannot name). Any other Error is a bug, and goes on to the
        // caller: as a metadata queue it would be a silent text-only SMART with a log line about memory.
        if (exhausted::class.simpleName != "OutOfMemoryError") throw exhausted
        withContext(dispatcher) {
            mutex.withLock {
                // No cached snapshot is left to hold memory the fallback needs.
                snapshotCache = null
                println("SMART: queue=metadata, the plan did not fit in memory (${exhausted::class.simpleName})")
                metadataFallback(seed, library, length, history, companionGroups)
            }
        }
    }

    private suspend fun planAudioQueue(
        seed: TrackDescriptor,
        library: List<TrackDescriptor>,
        length: Int,
        history: List<SmartHistoryEvent>,
        companionGroups: List<Set<TrackId>>,
        continueWalk: Boolean,
        precedingTrackIds: List<TrackId> = emptyList(),
        personal: io.github.nikitasud.latentjam.smart.personal.PersonalInputs? = null,
    ): List<TrackId> = withContext(dispatcher) {
        mutex.withLock {
            if (mutableState.value !is EngineState.Ready) return@withLock emptyList()
            // Before the seed is looked up: a stored index that is readable now spares embedding the seed again.
            retryRestoreIfDue()
            rememberTracks(library)
            rememberTracks(listOf(seed))
            // Metadata is cheap enough to create on demand and gives first launch an honest local
            // result while the acoustic index is still cold.
            indexTextVector(seed)
            indexSemanticTextVector(seed)
            // In-memory vectors can serve playback even if their durable checkpoint fails.
            // Keep dirty flags intact so indexing or the next query retries the write.
            persistForPlayback("metadata", ::persistTextIndex)
            persistForPlayback("semantic-metadata", ::persistSemTextIndex)

            // First-launch indexing is progressive. Whichever track the listener actually picked
            // must still be a valid anchor even when its background batch has not reached it yet.
            if (seed.id !in index) {
                if (hasRememberedAudioFailure(seed)) {
                    return@withLock metadataFallback(
                        seed, library, length, history, companionGroups,
                    )
                }
                if (seed.audioUri.isNullOrBlank()) {
                    rememberAudioFailure(seed)
                    persistForPlayback("audio", ::persistAudioIndex)
                    return@withLock metadataFallback(
                        seed, library, length, history, companionGroups,
                    )
                }
                val timedOutBefore = seed.audioVectorIdentity() == seedTimeouts[seed.id]
                val vector = (if (timedOutBefore) null else ensureAudioModel().getOrNull()?.let {
                    embedding { backend.embed(seed) }.fold(
                        onSuccess = { it },
                        onFailure = { throwable ->
                            val error = throwable.toEngineError()
                            if (error is EngineError.InvalidAudio) {
                                rememberAudioFailure(seed)
                                persistForPlayback("audio", ::persistAudioIndex)
                            }
                            if (error.isAnalysisTimeout()) seedTimeouts[seed.id] = seed.audioVectorIdentity()
                            null
                        },
                    )
                }) ?: return@withLock metadataFallback(
                    seed, library, length, history, companionGroups,
                )
                if (validateAndUpsert(seed, vector) != null) {
                    return@withLock metadataFallback(
                        seed, library, length, history, companionGroups,
                    )
                }
                persistForPlayback("audio", ::persistAudioIndex)
                mutableState.value = EngineState.Ready(indexedCount = shownVectors())
            }

            // The scorer graph has 100 slots but deliberately supports a shorter, zero-padded
            // pool. Promote once there is both a useful minimum and good coverage of this library;
            // a fixed 64-track gate incorrectly kept a 57-track phone on metadata forever.
            val eligibleIds = library.mapTo(LinkedHashSet()) { it.id }.apply { add(seed.id) }
            val indexedEligible = eligibleIds.count { it in index }
            val requiredAudio = requiredAudioCorpus(eligibleIds.size)
            if (indexedEligible < requiredAudio) {
                println(
                    "SMART: queue=metadata indexed=$indexedEligible/${eligibleIds.size}, " +
                        "required=$requiredAudio",
                )
                return@withLock metadataFallback(
                    seed, library, length, history, companionGroups,
                )
            }

            // The seed anchors every distance the walk measures, so it must be in the snapshot even
            // when the caller left it out — and callers reasonably do, since it is the one track
            // the queue must not repeat. The chain excludes it from its own output regardless.
            val snapshot = try {
                snapshotFor(history)
            } catch (exhausted: Error) {
                // A heap too small for this library's snapshot (OutOfMemoryError, which common Kotlin
                // cannot name; an Exception still reaches the caller as before). The press gets the
                // queue a cold index gets rather than a dead app: the half-built matrices went with
                // the build, and no cached snapshot is left to hold memory the fallback needs.
                snapshotCache = null
                println(
                    "SMART: queue=metadata, the audio snapshot did not fit in memory " +
                        "(${exhausted::class.simpleName})",
                )
                null
            } ?: return@withLock metadataFallback(
                seed, library, length, history, companionGroups,
            )
            val activeEngineB = snapshotEngineB
            val eligibleRows = BooleanArray(snapshot.size) { row ->
                snapshot.tracks[row].id in eligibleIds
            }
            val livePredictor = predictor.takeIf { predictorLoaded }
            println(
                "SMART: queue=${if (livePredictor != null) "audio-scorer" else "audio-geometry"} " +
                    "indexed=$indexedEligible/${eligibleIds.size}, required=$requiredAudio, " +
                    "text=$textStatus",
            )
            // The judged scoring takes marked playlists as points; the shipped chain keeps its quota for them.
            val judged = config.judgedScoring && config.continueAfterExhaustion
            // Only an explicit queue top-up may resume a saved walk. A new start can happen to
            // choose an earlier plan's last track without inheriting that plan's intent or picks.
            // Its preceding queued tracks must also match, edits allowed (continuesSmartPlan); a first
            // chooser call has no local plan identity and can otherwise mistake a manually selected
            // old tail for a continuation. The seed may also be an earlier track of the walk.
            val resume = if (continueWalk && config.continueAfterExhaustion && (companionGroups.isEmpty() || judged)) {
                continuedWalk(seed.id, precedingTrackIds, companionGroups, offered = eligibleIds)
            } else {
                null
            }
            // A missing or evicted walk is not sufficient to identify a fresh playback start.
            val freshStart = continueWalk && precedingTrackIds.isEmpty() && judged && activeEngineB
            val runPenalty = if (judged) artistRunPenalty else 0f
            val tuning = if (judged) {
                ChainTuning(
                    continueAfterExhaustion = true,
                    neighbourhoodBonus = 0f,
                    rerankWeights = (config.correctionWeights?.toFloatArray() ?: Rerank.JUDGED_WEIGHTS).takeIf { config.judgedCorrection },
                    soundFloor = Rerank.SOUND_FLOOR,
                    artistRunPenalty = runPenalty,
                    // Artist variety Off (no run penalty) means no per-queue artist cap either.
                    artistQueueCap = runPenalty > 0f,
                    queueClasses = config.queueClassPenalty.takeIf { it > 0f }?.let(::QueueClasses),
                    theme = config.themeWeights?.let {
                        val base = ThemePool(it.toFloatArray(), config.themeSlots, config.themeBonus)
                        if (activeEngineB) base.withoutEnergyGap() else base
                    },
                    themeDump = SmartTraceHook.themeSink?.let { sink -> { reference: Int, features: FloatArray -> sink(SmartTraceHook.themeLine(snapshot, reference, features)) } },
                    companionPoints = Rerank.COMPANION_POINTS,
                    personal = personal?.let { PersonalTerm(snapshot, it) },
                    engineB = activeEngineB,
                    openingAffinity = freshStart,
                )
            } else {
                ChainTuning(
                    continueAfterExhaustion = config.continueAfterExhaustion,
                    personal = personal?.let { PersonalTerm(snapshot, it) },
                )
            }
            // Defer only for a plan eligible for the additional personal reordering.
            val deferChanged = freshStart && companionGroups.isEmpty() &&
                tuning.personal?.active == true && history.size >= 2 && length > 10
            val planner = SmartChain(
                snapshot,
                livePredictor,
                eligibleRows,
                typicalityWeight = config.typicalityWeight,
                companionGroups = companionGroups,
                tuning = tuning,
                deferPersonalChanged = deferChanged,
            )
            val timeFeatures = clock.timeFeatures()
            val traceSink = SmartTraceHook.sink
            fun plan(walk: ChainWalk?) = planner.build(
                seedId = seed.id,
                length = length,
                timeFeatures = timeFeatures,
                historyEvents = history,
                resume = walk,
                trace = traceSink?.let { sink -> { t: PickTrace -> sink(SmartTraceHook.line(snapshot, seed.id, t)) } },
            )
            var continued = resume
            var chain = plan(resume?.walk)
            // The carried picks keep the artist cap running, so in a library of a few artists they can
            // hold every artist at the cap and end the walk before its first pick. That plan starts a
            // new walk from its seed, as every plan did before the continuation mode, rather than
            // falling back to metadata or to no plan at all.
            if (continued != null && chain.rows.isEmpty()) {
                continued = null
                chain = plan(null)
            }
            // The shipped chain's marked playlists have positional quota turns; retain their planned order.
            // Otherwise bridge the selected tracks locally before handing the plan to playback; a
            // continued walk is bridged from the queue's last track, which plays right before it.
            val continuedFrom = if (continued != null) snapshot.rowOf(seed.id).takeIf { it >= 0 } else null
            // A cache miss or a failed resume can also leave continued null during a top-up.
            // Only protect a real playback start. Unrelated marked lists have no edges in this plan.
            val protectOpening = freshStart &&
                companionGroups.none { group ->
                    seed.id in group || chain.rows.any { row -> snapshot.tracks[row].id in group }
                }
            val baseline = if (companionGroups.isEmpty() || protectOpening) {
                val opening = JourneySequencer.order(
                    snapshot, chain.rows, from = continuedFrom, sameArtistCost = runPenalty,
                    preserveStart = protectOpening,
                )
                // Link the same ten recommendations using the existing journey cost.
                // Respect the prefix selected by the session and skip policy.
                // No extra rearrangement on refills, marked lists or a cold start.
                if (protectOpening && continuedFrom == null && tuning.personal?.active == true &&
                    history.size > 1 && opening.size > 10 && companionGroups.isEmpty()
                ) {
                    val prefix = io.github.nikitasud.latentjam.smart.chain.ListeningContext.protectedCount(history)
                    if (prefix == 5) opening else {
                        val keep = prefix - 1
                        val middle = JourneySequencer.orderOpening(snapshot, opening.subList(keep, 11), sameArtistCost = runPenalty)
                        opening.take(keep) + middle + opening.drop(11)
                    }
                } else opening
            } else if (judged) {
                JourneySequencer.order(
                    snapshot, chain.rows, from = continuedFrom, sameArtistCost = runPenalty,
                    companions = CompanionMembership.build(snapshot.tracks.map { it.id }, companionGroups),
                    togetherCost = Rerank.COMPANION_POINTS.together,
                )
            } else {
                chain.rows
            }
            val changed = if (deferChanged) chain.personalChanged.toMutableSet() else null
            val rows = if (protectOpening && continuedFrom == null &&
                tuning.personal?.active == true && companionGroups.isEmpty()
            ) {
                val profiles = openingProfiles(snapshot, baseline, history)
                io.github.nikitasud.latentjam.smart.chain.Arrange.apply(snapshot, baseline, history, changed, profiles::get)
            } else baseline
            val ids = rows.map { snapshot.tracks[it].id }
            if (changed != null) tuning.personal?.changed(changed)
            val walk = chain.walk?.followingOrder(ids)
            // A continued walk's tracks run on from the seed; a new one starts at the seed.
            if (walk != null && ids.isNotEmpty()) {
                rememberWalk(continued?.through ?: listOf(seed.id), ids, walk, companionGroups)
            }
            ids.ifEmpty {
                // The queue= line above named the audio plan; say which queue is given instead.
                println("SMART: queue=metadata, the audio plan came out empty")
                metadataFallback(seed, library, length, history, companionGroups)
            }
        }
    }

    /**
     * Continuation-mode walks by the last track of the plan that ended them, newest last. Each keeps
     * its tracks in the order the queue plays them, after the track that came right before the first
     * of them (a new walk's seed), and the marked playlists it was planned with. A few entries, so an
     * unrelated request in between (a diagnostic seed, a second queue) does not break the walk a
     * playing queue is following. Only [continueSmartQueue] reads them; an explicit [smartQueue] start
     * always builds a new walk. In memory only: after a restart the next plan starts a new walk.
     */
    private data class CachedWalk(
        val walk: ChainWalk,
        val order: List<TrackId>,
        val companionGroups: List<Set<TrackId>>,
        /** Index in [order] of the track this plan was planned from: where its own rows begin. */
        val plannedAt: Int,
    )

    /** A cached walk as it stood at a top-up's seed, and its tracks up to and including that seed. */
    private class ResumedWalk(val walk: ChainWalk, val through: List<TrackId>)

    private val walks = LinkedHashMap<TrackId, CachedWalk>()

    private fun rememberWalk(
        through: List<TrackId>,
        ids: List<TrackId>,
        walk: ChainWalk,
        companionGroups: List<Set<TrackId>>,
    ) {
        val lastTrack = ids.last()
        // The plan follows [through], so the walk's tracks are those and then the plan, back to the
        // track before its first retained pick: a queue cut back to that pick still finds this walk,
        // not an older one that never saw this plan. Even a one-pick plan keeps its seed, so its
        // predecessor is checked; the walk's intent may be older, so it never stands in for the seed.
        val all = through + ids
        val order = all.takeLast(ChainWalk.WINDOW + 1)
        walks.remove(lastTrack)
        walks[lastTrack] = CachedWalk(
            walk,
            order,
            companionGroups,
            plannedAt = (through.size - 1 - (all.size - order.size)).coerceAtLeast(0),
        )
        while (walks.size > WALKS_KEPT) walks.remove(walks.keys.first())
    }

    /**
     * The walk a top-up from [seed] carries on: the newest that played [seed] after a track the queue
     * still holds before it (continuesSmartPlan). [seed] usually ended that walk's plan. It is an
     * earlier track when the listener removed or moved the queue's last rows, or the app discarded the
     * queue's future to replan it: the walk goes on as it stood at [seed] (ChainWalk.resumedAt). Its
     * picks after [seed] that this request [offered] again are released and may be planned again, so
     * a discarded future is not lost to the replan; the rest — still queued, however far up the
     * listener moved them, or removed, which the controllers keep out of the candidates — count as
     * played. [precedingTrackIds] reach back only a few rows, so they order those picks but do not
     * decide them. An older walk never saw a newer one's picks, so the newer walk wins.
     *
     * Only the plan's OWN rows identify it: the track it was planned from and the picks it made. The
     * walk's older picks belong to earlier plans, and a queue that merely holds the old intent — one
     * track from before the plan's seed — is not the queue this plan was made for.
     *
     * When [seed] is in a marked playlist the walk was not planned with (the listener just marked it,
     * or added [seed] to it), the walk's reference moves to [seed]: the points that keep a marked
     * playlist together follow the reference, and the mark is about the track playing before this plan.
     */
    private fun continuedWalk(
        seed: TrackId,
        precedingTrackIds: List<TrackId>,
        companionGroups: List<Set<TrackId>>,
        offered: Set<TrackId>,
    ): ResumedWalk? {
        val cached = walks.values.lastOrNull { cached ->
            val at = cached.order.indexOf(seed)
            at > cached.plannedAt &&
                continuesSmartPlan(cached.order.subList(cached.plannedAt, at), precedingTrackIds)
        } ?: return null
        val walk = cached.walk.resumedAt(seed, precedingTrackIds, offered::contains)
        val marked = joinsMarkedPlaylist(seed, before = cached.companionGroups, after = companionGroups)
        return ResumedWalk(
            walk = if (marked) walk.reanchoredAt(seed) else walk,
            through = cached.order.subList(0, cached.order.indexOf(seed) + 1).toList(),
        )
    }

    /** Whether [track] is in a marked playlist of [after] it was not in under [before]. */
    private fun joinsMarkedPlaylist(
        track: TrackId,
        before: List<Set<TrackId>>,
        after: List<Set<TrackId>>,
    ): Boolean {
        if (before == after) return false
        val held = before.filterTo(HashSet()) { track in it }
        return after.any { track in it && it !in held }
    }

    private suspend fun IndexStore.clearAudioAnalysis(current: String, previous: List<String>) {
        if (this is VersionedIndexStore) {
            // A custom engine may share the directory. Only the bundled encoder also owns the rollback files.
            clearAnalysisVersions(current, if (config.modelVersion == AUDIO_MODEL_VERSION) previous else emptyList())
        } else {
            clear()
        }
    }

    override suspend fun clearAnalysis() {
        withContext(dispatcher) {
            mutex.withLock {
                seedTimeouts.clear()
                val audioSnapshot = currentAudioSnapshot()
                val metadataSnapshot = currentTextSnapshot()
                val semMetadataSnapshot = currentSemTextSnapshot()
                val failures = mutableListOf<Throwable>()

                // All vector deletions are attempted even if the first fails. Memory stays live until
                // every durable snapshot has been deleted, so a caller never observes a cleared
                // engine while an old snapshot is still known to be recoverable on restart.
                // Cancellation is not a failure: collectClearFailure rethrows it, so a cancelled
                // clear surfaces as cancellation instead of as a repair the caller cannot run, and
                // marks both indexes for rewriting, since a deletion may already have happened.
                runCatching { store.clearAudioAnalysis(config.modelVersion, REPLACED_AUDIO_VERSIONS) }
                    .onFailure { collectClearFailure(failures, it) }
                textStore?.let { target ->
                    runCatching { target.clear() }.onFailure { collectClearFailure(failures, it) }
                }
                semTextStore?.let { target ->
                    runCatching { target.clear() }.onFailure { collectClearFailure(failures, it) }
                }
                // Energy depends on the audio model and its head. Delete it last so failed vector resets keep it warm.
                if (failures.isEmpty() && energyStore != null) {
                    runCatching {
                        energyStore.clearAudioAnalysis(energyVersion(config.modelVersion), REPLACED_ENERGY_VERSIONS)
                    }.onFailure {
                        collectClearFailure(failures, it)
                        persistEnergies()
                    }
                }
                if (failures.isNotEmpty()) {
                    // A successful deletion paired with a failed/ambiguous one would leave the two
                    // indexes at different logical generations. Restore both current snapshots on
                    // a best-effort basis before surfacing the failure; dirty flags retain any
                    // repair that still needs another save attempt in this process.
                    audioIndexDirty = true
                    if (!audioRestoreFailed) runCatching {
                        store.saveSnapshot(config.modelVersion, audioSnapshot)
                    }.onSuccess {
                        audioIndexDirty = false
                    }.onFailure { collectClearFailure(failures, it) }
                    if (textStore != null) {
                        textIndexDirty = true
                        runCatching {
                            textStore.saveSnapshot(TEXT_INDEX_VERSION, metadataSnapshot)
                        }.onSuccess {
                            textIndexDirty = false
                        }.onFailure { collectClearFailure(failures, it) }
                    }
                    if (semTextStore != null) {
                        semTextIndexDirty = true
                        runCatching {
                            semTextStore.saveSnapshot(SEM_TEXT_INDEX_VERSION, semMetadataSnapshot)
                        }.onSuccess {
                            semTextIndexDirty = false
                        }.onFailure { collectClearFailure(failures, it) }
                    }
                    throwAnalysisClearFailure(failures)
                }

                generation++
                // The snapshots are gone, so there is nothing left to protect: an index this session could not read no
                // longer blocks analysis, and the rebuild starts now instead of at the next launch.
                audioRestoreFailed = false
                audioRestoreRetried = false
                audioIndexUnreadableNow = false
                pressRestoreRetries = 0
                audioRestoreFailedAt = null
                index.clear()
                textIndex?.clear()
                semTextIndex?.clear()
                knownTracks.clear()
                audioVectorIdentities.clear()
                audioFailureIdentities.clear()
                textVectorIdentities.clear()
                semTextVectorIdentities.clear()
                audioIndexDirty = false
                textIndexDirty = false
                semTextIndexDirty = false
                audioEnvelopeRefusal.reset()
                textEnvelopeRefusal.reset()
                semTextEnvelopeRefusal.reset()
                audioEnvelopeRefusedNow = false
                semanticCache.clear()
                energies.clear()
                energyIdentities.clear()
                semTextCoverageCache = null
                snapshotEngineB = false
                mixCoverageCache = null
                snapshotCache = null
                indexRevision++
                forgetHub()
                walks.clear()
                if (mutableState.value is EngineState.Ready) {
                    mutableState.value = EngineState.Ready(indexedCount = 0)
                }
            }
        }
    }

    override suspend fun release() {
        withContext(dispatcher) {
            mutex.withLock {
                generation++
                seedTimeouts.clear()
                inference.withLock { backend.close() }
                predictor?.close()
                textEncoder?.close()
                textEncodeCache.clear()
                index.clear()
                textIndex?.clear()
                semTextIndex?.clear()
                knownTracks.clear()
                audioVectorIdentities.clear()
                audioFailureIdentities.clear()
                textVectorIdentities.clear()
                semTextVectorIdentities.clear()
                audioIndexDirty = false
                textIndexDirty = false
                semTextIndexDirty = false
                audioEnvelopeRefusal.reset()
                textEnvelopeRefusal.reset()
                semTextEnvelopeRefusal.reset()
                audioEnvelopeRefusedNow = false
                semanticCache.clear()
                energies.clear()
                energyIdentities.clear()
                semTextCoverageCache = null
                snapshotEngineB = false
                mixCoverageCache = null
                snapshotCache = null
                indexRevision++
                forgetHub()
                walks.clear()
                predictorLoaded = false
                textEncoderLoaded = null
                textEncoderFailedAt = null
                audioModelLoaded = false
                semanticModelLoaded = false
                // The next initialize() reads both stored files again and decides afresh.
                audioRestoreFailed = false
                audioRestoreRetried = false
                audioIndexUnreadableNow = false
                pressRestoreRetries = 0
                audioRestoreFailedAt = null
                mutableState.value = EngineState.Uninitialized
            }
        }
    }

    /**
     * Loads the persisted snapshot into an EMPTY index (a live index is never
     * clobbered on re-initialize). Individually invalid entries are skipped;
     * a missing/mismatched snapshot just means starting empty. The one retry of a
     * read that failed also fills a non-empty index, adopting only the ids it lacks.
     */

    /** What made a restore fail, for the aggregate log line (no ids, no paths). */
    private fun restoreCause(failure: Throwable): String =
        (generateSequence(failure) { it.cause }.firstOrNull { it !is IndexRestoreFailure } ?: failure)::class.simpleName ?: "error"

    /**
     * A press's read of a stored index that failed to load, when one is due (with [mutex] held): at most
     * [RESTORE_RETRIES], each [restoreRetryGap] after the last failure. The indexing pass keeps its own one retry.
     */
    private suspend fun retryRestoreIfDue() {
        if (!audioRestoreFailed || pressRestoreRetries >= RESTORE_RETRIES) return
        if ((audioRestoreFailedAt?.elapsedNow() ?: restoreRetryGap) < restoreRetryGap) return
        restorePersistedIndex()
        // Counted only once the read returned, as the pass's retry is: a press cancelled mid-read used none up.
        pressRestoreRetries++
        if (!audioRestoreFailed) {
            println("SMART: the stored audio index was read on a press's retry $pressRestoreRetries (${index.size} tracks)")
            audioIndexUnreadableNow = false
            restoreEnergiesAfterALateRead()
            if (mutableState.value is EngineState.Ready) mutableState.value = EngineState.Ready(indexedCount = shownVectors())
        }
    }

    private suspend fun restorePersistedIndex() {
        // The retry of a read that failed still reads when a seed was embedded meanwhile; those live rows are kept.
        if (index.size > 0 && !audioRestoreFailed) return
        // Cancellation must not read as "no snapshot": falling through would let initialize()
        // publish Ready(0) and re-embed the whole library instead of restarting the restore.
        // Streamed and adopted one row at a time: the store's rows are this index's only copy of the library. The retry
        // of a read that failed may meet live rows (a seed embedded meanwhile): those are kept, and only the rows this
        // load adopted are dropped again when it turns out unusable (damage found partway, a failed read, cancellation).
        val startedEmpty = index.size == 0
        val adopted = ArrayList<TrackId>()
        fun discardAdopted() {
            audioRevision++
            if (startedEmpty) {
                index.clear()
                audioVectorIdentities.clear()
            } else {
                for (id in adopted) {
                    index.remove(id)
                    audioVectorIdentities.remove(id)
                }
            }
        }
        val failed = try {
            store.loadRows(config.modelVersion) { id, vector, identity ->
                if (id in index) return@loadRows
                // A row the index refuses (a damaged vector) is skipped, and the load goes on. An Error is no bad
                // row: running out of memory here dropped rows without a word, the load ended as a success, and the
                // next save wrote the shortened index over the whole one. It reaches the handler below, which keeps
                // the file on disk and saves nothing over it.
                try {
                    index.adopt(id, vector)
                    adopted += id
                    identity?.let { audioVectorIdentities.putPersisted(id, it) }
                } catch (cancelled: CancellationException) {
                    throw cancelled
                } catch (_: Exception) {
                }
            }
        } catch (cancelled: CancellationException) {
            discardAdopted()
            throw cancelled
        } catch (failure: Throwable) {
            discardAdopted()
            audioRestoreFailed = true
            audioRestoreFailedAt = kotlin.time.TimeSource.Monotonic.markNow()
            println("SMART: the stored audio index could not be read now (${restoreCause(failure)}); kept on disk, retried before indexing")
            return
        }
        audioRestoreFailed = false
        if (failed == null) {
            // No usable snapshot (or damage found partway through it): nothing this load restored stays.
            discardAdopted()
            return
        }
        for ((id, identity) in failed) {
            if (id !in index && id !in audioFailureIdentities && identity.isNotBlank()) {
                audioFailureIdentities.putPersisted(id, identity)
            }
        }
        if (index.size > 0) indexRevision++
        if (adopted.isNotEmpty()) audioRevision++
    }

    /**
     * The last [TEXT_ENCODE_CACHE] text-encoder outputs by input string, as encoded; read and written only under
     * [mutex] (every [indexTextVector] caller holds it). Failed or blank encodes are never kept. It lives as long as
     * the encoder (about 100 KB), not one pass as §5 2d says: an album split over two passes still hits.
     */
    private val textEncodeCache = LinkedHashMap<String, FloatArray>()

    /** [metadata]'s cached encoder output, made the most recent; null when not cached. */
    private fun cachedTextEncode(metadata: String): FloatArray? {
        val hit = textEncodeCache.remove(metadata) ?: return null
        textEncodeCache[metadata] = hit
        return hit
    }

    private fun cacheTextEncode(metadata: String, output: FloatArray) {
        textEncodeCache.remove(metadata)
        textEncodeCache[metadata] = output
        if (textEncodeCache.size > TEXT_ENCODE_CACHE) textEncodeCache.remove(textEncodeCache.keys.first())
    }

    /**
     * Encodes and stores this track's metadata text vector.
     *
     * @return true when a new vector was added, so the caller knows whether to persist.
     */
    private suspend fun indexTextVector(track: TrackDescriptor): Boolean = encodeMetadataEntry(
        track = track,
        target = textIndex,
        metadata = { track.textString() },
        identity = { track.textVectorIdentity() },
        identities = textVectorIdentities,
        onDirty = { textIndexDirty = true },
    )

    private suspend fun indexSemanticTextVector(track: TrackDescriptor): Boolean = encodeMetadataEntry(
        track = track,
        target = semTextIndex,
        metadata = { track.semanticTextString() },
        identity = { track.semanticTextVectorIdentity() },
        identities = semTextVectorIdentities,
        onDirty = { semTextIndexDirty = true },
    )

    private suspend fun encodeMetadataEntry(
        track: TrackDescriptor,
        target: VectorIndex?,
        metadata: () -> String,
        identity: () -> String,
        identities: IdentityDigests,
        onDirty: () -> Unit,
    ): Boolean {
        val encoder = textEncoder ?: return false
        val indexTarget = target ?: return false
        if (track.id in indexTarget) return false
        val input = metadata()
        if (input.isBlank()) return false
        // An album's tracks (or artist-less tracks sharing metadata/semantic metadata) reuse cached output (2d).
        val vector = cachedTextEncode(input)?.copyOf() ?: run {
            if (!ensureTextEncoder()) return false
            runCatching { encoder.encode(input) }.getOrNull()
                ?.also { if (it.size == TextEncoder.TEXT_DIM) cacheTextEncode(input, it.copyOf()) }
                ?: return false
        }
        if (vector.size != TextEncoder.TEXT_DIM) return false
        return runCatching { indexTarget.upsert(track.id, vector) }
            .onSuccess {
                identities.put(track.id, identity())
                onDirty()
                indexRevision++
                snapshotCache = null
            }
            .isSuccess
    }

    /** Returns `null` on success, or the typed rejection reason. */
    private fun validateAndUpsert(track: TrackDescriptor, vector: FloatArray): EngineError? {
        val id = track.id
        if (vector.size != config.embeddingDim) {
            return EngineError.BackendFailure(
                "Backend produced a ${vector.size}-dim vector for ${id.value}, " +
                    "expected ${config.embeddingDim}",
            )
        }
        var normSquared = 0.0
        for (component in vector) {
            if (!component.isFinite()) {
                return EngineError.BackendFailure(
                    "Backend produced a non-finite embedding for ${id.value}",
                )
            }
            normSquared += component.toDouble() * component
        }
        if (!normSquared.isFinite() || normSquared <= 1e-12) {
            return EngineError.BackendFailure(
                "Backend produced a zero-norm embedding for ${id.value}",
            )
        }
        index.upsert(id, vector)
        audioVectorIdentities.put(id, track.audioVectorIdentity())
        audioFailureIdentities.remove(id)
        audioIndexDirty = true
        semanticCache.remove(id)
        energies.remove(id)
        energyIdentities.remove(id)
        indexRevision++
        audioRevision++
        snapshotCache = null
        return null
    }

    /**
     * Ids restored from checkpoints are strings of their own, one copy per table; once the library is known every
     * table holds the library's instances instead (equal strings, so nothing reads differently).
     */
    private fun shareLibraryIds() {
        val canonical = knownTracks::canonicalId
        (index as? InMemoryVectorIndex)?.shareIds(canonical)
        (textIndex as? InMemoryVectorIndex)?.shareIds(canonical)
        (semTextIndex as? InMemoryVectorIndex)?.shareIds(canonical)
        audioVectorIdentities.shareIds(canonical)
        audioFailureIdentities.shareIds(canonical)
        textVectorIdentities.shareIds(canonical)
        semTextVectorIdentities.shareIds(canonical)
    }

    private fun rememberTracks(tracks: List<TrackDescriptor>) {
        for (track in tracks) {
            if (knownTracks[track.id] != track) {
                knownTracks[track.id] = track
                indexRevision++
                snapshotCache = null
            }
        }
    }

    /**
     * Collision-safe canonical identity. Values are length-prefixed, so an opaque URI/title may
     * contain any delimiter without making two different descriptors serialize alike.
     */
    private fun vectorIdentity(version: String, vararg fields: String?): String = buildString {
        append(version)
        for (field in fields) {
            append('|')
            if (field == null) {
                append("-1:")
            } else {
                append(field.length)
                append(':')
                append(field)
            }
        }
    }

    private fun TrackDescriptor.audioVectorIdentity(): String = audioVectorIdentity(ContainerPaths.relative(audioUri))

    /** The vector identity with [uri] in place of the track's (container-relative) URI: the form builds before 0.9.4 used. */
    private fun TrackDescriptor.audioVectorIdentity(uri: String?): String = vectorIdentity(
        if (WindowCoverage.isSingleWindow(durationMs)) AUDIO_SHORT_IDENTITY_VERSION else AUDIO_IDENTITY_VERSION,
        uri,
        durationMs?.toString(),
        sourceRevision,
    )

    private fun TrackDescriptor.audioFailureIdentity(): String = audioFailureIdentity(ContainerPaths.relative(audioUri))

    private fun TrackDescriptor.audioFailureIdentity(uri: String?): String = vectorIdentity(
        (backend as? DecoderRevision)?.failureRevision ?: AUDIO_FAILURE_IDENTITY_VERSION,
        uri,
        durationMs?.toString(),
        sourceRevision,
    )

    private fun TrackDescriptor.trustedPackFacts(): ArtistFacts? {
        val facts = artistKnowledge?.facts(artist, artists.firstOrNull()) ?: return null
        return facts.takeUnless { ScriptLanguage.foreignEntity(it.language, title) }
    }

    private fun TrackDescriptor.isForeignPackEntity(): Boolean {
        val facts = artistKnowledge?.facts(artist, artists.firstOrNull()) ?: return false
        return ScriptLanguage.foreignEntity(facts.language, title)
    }

    private fun TrackDescriptor.textString(includeArtist: Boolean = true): String {
        val facts = trustedPackFacts()
        return TextEncoder.metadataString(
            genre = genre,
            // The pack may have resolved a real primary credit behind a placeholder display tag.
            artist = TrustedMetadata.artist(artist),
            title = title,
            year = year,
            originalYear = originalYear,
            language = language,
            artistLanguage = facts?.language,
            artistDecade = facts?.decade,
            includeArtist = includeArtist,
        )
    }

    private fun TrackDescriptor.semanticTextString(): String = textString(includeArtist = false)

    /** The string itself: a vector is current exactly when it encodes what the track would encode now. */
    private fun TrackDescriptor.textVectorIdentity(): String = vectorIdentity(
        TEXT_IDENTITY_VERSION,
        textString(includeArtist = true),
    )

    private fun TrackDescriptor.semanticTextVectorIdentity(): String = vectorIdentity(
        "${TEXT_IDENTITY_VERSION}-b",
        semanticTextString(),
    )

    /** Container roots older builds' absolute URLs were in ([rememberLegacyContainerRoots]); the current one is always tried. */
    private val legacyContainerRoots = LinkedHashSet<String>()

    override suspend fun rememberLegacyContainerRoots(roots: Collection<String>) {
        if (roots.isEmpty()) return
        withContext(dispatcher) { mutex.withLock { legacyContainerRoots += roots } }
    }

    /**
     * Identities recorded by builds before 0.9.4 named an iOS file by its absolute URL, whose container UUID iOS changes
     * across updates, reinstalls and restores. A row whose recorded identity is that form, with the file as it is now
     * (same duration and revision) at its current URL or at one of [legacyContainerRoots], is re-recorded under the
     * container-relative identity instead of being analysed again. A row matching neither stays a changed row.
     */
    private suspend fun adoptMovedContainerIdentities(library: List<TrackDescriptor>) {
        var moved = 0
        for (track in library) {
            val uri = track.audioUri ?: continue
            if (ContainerPaths.root(uri) == null) continue
            val id = track.id
            val candidates = legacyUris(track)
            if (id in index && !audioVectorIdentities.matches(id, track.audioVectorIdentity()) &&
                candidates.any { audioVectorIdentities.matches(id, track.audioVectorIdentity(it)) }
            ) {
                rekeyAudioVector(track)
                audioIndexDirty = true
                moved++
            }
            if (id in audioFailureIdentities && !audioFailureIdentities.matches(id, track.audioFailureIdentity()) &&
                candidates.any { audioFailureIdentities.matches(id, track.audioFailureIdentity(it)) }
            ) {
                audioFailureIdentities.put(id, track.audioFailureIdentity())
                audioIndexDirty = true
                moved++
            }
        }
        if (moved > 0) {
            println("SMART: $moved stored identities moved to container-relative URLs, kept without analysing them again")
            // Written after the audio index this sync saves (energy tokens must not get ahead of it).
            energiesMoved = true
        }
    }

    /**
     * Records the vector of [track] under the file as it is now, and its energy score with it: a score is found again
     * at the next launch only under the identity of the vector it was computed from.
     */
    private fun rekeyAudioVector(track: TrackDescriptor) {
        val id = track.id
        val before = audioVectorIdentities.tokenFor(id)
        audioVectorIdentities.put(id, track.audioVectorIdentity())
        if (before != null && energyIdentities[id] == before) {
            audioVectorIdentities.tokenFor(id)?.let { energyIdentities[id] = it }
        }
    }

    /** Set when energy tokens were re-recorded ([rekeyAudioVector]); the sync persists them after the index. */
    private var energiesMoved = false

    /** The absolute URLs a build before 0.9.4 may have recorded [track] under: as it is now, and in each known root. */
    private fun legacyUris(track: TrackDescriptor): Sequence<String> {
        val uri = track.audioUri ?: return emptySequence()
        if (ContainerPaths.root(uri) == null) return emptySequence()
        return sequence {
            yield(uri)
            for (root in legacyContainerRoots) ContainerPaths.moved(uri, root)?.takeIf { it != uri }?.let { yield(it) }
        }
    }

    private fun hasRememberedAudioFailure(track: TrackDescriptor): Boolean =
        track.id in audioFailureIdentities && audioFailureIdentities.matches(track.id, track.audioFailureIdentity())

    private fun rememberAudioFailure(track: TrackDescriptor) {
        val identity = track.audioFailureIdentity()
        if (audioFailureIdentities.put(track.id, identity)) {
            audioIndexDirty = true
        }
    }

    private fun forgetAudioFailure(id: TrackId) {
        if (audioFailureIdentities.remove(id)) audioIndexDirty = true
    }

    private suspend fun persistAudioIndex() {
        if (!audioIndexDirty || audioRestoreFailed) return
        val rows = index.size
        if (audioEnvelopeRefusal.covers(rows)) return
        // Only the store call is guarded: a refusal is the store's answer about this snapshot,
        // while building it is engine-local work that must not be mistaken for one.
        val snapshot = currentAudioSnapshot()
        try {
            store.saveSnapshot(config.modelVersion, snapshot)
        } catch (refusal: IllegalArgumentException) {
            noteRefusedSnapshot("audio", rows, refusal, audioEnvelopeRefusal)
            audioEnvelopeRefusedNow = true
            return
        }
        audioIndexDirty = false
        audioEnvelopeRefusal.reset()
        audioEnvelopeRefusedNow = false
    }

    private suspend fun persistTextIndex() {
        if (!textIndexDirty) return
        val targetStore = textStore
        if (targetStore == null) {
            // This engine was intentionally configured without metadata persistence.
            textIndexDirty = false
            return
        }
        val rows = textIndex?.size ?: 0
        if (textEnvelopeRefusal.covers(rows)) return
        val snapshot = currentTextSnapshot()
        try {
            targetStore.saveSnapshot(TEXT_INDEX_VERSION, snapshot)
        } catch (refusal: IllegalArgumentException) {
            noteRefusedSnapshot("metadata", rows, refusal, textEnvelopeRefusal)
            return
        }
        textIndexDirty = false
        textEnvelopeRefusal.reset()
    }

    private suspend fun persistSemTextIndex() {
        if (!semTextIndexDirty) return
        val targetStore = semTextStore
        if (targetStore == null) {
            semTextIndexDirty = false
            return
        }
        val rows = semTextIndex?.size ?: 0
        if (semTextEnvelopeRefusal.covers(rows)) return
        val snapshot = currentSemTextSnapshot()
        try {
            targetStore.saveSnapshot(SEM_TEXT_INDEX_VERSION, snapshot)
        } catch (refusal: IllegalArgumentException) {
            noteRefusedSnapshot("semantic-metadata", rows, refusal, semTextEnvelopeRefusal)
            return
        }
        semTextIndexDirty = false
        semTextEnvelopeRefusal.reset()
    }

    /**
     * Handles a store refusing a complete snapshot as unstorable — the [IllegalArgumentException] a
     * bounded [IndexStore] raises from its own bounds checks (snapshot envelope, entry count,
     * dimension, vector contents) before it touches the durable file.
     *
     * That is an answer about the snapshot, not a failed analysis pass: the in-memory index stays
     * complete, the pass keeps analysing, an already written snapshot stays exactly as it was, and
     * the dirty flag stays set, so a later shrink of the index — or a store with a wider envelope —
     * still writes the checkpoint. The refusal is reported once per episode instead of at every
     * checkpoint, and [memory] then lets later checkpoints of this only-growing index skip the
     * expensive snapshot rebuild.
     *
     * Only [IllegalArgumentException] is treated this way. Real write failures stay visible: the
     * file-backed stores report a failed write/rename/delete as [IllegalStateException] or an I/O
     * error, and cancellation is an [IllegalStateException] too — never an
     * [IllegalArgumentException] — so [CancellationException] keeps reaching the indexing caller.
     */
    private fun noteRefusedSnapshot(
        label: String,
        rows: Int,
        refusal: IllegalArgumentException,
        memory: EnvelopeRefusal,
    ) {
        if (memory.record(rows)) {
            println(
                "SMART: $label index is too large to checkpoint at $rows rows " +
                    "(${refusal.message}); analysis continues without a new snapshot",
            )
        }
    }

    /**
     * Remembers the row count at which a store refused a snapshot as unstorable.
     *
     * A refusal is a property of the snapshot content, so it cannot become storable while the same
     * index only grows — and attempting it again is not free: the store measures every row, encoding
     * each id and identity, before it can refuse, which in a library large enough to hit a 64 MiB
     * envelope means tens of thousands of rows per attempt. Later checkpoints are therefore skipped
     * while the index holds at least as many rows as the refused snapshot; once the index shrinks
     * below that mark the engine tries again, and a successful save ends the episode. An empty
     * snapshot is always attempted: building it costs nothing, and a store that refuses even that
     * must not silence persistence forever.
     */
    private class EnvelopeRefusal {
        /** Rows of the last refused snapshot, or `null` while no refusal is outstanding. */
        private var refusedRows: Int? = null

        /** Whether a snapshot of [currentRows] rows is already known to be unstorable. */
        fun covers(currentRows: Int): Boolean =
            currentRows > 0 && refusedRows?.let { currentRows >= it } == true

        /** Records a refusal at [currentRows]; `true` when this is the episode's first one. */
        fun record(currentRows: Int): Boolean {
            val first = refusedRows == null
            refusedRows = currentRows
            return first
        }

        /** A successful save ends the episode. */
        fun reset() {
            refusedRows = null
        }
    }

    /** Query checkpoint failures must not turn a usable in-memory index into silence. */
    private suspend fun persistForPlayback(kind: String, save: suspend () -> Unit) {
        try {
            save()
        } catch (cancelled: CancellationException) {
            throw cancelled
        } catch (failure: Exception) {
            println("SMART: $kind checkpoint pending retry (${failure::class.simpleName})")
        }
    }

    /**
     * The stored vectors themselves, not copies: a checkpoint is written under [mutex] and the store
     * serializes it before returning (see [IndexStore.saveSnapshot]), so a copy would only be a
     * second index at the moment the library is largest.
     */
    private fun currentAudioSnapshot(): StoredIndexSnapshot {
        val entries = index.storedEntries()
        return StoredIndexSnapshot(
            entries = entries,
            identities = audioVectorIdentities.persisted(entries::containsKey),
            failedIdentities = audioFailureIdentities.persisted { it !in entries },
        )
    }

    /** Shares the stored vectors like [currentAudioSnapshot]. */
    private fun currentTextSnapshot(): StoredIndexSnapshot =
        snapshotOf(textIndex, textVectorIdentities)

    private fun currentSemTextSnapshot(): StoredIndexSnapshot =
        snapshotOf(semTextIndex, semTextVectorIdentities)

    private fun snapshotOf(
        index: VectorIndex?,
        identities: IdentityDigests,
    ): StoredIndexSnapshot {
        val entries = index?.storedEntries().orEmpty()
        return StoredIndexSnapshot(
            entries = entries,
            identities = identities.persisted(entries::containsKey),
        )
    }

    /**
     * Collects a failed snapshot deletion or repair save. Cancellation is never collected: it is
     * rethrown so the caller sees the cancellation instead of an [IllegalStateException] raised
     * after repair attempts that an already cancelled context cannot complete.
     *
     * A cancellation can arrive after its store already deleted the snapshot — on the way back from
     * the store's own IO dispatcher — while memory is still live and nothing is marked to write it
     * again. Left so, the audio snapshot would stay deleted beside the text one, and the next launch
     * would restore an empty audio index and re-embed the library against the surviving text index.
     * Both indexes are marked dirty first, so the next save writes them back from memory together.
     */
    private fun collectClearFailure(failures: MutableList<Throwable>, failure: Throwable) {
        if (failure is CancellationException) {
            audioIndexDirty = true
            textIndexDirty = true
            semTextIndexDirty = true
            throw failure
        }
        failures += failure
    }

    private fun throwAnalysisClearFailure(failures: List<Throwable>): Nothing {
        val failure = IllegalStateException(
            "Could not clear every SMART snapshot; in-memory analysis was retained",
            failures.first(),
        )
        failures.drop(1).forEach(failure::addSuppressed)
        throw failure
    }

    /** The snapshot a SMART plan with [history] reads, for tests that pin its exact contents. */
    internal suspend fun smartSnapshot(history: List<SmartHistoryEvent>): SmartSnapshot? =
        withContext(dispatcher) { mutex.withLock { snapshotFor(history) } }

    /** Records which engine the snapshot a plan is about to read was built for; a change ends the saved walks. */
    private fun noteSnapshotEngine(engineB: Boolean) {
        if (engineB != snapshotEngineB) walks.clear()
        snapshotEngineB = engineB
    }

    private suspend fun snapshotFor(history: List<SmartHistoryEvent>): SmartSnapshot? {
        val wantEngineB = engineBReadyLocked()
        snapshotCache?.takeIf {
            it.revision == indexRevision && it.semanticCount == semanticCache.size && it.wantEngineB == wantEngineB
        }?.let { cache ->
            // A pass that failed left a stand-in: try again, at most every HUB_RETRY_AFTER.
            val key = cache.hubKey
            if (!cache.hubExact && key != null && hubJob?.isActive != true &&
                hubFailedAt.let { it == null || it.elapsedNow() >= HUB_RETRY_AFTER }
            ) {
                startHub(cache.snapshot.centeredAudio, cache.snapshot.tracks.map { it.id }, key)
            }
            noteSnapshotEngine(cache.engineB)
            return cache.snapshot
        }
        // A stale snapshot goes before its replacement is built: holding both would double the peak.
        snapshotCache = null
        // The artist adapter loads on its first descriptor, and a load that runs out of memory leaves
        // it absent for the life of the process. Descriptors are decoded inside the build, after the
        // big matrices, so it is loaded here first, as it was when the rows decoded them up front.
        artistKnowledge?.preload()

        // The rows read the stored vectors in place (see [VectorIndex.storedEntries]): copies would be
        // a second copy of both indexes. Nothing here writes to them. The snapshot keeps them as its
        // raw rows (see ScaledRows), which is safe because every change to either index drops the
        // cached snapshot, so it never reads a vector the index has since replaced.
        // Rows read in place (storedRow): on Android they stay in the index's mapped file, off the Java heap.
        albumArtistGuess = null
        val rows = knownTracks.values().mapNotNull { track ->
            track.toSmartTrack(
                audio = index.storedRow(track.id) ?: return@mapNotNull null,
                text = textIndex?.storedRow(track.id),
                useEngineB = wantEngineB,
            )
        }.toMutableList()
        albumArtistGuess = null
        val knownIds = rows.mapTo(HashSet()) { it.id }
        for (id in history.asSequence().map { it.trackId }.distinct()) {
            // A track out of sight has a stored row now; it stays out, as when it had none.
            if (id in knownIds || id in notShownIds) continue
            rows += SmartTrack(
                id = id,
                audioRow = index.storedRow(id) ?: continue,
                textRow = textIndex?.storedRow(id),
                semTextRow = if (wantEngineB) {
                    semanticText?.get(id)?.let(::ArrayVectorRow) ?: semTextIndex?.storedRow(id)
                } else {
                    null
                },
                meta = TrackMeta(null, null, null, null, null),
            )
        }
        // A confident, script-compatible pack match depends only on the entity. Only the
        // adapter fallback reads text. Never reuse the descriptor of a foreign-script homonym.
        var hub: HubAnswer? = null
        val withEnergy = withEnergy(rows)
        fun build() = SmartSnapshot.build(
            withEnergy,
            batchDotProducts,
            scratchRows,
            descriptorKeyOf = { row ->
                knownTracks[row.id]?.let { track ->
                    val entity = artistKnowledge?.entity(track.artist, track.artists.firstOrNull())
                    if (entity != null && !track.isForeignPackEntity()) entity
                    else DescriptorKey(row.textRow)
                }
            },
            descriptorOf = { row ->
                knownTracks[row.id]?.let { track ->
                    if (track.isForeignPackEntity()) {
                        artistKnowledge?.adapterDescriptor(row.text)
                    } else {
                        artistKnowledge?.descriptor(track.artist, track.artists.firstOrNull())
                            ?: artistKnowledge?.adapterDescriptor(row.text)
                    }
                }
            },
            hubPenaltyOf = if (config.backgroundHub) { ids -> hubPenaltyFor(ids).let { (answer, penalty) -> hub = answer; penalty } } else null,
        )
        val knowledge = artistKnowledge
        val snapshot = (if (knowledge == null) build() else knowledge.forManyTracks(::build)) ?: return null
        val built = hub
        // A hub computed inline (no kept one fitted these rows) is kept for the next build over the same rows.
        if (built != null && built.exact && hubCache?.key != built.key) {
            hubCache = HubCache(built.key, snapshot.tracks.map { it.id }, snapshot.hubPenalty)
        }
        val activeEngineB = wantEngineB && (semanticText != null || snapshot.semanticText != null)
        snapshotCache = SnapshotCache(
            indexRevision,
            semanticCache.size,
            snapshot,
            built?.key,
            built?.exact ?: true,
            wantEngineB = wantEngineB,
            engineB = activeEngineB,
        )
        noteSnapshotEngine(activeEngineB)
        if (built != null && !built.exact) {
            startHub(snapshot.centeredAudio, snapshot.tracks.map { it.id }, built.key)
        } else if (built != null && hubJobKey != built.key) {
            // Exact already: a pass still running for other rows would only replace this hub with theirs.
            hubJob?.cancel()
        }
        return snapshot
    }

    /** The rows a hub penalty was computed for: the audio rows' revision and the ids in row order. */
    private data class HubKey(val audioRevision: Long, val rows: Int, val digest: Long)

    private class HubCache(val key: HubKey, val ids: List<TrackId>, val penalty: FloatArray)

    /** What [hubPenaltyFor] gave a build: for which rows, and whether it is the exact penalty or a stand-in. */
    private class HubAnswer(val key: HubKey, val exact: Boolean)

    private fun hubKeyOf(ids: List<TrackId>): HubKey {
        var digest = -0x340d631b7bdddcdbL // FNV-1a over the ids' UTF-16 units, one separator between ids
        for (id in ids) {
            for (unit in id.value) digest = (digest xor unit.code.toLong()) * 0x100000001b3L
            digest = (digest xor 0x1FL) * 0x100000001b3L
        }
        return HubKey(audioRevision, ids.size, digest)
    }

    /**
     * A snapshot's hub penalty under [SmartEngineConfig.backgroundHub]: the kept one when it was computed for exactly
     * these rows, else none (null): the build computes it inline, as every build did before 0.9.4, and [snapshotFor]
     * keeps it. A plan never uses a stand-in (zeros or another row set's values): queues stay the ones a hub computed
     * for their own rows gives (review 0.9.4 rounds 1-4). What the kept hub saves is the rebuilds over unchanged audio
     * rows: a tag edit, new semantics, history.
     */
    private fun hubPenaltyFor(ids: List<TrackId>): Pair<HubAnswer, FloatArray?> {
        val key = hubKeyOf(ids)
        val cached = hubCache?.takeIf { it.key == key } ?: return HubAnswer(key, exact = true) to null
        return HubAnswer(key, exact = true) to cached.penalty
    }

    /**
     * Starts the background hub pass for the rows [key] names unless it already runs. It holds only the snapshot's
     * centred audio rows (which read the index in place) and the ids, never the snapshot itself: a replaced snapshot
     * is not kept alive by the pass.
     */
    private fun startHub(centered: CentredRows, ids: List<TrackId>, key: HubKey) {
        if (hubJobKey == key && hubJob?.isActive == true) return
        hubJob?.cancel()
        hubJobKey = key
        hubJob = hubScope.launch {
            try {
                runHub(centered, ids, key)
            } catch (cancelled: CancellationException) {
                throw cancelled
            } catch (failure: Throwable) {
                // Out of memory for the anchors, say: plans keep their stand-in, and the next plan tries again.
                println("SMART: the background hub pass failed (${failure::class.simpleName}); plans keep the last hub")
                hubFailedAt = TimeSource.Monotonic.markNow()
            }
        }
    }

    /**
     * [SmartSnapshot.computeHubPenalty] for [centered], a block of rows per hold of [mutex] and the products outside it,
     * so a press waits at most for one block's copy. The rows read the audio index in place, which is sound while
     * [audioRevision] is the one [key] names; any change ends the pass, and the next plan starts another. The same
     * [HubPass] as a snapshot build, fed the same rows in the same order: the same floats. The result goes to every
     * cached snapshot built for exactly these rows, whichever object it is.
     */
    private suspend fun runHub(centered: CentredRows, ids: List<TrackId>, key: HubKey) {
        val n = ids.size
        val dim = SmartSnapshot.AUDIO_DIM
        val pass = mutex.withLock { HubPass(n, dim, SmartSnapshot.HUB_ANCHOR_SAMPLE, scratchRows, batchDotProducts) }
        val penalty = try {
            if (pass.k > 0) {
                val row = FloatArray(dim)
                var next = 0
                while (next < pass.candidates) {
                    val end = minOf(next + SmartSnapshot.HUB_ROW_BLOCK, pass.candidates)
                    val current = mutex.withLock {
                        (audioRevision == key.audioRevision).also { current ->
                            if (current) {
                                for (c in next until end) {
                                    centered.copyRow(pass.anchorRow(c), row)
                                    pass.addAnchor(row)
                                }
                            }
                        }
                    }
                    if (!current) return
                    next = end
                    yield()
                }
                pass.sealAnchors()
                val rows = FloatArray(minOf(SmartSnapshot.HUB_ROW_BLOCK, n) * dim)
                var start = 0
                while (start < n) {
                    val count = minOf(SmartSnapshot.HUB_ROW_BLOCK, n - start)
                    val current = mutex.withLock {
                        (audioRevision == key.audioRevision).also { current ->
                            if (current) for (r in 0 until count) centered.copyRow(start + r, rows, r * dim)
                        }
                    }
                    if (!current) return
                    pass.score(rows, start, count)
                    start += count
                    yield()
                }
                pass.finish()
            } else {
                FloatArray(n)
            }
        } finally {
            pass.close()
        }
        mutex.withLock {
            if (audioRevision != key.audioRevision) return@withLock
            hubCache = HubCache(key, ids, penalty)
            snapshotCache?.takeIf { it.hubKey == key && !it.hubExact }?.let { cache ->
                snapshotCache = cache.copy(snapshot = cache.snapshot.withHubPenalty(penalty), hubExact = true)
            }
        }
    }

    /**
     * [SmartEngineConfig.backgroundHub]: when the kept hub is not for the current audio rows, builds a snapshot (which
     * computes the hub inline, under the engine lock like any build) so the next press finds it. A snapshot cached by
     * nobody else is dropped again: the warm-up keeps no memory a press would not keep.
     */
    override suspend fun warmSmart() {
        if (!config.backgroundHub || warmRefused) return
        withContext(dispatcher) {
            mutex.withLock {
                if (hubJob?.isActive == true) return@withLock
                // The audio rows the last hub was computed for are still the rows: nothing to do, and no build.
                if (hubCache?.key?.audioRevision == audioRevision) return@withLock
                // As a press: too few analysed rows plan from metadata, and build no snapshot.
                if (shownVectors() < requiredAudioCorpus(knownTracks.size)) return@withLock
                val cached = snapshotCache != null
                // A cached snapshot answers at once; a new one starts the pass when its hub is not exact for these rows.
                try {
                    snapshotFor(emptyList())
                } catch (exhausted: Error) {
                    // A heap too small for this library's snapshot: a press falls back to metadata, and the warm-up
                    // stops trying for the life of the process instead of failing at every library change.
                    snapshotCache = null
                    warmRefused = true
                    println("SMART: warm-up skipped, the audio snapshot did not fit in memory (${exhausted::class.simpleName})")
                    return@withLock
                }
                if (!cached) snapshotCache = null
            }
        }
    }

    /** [warmSmart] ran out of memory once in this process. */
    @kotlin.concurrent.Volatile private var warmRefused = false

    /** Waits for the background hub pass in flight, if any (tests). */
    internal suspend fun awaitBackgroundHub() {
        hubJob?.join()
    }

    /** Drops the hub penalty and stops its pass: the rows it was for are gone. Under [mutex]. */
    private fun forgetHub() {
        audioRevision++
        hubCache = null
        hubJob?.cancel()
        hubJob = null
        hubJobKey = null
    }

    /**
     * Fills the chain's energy-smoothness input, which nothing else supplies: the semantic head's
     * energy score, ranked within these rows (see [applyLibraryEnergy]). Rows the head has not seen
     * are classified only when it is already loaded, because a queue must never wait on loading a
     * model for a sequencing hint. A row without semantics keeps NaN, which the term ignores.
     */
    private suspend fun withEnergy(rows: List<SmartTrack>): List<SmartTrack> {
        if (semanticModelLoaded) {
            cacheSemantics(rows.mapNotNull { row -> if (row.id in semanticCache) null else row.id to row.audioRow })
        }
        // The energy pass's stored scores fill rows this process has not classified: a cold start or a process
        // death leaves the semantic head unloaded (it loads only for new tracks or novelty mixes), and SMART would
        // otherwise plan without energy until something else loaded it.
        return applyLibraryEnergy(rows, semanticCache, energies)
    }

    /**
     * The 27 scores of the tracks [Arrange][io.github.nikitasud.latentjam.smart.chain.Arrange] puts in order. The launch
     * brings back one energy number per track, not these, and then nothing loads the head in a fully analysed library:
     * without this the opening stayed in its first order until a new track came in. The head is small (42 KB) and eleven
     * rows take well under a millisecond. They stay out of [semanticCache]: its size keys the snapshot, and a loaded head
     * classifies the whole library when the next one is built. While analysis runs a model, the press does not wait.
     */
    private suspend fun openingProfiles(
        snapshot: SmartSnapshot,
        plan: List<Int>,
        history: List<SmartHistoryEvent>,
    ): Map<TrackId, FloatArray> {
        if (plan.size < OPENING_PROFILES || history.size < 2) return emptyMap()
        val out = HashMap<TrackId, FloatArray>()
        val missing = ArrayList<Pair<TrackId, FloatArray>>()
        for (row in plan.take(OPENING_PROFILES)) {
            val id = snapshot.tracks[row].id
            val known = semanticCache[id]
            if (known != null) out[id] = known.copyScores() else missing += id to (index.vector(id) ?: return emptyMap())
        }
        if (missing.isEmpty() || !inference.tryLock()) return out
        try {
            if (backend.loadSemanticModel().isFailure) return out
            val outputs = backend.classify(missing.map { it.second }).getOrNull()?.takeIf { it.size == missing.size } ?: return out
            for (i in missing.indices) {
                TrackSemantics.fromModelOutput(outputs[i])?.let { out[missing[i].first] = it.copyScores() }
            }
        } finally {
            inference.unlock()
        }
        return out
    }

    /** Classifies [missing] audio vectors into [semanticCache]; rows the head rejects stay absent. */
    private suspend fun cacheSemantics(missing: List<Pair<TrackId, StoredVectorRow>>) {
        for (batch in missing.chunked(SEMANTIC_BATCH_SIZE)) {
            // One batch of rows as arrays at a time, never the whole library's.
            val outputs = inference.withLock { backend.classify(batch.map { it.second.toFloatArray() }) }.getOrNull()
                ?.takeIf { it.size == batch.size }
                ?: continue
            for (row in batch.indices) {
                TrackSemantics.fromModelOutput(outputs[row])?.let { prediction ->
                    semanticCache[batch[row].first] = prediction
                }
            }
            yield()
        }
    }

    private fun currentSemTextRow(track: TrackDescriptor): StoredVectorRow? {
        semanticText?.get(track.id)?.let { return ArrayVectorRow(it) }
        val target = semTextIndex ?: return null
        if (track.semanticTextString().isBlank()) return null
        if (!semTextVectorIdentities.matches(track.id, track.semanticTextVectorIdentity())) return null
        return target.storedRow(track.id)
    }

    private fun TrackDescriptor.toSmartTrack(
        audio: StoredVectorRow,
        text: StoredVectorRow?,
        useEngineB: Boolean,
        keys: List<String>? = if (config.artistSets) artistSetOf(this) else null,
    ): SmartTrack = SmartTrack(
        id = id,
        audioRow = audio,
        textRow = text,
        semTextRow = if (useEngineB) currentSemTextRow(this) else null,
        energy = energy ?: Float.NaN,
        meta = TrackMeta(
            title, TrustedMetadata.artist(artist), rankingAlbum, genre, year, durationMs,
            primaryArtist = TrustedMetadata.artist(artists.firstOrNull()),
            originalYear = originalYear,
            artistSet = keys,
            artistLanguages = packLanguagesOf(this),
            dedupKey = placeholderDedupKey(this, keys),
        ),
    )

    /**
     * The credit's sung languages as the artist pack knows them: those of every main artist (a feat. guest never decides
     * a song's language) that names a pack entity, else the whole-credit lookup the trusted text string reads
     * ([ArtistKnowledge.facts]). Empty when the pack knows nothing; the chain then compares the script language.
     */
    private fun packLanguagesOf(track: TrackDescriptor): Set<String> {
        val knowledge = artistKnowledge ?: return emptySet()
        val out = LinkedHashSet<String>()
        if (config.artistSets) {
            for (key in mainArtistKeysOf(track)) {
                val lang = knowledge.entityFacts(key)?.language ?: continue
                if (!ScriptLanguage.foreignEntity(lang, track.title)) out.add(lang)
            }
        }
        if (out.isEmpty()) track.trustedPackFacts()?.language?.let(out::add)
        if (out.isEmpty()) return emptySet()
        // Few distinct combinations: one shared set each instead of a set per track (snapshot builds hold the lock).
        return languageSets.getOrPut(out) { out }
    }

    /** [packLanguagesOf]'s shared sets; written only by snapshot builds, under [mutex]. */
    private val languageSets = HashMap<Set<String>, Set<String>>()

    /**
     * Album (normalised) → its most credited artist key (ties: first seen): built by the first row of a snapshot build
     * that needs it (a row with no artist, which most libraries lack), dropped by the next build. Under [mutex].
     */
    private var albumArtistGuess: Map<String, String>? = null

    private fun albumArtists(tracks: Iterable<TrackDescriptor>): Map<String, String> {
        val counts = LinkedHashMap<String, LinkedHashMap<String, Int>>()
        for (t in tracks) {
            val album = albumKey(t.rankingAlbum) ?: continue
            val key = (if (config.artistSets) artistSetOf(t) else listOf(HabitSlots.artistKey(t))).firstOrNull { it.isNotEmpty() } ?: continue
            val m = counts.getOrPut(album) { LinkedHashMap() }
            m[key] = (m[key] ?: 0) + 1
        }
        return counts.mapValues { (_, m) -> m.entries.maxBy { it.value }.key }
    }

    private fun albumKey(album: String?): String? =
        album?.takeIf { it.isNotBlank() && !ArtistSets.isPlaceholder(it) }?.let(ArtistSets::normalize)?.takeIf(String::isNotEmpty)

    /**
     * [TrackMeta.dedupKey]: a row with no artist gets a title-repeat identity, never an artist: its album's most credited
     * artist key when the album has credited rows (so an uncredited copy meets its credited one), else
     * ~(album artist / album / file name).
     */
    internal fun placeholderDedupKey(track: TrackDescriptor, artistSet: List<String>?): Pair<String, String>? {
        val keys = artistSet ?: listOf(HabitSlots.artistKey(track)).filter(String::isNotEmpty)
        if (keys.isNotEmpty()) return null
        val title = MetadataRerank.normalizeTitle(track.title).ifEmpty { MetadataRerank.normalizeTitle(track.fileName?.substringBeforeLast('.')) }
        if (title.isEmpty()) return null
        val guess = albumArtistGuess ?: albumArtists(knownTracks.values()).also { albumArtistGuess = it }
        albumKey(track.rankingAlbum)?.let { guess[it] }?.let { return it to title }
        val named = listOf(track.albumArtist, track.rankingAlbum)
            .firstOrNull { !it.isNullOrBlank() && !ArtistSets.isPlaceholder(it) }?.let(ArtistSets::normalize)?.takeIf(String::isNotEmpty)
        if (named != null) return "~$named" to title
        // Only a file name: "01.mp3" in two folders are two songs, so the folder is part of the identity.
        val file = track.fileName?.substringBeforeLast('.')?.takeIf { it.isNotBlank() && !ArtistSets.isPlaceholder(it) }
            ?.let(ArtistSets::normalize)?.takeIf(String::isNotEmpty) ?: return null
        return "~${track.folderPath.orEmpty()}/$file" to title
    }

    override fun artistKeyOf(track: TrackDescriptor): String =
        if (config.artistSets) artistSetOf(track).firstOrNull().orEmpty() else HabitSlots.artistKey(track)

    override suspend fun forgetWalks() {
        withContext(dispatcher) { mutex.withLock { walks.clear() } }
    }

    override fun artistKeysOf(track: TrackDescriptor): List<String> =
        if (config.artistSets) artistSetOf(track).filter(String::isNotEmpty) else super.artistKeysOf(track)

    /**
     * X v5 (smart-research review_ext/FIXES_NIGHT4.md): an excluded name's artist keys against the track's (one artist:
     * any credit of it; several: all of them), then whole segments of the credit and title ([CreditSegments]), then the
     * display match. The names are parsed once here; each track's credit once per test.
     */
    override fun artistExclusion(names: Collection<String>): (TrackDescriptor) -> Boolean {
        val display = super.artistExclusion(names)
        if (!config.artistSets) return display
        val wanted = names.mapNotNull { it.trim().takeIf(String::isNotEmpty) }
        if (wanted.isEmpty()) return display
        val nameKeys = wanted.map { ArtistSets.parse(it, null, unionKnown).artists.toSet() }
        val knownWhole: (String) -> Boolean = { knownArtists.canonicalOf(it) != null }
        return { track ->
            display(track) || run {
                val keys = artistKeyLongsOf(track, unionKnown)
                val credit = track.artist.orEmpty()
                val title = track.title.orEmpty()
                wanted.indices.any { i ->
                    val k = nameKeys[i]
                    (k.isNotEmpty() && (if (k.size == 1) keys.any { it in k } else keys.containsAll(k))) ||
                        CreditSegments.matches(wanted[i], credit, title, knownWhole)
                }
            }
        }
    }

    /** The artist list ArtistSets resolves credits against: the pack's named entities, read once. */
    private val knownArtists: KnownArtists by lazy { artistKnowledge?.knownArtists() ?: KnownArtists.NONE }

    /**
     * One key space for [artistSetOf]: a part the pack names as entity E keys as the name hash of the first spelling seen
     * for E, every other part keeps its own name hash, so spellings that normalise alike always share a key and two names
     * of one entity share one through the alias.
     */
    private val unionKnown: KnownArtists by lazy { EntityAliases(knownArtists) }

    /**
     * [SmartEngineConfig.artistSets]: the track's artists as stable keys, primary first. Credits the file lists one by
     * one (ARTISTS tags) are parsed each; otherwise the display credit and the title's "(feat. …)" are.
     */
    private fun artistSetOf(track: TrackDescriptor): List<String> = artistKeyLongsOf(track, unionKnown).map { it.toULong().toString(36) }

    /** The credit's main artists as pack keys (entity keys where the pack names one), feat. guests left out. */
    private fun mainArtistKeysOf(track: TrackDescriptor): Set<Long> {
        val credits = if (track.artists.size > 1) track.artists else listOf(track.artist.orEmpty())
        val keys = LinkedHashSet<Long>()
        for ((i, credit) in credits.withIndex()) {
            if (TrustedMetadata.artist(credit) == null) continue
            val set = ArtistSets.parse(credit, if (i == 0) track.title else null, knownArtists)
            keys += set.artists.filter { it !in set.featured }
        }
        return keys
    }

    private fun artistKeyLongsOf(track: TrackDescriptor, known: KnownArtists): Set<Long> {
        val credits = if (track.artists.size > 1) track.artists else listOf(track.artist.orEmpty())
        val keys = LinkedHashSet<Long>()
        for ((i, credit) in credits.withIndex()) {
            keys += ArtistSets.parse(credit, if (i == 0) track.title else null, known).artists
        }
        return keys
    }

    private fun metadataFallback(
        seed: TrackDescriptor,
        library: List<TrackDescriptor>,
        length: Int,
        history: List<SmartHistoryEvent>,
        companionGroups: List<Set<TrackId>>,
    ): List<TrackId> = MetadataFallbackQueue.build(
        seed,
        library,
        length,
        textIndex,
        history,
        companionGroups,
    )

    /** Phase 1 of indexing, handed to the inference phase outside the engine lock. */
    private class PreparedIndexing(
        val alreadyIndexed: List<TrackDescriptor>,
        val errors: LinkedHashMap<TrackId, EngineError>,
        val toEmbed: List<TrackDescriptor>,
        val generation: Long,
        val upcoming: List<TrackDescriptor> = emptyList(),
    )
    /** Only used on the adapter path. Equal inputs must have exactly the same floats. */
    private class DescriptorKey(val text: StoredVectorRow?) {
        private val hash: Int = run {
            var h = 17
            if (text != null) for (d in 0 until text.size) h = 31 * h + text[d].toRawBits()
            h
        }

        override fun hashCode(): Int = hash

        override fun equals(other: Any?): Boolean {
            if (other !is DescriptorKey || other.hash != hash) return false
            val a = text
            val b = other.text
            if (a == null || b == null) return a == null && b == null
            if (a.size != b.size) return false
            for (d in 0 until a.size) if (a[d].toRawBits() != b[d].toRawBits()) return false
            return true
        }
    }

    /** [semanticCount] rebuilds the snapshot once more tracks have semantics, and so energy. */
    private data class SnapshotCache(
        val revision: Long,
        val semanticCount: Int,
        val snapshot: SmartSnapshot,
        /** [SmartEngineConfig.backgroundHub]: the rows its hub penalty is for, and whether it is the exact one yet. */
        val hubKey: HubKey? = null,
        val hubExact: Boolean = true,
        val wantEngineB: Boolean = false,
        val engineB: Boolean = false,
    )

    /** Keep the small coverage identity, never the one-shot matrix consumed by clustering. */
    private fun rememberMixCoverage(ids: List<TrackId>, space: LibraryVectorSpace?) {
        mixCoverageCache = MixCoverageCache(
            revision = indexRevision,
            requestedIds = ids.toList(),
            coverage = space?.let {
                LibraryVectorCoverage(it.trackIds, it.source, it.fingerprint, it.dim)
            },
        )
    }

    /** Warm Map/For You visits compare IDs instead of copying and hashing every embedding. */
    private data class MixCoverageCache(
        val revision: Long,
        val requestedIds: List<TrackId>,
        val coverage: LibraryVectorCoverage?,
    )

    private fun Throwable.toEngineError(): EngineError =
        (this as? SmartEngineException)?.error
            ?: EngineError.BackendFailure(message ?: "Unknown backend failure", this)

    private companion object {
        /** A stored index that failed to load is read again at most this often, this far apart (see audioRestoreFailed). */
        const val RESTORE_RETRIES = 3
        val RESTORE_RETRY_GAP = kotlin.time.Duration.parse("10s")
        /** Maximum warm-up requirement for large libraries. */
        const val MIN_AUDIO_CORPUS = 64

        /** Continuation walks kept for requests that continue a plan; see [walks]. */
        const val WALKS_KEPT = 4

        /** Below this, the metadata-only full-library path is more honest than a tiny audio pool. */
        const val MIN_AUDIO_CORPUS_FLOOR = 24

        const val SEMANTIC_BATCH_SIZE = 128

        /** universal_semantic_head's ENERGY_HIGH / ENERGY_LOW outputs (SemanticLabel). */
        const val ENERGY_HIGH_INDEX = 6
        const val ENERGY_LOW_INDEX = 5

        const val AUDIO_IDENTITY_VERSION = "audio-v1"
        private val HUB_RETRY_AFTER = kotlin.time.Duration.parse("5m")
        /** The ten tracks [io.github.nikitasud.latentjam.smart.chain.Arrange] orders and the one after them. */
        private const val OPENING_PROFILES = 11
        private val TEXT_ENCODER_RETRY_GAP = kotlin.time.Duration.parse("30s")
        /**
         * Tracks analysed in one window (duration unknown or at most 10 s): from 0.9.4 a window decoded short is
         * repeated to its length instead of zero-padded ([WindowCoverage]), so only these rows are analysed again.
         */
        const val AUDIO_SHORT_IDENTITY_VERSION = "audio-v1-repeat"
        // v2 deliberately invalidates markers written before transient and deterministic audio
        // failures were separated. Existing vectors keep AUDIO_IDENTITY_VERSION and remain warm.
        const val AUDIO_FAILURE_IDENTITY_VERSION = "audio-failure-v2"
        /**
         * v2: the trusted string gained the original year and a language word. v3: the identity is the
         * encoded string, which can now carry the knowledge pack's language and decade, so a pack update
         * re-encodes exactly the tracks whose string it changes.
         */
        const val TEXT_IDENTITY_VERSION = "text-v3"
        const val SEM_TEXT_INDEX_VERSION = "${TEXT_INDEX_VERSION}-b"

        /** The warm-up floor cannot exceed the remaining library, including its seed. */
        fun requiredAudioCorpus(librarySize: Int): Int {
            val coverageTarget = (librarySize * 4 + 4) / 5
            return maxOf(MIN_AUDIO_CORPUS_FLOOR, coverageTarget)
                .coerceAtMost(minOf(MIN_AUDIO_CORPUS, librarySize))
        }
    }
}

/** Fixed, so the same library always compares a transition against the same tracks. */
private const val TRANSITION_SAMPLE_SEED: Int = 25

/** How many rows [DefaultSimilarityEngine.storedAudioRows] looks up per hold of the engine's lock. */
private const val ROWS_PER_HOLD: Int = 1_024

/** Text-encoder outputs kept for reuse (2d): an album's worth and more. */
private const val TEXT_ENCODE_CACHE: Int = 64

/** Ends a chunk's inference once the engine was cleared or released under it. */
private class StaleChunk : Exception()

private suspend fun EmbeddingBackend.embedEachWith(
    tracks: List<TrackDescriptor>,
    upcoming: List<TrackDescriptor>,
    onResult: suspend (TrackDescriptor, Result<FloatArray>) -> Unit,
) = if (upcoming.isEmpty()) embedEach(tracks, onResult) else embedEach(tracks, upcoming, onResult)
