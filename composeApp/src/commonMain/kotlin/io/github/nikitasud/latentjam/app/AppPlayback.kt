// SPDX-License-Identifier: Apache-2.0
package io.github.nikitasud.latentjam.app

import io.github.nikitasud.latentjam.history.PickSurface
import io.github.nikitasud.latentjam.smart.associateByIdValue
import androidx.compose.runtime.*
import io.github.nikitasud.latentjam.library.MusicLibrary
import io.github.nikitasud.latentjam.playback.PlaybackController
import io.github.nikitasud.latentjam.playback.ShuffleMode
import io.github.nikitasud.latentjam.playback.allowed
import io.github.nikitasud.latentjam.smart.TrackDescriptor
import io.github.nikitasud.latentjam.smart.TrackId
import kotlinx.coroutines.CancellationException

/** One unconditional composition owner for launch restore and external playback requests. */
@Composable
internal fun PlaybackRestoreEffect(
    playback: PlaybackController,
    library: MusicLibrary,
    /** The library as last scanned, with whether that scan can vouch for what it does not show. */
    request: AutomaticIndexingRequest?,
    playlistsState: PlaylistsState,
    externalAudioOpener: ExternalAudioOpener?,
    onOpenPlayer: () -> Unit,
    /** Shown while a file from another app is being opened, for as long as it runs; see [ExternalAudioOpenEffect]. */
    onOpening: suspend () -> Unit,
    onUnavailable: (ExternalOpenFailure) -> Unit,
) {
    PlaylistShortcutsSync(playlistsState)
    val tracks = request?.tracks
    val authoritative = request?.librarySnapshotAuthoritative == true
    // Here because this owner already holds the scan and the playlists, outside the app shell's one large function.
    SupersededTracksEffect(library, request, playlistsState)
    val restoreAttempt = remember { LaunchRestoreAttempt() }
    // Before any tap on this screen can queue a track into the empty player.
    SideEffect { savedQueueClaim.open { playback.state.value } }
    // The lock player's LatentJam button, after the unlock.
    val openRequested by PlayerOpenRequest.pending.collectAsState()
    LaunchedEffect(openRequested) {
        if (openRequested) {
            PlayerOpenRequest.pending.value = false
            onOpenPlayer()
        }
    }
    val externalAudioRequest = externalAudioOpener?.pending?.collectAsState()?.value
    LaunchedEffect(tracks, playlistsState.playlistsLoaded, externalAudioRequest, restoreAttempt.givenBack) {
        restoreAttempt.songsShown { id -> tracks.orEmpty().any { it.id.value == id } }
        if (restoreAttempt.spent || externalAudioOpener?.pending?.value != null) return@LaunchedEffect
        val loaded = tracks ?: return@LaunchedEffect
        // Restore may asynchronously top up a short SMART future. Wait until its marked
        // playlist policy has been hydrated so those new rows honor the saved preference.
        if (!playlistsState.playlistsLoaded) return@LaunchedEffect
        // An empty snapshot is the pre-permission state, not a library: consuming the one
        // restore attempt on it would silently skip the restore the first REAL load earns.
        if (loaded.isEmpty()) return@LaunchedEffect
        restoreAtLaunch(
            playback, restoreAttempt, savedQueueClaim,
            savedSession = { AppGraph.settings.resumePlayback.value },
            fileWaiting = { externalAudioOpener?.pending?.value != null },
        ) { stored ->
            val outOfReach = request?.outOfReach.orEmpty()
            val shown = (request?.shadowed.orEmpty() + loaded).mapTo(HashSet()) { it.id }
            val merges = DuplicateMerges.read(AppGraph.settings)
            val saved = stored.withMergedCopies { id -> merges.survivorOf(id, shown::contains) }
            // Its song is on a card that is out: the player stays empty and the session stored, until the card is back.
            if (TrackId(saved.trackId) in outOfReach) restoreAttempt.waitForSong(saved.trackId)
            restoreSavedQueue(
                // A session that ended on a file opened from another app resumes it from the app's copy, while
                // that copy lasts.
                playback, saved, withSavedTemporaryTrack(loaded, saved, ::savedTemporaryTrack), authoritative, playlistsState,
                shadowed = request?.shadowed.orEmpty(),
                // The list on screen leaves out more than deleted files: a file whose save is being repaired, a
                // hidden track, a folder switched off. The library still knows those.
                onDevice = { id -> (library.allKnownTracks() + library.shadowedTracks()).any { it.id.value == id } },
                missing = library::missingTrackIds,
                outOfReach = outOfReach,
            )
        }
    }

    // A restore from a scan that could not see every song gave the player the rows it found and kept the stored
    // queue ([HeldResumeQueue]). The first scan that can vouch for itself settles it, or, while it names songs of a
    // card that is out, the one after the card came back: such scans all vouch for themselves, so that is a key too.
    val held by resumeQueueHold.collectAsState()
    val latestRequest by rememberUpdatedState(request)
    LaunchedEffect(authoritative, request?.outOfReach, held, playlistsState.playlistsLoaded) {
        val hold = held ?: return@LaunchedEffect
        if (latestRequest?.librarySnapshotAuthoritative != true || !playlistsState.playlistsLoaded) return@LaunchedEffect
        settleHeldResumeQueue(playback, hold, { latestRequest }, playlistsState)
    }

    ExternalAudioOpenEffect(
        opener = externalAudioOpener,
        library = library,
        tracks = tracks,
        playbackReady = playlistsState.playlistsLoaded,
        userChoiceRevision = { playback.userChoiceRevision },
        onBegin = { restoreAttempt.spendOnExternalOpen() },
        onOpening = onOpening,
        onPlay = { track ->
            AppGraph.queueSource.value = null
            // A temporary track (a file not in the library) is no pick anything learns from.
            if (!isTemporaryTrack(track)) PersonalSignals.pick(PickSurface.EXTERNAL)
            playback.play(listOf(track), 0)
            // Only now may the copy of the file opened before this one go: until here it could still be playing. And
            // only when the player took this track: a start that another request overtook has changed nothing.
            if (isTemporaryTrack(track) && track.id.value in namedTemporaryTracks(null, playback.state.value)) {
                temporaryTrackStarted(track)
            }
            onOpenPlayer()
        },
        onUnavailable = { failure ->
            restoreAttempt.externalOpenFoundNothing()
            onUnavailable(failure)
        },
        onNotPlayed = { track ->
            // Unless it is the very file that is in the queue already, opened a second time.
            if (isTemporaryTrack(track) && track.id.value !in namedTemporaryTracks(null, playback.state.value)) {
                temporaryTrackNotPlayed(track)
            }
        },
    )

    // Copies of files opened in an earlier run that nothing names any more. After the library and the playlists have
    // loaded, as the restore is: the saved session is read by then, and it is what says which copy is still wanted.
    LaunchedEffect(tracks != null, playlistsState.playlistsLoaded) {
        if (temporaryCopiesSwept || tracks == null || !playlistsState.playlistsLoaded) return@LaunchedEffect
        temporaryCopiesSwept = true
        temporaryCopiesAtLaunch(namedTemporaryTracks(AppGraph.settings.resumePlayback.value, playback.state.value))
    }

}

/** The launch restore of [savedSession], made by [restore] unless the player has something else by then. */
internal suspend fun restoreAtLaunch(
    playback: PlaybackController,
    attempt: LaunchRestoreAttempt,
    claim: SavedQueueClaim,
    savedSession: () -> ResumePlayback?,
    fileWaiting: () -> Boolean,
    restore: suspend (ResumePlayback) -> Unit,
) {
    attempt.spendOnRestore()
    val saved = savedSession()
    if (saved == null) {
        claim.settle()
        return
    }
    try {
        // A widget, Quick Settings, Bluetooth, or Android Auto may have resumed the platform
        // session before this composition existed. Import that state before deciding whether
        // launch restore is needed; replacing it here would pause live playback.
        playback.synchronizeWithPlatformSession()
        if (fileWaiting()) {
            // The file takes the restore's place. It may turn out not to be playable: the restore is owed until then.
            attempt.restoreCutShort()
            return
        }
        // Something already sounding (an external controller, a fast user) wins outright.
        if (shouldApplySavedPlaybackAfterPlatformSync(playback.state.value, claim.owed)) restore(saved)
        claim.settle()
    } catch (cancelled: CancellationException) {
        // The library is published again a moment after a launch that found new or retagged files (their
        // genres are read and the list goes out richer), and that restarts the effect: the restore was
        // cancelled while it connected to the platform session, the new run found the attempt spent, and that
        // launch had no saved queue at all. A restore cut short is owed again; the run that replaces this one
        // makes it, from the newer list, unless a file from another app is waiting by then.
        attempt.restoreCutShort()
        throw cancelled
    }
}

/** Once per process, not per screen: a second screen of the app must not sweep what the first is waiting for. */
private var temporaryCopiesSwept = false

/**
 * The one restore of the saved session a launch gets, and who spent it. A file opened from another app takes the
 * place of the restore, so it spends the attempt before it is resolved. When that file turns out not to be in the
 * library nothing has replaced the saved session: the attempt is given back and the restore runs after all. Without
 * that, opening an unplayable file on a cold start left the player empty for the whole run.
 */
@Stable
internal class LaunchRestoreAttempt {
    var spent by mutableStateOf(false)
        private set

    /** How many times an attempt was given back; a key of the restore effect, which has to run again then. */
    var givenBack by mutableIntStateOf(0)
        private set

    private var spentOnExternalOpen = false

    /** The saved song a restore left out because its card is out, and with it the whole queue. */
    private var waitedSong: String? = null

    fun waitForSong(id: String) {
        waitedSong = id
    }

    /**
     * The library was read again: when it shows the song that was waited for ([isShown]), the restore is owed once
     * more. It still yields to whatever the player has by then ([shouldApplySavedPlaybackAfterPlatformSync]).
     */
    fun songsShown(isShown: (String) -> Boolean) {
        val id = waitedSong ?: return
        if (!spent || !isShown(id)) return
        waitedSong = null
        spent = false
    }

    fun spendOnRestore() {
        waitedSong = null
        spent = true
        spentOnExternalOpen = false
    }

    /** No effect once the restore itself ran: a file opened later in the run changes nothing about the launch. */
    fun spendOnExternalOpen() {
        if (spent) return
        spent = true
        spentOnExternalOpen = true
    }

    /** The restore was cancelled on its way: the attempt it spent is given back, and the effect runs again. */
    fun restoreCutShort() {
        if (!spent || spentOnExternalOpen) return
        spent = false
        givenBack++
    }

    fun externalOpenFoundNothing() {
        if (!spentOnExternalOpen) return
        spentOnExternalOpen = false
        spent = false
        givenBack++
    }
}

/**
 * Puts the saved session [saved] into the player, paused, from the library [loaded]. When that scan cannot vouch
 * for what it does not show ([authoritative] false) and rows of the stored queue are missing from it, the player
 * gets the rows that are there and the stored queue is kept ([resumeQueueHold]).
 */
private suspend fun restoreSavedQueue(
    playback: PlaybackController,
    saved: ResumePlayback,
    loaded: List<TrackDescriptor>,
    authoritative: Boolean,
    playlistsState: PlaylistsState,
    /** Songs [loaded] lists another copy of ([AutomaticIndexingRequest.shadowed]): a queue that names one keeps it. */
    shadowed: List<TrackDescriptor>,
    /**
     * Given when a hold is being settled ([settleHeldResumeQueue]): asked right before the queue is handed to the
     * player, and a "no" leaves the player as it is. The hold is then not assigned either: the saved session's
     * writer ends it once the player has the new queue. The mode is the player's own already and is not set again.
     */
    stillWanted: (() -> Boolean)? = null,
    /**
     * Whether the device still has the track of this id though [loaded] does not show it. Asked only when the
     * saved track is not in [loaded]; a track that is only out of sight is not gone, and its queue waits for it
     * ([resumeStart]). The default says it is there, which keeps the queue as it is stored.
     */
    onDevice: suspend (String) -> Boolean = { true },
    /** Which songs are certainly not on the device ([savedTrackIsGone]). The default is certain of none. */
    missing: suspend (Collection<TrackId>) -> Set<TrackId> = { emptySet() },
    /** Songs of a card the system no longer lists ([AutomaticIndexingRequest.outOfReach]): the queue waits for them. */
    outOfReach: Set<TrackId> = emptySet(),
) {
    val assignHold = stillWanted == null
    // The mode is the more important half — restore it even when the track is gone
    // (deleted, SD card unmounted): SMART being on is what the user asked to keep.
    // While SMART is switched off a session saved in SMART comes back in plain order, with its rows as plain rows.
    val storedMode = ShuffleMode.entries.firstOrNull { it.name == saved.shuffleMode }
    val savedMode = storedMode?.allowed(AppGraph.settings.smartEnabled.value)
    val smartKept = savedMode == storedMode
    if (stillWanted == null) savedMode?.let { playback.setShuffleMode(it) }
    // Prefer the queue that was ACTUALLY playing — a playlist stays that playlist across
    // a restart. Tracks deleted meanwhile drop out; if the saved track itself is gone or
    // no queue was saved, fall back to wrapping the track in the whole library.
    val byId = (shadowed + loaded).associateByIdValue()
    val resolvedSavedQueue = saved.queueTrackIds.mapIndexedNotNull { persistedIndex, id ->
        byId[id]?.let { persistedIndex to it }
    }
    val savedQueue = resolvedSavedQueue.map { it.second }
    val trackKnown = saved.trackId in byId || TrackId(saved.trackId) in outOfReach || onDevice(saved.trackId)
    val trackGone = savedTrackIsGone(saved.trackId, authoritative, trackKnown, missing)
    val start = resumeStart(saved, resolvedSavedQueue, authoritative = trackGone, trackKnown = trackKnown)
    val savedQueueIndex = start?.index ?: -1
    // Oversized sources are omitted from frequently-written preferences. Tracks rebuild
    // from the library; a stable playlist id rebuilds current membership. A deleted
    // playlist resolves to known-empty, never to the generated SMART tail.
    val savedSourceQueue = resolveResumeSourceQueue(
        saved = saved,
        library = loaded,
        playlists = playlistsState.playlists,
        playlistsAvailable = playlistsState.playlistsAvailableForSourceRestore,
        playlistOrders = AppGraph.settings.playlistSortOrders.value,
        plays = playsForResume(saved, AppGraph.settings.playlistSortOrders.value),
        shadowed = shadowed,
    )
    // Assigned either way: a hold left by an earlier restore does not describe this one.
    if (assignHold) {
        resumeQueueHold.value = if (savedQueueIndex < 0) null else {
            heldResumeQueue(
                saved, resolvedSavedQueue.map { it.first }, byId::containsKey, authoritative,
                // Before the restore below: its own start is nobody's hand, a request made after it is.
                madeAt = playback.resumeHoldMoment(),
                outOfReach = outOfReach,
            )
        }
    }
    if (stillWanted?.invoke() == false) return
    val choicesBefore = playback.userChoiceRevision
    if (savedQueueIndex >= 0) {
        playback.restoreQueue(
            tracks = savedQueue,
            startIndex = savedQueueIndex,
            positionMs = start?.positionMs ?: saved.positionMs,
            // Null is the legacy state (no source was ever persisted); an empty v2 source
            // is meaningful when every original playlist row was deleted while a
            // generated SMART current row survived.
            sourceTracks = savedSourceQueue,
            smartContinuationIds = if (smartKept) saved.smartContinuationIds.mapTo(HashSet(), ::TrackId) else emptySet(),
            smartPlanPositions = if (smartKept) saved.smartPlanPositions.mapKeys { (id, _) -> TrackId(id) } else emptyMap(),
        )
    }
    val current = byId[saved.trackId]
    if (savedQueueIndex < 0 && current != null) {
        val fallbackSource = savedSourceQueue ?: loaded
        val fallback = fallbackResumeQueue(
            mode = savedMode,
            current = current,
            source = fallbackSource,
        )
        playback.restoreQueue(
            tracks = fallback.liveQueue,
            startIndex = fallback.currentIndex,
            positionMs = restoredPositionMs(
                saved.positionMs, current, lastRow = fallback.currentIndex == fallback.liveQueue.lastIndex,
            ),
            sourceTracks = fallbackSource,
        )
    }
    if ((savedQueueIndex >= 0 || current != null) &&
        savedQueueTookThePlayer(playback.state.value, choicesBefore, playback.userChoiceRevision)
    ) {
        // The restored player keeps saying where its queue came from. An unknown kind
        // from another build degrades to no label, same as the mode above.
        AppGraph.queueSource.value = saved.savedQueueSource(AppGraph.settings.rememberSearches.value)
    }
}

/**
 * Settles [hold] against the first scan that can vouch for itself ([request]). Rows that scan shows and the player
 * lacks are put back by restoring the stored queue again at the player's own track and position; with none to put
 * back the missing rows are gone, and the queue is stored as it is from then on. While one of them is on a card that
 * is out ([waitsForStorage]) nothing is settled. It waits for a pause, since a
 * restore loads its queue paused, and does nothing once the listener has another queue or has used the player
 * since the hold was made ([listenerActedSince]): the hold then stays, and the next start restores the stored queue.
 */
private suspend fun settleHeldResumeQueue(
    playback: PlaybackController,
    hold: HeldResumeQueue,
    request: () -> AutomaticIndexingRequest?,
    playlistsState: PlaylistsState,
) {
    putBackHeldQueue(playback, hold.madeAt) { now, stillWanted ->
        val current = request()?.takeIf { it.librarySnapshotAuthoritative } ?: return@putBackHeldQueue
        if (resumeQueueHold.value !== hold) return@putBackHeldQueue
        val liveIds = now.queue.map { it.id.value }
        val source = AppGraph.queueSource.value
        val saved = now.track?.let { track ->
            hold.storedFor(
                ResumePlayback(
                    trackId = track.id.value,
                    shuffleMode = now.shuffleMode.name,
                    positionMs = now.positionMs.coerceAtLeast(0L),
                    sourceKind = source?.kind?.name,
                    sourceName = source?.name,
                    sourceReference = source?.reference,
                    queueTrackIds = liveIds,
                    queueIndex = now.queueIndex,
                    smartContinuationIds = now.smartContinuationIds.mapTo(HashSet()) { it.value },
                    smartPlanPositions = now.smartPlanPositions.mapKeys { (id, _) -> id.value },
                    sourceQueueTrackIds = now.sourceQueue.map { it.id.value },
                    sourceQueuePersisted = true,
                    queueId = now.queueId,
                ),
            )
        }
        val liveSourceIds = now.sourceQueue.map { it.id.value }
        if (saved != null && waitsForStorage(saved, current.outOfReach, liveIds, liveSourceIds)) return@putBackHeldQueue
        val known = (current.tracks + current.shadowed).mapTo(HashSet()) { it.id.value }
        if (saved == null || !regainsRows(saved, known, liveIds, liveSourceIds)) {
            resumeQueueHold.compareAndSet(hold, null)
            return@putBackHeldQueue
        }
        // The hold is left as it is: a player that takes the queue shows other rows, which ends the hold where the
        // session is written; one that declines (the listener pressed play meanwhile) still needs it.
        val library = withSavedTemporaryTrack(current.tracks, saved, ::savedTemporaryTrack)
        // Only now: a kept track in a merged copy's place is no row the scan brought back. The merge may be newer than
        // the start's own reading of them.
        val merges = DuplicateMerges.read(AppGraph.settings)
        val shown = (library + current.shadowed).mapTo(HashSet()) { it.id }
        val standing = saved.withMergedCopies { id -> merges.survivorOf(id, shown::contains) }
        restoreSavedQueue(playback, standing, library, authoritative = true, playlistsState, current.shadowed, stillWanted)
    }
}

/** Whether a library holding [known] has a row of [saved]'s queue or source that the player ([liveIds], [liveSourceIds]) lacks. */
internal fun regainsRows(
    saved: ResumePlayback,
    known: Set<String>,
    liveIds: List<String>,
    liveSourceIds: List<String>,
): Boolean {
    val live = liveIds.toHashSet()
    val liveSource = liveSourceIds.toHashSet()
    return saved.queueTrackIds.any { it in known && it !in live } ||
        saved.sourceQueueTrackIds.any { it in known && it !in liveSource }
}
