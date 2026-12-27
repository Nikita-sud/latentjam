/*
 * Copyright (c) 2026 LatentJam Project
 * SPDX-License-Identifier: Apache-2.0
 */
package io.github.nikitasud.latentjam.app

import androidx.compose.runtime.Composable
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.runtime.collectAsState
import androidx.compose.runtime.getValue
import androidx.compose.runtime.remember
import androidx.compose.runtime.rememberUpdatedState
import io.github.nikitasud.latentjam.history.Favorites
import io.github.nikitasud.latentjam.history.ListenEvent
import io.github.nikitasud.latentjam.history.ListeningHistory
import io.github.nikitasud.latentjam.library.MusicLibrary
import io.github.nikitasud.latentjam.library.Playlists
import io.github.nikitasud.latentjam.library.SupersededTrack
import io.github.nikitasud.latentjam.smart.TrackDescriptor
import io.github.nikitasud.latentjam.smart.TrackId
import kotlinx.coroutines.CancellationException
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.NonCancellable
import kotlinx.coroutines.flow.MutableStateFlow
import kotlinx.coroutines.flow.StateFlow
import kotlinx.coroutines.flow.asStateFlow
import kotlinx.coroutines.flow.update
import kotlinx.coroutines.sync.Mutex
import kotlinx.coroutines.sync.withLock
import kotlinx.coroutines.withContext

/**
 * Gives what the listener kept for a track whose file is gone to the track whose file took its place (issue #17):
 * a file manager copied the file, the app scanned and saw two tracks, and the original was deleted afterwards. The
 * library says which tracks those are ([MusicLibrary.supersededTracks]); the playlists, the favourites and the
 * listens are the app's, and move here, as they do when duplicate copies are merged ([mergeDuplicateGroup]).
 *
 * Nothing is hidden and no file is touched, and a pair either of whose tracks the listener hid is left as it is,
 * unless the two are one file that the system numbered anew ([SupersededTrack.sameFile]), or it was a duplicate merge
 * that hid the successor: then it is shown again, and takes over at the next scan.
 * Every step can be repeated: a pair is acknowledged to the library only after all that was kept for it has moved,
 * so a process that died in between, or a playlist that was edited under the rewrite, leaves the pair to the next
 * scan, which moves what is left and nothing twice.
 *
 * One pass at a time, and each pair is asked for again right before it is acted on: the library is scanned while
 * this runs, and a scan may end a pair (the original's row is back) or lead it on to another successor.
 */
internal class SupersededTracks(
    private val library: MusicLibrary,
    private val playlists: Playlists,
    private val favorites: Favorites,
    private val history: ListeningHistory,
    /** Listens became another track's: what reads the listening history has to read it again. */
    private val onListensMoved: () -> Unit = {},
    /**
     * The pairs whose playlist rows, hearts and listens have just moved, each as the track that went and the one
     * that took its place: for whatever else is kept by a track's id outside these three stores. Not the pairs left
     * alone for a hidden track. Told once, before the library is; a failure here does not undo the move.
     */
    private val onMoved: suspend (List<Pair<TrackId, TrackId>>) -> Unit = {},
    private val favoriteTimes: io.github.nikitasud.latentjam.history.FavoriteTimes? = null,
    /** Which copy a duplicate merge put into which track. */
    private val merges: () -> DuplicateMergeMap = { DuplicateMerges.decode(null) },
    /** Hidden songs were shown again: the library has to be read anew. */
    private val onShownAgain: () -> Unit = {},
) {
    private val mutablePasses = MutableStateFlow(0L)

    /** A pass that was cancelled for the next one may still be finishing a write: the next one waits for it. */
    private val pass = Mutex()

    /** Counts the passes that had a track to move: after one, a playlist may differ from what a screen holds. */
    val passes: StateFlow<Long> = mutablePasses.asStateFlow()

    /**
     * After a scan of the library whose snapshot is [authoritative]. A scan that cannot vouch for what it does not
     * show (no media permission, storage that is away: an empty or partial library) moves nothing and does not even
     * ask: the pairs wait in the library until a scan can.
     *
     * [shown] says whether a track is in the library the listener sees. A successor that is not (its folder is
     * switched off as a source) is in no list, like a hidden one, and nothing is moved onto it; but its pair waits,
     * unsettled: the folder switched on again brings the track back, and what was kept for the original with it.
     */
    suspend fun settle(authoritative: Boolean, shown: (TrackId) -> Boolean = { true }) {
        if (!authoritative) return
        pass.withLock { settleOnce(shown) }
    }

    private suspend fun settleOnce(shown: (TrackId) -> Boolean) {
        // Whether listens moved, or may have: a pass cancelled while the history was written cannot tell.
        var listensMoved = false
        var found = false
        var shownAgain = false
        val settled = ArrayList<SupersededTrack>()
        // The pairs whose playlist rows and hearts are moved and whose listens are still to move: they move together,
        // in one rewrite of the log, when the pass ends. One rewrite a pair it was: a library reorganised by copying
        // and deleting has hundreds of pairs at once, and each of them wrote the whole listening history again.
        val listensDue = ArrayList<SupersededTrack>()
        try {
            val pairs = library.supersededTracks().filter { it.gone != it.successor }
            if (pairs.isEmpty()) return
            found = true
            val hidden = library.hiddenTrackIds()
            val listensLater = ListensLeftForLater(history)
            for ((successor, group) in pairs.groupBy { it.successor }) {
                // A track the listener hid is not superseded: hiding was a decision about that file, and what was
                // kept for it is not its copy's. And nothing is moved onto a successor the listener hid: no list
                // shows a hidden track, so the playlists would lose a song and the listens would count for a track
                // out of sight. Either pair is acknowledged all the same, so that it is not asked about at every
                // scan from now on; what was kept for the track that went stays under its id.
                //
                // Not so where the successor is the very file under a new number: it is the song that was hidden, or
                // that was not. The library hides it under its new id by itself, and until it has, the pair waits.
                // Then everything follows, onto a hidden track too: shown again, it is the song it was.
                val (numberedAnew, copies) = group.partition { it.sameFile }
                val (leftAlone, moved) = copies.partition { it.gone in hidden || successor in hidden }
                // Nor so where it was a duplicate merge that hid the successor: the track that is gone stood for it, and
                // without that one the song would be in no list though its file is there. It is shown again, and the pair
                // waits for the scan that lists it. A song deleted in LatentJam has no such merge left ([deletionEndedIn]).
                val stoodFor = if (leftAlone.isEmpty() || successor !in hidden) emptyList() else {
                    val merged = merges()
                    leftAlone.filter { it.gone !in hidden && merged.mergedInto(successor, it.gone) }
                }
                if (stoodFor.isNotEmpty() && library.stillSuperseded(stoodFor).isNotEmpty()) {
                    library.unhide(successor)
                    shownAgain = true
                    continue
                }
                settled += leftAlone
                val kept = numberedAnew.filter { it.gone !in hidden } + moved
                if (kept.isEmpty() || (successor !in hidden && !shown(successor))) continue
                // As the library holds them now, not as they were read above: see the class.
                val moving = library.stillSuperseded(kept)
                if (moving.isEmpty()) continue
                val survivor = TrackDescriptor(id = successor)
                try {
                    mergeDuplicateGroup(
                        group = moving.map { TrackDescriptor(id = it.gone) } + survivor,
                        survivor = survivor,
                        playlists = playlists,
                        favorites = favorites,
                        history = listensLater,
                        favoriteTimes = favoriteTimes,
                        onHideTrack = {},
                    )
                    listensDue += moving
                } catch (cancelled: CancellationException) {
                    throw cancelled
                } catch (problem: Exception) {
                    // A playlist or the favourites changed under the rewrite, or a store could not be written. What
                    // was rewritten stays valid, and these tracks are reported again after the next scan. Their
                    // listens are not among those that move below.
                    println("Library: could not move what was kept for ${moving.size} track(s) whose files were replaced: $problem")
                }
            }
        } catch (cancelled: CancellationException) {
            throw cancelled
        } catch (problem: Exception) {
            // The library could not be asked or told. Nothing is lost: the pairs are on its storage.
            println("Library: could not settle the tracks whose files were replaced: $problem")
        } finally {
            if (found) {
                withContext(NonCancellable) {
                    // Also of a pass that was cancelled among many pairs: what it moved is moved, and left unsaid
                    // it would be gone over again by every pass after it.
                    if (listensDue.isNotEmpty()) {
                        try {
                            listensMoved = true
                            listensMoved = history.moveListens(listensDue.associate { it.gone to it.successor }) > 0
                            settled += listensDue
                            try {
                                onMoved(listensDue.map { it.gone to it.successor })
                            } catch (problem: Exception) {
                                println("Library: could not pass on ${listensDue.size} track(s) whose files were replaced: $problem")
                            }
                        } catch (cancelled: CancellationException) {
                            // The write may have landed all the same: what reads the history reads it again, and
                            // the pairs, not acknowledged, are gone over once more (which then moves nothing).
                        } catch (problem: Exception) {
                            listensMoved = false
                            println("Library: could not move the listens of ${listensDue.size} track(s) whose files were replaced: $problem")
                        }
                    }
                    if (settled.isNotEmpty()) {
                        try {
                            library.forgetSuperseded(settled)
                        } catch (problem: Exception) {
                            // Reported again after the next scan; acting on a pair twice changes nothing.
                            println("Library: could not settle the tracks whose files were replaced: $problem")
                        }
                    }
                    if (listensMoved) onListensMoved()
                    if (shownAgain) onShownAgain()
                    mutablePasses.value += 1
                }
            }
        }
    }
}

/**
 * The history as [mergeDuplicateGroup] is handed it for one group of many: its rewrite of the log is left out,
 * because the caller moves the listens of all its groups in one ([moveListens] with a map).
 */
internal class ListensLeftForLater(history: ListeningHistory) : ListeningHistory by history {
    override suspend fun merge(
        imported: List<ListenEvent>,
        maxEvents: Int,
        combine: (existing: List<ListenEvent>, imported: List<ListenEvent>) -> List<ListenEvent>,
    ): Int = 0
}

/**
 * Gives every listen of a track that is a key of [moves] to that key's track, in one indivisible rewrite of the log,
 * and says how many it moved. As [ListeningHistory.moveListens] for one track: each listen keeps its place, its time
 * and its length; repeating it moves nothing, and a log with no such listen is not written.
 *
 * A track whose own successor is a key too is followed to the end of that chain: a map that holds "the original
 * went, its copy stands for it" beside "that copy went, a second stands for it" would otherwise leave the
 * original's listens with a track that is gone as well. Tracks that name each other in a circle have no end, and
 * they and whatever leads into the circle keep their listens. The library reports each gone track with its last
 * successor already ([AndroidTrackIdentities]), so the pass does not hand over such a map today: this guards the
 * function, it does not repair a failure that was seen.
 */
internal suspend fun ListeningHistory.moveListens(moves: Map<TrackId, TrackId>): Int {
    val leaving = buildMap {
        for ((from, first) in moves) {
            var to = first
            var hops = 0
            while (to != from) {
                val next = moves[to]?.takeIf { it != to } ?: break
                if (++hops > moves.size) {
                    to = from
                    break
                }
                to = next
            }
            if (to != from) put(from, to)
        }
    }
    if (leaving.isEmpty()) return 0
    ListenMoves.note(leaving)
    var moved = 0
    merge(imported = emptyList(), maxEvents = Int.MAX_VALUE) { existing, _ ->
        // Counted afresh on every call: an implementation may run this more than once.
        moved = existing.count { it.trackId in leaving }
        if (moved == 0) existing else existing.map { event -> leaving[event.trackId]?.let { event.copy(trackId = it) } ?: event }
    }
    return moved
}

/**
 * Where listens went while this process runs, for an import or a restore that is under way: it asked where each track
 * stands when it began, and what it writes under a track merged away since would stay there. Noted before the log is
 * rewritten, and asked while the log is held: a listen written before the move goes with it, a later one is told.
 */
internal object ListenMoves {
    /**
     * Held by a duplicate merge, by a restore, and by an import while it asks where the listens of each track belong:
     * a merge moves the listens first and records where they went last, and whoever asks in between is told neither.
     */
    val gate = Mutex()

    private val moves = MutableStateFlow<List<Map<TrackId, TrackId>>>(emptyList())

    /** The moves so far, for [since]. */
    val mark: Int get() = moves.value.size

    fun note(leaving: Map<TrackId, TrackId>) = moves.update { it + leaving }

    /** The track that has the listens [id] had at [mark]. */
    fun since(mark: Int, id: TrackId): TrackId {
        val all = moves.value
        var at = id
        for (index in mark until all.size) at = all[index][at] ?: at
        return at
    }
}

/** [DuplicateMerges.tellApartIn] with what [library] knows; a failure leaves it to the next scan or restore. */
internal suspend fun tellMergesApart(library: MusicLibrary, settings: AppSettings) {
    try {
        DuplicateMerges.tellApartIn(settings, library::followedTracks, library::hiddenTrackIds)
    } catch (cancelled: CancellationException) {
        throw cancelled
    } catch (problem: Exception) {
        println("Library: could not tell followed songs from merged ones: $problem")
    }
}

/**
 * Runs [SupersededTracks.settle] after every scan of the library that changed it or found a pair, under the
 * condition the identity pass runs under, and then shows the playlists as the store holds them: they are read once at launch and after the
 * listener's own edits, and this rewrite is neither. The favourites and the listening history announce their own
 * changes.
 */
@Composable
internal fun SupersededTracksEffect(
    library: MusicLibrary,
    request: AutomaticIndexingRequest?,
    playlistsState: PlaylistsState,
) {
    val rescan by rememberUpdatedState(rememberTagWriteAccess()?.coordinator)
    val superseded = remember(library) {
        SupersededTracks(
            library, AppGraph.playlists, AppGraph.favorites, AppGraph.history, AppGraph::noteHistoryImported,
            // What a duplicate merge passes on, for the same reason: the listener's "not in SMART" follows the song,
            // and the record of where a copy went leads on to the track that took the place of the one it went to.
            // Here also "not duplicates": in a merge the listener picks between two songs, and this is one song.
            onMoved = { moved ->
                runCatching { carrySmartExclusions(AppGraph.smartExclusions, moved) }
                DuplicateMerges.supersededIn(AppGraph.settings, moved, library::hiddenTrackIds)
                DuplicateDismissals.moveIn(AppGraph.settings, moved)
                AppGraph.folderSync.sync.renamedLocked(moved)
            },
            favoriteTimes = AppGraph.favoriteTimes,
            merges = { DuplicateMerges.read(AppGraph.settings) },
            onShownAgain = { rescan?.requestRescan() },
        )
    }
    // Also when a scan found a pair and the list of tracks is what it was (see MusicLibrary.supersededChanges).
    val found by library.supersededChanges.collectAsState()
    LaunchedEffect(superseded, request, found) {
        // The ids of a whole library are put in a set only when there is a pair to ask about.
        val shown by lazy { request?.tracks.orEmpty().mapTo(HashSet()) { it.id } }
        // Off the main thread: a library numbered anew by the system can have thousands of pairs at once.
        withContext(Dispatchers.Default) {
            AppGraph.libraryEdits.withLock {
                tellMergesApart(library, AppGraph.settings)
                superseded.settle(authoritative = request?.librarySnapshotAuthoritative == true, shown = { it in shown })
            }
        }
    }
    val passes by superseded.passes.collectAsState()
    // Not before the launch read published: it may have read the store before the rewrite, and is shown after it.
    LaunchedEffect(passes, playlistsState.playlistsLoaded) {
        if (passes == 0L || !playlistsState.playlistsLoaded) return@LaunchedEffect
        try {
            playlistsState.published(AppGraph.playlists.all())
        } catch (cancelled: CancellationException) {
            throw cancelled
        } catch (problem: Exception) {
            println("Playlists: could not read them after a track's file was replaced: $problem")
        }
    }
}
