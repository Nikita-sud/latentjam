/*
 * Copyright (c) 2026 LatentJam Project
 * SPDX-License-Identifier: Apache-2.0
 */
package io.github.nikitasud.latentjam.playback

import io.github.nikitasud.latentjam.smart.TrackDescriptor
import io.github.nikitasud.latentjam.smart.TrackId
import io.github.nikitasud.latentjam.smart.SimilarityEngine
import kotlinx.cinterop.ExperimentalForeignApi
import kotlinx.coroutines.CoroutineScope
import kotlinx.coroutines.CancellationException
import kotlinx.coroutines.CoroutineStart
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.Job
import kotlinx.coroutines.SupervisorJob
import kotlinx.coroutines.delay
import kotlinx.coroutines.channels.BufferOverflow
import kotlinx.coroutines.flow.Flow
import kotlinx.coroutines.flow.MutableSharedFlow
import kotlinx.coroutines.flow.MutableStateFlow
import kotlinx.coroutines.flow.StateFlow
import kotlinx.coroutines.flow.asSharedFlow
import kotlinx.coroutines.flow.asStateFlow
import kotlinx.coroutines.isActive
import kotlinx.coroutines.launch
import kotlinx.coroutines.sync.Mutex
import kotlinx.coroutines.sync.withLock
import kotlinx.coroutines.withContext
import org.koin.core.module.Module
import org.koin.dsl.module
import platform.AVFAudio.AVAudioEngineConfigurationChangeNotification
import platform.AVFAudio.AVAudioSession
import platform.AVFAudio.AVAudioSessionCategoryPlayback
import platform.AVFAudio.AVAudioSessionInterruptionNotification
import platform.AVFAudio.AVAudioSessionInterruptionOptionKey
import platform.AVFAudio.AVAudioSessionInterruptionOptionShouldResume
import platform.AVFAudio.AVAudioSessionInterruptionTypeBegan
import platform.AVFAudio.AVAudioSessionInterruptionTypeKey
import platform.AVFAudio.AVAudioSessionMediaServicesWereResetNotification
import platform.AVFAudio.AVAudioSessionPortBuiltInReceiver
import platform.AVFAudio.AVAudioSessionPortBuiltInSpeaker
import platform.AVFAudio.AVAudioSessionPortDescription
import platform.AVFAudio.AVAudioSessionRouteChangeNotification
import platform.AVFAudio.AVAudioSessionRouteChangeReasonKey
import platform.AVFAudio.AVAudioSessionRouteChangeReasonOldDeviceUnavailable
import platform.AVFAudio.AVAudioSessionSetActiveOptionNotifyOthersOnDeactivation
import platform.AVFAudio.currentRoute
import platform.AVFAudio.otherAudioPlaying
import platform.AVFAudio.setActive
import platform.Foundation.NSNotification
import platform.Foundation.NSNotificationCenter
import platform.Foundation.NSNumber
import platform.Foundation.NSOperationQueue
import platform.UIKit.UIApplicationWillEnterForegroundNotification
import platform.Foundation.NSProcessInfo
import platform.Foundation.NSURL
import platform.Foundation.NSUserDefaults
import platform.CoreGraphics.CGContextAddLineToPoint
import platform.CoreGraphics.CGContextBeginPath
import platform.CoreGraphics.CGContextFillRect
import platform.CoreGraphics.CGContextMoveToPoint
import platform.CoreGraphics.CGContextSetFillColorWithColor
import platform.CoreGraphics.CGContextSetLineCap
import platform.CoreGraphics.CGContextSetLineWidth
import platform.CoreGraphics.CGContextSetStrokeColorWithColor
import platform.CoreGraphics.CGContextStrokePath
import platform.CoreGraphics.CGLineCap
import platform.CoreGraphics.CGRectMake
import platform.CoreGraphics.CGSizeMake
import platform.MediaPlayer.MPChangePlaybackPositionCommandEvent
import platform.MediaPlayer.MPChangeRepeatModeCommandEvent
import platform.MediaPlayer.MPChangeShuffleModeCommandEvent
import platform.MediaPlayer.MPMediaItemArtwork
import platform.MediaPlayer.MPMediaItemPropertyAlbumTitle
import platform.MediaPlayer.MPMediaItemPropertyArtist
import platform.MediaPlayer.MPMediaItemPropertyArtwork
import platform.MediaPlayer.MPMediaItemPropertyPersistentID
import platform.MediaPlayer.MPMediaItemPropertyPlaybackDuration
import platform.MediaPlayer.MPMediaItemPropertyTitle
import platform.MediaPlayer.MPMediaItemCollection
import platform.MediaPlayer.MPMediaPropertyPredicate
import platform.MediaPlayer.MPMediaQuery
import platform.MediaPlayer.MPMusicPlaybackState
import platform.MediaPlayer.MPMusicPlayerController
import platform.MediaPlayer.MPMusicPlayerControllerPlaybackStateDidChangeNotification
import platform.MediaPlayer.MPMusicRepeatMode
import platform.MediaPlayer.MPNowPlayingInfoCenter
import platform.MediaPlayer.MPNowPlayingInfoPropertyElapsedPlaybackTime
import platform.MediaPlayer.MPNowPlayingInfoPropertyPlaybackRate
import platform.MediaPlayer.MPRemoteCommandCenter
import platform.MediaPlayer.MPRemoteCommandHandlerStatusCommandFailed
import platform.MediaPlayer.MPRemoteCommandHandlerStatusSuccess
import platform.MediaPlayer.MPRepeatType
import platform.MediaPlayer.MPShuffleType
import platform.UIKit.UIColor
import platform.UIKit.UIImage
import platform.UIKit.UIScreen
import platform.UIKit.UIUserInterfaceStyle
import platform.UIKit.UIGraphicsBeginImageContextWithOptions
import platform.UIKit.UIGraphicsEndImageContext
import platform.UIKit.UIGraphicsGetCurrentContext
import platform.UIKit.UIGraphicsGetImageFromCurrentImageContext
import kotlin.math.pow

/**
 * iOS [PlaybackController] over an app-owned [IosAudioEngine] for imported files and Apple's
 * [MPMusicPlayerController] for protected Music-library items.
 *
 * The queue is owned here rather than by an AVQueuePlayer: [NowPlaying.queue] is the whole queue,
 * including played entries, and [playAt] may jump anywhere in it. The player node is rescheduled
 * for the selected file while this controller preserves queue/history semantics.
 *
 * ### SMART queue strategy
 * Deliberately identical to the Android controller: hold the configured number of
 * tracks beyond the playhead, and top up by seeding the chooser from the
 * QUEUE TAIL rather than the playing track. Seeding from the playing track
 * would look to the chooser like a playhead that had jumped somewhere it had
 * not planned, so it would discard its plan and replan on every single append.
 */
@OptIn(ExperimentalForeignApi::class)
internal class IosPlaybackController(
    private val chooser: NextTrackChooser,
    private val audioEngine: IosAudioEngine,
    private val engine: SimilarityEngine,
) : PlaybackController {

    private val mainScope = CoroutineScope(SupervisorJob() + Dispatchers.Main)
    private var trackVolumes: Map<String, Float> = emptyMap()

    /** Where each measured track's sound begins and ends; overlaps meet there ([seamAnchors]). */
    private var trackSoundSpans: Map<String, SoundSpan> = emptyMap()

    override suspend fun setTrackSoundSpans(spans: Map<String, SoundSpan>): Unit = withContext(Dispatchers.Main) {
        trackSoundSpans = spans.filterValues { it.isValid() }
    }

    /** How each measured track ends, for fade entries ([fadeEntryRule]). */
    private var trackFadeEnds: Map<String, FadeEnd> = emptyMap()

    /** Fade entries' rule (experimental); null keeps every seam a crossfade. */
    private var fadeEntryRule: FadeEntryRule? = null

    override suspend fun setTrackFadeEnds(ends: Map<String, FadeEnd>): Unit = withContext(Dispatchers.Main) {
        trackFadeEnds = ends.filterValues { it.isValid() }
    }

    override suspend fun setFadeEntry(rule: FadeEntryRule?): Unit = withContext(Dispatchers.Main) {
        fadeEntryRule = rule
        updateCrossfadeLoop()
    }
    private var normalizationGain = 1f
    private var normalizationJob: Job? = null

    override suspend fun setTrackVolumes(volumes: Map<String, Float>): Unit = withContext(Dispatchers.Main) {
        trackVolumes = volumes.mapValues { (_, value) -> if (value.isFinite()) value.coerceIn(0f, 1f) else 1f }
        updateNormalizationGain(snap = !playing)
    }

    private fun updateNormalizationGain(snap: Boolean) {
        normalizationJob?.cancel()
        normalizationJob = null
        val target = queue.getOrNull(queueIndex)?.id?.value?.let(trackVolumes::get) ?: 1f
        if (snap || target == normalizationGain) {
            normalizationGain = target
            applyDeckGains()
            return
        }
        val from = normalizationGain
        val started = transportTimeMs()
        normalizationJob = mainScope.launch {
            do {
                val elapsed = (transportTimeMs() - started).coerceAtLeast(0)
                normalizationGain = normalizationRampVolume(from, target, elapsed)
                applyDeckGains()
                if (elapsed >= NORMALIZATION_RAMP_MS) break
                delay(GAIN_RAMP_TICK_MS)
            } while (isActive)
        }
    }

    /** The "Smooth transitions" width; 0 keeps hard track boundaries. */
    private var crossfadeMs = 0L
    private val seamCrossfades = SeamCrossfades(mainScope, engine)
    private var crossfadeJob: Job? = null

    /** The next track sounding (or cued to sound) under the end of the current one. */
    private var overlap: IosOverlap? = null

    /** The current track joined through an overlap: its rise continues over its own first ms. */
    private var incomingRiseMs = 0L

    /** Where in the current track that rise began: its first sound. */
    private var incomingRiseFromMs = 0L

    /** The current track came in through an overlap: no fade-in of its own after the rise. */
    private var joinedByOverlap = false

    /**
     * The length of the current track's plain rise ([startRiseMs]), settled when it first sounds and 0 once it is
     * at full level: a queue edit, shuffle, repeat or the slider then no longer moves it. [START_UNSETTLED] after a
     * load or a seek until it plays, so a track cued paused begins by the queue and the slider as they are at Play.
     */
    private var settledRiseMs = START_UNSETTLED

    /**
     * An overlap let go while sounding (the slider set to 0, the sleep timer's hold, a queue edit):
     * the incoming track fades out over [CROSSFADE_CANCEL_MS] from [releaseFromGain], while the
     * current track keeps the overlap's out-curve ([outgoingCurveMs]) to its end — what Android's
     * mixer does with a withdrawn plan, instead of the current track snapping back to full level.
     */
    private var releaseStartedAtMs = -1L
    private var releaseFromGain = 0f
    private var outgoingCurveMs = 0L

    /** Where that out-curve ends: the track's last sound, or -1 for the end of its file. */
    private var outgoingCurveEndMs = -1L
    private var lastIncomingGain = 0f

    /** Seams whose next track could not be cued, as "outgoing>incoming" ids; not retried. */
    private val failedOverlaps = mutableSetOf<String>()

    /**
     * The overlap at a seam: [overlapMs] ending at [endMs] of the outgoing track (its last sound),
     * the incoming track sounding from [leadMs] (its first). Its deck plays on over the outgoing
     * track's trailing silence until that track ends and the decks swap.
     */
    private class IosOverlap(
        val outgoingId: TrackId,
        val incoming: TrackDescriptor,
        val overlapMs: Long,
        val endMs: Long,
        val leadMs: Long,
        /** A fade entry: the outgoing track keeps its own level; see [FadeEnd]. */
        val holdsOutgoing: Boolean = false,
    ) {
        var started = false

        /** The incoming track's loudness: measured while it already sounds, it is reached without a step. */
        val loudness = GainGlide()
    }

    /** The sleep timer's "end of track" is armed: no overlap, the track fades out on its own. */
    private var finishingTrack = false

    override suspend fun setFinishingCurrentTrack(finishing: Boolean): Unit = withContext(Dispatchers.Main) {
        finishingTrack = finishing
        if (finishing) {
            releaseOverlap()
            dropGaplessJoin()
        }
        updateCrossfadeLoop()
        updateGaplessLoop()
    }

    override suspend fun setAdaptiveCrossfade(enabled: Boolean): Unit = withContext(Dispatchers.Main) {
        seamCrossfades.enabled = enabled
    }

    override suspend fun setCrossfadeSeconds(seconds: Int): Unit = withContext(Dispatchers.Main) {
        crossfadeMs = sanitizeCrossfadeSeconds(seconds) * 1000L
        if (crossfadeMs <= 0L) releaseOverlap()
        updateCrossfadeLoop()
    }

    /**
     * Drives the file backend's transitions: each deck's volume is its track's loudness times its
     * curve — equal-power across an overlap, the plain fades where a seam cannot overlap. Samples
     * every [GAIN_RAMP_TICK_MS] near a seam and sleeps through the middle of a track.
     */
    /**
     * The row queued on the player node behind the current one, for a seam without a gap ([gaplessTick]).
     * [generation] is the item it will be once it has begun; [seamsBefore] the engine's count of seams when it was
     * queued, which tells "it has begun" from "the engine let it go".
     */
    private class GaplessJoin(val outgoingId: TrackId, val incomingId: TrackId, val generation: Long, val seamsBefore: Long)

    private var gaplessJoin: GaplessJoin? = null
    private var gaplessJob: Job? = null

    /**
     * Watches for the moment the next track of an album that runs on can be queued behind the current one, and for
     * anything that takes that back. Only while the file player plays with smooth transitions off; paused, the node
     * keeps what is queued and the first look after the next Play checks it again.
     */
    private fun updateGaplessLoop() {
        gaplessJob?.cancel()
        gaplessJob = null
        if (crossfadeMs > 0L) {
            dropGaplessJoin()
            return
        }
        if (!playing || activeBackend != PlaybackBackend.FILE) return
        gaplessJob = mainScope.launch {
            while (isActive) delay(gaplessTick())
        }
    }

    /** Queues, keeps or takes back the join at the current seam ([gaplessJoinWanted]); returns when to look again. */
    private fun gaplessTick(): Long {
        val current = queue.getOrNull(queueIndex) ?: return GAPLESS_IDLE_TICK_MS
        // Asking for the position is also what lets the engine see that its clock has passed a seam.
        val positionMs = audioEngine.positionMs()
        val durationMs = audioEngine.durationMs() ?: 0L
        val next = overlapNextIndex()?.let(queue::getOrNull)
        val url = next?.audioUri?.let { NSURL.URLWithString(it) }?.takeIf { it.isFileURL() }
        val wanted = next != null && gaplessJoinWanted(
            crossfadeMs = crossfadeMs,
            repeatOne = repeat == RepeatMode.ONE,
            finishingTrack = finishingTrack,
            fileBackend = activeBackend == PlaybackBackend.FILE,
            nextIsLocalFile = url != null,
            nextIsSameTrack = next.id == current.id,
            continuesAlbum = continuesAlbum(current, next),
        )
        gaplessJoin?.let { join ->
            when {
                // The queued track has begun: the engine's notice of the seam is on its way ([onGaplessSeam]).
                audioEngine.seamsCrossed != join.seamsBefore -> Unit
                // The engine let it go by itself (cued again after the system stopped it): the join may be made again.
                !audioEngine.hasChained -> gaplessJoin = null
                !wanted || next?.id != join.incomingId || current.id != join.outgoingId -> dropGaplessJoin()
            }
        }
        if (gaplessJoin == null && wanted && next != null && url != null && withinGaplessLead(positionMs, durationMs)) {
            val key = "gapless:${current.id.value}>${next.id.value}"
            if (key !in failedOverlaps) {
                val join = GaplessJoin(current.id, next.id, playbackItemGeneration + 1, audioEngine.seamsCrossed)
                val queued = audioEngine.chainNext(
                    url,
                    onSeam = { onGaplessSeam(join) },
                    onEnded = { mainScope.launch { onItemEnded(join.generation) } },
                )
                // A file of another format, or one that will not open: this seam is the plain one. Not when the system
                // has just stopped the engine ([recoverFileOutput]): that says nothing of the file, the next look asks again.
                if (queued) gaplessJoin = join else if (audioEngine.running) failedOverlaps += key
            }
        }
        return gaplessTickMs(positionMs, durationMs)
    }

    /** Takes the queued track back before it has begun; the current one goes on alone to its own end. */
    private fun dropGaplessJoin() {
        if (gaplessJoin == null) return
        gaplessJoin = null
        audioEngine.dropChained()
    }

    /**
     * The queued track has begun, sample after sample behind the row that was playing: it is the current row now,
     * with everything a track change brings, and no load. Should the queue have changed in the last moment before
     * the seam, the row that ought to follow is loaded the plain way instead.
     */
    private fun onGaplessSeam(join: GaplessJoin) {
        val known = gaplessJoin === join
        if (known) gaplessJoin = null
        // A load since then owns the player; it also stopped what was queued, so this is only for safety.
        if (playbackItemGeneration != join.generation - 1) return
        val incomingIndex = overlapNextIndex()?.takeIf {
            queue.getOrNull(it)?.id == join.incomingId && queue.getOrNull(queueIndex)?.id == join.outgoingId
        }
        when (seamAdoption(known, incomingIndex != null, generationAsExpected = true)) {
            SeamAdoption.RELOAD -> replaceQueuedTrack()
            SeamAdoption.ADOPT -> {
                // Next, Previous and a seek that wait for their fade were asked of the track that has now ended.
                if (changeFades.pending && repeat != RepeatMode.ONE) autoAdvancedDuringChange = true
                playbackItemGeneration = join.generation
                pendingAdvance.invalidate()
                queueIndex = checkNotNull(incomingIndex)
                incomingRiseMs = 0L
                incomingRiseFromMs = 0L
                joinedByOverlap = false
                // A let-go overlap's out-curve ends with the track it was the end of.
                dropOutCurve()
                // It sounds already, also under a pause's fade: how it begins is settled here.
                settledRiseMs = startRiseMs(START_UNSETTLED, crossfadeMs, currentFadeEdges())
                failedOverlaps.clear()
                beginStart(StartCause.AUTO_ADVANCE)
                // Already sounding: its own level is reached over the usual short ramp, not in a step.
                updateNormalizationGain(snap = false)
                updateTicker()
                invalidateNowPlayingInfo()
                pushState()
                mainScope.launch { appendSmartNextIfNeeded() }
            }
        }
    }

    /**
     * The engine is on a track that is not to play after all. The current row is put back and its last frame played
     * once more: the end it then reports takes the usual way on, by what repeat, SMART, the sleep timer and a pause
     * say by then. The audio session is held throughout, or another app's music would come on in between.
     */
    private fun replaceQueuedTrack() {
        val wasPlaying = playing
        if (loadCurrentItem(autoPlay = false, holdsSession = wasPlaying) != RowLoad.LOADED) {
            // Its file has gone meanwhile.
            val wrap = repeat == RepeatMode.ALL
            if (loadPlayableFrom(queueIndex + 1, direction = 1, autoPlay = wasPlaying, wrap = wrap)) beginStart(StartCause.AUTO_ADVANCE)
        } else {
            audioEngine.seekTo(audioEngine.durationMs() ?: 0L, resume = false)
            if (wasPlaying) {
                playing = playActiveBackend()
                if (!playing) deactivateAudioSession()
            } else {
                // It ended under a pause's fade: remembered, as [onItemEnded] does, for the next Play.
                endedItemGeneration = playbackItemGeneration
            }
            updateTicker()
            invalidateNowPlayingInfo()
        }
        pushState()
    }

    private fun updateCrossfadeLoop() {
        updateGaplessLoop()
        crossfadeJob?.cancel()
        crossfadeJob = null
        applyDeckGains()
        // A rise, a release or an out-curve in progress runs to its end even with the slider at 0.
        val transitionUnderway = incomingRiseMs > 0L || settledRiseMs > 0L || releaseStartedAtMs >= 0L || outgoingCurveMs > 0L
        if (!playing || activeBackend != PlaybackBackend.FILE || (crossfadeMs <= 0L && !transitionUnderway)) return
        crossfadeJob = mainScope.launch {
            while (isActive) {
                val wait = crossfadeTick()
                applyDeckGains()
                delay(wait)
            }
        }
    }

    /** Cues, starts or withdraws the overlap at the current seam; returns when to look again. */
    private fun crossfadeTick(): Long {
        val fadeMs = crossfadeMs
        val current = queue.getOrNull(queueIndex) ?: return OVERLAP_IDLE_TICK_MS
        val durationMs = audioEngine.durationMs() ?: 0L
        val positionMs = audioEngine.positionMs()
        val nextIndex = overlapNextIndex()
        val next = nextIndex?.let(queue::getOrNull)
        // The engine drops its standby on its own (a media-services reset, a consumed segment
        // restarted): an overlap it no longer plays is no overlap here either.
        if (overlap?.started == true && !audioEngine.overlapping) overlap = null
        overlap?.let { active ->
            if (fadeMs <= 0L || finishingTrack || active.outgoingId != current.id || next?.id != active.incoming.id) {
                releaseOverlap()
            }
        }
        val edges = currentFadeEdges()
        // The slider, or the length SMART fitted to this pair; asked on every tick from the start
        // of the track, so the fit is ready long before the seam is cued.
        val seamMs = next?.let { seamCrossfades.lengthFor(current.id, it.id, fadeMs) } ?: fadeMs
        var anchors = seamAnchors(durationMs, trackSoundSpans[current.id.value], next?.let { trackSoundSpans[it.id.value] })
        // A fade entry reaches further back than the slider, so its next track is cued that much sooner.
        val fade = fadeEntryRule?.let { rule -> trackFadeEnds[current.id.value]?.let { rule to it } }
        fun entryMs(endMs: Long, incomingMs: Long): Long? =
            fade?.let { (rule, end) -> fadeEntryOverlapMs(end, rule, endMs, incomingMs) }
        val reachMs = maxOf(fadeMs, entryMs(anchors.outgoingEndMs, Long.MAX_VALUE) ?: 0L)
        // At or past its end the track is over, whatever reports that end next (a drained overlap
        // posts it on the main queue): cueing or late-starting the following track now would start
        // it part-way in, ahead of the advance that plays it from its start.
        val ended = trackOver(positionMs, durationMs)
        if (overlap == null && !ended && outgoingCurveMs <= 0L && fadeMs > 0L && !finishingTrack && durationMs > 0L && edges.fadeOut && next != null &&
            anchors.outgoingEndMs - positionMs <= reachMs + OVERLAP_CUE_AHEAD_MS
        ) {
            val key = "${current.id.value}>${next.id.value}"
            val url = next.audioUri?.let { NSURL.URLWithString(it) }
            if (url != null && key !in failedOverlaps) {
                var incomingMs = audioEngine.prepareOverlap(url, fromMs = anchors.incomingStartMs)
                var entry = incomingMs?.let { entryMs(anchors.outgoingEndMs, it - anchors.incomingStartMs) }
                var overlapMs = entry ?: incomingMs?.let { overlapLengthMs(seamMs, anchors.outgoingEndMs, it - anchors.incomingStartMs) } ?: 0L
                val unanchored = SeamAnchors(outgoingEndMs = durationMs, incomingStartMs = 0L)
                if (incomingMs != null && overlapMs > 0L && anchors != unanchored &&
                    overlapOutrunsIncoming(anchors, durationMs, incomingMs, overlapMs)
                ) {
                    // Too short to sound over the outgoing track's trailing silence: met at the
                    // files' own edges instead, as Android re-plans such a seam.
                    anchors = unanchored
                    incomingMs = audioEngine.prepareOverlap(url)
                    entry = incomingMs?.let { entryMs(durationMs, it) }
                    overlapMs = entry ?: incomingMs?.let { overlapLengthMs(seamMs, durationMs, it) } ?: 0L
                }
                if (overlapMs > 0L) {
                    overlap = IosOverlap(
                        current.id, next, overlapMs, endMs = anchors.outgoingEndMs, leadMs = anchors.incomingStartMs,
                        holdsOutgoing = entry != null,
                    )
                } else {
                    audioEngine.cancelOverlap()
                    // An engine the system has just stopped refuses every file; asked again at the next look.
                    if (audioEngine.running) failedOverlaps += key
                }
            }
        }
        val active = overlap
        if (active != null && !active.started && !ended && active.endMs - positionMs <= active.overlapMs) {
            // Late (a seek into the window): the next track starts where the overlap has got to.
            active.started = audioEngine.startOverlap(
                fromMs = active.leadMs + lateOverlapStartMs(positionMs, active.endMs, active.overlapMs),
            )
            if (!active.started) cancelOverlap()
        }
        val windowMs = maxOf(fadeMs, incomingRiseFromMs + incomingRiseMs, settledRiseMs)
        return when {
            overlap?.started == true || releaseStartedAtMs >= 0L || outgoingCurveMs > 0L -> GAIN_RAMP_TICK_MS
            positionMs < windowMs -> GAIN_RAMP_TICK_MS
            durationMs > 0L && anchors.outgoingEndMs - positionMs <= reachMs + OVERLAP_CUE_AHEAD_MS -> GAIN_RAMP_TICK_MS
            durationMs > 0L -> (anchors.outgoingEndMs - positionMs - reachMs - OVERLAP_CUE_AHEAD_MS)
                .coerceIn(GAIN_RAMP_TICK_MS, OVERLAP_IDLE_TICK_MS)
            else -> OVERLAP_IDLE_TICK_MS
        }
    }

    /** Each deck's volume from its track's loudness and the transition it is in. */
    private fun applyDeckGains() {
        if (activeBackend != PlaybackBackend.FILE) return
        val fadeMs = crossfadeMs
        val positionMs = audioEngine.positionMs()
        val durationMs = audioEngine.durationMs() ?: 0L
        val active = overlap?.takeIf { it.started }
        val edges = currentFadeEdges()
        // Once the rise is complete the track is simply playing: nothing keeps the loop busy.
        if (incomingRiseMs > 0L && positionMs >= incomingRiseFromMs + incomingRiseMs) {
            incomingRiseMs = 0L
            incomingRiseFromMs = 0L
        }
        val startMs = startRiseMs(settledRiseMs, fadeMs, edges)
        if (playing) {
            // At full level the start is over. Left standing, a rise begun before the slider went to 0 would hold
            // for the first moment of a track joined without a gap, whose position the engine reports first.
            val risen = crossfadeFactor(positionMs, durationMs, startMs, fadeIn = true, fadeOut = false) >= 1f
            settledRiseMs = if (risen) 0L else startMs
        }
        // A cued overlap shapes the end already (1 until it starts): never a plain fade before it.
        val curveMs = overlap?.overlapMs ?: outgoingCurveMs
        val curveEndMs = overlap?.endMs ?: outgoingCurveEndMs.takeIf { it > 0L } ?: durationMs
        val current = normalizationGain * deckEnvelope(
            positionMs = positionMs,
            durationMs = durationMs,
            fadeMs = fadeMs,
            edges = edges,
            riseMs = incomingRiseMs,
            joinedByOverlap = joinedByOverlap,
            curveMs = curveMs,
            riseFromMs = incomingRiseFromMs,
            curveEndMs = curveEndMs,
            holdsCurve = overlap?.holdsOutgoing == true,
            startMs = startMs,
        )
        var incoming = 0f
        if (active != null) {
            val incomingGain = incomingLoudness(active)
            incoming = incomingGain * overlapInGain((audioEngine.standbyPositionMs() - active.leadMs).toFloat() / active.overlapMs)
            lastIncomingGain = incoming
        } else if (releaseStartedAtMs >= 0L) {
            val elapsed = transportTimeMs() - releaseStartedAtMs
            if (elapsed >= CROSSFADE_CANCEL_MS) {
                releaseStartedAtMs = -1L
                audioEngine.cancelOverlap()
            } else {
                incoming = releaseFromGain * (1f - elapsed.toFloat() / CROSSFADE_CANCEL_MS)
            }
        }
        audioEngine.setDeckGains(current, incoming)
    }

    private fun incomingLoudness(active: IosOverlap): Float =
        active.loudness.at(trackVolumes[active.incoming.id.value] ?: 1f, transportTimeMs())

    /**
     * The row playback moves on to by itself, when it may overlap. Never the track itself: a track
     * overlapping its own opening would start its next play seconds in — past the sleep timer's
     * and the listening log's idea of a restart. Repeat-one, a one-row queue on repeat-all and Play
     * next on the playing track all keep the plain fades.
     */
    private fun overlapNextIndex(): Int? = when (repeat) {
        RepeatMode.ONE -> null
        else -> playbackQueueTraversal(queue.size, queueIndex + 1, direction = 1, wrap = repeat == RepeatMode.ALL)
            .firstOrNull()
            ?.takeIf { queue.getOrNull(it)?.id != queue.getOrNull(queueIndex)?.id }
    }

    private fun currentFadeEdges(): FadeEdges {
        val current = queue.getOrNull(queueIndex) ?: return FadeEdges.BOTH
        val repeatsItself = repeat == RepeatMode.ONE
        val previous = if (repeatsItself) current else queue.getOrNull(queueIndex - 1)
        val next = if (repeatsItself) current else overlapNextIndex()?.let(queue::getOrNull)
        return FadeEdges(!continuesAlbum(previous, current), !continuesAlbum(current, next))
    }

    /** Nothing of an overlap let go is left for the track that sounds next. */
    private fun dropOutCurve() {
        releaseStartedAtMs = -1L
        outgoingCurveMs = 0L
        outgoingCurveEndMs = -1L
    }

    /** Drops the overlap at once, with everything it left: for a seek or a new track, which restart anyway. */
    private fun cancelOverlap() {
        // One let go a moment ago still sounds on its deck, though it is no overlap any more.
        val sounding = overlap != null || releaseStartedAtMs >= 0L
        dropOutCurve()
        if (!sounding) return
        overlap = null
        audioEngine.cancelOverlap()
    }

    /** Lets a sounding overlap go gently; see [releaseStartedAtMs]. One not yet sounding just goes. */
    private fun releaseOverlap() {
        val active = overlap ?: return
        if (!active.started) {
            // Not sounding yet, but the end already follows its curve: keep that, drop the rest.
            overlap = null
            audioEngine.cancelOverlap()
            keepOutCurve(active)
            return
        }
        overlap = null
        keepOutCurve(active)
        releaseFromGain = lastIncomingGain
        releaseStartedAtMs = transportTimeMs()
    }

    /** A let-go overlap's out-curve, kept to the track's end; a fade entry has none (its own fade leaves). */
    private fun keepOutCurve(active: IosOverlap) {
        outgoingCurveMs = if (active.holdsOutgoing) 0L else active.overlapMs
        outgoingCurveEndMs = if (active.holdsOutgoing) -1L else active.endMs
    }

    /**
     * The current track's end has played under the next one's opening: that track is now current,
     * already sounding — no load, no gap. Returns false when there was nothing to carry on with.
     */
    private fun promoteOverlap(cause: StartCause): Boolean {
        val active = overlap?.takeIf { it.started } ?: return false
        if (!audioEngine.overlapping) {
            overlap = null
            return false
        }
        // A queue edit since the last tick may have moved or replaced the next row: re-derive it.
        val incomingIndex = overlapNextIndex()?.takeIf { queue.getOrNull(it)?.id == active.incoming.id }
        if (incomingIndex == null) {
            cancelOverlap()
            return false
        }
        overlap = null
        // The generation moves only once the swap happened: a failed promotion leaves the ended
        // track's own end handling — the plain advance — still current.
        val itemGeneration = playbackItemGeneration + 1
        if (!audioEngine.promoteOverlap { mainScope.launch { onItemEnded(itemGeneration) } }) {
            audioEngine.cancelOverlap()
            return false
        }
        playbackItemGeneration = itemGeneration
        pendingAdvance.invalidate()
        queueIndex = incomingIndex
        incomingRiseMs = active.overlapMs
        incomingRiseFromMs = active.leadMs
        joinedByOverlap = true
        settledRiseMs = 0L
        dropOutCurve()
        failedOverlaps.clear()
        beginStart(cause)
        // From where it is heard: a gain still on its way goes on, one that has arrived is simply its own.
        normalizationGain = incomingLoudness(active)
        updateNormalizationGain(snap = false)
        updateTicker()
        invalidateNowPlayingInfo()
        pushState()
        mainScope.launch { appendSmartNextIfNeeded() }
        return true
    }

    private var transportFadeJob: Job? = null
    private val transportFade = TransportFadeState()

    /**
     * Next, Previous, a picked row and a seek wait for a short fade while the music plays (see
     * [ManualChange]); every source comes through here — the app, the lock screen, Control Center,
     * headphones, CarPlay. Only the file backend has a mixer to ride.
     */
    private val changeFades = ManualChangeFades(
        fade = transportFade,
        scope = mainScope,
        nowMs = ::transportTimeMs,
        playing = { playing && activeBackend == PlaybackBackend.FILE && !transportFade.pausePending },
        // A file starts synchronously here and nothing would report it later (Android's
        // onPlaybackStarted): waiting for it kept the fade-in loop spinning every 20 ms when a
        // change ended with nothing playing on the file graph (a Music.app item, a call).
        sounding = { true },
        onGain = ::fadeInAfterStart,
    )
    private var repeat: RepeatMode = storedRepeatMode()
    private val mutableState = MutableStateFlow(NowPlaying(repeatMode = repeat))
    override val state: StateFlow<NowPlaying> = mutableState.asStateFlow()

    /** Rows passed over because their file would not open, as on Android; the newest few are enough for a notice. */
    private val mutablePlaybackFailures =
        MutableSharedFlow<PlaybackFailure>(extraBufferCapacity = 8, onBufferOverflow = BufferOverflow.DROP_OLDEST)
    override val playbackFailures: Flow<PlaybackFailure> = mutablePlaybackFailures.asSharedFlow()

    /** Plays Music.app library items, including protected on-device downloads. */
    private val mediaPlayer = MPMusicPlayerController.applicationMusicPlayer

    private var activeBackend: PlaybackBackend = PlaybackBackend.FILE

    /**
     * The backend the listener heard last, or null before anything played. Not [activeBackend], which is also set
     * for a load that then fails and for a row that is only cued. A start the app makes by itself counts for Apple's
     * player once it says it plays ([wireMediaPlayer]), not when it is asked to: a song it cannot fetch never sounds.
     * A Play of the row in place counts at once ([playActiveBackend]): it is the listener's word, or the return of
     * what they were hearing.
     */
    private var lastSoundingBackend: PlaybackBackend? = null

    /** The key of the output [lastSoundingBackend] was heard on, as the equalizer names outputs. */
    private var lastSoundingOutputKey: String? = null

    /** True only after this controller asked the MediaPlayer backend to start. */
    private var mediaItemStarted: Boolean = false

    /** Where the song of Apple's player was last seen playing; null from a load or a seek until it is seen again. */
    private var librarySeen: LibraryPosition? = null

    /**
     * Uptime of the MediaPlayer start that was requested and not yet confirmed, or null once the
     * Playing notification arrives (or the request is called off).
     *
     * `play()` only asks Apple's player to start: an item that cannot be fetched stays Stopped and
     * never posts Playing at all, so this is what [reconcileMediaPlayerStart] measures its patience
     * against instead of leaving [playing] true over silence.
     */
    private var mediaPlayerStartRequestedAt: Double? = null

    /**
     * Rows whose MediaPlayer start was never confirmed, tried once each like the Android
     * controller's failed-recovery chain: without it Repeat all would retry an unplayable queue
     * forever. Cleared when a start is confirmed or a new queue is installed.
     */
    private val mediaStartRefusedIds = mutableSetOf<TrackId>()

    /**
     * Identifies the native item currently owned by the controller.
     *
     * Both native backends can report completion after a replacement has already been queued.
     * Advancing that replacement would skip a real track, so every completion captures this
     * generation and revalidates it immediately before changing the queue.
     */
    private var playbackItemGeneration: Long = 0L

    /**
     * The item ([playbackItemGeneration]) whose track has played out without playback having moved on from it yet: it
     * ended under a pause, or with the output stopped, or the move is still being planned. See [itemEnd].
     */
    private var endedItemGeneration: Long = NO_ENDED_ITEM


    /** Immutable snapshots: the UI holds these across ticker emissions. */
    private var queue: List<TrackDescriptor> = emptyList()
    private var queueIndex: Int = -1

    /** The source list for OFF/ON and the complete library for SMART are intentionally separate. */
    private var pool: List<TrackDescriptor> = emptyList()
    private var smartLibrary: List<TrackDescriptor> = emptyList()
    private var smartLibrarySupplied: Boolean = false
    private var smartLookahead: Int = DEFAULT_SMART_LOOKAHEAD

    /**
     * Queue rows that exist because SMART could not recommend, not because it did — published so
     * the queue can say so, and pruned with the queue itself.
     */
    private val smartContinuationIds = mutableSetOf<TrackId>()
    private val continuationSnapshot = PlaybackContinuationSnapshot()

    /**
     * SMART's plan position for each row it recommended — see [NowPlaying.smartPlanPositions].
     * Replaced, narrowed and pruned together with [smartContinuationIds].
     */
    private val smartPlanPositions = mutableMapOf<TrackId, Int>()
    private val planPositionSnapshot = PlaybackPlanPositionSnapshot()

    /**
     * Tracks the listener removed from this queue, in any mode, which SMART's top-ups no longer offer
     * (see [recordSmartRemoval]). Not rows, so not pruned with the queue: cleared with the labels above
     * when a new queue replaces this one.
     */
    private val smartRemovedIds = mutableSetOf<TrackId>()

    /**
     * How the instance at the playhead began. Every load is made here, so each caller states its
     * cause directly through [beginStart]; nothing needs announcing ahead of an asynchronous player.
     */
    private val startLedger = PlaybackStartLedger()
    private val pendingAdvance = PendingPlaybackAdvance()

    private var mode: ShuffleMode = ShuffleMode.OFF

    private var playing: Boolean = false

    /** Rows queued by hand that a restore of the saved queue has to keep. */
    private val awaitingRestore = RowsAwaitingRestore()

    /**
     * Whether playback comes back when the system lets go of an interruption (a call, Siri, another
     * app): only if we did not stop on purpose, before it or during it — matching Media3's
     * `handleAudioFocus = true` on Android.
     */
    private val interruption = InterruptionResume()

    /** See [NowPlaying.cameBackByItself]; [pushState] takes it back once the music stops. */
    private var cameBackByItself = false

    /** When the system silenced Apple's player ([uptimeSeconds]), while nothing has happened to it since. */
    private var libraryInterruptedAt: Double? = null

    /**
     * A recovery of the file player between its re-cue and its restart ([recoverFileOutput]); while it waits, the
     * playing-state check leaves the stopped graph alone.
     */
    private var outputRecoveryJob: Job? = null

    /** When the last recoveries were (transport clock), for [outputRecoveryAllowed]. */
    private val outputRecoveryTimes = ArrayDeque<Long>()

    /** The route the file player was last known to sound on; see [privateOutputLost]. */
    private var playingRoute: Set<OutputPort> = emptySet()

    /** The playback category and activation are both lazy: browsing must not interrupt other audio. */
    private var audioSessionConfigured: Boolean = false
    private var audioSessionActive: Boolean = false

    /**
     * Uptime of the last play/pause the *system* performed for us.
     *
     * One press of an AirPod arrives twice: as an audio-session interruption and
     * as a remote toggle. Absolute commands (play, pause) are idempotent and
     * survive that, but a bare toggle would undo whatever the interruption just
     * did — pressing pause would keep playing, pressing play would stay paused.
     * The toggle therefore ignores anything that lands in the same instant.
     */
    private var lastSystemTransportChange: Double = 0.0

    /** See the Android controller: read-then-append must be one atomic step. */
    private val appendMutex = Mutex()

    /** Invalidates a SMART result whenever the queue or its candidate universe is replaced. */
    private var queueGeneration: Long = 0L

    /** See [NowPlaying.queueId]. */
    private var queueId = 0L

    /** See Android: policy may change while launch restore has not installed its queue yet. */
    private var smartFutureInvalidationPending: Boolean = false

    private var tickerJob: Job? = null

    /** Last values pushed to the lock screen, to keep the ticker off that path. */
    private var lastInfoTrackId: String? = null
    private var lastInfoPlaying: Boolean? = null

    /** Bounded to tracks that have actually reached the playhead. */
    private val realArtworkIds = mutableSetOf<String>()
    private val coverTiles = mutableMapOf<Boolean, UIImage>()
    private val fallbackArtworkInFlight = mutableSetOf<String>()
    private val artworkCache = mutableMapOf<String, UIImage>()
    private val artworkOrder = ArrayDeque<String>()

    init {
        // LatentJam implements repeat itself so it can apply the same queue semantics to imported
        // files and protected Music-library items. `Default` would inherit the user's Music.app
        // preference and can loop a one-item native queue without ever notifying us it ended.
        mediaPlayer.repeatMode = MPMusicRepeatMode.MPMusicRepeatModeNone
        wireAudioSessionObservers()
        wireMediaPlayer()
        wireRemoteCommands()
    }

    override suspend fun setSmartLibrary(tracks: List<TrackDescriptor>): Unit =
        withContext(Dispatchers.Main) {
            // Eligibility is part of a pending chooser's input even when pruning leaves the visible
            // queue unchanged, so invalidate before publishing the replacement universe.
            queueGeneration++
            smartLibrary = tracks.distinctBy { it.id }
            smartLibrarySupplied = true
            if (mode == ShuffleMode.SMART && queue.isNotEmpty()) {
                queue = retainEligibleSmartTail(
                    queue = queue,
                    currentIndex = queueIndex,
                    eligibleIds = smartLibrary.mapTo(HashSet()) { it.id },
                    smartOwned = ::isSmartOwned,
                )
                pushState()
                appendSmartNextIfNeeded()
            }
        }

    override suspend fun setSmartQueueLength(length: Int): Unit = withContext(Dispatchers.Main) {
        val sanitized = length.coerceIn(1, MAX_SMART_LOOKAHEAD)
        if (smartLookahead != sanitized) {
            smartLookahead = sanitized
            queueGeneration++
        }
        appendSmartNextIfNeeded()
    }

    /** Whether SMART put this row into the queue: only those have one of its marks. */
    private fun isSmartOwned(id: TrackId): Boolean = id in smartPlanPositions || id in smartContinuationIds

    /** Takes SMART's own unplayed rows out of [queue]; every one is after the playhead, so the index holds. */
    private fun dropSmartFuture() {
        val rows = queue
        val dropped = smartFutureRowsToDrop(
            ids = rows.map { it.id.value },
            currentRowIndex = queueIndex,
            smartOwned = { isSmartOwned(TrackId(it)) },
            queuedByHand = { startLedger.isQueuedByHand(TrackId(it)) },
        ).toSet()
        queue = rows.filterIndexed { index, _ -> index !in dropped }
    }

    override suspend fun invalidateSmartFuture(): Unit = withContext(Dispatchers.Main) {
        // Reject a suspended chooser result before pruning the old policy's unplayed plan. The
        // current backend remains loaded because history and the current row are left untouched.
        queueGeneration++
        smartFutureInvalidationPending = true
        if (mode != ShuffleMode.SMART || queue.isEmpty()) return@withContext
        dropSmartFuture()
        if (queueIndex !in queue.indices) queueIndex = 0
        smartFutureInvalidationPending = false
        pushState()
        appendSmartNextIfNeeded()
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
    ): Unit =
        withContext(Dispatchers.Main) {
            if (tracks.isEmpty()) return@withContext
            // A change still waiting for its fade happens first, on the queue it was asked for.
            flushChangesBeforeLoad()
            pendingAdvance.invalidate()
            val previousQueue = queue
            val previousContinuations = smartContinuationIds.toSet()
            val previousPlanPositions = this@IosPlaybackController.smartPlanPositions.toMap()
            val previousRemovals = smartRemovedIds.toSet()
            val previousPool = pool
            val previousIndex = queueIndex
            val previousPositionMs = positionMs()
            val wasPlaying = playing
            val start = startIndex.coerceIn(0, tracks.lastIndex)
            awaitingRestore.clear()
            pool = tracks
            // These are new user-selected rows, even if their ids were in the previous queue.
            smartContinuationIds.clear()
            this@IosPlaybackController.smartPlanPositions.apply {
                clear()
                putAll(smartPlanPositions)
            }
            smartRemovedIds.clear()
            // A new queue is a new request: rows that refused to start under the old one get their
            // chance again instead of being skipped by the recovery chain.
            mediaStartRefusedIds.clear()

            // A curated start keeps its rows in order; SMART continues after the last one.
            if (mode == ShuffleMode.SMART && keepOrderInSmart) {
                queue = tracks
                queueIndex = start
                smartFutureInvalidationPending = false
            } else when (mode) {
                // SMART owns its queue: begin with the tapped track alone and let
                // the chooser build the path forward from it.
                ShuffleMode.SMART -> {
                    queue = listOf(tracks[start])
                    queueIndex = 0
                    // A newly seeded queue has no future planned under an earlier policy.
                    smartFutureInvalidationPending = false
                }
                ShuffleMode.ON -> {
                    val started = tracks[start]
                    queue = listOf(started) + tracks.filter { it.id != started.id }.shuffled()
                    queueIndex = 0
                }
                ShuffleMode.OFF -> {
                    queue = tracks
                    queueIndex = start
                }
            }
            queueGeneration++
            val previousQueueId = queueId++
            val requestedIndex = queueIndex
            var loaded = loadPlayableFrom(
                startIndex = requestedIndex,
                direction = 1,
                autoPlay = true,
                wrap = false,
                holdsSession = wasPlaying && previousIndex in previousQueue.indices,
            )
            // The listener chose the requested row; one reached past it because it would not open
            // was chosen by nobody.
            if (loaded) {
                // The rows the listener queued by hand belonged to the queue this one replaced.
                startLedger.forgetQueued()
                beginStart(StartCause.USER_PICK.takeIf { queueIndex == requestedIndex })
            }
            // A failed replacement must not leave the old backend sounding under the new queue.
            // If there was a valid prior selection, reload it and its position instead of claiming
            // an unreadable row from the requested collection.
            if (!loaded && previousIndex in previousQueue.indices) {
                queue = previousQueue
                smartContinuationIds.clear()
                smartContinuationIds.addAll(previousContinuations)
                this@IosPlaybackController.smartPlanPositions.apply {
                    clear()
                    putAll(previousPlanPositions)
                }
                smartRemovedIds.addAll(previousRemovals)
                pool = previousPool
                queueGeneration++
                queueId = previousQueueId
                loaded = restorePreviousPlayback(
                    previousIndex = previousIndex,
                    previousPositionMs = previousPositionMs,
                    wasPlaying = wasPlaying,
                )
            }
            pushState()
            if (loaded) appendSmartNextIfNeeded()
        }

    override suspend fun togglePlayPause(): Unit = withContext(Dispatchers.Main) {
        changeFades.flush()
        pendingAdvance.invalidate()
        if (queue.isEmpty()) return@withContext
        if (playing) {
            interruption.callOff()
            fadeOutAndPause()
            playing = false
        } else {
            playing = playActiveBackend(fadeIn = true)
            if (!playing) deactivateAudioSession()
        }
        updateTicker()
        pushState()
    }

    override suspend fun pause(): Unit = withContext(Dispatchers.Main) {
        changeFades.flush()
        pendingAdvance.invalidate()
        // Also with the music already silenced by a call: it must not come back afterwards.
        interruption.callOff()
        if (queue.isEmpty()) return@withContext
        if (!playing) {
            // Apple's player resumes by itself after an interruption, unless it is told to pause.
            if (
                activeBackend == PlaybackBackend.MEDIA_LIBRARY &&
                mediaPlayer.playbackState == MPMusicPlaybackState.MPMusicPlaybackStateInterrupted
            ) {
                mediaPlayer.pause()
            }
            return@withContext
        }
        fadeOutAndPause()
        playing = false
        updateTicker()
        pushState()
    }

    /**
     * The sound leaves over [TRANSPORT_FADE_OUT_MS], then the backend pauses and the session
     * lets go. The state says paused at once. Only the file backend has a mixer to ride; the
     * music-library player pauses as it always did.
     */
    private fun fadeOutAndPause() {
        transportFadeJob?.cancel()
        if (activeBackend != PlaybackBackend.FILE) {
            pauseActiveBackend()
            deactivateAudioSession()
            return
        }
        transportFade.beginPause(transportTimeMs())
        audioEngine.setTransportGain(transportFade.gainAt(transportTimeMs()))
        transportFadeJob = mainScope.launch {
            while (true) {
                audioEngine.setTransportGain(transportFade.gainAt(transportTimeMs()))
                if (!transportFade.active) break
                delay(TRANSPORT_FADE_TICK_MS)
            }
            pauseBackendNow()
            deactivateAudioSession()
            resetTransportFade()
            // The node advanced during the fade after the ticker stopped. Publish its actual
            // paused position, including to the lock screen, instead of leaving it 160 ms behind.
            invalidateNowPlayingInfo()
            pushState()
        }
    }

    private fun fadeInAfterStart() {
        transportFadeJob?.cancel()
        transportFadeJob = mainScope.launch {
            while (true) {
                audioEngine.setTransportGain(transportFade.gainAt(transportTimeMs()))
                if (!transportFade.active) break
                delay(TRANSPORT_FADE_TICK_MS)
            }
            transportFadeJob = null
        }
    }

    private fun transportTimeMs(): Long = (uptimeSeconds() * 1000).toLong()

    /**
     * What is waiting runs now ([ManualChangeFades.flush]) and the load that follows takes over the
     * sound at full gain: no arrival is coming for the change's silence, which would otherwise hold
     * through the load ([resetTransportFade]) and leave the new queue at the out-fade's level.
     */
    private suspend fun flushChangesBeforeLoad() {
        changeFades.flush()
        if (transportFade.changePending) transportFade.reset()
    }

    private fun resetTransportFade() {
        transportFadeJob?.cancel()
        transportFadeJob = null
        // A manual change holds its silence through the load until its own arrival.
        if (transportFade.changePending) return
        transportFade.reset()
        audioEngine.setTransportGain(1f)
    }

    override suspend fun next(): Unit = withContext(Dispatchers.Main) {
        if (queue.isEmpty()) return@withContext
        pendingAdvance.invalidate()
        // During an overlap the next track is already sounding: carry on from there. The outgoing
        // track leaves over the change's fade instead of stopping mid-waveform; a paused overlap
        // promotes at once.
        if (!changeFades.pending && overlap?.let { it.started && repeat != RepeatMode.ONE } == true) {
            runChange(ManualChange.TRACK) {
                if (overlap?.let { it.started && repeat != RepeatMode.ONE } == true && promoteOverlap(StartCause.SKIP_NEXT)) {
                    return@runChange
                }
                skipToNext()
            }
            return@withContext
        }
        if (queueIndex in 0 until queue.lastIndex) {
            // Planning may suspend on inference or another append. A known successor can sound
            // immediately; replenish its future after the skip, matching the Android transport.
            runChange(ManualChange.TRACK) { skipToNext() }
        } else {
            // The next row is still being planned: the music plays on meanwhile, not a silence —
            // a change still waiting runs and its sound comes back, rather than held for an arrival
            // the load that follows would never bring.
            changeFades.settle()
            pendingAdvance.afterPlanning(plan = ::appendSmartNextIfNeeded) { advance(StartCause.SKIP_NEXT) }
        }
    }

    /**
     * A Next queued behind a change decides here, when it runs, not at the press: the change before
     * it (a pick of the last row, an earlier Next) may have reached the tail, and then this Next
     * waits for planning or wraps like an immediate one. Launched, not awaited, so the change's
     * fade-in does not wait on planning; undispatched, so the fence's revision is taken now and a
     * transport action after this drain still supersedes it.
     */
    private fun skipToNext() {
        if (queueIndex in 0 until queue.lastIndex) {
            advance(StartCause.SKIP_NEXT)
            mainScope.launch { appendSmartNextIfNeeded() }
        } else {
            mainScope.launch(start = CoroutineStart.UNDISPATCHED) {
                pendingAdvance.afterPlanning(plan = ::appendSmartNextIfNeeded) { advance(StartCause.SKIP_NEXT) }
            }
        }
    }

    override suspend fun previous(): Unit = withContext(Dispatchers.Main) {
        pendingAdvance.invalidate()
        if (queue.isEmpty()) return@withContext
        // Decided at the press, as on Android: the change runs after its fade-out, and a press in the last moments
        // before "restart instead" took hold was carried over that line by the fade and restarted the track. Only
        // for the first change of a batch: behind a Next or a pick still fading, the track this press will meet is
        // not the one sounding now, and its place is read when the change runs.
        val now = positionMs()
        val restarts = previousPlaybackQueueIndex(queue.size, queueIndex, now, repeat) == queueIndex
        val pressedAtMs = now.takeUnless { changeFades.pending }
        runChange(if (restarts) ManualChange.SEEK else ManualChange.TRACK) { skipToPrevious(pressedAtMs) }
    }

    private fun skipToPrevious(pressedAtMs: Long?) {
        if (queue.isEmpty()) return
        val previousIndex = queueIndex
        val previousPositionMs = positionMs()
        val wasPlaying = playing
        val targetIndex = previousPlaybackQueueIndex(queue.size, queueIndex, pressedAtMs ?: previousPositionMs, repeat)
        if (targetIndex < 0) return
        // Player-standard: restart the track unless you are already at its start.
        if (targetIndex == previousIndex) {
            seekActiveBackend(0L)
            invalidateNowPlayingInfo()
        } else {
            val loaded = loadPlayableFrom(
                startIndex = targetIndex,
                direction = -1,
                autoPlay = wasPlaying,
                wrap = repeat == RepeatMode.ALL,
                holdsSession = wasPlaying,
            )
            if (loaded) beginStart(StartCause.SKIP_PREVIOUS.takeIf { queueIndex == targetIndex })
            if (!loaded) {
                restorePreviousPlayback(previousIndex, previousPositionMs, wasPlaying)
            }
        }
        pushState()
    }

    override suspend fun seekTo(positionMs: Long): Unit = withContext(Dispatchers.Main) {
        pendingAdvance.invalidate()
        runChange(ManualChange.SEEK) {
            seekActiveBackend(positionMs)
            // iOS extrapolates the lock-screen position from the playback rate, so a
            // seek it was not told about leaves the lock screen counting from the old
            // position for the rest of the track.
            invalidateNowPlayingInfo()
            pushState()
        }
    }

    override suspend fun playAt(queueIndex: Int): Unit = withContext(Dispatchers.Main) {
        if (queueIndex !in queue.indices) return@withContext
        // A picked row names its row: it still means that row after playback moved on by itself.
        // The queue may change while the outgoing song fades (a removal, a scan, a shuffle press), so the
        // row is found again by its track, as Android's session does.
        val picked = queue[queueIndex].id
        runChange(ManualChange.TRACK, survivesAutoAdvance = true) {
            nearestRow(queue.size, queueIndex) { queue[it].id == picked }?.let { pickRow(it) }
        }
    }

    /**
     * Playback moved on by itself while a change waited for its silence: Next, Previous and a seek
     * were asked of the track that has since ended, so they are dropped — as Android's transport
     * fades do — instead of skipping or seeking the track that followed.
     */
    private var autoAdvancedDuringChange = false

    /**
     * The system paused (route gone, interruption) while a change waited for its silence: a picked
     * row then loads paused instead of starting again on the speaker or against the call.
     */
    private var systemPausedDuringChange = false

    private suspend fun runChange(
        change: ManualChange,
        survivesAutoAdvance: Boolean = false,
        action: suspend () -> Unit,
    ) {
        if (!changeFades.pending) {
            autoAdvancedDuringChange = false
            systemPausedDuringChange = false
        }
        changeFades.run(change) {
            // The press that is dropped here had superseded the move of the track that ended meanwhile.
            if (survivesAutoAdvance || !autoAdvancedDuringChange) action() else moveOnFromEnd()
        }
    }

    private suspend fun pickRow(queueIndex: Int) {
        if (queueIndex !in queue.indices) return
        val previousIndex = this@IosPlaybackController.queueIndex
        val previousPositionMs = positionMs()
        val wasPlaying = playing
        val loaded = loadPlayableFrom(
            startIndex = queueIndex,
            direction = 1,
            autoPlay = !systemPausedDuringChange,
            wrap = false,
            holdsSession = wasPlaying && !systemPausedDuringChange && previousIndex in queue.indices,
        )
        if (loaded) {
            beginStart(StartCause.USER_PICK.takeIf { this@IosPlaybackController.queueIndex == queueIndex })
        }
        if (!loaded && previousIndex in queue.indices) {
            restorePreviousPlayback(previousIndex, previousPositionMs, wasPlaying)
        }
        pushState()
        // Not awaited: this runs inside the pick's change, whose fade-in waits for it, and planning
        // the rows after it (up to 20 choices, a cold ranker load) would keep the picked song silent.
        if (this@IosPlaybackController.queueIndex >= 0) mainScope.launch { appendSmartNextIfNeeded() }
    }

    override suspend fun cycleRepeatMode(): RepeatMode = withContext(Dispatchers.Main) {
        applyRepeatMode(
            when (repeat) {
                RepeatMode.OFF -> RepeatMode.ALL
                RepeatMode.ALL -> RepeatMode.ONE
                RepeatMode.ONE -> RepeatMode.OFF
            },
        )
    }

    private fun applyRepeatMode(requested: RepeatMode): RepeatMode {
        if (repeat == requested) {
            syncRemotePlaybackModes()
            return repeat
        }
        repeat = requested
        storeRepeatMode(requested)
        syncRemotePlaybackModes()
        pushState()
        return repeat
    }

    override suspend fun retainQueue(trackIds: Set<TrackId>): Unit = withContext(Dispatchers.Main) {
        if (queue.isEmpty()) return@withContext
        val current = queue.getOrNull(queueIndex)
        val retainedIndex = retainedQueueIndex(queue, queueIndex, trackIds)
        val survivorsBefore = queue.take(queueIndex.coerceIn(0, queue.size)).count { it.id in trackIds }
        val wasPlaying = playing
        val kept = queue.filter { it.id in trackIds }
        // The source may hold a deleted song the queue does not show.
        val source = sourceQueueAfterRetain(pool) { it in trackIds }
        val sourceChanged = source !== pool
        pool = source
        awaitingRestore.removed { it !in trackIds }
        if (kept.size == queue.size) {
            if (sourceChanged) pushState()
            return@withContext
        }
        queue = kept
        queueGeneration++
        if (kept.isEmpty()) {
            interruption.callOff()
            stopBackendsAndClearCurrent()
            pushState()
            return@withContext
        }
        if (current != null && current.id in trackIds) {
            // The playing track survived; only its position in the queue may have shifted.
            queueIndex = retainedIndex
        } else {
            // The current entry was deleted: behave like it ended and move to the track that
            // now occupies its slot, keeping whether we were playing; with none after it, the queue
            // has ended ([rowAfterRemovingCurrent]).
            val after = rowAfterRemovingCurrent(kept.size, survivorsBefore, repeatAll = repeat == RepeatMode.ALL)
            val replacementIndex = after.index
            val goesOn = wasPlaying && after.keepsPlaying
            if (!after.keepsPlaying) interruption.callOff()
            val loaded = loadPlayableFrom(
                startIndex = replacementIndex,
                direction = 1,
                autoPlay = goesOn,
                wrap = false,
                holdsSession = goesOn && replacementIndex > 0,
            )
            if (!loaded && replacementIndex > 0) {
                loadPlayableFrom(
                    startIndex = replacementIndex - 1,
                    direction = -1,
                    autoPlay = goesOn,
                    wrap = false,
                )
            }
            // Nobody chose the row that took the deleted one's place.
            beginStart(cause = null)
        }
        pushState()
    }

    override suspend fun refreshTracks(tracks: List<TrackDescriptor>): Unit = withContext(Dispatchers.Main) {
        if (tracks.isEmpty()) return@withContext
        val updates = tracks.associateBy { it.id }
        val refreshedQueue = refreshedTracks(queue, updates)
        val refreshedPool = refreshedTracks(pool, updates)
        refreshedTracks(smartLibrary, updates)?.let { smartLibrary = it }
        if (refreshedQueue == null && refreshedPool == null) return@withContext
        // The cover URI is content-addressed, so a changed URI is exactly a changed cover.
        val previousUris = (queue + pool).associate { it.id to it.artworkUri }
        refreshedQueue?.let { queue = it }
        refreshedPool?.let { pool = it }
        // Covers are cached by track id: only an edited cover is read again, so a title-only edit
        // does not flash the placeholder on the lock screen.
        tracks.forEach { fresh ->
            if (fresh.id in previousUris && previousUris[fresh.id] != fresh.artworkUri) {
                forgetArtwork(fresh.id.value)
            }
        }
        invalidateNowPlayingInfo()
        pushState()
    }

    private fun forgetArtwork(id: String) {
        artworkCache.remove(id)
        realArtworkIds.remove(id)
        artworkOrder.remove(id)
    }

    override suspend fun playNext(track: TrackDescriptor): Unit = withContext(Dispatchers.Main) {
        val insertAt = (queueIndex + 1).coerceIn(0, queue.size)
        awaitingRestore.queued(track, SourceQueueInsertion.PLAY_NEXT, playerWasEmpty = queue.isEmpty())
        queue = queue.toMutableList().apply { add(insertAt, track) }
        pool = sourceQueueAfterManualInsert(
            source = pool,
            currentId = queue.getOrNull(queueIndex)?.id,
            track = track,
            insertion = SourceQueueInsertion.PLAY_NEXT,
        )
        releaseSmartProvenance(smartPlanPositions, smartContinuationIds, smartRemovedIds, track.id)
        startLedger.queuedByHand(track.id)
        queueGeneration++
        cueIfNothingCurrent()
        pushState()
    }

    override suspend fun addToQueue(track: TrackDescriptor): Unit = withContext(Dispatchers.Main) {
        awaitingRestore.queued(track, SourceQueueInsertion.APPEND, playerWasEmpty = queue.isEmpty())
        queue = queue + track
        pool = sourceQueueAfterManualInsert(
            source = pool,
            currentId = queue.getOrNull(queueIndex)?.id,
            track = track,
            insertion = SourceQueueInsertion.APPEND,
        )
        releaseSmartProvenance(smartPlanPositions, smartContinuationIds, smartRemovedIds, track.id)
        startLedger.queuedByHand(track.id)
        queueGeneration++
        cueIfNothingCurrent()
        pushState()
    }

    override suspend fun appendSmartPlan(
        tracks: List<TrackDescriptor>,
        smartPlanPositions: Map<TrackId, Int>,
    ): Unit = withContext(Dispatchers.Main) {
        if (queue.isEmpty() || tracks.isEmpty()) return@withContext
        for (track in tracks) {
            queue = queue + track
            pool = sourceQueueAfterManualInsert(
                source = pool,
                currentId = queue.getOrNull(queueIndex)?.id,
                track = track,
                insertion = SourceQueueInsertion.APPEND,
            )
            releaseSmartProvenance(
                this@IosPlaybackController.smartPlanPositions,
                smartContinuationIds,
                smartRemovedIds,
                track.id,
            )
            smartPlanPositions[track.id]?.let { this@IosPlaybackController.smartPlanPositions[track.id] = it }
        }
        queueGeneration++
        pushState()
    }

    override suspend fun moveQueueItem(from: Int, to: Int): Unit = withContext(Dispatchers.Main) {
        if (from !in queue.indices || to !in queue.indices || from == to) return@withContext
        if (movedTowardPlayhead(from, to, queueIndex.takeIf { it in queue.indices })) {
            startLedger.queuedByHand(queue[from].id)
        }
        queue = queue.toMutableList().apply { add(to, removeAt(from)) }
        queueGeneration++
        // The current entry is tracked by index; arithmetic (not id search) keeps the right one
        // anchored even when the same track sits in the queue twice.
        queueIndex = when {
            queueIndex == from -> to
            from < queueIndex && to >= queueIndex -> queueIndex - 1
            from > queueIndex && to <= queueIndex -> queueIndex + 1
            else -> queueIndex
        }
        pool = sourceQueueAfterVisibleReorder(pool, queue, mode)
        pushState()
    }

    override suspend fun removeQueueItem(index: Int): Unit = withContext(Dispatchers.Main) {
        if (index !in queue.indices) return@withContext
        val removed = queue[index]
        val wasCurrent = index == queueIndex
        val wasPlaying = playing
        queue = queue.toMutableList().apply { removeAt(index) }
        queueGeneration++
        recordSmartRemoval(smartRemovedIds, removed.id)
        if (queue.none { it.id == removed.id }) {
            pool = pool.filter { it.id != removed.id }
            startLedger.unqueued(removed.id)
            awaitingRestore.removed { it == removed.id }
        }
        when {
            queue.isEmpty() -> {
                interruption.callOff()
                stopBackendsAndClearCurrent()
            }
            wasCurrent -> {
                // Behave like the track ended: the next track now occupies this slot, keeping
                // whether we were playing — the same contract as retainQueue's deletion path. With no
                // track after it the queue has ended ([rowAfterRemovingCurrent]).
                val after = rowAfterRemovingCurrent(queue.size, survivorsBefore = index, repeatAll = repeat == RepeatMode.ALL)
                val startIndex = after.index
                val goesOn = wasPlaying && after.keepsPlaying
                if (!after.keepsPlaying) interruption.callOff()
                val loaded = loadPlayableFrom(
                    startIndex = startIndex,
                    direction = 1,
                    autoPlay = goesOn,
                    wrap = false,
                    holdsSession = goesOn && startIndex > 0,
                )
                if (!loaded && startIndex > 0) {
                    loadPlayableFrom(
                        startIndex = startIndex - 1,
                        direction = -1,
                        autoPlay = goesOn,
                        wrap = false,
                    )
                }
                beginStart(cause = null)
            }
            index < queueIndex -> queueIndex--
        }
        pushState()
    }

    /**
     * Makes the first queued track current when the queue was empty.
     *
     * Without this, queueing onto an empty queue leaves [queueIndex] at -1 while
     * the queue holds a track — a state [NowPlaying] has no way to describe, and
     * one the transport would render as "nothing playing" over a full queue. The
     * track is cued, not started: queueing is not a request to play.
     */
    private fun cueIfNothingCurrent() {
        if (queueIndex < 0 && queue.isNotEmpty()) {
            if (loadPlayableFrom(startIndex = 0, direction = 1, autoPlay = false, wrap = false)) {
                beginStart(cause = null)
            }
        }
    }

    override suspend fun cycleShuffleMode(): ShuffleMode = withContext(Dispatchers.Main) {
        applyShuffleMode(mode.next(smartAvailable))
    }

    override suspend fun setShuffleMode(mode: ShuffleMode): Unit = withContext(Dispatchers.Main) {
        // SMART is not a mode while it is switched off: a saved or requested one becomes plain order.
        applyShuffleMode(mode.allowed(smartAvailable))
    }

    /** False while SMART is switched off in settings; read and written on the main thread only. */
    private var smartAvailable = true

    override fun setSmartAvailable(available: Boolean) {
        mainScope.launch {
            smartAvailable = available
            // A queue in SMART goes on in plain order with what it already holds.
            if (!available && mode == ShuffleMode.SMART) applyShuffleMode(ShuffleMode.OFF)
        }
    }

    override suspend fun restoreQueue(
        tracks: List<TrackDescriptor>,
        startIndex: Int,
        positionMs: Long,
        sourceTracks: List<TrackDescriptor>?,
        smartContinuationIds: Set<TrackId>,
        smartPlanPositions: Map<TrackId, Int>,
    ): Unit = withContext(Dispatchers.Main) {
        if (tracks.isEmpty()) return@withContext
        // A song tapped since the caller looked is playing: it wins over a paused restore, as on Android.
        if (playing) return@withContext
        flushChangesBeforeLoad()
        pendingAdvance.invalidate()
        val restorePlan = playbackResumePlan(
            tracks, startIndex, sourceTracks, smartContinuationIds, smartPlanPositions,
        )
        // The live queue and canonical source are independent on resume: SMART's saved future is
        // restored exactly, while leaving SMART can still reconstruct the originating playlist.
        // What Play next and Add to queue put into the empty player joins it instead of being dropped.
        val queued = awaitingRestore.take()
        val savedCurrent = restorePlan.liveQueue.getOrNull(restorePlan.currentIndex)?.id
        pool = sourceWithHandQueued(restorePlan.sourceQueue, savedCurrent, queued)
        queue = restorePlan.liveQueue.withHandQueued(restorePlan.currentIndex, queued) { it }
        this@IosPlaybackController.smartContinuationIds.apply {
            clear()
            addAll(restorePlan.smartContinuationIds)
        }
        this@IosPlaybackController.smartPlanPositions.apply {
            clear()
            putAll(restorePlan.smartPlanPositions)
        }
        // A resume installs a new queue, so the removals booked against the old one go with it —
        // exactly as Android's restoreQueue does. Restored rows were never removed from this queue.
        smartRemovedIds.clear()
        startLedger.forgetQueued()
        for ((track) in queued) {
            releaseSmartProvenance(
                this@IosPlaybackController.smartPlanPositions,
                this@IosPlaybackController.smartContinuationIds,
                smartRemovedIds,
                track.id,
            )
            startLedger.queuedByHand(track.id)
        }
        // Same for the rows whose start failed: none of them is this queue's row.
        mediaStartRefusedIds.clear()
        queueIndex = restorePlan.currentIndex
        queueGeneration++
        queueId++
        val refillAfterPendingInvalidation = mode == ShuffleMode.SMART &&
            smartFutureInvalidationPending
        if (refillAfterPendingInvalidation) {
            dropSmartFuture()
            smartFutureInvalidationPending = false
            // Rebuild before opening audio so an unreadable saved current row may recover into the
            // newly planned tail just like an ordinary resume recovers into its saved future.
            val itemGeneration = playbackItemGeneration
            appendSmartNextIfNeeded()
            // Planning suspends; a track the listener started meanwhile is theirs to keep.
            if (playbackItemGeneration != itemGeneration) return@withContext
        }
        // Paused is the whole point: the session reappears, nothing sounds until asked.
        val requestedIndex = queueIndex
        val loaded = loadPlayableFrom(
            startIndex = requestedIndex,
            direction = 1,
            autoPlay = false,
            wrap = false,
        )
        // How the saved row first began belongs to the run that played it; resuming is not a cause.
        if (loaded) beginStart(cause = null)
        // A resume position belongs only to the saved row, never to a later row selected because
        // the saved file disappeared between launches.
        if (loaded && queueIndex == requestedIndex && positionMs > 0) {
            seekActiveBackend(positionMs)
            invalidateNowPlayingInfo()
        }
        pushState()
        if (mode == ShuffleMode.SMART && !refillAfterPendingInvalidation) {
            // Close the same setSmartLibrary/restore ordering race as Android. Full saved queues
            // are untouched; only a short tail asks the current chooser to top up.
            mainScope.launch { appendSmartNextIfNeeded() }
        }
    }

    private suspend fun applyShuffleMode(requested: ShuffleMode): ShuffleMode {
        if (mode == requested) {
            syncRemotePlaybackModes()
            return mode
        }
        // Invalidate an inference started under the previous mode before it can publish.
        pendingAdvance.invalidate()
        queueGeneration++
        // SMART's queue is one it builds, and leaving it brings the source back; shuffle only orders the same rows.
        if (mode == ShuffleMode.SMART || requested == ShuffleMode.SMART) queueId++
        mode = requested
        val current = queue.getOrNull(queueIndex)
        var topUpSmartQueue = false
        when (mode) {
            ShuffleMode.OFF -> if (current != null) {
                // Back to source order without changing the logical current. A manual/SMART item
                // may not exist in the source; keep it at the playhead instead of coercing the
                // missing lookup to source index zero while its audio continues.
                val ordered = sourceOrderKeepingCurrent(source = pool, current = current)
                smartContinuationIds.retainAll(setOf(current.id))
                smartPlanPositions.keys.retainAll(setOf(current.id))
                queue = ordered.tracks
                queueIndex = ordered.currentIndex
            }
            ShuffleMode.ON -> if (current != null && pool.isNotEmpty()) {
                smartContinuationIds.retainAll(setOf(current.id))
                smartPlanPositions.keys.retainAll(setOf(current.id))
                queue = listOf(current) + (pool.filter { it.id != current.id }).shuffled()
                queueIndex = 0
            }
            ShuffleMode.SMART -> {
                // Drop the pre-planned tail; the chooser decides the path now. Of the rows above the playhead only
                // the last few can have just played ([smartRetainedHistory]): a row tapped deep in a list has the
                // list above it, and kept as history those rows could not be recommended in this queue.
                val history = smartRetainedHistory(queue, queueIndex, RECENT_WINDOW)
                if (history.isNotEmpty()) {
                    queue = history
                    queueIndex = history.lastIndex
                }
                // The rows ahead are gone, and with them what the listener queued there by hand; see Android.
                startLedger.forgetQueued()
                smartFutureInvalidationPending = false
                topUpSmartQueue = true
            }
        }
        syncRemotePlaybackModes()
        pushState()
        // iOS already retains its loaded native item for every queue transformation. Keep model
        // planning out of the mode-button path as well so the UI/remote state changes immediately.
        if (topUpSmartQueue) mainScope.launch { appendSmartNextIfNeeded() }
        // A track that ended while the old mode still planned goes on to the next row of the new queue.
        moveOnFromEnd()
        return mode
    }

    /** Main-thread only. Serialised — see [appendMutex]. */
    private suspend fun appendSmartNextIfNeeded() = appendMutex.withLock { appendSmartNext() }

    private suspend fun appendSmartNext() {
        if (mode != ShuffleMode.SMART) return
        if (queue.isEmpty()) return

        var appended = false
        // Each pass appends exactly one item, so the shortfall shrinks by one and at
        // most [smartLookahead] passes are ever needed; the counter caps it regardless.
        var guard = smartLookahead
        while (
            guard-- > 0 &&
            smartQueueNeedsTopUp(queue.size, queueIndex, smartLookahead)
        ) {
            val tailIndex = queue.lastIndex
            val seed = queue[tailIndex]
            val commitGuard = SmartAppendGuard(
                queueGeneration = queueGeneration,
                queueSize = queue.size,
                tailId = seed.id,
            )
            val recentIds = (maxOf(0, tailIndex - RECENT_WINDOW) until tailIndex)
                .map { queue[it].id }
            // Everything already queued is off the table, not just the recent window:
            // a track appended twice would play twice in one sitting, and the queue
            // would show two rows claiming the same identity. So is every track the
            // listener removed from this queue.
            val queued = queue.mapTo(HashSet()) { it.id }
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
            // SMART must never present a random row as a recommendation — but abstaining must
            // not end the session either. A continuation keeps playing under its own label, in
            // small batches, so the next transition can hand the walk back to the recommender.
            val continuation = when {
                recommended != null -> null
                !smartMayContinue(
                    queueSize = queue.size,
                    currentIndex = queueIndex,
                    isContinuation = { index -> queue[index].id in smartContinuationIds },
                ) -> null
                else -> awaitPlaybackRecommendation { chooser.continuation(seed, recentIds, candidates) }
            }
            val chosen = recommended?.track ?: continuation ?: break
            // Inference suspends. Another coroutine may have replaced the queue, switched modes,
            // manually edited its tail, or refreshed eligibility while the chooser was working.
            if (
                !canCommitSmartAppend(
                    mode = mode,
                    queueGeneration = queueGeneration,
                    queue = queue,
                    guard = commitGuard,
                    chosenId = chosen.id,
                )
            ) {
                recommended?.let { chooser.declined(it.track.id) }
                // Only after a change: the same queue would be given the same answer.
                if (
                    queueGeneration != commitGuard.queueGeneration &&
                    smartTopUpStartsAnew(mode, queue.size, queueIndex)
                ) {
                    guard = smartLookahead
                    continue
                }
                break
            }
            queue = queue + chosen
            if (continuation != null) smartContinuationIds += chosen.id
            recordSmartPlanPosition(smartPlanPositions, chosen.id, recommended)
            queueGeneration++
            appended = true
        }
        if (appended) pushState()
    }

    /**
     * Moves to the next queue entry, honouring [repeat] at the end of the queue.
     *
     * Entries that will not open are skipped rather than stalled on: a file the
     * user deleted between the scan and now would otherwise leave the transport
     * showing a track the player never loaded, with the audio stopped.
     *
     * [cause] is why playback moved on: the track ended, or the listener pressed Next.
     */
    private fun advance(cause: StartCause) {
        val wasPlaying = playing
        val previousIndex = queueIndex
        val previousPositionMs = positionMs()
        val startIndex = queueIndex + 1
        val wrap = repeat == RepeatMode.ALL
        if (playbackQueueTraversal(queue.size, startIndex, direction = 1, wrap = wrap).isEmpty()) {
            // A Next pressed after the track had ended took the place of its move, and stops as that would have.
            if (!stopsWithNothingAhead(cause) && !pendingAdvance.owesMoveFrom(playbackItemGeneration)) return
            // The end was acted on and there is nothing after it: the next Play starts this track again.
            endedItemGeneration = NO_ENDED_ITEM
            pauseActiveBackend()
            playing = false
            deactivateAudioSession()
            updateTicker()
            pushState()
            return
        }
        val loaded = loadPlayableFrom(
            startIndex = startIndex,
            direction = 1,
            autoPlay = wasPlaying,
            wrap = wrap,
        )
        if (loaded) beginStart(startCauseAfterMove(previousIndex, queueIndex, cause))
        if (!loaded && previousIndex in queue.indices) {
            // Every candidate was unreadable. Keep the last real row parked rather than publishing
            // whichever dead candidate happened to be tried last.
            restorePreviousPlayback(previousIndex, parkedPositionMs(cause, previousPositionMs), wasPlaying = false)
        }
        pushState()
    }

    /**
     * Main-thread only. Records how the row just loaded at the playhead began. Restoring the row a
     * failed replacement displaced does not call this: that play continues with its own start.
     */
    private fun beginStart(cause: StartCause?) {
        queue.getOrNull(queueIndex)?.let { startLedger.begin(it.id, cause) }
    }

    /**
     * Points the player at [queueIndex], re-scoping the end-of-item observer to
     * the new item as it goes. Anything but [RowLoad.LOADED] when the entry cannot be opened, with why.
     */
    private fun loadCurrentItem(autoPlay: Boolean, holdsSession: Boolean = false): RowLoad {
        pendingAdvance.invalidate()
        // Whatever loads next stops the node, and what was queued on it with it.
        gaplessJoin = null
        cancelOverlap()
        incomingRiseMs = 0L
        incomingRiseFromMs = 0L
        joinedByOverlap = false
        failedOverlaps.clear()
        // A delayed pause belongs to the old native item, including when switching backends.
        resetTransportFade()
        val track = queue.getOrNull(queueIndex) ?: run {
            stopBackendsAfterLoadFailure(releasesSession = !holdsSession)
            return RowLoad.UNREADABLE
        }
        updateNormalizationGain(snap = true)
        // After the look above, which still finds the previous track playing and would settle this one early.
        settledRiseMs = START_UNSETTLED
        // The new file starts at the level its own opening calls for — the fade-in's 0 with smooth
        // transitions on — not at the level the previous track ended on, for the first render.
        audioEngine.setDeckGains(normalizationGain * deckEnvelope(0L, 0L, crossfadeMs, currentFadeEdges(), 0L, false, 0L))
        val isMediaLibraryItem = track.id.value.startsWith(MEDIA_ID_PREFIX)
        val loaded = if (isMediaLibraryItem && track.audioUri == null) {
            loadMediaLibraryItem(track, autoPlay, holdsSession)
        } else {
            val url = track.audioUri?.let { NSURL.URLWithString(it) }
            val file = if (url != null) loadFileItem(url, autoPlay, holdsSession) else RowLoad.UNREADABLE
            // A Music-library song the file graph cannot open plays through Apple's player instead; an output that
            // would not start is no reason to try that one, which needs the same output.
            if (file == RowLoad.LOADED || file == RowLoad.NO_OUTPUT || !isMediaLibraryItem) file
            else loadMediaLibraryItem(track, autoPlay, holdsSession)
        }
        if (loaded != RowLoad.LOADED) {
            stopBackendsAfterLoadFailure(releasesSession = !holdsSession && !loaded.nextRowStarts(autoPlay))
        }
        return loaded
    }

    /** Loads a file after silencing MediaPlayer; [IosAudioEngine] clears itself on failure. [holdsSession]: it is started at once. */
    private fun loadFileItem(url: NSURL, autoPlay: Boolean, holdsSession: Boolean): RowLoad {
        val itemGeneration = ++playbackItemGeneration
        val notesOutput = fileStartNotesOutput(appPlaying = playing, filePlaying = activeBackend == PlaybackBackend.FILE)
        mediaItemStarted = false
        mediaPlayerStartRequestedAt = null
        // Ignore the stop notification from the backend we are replacing.
        activeBackend = PlaybackBackend.FILE
        mediaPlayer.stop()
        if (autoPlay && !activateAudioSession()) return RowLoad.NO_OUTPUT
        val loaded = audioEngine.load(url, autoPlay) {
            mainScope.launch { onItemEnded(itemGeneration) }
        }
        if (!loaded) {
            return audioEngine.lastLoadFailure
        }
        audioEngine.setOutputSupportsEqualizer(true)
        playing = autoPlay
        if (autoPlay) {
            noteSounding(PlaybackBackend.FILE)
            // The ticker runs on from a Music-library song and does not note it then ([updateTicker]).
            if (notesOutput) playingRoute = currentOutputPorts()
        }
        if (!autoPlay && !holdsSession) deactivateAudioSession()
        updateTicker()
        invalidateNowPlayingInfo()
        return RowLoad.LOADED
    }

    /** Resolves a persistent Music-library ID and cues it in Apple's local player. */
    private fun loadMediaLibraryItem(track: TrackDescriptor, autoPlay: Boolean, holdsSession: Boolean): RowLoad {
        val item = resolveMediaItem(track.id.value) ?: return RowLoad.UNREADABLE
        // Switching from a deeply attenuated local file (<= -6 dB) to a system-played Music library item would jump up
        // to +30 dB because MPMusicPlayerController bypasses the app's output level: cue paused so the listener decides.
        // The level asked about is that of the output in use now, read here and not as it was last noticed. The jump
        // is one for whoever last heard the app's own engine, or nothing yet; after a song Apple's player already
        // played on this same output, the next one is no louder. On another output it is: the speaker had Apple's
        // player at full level, the sensitive pair plugged in since never did.
        audioEngine.refreshOutputRoute()
        var safeAutoPlay = autoPlay && !libraryLoudJumpNow()
        if (safeAutoPlay) {
            if (!activateAudioSession()) return RowLoad.NO_OUTPUT
            // Activating the session is when the system settles the output: asked again about the one it gave. A row
            // that is a jump after all is cued paused below, where the session is given back.
            if (libraryLoudJumpNow()) safeAutoPlay = false
        }

        ++playbackItemGeneration
        audioEngine.stop()
        audioEngine.setOutputSupportsEqualizer(false)
        mediaItemStarted = false
        librarySeen = null
        mediaPlayerStartRequestedAt = null
        mediaPlayer.stop()
        // A one-item native queue is an implementation detail. Never let Music.app's remembered
        // repeat preference consume its end event before the shared queue controller sees it.
        mediaPlayer.repeatMode = MPMusicRepeatMode.MPMusicRepeatModeNone
        mediaPlayer.setQueueWithItemCollection(MPMediaItemCollection(items = listOf(item)))
        activeBackend = PlaybackBackend.MEDIA_LIBRARY
        playing = false
        if (safeAutoPlay) {
            // The Playing notification, not this request, proves the new native item started.
            // Keeping this false closes the window in which a delayed Stopped notification from
            // the queue we just replaced could be mistaken for completion of the new item.
            //
            // The stamp is what reconcileMediaPlayerStart waits out: an item Apple cannot fetch
            // never confirms, and the optimistic flag below would otherwise outlive the sound.
            mediaPlayerStartRequestedAt = uptimeSeconds()
            mediaPlayer.play()
            playing = true
        } else if (!holdsSession) {
            deactivateAudioSession()
        }
        updateTicker()
        invalidateNowPlayingInfo()
        return RowLoad.LOADED
    }

    /**
     * Tries each candidate once; unreadable rows are skipped without ever being published. An audio output that will
     * not start (a call in progress) is no row's fault: the row is cued paused instead ([loadFirstPlayableRow]).
     * The listener is told of each row passed over for its file ([playbackFailures]), unless [report] is false.
     *
     * The audio session is given back where nothing starts, but not between two rows of a scan that starts one: the
     * other app would be told to go on and be cut off again. [holdsSession]: another load follows a scan that finds
     * nothing, or a start follows a paused one, and the caller gives the session back if that comes to nothing.
     */
    private fun loadPlayableFrom(
        startIndex: Int,
        direction: Int,
        autoPlay: Boolean,
        wrap: Boolean,
        report: Boolean = true,
        holdsSession: Boolean = false,
    ): Boolean {
        val loaded = loadFirstPlayableRow(
            candidates = playbackQueueTraversal(queue.size, startIndex, direction, wrap),
            autoPlay = autoPlay,
            load = { candidate, play ->
                queueIndex = candidate
                loadCurrentItem(play, holdsSession)
            },
            unplayable = { candidate, unsupportedFormat ->
                val track = queue.getOrNull(candidate)
                if (report && track != null) {
                    mutablePlaybackFailures.tryEmit(PlaybackFailure(track.id, unsupportedFormat, track.title))
                }
            },
        )
        if (loaded) {
            // Cued paused although a start was wanted: nothing is about to sound.
            if (autoPlay && !playing) deactivateAudioSession()
            return true
        }
        stopBackendsAndClearCurrent(releasesSession = !holdsSession)
        return false
    }

    /** Re-cues the prior real row after a requested replacement proved unreadable. */
    private fun restorePreviousPlayback(
        previousIndex: Int,
        previousPositionMs: Long,
        wasPlaying: Boolean,
    ): Boolean {
        val restored = loadPlayableFrom(
            startIndex = previousIndex,
            direction = 1,
            autoPlay = false,
            wrap = false,
            // Going back to the row that was playing: nothing here was asked for, so nothing is announced.
            report = false,
            holdsSession = wasPlaying,
        )
        if (!restored) {
            deactivateAudioSession()
            return false
        }
        if (queueIndex == previousIndex && previousPositionMs > 0L) {
            seekActiveBackend(previousPositionMs)
        }
        playing = wasPlaying && playActiveBackend()
        if (!playing) deactivateAudioSession()
        updateTicker()
        invalidateNowPlayingInfo()
        return true
    }

    /** Stops both native players while a bounded scan considers another candidate. */
    private fun stopBackendsAfterLoadFailure(releasesSession: Boolean = true) {
        pendingAdvance.invalidate()
        gaplessJoin = null
        ++playbackItemGeneration
        mediaItemStarted = false
        mediaPlayerStartRequestedAt = null
        // Set first so the MediaPlayer stop notification cannot advance the queue being repaired.
        activeBackend = PlaybackBackend.FILE
        audioEngine.stop()
        mediaPlayer.stop()
        resetTransportFade()
        audioEngine.setOutputSupportsEqualizer(true)
        playing = false
        if (releasesSession) deactivateAudioSession()
        updateTicker()
        invalidateNowPlayingInfo()
    }

    private fun stopBackendsAndClearCurrent(releasesSession: Boolean = true) {
        stopBackendsAfterLoadFailure(releasesSession)
        queueIndex = -1
    }

    /**
     * The Music-library song behind [trackId], asked for by its persistent id: one small query, never the whole
     * library read and mapped on the main thread for one row. Nothing is kept between calls, so a song removed from
     * the library is simply not found.
     */
    private fun resolveMediaItem(trackId: String): platform.MediaPlayer.MPMediaItem? {
        val persistentId = mediaLibraryPersistentId(trackId) ?: return null
        val query = MPMediaQuery.songsQuery()
        query.addFilterPredicate(
            MPMediaPropertyPredicate.predicateWithValue(
                NSNumber(unsignedLongLong = persistentId),
                forProperty = MPMediaItemPropertyPersistentID,
            ),
        )
        return query.items?.firstOrNull() as? platform.MediaPlayer.MPMediaItem
    }

    private fun onItemEnded(itemGeneration: Long) {
        val fileBackend = activeBackend == PlaybackBackend.FILE
        // An overlap's outgoing track can end inside a pause's fade, while `playing` already says
        // no but the graph still renders: the next track is sounding, so it takes over all the
        // same, and a resume carries it on instead of restarting the ended one. Only then — an
        // interruption or a route change stops the graph at once, with no fade to finish in.
        val meaning = itemEnd(
            currentItem = isCurrentPlaybackItemGeneration(itemGeneration, playbackItemGeneration),
            playing = playing,
            pauseFading = transportFade.pausePending,
            outputRunning = !fileBackend || audioEngine.running,
            overlapSounding = overlap?.started == true && audioEngine.overlapping,
            // Only the file player can take up a remembered end; a Music-library row moves on as before.
            holdAtEnd = finishingTrack && fileBackend,
        )
        if (meaning == ItemEnd.IGNORE) return
        val heldAtEnd = meaning == ItemEnd.REMEMBER && playing && finishingTrack && fileBackend && audioEngine.running
        // The row has played out. Until playback has moved on from it (another item is then current), a Play must
        // not start it over: see [playActiveBackend]. Only the file player can replay an end.
        if (fileBackend) endedItemGeneration = itemGeneration
        if (heldAtEnd) {
            // The sleep timer's end of track: playback stops on the row that played out, which stays current and
            // remembered as ended, so the next Play moves on to the next track from its start.
            pauseActiveBackend()
            playing = false
            deactivateAudioSession()
            updateTicker()
            invalidateNowPlayingInfo()
            pushState()
            return
        }
        if (meaning == ItemEnd.REMEMBER) return
        // Repeat-one restarts the same track, which a waiting change still means.
        if (changeFades.pending && repeat != RepeatMode.ONE) autoAdvancedDuringChange = true
        if (promoteOverlap(if (repeat == RepeatMode.ONE) StartCause.REPEAT else StartCause.AUTO_ADVANCE)) return
        if (!playing) return
        if (repeat == RepeatMode.ONE) {
            seekActiveBackend(0L)
            playing = playActiveBackend()
            if (playing) beginStart(StartCause.REPEAT)
            if (!playing) deactivateAudioSession()
            updateTicker()
            invalidateNowPlayingInfo()
            pushState()
            return
        }
        pendingAdvance.ended(itemGeneration)
        moveOnFromEnd()
    }

    /**
     * Moves on from the current track if it played out and nothing has moved on from it, once SMART has planned what
     * follows. Asked at the end itself, and again by whatever superseded that request without a load, a seek or a
     * pause of its own: left at that, the player stood silent at the end of the track with its Pause button showing.
     */
    private fun moveOnFromEnd() {
        val itemGeneration = playbackItemGeneration
        if (!pendingAdvance.owesMoveFrom(itemGeneration)) return
        mainScope.launch {
            // A seek, pause, or newer item chosen during inference also supersedes this end.
            pendingAdvance.afterEnd(
                item = itemGeneration,
                stands = { playing && isCurrentPlaybackItemGeneration(itemGeneration, playbackItemGeneration) },
                plan = ::appendSmartNextIfNeeded,
            ) { advance(StartCause.AUTO_ADVANCE) }
        }
    }

    /** Configures and activates only when samples are about to be requested. */
    private fun activateAudioSession(): Boolean {
        // Before every start, also with the session still active (a failed deactivation, a background remote Play):
        // a device plugged in while suspended gets its level before the first sample.
        if (audioSessionActive) {
            interruption.over()
            audioEngine.refreshOutputRoute()
            return true
        }
        val session = AVAudioSession.sharedInstance()
        if (!audioSessionConfigured) {
            // .playback is what makes audio survive the lock screen and ignore the ring/silent
            // switch. The engine already asked for it when it was built, so that the Sound page can
            // name the output before the first play; a category alone takes nothing from another
            // player. It is the activation below, left until samples are about to be requested,
            // that keeps opening the app to browse from stopping someone else's music.
            audioSessionConfigured = session.setCategory(AVAudioSessionCategoryPlayback, null)
            if (!audioSessionConfigured) return false
        }
        audioSessionActive = session.setActive(true, null)
        if (audioSessionActive) {
            // A start that has the audio session is past any interruption. iOS does not always say an interruption
            // ended (the listener came back and pressed Play); left set, the mark made the next change of output,
            // headphones or a car joining, pause the music instead of carrying it on.
            interruption.over()
            audioEngine.refreshOutputRoute()
        } else {
            interruption.playRefused()
            // A Play is the listener's word for the output in use now, not for the one the music was on before.
            playingRoute = currentOutputPorts()
        }
        return audioSessionActive
    }

    /** Returns focus after an explicit pause, terminal end, or failed load. */
    private fun deactivateAudioSession() {
        if (!audioSessionActive) return
        val deactivated = AVAudioSession.sharedInstance().setActive(
            active = false,
            withOptions = AVAudioSessionSetActiveOptionNotifyOthersOnDeactivation,
            error = null,
        )
        if (deactivated) audioSessionActive = false
    }

    /**
     * Mirrors what Media3 gives Android for free (`handleAudioFocus = true` +
     * `setHandleAudioBecomingNoisy(true)`). The AVAudioEngine graph is otherwise
     * deaf to everything the system does behind our back, so a headphone tap or
     * an unplug would silence the audio while the lock screen kept showing a
     * pause button over dead sound — and no way to resume from there.
     *
     * Both handlers force a lock-screen refresh via [invalidateNowPlayingInfo]
     * so the transport always learns the new rate, even when the play flag was
     * already what the change-guard expected.
     *
     * MediaPlayer-backed items are left alone: MPMusicPlayerController raises its
     * own interruption state, already handled in [wireMediaPlayer].
     */
    private fun wireAudioSessionObservers() {
        val center = NSNotificationCenter.defaultCenter
        center.addObserverForName(
            AVAudioSessionInterruptionNotification,
            null,
            NSOperationQueue.mainQueue,
        ) { note -> onAudioInterruption(note) }
        // On the thread that posts it, before any queue hop: a quieter new output gets its level at the next block.
        center.addObserverForName(AVAudioSessionRouteChangeNotification, null, null) { _ ->
            audioEngine.applyQuieterRouteNow()
        }
        center.addObserverForName(
            AVAudioSessionRouteChangeNotification,
            null,
            NSOperationQueue.mainQueue,
        ) { note -> onAudioRouteChange(note) }
        // Suspended, the app hears no route change: the Sound page must show the output in use when it comes back.
        center.addObserverForName(
            UIApplicationWillEnterForegroundNotification,
            null,
            NSOperationQueue.mainQueue,
        ) { _ -> audioEngine.refreshOutputRoute() }
        center.addObserverForName(
            AVAudioSessionMediaServicesWereResetNotification,
            null,
            NSOperationQueue.mainQueue,
        ) { _ -> onMediaServicesReset() }
        // The engine stops itself when the output's format changes (another route, another sample rate) and says
        // so here; nothing but the app starts it again. Launched, never run inside the notification itself.
        center.addObserverForName(
            AVAudioEngineConfigurationChangeNotification,
            null,
            NSOperationQueue.mainQueue,
        ) { _ -> mainScope.launch { recoverFileOutput() } }
    }

    /**
     * Gets the file player going again after the system stopped its graph under it. The track is cued again where it
     * stood, paused; if the app still means to play, it starts again a moment later, unless by then a pause has come
     * (a device that went away, an interruption, the listener), another item was loaded, or the output cannot or must
     * not be taken ([resumeAfterOutputChange]). Whatever fails ends as before this existed: paused, position kept.
     *
     * Safe to call again and from several places (the engine's notice, the playing-state check): one recovery waits
     * at a time, a graph that runs again is left alone, and an output that keeps stopping is given up on
     * ([outputRecoveryAllowed]).
     */
    private fun recoverFileOutput() {
        if (activeBackend != PlaybackBackend.FILE || !audioEngine.cued) return
        if (outputRecoveryJob?.isActive == true) return
        // A load, a seek or a Play since the stop has the graph running again: nothing to mend.
        if (audioEngine.running) return
        val itemGeneration = playbackItemGeneration
        cancelOverlap()
        gaplessJoin = null
        audioEngine.recueAfterSystemStop()
        invalidateNowPlayingInfo()
        if (!playing) {
            pushState()
            return
        }
        val now = transportTimeMs()
        if (!outputRecoveryAllowed(outputRecoveryTimes, now)) {
            pauseFromSystem()
            return
        }
        outputRecoveryTimes.addLast(now)
        while (outputRecoveryTimes.size > OUTPUT_RECOVERY_MAX) outputRecoveryTimes.removeFirst()
        outputRecoveryJob = mainScope.launch {
            delay(OUTPUT_RECOVERY_SETTLE_MS)
            outputRecoveryJob = null
            val decision = resumeAfterOutputChange(
                playing = playing,
                sameItem = playbackItemGeneration == itemGeneration,
                fileBackend = activeBackend == PlaybackBackend.FILE,
                interrupted = interruption.pending,
                otherAudioPlaying = AVAudioSession.sharedInstance().otherAudioPlaying,
                outputReady = audioEngine.outputReady,
                privateOutputLost = privateOutputLost(playingRoute, currentOutputPorts()),
            )
            when (decision) {
                OutputResume.LEAVE -> Unit
                OutputResume.PAUSE -> pauseFromSystem()
                OutputResume.RESUME -> {
                    // A Play in the meantime has it sounding already.
                    if (!audioEngine.running || !audioEngine.playing) {
                        playing = playActiveBackend(fadeIn = true)
                        if (!playing) {
                            pauseFromSystem()
                            return@launch
                        }
                    }
                    playingRoute = currentOutputPorts()
                    updateTicker()
                    invalidateNowPlayingInfo()
                    pushState()
                }
            }
        }
    }

    /** The outputs of the route right now. */
    private fun currentOutputPorts(): Set<OutputPort> =
        AVAudioSession.sharedInstance().currentRoute.outputs.mapNotNullTo(HashSet()) { port ->
            (port as? AVAudioSessionPortDescription)?.let {
                OutputPort(
                    uid = it.UID,
                    builtIn = it.portType == AVAudioSessionPortBuiltInSpeaker || it.portType == AVAudioSessionPortBuiltInReceiver,
                )
            }
        }

    /**
     * Recreates the file graph even while Music.app owns playback: the inactive graph is also
     * invalidated by a media-services reset and will be used by the next imported file.
     * Reopening a local file preserves its playhead. As required by AVAudioSession's reset
     * contract, playback waits for a new user action instead of restarting automatically.
     *
     * A cued file that cannot be reopened — deleted or moved while paused — gives way to another
     * playable row, still paused ([recoverUnreadableRow]). Kept current, the row would have no file
     * behind it, and Play would do nothing until the listener skipped.
     */
    private fun onMediaServicesReset() {
        mainScope.launch {
            audioSessionConfigured = false
            audioSessionActive = false
            interruption.over()
            // The rebuild below is the whole recovery, and it ends paused.
            outputRecoveryJob?.cancel()
            outputRecoveryJob = null
            gaplessJoin = null
            transportFadeJob?.cancel()
            transportFadeJob = null
            transportFade.reset()
            // The rebuild drops the standby player with the rest of the graph.
            cancelOverlap()
            val localPosition = mutableState.value.positionMs.takeIf { activeBackend == PlaybackBackend.FILE }
            val recued = audioEngine.rebuildAfterMediaServicesReset(localPosition)
            if (activeBackend == PlaybackBackend.MEDIA_LIBRARY) mediaPlayer.pause()
            mediaPlayerStartRequestedAt = null
            mediaItemStarted = false
            playing = false
            updateTicker()
            invalidateNowPlayingInfo()
            pushState()
            if (localPosition != null && !recued) recoverUnreadableRow(localPosition)
        }
    }

    /**
     * Moves the playhead off a file row a media services reset could not reopen, staying paused:
     * forward the way [advance] goes, around the queue under repeat all, then back the way
     * [removeQueueItem] falls back, so the queue keeps a current row while any row of it plays. SMART
     * tops its queue up first, as a resume does after replanning, so a queue that ended at the
     * unreadable row has somewhere to go. The same row reopening after all keeps [positionMs].
     */
    private suspend fun recoverUnreadableRow(positionMs: Long) {
        val itemGeneration = playbackItemGeneration
        if (mode == ShuffleMode.SMART) appendSmartNextIfNeeded()
        // Planning suspends; a track the listener started meanwhile is theirs to keep.
        if (playbackItemGeneration != itemGeneration) return
        val unreadableIndex = queueIndex
        if (unreadableIndex !in queue.indices) return
        val wrap = repeat == RepeatMode.ALL
        var loaded = loadPlayableFrom(
            startIndex = unreadableIndex,
            direction = 1,
            autoPlay = false,
            wrap = wrap,
        )
        if (!loaded && !wrap && unreadableIndex > 0) {
            loaded = loadPlayableFrom(
                startIndex = unreadableIndex - 1,
                direction = -1,
                autoPlay = false,
                wrap = false,
            )
        }
        if (loaded && queueIndex != unreadableIndex) {
            beginStart(cause = null)
        } else if (loaded && positionMs > 0L) {
            seekActiveBackend(positionMs)
            invalidateNowPlayingInfo()
        }
        pushState()
    }

    private fun onAudioInterruption(note: NSNotification?) {
        val info = note?.userInfo ?: return
        val type = (info[AVAudioSessionInterruptionTypeKey] as? NSNumber)?.longValue ?: return
        val began = type == AVAudioSessionInterruptionTypeBegan.toLong()
        val option = (info[AVAudioSessionInterruptionOptionKey] as? NSNumber)?.longValue ?: 0L
        val shouldResume =
            option and AVAudioSessionInterruptionOptionShouldResume.toLong() != 0L
        mainScope.launch {
            val fileBackend = activeBackend == PlaybackBackend.FILE
            if (began) {
                // Apple's player is silenced and resumed by the system; only a start refused meanwhile is ours to make.
                interruption.began(
                    playing = fileBackend && playing,
                    pauseFading = fileBackend && transportFade.pausePending,
                )
                if (!fileBackend) return@launch
                // iOS has already deactivated the session, even during a requested pause fade.
                audioSessionActive = false
                if (playing || transportFade.pausePending) pauseFromSystem(deactivateSession = false)
            } else {
                if (!interruption.ended(shouldResume)) return@launch
                // Headphones that went away during the call: the music stays paused instead of coming out of the
                // speaker. A headset may take a moment to return from the call, so the route gets some time first.
                var looks = 0
                while (resumesOnPhoneSpeaker(playingRoute, currentOutputPorts())) {
                    if (++looks > INTERRUPTION_ROUTE_LOOKS) {
                        interruption.callOff()
                        return@launch
                    }
                    delay(INTERRUPTION_ROUTE_LOOK_MS)
                    // A pause, a start or another interruption came meanwhile and decides instead.
                    if (!interruption.due) return@launch
                }
                // A Music-library song never starts by itself where it would be a jump in level (loadMediaLibraryItem).
                audioEngine.refreshOutputRoute()
                if (queue.isNotEmpty() && (activeBackend == PlaybackBackend.FILE || !libraryLoudJumpNow())) {
                    playing = playActiveBackend()
                    cameBackByItself = playing
                    if (!playing) deactivateAudioSession()
                    lastSystemTransportChange = uptimeSeconds()
                    updateTicker()
                    invalidateNowPlayingInfo()
                    pushState()
                }
                interruption.callOff()
            }
        }
    }

    private fun onAudioRouteChange(note: NSNotification?) {
        // The new output's level at once, in this main-queue delivery: the engine keeps rendering through a route
        // change with an unchanged format, and every later hop would play the new device at the old level.
        audioEngine.refreshOutputRoute()
        val reason = (note?.userInfo?.get(AVAudioSessionRouteChangeReasonKey) as? NSNumber)?.longValue
            ?: return
        // Only "the thing I was playing to just vanished" — unplugging headphones
        // or pulling an AirPod. Everything else (new device, category change) is
        // none of our business and would pause on innocuous route reshuffles.
        val oldDeviceGone = reason == AVAudioSessionRouteChangeReasonOldDeviceUnavailable.toLong()
        if (!oldDeviceGone) {
            // The music moves to the new route (a device that joined): it is where it sounds from now on. Not noted
            // for a device that went away, so that [recoverFileOutput] still sees what was lost.
            mainScope.launch {
                if (activeBackend == PlaybackBackend.FILE && playing) playingRoute = currentOutputPorts()
                followLibraryOutput()
            }
            return
        }
        mainScope.launch {
            if (activeBackend == PlaybackBackend.FILE && (playing || transportFade.pausePending)) {
                pauseFromSystem()
            }
        }
    }

    /** Reflect a system-initiated stop and make sure the lock screen agrees. */
    private fun pauseFromSystem(deactivateSession: Boolean = true) {
        if (changeFades.pending) systemPausedDuringChange = true
        pauseActiveBackend()
        playing = false
        if (deactivateSession) deactivateAudioSession()
        lastSystemTransportChange = uptimeSeconds()
        updateTicker()
        invalidateNowPlayingInfo()
        pushState()
    }

    /** Monotonic seconds; unaffected by the wall clock moving. */
    private fun uptimeSeconds(): Double = NSProcessInfo.processInfo.systemUptime

    /**
     * True when the system just moved the transport for us, so a remote toggle
     * arriving now is the second delivery of one physical press, not a new one.
     */
    private fun systemJustChangedTransport(): Boolean =
        uptimeSeconds() - lastSystemTransportChange < DUPLICATE_TRANSPORT_WINDOW_S

    /** Bridges natural completion from the MediaPlayer backend into the shared queue. */
    private fun wireMediaPlayer() {
        mediaPlayer.beginGeneratingPlaybackNotifications()
        NSNotificationCenter.defaultCenter.addObserverForName(
            MPMusicPlayerControllerPlaybackStateDidChangeNotification,
            mediaPlayer,
            NSOperationQueue.mainQueue,
        ) { _ ->
            // The observer is already delivered on the main queue. Handling it synchronously is
            // important: deferring into another coroutine lets a user play request replace the
            // queue before an old Stopped event reads these mutable fields.
            if (activeBackend == PlaybackBackend.MEDIA_LIBRARY) {
                val interruptedAt = libraryInterruptedAt
                libraryInterruptedAt = uptimeSeconds()
                    .takeIf { mediaPlayer.playbackState == MPMusicPlaybackState.MPMusicPlaybackStateInterrupted }
                when (mediaPlayer.playbackState) {
                    MPMusicPlaybackState.MPMusicPlaybackStatePlaying -> {
                        // A Playing state that arrives after the start was called off belongs to the
                        // row we gave up on, not to the replacement (see
                        // reconcileMediaPlayerStart), so it only counts while one is awaited.
                        if (mediaPlayerStartRequestedAt != null || mediaItemStarted) {
                            mediaItemStarted = true
                            // A start that did happen ends the failed-recovery chain: a row that
                            // refused earlier gets its chance again in a later pass.
                            mediaStartRefusedIds.clear()
                            // Nobody asked for this start since the call: Apple's player goes on after it. A start
                            // asked for earlier may still stand unconfirmed.
                            if (!playing) {
                                cameBackByItself = interruptedAt != null &&
                                    (mediaPlayerStartRequestedAt ?: 0.0) <= interruptedAt
                            }
                            mediaPlayerStartRequestedAt = null
                            playing = true
                            // Now it sounds, on the output in use at this moment. That may no longer be the
                            // one the Play was for (the output changed before Apple's player answered), and
                            // Apple's player also starts again by itself, after a call for one: where a song of
                            // it would have been cued paused, it is paused (followLibraryOutput).
                            audioEngine.refreshOutputRoute()
                            if (libraryLoudJumpNow()) {
                                pauseFromSystem()
                            } else {
                                noteSounding(PlaybackBackend.MEDIA_LIBRARY)
                                updateTicker()
                                pushState()
                            }
                        }
                    }
                    MPMusicPlaybackState.MPMusicPlaybackStatePaused -> if (!libraryEndedInPause()) {
                        pendingAdvance.invalidate()
                        playing = false
                        deactivateAudioSession()
                        updateTicker()
                        pushState()
                    }
                    MPMusicPlaybackState.MPMusicPlaybackStateInterrupted -> {
                        pendingAdvance.invalidate()
                        playing = false
                        audioSessionActive = false
                        updateTicker()
                        pushState()
                    }
                    MPMusicPlaybackState.MPMusicPlaybackStateStopped -> if (mediaItemStarted) {
                        val itemGeneration = playbackItemGeneration
                        mediaItemStarted = false
                        onItemEnded(itemGeneration)
                    }
                    else -> Unit
                }
            }
        }
    }

    /**
     * Apple's player says it is paused. True when that is the end of its song ([libraryPauseIsEnd]), which is passed
     * on here the first time it is seen, or an end the queue is still to move on from: neither is a pause.
     */
    private fun libraryEndedInPause(): Boolean {
        if (!playing || mediaPlayer.playbackState != MPMusicPlaybackState.MPMusicPlaybackStatePaused) return false
        if (!mediaItemStarted) return pendingAdvance.owesMoveFrom(playbackItemGeneration)
        if (!libraryPauseIsEnd(librarySeen, positionMs(), durationMs(), uptimeSeconds())) return false
        mediaItemStarted = false
        librarySeen = null
        onItemEnded(playbackItemGeneration)
        return true
    }

    /** An immediate pause; any fade in flight is over, and the mixer is back at full gain. */
    private fun pauseActiveBackend() {
        pendingAdvance.invalidate()
        pauseBackendNow()
        resetTransportFade()
    }

    private fun pauseBackendNow() {
        when (activeBackend) {
            PlaybackBackend.FILE -> audioEngine.pause()
            PlaybackBackend.MEDIA_LIBRARY -> mediaPlayer.pause()
        }
    }

    private fun playActiveBackend(fadeIn: Boolean = false): Boolean {
        if (!activateAudioSession()) return false
        // Started again, or its last frame played once more below, which reports the end anew.
        pendingAdvance.endTakenBack()
        transportFadeJob?.cancel()
        transportFadeJob = null
        val fading = fadeIn && activeBackend == PlaybackBackend.FILE
        // Only a change still waiting or running holds; one whose arrival will never come must not
        // start the backend at the out-fade's terminal silence.
        val holding = transportFade.changePending && changeFades.pending
        when {
            holding -> Unit // a manual change arrives over its own fade-in (ManualChangeFades)
            fading -> transportFade.beginResume(transportTimeMs())
            else -> transportFade.reset()
        }
        audioEngine.setTransportGain(transportFade.gainAt(transportTimeMs()))
        val started = when (activeBackend) {
            PlaybackBackend.FILE -> {
                val playsOutEnd = playsOutRememberedEnd(
                    endRemembered = endedItemGeneration == playbackItemGeneration,
                    repeatOne = repeat == RepeatMode.ONE,
                    smart = mode == ShuffleMode.SMART,
                    rowsAhead = playbackQueueTraversal(queue.size, queueIndex + 1, direction = 1, wrap = repeat == RepeatMode.ALL).size,
                )
                endedItemGeneration = NO_ENDED_ITEM
                if (playsOutEnd) {
                    // The track ended while nothing could move on (a pause, an interruption, a stopped output).
                    // Its last frame is played once more: the end it then reports takes the usual way on, instead
                    // of the finished track starting over.
                    cancelOverlap()
                    gaplessJoin = null
                    audioEngine.seekTo(audioEngine.durationMs() ?: 0L, resume = false)
                } else if (audioEngine.durationMs()?.let { audioEngine.positionMs() >= it } == true) {
                    // Played out with nothing after it: the engine starts it over, which is a start of its own.
                    cancelOverlap()
                    joinedByOverlap = false
                    settledRiseMs = START_UNSETTLED
                }
                audioEngine.play()
            }
            PlaybackBackend.MEDIA_LIBRARY -> {
                // Confirmed by wireMediaPlayer's Playing state. Setting it before `play()` would
                // let a queued stop from the previous item advance this replacement prematurely;
                // the stamp is what reconcileMediaPlayerStart waits out if no Playing follows.
                mediaPlayerStartRequestedAt = uptimeSeconds()
                mediaPlayer.play()
                true
            }
        }
        if (!holding) {
            if (started && fading) fadeInAfterStart() else resetTransportFade()
        }
        // A Play of the row in place is the listener's word for this output, or the return of what they were hearing.
        // For Apple's player too, although only its Playing state says when it sounds (wireMediaPlayer): a row cued
        // paused for its full level is one the listener has now chosen to hear, and the rows after it follow.
        if (started) {
            if (activeBackend == PlaybackBackend.MEDIA_LIBRARY) audioEngine.refreshOutputRoute()
            noteSounding(activeBackend)
        }
        return started
    }

    /** [libraryLoudJump] for a Music-library song starting now, on the output the equalizer knows to be in use. */
    private fun libraryLoudJumpNow(): Boolean {
        val output = audioEngine.state.value
        return libraryLoudJump(
            outputLevelMillibels = output.preampMillibels,
            outputKey = output.outputRouteKey,
            libraryHeardLast = lastSoundingBackend == PlaybackBackend.MEDIA_LIBRARY,
            heardOnOutputKey = lastSoundingOutputKey,
        )
    }

    /**
     * Apple's player keeps sounding through an output change, at full level as before. Onto an output whose level
     * is no jump, it is from then on the one it was heard on. Onto one where a song of it would have been cued
     * paused ([libraryLoudJump]: 6 dB down or more, and Apple's player not yet heard there), it is paused, as that
     * song would have been: the Play that follows is the listener's word for this output ([playActiveBackend]).
     * Without this the song went on at full level into the pair just plugged in, and so did every song after it.
     *
     * Goes by what Apple's player itself says it does, not by this controller's flag: an output that went away
     * pauses it before the flag is told, and nothing of it sounded on the output the route fell back to.
     */
    private fun followLibraryOutput() {
        if (activeBackend != PlaybackBackend.MEDIA_LIBRARY || !playing || !mediaItemStarted) return
        if (mediaPlayer.playbackState != MPMusicPlaybackState.MPMusicPlaybackStatePlaying) return
        if (libraryLoudJumpNow()) pauseFromSystem() else noteSounding(PlaybackBackend.MEDIA_LIBRARY)
    }

    /** [backend] is what the listener hears now, on the output the equalizer knows to be in use. */
    private fun noteSounding(backend: PlaybackBackend) {
        lastSoundingBackend = backend
        lastSoundingOutputKey = audioEngine.state.value.outputRouteKey
    }

    private fun seekActiveBackend(positionMs: Long) {
        // Wherever it lands, the row is no longer one that has just played out.
        pendingAdvance.endTakenBack()
        endedItemGeneration = NO_ENDED_ITEM
        // The engine's cue drops what was queued behind the track; the join is made again if it still applies.
        gaplessJoin = null
        cancelOverlap()
        // A seek — back to 0, a repeat-one wrap — starts the track over: no rise is still going on.
        incomingRiseMs = 0L
        incomingRiseFromMs = 0L
        joinedByOverlap = false
        settledRiseMs = START_UNSETTLED
        when (activeBackend) {
            PlaybackBackend.FILE -> {
                // The level the new position calls for is set before the graph restarts, so the
                // equalizer's short restart fade-in covers the change; set after, it would land a
                // few milliseconds into the restarted waveform as a step.
                val durationMs = audioEngine.durationMs() ?: 0L
                audioEngine.setDeckGains(
                    normalizationGain * deckEnvelope(positionMs, durationMs, crossfadeMs, currentFadeEdges(), 0L, false, 0L),
                )
                audioEngine.seekTo(positionMs)
            }
            PlaybackBackend.MEDIA_LIBRARY -> {
                librarySeen = null
                mediaPlayer.currentPlaybackTime = positionMs / 1000.0
            }
        }
        // Every seek — a scrub, Previous restarting the track, the lock screen — lands somewhere
        // the envelope has another value: apply it now and look again at once, not after the
        // loop's sleep, which may be a second long in the middle of a track.
        updateCrossfadeLoop()
    }

    /** The second delivery of a press that came as the end of an interruption: the listener started this music. */
    private fun notByItself() {
        if (!cameBackByItself || !systemJustChangedTransport()) return
        cameBackByItself = false
        pushState()
    }

    private fun wireRemoteCommands() {
        val center = MPRemoteCommandCenter.sharedCommandCenter()
        center.playCommand.addTargetWithHandler { _ ->
            mainScope.launch { if (!playing) togglePlayPause() else notByItself() }
            MPRemoteCommandHandlerStatusSuccess
        }
        center.pauseCommand.addTargetWithHandler { _ ->
            mainScope.launch {
                // Also while an interruption keeps the music silent: then it does not come back. Not the second
                // delivery of the press that was the interruption, which the next press undoes.
                if (playing) togglePlayPause() else if (!systemJustChangedTransport()) pause()
            }
            MPRemoteCommandHandlerStatusSuccess
        }
        center.togglePlayPauseCommand.addTargetWithHandler { _ ->
            // A headphone press reaches us twice — once as an interruption, once
            // here. Undoing the interruption's work would make the button dead.
            mainScope.launch { if (!systemJustChangedTransport()) togglePlayPause() else notByItself() }
            MPRemoteCommandHandlerStatusSuccess
        }
        center.nextTrackCommand.addTargetWithHandler { _ ->
            mainScope.launch { next() }
            MPRemoteCommandHandlerStatusSuccess
        }
        center.previousTrackCommand.addTargetWithHandler { _ ->
            mainScope.launch { previous() }
            MPRemoteCommandHandlerStatusSuccess
        }
        center.changePlaybackPositionCommand.addTargetWithHandler { event ->
            val scrub = event as? MPChangePlaybackPositionCommandEvent
            if (scrub == null) {
                MPRemoteCommandHandlerStatusCommandFailed
            } else {
                mainScope.launch { seekTo((scrub.positionTime * 1000).toLong()) }
                MPRemoteCommandHandlerStatusSuccess
            }
        }
        center.changeRepeatModeCommand.addTargetWithHandler { event ->
            val change = event as? MPChangeRepeatModeCommandEvent
            val requested = change?.repeatType?.toLatentJamRepeatMode()
            if (requested == null) {
                MPRemoteCommandHandlerStatusCommandFailed
            } else {
                mainScope.launch { applyRepeatMode(requested) }
                MPRemoteCommandHandlerStatusSuccess
            }
        }
        center.changeShuffleModeCommand.addTargetWithHandler { event ->
            val change = event as? MPChangeShuffleModeCommandEvent
            val requested = change?.shuffleType?.toLatentJamShuffleMode()
            if (requested == null) {
                MPRemoteCommandHandlerStatusCommandFailed
            } else {
                // Read when it runs: SMART may have been switched off since the command arrived.
                mainScope.launch { applyShuffleMode(requested.allowed(smartAvailable)) }
                MPRemoteCommandHandlerStatusSuccess
            }
        }
        center.changeRepeatModeCommand.enabled = true
        center.changeShuffleModeCommand.enabled = true
        syncRemotePlaybackModes()
    }

    /**
     * MPRemoteCommandCenter has only off/items shuffle states. SMART therefore advertises as
     * shuffled, remains SMART while the system leaves shuffle enabled, and turns off when the
     * system asks for off. Selecting shuffle from off starts ordinary random shuffle; SMART still
     * remains an explicit LatentJam choice because iOS has no third standard shuffle value.
     */
    private fun syncRemotePlaybackModes() {
        // MPRemoteCommandCenter describes LatentJam's repeat state, while the one-item native
        // MediaPlayer queue must always remain non-repeating so completion reaches this controller.
        mediaPlayer.repeatMode = MPMusicRepeatMode.MPMusicRepeatModeNone
        val center = MPRemoteCommandCenter.sharedCommandCenter()
        center.changeRepeatModeCommand.currentRepeatType = repeat.toPlatformRepeatType()
        center.changeShuffleModeCommand.currentShuffleType = mode.toPlatformShuffleType()
    }

    private fun MPRepeatType.toLatentJamRepeatMode(): RepeatMode = when (this) {
        MPRepeatType.MPRepeatTypeOff -> RepeatMode.OFF
        MPRepeatType.MPRepeatTypeAll -> RepeatMode.ALL
        MPRepeatType.MPRepeatTypeOne -> RepeatMode.ONE
    }

    private fun RepeatMode.toPlatformRepeatType(): MPRepeatType = when (this) {
        RepeatMode.OFF -> MPRepeatType.MPRepeatTypeOff
        RepeatMode.ALL -> MPRepeatType.MPRepeatTypeAll
        RepeatMode.ONE -> MPRepeatType.MPRepeatTypeOne
    }

    private fun MPShuffleType.toLatentJamShuffleMode(): ShuffleMode = when (this) {
        MPShuffleType.MPShuffleTypeOff -> ShuffleMode.OFF
        MPShuffleType.MPShuffleTypeItems,
        MPShuffleType.MPShuffleTypeCollections,
        -> if (mode == ShuffleMode.SMART) ShuffleMode.SMART else ShuffleMode.ON
    }

    private fun ShuffleMode.toPlatformShuffleType(): MPShuffleType = when (this) {
        ShuffleMode.OFF -> MPShuffleType.MPShuffleTypeOff
        ShuffleMode.ON,
        ShuffleMode.SMART,
        -> MPShuffleType.MPShuffleTypeItems
    }

    /** Coarse position refresh while playing; idle otherwise. Also (re)starts the transitions. */
    private fun updateTicker() {
        updateCrossfadeLoop()
        if (playing) {
            if (tickerJob == null) {
                // Playback begins: this is the route it sounds on. A file that follows a Music-library song finds
                // the ticker running and notes it itself ([loadFileItem]).
                if (activeBackend == PlaybackBackend.FILE) playingRoute = currentOutputPorts()
                tickerJob = mainScope.launch {
                    while (isActive) {
                        // No notice is trusted to arrive: an output that changed without one is found here.
                        audioEngine.refreshOutputRoute()
                        reconcilePlayingState()
                        followLibraryOutput()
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

    /**
     * Believes the player over our own flag.
     *
     * The system pauses playback for things we never asked about — headphones
     * unplugged, a phone call, another app taking the audio session. Without
     * this the transport keeps showing a pause button over silence.
     *
     * Only `Paused` counts: `WaitingToPlayAtSpecifiedRate` is a normal step on
     * the way into playback, and treating it as stopped would flicker the
     * button on every track change. `Stopped` is a start that never happened rather
     * than a system pause, so it is settled by [reconcileMediaPlayerStart] after a grace
     * window instead of here.
     */
    private fun reconcilePlayingState() {
        val backendPaused = when (activeBackend) {
            PlaybackBackend.FILE -> {
                val check = fileOutputCheck(
                    playing = playing,
                    nodePlaying = audioEngine.playing,
                    engineRunning = audioEngine.running,
                    recoveryPending = outputRecoveryJob?.isActive == true,
                    recoveryAllowed = outputRecoveryAllowed(outputRecoveryTimes, transportTimeMs()),
                )
                if (check == FileOutputCheck.RECOVER) {
                    // A graph the system stopped is started again, not reported as a pause: the engine's own notice
                    // may come later than this look, or not at all.
                    recoverFileOutput()
                    return
                }
                check == FileOutputCheck.PAUSE
            }
            PlaybackBackend.MEDIA_LIBRARY ->
                mediaPlayer.playbackState == MPMusicPlaybackState.MPMusicPlaybackStatePaused ||
                    mediaPlayer.playbackState == MPMusicPlaybackState.MPMusicPlaybackStateInterrupted
        }
        if (playing && backendPaused) {
            if (activeBackend == PlaybackBackend.MEDIA_LIBRARY && libraryEndedInPause()) return
            pendingAdvance.invalidate()
            playing = false
            deactivateAudioSession()
            // Same press, same rule as the observers: this is the system moving
            // the transport, so a remote toggle chasing it must not undo it.
            lastSystemTransportChange = uptimeSeconds()
            updateTicker()
            // The ticker stops here, so this is the last chance to tell the lock
            // screen the rate is now zero.
            invalidateNowPlayingInfo()
            return
        }
        if (activeBackend == PlaybackBackend.MEDIA_LIBRARY) reconcileMediaPlayerStart()
    }

    /**
     * Gives up on a MediaPlayer start that never happened.
     *
     * `mediaPlayer.play()` only asks: an item Apple cannot fetch (an undownloaded or protected
     * Music-library item) leaves the backend Stopped and never posts the Playing notification that
     * proves a start, while [playing] was already set optimistically — so without this the
     * transport shows Pause over silence and the queue never advances by itself. This is the iOS
     * counterpart of the Android controller's onPlayerError recovery. Once the grace window since
     * the request has passed, the row is dropped and the queue moves on to the next one that has
     * not refused yet; when none is left, playback parks in an honest paused state rather than
     * looping over a queue nothing in it can play.
     */
    private fun reconcileMediaPlayerStart() {
        val requestedAt = mediaPlayerStartRequestedAt ?: return
        if (!playing || mediaItemStarted) return
        // A Stopped state alone is not proof: the stop of the item we replaced arrives here too,
        // which is why the wait is measured rather than reacted to.
        if (mediaPlayer.playbackState != MPMusicPlaybackState.MPMusicPlaybackStateStopped) return
        if (uptimeSeconds() - requestedAt < MEDIA_PLAYER_START_GRACE_S) return

        queue.getOrNull(queueIndex)?.let { refused ->
            mediaStartRefusedIds += refused.id
            // Said as for a file that cannot be read: without a word the song is silent, and then another one plays.
            mutablePlaybackFailures.tryEmit(PlaybackFailure(refused.id, unsupportedFormat = false, title = refused.title))
        }
        pendingAdvance.invalidate()
        // Nothing this row reports later can belong to the attempt that just ended.
        ++playbackItemGeneration
        mediaPlayerStartRequestedAt = null
        invalidateNowPlayingInfo()
        val wrap = repeat == RepeatMode.ALL
        val recoverable = playbackQueueTraversal(
            queueSize = queue.size,
            startIndex = queueIndex + 1,
            direction = 1,
            wrap = wrap,
        ).any { index -> queue.getOrNull(index)?.id?.let { it !in mediaStartRefusedIds } == true }
        if (!recoverable) {
            // Every reachable row refused once: park on the silent row with honest state, as the
            // Android chain does when its candidates run out, and leave the user a Play that may
            // retry it. The native player is parked too, so an item Apple starts late cannot sound
            // under a paused transport.
            pauseActiveBackend()
            playing = false
            deactivateAudioSession()
            updateTicker()
            pushState()
            return
        }
        // Keep the intent: a row that cannot play is skipped, not turned into a stop. `playing`
        // stays true across the advance, so the replacement starts playing as well.
        advance(StartCause.AUTO_ADVANCE)
    }

    /** Forces the next [pushState] to re-publish lock-screen metadata. */
    private fun invalidateNowPlayingInfo() {
        lastInfoTrackId = null
        lastInfoPlaying = null
    }

    @OptIn(ExperimentalForeignApi::class)
    private fun positionMs(): Long {
        if (activeBackend == PlaybackBackend.MEDIA_LIBRARY) {
            return (mediaPlayer.currentPlaybackTime * 1000.0).toLong().coerceAtLeast(0L)
        }
        return audioEngine.positionMs()
    }

    @OptIn(ExperimentalForeignApi::class)
    private fun durationMs(): Long? {
        if (activeBackend == PlaybackBackend.MEDIA_LIBRARY) {
            return mediaPlayer.nowPlayingItem?.playbackDuration
                ?.takeIf { it.isFinite() && it > 0.0 }
                ?.times(1000.0)
                ?.toLong()
        }
        return audioEngine.durationMs()
    }

    private fun pushState() {
        // Reading the position is how the engine notices a gapless seam: from then on it reports the next file's
        // clock, while the row moves on in a later turn of the main queue ([onGaplessSeam], which publishes).
        // A state published in between named the track that ended with the next one's position and length, and
        // the history read it as that track starting again and being skipped at once.
        val position = positionMs()
        if (gaplessJoin?.let { audioEngine.seamsCrossed != it.seamsBefore } == true) return
        if (!playing) cameBackByItself = false
        val track = queue.getOrNull(queueIndex)
        // A Music-library song still being fetched is meant to play and does not sound: Pause shows, no listen begins.
        val sounds = playing && libraryStartConfirmed(mediaPlayerStartRequestedAt?.let { uptimeSeconds() - it }) {
            mediaPlayer.playbackState == MPMusicPlaybackState.MPMusicPlaybackStatePlaying
        }
        if (sounds && activeBackend == PlaybackBackend.MEDIA_LIBRARY &&
            mediaPlayer.playbackState == MPMusicPlaybackState.MPMusicPlaybackStatePlaying
        ) {
            librarySeen = LibraryPosition(position, uptimeSeconds())
        }
        mutableState.value = NowPlaying(
            track = track,
            isPlaying = sounds,
            showPauseButton = playing,
            shuffleMode = mode,
            repeatMode = repeat,
            positionMs = position,
            durationMs = durationMs() ?: track?.durationMs ?: 0,
            queue = queue,
            queueIndex = if (queue.isEmpty()) -1 else queueIndex,
            sourceQueue = pool,
            smartContinuationIds = continuationSnapshot.get(queue, smartContinuationIds),
            smartPlanPositions = planPositionSnapshot.get(queue, smartPlanPositions),
            playbackStart = startLedger.current,
            // The row played out and nothing moved on from it: what the sleep timer reads as the end of the track.
            pausedAtItemEnd = !playing && endedItemGeneration != NO_ENDED_ITEM &&
                endedItemGeneration == playbackItemGeneration,
            awaitsSavedQueue = awaitingRestore.awaitsSavedQueue(playing),
            queueId = queueId,
            cameBackByItself = cameBackByItself,
        )
        publishNowPlayingInfo(track)
    }

    /**
     * Pushes lock-screen metadata only when the track or play state changes.
     *
     * iOS extrapolates elapsed time from the playback rate, so re-publishing on
     * every ticker emission would be twice-a-second work for no visible gain.
     */
    private fun publishNowPlayingInfo(track: TrackDescriptor?) {
        // MediaPlayer owns its lock-screen payload. Publishing AVPlayer-style metadata on top of
        // it can briefly replace Apple's artwork and duration with stale values during a change.
        if (activeBackend == PlaybackBackend.MEDIA_LIBRARY) return
        val trackId = track?.id?.value
        if (trackId == lastInfoTrackId && playing == lastInfoPlaying) return
        lastInfoTrackId = trackId
        lastInfoPlaying = playing

        if (track == null) {
            MPNowPlayingInfoCenter.defaultCenter().nowPlayingInfo = null
            return
        }
        val info = mutableMapOf<Any?, Any?>()
        track.title?.let { info[MPMediaItemPropertyTitle] = it }
        track.artist?.let { info[MPMediaItemPropertyArtist] = it }
        track.album?.let { info[MPMediaItemPropertyAlbumTitle] = it }
        nowPlayingArtwork(track)?.let { info[MPMediaItemPropertyArtwork] = it }
        (durationMs() ?: track.durationMs)?.let {
            info[MPMediaItemPropertyPlaybackDuration] = NSNumber(double = it / 1000.0)
        }
        info[MPNowPlayingInfoPropertyElapsedPlaybackTime] =
            NSNumber(double = positionMs() / 1000.0)
        info[MPNowPlayingInfoPropertyPlaybackRate] =
            NSNumber(double = if (playing) 1.0 else 0.0)
        MPNowPlayingInfoCenter.defaultCenter().nowPlayingInfo = info
    }

    /** Real embedded art first; otherwise the app's own "no cover" tile ([coverTileColors]). */
    private fun nowPlayingArtwork(track: TrackDescriptor): MPMediaItemArtwork? {
        val id = track.id.value
        val image = artworkCache[id]?.takeIf { id in realArtworkIds }
            ?: coverTile()
            ?: return null

        if (id !in realArtworkIds) requestArtwork(track)
        return MPMediaItemArtwork(boundsSize = image.size) { _ -> image }
    }

    /** Identity is immediate; bounded real cover I/O and optional latent lookup are asynchronous. */
    private fun requestArtwork(track: TrackDescriptor) {
        val id = track.id.value
        if (!fallbackArtworkInFlight.add(id)) return
        mainScope.launch {
            // A tag edit can swap the cover while this load is suspended. What it read then
            // belongs to the old cover and is dropped; the request is made again once the
            // in-flight marker is released.
            var superseded = false
            try {
                val cover = withContext(Dispatchers.Default) { loadPlaybackArtwork(track.artworkUri) }
                if (!hasArtworkOf(track)) {
                    superseded = true
                } else if (cover != null) {
                    cacheArtwork(id, cover, real = true)
                } else {
                    // No cover to read: the tile already shown stays.
                    return@launch
                }
                if (!superseded && queue.getOrNull(queueIndex)?.id == track.id) {
                    invalidateNowPlayingInfo()
                    pushState()
                }
            } finally {
                fallbackArtworkInFlight.remove(id)
            }
            if (superseded && queue.getOrNull(queueIndex)?.id == track.id) {
                invalidateNowPlayingInfo()
                pushState()
            }
        }
    }

    /** Whether the queued copy of [track] still has the cover [track] was read with. */
    private fun hasArtworkOf(track: TrackDescriptor): Boolean {
        val held = queue.firstOrNull { it.id == track.id } ?: pool.firstOrNull { it.id == track.id }
        return held == null || held.artworkUri == track.artworkUri
    }

    private fun cacheArtwork(
        id: String,
        image: UIImage,
        real: Boolean = false,
    ) {
        if (id !in artworkCache) {
            if (artworkOrder.size >= MAX_ARTWORK_CACHE) {
                val evicted = artworkOrder.removeFirst()
                artworkCache.remove(evicted)
                realArtworkIds.remove(evicted)
            }
            artworkOrder.addLast(id)
        }
        artworkCache[id] = image
        if (real) realArtworkIds += id
    }

    /** The "no cover" tile for the system's current light or dark, rendered once per style. */
    private fun coverTile(): UIImage? {
        val dark = UIScreen.mainScreen.traitCollection.userInterfaceStyle == UIUserInterfaceStyle.UIUserInterfaceStyleDark
        return coverTiles[dark] ?: renderCoverTile(dark)?.also { coverTiles[dark] = it }
    }

    /** Renders the app's "no cover" tile ([coverTileColors]) for Now Playing. */
    private fun renderCoverTile(dark: Boolean): UIImage? {
        val size = FALLBACK_ARTWORK_SIZE
        // This is a fixed-size media-session thumbnail, not a point-sized view on a 3x display.
        UIGraphicsBeginImageContextWithOptions(CGSizeMake(size, size), true, 1.0)
        try {
            val context = UIGraphicsGetCurrentContext() ?: return null
            val colors = coverTileColors(dark)
            CGContextSetFillColorWithColor(context, colors.backgroundArgb.toUIColor().CGColor)
            CGContextFillRect(context, CGRectMake(0.0, 0.0, size, size))
            CGContextSetStrokeColorWithColor(context, colors.markArgb.toUIColor().CGColor)
            CGContextSetLineWidth(context, size * COVER_TILE_WAVE_STROKE)
            CGContextSetLineCap(context, CGLineCap.kCGLineCapRound)
            val center = size / 2.0
            val spacing = size * COVER_TILE_WAVE_SPACING
            COVER_TILE_WAVE_HEIGHTS.forEachIndexed { index, height ->
                val x = center + (index - 2) * spacing
                val half = size * height / 2.0
                CGContextBeginPath(context)
                CGContextMoveToPoint(context, x, center - half)
                CGContextAddLineToPoint(context, x, center + half)
                CGContextStrokePath(context)
            }
            return UIGraphicsGetImageFromCurrentImageContext()
        } finally {
            UIGraphicsEndImageContext()
        }
    }

    private fun Int.toUIColor(): UIColor = UIColor(
        red = ((this ushr 16) and 0xFF) / 255.0,
        green = ((this ushr 8) and 0xFF) / 255.0,
        blue = (this and 0xFF) / 255.0,
        alpha = ((this ushr 24) and 0xFF) / 255.0,
    )

    private companion object {
        const val MEDIA_ID_PREFIX = "ios-media:"
        const val NO_ENDED_ITEM = -1L
        const val DEFAULT_SMART_LOOKAHEAD = 20
        const val MAX_SMART_LOOKAHEAD = 100
        const val MAX_ARTWORK_CACHE = 16
        const val FALLBACK_ARTWORK_SIZE = 96.0

        /** How many queue entries before the seed are passed to the chooser. */
        const val RECENT_WINDOW = 10

        /** Seek-bar refresh cadence while playing. */
        const val TICKER_INTERVAL_MS = 500L

        /** How long before an overlap its next track is opened and cued: a file open is quick. */
        const val OVERLAP_CUE_AHEAD_MS = 2_000L

        /** The longest the transition loop sleeps while nothing is near a seam. */
        const val OVERLAP_IDLE_TICK_MS = 1_000L

        /**
         * How long the MediaPlayer backend may stay Stopped after `play()` before the start counts
         * as refused: long enough for a cloud item to begin, short enough not to sit in silence
         * with a Pause button on screen.
         */
        const val MEDIA_PLAYER_START_GRACE_S = 5.0

        /** Fine enough for a 160 ms fade to sound like one movement, not steps. */
        const val TRANSPORT_FADE_TICK_MS = 20L

        /**
         * How close two transport events have to be to count as one press.
         * Long enough to cover the gap between an interruption and its remote
         * toggle, far shorter than any real double-press of a headphone button.
         */
        const val DUPLICATE_TRANSPORT_WINDOW_S = 0.6

        /** How long a headset has to return from a call before the music is taken to have lost it: one second. */
        const val INTERRUPTION_ROUTE_LOOKS = 10
        const val INTERRUPTION_ROUTE_LOOK_MS = 100L

    }

    private enum class PlaybackBackend { FILE, MEDIA_LIBRARY }
}

public actual fun playbackModule(): Module = module {
    single<PlaybackController> {
        IosPlaybackController(chooser = get(), audioEngine = get(), engine = get())
    }
}

/**
 * Whether an overlap of [overlapMs] met at [anchors] needs more of an incoming track of
 * [incomingMs] than it has. Its deck sounds from the incoming track's first sound and plays on over
 * the outgoing track's trailing silence until the decks swap; a track shorter than that would end
 * before it counts. Android re-plans such a seam at the files' own edges (CrossfadeCoordinator).
 */
internal fun overlapOutrunsIncoming(
    anchors: SeamAnchors,
    outgoingDurationMs: Long,
    incomingMs: Long,
    overlapMs: Long,
): Boolean = incomingMs - anchors.incomingStartMs < overlapMs + anchors.trailMs(outgoingDurationMs)

private const val REPEAT_MODE_KEY = "latentjam.playback.repeatMode"

/**
 * The repeat mode chosen before the app was last closed. Android keeps it across process death; here a launch
 * brought the queue and the shuffle mode back with repeat off.
 */
private fun storedRepeatMode(): RepeatMode =
    NSUserDefaults.standardUserDefaults.stringForKey(REPEAT_MODE_KEY)
        ?.let { name -> RepeatMode.entries.firstOrNull { it.name == name } }
        ?: RepeatMode.OFF

private fun storeRepeatMode(mode: RepeatMode) {
    NSUserDefaults.standardUserDefaults.setObject(mode.name, REPEAT_MODE_KEY)
}
