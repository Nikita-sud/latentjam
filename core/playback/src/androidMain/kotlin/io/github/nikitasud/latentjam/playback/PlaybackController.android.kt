/*
 * Copyright (c) 2026 LatentJam Project
 * SPDX-License-Identifier: Apache-2.0
 */
package io.github.nikitasud.latentjam.playback

import io.github.nikitasud.latentjam.smart.associateById
import io.github.nikitasud.latentjam.smart.associateByIdValue
import android.content.ComponentName
import android.content.Context
import android.content.res.Configuration
import android.graphics.Bitmap
import android.graphics.Canvas
import android.graphics.Color
import android.graphics.Paint
import android.net.Uri
import android.os.Bundle
import android.os.Handler
import android.os.Looper
import android.os.SystemClock
import androidx.media3.common.C
import androidx.media3.common.MediaItem
import androidx.media3.common.MediaLibraryInfo
import androidx.media3.common.MediaMetadata
import androidx.media3.common.PlaybackException
import androidx.media3.common.Player
import androidx.media3.common.Timeline
import androidx.media3.common.util.UnstableApi
import androidx.media3.session.MediaController
import androidx.media3.session.SessionToken
import io.github.nikitasud.latentjam.smart.EngineState
import io.github.nikitasud.latentjam.library.AndroidTrackArtwork
import io.github.nikitasud.latentjam.smart.SimilarityEngine
import io.github.nikitasud.latentjam.smart.TrackDescriptor
import io.github.nikitasud.latentjam.smart.TrackId
import java.io.ByteArrayOutputStream
import java.util.concurrent.atomic.AtomicLong
import kotlinx.coroutines.CoroutineScope
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.Job
import kotlinx.coroutines.NonCancellable
import kotlinx.coroutines.SupervisorJob
import kotlinx.coroutines.delay
import kotlinx.coroutines.flow.drop
import kotlinx.coroutines.flow.MutableStateFlow
import kotlinx.coroutines.channels.BufferOverflow
import kotlinx.coroutines.flow.Flow
import kotlinx.coroutines.flow.MutableSharedFlow
import kotlinx.coroutines.flow.StateFlow
import kotlinx.coroutines.flow.asSharedFlow
import kotlinx.coroutines.flow.asStateFlow
import kotlinx.coroutines.flow.collectLatest
import kotlinx.coroutines.isActive
import kotlinx.coroutines.launch
import kotlinx.coroutines.suspendCancellableCoroutine
import kotlinx.coroutines.sync.Mutex
import kotlinx.coroutines.sync.withLock
import kotlinx.coroutines.withContext
import org.koin.core.module.Module
import org.koin.dsl.module
import kotlin.coroutines.resume
import kotlin.coroutines.resumeWithException

/**
 * Android [PlaybackController]: a `MediaController` bridge onto
 * [PlaybackService]'s ExoPlayer.
 *
 * ### SMART queue strategy
 * OFF and ON map straight onto the player queue (natural order / ExoPlayer's
 * shuffle order). SMART keeps the queue linear and holds a LOOKAHEAD of
 * the configured number of tracks: whenever the queue runs shorter than that, the
 * controller tops it back up from the injected [NextTrackChooser], continuing the walk from
 * the tail each time. Skipping or finishing a track therefore always has
 * somewhere to go, there is a readable queue rather than a single next-track
 * hint, and the played queue doubles as listening history. When the chooser cannot recommend,
 * the queue continues with labelled [NextTrackChooser.continuation] rows rather than running out
 * — and if it did run out, [resumeExhaustedSmartQueue] reopens it.
 *
 * All MediaController access is confined to the main thread, per Media3's threading contract.
 * Immutable queue metadata and MediaItems are prepared on a worker first, so tapping a track in a
 * large library does not make the UI thread construct hundreds of objects before playback starts.
 */
internal class AndroidPlaybackController(
    private val context: Context,
    private val chooser: NextTrackChooser,
    private val engine: SimilarityEngine,
) : PlaybackController {

    private val mainScope = CoroutineScope(SupervisorJob() + Dispatchers.Main)
    private val mutableState = MutableStateFlow(NowPlaying())
    override val state: StateFlow<NowPlaying> = mutableState.asStateFlow()

    private val controllerMutex = Mutex()
    private var controller: MediaController? = null

    /** The newest tap wins even when an older, larger queue takes longer to prepare. */
    private val playRequests = PlayRequests()

    /** Rows queued by hand that a restore of the saved queue has to keep; main thread only. */
    private val awaitingRestore = AndroidRowsAwaitingRestore

    private val userInteractionRevision = AtomicLong()
    override val userPlaybackRevision: Long get() = userInteractionRevision.get()

    private val userChoices = AtomicLong()
    override val userChoiceRevision: Long get() = userChoices.get()

    /** Main-thread-owned identity of the queue used to reject stale SMART inference results. */
    private var queueGeneration = 0L

    /** See [NowPlaying.queueId]; set anew before the player gets the queue, so that no state shows it under the old one. */
    private var queueId = 0L

    /**
     * Remembers a companion-policy invalidation that arrived before SMART had a queue to prune.
     * Playlist loading and launch restore are concurrent; dropping that early signal would restore
     * a saved future planned under the old policy and leave it untouched for the whole lookahead.
     */
    private var smartFutureInvalidationPending = false

    /**
     * Serialises SMART appends.
     *
     * [appendSmartNextIfNeeded] decides whether to append by reading the player, then SUSPENDS in
     * the chooser (the engine plans on its own dispatcher) before it writes. Two invocations that
     * overlap across that suspension both read the pre-append queue, both conclude a track is
     * needed, and both append — which is where consecutive duplicates came from. There is always a
     * second invocation available to overlap: [next] calls this directly while the resulting
     * `onMediaItemTransition` launches another on [mainScope].
     */
    private val appendMutex = Mutex()

    /** The source list for OFF/ON and the complete library for SMART are intentionally separate. */
    private var pool: List<TrackDescriptor> = emptyList()
    private var smartLibrary: List<TrackDescriptor> = emptyList()
    private var smartLibrarySupplied: Boolean = false
    private var smartLookahead: Int = DEFAULT_SMART_LOOKAHEAD

    /**
     * Queue rows that exist because SMART could not recommend, not because it did. Published so
     * the queue can say so, and pruned with the queue itself — a row that left takes its label
     * with it, and a track the recommender later picks on its own merits is not still marked.
     */
    private val smartContinuationIds = mutableSetOf<TrackId>()

    /**
     * SMART's plan position for each row it recommended — see [NowPlaying.smartPlanPositions].
     * Replaced, narrowed and pruned together with [smartContinuationIds].
     */
    private val smartPlanPositions = mutableMapOf<TrackId, Int>()

    /**
     * Tracks the listener removed from this queue, in any mode, which SMART's top-ups no longer offer
     * (see [recordSmartRemoval]). Not rows, so not pruned with the queue: cleared with the labels above
     * when a new queue replaces this one — including one installed from outside the app, which
     * only the service sees arrive (see [AndroidPlaybackStarts.externalQueues]).
     */
    private val smartRemovedIds = mutableSetOf<TrackId>()

    private var poolById: Map<String, TrackDescriptor> = emptyMap()
    private var smartById: Map<String, TrackDescriptor> = emptyMap()
    private val followedShuffle = FollowedShuffleMode()
    private var mode: ShuffleMode by followedShuffle::mode

    /** Bridges the few milliseconds between a Play-from-cold callback and timeline installation. */
    private var anticipatedResumption: MediaPlaybackResume? = null

    /** Rebuilt only when the queue actually changes; shared by ticker emissions. */
    private var cachedQueue: List<TrackDescriptor> = emptyList()
    /** Maps each user-visible queue row back to Media3's physical playlist index. */
    private var cachedQueueMediaIndices: List<Int> = emptyList()
    private var cachedVisibleQueueIndices = IntArray(0)
    private val continuationSnapshot = PlaybackContinuationSnapshot()
    private val planPositionSnapshot = PlaybackPlanPositionSnapshot()
    private val pendingAdvance = PendingPlaybackAdvance()

    /** Main-thread only: an edit of several player commands is under way; see [retainQueue]. */
    private var bulkQueueEdit = false

    /**
     * Main-thread only: the row the player stopped at by itself, at its end ([NowPlaying.pausedAtItemEnd]); null once
     * it plays again or the listener seeks. Kept by id: a new cover or tag for that row re-describes it and changes
     * nothing about where it stands.
     */
    private var pausedAtEndOfId: String? = null
    private var tickerJob: Job? = null
    private var repeat: RepeatMode = RepeatMode.OFF

    /**
     * Identities already attempted by the current automatic fatal-error recovery chain.
     *
     * Media3 reports each unreadable item asynchronously. Keeping identities rather than physical
     * indices survives shuffle-order changes and makes the chain bounded even with repeat-all
     * enabled. Manual transport commands clear it because they are a fresh user request and may
     * follow a transient I/O failure.
     */
    private val failedRecoveryIds = mutableSetOf<String>()

    /** The audio output's last failure; see [outputFailureStep]. */
    private var lastOutputFailure: OutputFailure? = null

    /** Where the current recovery chain began; forgotten with [failedRecoveryIds]. */
    private var recoveryOrigin: RecoveryOrigin? = null
    private val mutablePlaybackFailures =
        MutableSharedFlow<PlaybackFailure>(extraBufferCapacity = 8, onBufferOverflow = BufferOverflow.DROP_OLDEST)
    override val playbackFailures: Flow<PlaybackFailure> = mutablePlaybackFailures.asSharedFlow()

    /** Tracks put back after an audio-output failure under a crossfade overlap; once each until playback is ready. */
    private val sinkResumedIds = mutableSetOf<String>()

    /** The "no cover" tile, rendered once per light and dark. */
    private val fallbackArtworkCache = HashMap<String, ByteArray>(2)
    private val fallbackArtworkInFlight = mutableSetOf<String>()

    init {
        mainScope.launch {
            AndroidShuffleModeRegistry.mode.collectLatest(::applyShuffleMode)
        }
        // The service records how each play began after this controller has already shown the
        // track (its masked guess comes first); publish the record as soon as it lands.
        mainScope.launch {
            AndroidPlaybackStarts.current.collect { pushState() }
        }
        // Android Auto, a voice request or another app replaced the queue without passing through
        // play() or restoreQueue(): its SMART top-ups must not keep skipping what the listener
        // removed from the queue before it. The first, replayed value finds nothing to forget.
        mainScope.launch {
            AndroidPlaybackStarts.externalQueues.collect { smartRemovedIds.clear() }
        }
        // Such a queue is the listener choosing music as much as a tap in the app is. The replayed value is of a
        // queue from before this controller, and no choice made since.
        mainScope.launch {
            AndroidPlaybackStarts.externalQueues.drop(1).collect {
                userChoices.incrementAndGet()
                // Also here: a queue that is not found in the player exactly as announced is never adopted.
                queueId++
            }
        }
        // The service owns the pause fade for every source; a pause on its way shows as paused.
        mainScope.launch {
            AndroidTransportFade.pausePending.collect { pushState() }
        }
    }

    private val playerListener = object : Player.Listener {
        override fun onMediaItemTransition(mediaItem: MediaItem?, reason: Int) {
            pendingAdvance.invalidate()
            if (controller?.mediaItemCount != 0) anticipatedResumption = null
            controller?.let(::adoptActiveResumption)
            controller?.let(::adoptExternalQueue)
            rebuildQueueSnapshot()
            pushState()
            mainScope.launch {
                decorateCoverlessTrack(mediaItem?.let(::renewedCover))
                appendSmartNextIfNeeded()
            }
        }

        override fun onTimelineChanged(timeline: Timeline, reason: Int) {
            controller?.let { player ->
                awaitingRestore.shown { (0 until player.mediaItemCount).mapTo(HashSet()) { TrackId(player.getMediaItemAt(it).mediaId) } }
            }
            if (controller?.mediaItemCount != 0) anticipatedResumption = null
            controller?.let(::adoptActiveResumption)
            controller?.let(::adoptExternalQueue)
            rebuildQueueSnapshot()
            pushState()
        }

        override fun onIsPlayingChanged(isPlaying: Boolean) {
            updateTicker(isPlaying)
            pushState()
        }

        override fun onPlayWhenReadyChanged(playWhenReady: Boolean, reason: Int) {
            pendingAdvance.invalidate()
            pausedAtEndOfId = controller?.currentMediaItem?.mediaId?.takeIf { pausedAtEndOfItem(playWhenReady, reason) }
            pushState()
        }

        override fun onPlaybackStateChanged(playbackState: Int) {
            // Reaching READY proves the recovery chain found a readable item. Forget failures from
            // that completed chain so a later repeat/session may legitimately retry those tracks.
            if (playbackState == Player.STATE_READY) {
                failedRecoveryIds.clear()
                recoveryOrigin = null
                sinkResumedIds.clear()
            }
            // The one moment no queue transition follows. Without this, a SMART queue that reached
            // its end stayed ended for the rest of the session however ready the engine became.
            if (playbackState == Player.STATE_ENDED) {
                mainScope.launch { resumeExhaustedSmartQueue() }
            }
            pushState()
        }

        override fun onPlayerError(error: PlaybackException) {
            val player = controller ?: return
            // The service restarts this track itself in 16-bit (AndroidFloatOutput): nothing to skip.
            if (error.errorCode == PlaybackException.ERROR_CODE_AUDIO_TRACK_INIT_FAILED && AndroidFloatOutput.isRestarted(error.timestampMs)) return
            val failedId = player.currentMediaItem?.mediaId ?: return
            val reportedIndex = player.currentMediaItemIndex
            // A fatal source failure can leave Media3's index unset even though it still exposes the
            // failing item. Resolve that stable identity back into the physical queue before choosing
            // recovery candidates; treating INDEX_UNSET as terminal would strand readable tail rows.
            val failedIndex = reportedIndex.takeIf { it in 0 until player.mediaItemCount }
                ?: (0 until player.mediaItemCount).firstOrNull { index ->
                    player.getMediaItemAt(index).mediaId == failedId
                }
                ?: run {
                    AndroidCrossfade.settings.interruptedMix = null
                    player.pause()
                    pushState()
                    return
                }
            // A pause still fading out is the listener's; recovery must not undo it.
            val intendedToPlay = player.playWhenReady && !AndroidTransportFade.pausePending.value
            // The audio output failed (not the file) just as a crossfade's next track began: Media3 blames that track,
            // which is readable. It plays on from where its opening had sounded, once, instead of being skipped.
            val outputFailed = error.errorCode == PlaybackException.ERROR_CODE_AUDIO_TRACK_INIT_FAILED ||
                error.errorCode == PlaybackException.ERROR_CODE_AUDIO_TRACK_WRITE_FAILED
            // Only where Media3 put that track back to its start, soon after the failure: not a track playing on past it.
            val interrupted = AndroidCrossfade.settings.interruptedJoin?.takeIf {
                it.mediaId == failedId && System.nanoTime() - it.atNanos <= SINK_RESUME_TTL_NS &&
                    player.currentPosition < it.positionUs / 1000L - SINK_RESUME_SLACK_MS
            }
            if (outputFailed && interrupted != null && sinkResumedIds.add(failedId)) {
                AndroidCrossfade.settings.interruptedJoin = null
                AndroidCrossfade.settings.interruptedMix = null
                val atMs = interrupted.positionUs / 1000L
                AndroidCrossfade.settings.seamLog("seam -> $failedId: audio output failed under its overlap; on at $atMs ms")
                AndroidCrossfade.settings.pendingRise =
                    PendingRise(failedId, interrupted.positionUs, CROSSFADE_CANCEL_MS * 1000L, fromUs = interrupted.positionUs)
                player.seekTo(failedIndex, atMs)
                player.prepare()
                if (intendedToPlay) player.play()
                pushState()
                return
            }
            // The output failed elsewhere in a track (its device went away): the file is sound, so the track goes on once
            // from where it was.
            val outputStep = if (outputFailed) {
                // A clock that runs on while the phone sleeps.
                val now = SystemClock.elapsedRealtime()
                outputFailureStep(
                    lastOutputFailure, failedId, now,
                    mayBeFormat = error.errorCode == PlaybackException.ERROR_CODE_AUDIO_TRACK_INIT_FAILED,
                ).also { lastOutputFailure = OutputFailure(failedId, now) }
            } else {
                null
            }
            if (outputStep == OutputFailureStep.RETRY) {
                player.seekTo(failedIndex, player.currentPosition.coerceAtLeast(0L))
                player.prepare()
                if (intendedToPlay) player.play()
                pushState()
                return
            }
            if (failedRecoveryIds.isEmpty()) {
                recoveryOrigin = RecoveryOrigin(
                    mediaId = failedId,
                    index = failedIndex,
                    positionMs = player.currentPosition.coerceAtLeast(0L),
                    start = AndroidPlaybackStarts.current.value?.takeIf { it.trackId.value == failedId },
                )
            }
            failedRecoveryIds += failedId
            // The listener is told why this row did not play: it is skipped, or playback stops at it, without a word
            // otherwise.
            // Only where the file is the reason: reading and parsing errors, and formats the device cannot decode. An
            // audio output or decoder failure on a file that is sound gets no "could not be read".
            val unsupported = error.errorCode in UNSUPPORTED_FORMAT_ERRORS
            if (unsupported || error.errorCode in FILE_ERROR_CODES) {
                mutablePlaybackFailures.tryEmit(
                    PlaybackFailure(
                        TrackId(failedId),
                        unsupportedFormat = unsupported,
                        title = player.currentMediaItem?.mediaMetadata?.title?.toString(),
                    ),
                )
            }
            val traversalOrder = playerTraversalOrder(player)
            val mediaIds = (0 until player.mediaItemCount).map { player.getMediaItemAt(it).mediaId }
            // A file on storage that is not there (a card taken out) fails like every other row of that storage
            // would: those rows are left out instead of each being tried and failing in turn.
            val missing = if (error.errorCode in FILE_ERROR_CODES) {
                rowsOnMissingStorage(mediaIds, failedId, { trackById(it)?.storageVolume }, storagePresence(context))
            } else {
                emptySet()
            }
            val replacement = if (outputStep == OutputFailureStep.STOP) {
                null
            } else {
                nextPlaybackErrorRecoveryIndex(
                    mediaIds = mediaIds,
                    failedIndex = failedIndex,
                    repeatAll = player.repeatMode == Player.REPEAT_MODE_ALL,
                    traversalOrder = traversalOrder,
                    failedIds = if (missing.isEmpty()) failedRecoveryIds else failedRecoveryIds + missing,
                )
            }

            if (replacement == null) {
                AndroidCrossfade.settings.interruptedMix = null
                // Every reachable row failed exactly once, or cannot be read at all, or there is no output. Stop with honest paused
                // state where the chain began, at the point the listener had reached: parked on the last row
                // tried, the queue and the saved session would have lost their place. A later explicit
                // Play/Next clears the attempt set and may retry after transient storage access returns.
                player.pause()
                val origin = recoveryOrigin
                recoveryOrigin = null
                recoveryReturnRow(mediaIds, failedIndex, origin)?.let { row ->
                    // The interrupted play carries on; going back begins no new one.
                    AndroidPlaybackStarts.announceReturn(TrackId(mediaIds[row]), origin?.start)
                    player.seekTo(row, origin?.positionMs ?: 0L)
                }
                rebuildQueueSnapshot()
                pushState()
                return
            }

            queueGeneration++
            // Nobody chose the replacement: playback moved past an unreadable row by itself.
            announceStart(player, StartCause.AUTO_ADVANCE, replacement)
            // An error under a crossfade overlap whose next track is the replacement: that track's opening was already
            // heard over the failed one's end, so it carries on from there, rising as a Next there would, not from 0:00.
            val crossfade = AndroidCrossfade.settings
            val sounding = crossfade.mixing ?: crossfade.interruptedMix
            crossfade.interruptedMix = null
            val landing = sounding
                ?.takeIf { it.outgoingId == failedId && player.getMediaItemAt(replacement).mediaId == it.incomingId }
                ?.let { plan -> overlapLanding(plan, replacement, player.currentPosition, player.duration) }
            if (landing != null) {
                crossfade.seamLog("seam $failedId -> ${landing.mediaId}: playback error under the overlap; on at ${landing.positionMs} ms")
                crossfade.pendingRise = PendingRise(landing.mediaId, landing.positionMs * 1000L, landing.riseUs, landing.riseFromUs)
                player.seekTo(replacement, landing.positionMs)
            } else {
                player.seekToDefaultPosition(replacement)
            }
            player.prepare()
            if (intendedToPlay) player.play()
            rebuildQueueSnapshot()
            pushState()
        }

        override fun onPositionDiscontinuity(
            oldPosition: Player.PositionInfo,
            newPosition: Player.PositionInfo,
            reason: Int,
        ) {
            // A seek away from the end: the row is no longer played out.
            if (reason == Player.DISCONTINUITY_REASON_SEEK) pausedAtEndOfId = null
            pendingAdvance.invalidate()
            pushState()
        }

        override fun onShuffleModeEnabledChanged(shuffleModeEnabled: Boolean) {
            // Switched outside the app: the registry's flow brings the change ([applyShuffleMode]), and until then
            // nothing is published of a queue that is not in that mode yet.
            if (!followedShuffle.onPlayerShuffle(shuffleModeEnabled)) return
            rebuildQueueSnapshot()
            pushState()
        }

        override fun onRepeatModeChanged(repeatMode: Int) {
            repeat = repeatMode.toLatentJamRepeatMode()
            publishFadeEdges()
            pushState()
        }
    }

    override suspend fun synchronizeWithPlatformSession(): Unit =
        withContext(Dispatchers.Main.immediate) {
            val player = controller()
            adoptActiveResumption(player)
            adoptExternalQueue(player)
            rebuildQueueSnapshot()
            pushState()
        }

    override suspend fun setSmartLibrary(tracks: List<TrackDescriptor>) {
        val prepared = withContext(Dispatchers.Default) {
            tracks.distinctBy { it.id }.let { distinct ->
                distinct to distinct.associateByIdValue()
            }
        }
        withContext(Dispatchers.Main.immediate) {
            val player = controller
            val keepThrough = when {
                player == null || player.mediaItemCount == 0 -> -1
                player.currentMediaItemIndex >= 0 -> player.currentMediaItemIndex
                else -> 0
            }
            // Generated tracks are normally resolved through smartById rather than the source
            // queue's poolById. Preserve the descriptor of every row the player holds before
            // replacing the eligible map, whatever the mode: or excluding the playing artist would
            // make NowPlaying disappear, also for a SMART pick now playing in order or shuffled.
            val queueIds = player?.let { List(it.mediaItemCount) { index -> it.getMediaItemAt(index).mediaId } }.orEmpty()
            val retainedRows = descriptorsLeavingLibrary(queueIds, inLibrary = { it in prepared.second }, known = ::trackById)
            smartLibrary = prepared.first
            smartById = if (retainedRows.isEmpty()) prepared.second else prepared.second.plusTracks(retainedRows)
            smartLibrarySupplied = true
            queueGeneration++
            if (mode == ShuffleMode.SMART && player != null) {
                // An eligibility change is stronger than a queue planned before it. Preserve what
                // already played and the current seed, then remove the future rows SMART itself put
                // there that are newly ineligible. A row the listener queued by hand stays.
                val dropped = smartRowsToDrop(
                    ids = queueIds,
                    keepThrough = keepThrough,
                    eligible = { it in prepared.second },
                    smartOwned = ::isSmartOwned,
                )
                for (index in dropped) player.removeMediaItem(index)
                rebuildQueueSnapshot()
                pushState()
                appendSmartNextIfNeeded()
            } else if (player != null) {
                // A service-owned Auto/resumption queue may have been attached before the library
                // arrived. Refresh its provisional metadata and publish the now-resolved state.
                rebuildQueueSnapshot()
                pushState()
            }
        }
    }

    override suspend fun setSmartQueueLength(length: Int) {
        withContext(Dispatchers.Main.immediate) {
            smartLookahead = length.coerceIn(1, MAX_SMART_LOOKAHEAD)
            appendSmartNextIfNeeded()
        }
    }

    /**
     * Loudness normalisation, the smooth transitions and their overlaps run in the service player's
     * PCM chain ([CrossfadeAudioProcessor]), where each track's gain and fades apply to its own
     * samples — two tracks sound at once during an overlap. This controller only tells it what to
     * do; the player's volume carries the pause/resume fade alone.
     */
    private val crossfade = AndroidCrossfade.settings

    /**
     * The pause/resume and manual-change fades live in the service ([SessionTransportFades]), so the
     * notification, a headset, a car and the tile fade like the app. While the music sounds, this
     * controller asks for a change that waits for its fade through an ordered op; otherwise it sends
     * plain player commands, which the service runs at once and this controller masks at once.
     */
    private fun sounding(player: Player): Boolean =
        player.isPlaying && !AndroidTransportFade.pausePending.value

    override suspend fun setTrackVolumes(volumes: Map<String, Float>) {
        withContext(Dispatchers.Main.immediate) {
            crossfade.trackGains = volumes.mapValues { (_, volume) ->
                if (volume.isFinite()) volume.coerceIn(0f, 1f) else 1f
            }
        }
    }

    private val seamCrossfades = SeamCrossfades(mainScope, engine)

    override suspend fun setAdaptiveCrossfade(enabled: Boolean) {
        withContext(Dispatchers.Main.immediate) {
            seamCrossfades.enabled = enabled
            crossfade.seamFadeMs = if (enabled) {
                { outgoing, incoming, sliderMs -> seamCrossfades.lengthFor(TrackId(outgoing), TrackId(incoming), sliderMs) }
            } else {
                null
            }
            crossfade.onChange?.invoke()
        }
    }

    override suspend fun setTrackSoundSpans(spans: Map<String, SoundSpan>) {
        withContext(Dispatchers.Main.immediate) {
            crossfade.soundSpans = spans.filterValues { it.isValid() }
        }
    }

    override suspend fun setTrackFadeEnds(ends: Map<String, FadeEnd>) {
        withContext(Dispatchers.Main.immediate) {
            crossfade.fadeEnds = ends.filterValues { it.isValid() }
        }
    }

    override suspend fun setFadeEntry(rule: FadeEntryRule?) {
        withContext(Dispatchers.Main.immediate) {
            crossfade.fadeEntryRule = rule
        }
    }

    override suspend fun setCrossfadeSeconds(seconds: Int) {
        withContext(Dispatchers.Main.immediate) {
            crossfade.fadeMs = sanitizeCrossfadeSeconds(seconds) * 1000L
        }
    }

    override suspend fun setFinishingCurrentTrack(finishing: Boolean) {
        withContext(Dispatchers.Main.immediate) { crossfade.finishingTrack = finishing }
    }

    /** Which ends of each queue row fade, for the PCM chain; see [queueFadeEdges]. */
    private fun publishFadeEdges() {
        val player = controller ?: return
        crossfade.edges = queueFadeEdges(
            rows = cachedQueue,
            mediaIndices = cachedQueueMediaIndices,
            repeatsItself = player.repeatMode == Player.REPEAT_MODE_ONE,
        )
    }

    override suspend fun invalidateSmartFuture() {
        withContext(Dispatchers.Main.immediate) {
            // Invalidate before touching the queue so an in-flight chooser cannot commit a row
            // selected under the old companion policy after the replacement tail is installed.
            queueGeneration++
            smartFutureInvalidationPending = true
            val player = controller ?: return@withContext
            if (mode != ShuffleMode.SMART || player.mediaItemCount == 0) return@withContext

            removeUnplayedSmartFuture(player)
            smartFutureInvalidationPending = false
            rebuildQueueSnapshot()
            pushState()
            appendSmartNextIfNeeded()
        }
    }

    override suspend fun play(
        tracks: List<TrackDescriptor>,
        startIndex: Int,
        smartPlanPositions: Map<TrackId, Int>,
    ): Unit = startQueue(tracks, startIndex, smartPlanPositions, keepOrderInSmart = false)

    override suspend fun playInOrder(
        tracks: List<TrackDescriptor>,
        startIndex: Int,
        smartPlanPositions: Map<TrackId, Int>,
    ): Unit = startQueue(tracks, startIndex, smartPlanPositions, keepOrderInSmart = true)

    private suspend fun startQueue(
        tracks: List<TrackDescriptor>,
        startIndex: Int,
        smartPlanPositions: Map<TrackId, Int>,
        keepOrderInSmart: Boolean,
    ) {
        if (tracks.isEmpty()) return
        userInteractionRevision.incrementAndGet()
        userChoices.incrementAndGet()
        val requestGeneration = playRequests.start()
        try {
            startQueue(requestGeneration, tracks, startIndex, smartPlanPositions, keepOrderInSmart)
        } finally {
            playRequests.startEnded()
        }
    }

    private suspend fun startQueue(
        requestGeneration: Long,
        tracks: List<TrackDescriptor>,
        startIndex: Int,
        smartPlanPositions: Map<TrackId, Int>,
        keepOrderInSmart: Boolean,
    ) {
        val modeAtRequest = withContext(Dispatchers.Main.immediate) {
            pendingAdvance.invalidate()
            mode
        }
        var prepared = withContext(Dispatchers.Default) {
            preparePlayback(
                tracks = tracks,
                startIndex = startIndex,
                includeFullQueue = modeAtRequest != ShuffleMode.SMART || keepOrderInSmart,
            )
        }

        while (playRequests.isLatest(requestGeneration)) {
            var needsFullQueue = false
            val committed = withContext(Dispatchers.Main.immediate) {
                if (!playRequests.isLatest(requestGeneration)) return@withContext false
                val player = controller()
                // Building the controller can suspend. A newer tap may have arrived meanwhile.
                if (!playRequests.isLatest(requestGeneration)) return@withContext false

                val currentMode = mode
                val fullQueue = prepared.fullQueue
                if ((currentMode != ShuffleMode.SMART || keepOrderInSmart) && fullQueue == null) {
                    // Shuffle mode changed while the selected SMART item was being prepared. Finish
                    // constructing the natural queue on the worker, then revalidate once more.
                    needsFullQueue = true
                    return@withContext false
                }

                pool = prepared.tracks
                poolById = prepared.byId
                beginFreshRecoveryAttempt()
                queueGeneration++
                queueId++
                val committedQueueGeneration = queueGeneration

                // A manual play request creates new rows, even when their track ids overlap.
                smartContinuationIds.clear()
                this@AndroidPlaybackController.smartPlanPositions.apply {
                    clear()
                    putAll(smartPlanPositions)
                }
                smartRemovedIds.clear()
                AndroidPlaybackStarts.forgetQueued()
                AndroidPlaybackStarts.forgetExternalQueue()
                awaitingRestore.clear()
                planPositionSnapshot.forgetSent()
                anticipatedResumption = null
                AndroidPlaybackStarts.announce(StartCause.USER_PICK, TrackId(prepared.selectedItem.mediaId))
                if (currentMode == ShuffleMode.SMART && keepOrderInSmart) {
                    // A curated start: its rows play in their own order, and SMART's top-up
                    // continues from the last of them once the lookahead runs short.
                    player.setMediaItems(fullQueue!!, prepared.startIndex, 0L)
                    player.shuffleModeEnabled = false
                    smartFutureInvalidationPending = false
                } else if (currentMode == ShuffleMode.SMART) {
                    // SMART owns its queue: start from the tapped track alone and let the chooser
                    // build the path forward. Do not construct hundreds of unused MediaItems.
                    player.setMediaItems(listOf(prepared.selectedItem))
                    // A fresh one-row queue contains no recommendation from the previous policy.
                    smartFutureInvalidationPending = false
                } else {
                    player.setMediaItems(fullQueue!!, prepared.startIndex, 0L)
                    player.shuffleModeEnabled = currentMode == ShuffleMode.ON
                    if (currentMode == ShuffleMode.ON) {
                        // Media3 chooses a whole random permutation independently of startIndex.
                        // Anchor that native traversal before starting, so the new session's first
                        // song is row zero and every other playlist entry can still play afterward.
                        startShuffleAtCurrent(player, prepared)
                    }
                }
                player.prepare()
                player.play()
                rebuildQueueSnapshot()
                if (player.shuffleModeEnabled) {
                    // Until the service answers, the rows are known here in the list's order only, where the album's
                    // song before this one may stand above it. This one is the first of the shuffled order, and how
                    // it begins is settled with its first samples ([startRiseMs]), which may come before the answer.
                    crossfade.edges = crossfade.edges.beginningAt(prepared.startIndex)
                }
                pushState()

                // Artwork and SMART lookahead may suspend behind I/O/inference. Playback is already
                // running, so keep them out of this method's critical path and reject their work if
                // another request replaces the queue first.
                val currentItem = player.currentMediaItem
                mainScope.launch {
                    decorateCoverlessTrack(currentItem)
                    if (
                        playRequests.isLatest(requestGeneration) &&
                        queueGeneration == committedQueueGeneration
                    ) {
                        appendSmartNextIfNeeded()
                    }
                }
                true
            }
            if (committed || !needsFullQueue) return
            prepared = withContext(Dispatchers.Default) {
                prepared.copy(fullQueue = prepared.tracks.map { it.toMediaItem() })
            }
        }
    }

    override suspend fun togglePlayPause(): Unit = withContext(Dispatchers.Main) {
        userInteractionRevision.incrementAndGet()
        pendingAdvance.invalidate()
        val player = controller ?: return@withContext
        val pausePending = AndroidTransportFade.pausePending.value
        // The button's own question ([showPauseButton]): a player stopped by a controller keeps its intent to play
        // while idle and shows Play, and a tap read from that intent paused it, doing nothing the first time.
        if (showPauseButton(player.playWhenReady, player.playbackState, pausePending)) {
            pauseWithFade(player)
        } else {
            beginFreshRecoveryAttempt()
            // `play()` alone is a no-op after the final item reaches STATE_ENDED. Media controls
            // conventionally restart that item, and the in-app button must match them.
            if (player.playbackState == Player.STATE_ENDED) player.seekToDefaultPosition()
            if (player.playbackState == Player.STATE_IDLE) player.prepare()
            // The service brings the sound in, or turns back a pause still on its way.
            player.play()
        }
        pushState()
    }

    override suspend fun pause(): Unit = withContext(Dispatchers.Main) {
        userInteractionRevision.incrementAndGet()
        pendingAdvance.invalidate()
        val player = controller ?: return@withContext
        if (player.playWhenReady && !AndroidTransportFade.pausePending.value) pauseWithFade(player)
        pushState()
    }

    /** The sound leaves first; the pause lands when it has gone. The state says paused at once. */
    private fun pauseWithFade(player: MediaController) {
        if (sounding(player)) player.enqueueQueueEdit(AndroidQueueCommand.T_PAUSE) else player.pause()
    }

    override suspend fun next(): Unit = withContext(Dispatchers.Main) {
        userInteractionRevision.incrementAndGet()
        val player = controller ?: return@withContext
        pendingAdvance.invalidate()
        skipToNext(player)
    }

    private suspend fun skipToNext(player: MediaController) {
        beginFreshRecoveryAttempt()
        if (player.hasNextMediaItem()) {
            advance(player)
            pushState()
            // Prediction must not delay a skip when a playable item is already queued.
            mainScope.launch { appendSmartNextIfNeeded() }
        } else {
            pendingAdvance.afterPlanning(plan = ::appendSmartNextIfNeeded) {
                // The planned row is added in the same ordered queue, ahead of this Next.
                if (controller === player && player.hasNextMediaItem()) advance(player)
                pushState()
            }
        }
    }

    /**
     * To the next row. While the music sounds the service fades it out first, tells the listening
     * history and lands during an overlap on the point already heard; otherwise at once.
     */
    private fun advance(player: MediaController) {
        if (sounding(player)) {
            player.enqueueQueueEdit(AndroidQueueCommand.T_NEXT)
            return
        }
        announceStart(player, StartCause.SKIP_NEXT, player.nextMediaItemIndex)
        player.seekToNextMediaItem()
        if (player.playbackState == Player.STATE_IDLE) player.prepare()
    }

    override suspend fun previous(): Unit = withContext(Dispatchers.Main) {
        userInteractionRevision.incrementAndGet()
        pendingAdvance.invalidate()
        val player = controller ?: return@withContext
        beginFreshRecoveryAttempt()
        if (sounding(player)) {
            // The service decides row before or restart at the press, and fades around it.
            player.enqueueQueueEdit(AndroidQueueCommand.T_PREVIOUS)
            pushState()
            return@withContext
        }
        // Media3 restarts the current item instead unless it is still near its start; only a move
        // to the previous row begins a new play.
        if (player.hasPreviousMediaItem() && player.currentPosition <= player.maxSeekToPreviousPosition) {
            announceStart(player, StartCause.SKIP_PREVIOUS, player.previousMediaItemIndex)
        }
        player.seekToPrevious()
        if (player.playbackState == Player.STATE_IDLE) player.prepare()
        pushState()
    }

    override suspend fun seekTo(positionMs: Long): Unit = withContext(Dispatchers.Main) {
        userInteractionRevision.incrementAndGet()
        pendingAdvance.invalidate()
        val player = controller ?: return@withContext
        if (sounding(player) || droppedWhileLoading(player)) {
            player.enqueueQueueEdit(
                AndroidQueueCommand.T_SEEK,
                Bundle().apply { putLong(AndroidQueueCommand.POSITION, positionMs) },
            )
        } else {
            player.seekTo(positionMs)
        }
        pushState()
    }

    override suspend fun playAt(queueIndex: Int): Unit = withContext(Dispatchers.Main) {
        userInteractionRevision.incrementAndGet()
        userChoices.incrementAndGet()
        val player = controller ?: return@withContext
        val mediaItemIndex = cachedQueueMediaIndices.getOrNull(queueIndex) ?: return@withContext
        if (mediaItemIndex !in 0 until player.mediaItemCount) return@withContext
        pendingAdvance.invalidate()
        beginFreshRecoveryAttempt()
        if (sounding(player)) {
            // The service finds the row again by its id when the sound has left, and plays it.
            player.enqueueQueueEdit(AndroidQueueCommand.T_PICK, Bundle().apply {
                putInt(AndroidQueueCommand.INDEX, mediaItemIndex)
                putString(AndroidQueueCommand.MEDIA_ID, player.getMediaItemAt(mediaItemIndex).mediaId)
            })
            pushState()
            return@withContext
        }
        // From silence or a pause the service plays the row's opening at full level. It also
        // observes the seek when this tap restarts the current row in place.
        announceStart(player, StartCause.USER_PICK, mediaItemIndex)
        player.seekTo(mediaItemIndex, 0L)
        if (player.playbackState == Player.STATE_IDLE) player.prepare()
        player.play()
        pushState()
    }

    override suspend fun cycleRepeatMode(): RepeatMode = withContext(Dispatchers.Main) {
        // Widget and Android Auto actions can arrive before the app UI has ever connected. Attach
        // first so the cycle applies to the service-owned player instead of mutating only this
        // controller's provisional in-memory state.
        val player = controller()
        repeat = when (repeat) {
            RepeatMode.OFF -> RepeatMode.ALL
            RepeatMode.ALL -> RepeatMode.ONE
            RepeatMode.ONE -> RepeatMode.OFF
        }
        player.repeatMode = when (repeat) {
            RepeatMode.OFF -> Player.REPEAT_MODE_OFF
            RepeatMode.ALL -> Player.REPEAT_MODE_ALL
            RepeatMode.ONE -> Player.REPEAT_MODE_ONE
        }
        pushState()
        repeat
    }

    override suspend fun retainQueue(trackIds: Set<TrackId>): Unit = withContext(Dispatchers.Main) {
        val player = controller ?: return@withContext
        // A temporary track is in no library a scan could miss it from: it stays whatever the caller knew of the
        // queue when it listed what to keep.
        val known = trackIds.mapTo(HashSet()) { it.value }
        val keep = object {
            operator fun contains(id: String): Boolean = id in known || isTemporaryTrackId(id)
        }
        // Backwards, so surviving indices stay valid while earlier ones are removed, and in runs of
        // neighbouring rows: one command each. Media3 treats removing the current item as that item
        // ending: playback advances on its own, except where [leaveRowBeforeItsRemoval] has to send it on.
        val ranges = queueRemovalRanges(List(player.mediaItemCount) { player.getMediaItemAt(it).mediaId }) { it in keep }
        // The source may hold a deleted song the queue does not show.
        val source = sourceQueueAfterRetain(pool) { it.value in keep }
        awaitingRestore.removed { it.value !in keep }
        if (ranges.isEmpty()) {
            if (source === pool) return@withContext
            pool = source
            // Every row the player holds is kept, and so is its descriptor.
            poolById = poolById.values.filter { it.id.value in keep }.associateByIdValue()
            pushState()
            return@withContext
        }
        leaveRowBeforeItsRemoval(player) { mediaIndex -> player.getMediaItemAt(mediaIndex).mediaId !in keep }
        // Every command reports the changed queue at once; the snapshot is rebuilt and published once, below.
        bulkQueueEdit = true
        try {
            for (range in ranges) player.removeMediaItems(range.first, range.last + 1)
        } finally {
            bulkQueueEdit = false
        }
        queueGeneration++
        pool = sourceQueueAfterRetain(pool) { it.value in keep }
        poolById = poolById.values.filter { it.id.value in keep }.associateByIdValue()
        rebuildQueueSnapshot()
        pushState()
    }

    override suspend fun refreshTracks(tracks: List<TrackDescriptor>): Unit = withContext(Dispatchers.Main.immediate) {
        if (tracks.isEmpty()) return@withContext
        val updates = tracks.associateById()
        // Capture before swapping or yielding: publishing a fresh library can schedule an update
        // of smartById too. The queue's old URI is needed if MediaController hides its source.
        val previousTracks = updates.keys.associateWith { trackById(it.value) }
        refreshedTracks(pool, updates)?.let { pool = it }
        refreshedTracks(smartLibrary, updates)?.let { smartLibrary = it }
        poolById = poolById.values.map { updates[it.id] ?: it }.associateByIdValue()
        smartById = smartById.values.map { updates[it.id] ?: it }.associateByIdValue()
        // Not refreshed on purpose: `anticipatedResumption` and the registry's active resumption
        // only bridge the moments before Media3 installs a restored queue and are dropped once it
        // has; the durable resume snapshot stores ids and is resolved against the live library.
        val player = controller
        val changed = updates.filter { (id, fresh) -> previousTracks[id] != fresh }
        if (player != null && player.mediaItemCount > 0 && changed.isNotEmpty()) {
            val refresh = QueueRefresh(changed, previousTracks)
            player.enqueueQueueChange { it.refreshQueue(refresh) }
        }
        rebuildQueueSnapshot()
        pushState()
        // A removed or unreadable cover leaves the playing item without one; it gets the generated
        // cover a coverless track gets. Launched, because the latent colour can wait on indexing.
        // Asked of the item as the service is about to make it: this controller still holds the old one.
        player?.currentMediaItem?.let { held ->
            val id = TrackId(held.mediaId)
            val current = changed[id]?.let { held.withRefreshedTrack(it, previousTracks[id]?.artworkUri != it.artworkUri) } ?: held
            mainScope.launch { decorateCoverlessTrack(current) }
        }
    }

    override suspend fun rereadFiles(audioUris: Set<String>): Unit = withContext(Dispatchers.Main.immediate) {
        val player = controller ?: return@withContext
        if (audioUris.isEmpty() || player.mediaItemCount == 0) return@withContext
        // Only what the player has open: the current track and the one it loads ahead for a gapless change.
        val loaded = listOf(player.currentMediaItemIndex, player.nextMediaItemIndex)
            .filter { it in 0 until player.mediaItemCount }
            .map { player.getMediaItemAt(it) }
        if (loaded.none { item -> (item.localConfiguration?.uri?.toString() ?: trackById(item.mediaId)?.audioUri) in audioUris }) {
            return@withContext
        }
        if (player.readLoadedFilesAgain()) pushState()
    }

    override suspend fun playNext(track: TrackDescriptor): Unit = withContext(Dispatchers.Main) {
        val player = controller()
        beginFreshRecoveryAttempt()
        queueGeneration++
        pool = sourceQueueAfterManualInsert(
            source = pool,
            currentId = player.currentMediaItem?.mediaId?.let(::TrackId),
            track = track,
            insertion = SourceQueueInsertion.PLAY_NEXT,
        )
        awaitingRestore.queued(track, SourceQueueInsertion.PLAY_NEXT, player.mediaItemCount == 0, shownLater = true)
        poolById = poolById.plusTracks(listOf(track))
        releaseSmartProvenance(smartPlanPositions, smartContinuationIds, smartRemovedIds, track.id)
        AndroidPlaybackStarts.queuedByHand(track.id)
        val item = track.toMediaItem()
        if (player.mediaItemCount == 0) {
            // Queue actions are allowed before the first play. Cue the first item paused, matching
            // iOS, rather than silently dropping the command because no controller existed yet.
            player.pause()
            player.setMediaItem(item)
            player.prepare()
        } else {
            // The service applies the edit after any pending queue installation/mode change.
            // Both operations preserve the visible traversal even under native random shuffle.
            enqueueManualQueueEdit(player, item, AndroidQueueCommand.PLAY_NEXT)
        }
        rebuildQueueSnapshot()
        pushState()
    }

    override suspend fun addToQueue(track: TrackDescriptor): Unit = withContext(Dispatchers.Main) {
        val player = controller()
        beginFreshRecoveryAttempt()
        queueGeneration++
        pool = sourceQueueAfterManualInsert(
            source = pool,
            currentId = player.currentMediaItem?.mediaId?.let(::TrackId),
            track = track,
            insertion = SourceQueueInsertion.APPEND,
        )
        awaitingRestore.queued(track, SourceQueueInsertion.APPEND, player.mediaItemCount == 0, shownLater = true)
        poolById = poolById.plusTracks(listOf(track))
        releaseSmartProvenance(smartPlanPositions, smartContinuationIds, smartRemovedIds, track.id)
        AndroidPlaybackStarts.queuedByHand(track.id)
        if (player.mediaItemCount == 0) {
            player.pause()
            player.setMediaItem(track.toMediaItem())
            player.prepare()
        } else {
            enqueueManualQueueEdit(player, track.toMediaItem(), AndroidQueueCommand.APPEND)
        }
        rebuildQueueSnapshot()
        pushState()
    }

    override suspend fun appendSmartPlan(
        tracks: List<TrackDescriptor>,
        smartPlanPositions: Map<TrackId, Int>,
    ): Unit = withContext(Dispatchers.Main) {
        val player = controller ?: return@withContext
        if (player.mediaItemCount == 0 || tracks.isEmpty()) return@withContext
        queueGeneration++
        for (track in tracks) {
            pool = sourceQueueAfterManualInsert(
                source = pool,
                currentId = player.currentMediaItem?.mediaId?.let(::TrackId),
                track = track,
                insertion = SourceQueueInsertion.APPEND,
            )
            poolById = poolById.plusTracks(listOf(track))
            releaseSmartProvenance(
                this@AndroidPlaybackController.smartPlanPositions,
                smartContinuationIds,
                smartRemovedIds,
                track.id,
            )
            smartPlanPositions[track.id]?.let { this@AndroidPlaybackController.smartPlanPositions[track.id] = it }
            enqueueManualQueueEdit(player, track.toMediaItem(), AndroidQueueCommand.APPEND)
        }
        // The queue shows these rows only once the service has added them: pushState keeps their positions until
        // then. The service runs its commands in order, so after the last append it holds every row it took.
        val sentIds = tracks.map { it.id }
        planPositionSnapshot.sent(sentIds)
        player.enqueueQueueChange { held ->
            val heldIds = (0 until held.mediaItemCount).mapTo(HashSet()) { TrackId(held.getMediaItemAt(it).mediaId) }
            planPositionSnapshot.notTaken(sentIds.filterNot { it in heldIds })
        }
        rebuildQueueSnapshot()
        pushState()
    }

    override suspend fun moveQueueItem(from: Int, to: Int): Unit = withContext(Dispatchers.Main) {
        val player = controller ?: return@withContext
        if (player.shuffleModeEnabled) {
            val fromMediaIndex = cachedQueueMediaIndices.getOrNull(from) ?: return@withContext
            val toMediaIndex = cachedQueueMediaIndices.getOrNull(to) ?: return@withContext
            if (from == to) return@withContext
            queueGeneration++
            val current = cachedVisibleQueueIndices.getOrNull(player.currentMediaItemIndex)?.takeIf { it >= 0 }
            if (movedTowardPlayhead(from, to, current)) {
                cachedQueue.getOrNull(from)?.let { AndroidPlaybackStarts.queuedByHand(it.id) }
            }
            player.enqueueQueueEdit(AndroidQueueCommand.MOVE, Bundle().apply {
                putInt(AndroidQueueCommand.FROM, fromMediaIndex)
                putInt(AndroidQueueCommand.TO, toMediaIndex)
                putInt(AndroidQueueCommand.SIZE, player.mediaItemCount)
            })
            return@withContext
        }
        val count = player.mediaItemCount
        // Row numbers are the visible queue's; the player's differ when it holds a row the queue cannot show.
        val (fromMediaIndex, toMediaIndex) = visibleMoveInPlayer(cachedQueueMediaIndices, from, to) ?: return@withContext
        if (fromMediaIndex !in 0 until count || toMediaIndex !in 0 until count) return@withContext
        queueGeneration++
        val current = cachedVisibleQueueIndices.getOrNull(player.currentMediaItemIndex)?.takeIf { it >= 0 }
        if (movedTowardPlayhead(from, to, current)) {
            AndroidPlaybackStarts.queuedByHand(TrackId(player.getMediaItemAt(fromMediaIndex).mediaId))
        }
        player.moveMediaItem(fromMediaIndex, toMediaIndex)
        rebuildQueueSnapshot()
        pool = sourceQueueAfterVisibleReorder(pool, cachedQueue, mode)
        pushState()
    }

    override suspend fun removeQueueItem(index: Int): Unit = withContext(Dispatchers.Main) {
        val player = controller ?: return@withContext
        val mediaItemIndex = cachedQueueMediaIndices.getOrNull(index) ?: return@withContext
        if (mediaItemIndex !in 0 until player.mediaItemCount) return@withContext
        val removedId = player.getMediaItemAt(mediaItemIndex).mediaId
        queueGeneration++
        recordSmartRemoval(smartRemovedIds, TrackId(removedId))
        // Media3 treats removing the current item as that item ending: playback advances alone, except where
        // [leaveRowBeforeItsRemoval] has to send it on.
        leaveRowBeforeItsRemoval(player) { it == mediaItemIndex }
        player.removeMediaItem(mediaItemIndex)
        val stillQueued = (0 until player.mediaItemCount).any {
            player.getMediaItemAt(it).mediaId == removedId
        }
        // A queue may hold the same track twice; the source pool row leaves only with its last
        // queue occurrence, mirroring retainQueue.
        if (!stillQueued) {
            pool = pool.filter { it.id.value != removedId }
            poolById = poolById.values.filter { it.id.value != removedId }.associateByIdValue()
            AndroidPlaybackStarts.unqueued(TrackId(removedId))
            awaitingRestore.removed { it.value == removedId }
        }
        rebuildQueueSnapshot()
        pushState()
    }

    override suspend fun cycleShuffleMode(): ShuffleMode = withContext(Dispatchers.Main) {
        // Same cold-entry contract as repeat: a detailed home-screen widget must cycle the live
        // media session even when no Activity/controller existed before the tap.
        controller()
        val nextMode = AndroidShuffleModeRegistry.cycle()
        applyShuffleMode(nextMode)
        nextMode
    }

    override suspend fun setShuffleMode(mode: ShuffleMode): Unit = withContext(Dispatchers.Main) {
        // Through the registry so the notification's cycle button continues from the restored
        // mode instead of from whatever the registry last saw.
        AndroidShuffleModeRegistry.set(mode)
        // What the registry kept: SMART is not a mode while it is switched off.
        applyShuffleMode(AndroidShuffleModeRegistry.mode.value)
    }

    override fun setSmartAvailable(available: Boolean) {
        // The registry's flow carries a SMART queue over to plain order (the collector in init applies it).
        AndroidShuffleModeRegistry.setSmartAvailable(available)
    }

    override suspend fun restoreQueue(
        tracks: List<TrackDescriptor>,
        startIndex: Int,
        positionMs: Long,
        sourceTracks: List<TrackDescriptor>?,
        smartContinuationIds: Set<TrackId>,
        smartPlanPositions: Map<TrackId, Int>,
    ) {
        if (tracks.isEmpty()) return
        // Same generation contract as play(): a user tap that lands during a slow restore must
        // win, and the restore must then abandon its stale queue rather than clobber the tap's. So must
        // one that landed before it and is still preparing.
        val requestGeneration = playRequests.restore() ?: return
        var begun = false
        var cutShort = true
        try {
            withContext(Dispatchers.Main.immediate) {
                pendingAdvance.invalidate()
                awaitingRestore.restoreBegins()
                begun = true
            }
            restoreQueue(
                requestGeneration, tracks, startIndex, positionMs, sourceTracks, smartContinuationIds, smartPlanPositions,
            )
            cutShort = false
        } finally {
            withContext(NonCancellable + Dispatchers.Main.immediate) { if (begun) awaitingRestore.restoreEnds(cutShort) }
        }
    }

    private suspend fun restoreQueue(
        requestGeneration: Long,
        tracks: List<TrackDescriptor>,
        startIndex: Int,
        positionMs: Long,
        sourceTracks: List<TrackDescriptor>?,
        smartContinuationIds: Set<TrackId>,
        smartPlanPositions: Map<TrackId, Int>,
    ) {
        val prepared = withContext(Dispatchers.Default) {
            val restorePlan = playbackResumePlan(
                tracks, startIndex, sourceTracks, smartContinuationIds, smartPlanPositions,
            )
            val live = preparePlayback(
                tracks = restorePlan.liveQueue,
                startIndex = restorePlan.currentIndex,
                // Resume always restores the exact saved live queue, including SMART's generated
                // future. The separately persisted source remains available for SMART -> OFF.
                includeFullQueue = true,
            )
            val source = restorePlan.sourceQueue
            Triple(live, restorePlan, source.associateByIdValue().plusTracks(live.byId.values))
        }
        withContext(Dispatchers.Main.immediate) {
            if (!playRequests.isLatest(requestGeneration)) return@withContext
            val player = controller()
            if (!playRequests.isLatest(requestGeneration)) return@withContext
            // The platform started a queue while this restore prepared (the Android 14 tile opens the app and presses
            // play, and Media3's own resumption fills the player): that playing queue wins over a paused restore.
            // The controller's view can lag the session by a few main-loop turns. A resumption Media3 is installing was
            // announced by the service and adopted as anticipatedResumption (by this very controller() call on a cold
            // connect, or by the platform sync), or is still announced: either way it wins. So does a queue a car or
            // a voice request installed that this controller has yet to see.
            if ((player.mediaItemCount > 0 && player.playWhenReady) ||
                anticipatedResumption != null ||
                AndroidPlaybackStarts.awaitsExternalQueue ||
                MediaBrowseRegistry.currentActiveResumption() != null
            ) {
                return@withContext
            }
            // Play next and Add to queue do not call the restore off: what they added joins the saved queue.
            val queued = awaitingRestore.take()
            val saved = prepared.first
            val live = saved.copy(
                tracks = saved.tracks.withHandQueued(saved.startIndex, queued) { it },
                fullQueue = saved.fullQueue!!.withHandQueued(saved.startIndex, queued) { it.toMediaItem() },
            )
            pool = sourceWithHandQueued(prepared.second.sourceQueue, live.tracks[live.startIndex].id, queued)
            // The live SMART queue can contain generated rows absent from the canonical source;
            // retain descriptors for both so queue/state reconstruction never loses those rows.
            poolById = if (queued.isEmpty()) prepared.third else prepared.third.plusTracks(queued.map { it.track })
            queueGeneration++
            queueId++
            beginFreshRecoveryAttempt()
            this@AndroidPlaybackController.smartContinuationIds.apply {
                clear()
                addAll(prepared.second.smartContinuationIds)
            }
            this@AndroidPlaybackController.smartPlanPositions.apply {
                clear()
                putAll(prepared.second.smartPlanPositions)
            }
            planPositionSnapshot.forgetSent()
            smartRemovedIds.clear()
            AndroidPlaybackStarts.forgetQueued()
            AndroidPlaybackStarts.forgetExternalQueue()
            for ((track) in queued) {
                releaseSmartProvenance(
                    this@AndroidPlaybackController.smartPlanPositions,
                    this@AndroidPlaybackController.smartContinuationIds,
                    smartRemovedIds,
                    track.id,
                )
                AndroidPlaybackStarts.queuedByHand(track.id)
            }
            anticipatedResumption = null
            val startPositionMs = reachableStartMs(positionMs.coerceAtLeast(0L), live.tracks[live.startIndex].durationMs)
            player.setMediaItems(live.fullQueue!!, live.startIndex, startPositionMs)
            // Saved ON rows already are traversal order. Install identity in the same command
            // sequence, after media-item resolution, so restoring cannot shuffle them again.
            player.shuffleModeEnabled = mode == ShuffleMode.ON
            if (mode == ShuffleMode.ON) {
                startShuffleAtCurrent(player, live, restoring = true)
            }
            // Paused is the whole point: the session reappears, nothing sounds. pause() before
            // prepare() pins playWhenReady false no matter what state the controller came back in.
            player.pause()
            player.prepare()
            val refillAfterPendingInvalidation = mode == ShuffleMode.SMART &&
                smartFutureInvalidationPending
            if (refillAfterPendingInvalidation) {
                removeUnplayedSmartFuture(player)
                smartFutureInvalidationPending = false
            }
            rebuildQueueSnapshot()
            pushState()
            // Preserve every saved row, but repair a legitimately short SMART queue regardless of
            // whether setSmartLibrary happened just before or just after this restore coroutine.
            // A full saved lookahead exits without invoking the chooser/model.
            if (mode == ShuffleMode.SMART) mainScope.launch { appendSmartNextIfNeeded() }
        }
    }

    /** Applies a mode chosen by either the app UI or the notification. Main-thread only. */
    private suspend fun applyShuffleMode(nextMode: ShuffleMode) {
        if (followedShuffle.isIn(nextMode, playerShuffles = controller?.shuffleModeEnabled)) {
            pushState()
            return
        }
        val previousMode = mode
        val owesMove = pendingAdvance.owesMoveFrom(queueId)
        pendingAdvance.invalidate()
        beginFreshRecoveryAttempt()
        queueGeneration++
        mode = nextMode
        // SMART's queue is one it builds, and leaving it brings the source back; shuffle only orders the same rows.
        // The song that plays is the same, and a move owed at its end is owed in the next mode as well: where nothing
        // follows it here, a second press may bring the row.
        if (previousMode == ShuffleMode.SMART || nextMode == ShuffleMode.SMART) {
            pendingAdvance.renumbered(from = queueId, to = queueId + 1)
            queueId++
        }
        var topUpSmartQueue = false
        controller?.let { player ->
            val sourceOrder = sourceOrderForShuffleTransition(
                previousMode = previousMode,
                requestedMode = mode,
                source = pool,
                current = player.currentMediaItem?.mediaId?.let(::trackById),
            )
            when (mode) {
                ShuffleMode.OFF -> if (sourceOrder == null) {
                    player.shuffleModeEnabled = false
                } else {
                    // SMART removed the source tail and replaced it with recommendations. Disabling
                    // ExoPlayer shuffle alone would leave that SMART queue playing under an OFF
                    // indicator. Keep the native current item and splice source rows around it;
                    // replacing the whole playlist + prepare() reloads audio and caused a gap.
                    val current = sourceOrder.tracks[sourceOrder.currentIndex]
                    smartContinuationIds.retainAll(setOf(current.id))
                    smartPlanPositions.keys.retainAll(setOf(current.id))
                    poolById = poolById.plusTracks(listOf(current))
                    player.shuffleModeEnabled = false
                    if (!replaceQueueAroundCurrent(player, sourceOrder)) {
                        // Defensive mismatch fallback (for an externally replaced media session).
                        // Normal in-app transitions always hit the splice path above and remain
                        // gapless; correctness wins if a foreign controller changed current first.
                        val positionMs = player.currentPosition.coerceAtLeast(0L)
                        val playWhenReady = player.playWhenReady && !AndroidTransportFade.pausePending.value
                        player.setMediaItems(
                            sourceOrder.tracks.map { it.toMediaItem() },
                            sourceOrder.currentIndex,
                            positionMs,
                        )
                        player.prepare()
                        if (playWhenReady) player.play()
                    }
                }
                ShuffleMode.ON -> {
                    // Straight from SMART (the mode menu): the player holds what SMART left in it,
                    // not the list the queue came from. Exchange the rows around the playing one
                    // as OFF does, then shuffle those; SMART's marks go with its rows.
                    val smartSource = shuffleSourceLeavingSmart(
                        previousMode = previousMode,
                        source = pool,
                        current = player.currentMediaItem?.mediaId?.let(::trackById),
                    )
                    if (smartSource != null && replaceQueueAroundCurrent(player, smartSource)) {
                        val current = smartSource.tracks[smartSource.currentIndex]
                        smartContinuationIds.retainAll(setOf(current.id))
                        smartPlanPositions.keys.retainAll(setOf(current.id))
                        poolById = poolById.plusTracks(listOf(current))
                    }
                    player.shuffleModeEnabled = true
                    enqueueShuffleAnchor(player)
                }
                ShuffleMode.SMART -> {
                    // Snapshot BEFORE disabling shuffle: once false, Media3 exposes physical source
                    // order and the actual played history can no longer be recovered.
                    rebuildQueueSnapshot()
                    val retainedHistory = smartRetainedHistory(
                        traversal = cachedQueue,
                        currentRowIndex = cachedQueueMediaIndices.indexOf(
                            player.currentMediaItemIndex,
                        ),
                        recentWindow = RECENT_WINDOW,
                    ).ifEmpty {
                        player.currentMediaItem?.mediaId?.let(::trackById)?.let(::listOf).orEmpty()
                    }
                    player.shuffleModeEnabled = false
                    // Reinstall actual traversal history as a linear SMART queue without removing
                    // the already-decoding current item. Physical truncation is wrong under
                    // shuffle because it preserves source predecessors, not played traversal.
                    if (retainedHistory.isNotEmpty()) {
                        val smartOrder = PlaybackQueueOrder(
                            tracks = retainedHistory,
                            currentIndex = retainedHistory.lastIndex,
                        )
                        if (!replaceQueueAroundCurrent(
                            player = player,
                            order = smartOrder,
                        )) {
                            val positionMs = player.currentPosition.coerceAtLeast(0L)
                            val playWhenReady = player.playWhenReady && !AndroidTransportFade.pausePending.value
                            player.setMediaItems(
                                retainedHistory.map { it.toMediaItem() },
                                retainedHistory.lastIndex,
                                positionMs,
                            )
                            player.prepare()
                            if (playWhenReady) player.play()
                        }
                    }
                    // This queue was rebuilt from history only; every new row uses current policy.
                    smartFutureInvalidationPending = false
                    // The rows ahead are gone, and with them what the listener queued there by hand. A mark left
                    // behind would make a later SMART pick of that track a row a policy change does not replace.
                    AndroidPlaybackStarts.forgetQueued()
                    topUpSmartQueue = true
                }
            }
            rebuildQueueSnapshot()
            if (owesMove && mode != ShuffleMode.SMART) moveOnFromEnd(player)
        }
        pushState()
        // Queue planning can load local models. It is not part of the transport-mode transaction:
        // publish the mode/current item immediately and fill the future asynchronously.
        if (topUpSmartQueue) {
            mainScope.launch {
                // Back in SMART while the song that ended still waits: its first row is to be played, not only added.
                val waits = owesMove && controller?.let { it.playbackState == Player.STATE_ENDED && it.playWhenReady } == true
                if (waits) resumeExhaustedSmartQueue() else appendSmartNextIfNeeded()
            }
        }
    }

    /**
     * Main-thread only. Tops SMART back up to [smartLookahead] tracks ahead of the playhead.
     *
     * Serialised: the decision below and the append that follows it must be one atomic step, or
     * concurrent callers duplicate each other's work. See [appendMutex].
     */
    private suspend fun appendSmartNextIfNeeded() = appendMutex.withLock { appendSmartNext() }

    /**
     * Main-thread only. Reopens a SMART queue that already ran dry.
     *
     * Playback parks past the final row in [Player.STATE_ENDED], where `play()` is a no-op and an
     * appended row would sit there silently, so the first new row is selected explicitly. Only a
     * transport that still wants to play is restarted (see [EndedRow]): launch restore parking a finished
     * session at its last row must not start audio the listener never asked for.
     */
    private suspend fun resumeExhaustedSmartQueue() {
        val player = controller ?: return
        if (mode != ShuffleMode.SMART) return
        if (player.playbackState != Player.STATE_ENDED || !player.playWhenReady) return
        val ended = EndedRow.of(player) ?: return
        val endedQueue = queueId
        // Owed for this queue, and only while the planning lasts: one that ended for good is not moved on by a later
        // change of mode.
        pendingAdvance.whileEndPlans(endedQueue, plan = ::appendSmartNextIfNeeded) {
            // Planning suspends, and meanwhile the listener may have paused, sought, picked another song or another
            // queue: then nothing moves.
            if (controller !== player || mode != ShuffleMode.SMART || queueId != endedQueue) return@whileEndPlans
            val resumeIndex = ended.next(player) ?: return@whileEndPlans
            // The queue ran dry at a natural end; this row continues it the way an advance would.
            announceStart(player, StartCause.AUTO_ADVANCE, resumeIndex)
            player.moveOnStillMeaningToPlay(resumeIndex)
        }
    }

    /**
     * Main-thread only. A song played out and still waited for SMART's next row when SMART was left: playback goes on
     * to the row that follows it now. The service is asked for that row, behind the commands that changed the queue:
     * only it knows the shuffled order. The move itself is made after its answer, not inside it, where a new current
     * row counts as the same one refreshed and the listening history would not hear of it.
     */
    private fun moveOnFromEnd(player: MediaController) {
        player.enqueueQueueChange { held ->
            val next = rowAfterEnd(held) ?: return@enqueueQueueChange
            val nextId = held.getMediaItemAt(next).mediaId
            mainScope.launch {
                // Paused, sought or moved on meanwhile: this controller shows its own commands at once.
                if (controller !== player || player.playbackState != Player.STATE_ENDED || !player.playWhenReady) return@launch
                if (next >= player.mediaItemCount || player.getMediaItemAt(next).mediaId != nextId) return@launch
                pendingAdvance.endTakenBack()
                announceStart(player, StartCause.AUTO_ADVANCE, next)
                player.moveOnStillMeaningToPlay(next)
            }
        }
    }

    /**
     * One black-box line per abstention, next to the transport's own (see [PlaybackService]).
     *
     * "SMART stopped again" is otherwise unattributable days later: the engine's reasons live in
     * logcat, which no listener can send. The engine state and the indexed count separate a cold
     * or failed engine from a genuinely exhausted candidate pool, and [continued] records whether
     * the listener heard silence or a labelled continuation.
     */
    private fun recordSmartAbstention(candidateCount: Int, queueSize: Int, continued: Boolean) {
        val engineState = when (val state = engine.state.value) {
            is EngineState.Ready -> "ready(indexed=${state.indexedCount})"
            is EngineState.Failed -> "failed"
            EngineState.Initializing -> "initializing"
            EngineState.Uninitialized -> "uninitialized"
        }
        mediaBlackBox(
            context,
            "smart abstain engine=$engineState candidates=$candidateCount " +
                "queue=$queueSize continued=$continued",
        )
    }

    /**
     * Main-thread only, right before the rows [removedMedia] names (by media index) are taken out. Where the playing
     * row is among them and Media3's own move would be the wrong one ([moveBeforeRemovingCurrent]: repeat one, or
     * no row after it without repeat all), the player is sent on first: to the row that follows, playing on, or to
     * the last row that stays, at rest. The row it goes to was chosen by nobody ([AndroidPlaybackStarts]).
     */
    private fun leaveRowBeforeItsRemoval(player: MediaController, removedMedia: (Int) -> Boolean) {
        val rows = cachedQueueMediaIndices
        val move = moveBeforeRemovingCurrent(
            size = rows.size,
            current = rows.indexOf(player.currentMediaItemIndex),
            removed = { removedMedia(rows[it]) },
            repeat = repeat,
        ) ?: return
        val target = rows[move.row]
        if (target !in 0 until player.mediaItemCount) return
        if (!move.keepsPlaying) player.pause()
        AndroidPlaybackStarts.announceUnchosen(TrackId(player.getMediaItemAt(target).mediaId))
        player.seekToDefaultPosition(target)
    }

    /**
     * Main-thread only. Announces why the row at [mediaItemIndex] is about to become current; the
     * service's player records the transition itself — see [AndroidPlaybackStarts].
     */
    private fun announceStart(player: Player, cause: StartCause, mediaItemIndex: Int) {
        if (mediaItemIndex !in 0 until player.mediaItemCount) return
        AndroidPlaybackStarts.announce(cause, TrackId(player.getMediaItemAt(mediaItemIndex).mediaId))
    }

    /**
     * Main-thread only. Keeps physical SMART history/current and removes the later rows SMART put there
     * ([smartFutureRowsToDrop]).
     */
    private fun removeUnplayedSmartFuture(player: Player) {
        if (player.mediaItemCount == 0) return
        val ids = List(player.mediaItemCount) { player.getMediaItemAt(it).mediaId }
        val dropped = smartFutureRowsToDrop(
            ids = ids,
            currentRowIndex = player.currentMediaItemIndex,
            smartOwned = ::isSmartOwned,
            queuedByHand = { AndroidPlaybackStarts.isQueuedByHand(TrackId(it)) },
        )
        for (index in dropped) player.removeMediaItem(index)
    }

    /**
     * Replaces every non-current Media3 row while retaining the native current MediaItem itself.
     * Media3 documents playlist edits around the current item as continuous; no seek or prepare is
     * issued here, so decoder state, position, playWhenReady and repeat survive the mode switch.
     */
    private fun replaceQueueAroundCurrent(player: Player, order: PlaybackQueueOrder): Boolean {
        val splice = playbackQueueSplice(order) ?: return false
        val currentIndex = player.currentMediaItemIndex
        if (currentIndex !in 0 until player.mediaItemCount) return false
        if (player.getMediaItemAt(currentIndex).mediaId != splice.current.id.value) return false

        // Replace ranges on either side of current, never the active row itself. Media3 applies
        // each range atomically and keeps its active Period/decoder. Suffix first leaves the
        // current physical index stable while the prefix replacement is calculated/applied.
        player.replaceMediaItems(
            currentIndex + 1,
            player.mediaItemCount,
            splice.afterCurrent.map { it.toMediaItem() },
        )
        player.replaceMediaItems(
            0,
            currentIndex,
            splice.beforeCurrent.map { it.toMediaItem() },
        )
        return true
    }

    private suspend fun appendSmartNext() {
        val player = controller ?: return
        if (mode != ShuffleMode.SMART) return
        if (player.mediaItemCount == 0) return

        var appended = false
        var abstentionRecorded = false
        // Each pass appends exactly one item, so the shortfall shrinks by one and the loop needs at
        // most [smartLookahead] passes. The counter also caps it if a player ever fails to reflect an
        // append immediately, which would otherwise spin.
        var guard = smartLookahead
        while (
            guard-- > 0 &&
            smartQueueNeedsTopUp(
                queueSize = player.mediaItemCount,
                currentIndex = player.currentMediaItemIndex,
                lookahead = smartLookahead,
            )
        ) {
            // The walk continues from the END of the queue, not from what is playing. The tail is
            // the last thing the chain decided, so seeding with it is what lets the chooser
            // recognise its own plan and serve the next hop from it. Passing the playing track for
            // every append would instead look like a playhead that had jumped somewhere
            // unpredicted, and the chooser would throw the plan away and replan from the same seed
            // on each pass — the walk's spacing and drift rules reset every hop, and the engine
            // would be asked to plan N chains to fill N slots.
            val tailIndex = player.mediaItemCount - 1
            val tailId = player.getMediaItemAt(tailIndex).mediaId
            if (!smartMayPlanFrom(TrackId(tailId))) break
            val seed = trackById(tailId) ?: break
            val expectedGeneration = queueGeneration
            val expectedItemCount = player.mediaItemCount
            // A temporary row earlier in the queue is no listening the engine may learn from either.
            val recentIds = (maxOf(0, tailIndex - RECENT_WINDOW) until tailIndex)
                .map { index -> TrackId(player.getMediaItemAt(index).mediaId) }
                .filterNot { it.isTemporary }
            // Everything ALREADY in the queue is off the table, not just the recent window: a track
            // appended twice would play twice in one sitting, and the queue list would hold two rows
            // claiming the same identity. So is every track the listener removed from this queue.
            val queued = (0 until player.mediaItemCount)
                .mapTo(HashSet()) { index -> TrackId(player.getMediaItemAt(index).mediaId) }
            val candidates = smartTopUpCandidatesOffMain(
                universe = smartCandidatePool(
                    eligibleLibrary = smartLibrary,
                    fallbackPool = pool,
                    eligibleLibrarySupplied = smartLibrarySupplied,
                ),
                queuedIds = queued,
                removedIds = smartRemovedIds,
            )
            if (candidates.isEmpty()) break

            val recommended = awaitPlaybackRecommendation { chooser.choose(seed, recentIds, candidates) }
            // SMART must never present a random row as a recommendation. Abstention stays
            // abstention — but it must not end the session: the queue only tops up on
            // transitions, so a queue left short by one unlucky moment used to drain and then
            // never be asked again. A continuation keeps playing under its own label until the
            // recommender can answer, and the batch stays small so the next transition asks it.
            val mayContinue = smartMayContinue(
                queueSize = player.mediaItemCount,
                currentIndex = player.currentMediaItemIndex,
                isContinuation = { index ->
                    TrackId(player.getMediaItemAt(index).mediaId) in smartContinuationIds
                },
            )
            val continuation = when {
                recommended != null -> null
                !mayContinue -> null
                else -> awaitPlaybackRecommendation { chooser.continuation(seed, recentIds, candidates) }
            }
            // One line per top-up pass, not per row: a cold engine would otherwise flush the
            // transport's own history out of the bounded black box within an afternoon.
            if (recommended == null && !abstentionRecorded) {
                abstentionRecorded = true
                recordSmartAbstention(
                    candidateCount = candidates.size,
                    queueSize = player.mediaItemCount,
                    continued = continuation != null,
                )
            }
            val chosen = recommended?.track ?: continuation ?: break

            // The chooser suspends for local inference. A new play request, mode change, manual
            // queue edit, or library replacement may have happened while it was working. Never add
            // a recommendation planned for that obsolete queue to the one now on screen.
            if (
                controller !== player ||
                mode != ShuffleMode.SMART ||
                queueGeneration != expectedGeneration ||
                player.mediaItemCount != expectedItemCount ||
                player.getMediaItemAt(player.mediaItemCount - 1).mediaId != tailId
            ) {
                recommended?.let { chooser.declined(it.track.id) }
                if (controller === player && smartTopUpStartsAnew(mode, player.mediaItemCount, player.currentMediaItemIndex)) {
                    guard = smartLookahead
                    continue
                }
                break
            }
            if ((0 until player.mediaItemCount).any { player.getMediaItemAt(it).mediaId == chosen.id.value }) {
                recommended?.let { chooser.declined(it.track.id) }
                break
            }
            player.addMediaItem(chosen.toMediaItem())
            if (continuation != null) smartContinuationIds += chosen.id
            recordSmartPlanPosition(smartPlanPositions, chosen.id, recommended)
            queueGeneration++
            appended = true
        }
        if (appended) {
            rebuildQueueSnapshot()
            pushState()
        }
    }

    /** Main-thread only. */
    private fun rebuildQueueSnapshot() {
        if (bulkQueueEdit) return
        val player = controller ?: return
        // A row no map names (one added to the queue from outside the app) is named from the player's own item and
        // joins the source, as a row added in the app does: a playing item always has a track to publish.
        val unnamed = LinkedHashMap<String, TrackDescriptor>(0)
        val physicalRows = (0 until player.mediaItemCount).map { itemIndex ->
            val item = player.getMediaItemAt(itemIndex)
            trackById(item.mediaId)
                ?: unnamed[item.mediaId]
                ?: item.toProvisionalTrack()?.also { unnamed[item.mediaId] = it }
        }
        if (unnamed.isNotEmpty()) {
            poolById = poolById.plusTracks(unnamed.values)
            pool = pool + unnamed.values
        }
        val traversalOrder = playerTraversalOrder(player)
        val snapshot = playbackQueueSnapshot(
            physicalRows = physicalRows,
            traversalOrder = traversalOrder,
            currentMediaItemIndex = player.currentMediaItemIndex,
        )
        cachedQueue = snapshot.rows
        cachedQueueMediaIndices = snapshot.mediaItemIndices
        cachedVisibleQueueIndices = IntArray(player.mediaItemCount) { -1 }.also { visibleIndices ->
            snapshot.mediaItemIndices.forEachIndexed { visibleIndex, mediaIndex ->
                visibleIndices[mediaIndex] = visibleIndex
            }
        }
        publishFadeEdges()
    }

    /** Main-thread-only physical indices in the order the current transport traverses them. */
    private fun playerTraversalOrder(player: Player): IntArray {
        val timeline = player.currentTimeline
        return if (
            player.shuffleModeEnabled &&
            timeline.windowCount == player.mediaItemCount
        ) {
            boundedQueueOrder(
                queueSize = player.mediaItemCount,
                firstIndex = timeline.getFirstWindowIndex(/* shuffleModeEnabled = */ true),
            ) { index ->
                timeline.getNextWindowIndex(
                    index,
                    Player.REPEAT_MODE_OFF,
                    /* shuffleModeEnabled = */ true,
                )
            }
        } else {
            IntArray(player.mediaItemCount) { it }
        }
    }

    private fun beginFreshRecoveryAttempt() {
        lastOutputFailure = null
        failedRecoveryIds.clear()
        recoveryOrigin = null
    }

    private fun trackById(id: String): TrackDescriptor? = smartById[id] ?: poolById[id]

    /** Whether SMART put this row into the queue: only those have one of its marks. */
    private fun isSmartOwned(id: String): Boolean =
        TrackId(id).let { it in smartPlanPositions || it in smartContinuationIds }

    /** Takes ownership of a service-restored queue, including SMART's canonical source. */
    private fun adoptActiveResumption(player: Player) {
        val resume = MediaBrowseRegistry.currentActiveResumption() ?: return
        val actualIds = (0 until player.mediaItemCount).map { player.getMediaItemAt(it).mediaId }
        val expectedIds = resume.tracks.map { it.id.value }
        if (actualIds.isNotEmpty() && actualIds != expectedIds) {
            if (resume.isStillOnItsWay(actualIds)) return
            MediaBrowseRegistry.clearActiveResumption(resume)
            anticipatedResumption = null
            return
        }

        queueId++
        val source = resume.sourceTracks ?: resume.tracks
        pool = source
        // The live SMART queue can contain generated rows absent from its canonical source.
        poolById = (source + resume.tracks).associateByIdValue()
        // A session saved in SMART comes back in plain order while SMART is switched off: this write is the one that
        // does not pass through the registry, and in a cold process nothing would correct it afterwards.
        mode = resume.shuffleMode.allowed(AndroidShuffleModeRegistry.smartAvailable)
        smartContinuationIds.clear()
        val resumedIds = resume.tracks.mapTo(HashSet()) { it.id }
        // Its rows are then no SMART picks to the listener either.
        if (mode == resume.shuffleMode) smartContinuationIds.addAll(resume.smartContinuationIds.intersect(resumedIds))
        smartPlanPositions.clear()
        smartPlanPositions.putAll(resume.smartPlanPositions.filterKeys { it in resumedIds })
        planPositionSnapshot.forgetSent()
        smartRemovedIds.clear()
        AndroidPlaybackStarts.forgetQueued()
        resume.handQueuedIds.forEach(AndroidPlaybackStarts::queuedByHand)
        awaitingRestore.clear()
        anticipatedResumption = resume.takeIf { actualIds.isEmpty() }
        // Ownership has moved into this controller's pool/pending state; release the global URI
        // graph even when Media3 has not installed the timeline yet.
        MediaBrowseRegistry.clearActiveResumption(resume)
    }

    /**
     * Takes a queue installed from outside the app (Android Auto, a voice request, another app) as this controller's
     * own once the player holds it: its rows become the source the saved session names and the list that leaving
     * shuffle or SMART goes back to, and what was remembered about the queue before it is dropped. Until then the
     * source of the queue the app built last would stand in for it.
     */
    private fun adoptExternalQueue(player: Player) {
        if (!AndroidPlaybackStarts.awaitsExternalQueue) return
        val items = List(player.mediaItemCount) { player.getMediaItemAt(it) }
        val announced = AndroidPlaybackStarts.takeExternalQueue(items.map { it.mediaId }) ?: return
        val rows = adoptedQueueRows(
            ids = announced.ids,
            named = ::trackById,
            provisional = { row -> items[row].toProvisionalTrack() },
        )
        // The list the pick came from, when the service gave one: in SMART the queue is the pick alone.
        pool = adoptedSource(rows, announced.source)
        poolById = if (pool === rows) rows.associateByIdValue() else (rows + pool).associateByIdValue()
        smartContinuationIds.clear()
        smartPlanPositions.clear()
        planPositionSnapshot.forgetSent()
        anticipatedResumption = null
        awaitingRestore.clear()
        beginFreshRecoveryAttempt()
        queueGeneration++
        queueId++
    }

    /** Coarse position refresh while playing; idle otherwise. */
    private fun updateTicker(isPlaying: Boolean) {
        if (isPlaying) {
            if (tickerJob == null) {
                tickerJob = mainScope.launch {
                    while (isActive) {
                        pushState()
                        delay(TICKER_INTERVAL_MS)
                    }
                }
            }
        } else {
            tickerJob?.cancel()
            tickerJob = null
        }
    }

    private fun pushState() {
        // Between the commands of one edit the cached queue is not the player's: nothing is published from it.
        if (bulkQueueEdit) return
        val player = controller
        val anticipated = anticipatedResumption?.takeIf { player?.mediaItemCount == 0 }
        val anticipatedTrack = anticipated?.tracks?.getOrNull(anticipated.startIndex)
        val duration = player?.duration?.takeIf { it != C.TIME_UNSET && it > 0 }
        val track = player?.currentMediaItem?.mediaId?.let(::trackById) ?: anticipatedTrack
        val visibleQueue = cachedQueue.ifEmpty { anticipated?.tracks.orEmpty() }
        val visibleQueueIndex = player?.currentMediaItemIndex
            ?.let(cachedVisibleQueueIndices::getOrNull)
            ?.takeIf { it >= 0 }
            ?: anticipated?.startIndex
            ?: -1
        mutableState.value = NowPlaying(
            track = track,
            isPlaying = player?.isPlaying == true && !AndroidTransportFade.pausePending.value,
            showPauseButton = player != null && showPauseButton(
                playWhenReady = player.playWhenReady,
                playbackState = player.playbackState,
                pausePending = AndroidTransportFade.pausePending.value,
            ),
            shuffleMode = mode,
            repeatMode = repeat,
            positionMs = if (anticipated != null) {
                anticipated.positionMs
            } else {
                player?.currentPosition?.coerceAtLeast(0) ?: 0
            },
            durationMs = duration ?: track?.durationMs ?: 0,
            queue = visibleQueue,
            queueIndex = visibleQueueIndex,
            sourceQueue = pool,
            smartContinuationIds = continuationSnapshot.get(visibleQueue, smartContinuationIds),
            smartPlanPositions = planPositionSnapshot.get(visibleQueue, smartPlanPositions),
            playbackStart = AndroidPlaybackStarts.current.value,
            pausedAtItemEnd = pausedAtEndOfId != null && player?.playWhenReady == false &&
                player.currentMediaItem?.mediaId == pausedAtEndOfId,
            awaitsSavedQueue = awaitingRestore.awaitsSavedQueue(playing = player?.playWhenReady == true),
            queueId = queueId,
        )
    }

    /**
     * The song that starts to play takes the cover its track has by now. A tag pass refreshes only the rows about to
     * play, since each one is a player command; a later row still has the cover it was queued with. Told by the
     * [item] itself: the app's own maps have the new cover long before that. Returns the item as the service is about
     * to make it.
     */
    private fun renewedCover(item: MediaItem): MediaItem {
        val player = controller ?: return item
        val track = trackById(item.mediaId) ?: return item
        if (!item.hasOutdatedCover(track.artworkUri)) return item
        player.enqueueQueueChange { it.renewCurrentRowCover(item.mediaId, track.artworkUri) }
        return item.withCover(track.artworkUri)
    }

    /**
     * Android 13+ derives a media player's System UI palette from its session artwork. Real cover
     * art already flows through [MediaMetadata.artworkUri]. For a coverless track we therefore
     * publish a tiny generated cover whose dominant colour is the exact latent/identity colour
     * used inside LatentJam. This stays local and avoids custom-notification behaviour that newer
     * Android versions intentionally ignore.
     */
    private suspend fun decorateCoverlessTrack(candidate: MediaItem?) {
        val mediaItem = candidate ?: return
        val id = mediaItem.mediaId
        val track = trackById(id) ?: return
        if (
            mediaItem.mediaMetadata.artworkData != null ||
            !fallbackArtworkInFlight.add(id)
        ) {
            return
        }

        try {
            // MediaStore commonly supplies a content URI even for albums with no embedded art.
            // Treat it as a cover only if it can actually be opened; Media3 otherwise publishes a
            // null large icon and System UI falls back to a generic grey card.
            val claimedArtworkUri = mediaItem.mediaMetadata.artworkUri?.toString()
                ?: track.artworkUri
            if (claimedArtworkUri != null && hasReadableArtwork(claimedArtworkUri)) return

            // The app's own "no cover" tile, in the system's light or dark (see CoverTile.kt): the
            // same for every coverless track, as it is inside the app.
            val dark = (context.resources.configuration.uiMode and Configuration.UI_MODE_NIGHT_MASK) ==
                Configuration.UI_MODE_NIGHT_YES
            val key = if (dark) TILE_DARK else TILE_LIGHT
            val tile = fallbackArtworkCache[key]
                ?: withContext(Dispatchers.Default) { renderCoverTile(dark) }.also { fallbackArtworkCache[key] = it }
            publishFallbackArtwork(id, tile, claimedArtworkUri)
        } finally {
            fallbackArtworkInFlight.remove(id)
        }
    }

    /**
     * [checkedArtworkUri] is the cover the caller found unreadable. The service gives the row its cover, and looks
     * once more whether it still needs it ([giveCurrentRowCover]).
     */
    private fun publishFallbackArtwork(id: String, artwork: ByteArray, checkedArtworkUri: String?) {
        val player = controller ?: return
        if (player.currentMediaItem?.mediaId != id) return
        player.enqueueQueueChange { it.giveCurrentRowCover(id, artwork, checkedArtworkUri) }
    }

    private suspend fun hasReadableArtwork(uri: String): Boolean = readableCover {
        readPlaybackArtworkInterruptibly {
            val bitmap = AndroidTrackArtwork.loadBitmap(context.contentResolver, Uri.parse(uri), 32)
            bitmap?.recycle()
            bitmap != null
        }
    }

    /** Connects to [PlaybackService] on first use; cached afterwards. */
    private suspend fun controller(): MediaController = controllerMutex.withLock {
        controller ?: buildController().also { built ->
            controller = built
            val initialModes = initialPlaybackModes(
                mediaItemCount = built.mediaItemCount,
                nativeRepeatMode = built.repeatMode.toLatentJamRepeatMode(),
                registryShuffleMode = AndroidShuffleModeRegistry.mode.value,
                nativeShuffleEnabled = built.shuffleModeEnabled,
                widgetSnapshot = PlaybackWidgetStateStore.read(context),
            )
            repeat = initialModes.first
            AndroidShuffleModeRegistry.set(initialModes.second)
            mode = AndroidShuffleModeRegistry.mode.value
            built.addListener(playerListener)
            built.shuffleModeEnabled = mode == ShuffleMode.ON
            adoptActiveResumption(built)
            adoptExternalQueue(built)
            if (pool.isEmpty() && built.mediaItemCount > 0) {
                // The service can be populated by Android Auto or playback resumption before this
                // controller exists. MediaItem metadata is enough for an honest provisional state;
                // setSmartLibrary replaces it with full descriptors after the library scan.
                pool = (0 until built.mediaItemCount).mapNotNull { index ->
                    built.getMediaItemAt(index).toProvisionalTrack()
                }
                poolById = pool.associateByIdValue()
            }
            // A listener only observes future events. Import the already-running service session
            // now so Auto/resumption playback is visible immediately.
            rebuildQueueSnapshot()
            updateTicker(built.isPlaying)
            pushState()
        }
    }

    private suspend fun buildController(): MediaController = suspendCancellableCoroutine { continuation ->
        val token = SessionToken(context, ComponentName(context, PlaybackService::class.java))
        // The service must not make this controller's commands wait for a fade: it masks them, and
        // would show the old track again until the change landed. See [SessionTransportFades].
        val future = MediaController.Builder(context, token)
            .setConnectionHints(Bundle().apply { putBoolean(APP_CONTROLLER_HINT, true) })
            .buildAsync()
        val mainExecutor = java.util.concurrent.Executor { runnable ->
            Handler(Looper.getMainLooper()).post(runnable)
        }
        future.addListener({
            if (!continuation.isActive) return@addListener
            try {
                continuation.resume(future.get())
            } catch (t: Throwable) {
                continuation.resumeWithException(t)
            }
        }, mainExecutor)
        // Cancellation can race a completed connection. Cancelling an already-completed Future
        // does nothing; Media3's releaseFuture also releases that otherwise orphaned controller.
        continuation.invokeOnCancellation {
            mainExecutor.execute { MediaController.releaseFuture(future) }
        }
    }

    /** Delegates the one shuffle edit a MediaController cannot express to the owning service. */
    @androidx.annotation.OptIn(markerClass = [UnstableApi::class])
    private fun enqueueManualQueueEdit(player: MediaController, item: MediaItem, operation: String) {
        player.enqueueQueueEdit(operation, Bundle().apply {
            putBundle(
                AndroidQueueCommand.ITEM,
                item.toBundleIncludeLocalConfiguration(MediaLibraryInfo.INTERFACE_VERSION),
            )
        })
    }

    private fun startShuffleAtCurrent(
        player: MediaController,
        prepared: PreparedPlayback,
        restoring: Boolean = false,
    ) {
        player.enqueueQueueEdit(
            if (restoring) AndroidQueueCommand.RESTORE else AndroidQueueCommand.START,
            Bundle().apply {
                putString(AndroidQueueCommand.MEDIA_ID, prepared.selectedItem.mediaId)
                putInt(AndroidQueueCommand.INDEX, prepared.startIndex)
                putInt(AndroidQueueCommand.SIZE, prepared.tracks.size)
            },
        )
    }

    private fun enqueueShuffleAnchor(player: MediaController) {
        val current = player.currentMediaItem ?: return
        player.enqueueQueueEdit(AndroidQueueCommand.START, Bundle().apply {
            putString(AndroidQueueCommand.MEDIA_ID, current.mediaId)
            putInt(AndroidQueueCommand.INDEX, player.currentMediaItemIndex)
            putInt(AndroidQueueCommand.SIZE, player.mediaItemCount)
        })
    }

    private fun TrackDescriptor.toMediaItem(): MediaItem = MediaItem.Builder()
        .setMediaId(id.value)
        .setUri(audioUri)
        .setMediaMetadata(
            MediaMetadata.Builder()
                .setTitle(title)
                .setArtist(artist)
                .setAlbumTitle(album)
                .setArtworkUri(artworkUri?.let(Uri::parse))
                .build(),
        )
        .build()

    private fun MediaItem.toProvisionalTrack(): TrackDescriptor? {
        val metadata = mediaMetadata
        return provisionalTrackDescriptor(
            mediaId = mediaId,
            title = metadata.title?.toString(),
            artist = metadata.artist?.toString(),
            album = metadata.albumTitle?.toString(),
            genre = metadata.genre?.toString(),
            durationMs = metadata.durationMs?.takeIf { it > 0L },
            audioUri = localConfiguration?.uri?.toString()
                ?: requestMetadata.mediaUri?.toString(),
            artworkUri = metadata.artworkUri?.toString(),
            year = metadata.recordingYear ?: metadata.releaseYear,
        )
    }

    private fun preparePlayback(
        tracks: List<TrackDescriptor>,
        startIndex: Int,
        includeFullQueue: Boolean,
    ): PreparedPlayback {
        val stableTracks = tracks.toList()
        val safeStartIndex = startIndex.coerceIn(stableTracks.indices)
        val fullQueue = if (includeFullQueue) stableTracks.map { it.toMediaItem() } else null
        return PreparedPlayback(
            tracks = stableTracks,
            byId = stableTracks.associateByIdValue(),
            startIndex = safeStartIndex,
            selectedItem = fullQueue?.get(safeStartIndex) ?: stableTracks[safeStartIndex].toMediaItem(),
            fullQueue = fullQueue,
        )
    }

    private data class PreparedPlayback(
        val tracks: List<TrackDescriptor>,
        val byId: Map<String, TrackDescriptor>,
        val startIndex: Int,
        val selectedItem: MediaItem,
        val fullQueue: List<MediaItem>?,
    )

    private fun Int.toLatentJamRepeatMode(): RepeatMode = when (this) {
        Player.REPEAT_MODE_ALL -> RepeatMode.ALL
        Player.REPEAT_MODE_ONE -> RepeatMode.ONE
        else -> RepeatMode.OFF
    }

    /** Renders the app's "no cover" tile ([coverTileColors]) as a PNG for the session. */
    private fun renderCoverTile(dark: Boolean): ByteArray {
        val bitmap = Bitmap.createBitmap(FALLBACK_ARTWORK_SIZE, FALLBACK_ARTWORK_SIZE, Bitmap.Config.ARGB_8888)
        try {
            val canvas = Canvas(bitmap)
            val colors = coverTileColors(dark)
            canvas.drawColor(colors.backgroundArgb)
            val mark = Paint(Paint.ANTI_ALIAS_FLAG).apply {
                color = colors.markArgb
                strokeCap = Paint.Cap.ROUND
                strokeWidth = FALLBACK_ARTWORK_SIZE * COVER_TILE_WAVE_STROKE
            }
            val center = FALLBACK_ARTWORK_SIZE / 2f
            val spacing = FALLBACK_ARTWORK_SIZE * COVER_TILE_WAVE_SPACING
            COVER_TILE_WAVE_HEIGHTS.forEachIndexed { index, height ->
                val x = center + (index - 2) * spacing
                val half = FALLBACK_ARTWORK_SIZE * height / 2f
                canvas.drawLine(x, center - half, x, center + half, mark)
            }
            return ByteArrayOutputStream().use { output ->
                check(bitmap.compress(Bitmap.CompressFormat.PNG, 100, output))
                output.toByteArray()
            }
        } finally {
            bitmap.recycle()
        }
    }

    private companion object {
        /** How soon after its audio output failed an overlap's next track is still put back where it had sounded. */
        const val SINK_RESUME_TTL_NS = 5_000_000_000L

        /** Media3's reading (2xxx) and parsing (3xxx) error codes: the file could not be read as audio. */
        val FILE_ERROR_CODES = 2000..3999

        /** Player errors that say the device cannot decode the stream, as opposed to not being able to read it. */
        val UNSUPPORTED_FORMAT_ERRORS = setOf(
            PlaybackException.ERROR_CODE_DECODING_FORMAT_UNSUPPORTED,
            PlaybackException.ERROR_CODE_DECODING_FORMAT_EXCEEDS_CAPABILITIES,
            PlaybackException.ERROR_CODE_PARSING_CONTAINER_UNSUPPORTED,
            PlaybackException.ERROR_CODE_PARSING_MANIFEST_UNSUPPORTED,
        )

        /** A track already within this of that point is left where it is. */
        const val SINK_RESUME_SLACK_MS = 500L

        const val DEFAULT_SMART_LOOKAHEAD = 20
        const val MAX_SMART_LOOKAHEAD = 100

        /** How many queue entries before the seed are passed to the chooser as context. */
        const val RECENT_WINDOW = 10

        /** Seek-bar refresh cadence while playing. */
        const val TICKER_INTERVAL_MS = 500L
        const val FALLBACK_ARTWORK_SIZE = 256
        const val TILE_DARK = "tile:dark"
        const val TILE_LIGHT = "tile:light"
    }
}

public actual fun playbackModule(): Module = module {
    single<PlaybackController> {
        AndroidPlaybackController(context = get(), chooser = get(), engine = get())
    }
}

/**
 * The row a SMART queue ran dry at, by the song and not by its number: rows before it may leave or move while SMART
 * plans, and the controller may hear of the end only after the first planned rows are in.
 */
internal class EndedRow private constructor(private val id: String) {
    /** The row playback goes on to: the one after this song, while the player still rests at its end, meant to play. */
    fun next(player: Player): Int? = rowAfterEnd(player)?.takeIf { player.currentMediaItem?.mediaId == id }

    companion object {
        fun of(player: Player): EndedRow? = player.currentMediaItem?.let { EndedRow(it.mediaId) }
    }
}

/** The row that follows the one [player] has played out while meant to play; null when it has not, or none follows. */
internal fun rowAfterEnd(player: Player): Int? = player.nextMediaItemIndex.takeIf {
    player.playbackState == Player.STATE_ENDED && player.playWhenReady && it in 0 until player.mediaItemCount
}

/**
 * `this + extra.associateBy { it.id.value }`, kept compact: keys in first-occurrence order, an extra track replacing the
 * one of the same id. Every map it is used on is keyed by its tracks' ids.
 */
private fun Map<String, TrackDescriptor>.plusTracks(extra: Collection<TrackDescriptor>): Map<String, TrackDescriptor> =
    (values + extra).associateByIdValue()
