/*
 * Copyright (c) 2026 LatentJam Project
 * SPDX-License-Identifier: Apache-2.0
 */
package io.github.nikitasud.latentjam.playback

import io.github.nikitasud.latentjam.smart.TrackDescriptor
import io.github.nikitasud.latentjam.smart.TrackId
import kotlinx.coroutines.flow.Flow
import kotlinx.coroutines.flow.StateFlow
import kotlinx.coroutines.flow.emptyFlow
import org.koin.core.module.Module

/**
 * The three shuffle positions — LatentJam's signature control.
 *
 * [SMART] delegates next-track choice to a [NextTrackChooser] backed by the
 * local similarity engine. If the chooser cannot answer yet, SMART abstains
 * rather than presenting a random track as a recommendation — and keeps
 * playing with a labelled [NextTrackChooser.continuation] instead of stopping.
 */
public enum class ShuffleMode { OFF, ON, SMART }

/**
 * The mode after [this] in the cycle: OFF → ON → SMART → OFF, or OFF → ON → OFF while SMART is switched off in
 * settings ([smartAvailable] false). One rule for the player's button, the notification, the widgets and both platforms.
 */
public fun ShuffleMode.next(smartAvailable: Boolean = true): ShuffleMode = when (this) {
    ShuffleMode.OFF -> ShuffleMode.ON
    ShuffleMode.ON -> if (smartAvailable) ShuffleMode.SMART else ShuffleMode.OFF
    ShuffleMode.SMART -> ShuffleMode.OFF
}

/** [this], or OFF for SMART while SMART is switched off: a saved or requested SMART mode becomes plain order. */
public fun ShuffleMode.allowed(smartAvailable: Boolean): ShuffleMode =
    if (!smartAvailable && this == ShuffleMode.SMART) ShuffleMode.OFF else this


/** Repeat positions: no repeat, repeat the queue, repeat one track. */
public enum class RepeatMode { OFF, ALL, ONE }

/** Why a track began to play. */
public enum class StartCause {
    /**
     * The listener started playback here: tapped this track in a list, search, a menu or the queue,
     * or started a collection (Play, Shuffle) that opens with it.
     */
    USER_PICK,

    /** The previous track ended and playback moved on by itself. */
    AUTO_ADVANCE,

    /** The listener pressed Next, from the app or any other controller; the queue chose the track. */
    SKIP_NEXT,

    /** The listener pressed Previous and playback returned to this track. */
    SKIP_PREVIOUS,

    /** The same track played again by itself: repeat-one, or a queue of one track under repeat-all. */
    REPEAT,

    /**
     * The previous track ended and playback moved on to a track the listener queued by hand: Play
     * next, Add to queue, or a row moved closer to the playhead.
     */
    QUEUED,
}

/**
 * How the playback instance of [trackId] began.
 *
 * [sequence] grows with every instance, so the same track playing again (repeat-one) is still told
 * apart. A player may publish its next track a moment before it has classified how that track
 * began; such a [NowPlaying] still carries the previous start, which [trackId] and [sequence]
 * expose as stale to anyone pairing the two.
 *
 * @property cause Null when the controller saw the instance begin but cannot say why — a queue
 *   restored at launch, or a queue another app replaced.
 */
public data class PlaybackStart(
    public val sequence: Long,
    public val trackId: TrackId,
    public val cause: StartCause?,
)

/** Past this position, Previous restarts the current track instead of selecting its predecessor. */
public const val PREVIOUS_RESTART_THRESHOLD_MS: Long = 3_000L

/**
 * Snapshot of what is playing right now — the UI's single source of truth.
 *
 * While playing, implementations refresh [positionMs] on a coarse ticker
 * (~2×/s) — plenty for a seek bar, cheap enough to ignore.
 *
 * @property positionMs Playhead position within the current track.
 * @property durationMs Current track duration (0 when unknown).
 * @property queue The play queue in order (immutable snapshot; rebuilt only
 *   when the queue actually changes, so ticker emissions share the same list).
 * @property queueIndex Index of the current track in [queue], -1 when empty.
 * @property sourceQueue Canonical natural-order queue from which playback was started. SMART may
 *   replace [queue]'s future with recommendations, but this source remains intact so leaving SMART
 *   and restoring a saved session can return to the original playlist or collection.
 * @property showPauseButton Transport intent, including brief buffering after a seek. Separate
 *   from [isPlaying], so controls stay stable without counting buffering as listening time.
 * @property smartContinuationIds Queue rows SMART appended to keep playing while it could not
 *   recommend — see [NextTrackChooser.continuation]. The UI labels them, because a track that is
 *   merely unheard must never be presented as something the recommender chose.
 * @property smartPlanPositions Queue rows SMART recommended, each with its position in the plan it
 *   was served from ([SmartChoice.planPosition]). Continuations and rows the listener supplied have
 *   none.
 * @property playbackStart How the playback instance at the playhead began; see [PlaybackStart].
 * @property pausedAtItemEnd The player stopped by itself at the end of the current row and stays there, as it does
 *   while the sleep timer waits for the end of the track ([PlaybackController.setFinishingCurrentTrack]). It says the
 *   row was played out even where [durationMs] is unknown or longer than the audio. False on a player that moves on
 *   to the next row instead.
 * @property awaitsSavedQueue The player holds only what the listener queued by hand while it was empty, and none of it
 *   has played. A restore of the saved queue adds these rows to it; until then they do not replace that queue.
 * @property queueId Which queue this is: another number for each queue put into the player as a whole (a start, a
 *   restore, one from outside the app, and the one SMART builds or leaves when it is switched on or off). Rows added,
 *   removed, moved or shuffled leave it the same, however few of the first rows remain.
 * @property cameBackByItself The music plays because the system gave the sound back after a call or Siri, not because
 *   somebody pressed Play: true until it stops again, or until it turns out that a press was behind it. A player that keeps showing Pause meanwhile never says it.
 */
public data class NowPlaying(
    public val track: TrackDescriptor? = null,
    public val isPlaying: Boolean = false,
    public val shuffleMode: ShuffleMode = ShuffleMode.OFF,
    public val repeatMode: RepeatMode = RepeatMode.OFF,
    public val positionMs: Long = 0,
    public val durationMs: Long = 0,
    public val queue: List<TrackDescriptor> = emptyList(),
    public val queueIndex: Int = -1,
    public val sourceQueue: List<TrackDescriptor> = emptyList(),
    public val showPauseButton: Boolean = isPlaying,
    public val smartContinuationIds: Set<TrackId> = emptySet(),
    public val smartPlanPositions: Map<TrackId, Int> = emptyMap(),
    public val playbackStart: PlaybackStart? = null,
    public val pausedAtItemEnd: Boolean = false,
    public val awaitsSavedQueue: Boolean = false,
    public val queueId: Long = 0L,
    public val cameBackByItself: Boolean = false,
)

/**
 * A SMART recommendation and where it sits in the plan it was served from.
 *
 * @property planPosition 1 for the first track after the plan's seed, counting every planned slot
 *   even when an earlier one became ineligible; null when the chooser does not plan ahead.
 */
public data class SmartChoice(
    public val track: TrackDescriptor,
    public val planPosition: Int? = null,
)

/**
 * Strategy for picking the next track in [ShuffleMode.SMART].
 *
 * Kept as a port so :core:playback never depends on the similarity engine —
 * the app graph adapts [io.github.nikitasud.latentjam.smart.SimilarityEngine]
 * into this shape. Return `null` to abstain; the controller keeps the queue
 * short and retries when more local index data is available.
 */
public interface NextTrackChooser {
    public suspend fun choose(
        current: TrackDescriptor,
        recentIds: List<TrackId>,
        candidates: List<TrackDescriptor>,
    ): SmartChoice?

    /**
     * What keeps the music going when [choose] abstains — explicitly NOT a recommendation.
     *
     * Abstention is correct (a random track presented as SMART's work would be a lie), but
     * silence is not: the queue used to simply end, and because SMART only tops up on queue
     * transitions, nothing ever asked again. Implementations return a track the listener has not
     * heard, or heard longest ago, so playback continues honestly until the recommender can
     * answer; the controller labels those rows and returns to real recommendations at the next
     * transition. Returning `null` — genuinely nothing left to play — still ends the queue.
     */
    public suspend fun continuation(
        current: TrackDescriptor,
        recentIds: List<TrackId>,
        candidates: List<TrackDescriptor>,
    ): TrackDescriptor? = null

    /**
     * The track [choose] has just returned was not put into the queue, which had changed meanwhile: it does not count
     * as served. Not called for a row the listener takes out of the queue.
     */
    public suspend fun declined(id: TrackId) {}
}

/**
 * Playback port for the shared UI.
 *
 * Platform implementations own the real player (Media3/ExoPlayer behind a
 * media-session service on Android; AVQueuePlayer on iOS, later). All
 * functions are main-safe suspends; [state] is safe to collect anywhere.
 * Like every port in this codebase, no platform or player types appear here.
 */
/**
 * One track that could not be played, for a reason that is the file's. [unsupportedFormat]: the device has no decoder
 * for it (another player may); otherwise the file could not be read (moved, deleted, storage gone, damaged). A failure
 * of the audio output or of a decoder that knows the format is not reported: the file is not at fault there.
 */
public class PlaybackFailure(
    public val trackId: TrackId,
    public val unsupportedFormat: Boolean,
    /** The track's title as the player held it, for a row the queue no longer lists. */
    public val title: String? = null,
)

public interface PlaybackController {

    /** Live now-playing snapshot. */
    public val state: StateFlow<NowPlaying>

    /**
     * Tracks playback gave up on by itself: it moved past them to the next row, or stopped at them when none was left.
     * For telling the listener why a track did not play; nothing is emitted by an implementation that does not report.
     */
    public val playbackFailures: Flow<PlaybackFailure> get() = emptyFlow()

    /**
     * Advances when the listener requests play or transport changes. Slow external-file lookup
     * snapshots this before resolving, so it cannot replace a newer explicit choice. Position
     * ticks, automatic transitions and saved-session restoration do not advance this revision.
     * Platforms without deferred external-file opening may keep the default.
     */
    public val userPlaybackRevision: Long get() = 0L

    /**
     * Advances only when the listener chooses what plays: a new queue, or a row of the queue. Pause, seek, next and
     * previous do not count. A file opened from another app may take as long to resolve as its copy takes, and the
     * listener may well pause or skip what is still playing meanwhile; only another choice of music takes the place
     * of the file they asked for. Platforms without deferred external-file opening may keep the default.
     */
    public val userChoiceRevision: Long get() = 0L

    /**
     * Synchronizes [state] with an already-running platform session before launch restore decides
     * whether the saved queue is still needed. Platforms whose player state is already local can
     * keep the default no-op.
     */
    public suspend fun synchronizeWithPlatformSession(): Unit = Unit

    /**
     * Supplies the complete on-device library SMART may recommend from.
     *
     * This is deliberately separate from [play]: a tap in Search can start from a one-result
     * filtered list, while SMART must still see the whole library. Implementations retain only
     * descriptors; audio and model inference remain inside the local similarity engine. An empty
     * list is an explicit empty candidate universe, not permission to fall back to [play]'s queue.
     * Replacing this while SMART is active removes newly ineligible tracks from the future tail but
     * preserves playback history and the current track.
     */
    public suspend fun setSmartLibrary(tracks: List<TrackDescriptor>)

    /**
     * Sets how many SMART-selected tracks are kept ahead of the playhead.
     * Implementations clamp invalid values and top up an active SMART queue when this grows.
     */
    public suspend fun setSmartQueueLength(length: Int)

    /**
     * Invalidates recommendations that have not played yet after SMART's planning policy changes.
     *
     * Implementations preserve queue history and the current row, discard only the unplayed SMART
     * future, reject any chooser result computed under the previous policy, and refill the queue
     * using the current policy. A no-op outside [ShuffleMode.SMART].
     */
    public suspend fun invalidateSmartFuture()

    /**
     * Per-track playback volume multipliers in `(0, 1]`, keyed by track id; a missing id plays at
     * full volume. Volume-normalization support: the app computes attenuation from measured
     * loudness and pushes the complete map here. Platforms without an app-level gain stage keep
     * the default no-op and simply play unnormalized.
     */
    public suspend fun setTrackVolumes(volumes: Map<String, Float>) {}

    /**
     * Where each measured track's sound begins and ends, keyed by track id; a missing id has its
     * edges at the file's. An overlap ends at the outgoing track's last sound and the next track
     * comes in at its first. Platforms without overlapping transitions keep the default no-op.
     */
    public suspend fun setTrackSoundSpans(spans: Map<String, SoundSpan>) {}

    /**
     * How each measured track ends ([FadeEnd]), keyed by track id, for fade entries. Only read
     * while [setFadeEntry] has a rule. Platforms without overlapping transitions keep the no-op.
     */
    public suspend fun setTrackFadeEnds(ends: Map<String, FadeEnd>) {}

    /**
     * Fade entries (experimental): with a [rule], a seam whose outgoing track fades out on its own
     * brings the next track in under that fade, from where [rule] puts its start; other seams keep
     * the crossfade. Null, the default, turns them off. Only with the crossfade slider above 0.
     */
    public suspend fun setFadeEntry(rule: FadeEntryRule?) {}

    /**
     * Softens track boundaries by fading amplitude over the first/last [seconds] of each track;
     * 0 restores hard cuts. Composes multiplicatively with [setTrackVolumes]. Platforms without
     * an app-level gain stage keep the default no-op.
     */
    public suspend fun setCrossfadeSeconds(seconds: Int) {}

    /**
     * Whether SMART sizes each crossfade to the two tracks it joins (issue #25): the slider for a
     * next track that belongs with the current one, shorter across a change of sound or pace.
     */
    public suspend fun setAdaptiveCrossfade(enabled: Boolean) {}

    /**
     * Whether playback stops when the current track ends (the sleep timer's "end of track"). While
     * it does, the next track's opening must not sound under this one's end: the track fades out on
     * its own. Platforms without overlapping transitions keep the default no-op.
     */
    public suspend fun setFinishingCurrentTrack(finishing: Boolean) {}

    /**
     * Replaces the queue with [tracks] and starts playing the one at
     * [startIndex]. The list remains the natural OFF/ON playback source; SMART draws from the
     * complete library supplied by [setSmartLibrary].
     *
     * [smartPlanPositions] marks rows a SMART plan put in [tracks], by their position in it — a
     * journey planned by the caller and played as an ordinary queue — so they are reported in
     * [NowPlaying.smartPlanPositions] like the rows SMART appends itself.
     */
    public suspend fun play(
        tracks: List<TrackDescriptor>,
        startIndex: Int,
        smartPlanPositions: Map<TrackId, Int> = emptyMap(),
    )

    /**
     * As [play], but in [ShuffleMode.SMART] [tracks] stay in order as the head of the queue and
     * SMART continues after the last of them — for curated starts (For You rows, mixes,
     * collections) whose order is the point. [play] in SMART mode keeps only the tapped track.
     * OFF and ON behave exactly as [play]; implementations without the distinction may keep the
     * default.
     */
    public suspend fun playInOrder(
        tracks: List<TrackDescriptor>,
        startIndex: Int,
        smartPlanPositions: Map<TrackId, Int> = emptyMap(),
    ): Unit = play(tracks, startIndex, smartPlanPositions)

    /**
     * Appends [tracks] after the queue's last row as rows a SMART plan chose — reported in
     * [NowPlaying.smartPlanPositions] at [smartPlanPositions], unlike [addToQueue], which records
     * a listener's own pick. For a SMART continuation planned after a queue was started. The default
     * appends them as ordinary rows.
     */
    public suspend fun appendSmartPlan(
        tracks: List<TrackDescriptor>,
        smartPlanPositions: Map<TrackId, Int>,
    ) {
        tracks.forEach { addToQueue(it) }
    }

    /** Pauses if playing, resumes if paused. No-op with an empty queue. */
    public suspend fun togglePlayPause()

    /** Pauses playback without ever starting it. No-op when already paused or the queue is empty. */
    public suspend fun pause()

    /** Skips to the next track (choosing one first in [ShuffleMode.SMART] if needed). */
    public suspend fun next()

    /** Returns to the previous track (or restarts the current one, player-standard). */
    public suspend fun previous()

    /** Moves the playhead within the current track. */
    public suspend fun seekTo(positionMs: Long)

    /** Jumps to the queue entry at [queueIndex] (no-op when out of range). */
    public suspend fun playAt(queueIndex: Int)

    /** Advances OFF → ON → SMART → OFF (without the SMART step while SMART is switched off) and returns the new mode. */
    public suspend fun cycleShuffleMode(): ShuffleMode

    /**
     * Whether SMART exists as a mode at all: false while the user has SMART switched off in settings. Then the cycle has
     * no SMART step, a request for SMART (a saved session, a widget, a head unit) becomes OFF, and a queue playing in
     * SMART goes on in plain order with what it already holds. Not suspending, so it can be set before anything is
     * restored.
     */
    public fun setSmartAvailable(available: Boolean) {}

    /** Applies [mode] directly — restoring a persisted session, not a user tap on the cycle. */
    public suspend fun setShuffleMode(mode: ShuffleMode)

    /**
     * Loads [tracks] as the live queue with [startIndex] current at [positionMs] — PAUSED.
     *
     * The launch-restore path: the last session's track reappears in the player ready to
     * continue, but nothing sounds until the user asks. Because playback has not started, the
     * history recorder opens no session for the restored track unless it actually plays.
     * [sourceTracks] is the canonical natural-order queue retained across SMART planning. It is
     * separate because [tracks] may be a saved SMART queue containing generated recommendations.
     * `null` keeps sessions written before source queues were persisted backward compatible by
     * using [tracks]. An explicitly empty list is meaningful: the saved source existed but every
     * row was deleted while a generated SMART current row survived.
     * [smartContinuationIds] restores the saved labels and continuation budget before any top-up.
     * [smartPlanPositions] restores [NowPlaying.smartPlanPositions], so the saved recommendations
     * still count as SMART's after a restart.
     */
    public suspend fun restoreQueue(
        tracks: List<TrackDescriptor>,
        startIndex: Int,
        positionMs: Long,
        sourceTracks: List<TrackDescriptor>? = null,
        smartContinuationIds: Set<TrackId> = emptySet(),
        smartPlanPositions: Map<TrackId, Int> = emptyMap(),
    )

    /** Advances OFF → ALL → ONE → OFF and returns the new mode. */
    public suspend fun cycleRepeatMode(): RepeatMode

    /**
     * Drops every queue entry whose id is NOT in [trackIds] — the reconciliation call for
     * tracks deleted from the device while queued. Removing the current entry behaves like
     * that track ending: playback moves on rather than clinging to a file that no longer
     * exists. The source queue loses such entries too, also when the queue shows none of them.
     * A no-op when everything in both is still present.
     */
    public suspend fun retainQueue(trackIds: Set<TrackId>)

    /**
     * Swaps in fresh descriptors for queued tracks whose tags changed (a tag edit). What plays is
     * untouched: queue, order, position and play state stay. The current track's title, artist,
     * album and artwork update in the player, the notification and the lock screen. Tracks that
     * are not queued are ignored.
     */
    public suspend fun refreshTracks(tracks: List<TrackDescriptor>)

    /**
     * Reads the files at [audioUris] again if the player has one of them loaded, keeping queue, order, position and
     * play state. For files a tag save wrote anew under the same address: their audio starts at another byte, and a
     * player that read the old layout plays from the wrong place until it reads the file again. The default does
     * nothing, for a player that keeps reading the file it opened (a save there puts a new file in the old one's
     * place).
     */
    public suspend fun rereadFiles(audioUris: Set<String>) {}

    /** Inserts [track] directly after the current one. */
    public suspend fun playNext(track: TrackDescriptor)

    /** Appends [track] to the end of the queue. */
    public suspend fun addToQueue(track: TrackDescriptor)

    /**
     * Moves the queue entry at [from] to position [to], both in [NowPlaying.queue] order.
     * Out-of-range indices are ignored. Under the random shuffle mode the visible order is a
     * traversal over a differently-ordered player, so implementations may ignore the request —
     * callers hide the reorder affordance there.
     */
    public suspend fun moveQueueItem(from: Int, to: Int)

    /**
     * Removes the queue entry at [index] ([NowPlaying.queue] order). Removing the current entry
     * behaves like that track ending: playback advances on its own.
     */
    public suspend fun removeQueueItem(index: Int)
}

/**
 * Koin bindings for [PlaybackController] on this platform. The Android actual
 * resolves an `android.content.Context` and a [NextTrackChooser] from the
 * graph; the app's modules must bind both.
 */
public expect fun playbackModule(): Module
