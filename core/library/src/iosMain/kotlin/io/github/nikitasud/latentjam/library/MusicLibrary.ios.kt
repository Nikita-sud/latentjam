/*
 * Copyright (c) 2026 LatentJam Project
 * SPDX-License-Identifier: Apache-2.0
 */
package io.github.nikitasud.latentjam.library

import io.github.nikitasud.latentjam.library.tags.GenreTags
import io.github.nikitasud.latentjam.library.tags.Mp4Boxes
import io.github.nikitasud.latentjam.library.tags.RandomAccessSource
import io.github.nikitasud.latentjam.library.tags.TagCodecs
import io.github.nikitasud.latentjam.library.tags.TextRepair
import io.github.nikitasud.latentjam.library.tags.cleanGenre
import io.github.nikitasud.latentjam.library.tags.parseYear
import io.github.nikitasud.latentjam.smart.TrackDescriptor
import io.github.nikitasud.latentjam.smart.TrackId
import kotlinx.cinterop.BetaInteropApi
import kotlinx.cinterop.ExperimentalForeignApi
import kotlinx.cinterop.addressOf
import kotlinx.cinterop.autoreleasepool
import kotlinx.cinterop.readBytes
import kotlinx.cinterop.usePinned
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.suspendCancellableCoroutine
import kotlinx.coroutines.sync.Mutex
import kotlinx.coroutines.sync.withLock
import kotlinx.coroutines.withContext
import org.koin.core.module.Module
import org.koin.dsl.module
import platform.AVFAudio.AVAudioFile
import platform.AVFoundation.AVMetadataCommonKeyAlbumName
import platform.AVFoundation.AVMetadataCommonKeyArtist
import platform.AVFoundation.AVMetadataCommonKeyArtwork
import platform.AVFoundation.AVMetadataCommonKeyCreationDate
import platform.AVFoundation.AVMetadataCommonKeyTitle
import platform.AVFoundation.AVMetadataIdentifierID3MetadataContentType
import platform.AVFoundation.AVMetadataIdentifierID3MetadataRecordingTime
import platform.AVFoundation.AVMetadataIdentifierID3MetadataYear
import platform.AVFoundation.AVMetadataIdentifieriTunesMetadataPredefinedGenre
import platform.AVFoundation.AVMetadataIdentifieriTunesMetadataReleaseDate
import platform.AVFoundation.AVMetadataIdentifieriTunesMetadataUserGenre
import platform.AVFoundation.AVMetadataItem
import platform.AVFoundation.AVURLAsset
import platform.AVFoundation.commonKey
import platform.AVFoundation.commonMetadata
import platform.AVFoundation.dataValue
import platform.AVFoundation.duration
import platform.AVFoundation.key
import platform.AVFoundation.metadata
import platform.AVFoundation.metadataItemsFromArray
import platform.AVFoundation.stringValue
import platform.CoreMedia.CMTimeGetSeconds
import platform.Foundation.NSCalendar
import platform.Foundation.NSCalendarIdentifierGregorian
import platform.Foundation.NSBundle
import platform.Foundation.NSCalendarUnitYear
import platform.Foundation.NSData
import platform.Foundation.NSDate
import platform.Foundation.NSFileCreationDate
import platform.Foundation.NSFileManager
import platform.Foundation.NSFileModificationDate
import platform.Foundation.NSFileSize
import platform.Foundation.NSNumber
import platform.Foundation.timeIntervalSince1970
import platform.Foundation.writeToFile
import platform.MediaPlayer.MPMediaItem
import platform.MediaPlayer.MPMediaLibrary
import platform.MediaPlayer.MPMediaLibraryAuthorizationStatusAuthorized
import platform.MediaPlayer.MPMediaLibraryAuthorizationStatusDenied
import platform.MediaPlayer.MPMediaLibraryAuthorizationStatusRestricted
import platform.MediaPlayer.MPMediaQuery
import platform.posix.O_RDONLY
import platform.posix.SEEK_END
import platform.posix.lseek
import platform.posix.pread
import platform.posix.close as posixClose
import platform.posix.open as posixOpen
import kotlin.coroutines.resume

/**
 * [MusicLibrary] over both the device Music library and the app's Documents folder.
 *
 * `MPMediaQuery` is the first-open path an iPhone user expects: downloaded and
 * synced Music.app tracks are already on the device. FairPlay items do not hand
 * raw samples to the audio encoder, so they use the on-device metadata/text
 * path while remaining playable through `MPMusicPlayerController`. Owned files
 * with an asset URL, and files copied into LatentJam through Files.app, retain
 * full waveform embeddings.
 *
 * ### Identity
 * [TrackId] is the path RELATIVE to Documents, never the absolute one: iOS
 * rewrites the container UUID in `/var/mobile/Containers/Data/Application/…`
 * across reinstalls and some OS updates, so absolute paths would orphan every
 * history row and index entry the first time that happened.
 */
internal class IosMusicLibrary(
    /** Where covers and the stored scan are kept; a test gives a folder of its own. */
    private val caches: () -> String? = { IosPaths.caches() },
    /** The app build a stored scan belongs to: an update reads every file once more with its own reader. */
    private val build: String = NSBundle.mainBundle.objectForInfoDictionaryKey("CFBundleVersion") as? String ?: "",
    /** Writes a cover to a path, all of it or nothing; false when it could not. */
    private val writeCover: (NSData, String) -> Boolean = { cover, path -> cover.writeToFile(path, true) },
    /** The folder whose files are the imports; a test gives one of its own. */
    private val documents: () -> String? = { IosPaths.documents() },
    /** Where the hidden ids and the sources switched off are kept; a test gives a folder of its own. */
    private val appSupport: () -> String? = { IosPaths.appSupport() },
    /** Stands in for the Music.app half in a test, since a simulator has no Music library; null reads the real one. */
    private val deviceSongs: (() -> List<TrackDescriptor>)? = null,
    /** False stands in a test for an iOS that plays an Ogg file and gives none of its tags. */
    private val systemReadsOggTags: Boolean = true,
) : MusicLibrary {

    /** One read of the Music.app half at a time: it pauses between slices, and a second caller takes its result. */
    private val deviceMutex = Mutex()

    /** Guards [cache] — [tracks] may be called from several screens at once. */
    private val scanMutex = Mutex()

    /** Prevents concurrent first screens from presenting the privacy prompt more than once. */
    private val authorizationMutex = Mutex()

    /** Serializes the small app-only visibility file. */
    private val visibilityMutex = Mutex()

    /**
     * Relative path → last scan result, reused while size and mtime agree. Kept between launches in
     * [ImportScanCache.FILE_NAME]: without that every cold start opened every imported file again.
     */
    private val cache = mutableMapOf<String, CachedTrack>()

    /**
     * Relative paths whose cover could not be written (no room), so that [cache] shows them without one. They are left
     * out of the stored scan, where "no cover" means the file has none, and the next launch reads them again.
     */
    private val coverNotWritten = mutableSetOf<String>()

    /**
     * Relative paths of songs that were listed for their album or genre ([isLikelyMusic]) and lost it since: the
     * listener cleared the tag, and the song went out of every list with no way in the app to put it back. Null until
     * read. Kept in Application Support, not with the stored scan: an update or a short disk throws that away.
     */
    private var listedForTags: MutableSet<String>? = null

    /** Whether the stored scan was asked for: once, before the first walk. */
    private var storedScanLoaded = false

    /** Whether [removeUnusedCovers] ran in this process: a cover too young for it then goes at a later launch. */
    private var coversSwept = false

    /** How many files this library opened to read their tags, the stored scan's whole point being that it is few. */
    internal var filesRead: Int = 0
        private set

    /**
     * The Music.app half of the last scan and the library revision it was read at.
     *
     * Main-thread confined, exactly like the query that fills it — see [cachedDeviceLibrary].
     */
    private var deviceCache: List<TrackDescriptor> = emptyList()
    private var deviceCacheRevision: Double? = null

    private class CachedTrack(val entry: ImportScanEntry, val descriptor: TrackDescriptor)

    private data class SourceSnapshot(
        val documents: List<TrackDescriptor>,
        val device: List<TrackDescriptor>,
        // False when Documents could not be enumerated at all, which is also the source of the
        // app-owned half of the library. Deliberately has no default: readability is a fact the
        // scan has to establish, and a snapshot that silently assumed it would authorize pruning.
        val documentsReadable: Boolean,
    )

    /**
     * Reports an incomplete scan whenever a source that should answer came back empty, because iOS
     * encodes "could not ask" as an empty list: Music.app returns no songs while the query is
     * still loading after a grant, and `enumeratorAtPath` returns null on a broken sandbox. An
     * empty result in that state is not evidence that previously indexed tracks were deleted, so
     * pruning must not treat it as a complete library. An enabled Music.app source that returned
     * zero songs is incomplete on its own — a library that never held imports offers nothing to
     * contrast the empty query with, which is exactly the case pruning used to erase.
     */
    // The screens ask from the main thread, at every return to the app: joining and sorting ten thousand songs there
    // stops the frames for a tenth of a second or more.
    override suspend fun scan(): LibraryScan {
        val hidden = hiddenTrackIdValues()
        val excludedSources = excludedSourceIds()
        val snapshot = sourceSnapshot(prompt = true)
        return withContext(Dispatchers.Default) {
            val documents = snapshot.documents.filterNot { sourceId(it) in excludedSources }
            val device = if (DEVICE_MUSIC_SOURCE_ID in excludedSources) emptyList() else snapshot.device
            val merged = mergeSources(documents, device)
            val shown = merged.listed
                .filterNot { it.id.value in hidden }
                .sortedBy { it.title?.lowercase() ?: "" }
            val shownIds = shown.mapTo(HashSet()) { it.id }
            LibraryScan(
                tracks = shown,
                complete = isCompleteSnapshot(snapshot, excludedSources),
                // Hidden, of a source switched off, or a Music.app song an import stands in for: out of sight, not gone.
                notShown = notShownIds(known = snapshot.documents + snapshot.device, shown = shown),
                shadowed = merged.shadowed.filterNot { it.id.value in hidden },
                listedCopies = buildMap {
                    for ((song, copies) in merged.copies) copies.firstOrNull { it in shownIds }?.let { put(song, it) }
                },
            )
        }
    }

    override suspend fun tracks(): List<TrackDescriptor> {
        val hidden = hiddenTrackIdValues()
        val excludedSources = excludedSourceIds()
        val snapshot = sourceSnapshot(prompt = true)
        return withContext(Dispatchers.Default) {
            val documents = snapshot.documents.filterNot { sourceId(it) in excludedSources }
            val device = if (DEVICE_MUSIC_SOURCE_ID in excludedSources) emptyList() else snapshot.device
            mergeSources(documents, device).listed
                .filterNot { it.id.value in hidden }
                .sortedBy { it.title?.lowercase() ?: "" }
        }
    }

    override suspend fun allKnownTracks(): List<TrackDescriptor> {
        val snapshot = sourceSnapshot()
        return withContext(Dispatchers.Default) {
            mergeSources(snapshot.documents, snapshot.device).listed
                .sortedBy { it.title?.lowercase() ?: "" }
        }
    }

    override suspend fun shadowedTracks(): List<TrackDescriptor> {
        val snapshot = sourceSnapshot()
        return withContext(Dispatchers.Default) {
            mergeSources(snapshot.documents, snapshot.device).shadowed
        }
    }

    /**
     * Each half vouches only for its own ids. Music.app's songs are certain only after it answered
     * with songs (the same rule as [snapshotIsComplete]); an import, only after Documents could be
     * listed. Both halves are read unmerged: an import that shadows the same Music.app song keeps
     * that song on the device.
     */
    override suspend fun missingTrackIds(ids: Collection<TrackId>): Set<TrackId> {
        if (ids.isEmpty()) return emptySet()
        val snapshot = sourceSnapshot()
        val present = HashSet<TrackId>(snapshot.documents.size + snapshot.device.size)
        snapshot.documents.mapTo(present) { it.id }
        snapshot.device.mapTo(present) { it.id }
        val deviceAnswered = snapshot.device.isNotEmpty()
        return provablyMissing(ids, present) { id ->
            if (id.value.startsWith(MEDIA_ID_PREFIX)) deviceAnswered else snapshot.documentsReadable
        }
    }

    private suspend fun deviceLibrary(prompt: Boolean): List<TrackDescriptor> {
        deviceSongs?.let { return it() }
        val canReadDeviceLibrary = if (prompt) {
            mediaLibraryAuthorized()
        } else {
            mediaLibraryAuthorizedWithoutPrompt()
        }
        return if (canReadDeviceLibrary) {
            // MediaPlayer's controller is explicitly main-thread-only. Keeping its query here as
            // well avoids relying on undocumented cross-thread behavior of the returned items.
            withContext(Dispatchers.Main) { cachedDeviceLibrary() }
        } else {
            emptyList()
        }
    }

    private suspend fun sourceSnapshot(prompt: Boolean = false): SourceSnapshot {
        val device = deviceLibrary(prompt)
        // Pessimistic until an enumeration actually opens: Documents that cannot even be located
        // ([documents] returns null for a malformed sandbox) were not checked either, so
        // they count as unreadable exactly like a root whose enumerator refuses to open.
        var readable = false
        val imports = withContext(Dispatchers.Default) {
            scanMutex.withLock {
                documents()?.let { root ->
                    readable = NSFileManager.defaultManager.enumeratorAtPath(root) != null
                    scan(root)
                }.orEmpty()
            }
        }
        return SourceSnapshot(documents = imports, device = device, documentsReadable = readable)
    }

    private fun isCompleteSnapshot(snapshot: SourceSnapshot, excludedSources: Set<String>): Boolean =
        snapshotIsComplete(
            documentsReadable = snapshot.documentsReadable,
            device = snapshot.device,
            deviceSourceEnabled = DEVICE_MUSIC_SOURCE_ID !in excludedSources,
        )

    override suspend fun hide(trackId: TrackId): Unit = withContext(Dispatchers.Default) {
        visibilityMutex.withLock {
            val hidden = readHiddenTrackIds().toMutableSet()
            if (hidden.add(trackId.value)) writeHiddenTrackIds(hidden)
        }
    }

    override suspend fun hide(trackIds: Collection<TrackId>): Unit = withContext(Dispatchers.Default) {
        visibilityMutex.withLock {
            val hidden = readHiddenTrackIds().toMutableSet()
            if (hidden.addAll(trackIds.map(TrackId::value))) writeHiddenTrackIds(hidden)
        }
    }

    override suspend fun unhide(trackId: TrackId): Unit = withContext(Dispatchers.Default) {
        visibilityMutex.withLock {
            val hidden = readHiddenTrackIds().toMutableSet()
            if (hidden.remove(trackId.value)) writeHiddenTrackIds(hidden)
        }
    }

    override suspend fun unhide(trackIds: Collection<TrackId>): Unit = withContext(Dispatchers.Default) {
        visibilityMutex.withLock {
            val hidden = readHiddenTrackIds().toMutableSet()
            if (hidden.removeAll(trackIds.map(TrackId::value).toSet())) writeHiddenTrackIds(hidden)
        }
    }

    override suspend fun hiddenTracks(): List<TrackDescriptor> {
        val hidden = hiddenTrackIdValues()
        if (hidden.isEmpty()) return emptyList()
        val snapshot = sourceSnapshot()
        // Unmerged: a hidden Music song an import stands in for is hidden all the same, and can be restored.
        return (snapshot.documents + snapshot.device)
            .filter { it.id.value in hidden }
            .distinctBy { it.id }
            .sortedBy { it.title?.lowercase() ?: "" }
    }

    override suspend fun hiddenTrackIds(): Set<TrackId> = withContext(Dispatchers.Default) {
        visibilityMutex.withLock { readHiddenTrackIds().mapTo(linkedSetOf(), ::TrackId) }
    }

    /**
     * The ids of hidden files that were deleted since stay on record, and are nothing to show. Only what is certain
     * counts: while the source that would hold one cannot be read, the answer stays "there are".
     */
    override suspend fun hasHiddenTracks(): Boolean {
        val hidden = hiddenTrackIds()
        return hidden.isNotEmpty() && missingTrackIds(hidden).size < hidden.size
    }

    override suspend fun unhideAll(): Unit = withContext(Dispatchers.Default) {
        visibilityMutex.withLock { writeHiddenTrackIds(emptySet()) }
    }

    override suspend fun replaceHidden(trackIds: Set<TrackId>): Unit = withContext(Dispatchers.Default) {
        visibilityMutex.withLock {
            writeHiddenTrackIds(trackIds.mapTo(linkedSetOf(), TrackId::value))
        }
    }

    override suspend fun sources(): List<LibrarySource> {
        val excluded = excludedSourceIds()
        val snapshot = sourceSnapshot()
        val imported = snapshot.documents
            .groupBy(::sourceId)
            .map { (id, tracks) ->
                LibrarySource(
                    id = id,
                    name = tracks.firstOrNull()?.folderPath,
                    trackCount = tracks.size,
                    enabled = id !in excluded,
                )
            }
        val device = if (snapshot.device.isEmpty() && !mediaLibraryAuthorizedWithoutPrompt()) {
            emptyList()
        } else {
            listOf(
                LibrarySource(
                    id = DEVICE_MUSIC_SOURCE_ID,
                    name = null,
                    trackCount = snapshot.device.size,
                    enabled = DEVICE_MUSIC_SOURCE_ID !in excluded,
                ),
            )
        }
        return (device + imported).sortedWith(
            compareByDescending<LibrarySource> { it.enabled }
                .thenBy { it.name.orEmpty().lowercase() },
        )
    }

    override suspend fun setSourceEnabled(sourceId: String, enabled: Boolean): Unit =
        withContext(Dispatchers.Default) {
            visibilityMutex.withLock {
                val excluded = readExcludedSourceIds().toMutableSet()
                val changed = if (enabled) excluded.remove(sourceId) else excluded.add(sourceId)
                if (changed) writeExcludedSourceIds(excluded)
            }
        }

    private suspend fun hiddenTrackIdValues(): Set<String> = withContext(Dispatchers.Default) {
        visibilityMutex.withLock { readHiddenTrackIds() }
    }

    private suspend fun excludedSourceIds(): Set<String> = withContext(Dispatchers.Default) {
        visibilityMutex.withLock { readExcludedSourceIds() }
    }

    private fun readHiddenTrackIds(): Set<String> = hiddenTrackPath()
        ?.let(::readLinesOrEmpty)
        .orEmpty()
        .mapNotNull(::decodeHexString)
        .toSet()

    private fun writeHiddenTrackIds(ids: Set<String>) {
        val path = hiddenTrackPath() ?: error("Application Support is unavailable")
        check(writeText(path, ids.sorted().joinToString("\n", transform = String::encodeHexString))) {
            "Could not write hidden tracks"
        }
    }

    private fun hiddenTrackPath(): String? =
        appSupport()?.let { IosPaths.child(it, HIDDEN_FILE_NAME) }

    private fun readExcludedSourceIds(): Set<String> = excludedSourcesPath()
        ?.let(::readLinesOrEmpty)
        .orEmpty()
        .mapNotNull(::decodeHexString)
        .toSet()

    private fun writeExcludedSourceIds(ids: Set<String>) {
        val path = excludedSourcesPath() ?: error("Application Support is unavailable")
        check(writeText(path, ids.sorted().joinToString("\n", transform = String::encodeHexString))) {
            "Could not write excluded sources"
        }
    }

    private fun excludedSourcesPath(): String? =
        appSupport()?.let { IosPaths.child(it, EXCLUDED_SOURCES_FILE_NAME) }

    private fun sourceId(track: TrackDescriptor): String =
        IMPORTED_SOURCE_PREFIX + track.folderPath.orEmpty()

    /**
     * A Files import and Music.app can refer to the same recording with unrelated platform IDs.
     * Prefer the app-owned file because it is always decodeable by SMART, and suppress only a
     * strong metadata+duration match so remixes and alternate releases stay separate. What is suppressed is
     * handed out beside the list: playlists and Favorites may name it by its own id ([LibraryScan.shadowed]).
     */
    private fun mergeSources(
        documents: List<TrackDescriptor>,
        device: List<TrackDescriptor>,
    ): MergedSources {
        val documentsByIdentity = documents
            .mapNotNull { track -> duplicateIdentity(track)?.let { it to track } }
            .groupBy({ it.first }, { it.second })
        val copies = HashMap<TrackId, List<TrackId>>()
        val (shadowed, uniqueDevice) = device.partition { candidate ->
            val identity = duplicateIdentity(candidate) ?: return@partition false
            val same = documentsByIdentity[identity].orEmpty().filter { document ->
                val left = document.durationMs
                val right = candidate.durationMs
                left != null && right != null && kotlin.math.abs(left - right) <= DUPLICATE_DURATION_TOLERANCE_MS
            }
            if (same.isNotEmpty()) copies[candidate.id] = same.map { it.id }
            same.isNotEmpty()
        }
        return MergedSources((documents + uniqueDevice).distinctBy { it.id }, shadowed, copies)
    }

    /**
     * The two halves as one library: one copy of each recording, and the Music.app songs an import stands in for,
     * with the imports that do ([copies]).
     */
    private class MergedSources(
        val listed: List<TrackDescriptor>,
        val shadowed: List<TrackDescriptor>,
        val copies: Map<TrackId, List<TrackId>>,
    )

    private fun duplicateIdentity(track: TrackDescriptor): String? {
        val title = track.title.normalizedIdentityPart() ?: return null
        val artist = track.artist.normalizedIdentityPart() ?: return null
        // Album is deliberately not part of identity: the same recording commonly appears under
        // its original album in one source and a compilation/single in the other. Title + artist
        // + a tight duration match is strong enough while still preserving named remixes.
        return "$title\u001f$artist"
    }

    private fun String?.normalizedIdentityPart(): String? = this
        ?.trim()
        ?.lowercase()
        ?.replace(WHITESPACE, " ")
        ?.takeIf(String::isNotBlank)

    /** Requests the system privacy grant once, on the main thread as UIKit expects. */
    private suspend fun mediaLibraryAuthorized(): Boolean = authorizationMutex.withLock {
        withContext(Dispatchers.Main) {
            when (val current = MPMediaLibrary.authorizationStatus()) {
                MPMediaLibraryAuthorizationStatusAuthorized -> true
                MPMediaLibraryAuthorizationStatusDenied,
                MPMediaLibraryAuthorizationStatusRestricted,
                -> false
                else -> suspendCancellableCoroutine { continuation ->
                    MPMediaLibrary.requestAuthorization { status ->
                        if (continuation.isActive) {
                            continuation.resume(status == MPMediaLibraryAuthorizationStatusAuthorized)
                        }
                    }
                }
            }
        }
    }

    private suspend fun mediaLibraryAuthorizedWithoutPrompt(): Boolean = withContext(Dispatchers.Main) {
        MPMediaLibrary.authorizationStatus() == MPMediaLibraryAuthorizationStatusAuthorized
    }

    /**
     * The Music.app half of the library, re-read only when Music.app says the library changed.
     *
     * `MPMediaQuery` is main-thread-only, and a songs query over a synced library hands back one
     * item per song whose properties are then read one by one — the most expensive part of a scan,
     * paid again on every scan and every return to the foreground. The descriptors are therefore
     * kept and reused while `MPMediaLibrary.lastModifiedDate` — the same revision the playback
     * controller resolves its cached items by — is unchanged. The query itself stays on the main
     * thread: MediaPlayer documents that for its controller, and the returned items are not touched
     * off it either.
     *
     * Only a nonempty answer becomes a cache entry. An empty one is the ambiguous state
     * [snapshotIsComplete] already refuses to trust — Music.app answers with an empty list for a
     * moment after the grant, before its query has loaded, and `lastModifiedDate` does not change
     * when the songs arrive — so it is asked again instead of being cached and hiding the library.
     */
    private suspend fun cachedDeviceLibrary(): List<TrackDescriptor> {
        deviceMutex.withLock {
            val library = MPMediaLibrary.defaultMediaLibrary()
            val revision = { library.lastModifiedDate.timeIntervalSince1970 }
            if (deviceCache.isNotEmpty() && deviceCacheRevision == revision()) return deviceCache
            val scanned = scanDeviceLibrary(revision)
            if (scanned.items.isNotEmpty()) {
                deviceCache = scanned.items
                // None when the library went on changing under the read: it is read again when next asked for.
                deviceCacheRevision = scanned.steadyAt
            }
            return scanned.items
        }
    }

    /**
     * Converts the Music.app library into the same descriptors used by app-owned files, on the main thread like the
     * query, but in slices: some ten properties of each of tens of thousands of songs, read in one go, held up the app.
     */
    @OptIn(ExperimentalForeignApi::class)
    private suspend fun scanDeviceLibrary(revision: () -> Double): SlicedRead<TrackDescriptor, Double> {
        var seen = HashSet<ULong>()
        val scanned = readInSlices(
            revision = revision,
            query = {
                seen = HashSet()
                MPMediaQuery.songsQuery().items.orEmpty()
            },
        ) { song ->
            (song as? MPMediaItem)?.takeIf { seen.add(it.persistentID) }?.let(::deviceTrack)
        }
        // Counts are useful for physical-device diagnosis without exposing private titles.
        println("IOS_LIBRARY: songs=${scanned.items.size}")
        return scanned
    }

    @OptIn(ExperimentalForeignApi::class)
    private fun deviceTrack(item: MPMediaItem): TrackDescriptor {
        val persistentId = item.persistentID.toString()
        return TrackDescriptor(
            id = TrackId("$MEDIA_ID_PREFIX$persistentId"),
            // An untitled Music.app item stays null rather than becoming an English literal
            // here: the library has no locale, so the UI draws its own localized fallback
            // (`track_untitled`), exactly as it already does for a null title from anywhere
            // else. The tag readers' own fallback for imported files is their file name.
            title = item.title.knownOrNull(),
            artist = item.artist.knownOrNull(),
            album = item.albumTitle.knownOrNull(),
            genre = item.genre.knownOrNull()?.let(::cleanGenre),
            durationMs = item.playbackDuration
                .takeIf { it.isFinite() && it > 0.0 }
                ?.times(1000.0)
                ?.toLong(),
            // Protected downloads intentionally leave this null. The text encoder still
            // indexes them, and the playback controller resolves the persistent ID.
            audioUri = item.assetURL?.absoluteString,
            artworkUri = null,
            // When the song joined the Music library; Music keeps no modification date of its own.
            addedAtMs = (item.dateAdded.timeIntervalSince1970 * 1000).toLong().takeIf { it > 0 },
            folderPath = "Music",
            year = releaseYear(item.releaseDate),
            trackNumber = item.albumTrackNumber.toInt().takeIf { it in 1..MAX_TRACK_NUMBER },
            discNumber = item.discNumber.toInt().takeIf { it in 1..MAX_TRACK_NUMBER },
            albumArtist = item.albumArtist.knownOrNull(),
        )
    }

    /** The music under [documents], files unchanged since the last walk taken from [cache]. Internal for its test. */
    @OptIn(ExperimentalForeignApi::class, BetaInteropApi::class)
    internal fun scan(documents: String): List<TrackDescriptor> {
        val manager = NSFileManager.defaultManager
        // enumeratorAtPath recurses and yields paths RELATIVE to the root, which is
        // exactly the identity we want — no string surgery on absolute paths.
        val walker = manager.enumeratorAtPath(documents) ?: return emptyList()
        if (!storedScanLoaded) {
            storedScanLoaded = true
            loadStoredScan(documents)
        }
        val found = mutableListOf<TrackDescriptor>()
        val live = mutableSetOf<String>()
        val kept = listedForTags ?: readListedForTags().also { listedForTags = it }
        var keptChanged = false
        var changed = false
        var readSinceStored = 0

        while (true) {
            val entry = walker.nextObject() ?: break
            val relativePath = entry as? String ?: continue
            if (!isListedAudioFile(relativePath)) continue
            // AppleDouble sidecars ("._Track.mp3") appear whenever a file is copied
            // across a non-native filesystem. They carry the extension but none of
            // the audio, so they would otherwise show up as unplayable rows.
            // A hidden folder is not the listener's either. The Files app keeps what was deleted in ".Trash" inside
            // this very folder for thirty days: a deleted song stayed in the library from there, under a new id, with
            // its history, heart and playlist rows left on the old one.
            if (relativePath.split('/').any { it.startsWith(".") }) continue

            val absolutePath = IosPaths.child(documents, relativePath)
            val attributes = manager.attributesOfItemAtPath(absolutePath, null)
            val sizeBytes = (attributes?.get(NSFileSize) as? NSNumber)?.longLongValue ?: 0L
            // A zero-byte file is an interrupted copy, not a track.
            if (sizeBytes <= 0L) continue
            val modifiedAtMs = (attributes?.get(NSFileModificationDate) as? NSDate)
                ?.timeIntervalSince1970?.times(1000)?.toLong() ?: 0L

            live += relativePath
            val cached = cache[relativePath]
            if (cached != null && cached.entry.sizeBytes == sizeBytes && cached.entry.modifiedAtMs == modifiedAtMs) {
                if (relativePath in kept || cached.descriptor.isLikelyMusic(relativePath)) found += cached.descriptor
                continue
            }

            val addedAtMs = (attributes?.get(NSFileCreationDate) as? NSDate)
                ?.timeIntervalSince1970?.times(1000)?.toLong()
            // One pool per file. What AVFoundation hands back is autoreleased, and this walk is a single
            // call on a worker with no pool of its own: without one, every file's metadata — its embedded
            // cover with it — stayed in memory until the last file of the library had been read.
            val tags = autoreleasepool { read(relativePath = relativePath, absolutePath = absolutePath) }
            val scanned = ImportScanEntry(relativePath, sizeBytes, modifiedAtMs, addedAtMs, tags)
            val descriptor = descriptorOf(documents, scanned)
            cache[relativePath] = CachedTrack(scanned, descriptor)
            changed = true
            // Stored as it goes. The first read of a large library, and the one after every update, opens each
            // file and takes minutes; stored only at the end, a listener who switched away and had the suspended
            // app ended by the system started from the first file again at every launch.
            if (++readSinceStored >= STORE_SCAN_EVERY_FILES) {
                readSinceStored = 0
                storeScan()
            }
            val likelyMusic = descriptor.isLikelyMusic(relativePath)
            if (!likelyMusic && cached != null && cached.descriptor.isTagged() &&
                cached.descriptor.isLikelyMusic(relativePath) && kept.add(relativePath)
            ) {
                keptChanged = true
            }
            if (likelyMusic || relativePath in kept) found += descriptor
        }

        // Drop entries for files the user has since deleted, so the cache cannot
        // grow without bound across a long session of importing and removing.
        if (cache.keys.retainAll(live)) changed = true
        coverNotWritten.retainAll(live)
        if (kept.retainAll(live)) keptChanged = true
        if (keptChanged) storeListedForTags(kept)
        if (changed) storeScan()
        if (changed || !coversSwept) {
            coversSwept = true
            removeUnusedCovers()
        }
        // Title order, case-insensitively, to match the Android library's
        // `TITLE COLLATE NOCASE ASC` so both platforms browse the same way.
        return found.sortedBy { it.title?.lowercase() ?: "" }
    }

    /**
     * Puts the stored scan into [cache]. An entry whose cover the cache folder no longer holds (the system empties
     * that folder when the device runs short of space) is left out, so its file is read again and the cover written
     * again. A stored file that is not whole, or of another build, puts nothing in.
     */
    private fun loadStoredScan(documents: String) {
        val directory = caches() ?: return
        val manager = NSFileManager.defaultManager
        val stored = manager.contentsAtPath(IosPaths.child(directory, ImportScanCache.FILE_NAME))?.toByteArray() ?: return
        val entries = ImportScanCache.decode(build, stored) ?: return
        // Songs of one album share one cover file: each is looked for once.
        val coverThere = HashMap<String, Boolean>()
        for (entry in entries) {
            val cover = entry.tags.coverFile
            val coverKept = cover == null || coverThere.getOrPut(cover) {
                '/' !in cover && manager.fileExistsAtPath(IosPaths.child(directory, cover))
            }
            if (coverKept) cache[entry.relativePath] = CachedTrack(entry, descriptorOf(documents, entry))
        }
    }

    /** Stores [cache] in one piece (a temporary file moved into place). It is regenerable, so a failed write is only a slower next launch. */
    private fun storeScan() {
        val directory = caches() ?: return
        ImportScanCache.encode(build, cache.values.map { it.entry }.filterNot { it.relativePath in coverNotWritten }).toNSData()
            .writeToFile(IosPaths.child(directory, ImportScanCache.FILE_NAME), true)
    }

    /**
     * Deletes the covers [cacheArtwork] wrote that no song in [cache] has any more: each full-size cover of a deleted
     * or changed file stayed for good. Runs at the end of a walk, when [cache] holds the files that are there. A
     * cover younger than a day stays: it may still be on screen. One that is needed again is written again when its
     * file is read, and Music.app's songs have none here.
     */
    @OptIn(ExperimentalForeignApi::class)
    private fun removeUnusedCovers() {
        val directory = caches() ?: return
        val manager = NSFileManager.defaultManager
        val used = cache.values.mapNotNullTo(HashSet()) { it.entry.tags.coverFile }
        val now = NSDate().timeIntervalSince1970
        for (name in manager.contentsOfDirectoryAtPath(directory, null).orEmpty().filterIsInstance<String>()) {
            if (!name.startsWith(COVER_PREFIX) || !name.endsWith(COVER_SUFFIX) || name in used) continue
            val path = IosPaths.child(directory, name)
            val written = (manager.attributesOfItemAtPath(path, null)?.get(NSFileModificationDate) as? NSDate)
                ?.timeIntervalSince1970 ?: continue
            if (now - written > UNUSED_COVER_SECONDS) manager.removeItemAtPath(path, null)
        }
    }

    /**
     * The descriptor of one imported file, from what a scan read and where the file is now. The stored scan keeps no
     * locator: [TrackId] is the relative path it is filed under, and the audio and cover locators are built on the
     * container's current folders, which iOS moves across installs and updates.
     */
    private fun descriptorOf(documents: String, entry: ImportScanEntry): TrackDescriptor {
        val relativePath = entry.relativePath
        val tags = entry.tags
        return TrackDescriptor(
            id = TrackId(relativePath),
            title = tags.title,
            artist = tags.artist,
            album = tags.album,
            genre = tags.genre,
            durationMs = tags.durationMs,
            audioUri = fileUrl(IosPaths.child(documents, relativePath)).absoluteString,
            artworkUri = tags.coverFile?.let { name ->
                caches()?.let { fileUrl(IosPaths.child(it, name)).absoluteString }
            },
            addedAtMs = entry.addedAtMs,
            modifiedAtMs = entry.modifiedAtMs.takeIf { it > 0 },
            // A file dropped straight into Documents has no folder of its own, so it stays one:
            // "Imported" here would merge it into the real Documents/Imported folder — a single
            // source with a single switch covering two unrelated sets of files. Android's path
            // projection returns null for a file in the mount root for the same reason.
            folderPath = relativePath.substringBeforeLast('/', "").takeIf(String::isNotBlank),
            year = tags.year,
            sizeBytes = entry.sizeBytes.takeIf { it > 0 },
            fileName = relativePath.substringAfterLast('/'),
            sourceRevision = "ios-import-v1:${entry.sizeBytes}:${entry.modifiedAtMs}",
            trackNumber = tags.trackNumber,
            discNumber = tags.discNumber,
            albumArtist = tags.albumArtist,
        )
    }

    @OptIn(ExperimentalForeignApi::class)
    private fun read(relativePath: String, absolutePath: String): ImportedFileTags {
        filesRead++
        coverNotWritten -= relativePath
        val url = fileUrl(absolutePath)
        val asset = AVURLAsset(url, null)
        val isOgg = relativePath.substringAfterLast('.', "").lowercase() in OGG_EXTENSIONS
        val asksSystem = systemReadsOggTags || !isOgg

        var title: String? = null
        var artist: String? = null
        var album: String? = null
        var created: String? = null
        var artwork: NSData? = null
        (if (asksSystem) asset.commonMetadata else emptyList<Any?>()).forEach { raw ->
            val item = raw as? AVMetadataItem ?: return@forEach
            when (item.commonKey) {
                AVMetadataCommonKeyTitle -> title = item.stringValue
                AVMetadataCommonKeyArtist -> artist = item.stringValue
                AVMetadataCommonKeyAlbumName -> album = item.stringValue
                AVMetadataCommonKeyCreationDate -> created = item.stringValue
                AVMetadataCommonKeyArtwork -> artwork = item.dataValue
            }
        }
        // AVFoundation assigns FLAC's vorb/METADATA_BLOCK_PICTURE the common artwork key, but
        // does not include it in commonMetadata. Its dataValue is the raw JPEG/PNG payload, so a
        // second pass over the complete metadata list recovers FLAC/OGG covers without a decoder.
        // Fetched once: each read of `metadata` crosses into AVFoundation and brings back a new list.
        val metadata = if (asksSystem) asset.metadata else emptyList<Any?>()
        // An older iOS (the simulator of GitHub's macOS 15 machines) plays an Ogg file and gives none of its tags: what
        // the system leaves out is read from the file itself.
        val comments by lazy {
            if (isOgg) withFile(absolutePath) { GenreTags.embeddedComments(it) }.orEmpty() else emptyList()
        }
        if (artwork == null) {
            metadata.forEach { raw ->
                val item = raw as? AVMetadataItem ?: return@forEach
                if (item.commonKey == AVMetadataCommonKeyArtwork) {
                    item.dataValue?.let { artwork = it }
                }
            }
        }
        artwork = if (artwork == null) coverOfAnotherType(absolutePath) else coverAmongSeveral(metadata, absolutePath) ?: artwork

        val seconds = trueOggSeconds(absolutePath) ?: CMTimeGetSeconds(asset.duration)
        return ImportedFileTags(
            // An untagged file still deserves a readable row, and this is what
            // MediaStore does on Android too, so the platforms agree.
            title = title.knownOrNull()
                ?: metadata.rawString("TITLE")
                ?: comments.text("TITLE")
                ?: relativePath.substringAfterLast('/').substringBeforeLast('.'),
            artist = artist.knownOrNull() ?: metadata.rawString("ARTIST", "ALBUMARTIST")
                ?: comments.text("ARTIST", "ALBUMARTIST"),
            album = album.knownOrNull() ?: metadata.rawString("ALBUM") ?: comments.text("ALBUM"),
            genre = (metadata.firstString(GENRE_IDENTIFIERS) ?: metadata.rawString("GENRE") ?: comments.text("GENRE"))
                ?.let(::cleanGenre)
                ?: metadata.rawString("TCO")?.let(::oldTagGenre)
                ?: metadata.iTunesNumericGenre(),
            // An indefinite or unreadable CMTime comes back NaN rather than throwing.
            durationMs = seconds.takeIf { !it.isNaN() && it > 0 }?.times(1000)?.toLong(),
            year = (metadata.firstString(YEAR_IDENTIFIERS) ?: metadata.rawYear() ?: created ?: comments.year())
                ?.let(::parseYear),
            trackNumber = TrackNumbers.parse(metadata.rawString("TRACKNUMBER", "TRCK", "TRK") ?: comments.text("TRACKNUMBER"))
                ?: metadata.iTunesPairNumber("trkn"),
            discNumber = TrackNumbers.parse(metadata.rawString("DISCNUMBER", "TPOS", "TPA") ?: comments.text("DISCNUMBER"))
                ?: metadata.iTunesPairNumber("disk"),
            albumArtist = metadata.rawString(
                "ALBUMARTIST", "ALBUM ARTIST", "ALBUM_ARTIST", "ALBUM%20ARTIST", "TPE2", "TP2", "aART",
            ) ?: comments.text("ALBUMARTIST", "ALBUM ARTIST", "ALBUM_ARTIST"),
            coverFile = artwork?.let { cacheArtwork(it, onNotWritten = { coverNotWritten += relativePath }) },
        )
    }

    /**
     * The cover of the FLAC or Ogg file at [path] by the tag editor's reader; null for any other file, and where there
     * is none. AVFoundation hands out only a picture typed as the front cover (iOS 26.5), and ffmpeg types the one it
     * writes as "other": such a song had its cover in the editor and nowhere else.
     */
    private fun coverOfAnotherType(path: String): NSData? {
        if (path.substringAfterLast('.', "").lowercase() !in VORBIS_COMMENT_EXTENSIONS) return null
        return withFile(path) { source -> TagCodecs.readCover(source) }?.bytes?.toNSData()
    }

    /**
     * The cover of an ID3 tag with more than one picture in it, as the tag editor picks it (CoverTarget): the first one
     * typed as the front cover, else the first typed as "other". Null leaves the picture the system gave: for a tag with
     * one picture, for any other kind of tag, and where the editor finds no cover. AVFoundation gives the first picture
     * whatever its type (iOS 26.5): a back cover stored before the front one was the song's cover everywhere but in the
     * editor, and so was one that a new cover was added behind.
     *
     * The types come with the pictures already read; only a tag where none is named the front cover is read again.
     */
    private fun coverAmongSeveral(metadata: List<*>, path: String): NSData? {
        val pictures = metadata.mapNotNull { raw ->
            // An ID3v2.2 item has no identifier (iOS 26.5), only its key.
            (raw as? AVMetadataItem)?.takeIf { (it.key as Any?) as? String in ID3_PICTURES }
        }
        if (pictures.size < 2) return null
        val front = pictures.firstOrNull { it.extraAttributes?.get(ID3_PICTURE_TYPE) as? String == ID3_FRONT_COVER }
        return front?.dataValue ?: withFile(path) { source -> TagCodecs.readCover(source) }?.bytes?.toNSData()
    }

    /**
     * The length of the Ogg file at [path], counted by the reader that also plays it; null for any other file, and
     * where it cannot be counted. An asset guesses it from the bitrate it first meets (a song that starts quietly read
     * several times too long), with precise timing asked for as well (iOS 26.5).
     *
     * Not for the other formats, whose lengths are right without it: the length is part of what a song's analysis is
     * filed under, and any change of it, however small, has the song analysed again. Nor for a file that [endsBlank]:
     * finding its length means searching all the blank for one more page, seconds in a large file.
     */
    @OptIn(ExperimentalForeignApi::class)
    private fun trueOggSeconds(path: String): Double? {
        val ogg = path.substringAfterLast('.', "").lowercase() in OGG_EXTENSIONS
        if (!ogg || endsBlank(path)) return null
        val file = runCatching { AVAudioFile(forReading = fileUrl(path), error = null) }.getOrNull() ?: return null
        val rate = file.processingFormat.sampleRate
        return (file.length / rate).takeIf { rate > 0 && it > 0 }
    }

    /**
     * Looks a value up by its RAW tag name, across whatever keyspace the
     * container uses.
     *
     * Needed because AVFoundation only maps some formats into the common
     * keyspace. ID3 arrives as `common[artist]`, but a FLAC's Vorbis comments
     * do not: `commonMetadata` is empty and the same value sits under
     * `vorb/ARTIST`. Without this, every FLAC in a library shows its filename
     * and "Unknown artist" while its tags are sitting right there.
     *
     * Matching on the part after the "/" keeps this keyspace-agnostic, so an
     * ID3 or iTunes file that also lacks a common mapping still resolves.
     *
     * [names] are in order of preference: a later one counts only where no earlier one has a value, whatever
     * order the file stores them in. Of several items of one name the first is taken.
     */
    private fun List<*>.rawString(vararg names: String): String? {
        var found: String? = null
        var foundAt = names.size
        forEach { raw ->
            val item = raw as? AVMetadataItem ?: return@forEach
            // An ID3v2.2 item has no identifier (iOS 26.5), only its key.
            val name = item.identifier?.substringAfterLast('/') ?: (item.key as Any?) as? String ?: return@forEach
            val at = names.indexOfFirst { it.equals(name, ignoreCase = true) }
            if (at < 0 || at >= foundAt) return@forEach
            found = item.stringValue.knownOrNull() ?: return@forEach
            foundAt = at
        }
        return found
    }

    /** [rawString] for comments read from the file itself: the first value of the first of [names] that has one. */
    private fun List<Pair<String, String>>.text(vararg names: String): String? =
        names.firstNotNullOfOrNull { name ->
            firstNotNullOfOrNull { (key, value) -> value.takeIf { key.equals(name, ignoreCase = true) }.knownOrNull() }
        }

    /** [rawYear] for comments read from the file itself. */
    private fun List<Pair<String, String>>.year(): String? =
        YEAR_NAMES.firstNotNullOfOrNull { name -> text(name)?.takeIf { parseYear(it) != null } }

    /**
     * The genre of an ID3v2.2 tag, a bare number by its name. A newer tag's number gets its name later, when the
     * file's own tags are read; that reader takes only the album from this one.
     */
    private fun oldTagGenre(raw: String): String? =
        cleanGenre(raw) ?: raw.trim().removeSurrounding("(", ")").toIntOrNull()?.let(GenreTags::ofNumber)

    /** The first of [YEAR_NAMES] whose value names a year: a "May 1994" must not hide the year beside it. */
    private fun List<*>.rawYear(): String? =
        YEAR_NAMES.firstNotNullOfOrNull { name -> rawString(name)?.takeIf { parseYear(it) != null } }

    /**
     * The first half of an iTunes `trkn`/`disk` atom. MP4 stores these as binary pairs rather than
     * text (two reserved bytes, the number, then the total, big-endian), so AVFoundation has no
     * string for them and [rawString] cannot see them.
     */
    @OptIn(ExperimentalForeignApi::class)
    private fun List<*>.iTunesPairNumber(atom: String): Int? {
        forEach { raw ->
            val item = raw as? AVMetadataItem ?: return@forEach
            if (item.identifier?.substringAfterLast('/') != atom) return@forEach
            val data = item.dataValue ?: return@forEach
            if (data.length < 4u) return@forEach
            val bytes = data.bytes?.readBytes(4) ?: return@forEach
            val value = ((bytes[2].toInt() and 0xFF) shl 8) or (bytes[3].toInt() and 0xFF)
            return value.takeIf { it in 1..MAX_TRACK_NUMBER }
        }
        return null
    }

    /**
     * The genre of iTunes' old `gnre` atom: two bytes, big-endian, an ID3v1 number plus one, which AVFoundation has
     * no string for. A number the table does not have is no genre.
     */
    private fun List<*>.iTunesNumericGenre(): String? {
        val item = AVMetadataItem
            .metadataItemsFromArray(this, filteredByIdentifier = AVMetadataIdentifieriTunesMetadataPredefinedGenre)
            .firstOrNull() as? AVMetadataItem
        val bytes = item?.dataValue?.toByteArray()?.takeIf { it.size >= 2 } ?: return null
        return GenreTags.ofNumber(Mp4Boxes.be16(bytes, 0) - 1)
    }

    /** First non-blank string value across [identifiers], in preference order. */
    private fun List<*>.firstString(identifiers: List<String?>): String? {
        val all = this
        identifiers.forEach { identifier ->
            val match = AVMetadataItem
                .metadataItemsFromArray(all, filteredByIdentifier = identifier)
                .firstOrNull() as? AVMetadataItem
            match?.stringValue.knownOrNull()?.let { return it }
        }
        return null
    }

    /**
     * Writes embedded cover art out to a file Coil can load, and answers the file's name.
     *
     * Keyed by the artwork bytes, rather than the track path. Tracks from one
     * album normally embed the same image; sharing one cache URI lets the
     * common catalogue recognize that album and avoids dozens of duplicate
     * cache files. A changed cover naturally gets a different key.
     *
     * A payload larger than [TagCodecs.MAX_COVER_BYTES] is refused instead of hashed and copied:
     * that is the same ceiling the tag readers apply to a cover, and without it this path would
     * duplicate whatever a malformed file claims to embed — in memory for the hash and again on
     * disk for the cache — for a cover no screen can show.
     *
     * [onNotWritten]: the cover is a good one and could not be written now, unlike the refused one, which never will be.
     */
    private fun cacheArtwork(data: NSData, onNotWritten: () -> Unit): String? {
        if (data.length > TagCodecs.MAX_COVER_BYTES.toULong()) return null
        val caches = caches() ?: return null
        var hash = 0xcbf29ce484222325uL
        data.toByteArray().forEach { byte ->
            hash = hash xor byte.toUByte().toULong()
            hash *= 0x100000001b3uL
        }
        val key = "${hash.toString(16)}-${data.length}"
        val name = "$COVER_PREFIX$key$COVER_SUFFIX"
        val target = IosPaths.child(caches, name)
        if (!NSFileManager.defaultManager.fileExistsAtPath(target)) {
            if (!writeCover(data, target)) {
                onNotWritten()
                return null
            }
        }
        // The name only: [descriptorOf] builds the locator on the cache folder as it is now.
        return name
    }

    /**
     * A tag-derived string, or null when it is missing.
     *
     * Also repairs mojibake: AVFoundation and MPMediaItem hand back whatever
     * bytes the container declared, and a UTF-8 tag mislabelled as Latin-1
     * reads back with "üß" turned into "Ã¼ÃŸ". Every call site here is text
     * read from a tag (title, artist, album, genre, and the raw fallbacks in
     * [rawString]/[firstString]) — never a file name or path — so repairing
     * unconditionally is safe, and a no-op for text that was never mangled.
     */
    private fun String?.knownOrNull(): String? = this?.takeIf { it.isNotBlank() }?.let(TextRepair::repair)

    /**
     * Files.app exposes every audio-shaped download, including notification clips and effects.
     * Keep explicitly tagged music regardless of length; otherwise require a song-like duration
     * and reject the conventional non-music folders. This mirrors Android's `IS_MUSIC` boundary
     * without pretending iOS file providers supply an equivalent media classification.
     */
    private fun TrackDescriptor.isLikelyMusic(relativePath: String): Boolean {
        val normalized = "/${relativePath.lowercase().replace('\\', '/')}"
        if (NON_MUSIC_PATH_SEGMENTS.any { segment -> "/$segment/" in normalized }) return false
        // Files inside `Documents/Imported` were explicitly imported by LatentJam's own picker
        // (including short video-extracted audio without album/genre tags), so keep any non-zero duration clip there.
        if (normalized.startsWith("/imported/") && (durationMs ?: 0L) > 0L) return true
        if (isTagged()) return true
        return durationMs?.let { it >= MIN_UNTAGGED_MUSIC_DURATION_MS } == true
    }

    private fun TrackDescriptor.isTagged(): Boolean = !album.isNullOrBlank() || !genre.isNullOrBlank()

    private fun listedForTagsPath(): String? = appSupport()?.let { IosPaths.child(it, LISTED_FOR_TAGS_FILE_NAME) }

    private fun readListedForTags(): MutableSet<String> = try {
        listedForTagsPath()?.let(::readLinesOrEmpty).orEmpty().mapNotNullTo(mutableSetOf(), ::decodeHexString)
    } catch (_: IllegalStateException) {
        mutableSetOf()
    }

    /** A failed write costs only the memory of it after the next update of the app. */
    private fun storeListedForTags(paths: Set<String>) {
        val path = listedForTagsPath() ?: return
        writeText(path, paths.sorted().joinToString("\n", transform = String::encodeHexString))
    }

    private companion object {
        /** How many newly read files go between two saves of the scan while it runs. */
        const val STORE_SCAN_EVERY_FILES = 200

        /** The name of a cover file in the cache folder, around its key. */
        const val COVER_PREFIX = "artwork-"
        const val COVER_SUFFIX = ".img"

        /** How old a cover that no song has must be before it is deleted: a day. */
        const val UNUSED_COVER_SECONDS = 24.0 * 60 * 60

        /** ID3's genre frame is TCON — "ContentType" in AVFoundation's naming. */
        val GENRE_IDENTIFIERS = listOf(
            AVMetadataIdentifierID3MetadataContentType,
            AVMetadataIdentifieriTunesMetadataUserGenre,
            AVMetadataIdentifieriTunesMetadataPredefinedGenre,
        )

        /** Matches [TrackNumbers]: anything larger is a placeholder, not a position. */
        const val MAX_TRACK_NUMBER = 999

        val YEAR_IDENTIFIERS = listOf(
            AVMetadataIdentifierID3MetadataRecordingTime,
            AVMetadataIdentifierID3MetadataYear,
            AVMetadataIdentifieriTunesMetadataReleaseDate,
        )

        /** File name extensions of the Ogg container. */
        val OGG_EXTENSIONS = setOf("opus", "ogg", "oga")
        val VORBIS_COMMENT_EXTENSIONS = OGG_EXTENSIONS + "flac"

        /** The keys of an ID3 picture, and what AVFoundation says beside one of its type (iOS 26.5; in no header). */
        val ID3_PICTURES = setOf("APIC", "PIC")
        const val ID3_PICTURE_TYPE = "pictureType"
        const val ID3_FRONT_COVER = "Cover (front)"

        /** The raw names of a year, in order of preference; the last is ID3v2.2's, whose names have three letters. */
        val YEAR_NAMES = listOf("DATE", "YEAR", "TYE")

        /** Namespace shared with the iOS playback controller. */
        const val MEDIA_ID_PREFIX = "ios-media:"
        const val HIDDEN_FILE_NAME = "hidden_tracks.txt"
        const val LISTED_FOR_TAGS_FILE_NAME = "listed_for_tags.txt"
        const val EXCLUDED_SOURCES_FILE_NAME = "excluded_music_sources.txt"
        const val DEVICE_MUSIC_SOURCE_ID = "ios:music"
        const val IMPORTED_SOURCE_PREFIX = "ios:folder:"
        const val DUPLICATE_DURATION_TOLERANCE_MS = 2_000L

        /** Untagged clips below this are overwhelmingly alerts/effects, not library tracks. */
        const val MIN_UNTAGGED_MUSIC_DURATION_MS = 30_000L

        val NON_MUSIC_PATH_SEGMENTS = setOf(
            "alarms", "notifications", "recordings", "ringtones", "sfx", "sound effects",
            "voice memos",
        )

    }
}

/**
 * Container extensions AVFoundation can decode on iOS.
 *
 * Ogg/Opus is included deliberately: CoreAudio gained Ogg container
 * parsing and Opus decoding, and leaving it out silently hid a fifth of
 * a real test library — the kind of gap that looks like "the app lost my
 * music" rather than "that format is unsupported".
 */
private val AUDIO_EXTENSIONS = setOf(
    "mp3", "m4a", "m4b", "aac", "wav", "aif", "aiff", "aifc", "caf", "flac",
    "opus", "ogg", "oga",
)

/**
 * Whether the file at [path] ends in nothing but zeros: a download that stopped short in a file made at its full
 * size. An Ogg page is shorter than what is looked at, so a whole Ogg file always has the header of one there.
 */
@OptIn(ExperimentalForeignApi::class)
internal fun endsBlank(path: String): Boolean {
    val file = posixOpen(path, O_RDONLY)
    if (file < 0) return false
    try {
        val size = lseek(file, 0L, SEEK_END)
        if (size <= 0L) return false
        val tail = ByteArray(minOf(size, BLANK_TAIL_BYTES).toInt())
        val read = tail.usePinned { pread(file, it.addressOf(0), tail.size.toULong(), size - tail.size) }
        return read == tail.size.toLong() && tail.all { it == 0.toByte() }
    } finally {
        posixClose(file)
    }
}

/** [block] on the file at [path], open for as long as it runs; null when it cannot be opened. */
@OptIn(ExperimentalForeignApi::class)
private fun <T> withFile(path: String, block: (RandomAccessSource) -> T): T? {
    val file = posixOpen(path, O_RDONLY)
    if (file < 0) return null
    try {
        return block(object : RandomAccessSource {
            override val length: Long = maxOf(lseek(file, 0L, SEEK_END), 0L)

            override fun read(offset: Long, count: Int): ByteArray? {
                if (offset < 0 || count < 0 || offset > length - count) return null
                val bytes = ByteArray(count)
                var done = 0
                while (done < count) {
                    val more = bytes.usePinned { pread(file, it.addressOf(done), (count - done).toULong(), offset + done) }
                    if (more <= 0L) return null
                    done += more.toInt()
                }
                return bytes
            }
        })
    } finally {
        posixClose(file)
    }
}

/** An Ogg page is at most 65,307 bytes long. */
private const val BLANK_TAIL_BYTES = 64L * 1024

/**
 * Whether the scan of the app's Documents lists a file of this [name] (or path), by its extension. The importer asks
 * the same: a file placed there under any other name would be reported as imported and never be seen.
 */
public fun isListedAudioFile(name: String): Boolean =
    name.substringAfterLast('.', "").lowercase() in AUDIO_EXTENSIONS

/**
 * Whether one iOS scan saw every source that was supposed to answer.
 *
 * An empty list from MediaPlayer is not evidence of a deleted library: before the grant, and for a
 * moment after it while the query is still loading, `MPMediaQuery` returns the same empty list it
 * returns for a device that genuinely holds no songs, and the app cannot tell those apart. Only a
 * nonempty device result proves the query answered, so an enabled device source with zero tracks
 * leaves the scan incomplete regardless of what Documents holds: imports cannot vouch for the
 * device half, and an empty Documents folder is precisely the case where a stale snapshot would
 * otherwise look like confirmation that the whole library disappeared. Documents that cannot be
 * enumerated at all are incomplete for the same reason.
 *
 * The one deliberate exception is a device source the user switched off: it was never expected to
 * answer, so its silence cannot make the scan partial. The cost is that a device library which is
 * genuinely empty never authorizes pruning; the same source switch that hides its rows is also the
 * way to make the app-owned half authoritative.
 */
internal fun snapshotIsComplete(
    documentsReadable: Boolean,
    device: List<TrackDescriptor>,
    deviceSourceEnabled: Boolean,
): Boolean {
    if (!documentsReadable) return false
    if (!deviceSourceEnabled) return true
    return device.isNotEmpty()
}

/** Newline-safe storage for arbitrary relative paths and MediaPlayer IDs. */
private fun String.encodeHexString(): String = encodeToByteArray().joinToString("") { byte ->
    (byte.toInt() and 0xff).toString(16).padStart(2, '0')
}

private fun decodeHexString(value: String): String? {
    if (value.length % 2 != 0) return null
    return runCatching {
        ByteArray(value.length / 2) { index ->
            value.substring(index * 2, index * 2 + 2).toInt(16).toByte()
        }.decodeToString()
    }.getOrNull()
}

/** Whole-file rewrite; playlists are few and short. */
internal class FilePlaylistStore : PlaylistStore {

    private fun path(): String? = IosPaths.appSupport()?.let { IosPaths.child(it, FILE_NAME) }

    override suspend fun read(): List<String> = withContext(Dispatchers.Default) {
        // Not "no playlists": the store would hold an empty list for the rest of the process, and the next edit
        // would write only that over the file. Unavailable storage fails the read, as it fails the write.
        readLinesOrEmpty(path() ?: error("Application Support is unavailable"))
    }

    override suspend fun write(lines: List<String>): Unit = withContext(Dispatchers.Default) {
        val target = path() ?: error("Application Support is unavailable")
        check(writeText(target, lines.joinToString("\n"))) {
            "Could not write playlists"
        }
    }

    private companion object {
        const val FILE_NAME = "playlists.txt"
    }
}

public actual fun musicLibraryModule(): Module = module {
    single<MusicLibrary> { IosMusicLibrary() }
    single<PlaylistStore> { FilePlaylistStore() }
    single<Playlists> { DefaultPlaylists(store = get()) }
}

public actual fun nowMillis(): Long = (NSDate().timeIntervalSince1970 * 1000).toLong()

/**
 * The year Music.app files a song under: its release date in the time zone of the [phone]'s calendar, always as a
 * Gregorian year, which is what the tags of files hold. By a Buddhist or Japanese calendar the year was 2567 or 6.
 * Without it, a year search could never match a Music.app song and SMART lost the era signal.
 */
internal fun releaseYear(date: NSDate?, phone: NSCalendar = NSCalendar.currentCalendar): Int? {
    if (date == null) return null
    val gregorian = NSCalendar(calendarIdentifier = NSCalendarIdentifierGregorian!!).apply { timeZone = phone.timeZone }
    val year = gregorian.component(NSCalendarUnitYear, fromDate = date).toInt()
    return year.takeIf { it in RELEASE_YEARS }
}

/** The tag readers' bounds: a placeholder date ("year one") is no release year. */
private val RELEASE_YEARS = 1000..2999

private val WHITESPACE = Regex("\\s+")
