/*
 * Copyright (c) 2026 LatentJam Project
 * SPDX-License-Identifier: Apache-2.0
 */
package io.github.nikitasud.latentjam.app

import io.github.nikitasud.latentjam.history.Favorites
import io.github.nikitasud.latentjam.history.ListeningHistory
import io.github.nikitasud.latentjam.history.SmartExclusions
import io.github.nikitasud.latentjam.library.Playlists
import io.github.nikitasud.latentjam.smart.TrackDescriptor
import io.github.nikitasud.latentjam.smart.TrackId
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.NonCancellable
import kotlinx.coroutines.currentCoroutineContext
import kotlinx.coroutines.ensureActive
import kotlinx.coroutines.isActive
import kotlinx.coroutines.sync.Mutex
import kotlinx.coroutines.sync.withLock
import kotlinx.coroutines.withContext

internal fun duplicateCopiesToRemove(
    merges: List<Pair<DuplicateGroup, DuplicateCopy>>,
): List<TrackDescriptor> = merges.flatMap { (group, survivor) ->
    group.copies.filterNot { it.track.id == survivor.track.id }.map { it.track }
}.distinctBy { it.id }

internal fun canDeleteDuplicateFiles(merges: List<Pair<DuplicateGroup, DuplicateCopy>>): Boolean =
    duplicateCopiesToRemove(merges).let { copies -> copies.isNotEmpty() && copies.all(::canDeleteTrack) }

/** Once hiding starts, publish its library snapshot even if the settings screen closes. */
internal suspend fun hideTracksAndRefresh(
    hide: suspend () -> Unit,
    refresh: suspend () -> Unit,
) {
    currentCoroutineContext().ensureActive()
    withContext(NonCancellable) {
        hide()
        refresh()
    }
}

/**
 * Rewrite references before removing copies, and republish partial durable changes even on failure.
 * A rejected native delete request is propagated to the caller instead of escaping its coroutine.
 * [onListensMoved] runs when listens of the copies that go became a survivor's, also when a later
 * group failed, and after any failure, which may have moved some without a count: what reads the
 * listening history then has to read it again.
 * [onCopiesMerged] is told every copy whose references moved, with the track that took them
 * ([DuplicateMerges]), also when a later group failed: a copy that plays on, or comes back in an
 * older backup, is then known as its survivor. Told after the copies were hidden, so that a library
 * read meanwhile cannot show a remembered copy as a track of its own, and before a file is deleted.
 *
 * Before files are deleted [mayKeepOnly] is asked about each group's survivor: a library row can outlive its file,
 * and two rows can name one file, and the copies deleted then were the only ones there were. A group it does not
 * vouch for is left wholly alone, its references too. Before copies are hidden it is asked about the survivor alone:
 * no file is lost then, but hearts, playlist rows and listens would go to a track that does not play, away from the
 * good copy. Returns the groups left alone.
 *
 * [onCopiesStay] is told of the merged copies nothing was done to after all, because the merge failed first.
 */
internal suspend fun performDuplicateMerge(
    merges: List<Pair<DuplicateGroup, DuplicateCopy>>,
    deleteFiles: Boolean,
    playlists: Playlists,
    favorites: Favorites,
    history: ListeningHistory,
    onHideTracks: suspend (List<TrackDescriptor>) -> Unit,
    onDeleteTracks: (List<TrackDescriptor>) -> Unit,
    onDataChanged: suspend () -> Unit,
    onListensMoved: () -> Unit = {},
    onCopiesMerged: suspend (List<Pair<TrackId, TrackId>>) -> Unit = {},
    favoriteTimes: io.github.nikitasud.latentjam.history.FavoriteTimes? = null,
    mayKeepOnly: suspend (kept: TrackDescriptor, going: List<TrackDescriptor>) -> Boolean = ::keptCopyIsSafe,
    onCopiesStay: suspend (Set<TrackId>) -> Unit = {},
): List<DuplicateGroup> {
    require(!deleteFiles || canDeleteDuplicateFiles(merges)) {
        "Some duplicate copies cannot be deleted from this source"
    }
    val (standing, leftAlone) = merges.partition { (group, survivor) ->
        val going = if (deleteFiles) group.copies.map { it.track }.filterNot { it.id == survivor.track.id } else emptyList()
        mayKeepOnly(survivor.track, going)
    }
    val refused = leftAlone.map { it.first }
    if (standing.isEmpty() && refused.isNotEmpty()) return refused
    val losers = mutableListOf<TrackDescriptor>()
    // The copies whose playlist rows and hearts have moved. Their listens follow for all groups in one rewrite of
    // the log, which holds every listen there is. With a rewrite for each group a long merge could take minutes, and
    // a process that ended meanwhile left the copies in the library with nothing of their own.
    val listensDue = mutableListOf<Pair<TrackDescriptor, TrackId>>()
    val listensLater = ListensLeftForLater(history)
    val merged = mutableListOf<Pair<TrackId, TrackId>>()
    var failure: Throwable? = null
    var hiding = false
    var listensMoved = 0
    try {
        try {
            for ((group, survivor) in standing) {
                mergeDuplicateGroup(
                    group = group.copies.map { it.track },
                    survivor = survivor.track,
                    playlists = playlists,
                    favorites = favorites,
                    history = listensLater,
                    favoriteTimes = favoriteTimes,
                    onHideTrack = { listensDue += it to survivor.track.id },
                )
            }
        } catch (problem: Throwable) {
            failure = problem
        }
        // Also when a later group failed or the merge was cancelled: what has moved so far moves whole.
        if (listensDue.isNotEmpty()) {
            listensMoved = withContext(NonCancellable + Dispatchers.Default) {
                // Reversed: a copy named by two groups went to the first one's track.
                history.moveListens(listensDue.asReversed().associate { (copy, kept) -> copy.id to kept })
            }
            listensDue.forEach { (copy, kept) ->
                losers += copy
                merged += copy.id to kept
            }
        }
        failure?.let { throw it }
        currentCoroutineContext().ensureActive()
        if (!deleteFiles && losers.isNotEmpty()) {
            hiding = true
            onHideTracks(losers.distinctBy { it.id })
        }
    } catch (problem: Throwable) {
        if (failure == null) failure = problem
    }
    try {
        withContext(NonCancellable) {
            // Best effort: the references are moved whatever becomes of remembering where from.
            if (merged.isNotEmpty()) runCatching { onCopiesMerged(merged.distinct()) }
            if (failure == null) {
                // A copy that plays on got its play, a heart or a playlist row under its own id until just now, when
                // where it went was remembered. Best effort as well: what the merge promised is done.
                for ((group, survivor) in standing) runCatching {
                    mergeDuplicateGroup(
                        group = group.copies.map { it.track },
                        survivor = survivor.track,
                        playlists = playlists,
                        favorites = favorites,
                        history = listensLater,
                        favoriteTimes = favoriteTimes,
                        onHideTrack = {},
                    )
                }
                runCatching {
                    withContext(Dispatchers.Default) {
                        listensMoved += history.moveListens(listensDue.asReversed().associate { (copy, kept) -> copy.id to kept })
                    }
                }
            }
            if (failure != null && !hiding && losers.isNotEmpty()) {
                runCatching { onCopiesStay(losers.mapTo(HashSet()) { it.id }) }
            }
            // A merge that failed may have moved listens without saying how many: cancelled while the log was
            // rewritten, the write still finishes and only then is the cancellation reported. Reading the history
            // again for nothing costs little; not reading it leaves every count as it was before the move.
            if (listensMoved > 0 || failure != null) onListensMoved()
            onDataChanged()
        }
    } catch (problem: Throwable) {
        if (failure == null) failure = problem
    }
    failure?.let { throw it }
    currentCoroutineContext().ensureActive()
    if (deleteFiles && losers.isNotEmpty()) onDeleteTracks(losers.distinctBy { it.id })
    return refused
}

/**
 * [performDuplicateMerge] for a page that may be left while it runs. The references move to the end: this scope
 * ends when the page is left, and a merge cut off there had moved the copy's playlist rows, heart and listens to
 * the kept track while the copy itself stayed in the library, with nothing left of its own and no word about it.
 * The files are another matter. Deleting them opens the system's prompt, and that is asked only of a listener who
 * is still on the page: the copies of a merge that outlived it stay, and are listed as duplicates again.
 * [onCopiesStay] is told of them.
 */
internal suspend fun mergeDuplicatesToTheEnd(
    merges: List<Pair<DuplicateGroup, DuplicateCopy>>,
    deleteFiles: Boolean,
    playlists: Playlists,
    favorites: Favorites,
    history: ListeningHistory,
    onHideTracks: suspend (List<TrackDescriptor>) -> Unit,
    onDeleteTracks: (List<TrackDescriptor>) -> Unit,
    onDataChanged: suspend () -> Unit,
    onListensMoved: () -> Unit = {},
    onCopiesMerged: suspend (List<Pair<TrackId, TrackId>>) -> Unit = {},
    favoriteTimes: io.github.nikitasud.latentjam.history.FavoriteTimes? = null,
    mayKeepOnly: suspend (kept: TrackDescriptor, going: List<TrackDescriptor>) -> Boolean = ::keptCopyIsSafe,
    onCopiesStay: suspend (Set<TrackId>) -> Unit = {},
    /** Held while the references move, not while the system asks about the files; see AppGraph.libraryEdits. */
    edits: Mutex = Mutex(),
): List<DuplicateGroup> {
    val page = currentCoroutineContext()
    var leftAlone = emptyList<DuplicateGroup>()
    var toDelete: List<TrackDescriptor>? = null
    runToTheEnd {
        edits.withLock {
            ListenMoves.gate.withLock {
                leftAlone = performDuplicateMerge(
                    merges, deleteFiles, playlists, favorites, history, onHideTracks,
                    onDeleteTracks = { toDelete = it },
                    onDataChanged, onListensMoved, onCopiesMerged, favoriteTimes, mayKeepOnly, onCopiesStay,
                )
            }
            if (!page.isActive) toDelete?.let { copies -> runCatching { onCopiesStay(copies.mapTo(HashSet()) { it.id }) } }
        }
    }
    currentCoroutineContext().ensureActive()
    toDelete?.let(onDeleteTracks)
    return leftAlone
}

/**
 * "Not in SMART" set on a copy that went is the listener's word about the song, not about that file: after a merge
 * that kept the other copy, SMART suggested the song again under the kept track's id. The kept track takes the mark.
 * The copy keeps its own, for a copy that is shown again. [merged]: each copy with the track that took its place.
 */
internal suspend fun carrySmartExclusions(exclusions: SmartExclusions, merged: List<Pair<TrackId, TrackId>>) {
    val excluded = exclusions.load().trackIds
    merged.filter { (copy, kept) -> copy in excluded && kept !in excluded }
        .mapTo(LinkedHashSet()) { it.second }
        .forEach { exclusions.excludeTrack(it) }
}
