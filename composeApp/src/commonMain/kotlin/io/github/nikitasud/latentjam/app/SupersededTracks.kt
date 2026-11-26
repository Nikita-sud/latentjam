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
import io.github.nikitasud.latentjam.history.Favorites
import io.github.nikitasud.latentjam.history.ListeningHistory
import io.github.nikitasud.latentjam.library.MusicLibrary
import io.github.nikitasud.latentjam.library.Playlists
import io.github.nikitasud.latentjam.library.SupersededTrack
import io.github.nikitasud.latentjam.smart.TrackDescriptor
import io.github.nikitasud.latentjam.smart.TrackId
import kotlinx.coroutines.CancellationException
import kotlinx.coroutines.NonCancellable
import kotlinx.coroutines.flow.MutableStateFlow
import kotlinx.coroutines.flow.StateFlow
import kotlinx.coroutines.flow.asStateFlow
import kotlinx.coroutines.sync.Mutex
import kotlinx.coroutines.sync.withLock
import kotlinx.coroutines.withContext

/**
 * Gives what the listener kept for a track whose file is gone to the track whose file took its place (issue #17):
 * a file manager copied the file, the app scanned and saw two tracks, and the original was deleted afterwards. The
 * library says which tracks those are ([MusicLibrary.supersededTracks]); the playlists, the favourites and the
 * listens are the app's, and move here, as they do when duplicate copies are merged ([mergeDuplicateGroup]).
 *
 * Nothing is hidden and no file is touched, and a pair either of whose tracks the listener hid is left as it is.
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
        val settled = ArrayList<SupersededTrack>()
        try {
            val pairs = library.supersededTracks().filter { it.gone != it.successor }
            if (pairs.isEmpty()) return
            found = true
            val hidden = library.hiddenTrackIds()
            for ((successor, group) in pairs.groupBy { it.successor }) {
                // A track the listener hid is not superseded: hiding was a decision about that file, and what was
                // kept for it is not its copy's. And nothing is moved onto a successor the listener hid: no list
                // shows a hidden track, so the playlists would lose a song and the listens would count for a track
                // out of sight. Either pair is acknowledged all the same, so that it is not asked about at every
                // scan from now on; what was kept for the track that went stays under its id.
                val (leftAlone, kept) = group.partition { it.gone in hidden || successor in hidden }
                settled += leftAlone
                if (kept.isEmpty() || !shown(successor)) continue
                // As the library holds them now, not as they were read above: see the class.
                val standing = library.supersededTracks().toSet()
                val moving = kept.filter { it in standing }
                if (moving.isEmpty()) continue
                val survivor = TrackDescriptor(id = successor)
                val movedBefore = listensMoved
                listensMoved = true
                try {
                    val listens = mergeDuplicateGroup(
                        group = moving.map { TrackDescriptor(id = it.gone) } + survivor,
                        survivor = survivor,
                        playlists = playlists,
                        favorites = favorites,
                        history = history,
                        onHideTrack = {},
                    )
                    listensMoved = movedBefore || listens > 0
                    settled += moving
                } catch (cancelled: CancellationException) {
                    throw cancelled
                } catch (problem: Exception) {
                    // A playlist or the favourites changed under the rewrite, or a store could not be written. What
                    // was rewritten stays valid, and these tracks are reported again after the next scan. The listens
                    // move last, so none of these tracks' did.
                    listensMoved = movedBefore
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
                    if (settled.isNotEmpty()) {
                        try {
                            library.forgetSuperseded(settled)
                        } catch (problem: Exception) {
                            // Reported again after the next scan; acting on a pair twice changes nothing.
                            println("Library: could not settle the tracks whose files were replaced: $problem")
                        }
                    }
                    if (listensMoved) onListensMoved()
                    mutablePasses.value += 1
                }
            }
        }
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
    val superseded = remember(library) {
        SupersededTracks(library, AppGraph.playlists, AppGraph.favorites, AppGraph.history, AppGraph::noteHistoryImported)
    }
    // Also when a scan found a pair and the list of tracks is what it was (see MusicLibrary.supersededChanges).
    val found by library.supersededChanges.collectAsState()
    LaunchedEffect(superseded, request, found) {
        // The ids of a whole library are put in a set only when there is a pair to ask about.
        val shown by lazy { request?.tracks.orEmpty().mapTo(HashSet()) { it.id } }
        superseded.settle(authoritative = request?.librarySnapshotAuthoritative == true, shown = { it in shown })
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
