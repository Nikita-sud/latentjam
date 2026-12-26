/*
 * Copyright (c) 2026 LatentJam Project
 * SPDX-License-Identifier: Apache-2.0
 */
package io.github.nikitasud.latentjam.app

import io.github.nikitasud.latentjam.playback.NowPlaying
import io.github.nikitasud.latentjam.playback.PlaybackController
import io.github.nikitasud.latentjam.playback.FadeEnd
import io.github.nikitasud.latentjam.playback.IntegratedLoudness
import io.github.nikitasud.latentjam.playback.SoundSpan
import kotlinx.coroutines.currentCoroutineContext
import kotlinx.coroutines.ensureActive
import io.github.nikitasud.latentjam.smart.AudioCarryOver
import io.github.nikitasud.latentjam.smart.TrackDescriptor
import io.github.nikitasud.latentjam.smart.TrackId
import io.github.nikitasud.latentjam.smart.ContainerPaths
import kotlinx.coroutines.CancellationException
import kotlinx.coroutines.CoroutineScope
import kotlinx.coroutines.Deferred
import kotlinx.coroutines.async
import kotlinx.coroutines.flow.MutableStateFlow
import kotlinx.coroutines.flow.combine
import kotlinx.coroutines.flow.collectLatest
import kotlinx.coroutines.flow.distinctUntilChanged
import kotlinx.coroutines.flow.map
import kotlinx.coroutines.launch
import org.koin.core.module.Module

/**
 * Measures one complete track in integrated LUFS and true peak dBTP, or null when this platform or track cannot
 * be measured. Implementations are main-safe and cancellable.
 */
internal interface TrackLoudnessMeter {
    suspend fun measure(track: TrackDescriptor): IntegratedLoudness?
}

/** The row after the playing one in the order it will play, or null at the end of the queue. */
internal fun NowPlaying.upcomingTrack(): TrackDescriptor? =
    if (queueIndex < 0) null else queue.getOrNull(queueIndex + 1)

/** Koin binding for this platform's [TrackLoudnessMeter]. */
internal expect fun loudnessMeterModule(): Module

/** Whether the platform can apply normalization to app-owned file playback. */
internal expect val playbackGainControlsAvailable: Boolean
/** Separate capability: whether the platform applies smooth transitions (fades and overlaps). */
internal expect val boundaryFadeControlsAvailable: Boolean

/**
 * Versioned derived cache. Legacy sampled RMS rows are discarded, never reinterpreted as LUFS.
 * [soundMeasured] is false for a row measured before sound edges were: its loudness stands, and
 * the track is measured once more for its edges while smooth transitions are on.
 *
 * [monoAsPlayed] is false for a row measured before 0.9.6, when a one-channel file was counted once and read
 * 3.01 LU lower than it plays (from both speakers). A row does not say how many channels its file has, so each
 * such row is measured once more while normalization is on; its loudness stands until then, and a two-channel
 * file comes out as it was.
 */
internal data class StoredTrackLoudness(
    val measurement: IntegratedLoudness,
    val audioIdentity: String,
    val soundMeasured: Boolean = true,
    val fadeMeasured: Boolean = soundMeasured,
    val monoAsPlayed: Boolean = soundMeasured,
)
private const val LOUDNESS_CACHE_VERSION = "r128-v1"

/** [LOUDNESS_CACHE_VERSION] plus the track's [SoundSpan] (-1 for a track with no sound). */
private const val LOUDNESS_SOUND_CACHE_VERSION = "r128-v2"

/**
 * [LOUDNESS_SOUND_CACHE_VERSION] plus the track's [FadeEnd]: its last sound and both rules' leads
 * (-1 for none). A row of an older version is measured once more for it only while fade entries
 * are on.
 */
private const val LOUDNESS_FADE_CACHE_VERSION = "r128-v3"

/**
 * [LOUDNESS_SOUND_CACHE_VERSION]'s row, measured with a one-channel file counted as it plays
 * ([StoredTrackLoudness.monoAsPlayed]). Every row measured from 0.9.6 on has sound edges, so there is no such
 * version of the row without them. An older build does not read these rows and measures the track itself.
 */
private const val LOUDNESS_MONO_CACHE_VERSION = "r128-v4"

/** [LOUDNESS_FADE_CACHE_VERSION]'s row, measured as [LOUDNESS_MONO_CACHE_VERSION]'s is. */
private const val LOUDNESS_MONO_FADE_CACHE_VERSION = "r128-v5"

/**
 * Fade entries (experimental): the next track rises under an outgoing track's own fade-out. Off
 * until a listening round decides between the two readings of where a fade starts; that round
 * also picks the rule. Off, the scans measure no endings and the cache stays at [LOUDNESS_SOUND_CACHE_VERSION].
 */
internal const val FADE_ENTRIES_ON: Boolean = false

internal fun encodeTrackLoudness(loudnessById: Map<String, StoredTrackLoudness>): String =
    loudnessById.entries.filter { it.value.measurement.isValid() }.joinToString("\n") { (id, stored) ->
        val withFade = stored.soundMeasured && stored.fadeMeasured
        val asPlayed = stored.soundMeasured && stored.monoAsPlayed
        val version = when {
            withFade -> if (asPlayed) LOUDNESS_MONO_FADE_CACHE_VERSION else LOUDNESS_FADE_CACHE_VERSION
            stored.soundMeasured -> if (asPlayed) LOUDNESS_MONO_CACHE_VERSION else LOUDNESS_SOUND_CACHE_VERSION
            else -> LOUDNESS_CACHE_VERSION
        }
        val sound = stored.measurement.sound?.takeIf { it.isValid() }
        val fade = stored.measurement.fade?.takeIf { it.isValid() }
        "$version|${id.encodeLoudnessHex()}|${stored.audioIdentity.encodeLoudnessHex()}|" +
            "${(stored.measurement.lufs * 100).toInt()}|${(stored.measurement.truePeakDbtp * 100).toInt()}" +
            (if (stored.soundMeasured) "|${sound?.startMs ?: -1}|${sound?.endMs ?: -1}" else "") +
            if (withFade) "|${fade?.lastSoundMs ?: -1}|${fade?.kneeLeadMs ?: -1}|${fade?.visibleLeadMs ?: -1}" else ""
    }

/**
 * [relocate]: identities an older build wrote with an iOS file's absolute URL are read container-relative, as
 * [loudnessAudioIdentity] now makes them, so a measurement survives the container's move.
 */
internal fun decodeTrackLoudness(payload: String, relocate: Boolean = true): Map<String, StoredTrackLoudness> {
    val result = LinkedHashMap<String, StoredTrackLoudness>()
    for (line in payload.lineSequence()) {
        val parts = line.split('|')
        val withSound = when {
            parts.size == 5 && parts[0] == LOUDNESS_CACHE_VERSION -> false
            parts.size == 7 && (parts[0] == LOUDNESS_SOUND_CACHE_VERSION || parts[0] == LOUDNESS_MONO_CACHE_VERSION) -> true
            parts.size == 10 && (parts[0] == LOUDNESS_FADE_CACHE_VERSION || parts[0] == LOUDNESS_MONO_FADE_CACHE_VERSION) -> true
            else -> continue
        }
        val withFade = parts.size == 10
        val asPlayed = parts[0] == LOUDNESS_MONO_CACHE_VERSION || parts[0] == LOUDNESS_MONO_FADE_CACHE_VERSION
        val id = parts[1].decodeLoudnessHex() ?: continue
        val identity = parts[2].decodeLoudnessHex()?.let { if (relocate) relocatedLoudnessIdentity(it) else it } ?: continue
        val lufs = parts[3].toIntOrNull()?.div(100f) ?: continue
        val peak = parts[4].toIntOrNull()?.div(100f) ?: continue
        val sound = if (withSound) {
            val start = parts[5].toLongOrNull() ?: continue
            val end = parts[6].toLongOrNull() ?: continue
            SoundSpan(start, end).takeIf { it.isValid() }
        } else {
            null
        }
        val fade = if (withFade) {
            val last = parts[7].toLongOrNull() ?: continue
            val knee = parts[8].toLongOrNull() ?: continue
            val visible = parts[9].toLongOrNull() ?: continue
            FadeEnd(last, knee.takeIf { it > 0L }, visible.takeIf { it > 0L }).takeIf { last > 0L && it.isValid() }
        } else {
            null
        }
        val measurement = IntegratedLoudness(lufs, peak, sound, fade)
        if (!measurement.isValid()) continue
        result[id] = StoredTrackLoudness(
            measurement, identity, soundMeasured = withSound, fadeMeasured = withFade, monoAsPlayed = asPlayed,
        )
    }
    return result
}

/** Where each measured track's sound begins and ends, for the overlaps to meet. */
internal fun soundSpans(loudnessById: Map<String, StoredTrackLoudness>): Map<String, SoundSpan> =
    buildMap { loudnessById.forEach { (id, stored) -> stored.measurement.sound?.let { put(id, it) } } }

/** How each measured track ends, for fade entries. */
internal fun fadeEnds(loudnessById: Map<String, StoredTrackLoudness>): Map<String, FadeEnd> =
    buildMap { loudnessById.forEach { (id, stored) -> stored.measurement.fade?.let { put(id, it) } } }

/** The complete per-track volume map playback should apply; empty when the feature is off. */
internal fun normalizationVolumes(loudnessById: Map<String, StoredTrackLoudness>, enabled: Boolean): Map<String, Float> =
    if (!enabled) emptyMap() else loudnessById.mapValues { it.value.measurement.normalizationVolume() }

/** The app-container roots ([ContainerPaths.root]) the loudness cache's identities name. */
internal fun legacyContainerRoots(payload: String?): Set<String> =
    decodeTrackLoudness(payload.orEmpty(), relocate = false).values.flatMapTo(LinkedHashSet()) { ContainerPaths.rootsIn(it.audioIdentity) }

private const val LOUDNESS_IDENTITY_PREFIX = "loudness-r128-v1-libebur128-1.2.6-hist"

/** [identity] (a [loudnessAudioIdentity]) with its URI field container-relative; anything else as it is. */
internal fun relocatedLoudnessIdentity(identity: String): String {
    val head = "$LOUDNESS_IDENTITY_PREFIX|"
    if (!identity.startsWith(head)) return identity
    val colon = identity.indexOf(':', head.length)
    val length = identity.substring(head.length, maxOf(head.length, colon)).toIntOrNull() ?: return identity
    if (length < 0 || length > identity.length - colon - 1) return identity
    val uri = identity.substring(colon + 1, colon + 1 + length)
    val relative = ContainerPaths.relative(uri) ?: return identity
    if (relative == uri) return identity
    return head + relative.length + ":" + relative + identity.substring(colon + 1 + length)
}

/** Same id is not same audio: use every descriptor field that identifies the decoded bytes. */
internal fun TrackDescriptor.loudnessAudioIdentity(): String =
    LOUDNESS_IDENTITY_PREFIX + identityField(ContainerPaths.relative(audioUri)) + identityField(durationMs?.toString()) +
        identityField(sourceRevision)

private fun identityField(value: String?): String = if (value == null) "|-1:" else "|${value.length}:$value"

/**
 * Whether [identity] is of this file before the tag saves [save] tells of, which leave the sound as it was. The length
 * in time is not compared: another tag can change what the system makes of it.
 */
private fun TrackDescriptor.isAsBefore(save: AudioCarryOver, identity: String): Boolean =
    sizeBytes == save.newLength &&
        identity.startsWith(LOUDNESS_IDENTITY_PREFIX + identityField(ContainerPaths.relative(audioUri)) + "|") &&
        save.revisions.any { identity.endsWith(identityField(it)) }

internal enum class NormalizationPhase { OFF, WAITING, MEASURING, READY, UNAVAILABLE }

internal data class NormalizationStatus(
    val phase: NormalizationPhase = NormalizationPhase.OFF,
    val reductionDb: Float = 0f,
)

/**
 * Keeps playback volumes matched to measured loudness, measuring lazily as tracks play. The same
 * scan finds where each track's sound begins and ends ([SoundSpan]) for smooth transitions, so it
 * also runs, without changing any volume, while only those are on.
 *
 * There is deliberately no library-wide backfill pass: each track is measured once, while the track
 * before it in the queue plays (or on its own first play when nothing came before), with a bounded
 * streaming background decode, and remembered until its underlying audio identity changes.
 * Measurement failures are retried next session at most — never in a loop while a track plays.
 */
internal class LoudnessNormalizer(
    private val settings: AppSettings,
    private val playback: PlaybackController,
    private val meter: TrackLoudnessMeter,
    private val onStatus: (NormalizationStatus) -> Unit = {},
    /** Fade entries are on (experimental): a row measured before track endings were is measured again. */
    private val fadeEntries: Boolean = false,
    /** The app's own tag saves of a song: they change its file and not its sound. */
    private val tagSaveOf: suspend (TrackId) -> AudioCarryOver? = { null },
) {

    private val measured = MutableStateFlow<Map<String, StoredTrackLoudness>>(emptyMap())
    private val failedThisSession = mutableSetOf<String>()

    /**
     * Decodes in flight by attempt identity, in the app scope rather than the per-track block: the
     * next track's scan carries on when that track starts instead of starting over. Only the
     * measuring blocks below touch it, and they never run concurrently.
     */
    private val inFlight = mutableMapOf<String, Deferred<IntegratedLoudness?>>()
    private lateinit var measureScope: CoroutineScope

    fun start(scope: CoroutineScope) {
        measureScope = scope
        measured.value = decodeTrackLoudness(settings.readTrackLoudnessPayload().orEmpty())
            .let { rows -> if (fadeEntries || rows.values.none { it.fadeMeasured }) rows else rows.mapValues { withoutEndingsUnlessWanted(it.value) } }
        scope.launch {
            combine(measured, settings.normalizeVolume, ::normalizationVolumes)
                .distinctUntilChanged()
                .collect { volumes -> playback.setTrackVolumes(volumes) }
        }
        scope.launch {
            measured.map(::soundSpans).distinctUntilChanged().collect { spans -> playback.setTrackSoundSpans(spans) }
        }
        if (fadeEntries) scope.launch {
            measured.map(::fadeEnds).distinctUntilChanged().collect { ends -> playback.setTrackFadeEnds(ends) }
        }
        scope.launch {
            combine(
                // A temporary track (a file opened from another app) is measured into nothing that outlives it: it
                // plays at its own level, and nothing is stored under an id no library track will ever have.
                playback.state.map { it.track?.takeUnless(::isTemporaryTrack) }.distinctUntilChanged(),
                settings.normalizeVolume,
                settings.crossfadeSeconds.map { it > 0 && boundaryFadeControlsAvailable }.distinctUntilChanged(),
                ::Wanted,
            )
                .collectLatest { (track, enabled, transitions) ->
                    wantsSound = transitions
                    wantsLoudness = enabled
                    keepMeasuring(track.takeIf { enabled || transitions })
                    if (!(enabled || transitions) || track == null) {
                        onStatus(NormalizationStatus(if (enabled) NormalizationPhase.WAITING else NormalizationPhase.OFF))
                        return@collectLatest
                    }
                    if (!enabled) onStatus(NormalizationStatus(NormalizationPhase.OFF))
                    when (val result = ensureMeasured(track, reportsProgress = enabled)) {
                        is Measured.Ready -> if (enabled) reportReady(result.measurement)
                        Measured.Unavailable -> if (enabled) onStatus(NormalizationStatus(NormalizationPhase.UNAVAILABLE))
                    }
                    // Then what plays next, while this track plays, so its first second already
                    // sounds at the right level instead of dipping once a mid-song scan finishes.
                    // Its own key: SMART appending the next row must not restart the scan above.
                    playback.state.map { it.upcomingTrack()?.takeUnless(::isTemporaryTrack) }.distinctUntilChanged().collectLatest { upcoming ->
                        keepMeasuring(track, upcoming)
                        if (upcoming != null && upcoming.id != track.id) ensureMeasured(upcoming, reportsProgress = false)
                    }
                }
        }
    }

    private data class Wanted(val track: TrackDescriptor?, val normalize: Boolean, val transitions: Boolean)

    /** Smooth transitions are on: a row measured before sound edges is measured once more. */
    private var wantsSound = false

    /**
     * Normalization is on: a row measured before a one-channel file was counted as it plays is measured once more
     * ([StoredTrackLoudness.monoAsPlayed]). Off, only the row's sound edges are used, and those stand.
     */
    private var wantsLoudness = false

    private sealed interface Measured {
        data class Ready(val measurement: IntegratedLoudness) : Measured
        data object Unavailable : Measured
    }

    /** Cached when the audio identity still matches; otherwise decoded once per session attempt. */
    private suspend fun ensureMeasured(track: TrackDescriptor, reportsProgress: Boolean): Measured {
        val id = track.id.value
        val audioIdentity = track.loudnessAudioIdentity()
        val attemptIdentity = track.loudnessAttempt()
        val existing = measured.value[id]
        val current = existing?.takeIf { it.audioIdentity == audioIdentity } ?: existing?.let { row ->
            // A new title on the playing song took its level away until the whole file was measured again.
            tagSaveOf(track.id)?.takeIf { track.isAsBefore(it, row.audioIdentity) }
                ?.let { row.copy(audioIdentity = audioIdentity) }
                ?.also { publish(measured.value + (id to it)) }
        }
        val wantsFade = wantsSound && fadeEntries
        if (current != null && (current.monoAsPlayed || !wantsLoudness) &&
            (current.soundMeasured || !wantsSound) && (current.fadeMeasured || !wantsFade)
        ) {
            return Measured.Ready(current.measurement)
        }
        if (existing != null && current == null) {
            // Remove the stale gain before decoding the replacement. Otherwise the old
            // file's attenuation remains audible during the new file's measurement.
            publish(measured.value - id)
        }
        // A row only missing its sound edges, or measured by the earlier meter, keeps its loudness, also while it
        // is measured again.
        val kept = current?.let { Measured.Ready(it.measurement) } ?: Measured.Unavailable
        if (attemptIdentity in failedThisSession) return kept
        if (reportsProgress) onStatus(NormalizationStatus(NormalizationPhase.MEASURING))
        val job = inFlight[attemptIdentity]?.takeUnless { it.isCancelled }
            ?: measureScope.async { measureOrNull(track) }.also { inFlight[attemptIdentity] = it }
        val measurement = try {
            job.await()
        } catch (cancelled: CancellationException) {
            // Our own cancellation rethrows; a scan dropped under us is simply not available now.
            currentCoroutineContext().ensureActive()
            return kept
        }
        currentCoroutineContext().ensureActive()
        if (measurement == null || !measurement.isValid()) {
            failedThisSession += attemptIdentity
            return kept
        }
        publish(measured.value + (id to withoutEndingsUnlessWanted(StoredTrackLoudness(measurement, audioIdentity))))
        return Measured.Ready(measurement)
    }

    /**
     * With fade entries off nothing of a track's ending is kept: not in memory, not in the cache, whose rows then
     * have sound edges and no more.
     */
    private fun withoutEndingsUnlessWanted(stored: StoredTrackLoudness): StoredTrackLoudness =
        if (fadeEntries || (stored.measurement.fade == null && !stored.fadeMeasured)) stored
        else stored.copy(measurement = stored.measurement.copy(fade = null), fadeMeasured = false)

    private suspend fun measureOrNull(track: TrackDescriptor): IntegratedLoudness? = try {
        meter.measure(track)
    } catch (cancelled: CancellationException) {
        throw cancelled
    } catch (failure: Throwable) {
        println("Loudness: measurement failed: $failure")
        null
    }

    /** Scans for anything but the playing and the next track are no longer wanted. */
    private fun keepMeasuring(vararg tracks: TrackDescriptor?) {
        val keep = tracks.mapNotNullTo(HashSet()) { it?.loudnessAttempt() }
        val entries = inFlight.entries.iterator()
        while (entries.hasNext()) {
            val (identity, job) = entries.next()
            // A finished scan stays too: its result may not be published yet, and dropping it would
            // decode the track again from the start.
            if (identity in keep && !job.isCancelled) continue
            job.cancel()
            entries.remove()
        }
    }

    private fun reportReady(measurement: IntegratedLoudness) {
        val volume = measurement.normalizationVolume()
        onStatus(NormalizationStatus(NormalizationPhase.READY, if (volume >= 1f) 0f else -20f * kotlin.math.log10(volume)))
    }

    /** A preference failure must not permanently kill the app-lifetime measurement collector. */
    private fun publish(next: Map<String, StoredTrackLoudness>) {
        measured.value = next
        runCatching { settings.writeTrackLoudnessPayload(encodeTrackLoudness(next)) }
            .onFailure { failure -> println("Loudness: persistence failed: $failure") }
    }
}

private fun TrackDescriptor.loudnessAttempt(): String = "${id.value}|${loudnessAudioIdentity()}"

private fun String.encodeLoudnessHex(): String = encodeToByteArray().joinToString("") { byte ->
    (byte.toInt() and 0xff).toString(16).padStart(2, '0')
}

private fun String.decodeLoudnessHex(): String? {
    if (length % 2 != 0) return null
    return runCatching {
        ByteArray(length / 2) { index ->
            substring(index * 2, index * 2 + 2).toInt(16).toByte()
        }.decodeToString(throwOnInvalidSequence = true)
    }.getOrNull()
}
