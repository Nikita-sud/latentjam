/*
 * Copyright (c) 2026 LatentJam Project
 * SPDX-License-Identifier: Apache-2.0
 */
package io.github.nikitasud.latentjam.app.sync

import androidx.compose.runtime.Composable
import io.github.nikitasud.latentjam.history.Favorites
import io.github.nikitasud.latentjam.library.Playlists
import io.github.nikitasud.latentjam.smart.TrackId
import kotlinx.coroutines.CoroutineScope
import kotlinx.coroutines.CoroutineStart
import kotlinx.coroutines.FlowPreview
import kotlinx.coroutines.Job
import kotlinx.coroutines.cancelAndJoin
import kotlinx.coroutines.delay
import kotlinx.coroutines.flow.MutableStateFlow
import kotlinx.coroutines.flow.StateFlow
import kotlinx.coroutines.flow.debounce
import kotlinx.coroutines.flow.drop
import kotlinx.coroutines.flow.merge
import kotlinx.coroutines.flow.update
import kotlinx.coroutines.joinAll
import kotlinx.coroutines.launch
import org.koin.core.module.Module

/** The folder the listener chose for sync, kept by the platform with the right to read and write it. */
internal interface SyncPlace {
    /** Its name as the listener knows it; null while sync is off. */
    val chosen: StateFlow<String?>

    /** The device's make and model. Never the name the listener gave it, which is often a person's. */
    val deviceName: String

    fun folder(): SyncFolder?

    /** Switches sync off and gives the folder back to the system. */
    suspend fun forget()

    /** Gives up a file the system waits for just now, in whatever pass that is. */
    fun stopWaiting() = Unit

    /** Runs [work] so that leaving the app does not stop it at once, as far as the system allows. */
    suspend fun keepingAwake(work: suspend () -> Unit)
}

internal expect fun syncPlaceModule(): Module

/** Opens the system's folder picker. [onChosen] gets whether the folder can be used; nothing is said of backing out. */
@Composable
internal expect fun rememberSyncFolderPicker(onChosen: (usable: Boolean) -> Unit): () -> Unit

/**
 * Says when [sync] runs. The listener's edits are noted at once, so that they carry their own time, and written into
 * the folder a while later. Other devices' decisions are taken over when the app is opened or come back to and when
 * asked for: not by a timer, which would change lists under the listener's finger.
 */
internal class FolderSyncHost(
    private val scope: CoroutineScope,
    val place: SyncPlace,
    val sync: FolderSync,
    private val favorites: Favorites,
    private val playlists: Playlists,
    private val now: () -> Long,
) {
    private val publishing = MutableStateFlow<Job?>(null)
    private val passing = MutableStateFlow<Job?>(null)
    private var historyAtMs = 0L

    @OptIn(FlowPreview::class)
    fun start() {
        scope.launch {
            merge(favorites.revision.drop(1), playlists.revision.drop(1)).debounce(NOTE_AFTER_MS).collect {
                if (place.chosen.value == null) return@collect
                sync.noteEdits()
                publishSoon()
            }
        }
    }

    /** A folder was chosen: the first pass follows at once. */
    fun chosen() {
        scope.launch {
            // One that is under way is in the folder that was chosen before.
            passing.value?.cancelAndJoin()
            sync.started()
            pass()
        }
    }

    /** Takes over and writes. One at a time; a second request while one runs asks for nothing more. */
    fun pass() {
        if (place.chosen.value != null) passing.launchOne { place.keepingAwake { sync.pass() } }
    }

    /** Asked for from several threads: [work] begins only where none is under way. */
    private fun MutableStateFlow<Job?>.launchOne(work: suspend () -> Unit) {
        val last = value
        if (last?.isCompleted == false) return
        val next = scope.launch(start = CoroutineStart.LAZY) { work() }
        if (compareAndSet(last, next)) next.start() else next.cancel()
    }

    /** Clears the history by [clear]. Its files in the folder go afterwards: the listener does not wait for the folder. */
    suspend fun clearingHistory(clear: suspend () -> Unit) {
        first { sync.clearingHistory(clear) }
        if (place.chosen.value != null) scope.launch { place.keepingAwake { sync.publish(withHistory = true) } }
    }

    /**
     * Runs [work] of the listener's that needs [FolderSync.lock], without waiting for a pass that holds it: a folder whose
     * app does not answer can keep one for minutes. A pass that was stopped is made again afterwards.
     */
    suspend fun <T> first(work: suspend () -> T): T {
        val stopped = if (sync.lock.isLocked) listOfNotNull(passing.value, publishing.value).filter { !it.isCompleted } else emptyList()
        stopped.forEach { it.cancel() }
        if (sync.lock.isLocked) place.stopWaiting()
        try {
            return work()
        } finally {
            if (stopped.isNotEmpty()) scope.launch {
                stopped.joinAll()
                pass()
            }
        }
    }

    /** A listen was recorded. The log is written into the folder now and then only: it is the larger part. */
    fun listened() {
        if (place.chosen.value == null) return
        publishSoon()
    }

    private fun publishSoon() {
        publishing.launchOne {
            delay(PUBLISH_AFTER_MS)
            val withHistory = now() - historyAtMs !in 0 until HISTORY_EVERY_MS
            if (withHistory) historyAtMs = now()
            sync.publish(withHistory)
        }
    }

    /** The app leaves the screen: what is not written yet is written while there is time. */
    fun left() {
        if (place.chosen.value == null) return
        // At once, on this very thread: a moment later the system may have stopped the app already.
        scope.launch(start = CoroutineStart.UNDISPATCHED) {
            place.keepingAwake {
                // The recorder closes the listen in progress on its own; see AppGraph.flushListeningSession.
                delay(LISTEN_CLOSES_MS)
                historyAtMs = now()
                sync.publish(withHistory = true)
            }
        }
    }

    /** False when the device's files were to be removed from the folder and could not be; sync is then still on. */
    suspend fun switchOff(removeFiles: Boolean): Boolean {
        publishing.value?.cancel()
        passing.value?.cancel()
        // The last edits get their time before the watch ends.
        sync.noteEdits()
        return sync.leave(removeFiles) { place.forget() }
    }

    private companion object {
        const val NOTE_AFTER_MS = 1_000L
        const val PUBLISH_AFTER_MS = 60_000L
        const val HISTORY_EVERY_MS = 30 * 60_000L
        const val LISTEN_CLOSES_MS = 1_500L
    }
}

/** The hearts sync is changing, for the recorder of the listener's own. */
internal class SyncedHearts {
    private val ids = MutableStateFlow<Set<TrackId>>(emptySet())

    fun add(changed: Set<TrackId>) = ids.update { it + changed }

    fun takeFrom(changed: Set<TrackId>): Set<TrackId> {
        val taken = ids.value intersect changed
        ids.update { it - taken }
        return taken
    }
}
