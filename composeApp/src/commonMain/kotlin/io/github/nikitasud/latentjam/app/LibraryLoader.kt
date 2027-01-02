/*
 * Copyright (c) 2026 LatentJam Project
 * SPDX-License-Identifier: Apache-2.0
 */
package io.github.nikitasud.latentjam.app

import androidx.compose.runtime.LongState
import androidx.compose.runtime.Stable
import androidx.compose.runtime.State
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableIntStateOf
import androidx.compose.runtime.mutableLongStateOf
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.setValue
import io.github.nikitasud.latentjam.library.MusicLibrary
import io.github.nikitasud.latentjam.playback.PlaybackController
import io.github.nikitasud.latentjam.smart.TrackDescriptor
import io.github.nikitasud.latentjam.smart.TrackId
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.withContext
import kotlinx.coroutines.CancellationException

/** What became of one reading of the library; see [LibraryLoader.read]. */
internal enum class LibraryRead {
    /** The library on screen is this reading's, or that of a newer one which overtook it. */
    SHOWN,

    /** The scan failed; the listener was told ([LibraryLoader]'s onScanFailed), and the old library stays. */
    FAILED,

    /** The source gave no answer ([keepsShownLibrary]); nobody was told, and the old library stays. */
    NO_ANSWER,
}

/** From this many songs on, two readings of the library are compared off the main thread. */
private const val LARGE_LIBRARY = 2_000

/** Where the first reading of the library stands. Once a library is shown it is [DONE] for good: a later scan replaces it. */
internal enum class LibraryReading { UNDER_WAY, FAILED, DONE }

/**
 * The library the screens show, and the way it is read: a scan of the device, upgraded by what the files' own tags
 * were remembered to say ([GenreEnrichment]), without the files a tag save left mid-replace, published together with
 * what may be concluded from it ([AutomaticIndexingRequest]); and the republish once files not yet read were read.
 *
 * This was the head of App's content lambda (the `tracks` and `libraryIndexingRequest` states, `scanLibrary`,
 * `publishLibraryTracks` and the enrichment effect). It lives here so that lambda holds less and the order of these
 * steps can be tested; nothing about the steps themselves changed. Main thread only, like the lambda it came from:
 * its fields are snapshot state, and [LibraryScanOrder] counts on one thread.
 */
@Stable
internal class LibraryLoader(
    private val library: MusicLibrary,
    private val playback: PlaybackController,
    private val enrichment: GenreEnrichment,
    /** The files whose save stopped mid-replace, as known now; asked when a scan publishes. */
    private val repairingKeys: () -> Set<String>,
    /** The key a track's file is written under by a tag save, or null where it cannot be written. */
    private val keyOf: (TrackDescriptor) -> String?,
    /** Asks the platform again whether the media permission is granted; see [scan]. */
    private val refreshPermissions: () -> Unit,
    private val permissionStatus: () -> AppPermissionStatus,
    /** A scan failed and nothing was published: the listener is told. Never called for a cancellation. */
    private val onScanFailed: (Throwable) -> Unit,
) {
    private val mutableTracks = mutableStateOf<List<TrackDescriptor>?>(null)
    private val mutableIndexingRequest = mutableStateOf<AutomaticIndexingRequest?>(null)
    private val mutableEnrichedRevision = mutableLongStateOf(0L)

    /**
     * The states themselves, for App's content lambda, which delegates its old local names to them
     * (`val tracks by libraryLoader.tracksState`). Each is one object for the loader's life, as the remembered
     * states they replace were: a callback that reads one captures the same object at every recomposition, on
     * Kotlin/Native too, where a delegate to a property reference would be a new object each time.
     */
    val tracksState: State<List<TrackDescriptor>?> get() = mutableTracks
    val indexingRequestState: State<AutomaticIndexingRequest?> get() = mutableIndexingRequest
    val enrichedRevisionState: LongState get() = mutableEnrichedRevision

    /** The library on screen; null until the first scan has published. */
    val tracks: List<TrackDescriptor>? get() = mutableTracks.value

    /**
     * [tracks] with what SMART's reconciliation may conclude from them. It needs more than the rows: an unavailable
     * media permission is represented by an empty or partial list, which must not be mistaken for deletion. The
     * authority bit stays bound to the scan that produced these exact rows, so a later permission transition cannot
     * retroactively reclassify an older empty result.
     */
    val indexingRequest: AutomaticIndexingRequest? get() = mutableIndexingRequest.value

    /** Counts the enrichment's republishes ([enrich]), which an open page follows. */
    val enrichedRevision: Long get() = mutableEnrichedRevision.longValue

    /** The library as scanned and what Settings says about it. */
    val scanState = LibraryScanState()

    private var readsUnderWay by mutableIntStateOf(0)
    private var readFailed by mutableStateOf(false)

    /**
     * Whether [listed], the songs a page has, are none only because the library is still on its way: not read yet, or
     * read and not yet prepared for the pages. False for a library that is empty, and once the first reading failed
     * with none after it under way: nothing is on its way then.
     */
    fun songsOnTheirWay(listed: List<TrackDescriptor>?): Boolean {
        if (!listed.isNullOrEmpty()) return false
        val read = tracks ?: return reading == LibraryReading.UNDER_WAY
        return read.isNotEmpty()
    }

    /** Whether there is a library to show, and if not, whether one is on its way. */
    val reading: LibraryReading
        get() = when {
            tracks != null -> LibraryReading.DONE
            readsUnderWay > 0 || !readFailed -> LibraryReading.UNDER_WAY
            else -> LibraryReading.FAILED
        }

    /** Shows [value] as the library; the rest is what the scan behind it allows to conclude. */
    fun publish(
        value: List<TrackDescriptor>,
        authoritative: Boolean,
        notShown: Set<TrackId>,
        shadowed: List<TrackDescriptor> = emptyList(),
        outOfReach: Set<TrackId> = emptySet(),
        listedCopies: Map<TrackId, TrackId> = emptyMap(),
        readWithAccess: Boolean = authoritative,
    ) {
        mutableTracks.value = value
        mutableIndexingRequest.value = AutomaticIndexingRequest(
            value, authoritative, notShown, shadowed, outOfReach, listedCopies, readWithAccess,
        )
    }

    /**
     * Shows the library without [hidden], which the listener just hid. They are hidden, not deleted: their analysis
     * and their place in the playing queue stay.
     */
    fun publishWithout(hidden: Set<TrackId>) {
        val shown = tracks ?: return
        val request = indexingRequest
        publish(
            value = shown.filterNot { it.id in hidden },
            authoritative = request?.librarySnapshotAuthoritative ?: false,
            notShown = request?.notShown.orEmpty() + hidden,
            shadowed = request?.shadowed.orEmpty().filterNot { it.id in hidden },
            outOfReach = request?.outOfReach.orEmpty(),
            listedCopies = request?.listedCopies.orEmpty(),
            readWithAccess = request?.readWithAccess ?: false,
        )
    }

    /**
     * Reads the library from the device and publishes it. Returns the library now shown: the one just read, or the
     * one that stays on screen when this scan failed, got no answer, or was overtaken by a newer one.
     */
    suspend fun scan(): List<TrackDescriptor> {
        read()
        return tracks.orEmpty()
    }

    /** [scan] after an import. It may have shown hidden songs again ([showImported]), so Settings asks anew for them. */
    suspend fun scanAfterImport() {
        read()
        try {
            scanState.hasHiddenTracks = library.hasHiddenTracks()
        } catch (cancelled: CancellationException) {
            throw cancelled
        } catch (failure: Throwable) {
            println("Library: could not read hidden tracks: $failure")
        }
    }

    /** [scan], for a caller that tells the listener what became of it. */
    suspend fun read(): LibraryRead {
        readsUnderWay++
        try {
            return readOnce()
        } finally {
            readsUnderWay--
        }
    }

    private suspend fun readOnce(): LibraryRead {
        val scanToken = scanState.order.begin()
        val scan = try {
            library.scan()
        } catch (cancelled: CancellationException) {
            throw cancelled
        } catch (failure: Throwable) {
            // The media store can fail a query (rows changing under a long one, a provider error). Refresh, the
            // rescans after a delete, an import or a tag save, and the repair watch all come through here, and none
            // of them catches: uncaught, this ends the process. Nothing is published, so the library on screen
            // stays the last one read.
            println("Library: could not scan: $failure")
            readFailed = true
            onScanFailed(failure)
            return LibraryRead.FAILED
        }
        // iOS may resolve its Music-library prompt inside scan(); Android refreshes here as
        // a second line of defence around a return from system settings.
        refreshPermissions()
        if (keepsShownLibrary(scan, tracks)) return LibraryRead.NO_ANSWER
        // Remembered embedded genres upgrade the scan before anything downstream sees it:
        // the system scanner keeps one genre per track, the files themselves keep them all.
        val fresh = enrichment.apply(scan.tracks)
        // Every return to the app reads the library again, nearly always to the same list. The state holders compare
        // the lists on the main thread; given the list they already hold they see it at once.
        val shown = tracks
        val same = shown != null && shown.size >= LARGE_LIBRARY && withContext(Dispatchers.Default) { fresh == shown }
        val enriched = when {
            // Another list was shown while the two were compared, by a pass that learned more about the files.
            tracks !== shown -> enrichment.apply(scan.tracks)
            same && shown != null -> shown
            else -> fresh
        }
        // Scans finish in any order: one that began before a newer one published, or before a track was hidden,
        // must not put its older library back.
        when (scanState.order.finish(scanToken)) {
            ScanOutcome.SUPERSEDED -> return LibraryRead.SHOWN
            ScanOutcome.RESCAN -> return read()
            ScanOutcome.PUBLISH -> Unit
        }
        // A file mid-replace is neither its old bytes nor its new ones: not offered until recovered.
        val repairing = repairingKeys()
        val playable = withoutFilesUnderRepair(enriched, repairing, keyOf)
        scanState.shownRepairingKeys = repairing
        MapRebuild.underRepair = scan.leftOut(repairing, keyOf) - scan.notShown
        scanState.scannedTracks = enriched
        publish(
            value = playable,
            authoritative = authoritativeLibrarySnapshot(
                scanCompleted = scan.complete,
                permissionStatus = permissionStatus(),
            ),
            notShown = scan.leftOut(repairing, keyOf),
            shadowed = scan.shadowed,
            outOfReach = scan.waitedFor(repairing, keyOf),
            listedCopies = scan.listedCopies,
            readWithAccess = scan.answered && scan.audioAccess && permissionStatus().authorizesCompleteLibraryScan(),
        )
        // A recovered app ID may now point at a different MediaStore row. Only relocated
        // queued tracks need a media-source replacement; an ordinary scan leaves playback alone.
        if (library.preservesRelocatedTrackIds) {
            val queued = playback.state.value
            val queuedUris = (queued.queue + queued.sourceQueue).associate { it.id to it.audioUri }
            val relocated = playable.filter { fresh ->
                !fresh.audioUri.isNullOrBlank() && queuedUris[fresh.id]?.let { it != fresh.audioUri } == true
            }
            if (relocated.isNotEmpty()) playback.refreshTracks(relocated)
        }
        return LibraryRead.SHOWN
    }

    /**
     * A pass over the files was cancelled before the list it read them for was shown again. What it learned is
     * remembered, and the next pass finds those files read: it learns nothing from them, and shows them all the same.
     */
    private var passCutShort = false

    /**
     * Reads the embedded tags of [request]'s files not yet read (or retagged since); anything learned republishes
     * the same snapshot, richer. The identity checks keep a superseding scan from being overwritten with an older
     * list. Run for every new [indexingRequest], and cancelled by the next one.
     */
    suspend fun enrich(request: AutomaticIndexingRequest) {
        if (request.tracks.isEmpty()) return
        val cutShortBefore = passCutShort
        passCutShort = true
        val learned = enrichment.backfill(request.tracks)
        // Nothing to show, now or from before: this pass is done.
        if (!learned && !cutShortBefore) passCutShort = false
        else if (indexingRequest === request) {
            val richer = enrichment.apply(request.tracks)
            // apply reads the cache off the main thread: a scan or a hide may have published a
            // newer library meanwhile, which this older one must not replace.
            if (indexingRequest !== request) return
            passCutShort = false
            // The pass before had learned nothing this list lacks.
            if (!learned && richer === request.tracks) return
            // With no file under repair the scan's list IS the published one; replace both, or
            // the scan state keeps the whole pre-enrichment library alive beside the new one.
            if (scanState.scannedTracks === request.tracks) scanState.scannedTracks = richer
            publish(
                value = richer,
                authoritative = request.librarySnapshotAuthoritative,
                notShown = request.notShown,
                shadowed = request.shadowed,
                outOfReach = request.outOfReach,
                listedCopies = request.listedCopies,
                readWithAccess = request.readWithAccess,
            )
            // A playing or soon-playing song that turned out to name no album loses a borrowed
            // cover (issue #12): the player, notification and widget follow at once. Only the
            // rows about to play: each refresh is a player command, and the first pass after
            // an update can change thousands of queued rows; a later row takes its new cover
            // as it starts to play (see playingTrackId).
            val queued = playback.state.value
            val soon = queued.queue.drop(queued.queueIndex.coerceAtLeast(0)).take(SOON_QUEUED_ROWS)
            val soonCovers = soon.associate { it.id to it.artworkUri }
            val recovered = richer.filter { fresh ->
                fresh.id in soonCovers && soonCovers[fresh.id] != fresh.artworkUri
            }
            if (recovered.isNotEmpty()) playback.refreshTracks(recovered)
            mutableEnrichedRevision.longValue++
        }
    }

    internal companion object {
        /** How many queued rows, from the playing one on, take a changed cover at once ([enrich]). */
        const val SOON_QUEUED_ROWS = 16
    }
}
