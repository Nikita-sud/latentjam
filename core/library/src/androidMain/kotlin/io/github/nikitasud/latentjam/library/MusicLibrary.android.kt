/*
 * Copyright (c) 2026 LatentJam Project
 * SPDX-License-Identifier: Apache-2.0
 */
package io.github.nikitasud.latentjam.library

import android.content.ContentUris
import android.content.Context
import android.media.MediaScannerConnection
import android.net.Uri
import android.os.Environment
import android.os.ParcelFileDescriptor
import android.os.storage.StorageManager
import android.provider.MediaStore
import io.github.nikitasud.latentjam.library.tags.CoverEdit
import io.github.nikitasud.latentjam.library.tags.CoverPicture
import io.github.nikitasud.latentjam.library.tags.RandomAccessSource
import io.github.nikitasud.latentjam.library.tags.TagCodecs
import io.github.nikitasud.latentjam.library.tags.TextRepair
import io.github.nikitasud.latentjam.library.tags.TrackIdentityTags
import io.github.nikitasud.latentjam.library.tags.readTrackIdentityTags
import io.github.nikitasud.latentjam.smart.MediaStoreArtwork
import io.github.nikitasud.latentjam.smart.TrackDescriptor
import io.github.nikitasud.latentjam.smart.TrackId
import kotlinx.coroutines.CancellationException
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.currentCoroutineContext
import kotlinx.coroutines.ensureActive
import kotlinx.coroutines.suspendCancellableCoroutine
import kotlinx.coroutines.sync.Mutex
import kotlinx.coroutines.sync.withLock
import kotlinx.coroutines.withContext
import kotlinx.coroutines.withTimeoutOrNull
import org.koin.core.module.Module
import org.koin.dsl.module
import java.io.FileInputStream
import java.nio.ByteBuffer
import java.nio.channels.FileChannel
import java.util.concurrent.atomic.AtomicInteger
import kotlin.coroutines.resume

/**
 * [MusicLibrary] backed by Android's [MediaStore].
 *
 * Uses the system media index (fast, no file walking, respects `.nomedia`).
 * Each track's [TrackDescriptor.audioUri] is a `content://` URI the future
 * embedding backend can open for decoding. Genre is left `null` for now:
 * MediaStore models genres as a separate join table and the per-track lookup
 * is costly — it lands together with the real indexing pipeline.
 *
 * Requires `READ_MEDIA_AUDIO` (API 33+) or `READ_EXTERNAL_STORAGE` (≤32);
 * without the grant the query yields at most the files the app itself made, and the scan is not complete.
 */
internal class MediaStoreMusicLibrary(
    private val context: Context,
) : MusicLibrary {

    private val visibilityMutex = Mutex()
    private val scanLock = Any()
    override val preservesRelocatedTrackIds: Boolean get() = true
    private val identityFile = java.io.File(context.filesDir, "track-identities-v1.txt")

    /** Registered rows not yet checked under the provider's present database; the registry writes it. */
    private val uncheckedRowsFile = java.io.File(context.filesDir, "track-identities-unchecked.txt")
    /**
     * What the registry keeps beside itself and not in itself: the content mark of each registered file, when each
     * row was first seen, and the superseded pairs. Release 0.9.6 refuses a registry line with an eleventh field,
     * and a listener may go back to it. Missing or damaged, it means none of the three. (Named for the marks, which
     * were all it held at first.)
     */
    private val identitySidecarFile = java.io.File(context.filesDir, "track-identities-marks.txt")
    private val identities = AndroidTrackIdentities(
        read = { if (identityFile.exists()) identityFile.bufferedReader() else null },
        write = { contents -> identityFile.atomicReplace(contents) },
        readUnchecked = { if (uncheckedRowsFile.exists()) uncheckedRowsFile.readText() else null },
        writeUnchecked = { contents -> uncheckedRowsFile.atomicReplaceText(contents) },
        readSidecar = { if (identitySidecarFile.exists()) identitySidecarFile.bufferedReader() else null },
        writeSidecar = { contents -> identitySidecarFile.atomicReplace(contents) },
        // The rows in the trash and those still being written can be asked for from Android 11 (see audioRowIds).
        allRowsIncludeTrash = android.os.Build.VERSION.SDK_INT >= android.os.Build.VERSION_CODES.R,
        readFile = { track, mark, tags ->
            val uri = track.audioUri?.let(Uri::parse)
            uri?.let { context.contentResolver.openFileDescriptor(it, "r") }?.let { descriptor ->
                // The stream owns the descriptor: one close releases both, nothing left to a finalizer. One opening
                // serves the content mark and the tags, each read only when it is asked for.
                ParcelFileDescriptor.AutoCloseInputStream(descriptor).use { input ->
                    val source = ChannelSource(input.channel)
                    // Asked here too: a file opened for its tags alone has no mark to tell its size by.
                    if (isOtherSize(track, source.length)) null else fileEvidenceOf(source, mark, tags)
                }
            }
        },
    )

    /** MediaStore's version as of the last scan the registry was saved under; see [RowIds]. */
    private val providerVersionFile = java.io.File(context.filesDir, "track-identities-provider.txt")

    /**
     * MediaStore's opaque version, which changes when its database is replaced (and with it every row id). Null
     * before Android 10, which has none, and when the provider cannot be asked.
     */
    private fun providerVersion(): String? = try {
        if (android.os.Build.VERSION.SDK_INT >= android.os.Build.VERSION_CODES.Q) MediaStore.getVersion(context) else null
    } catch (_: Exception) {
        null
    }

    private fun recordedProviderVersion(): String? = try {
        if (providerVersionFile.exists()) providerVersionFile.readText() else null
    } catch (_: Exception) {
        null
    }

    override suspend fun rememberTrackIdentities(): Unit = withContext(Dispatchers.IO) {
        val job = currentCoroutineContext()
        try {
            identities.remember { job.ensureActive() }
        } catch (cancelled: CancellationException) {
            throw cancelled
        } catch (_: java.io.IOException) {
            // Keep the last durable registry. A later background pass retries.
        }
    }

    private val supersededSeen = kotlinx.coroutines.flow.MutableStateFlow(0L)
    override val supersededChanges: kotlinx.coroutines.flow.StateFlow<Long> get() = supersededSeen

    override suspend fun supersededTracks(): List<SupersededTrack> = withContext(Dispatchers.IO) {
        try {
            identities.superseded()
        } catch (_: java.io.IOException) {
            // A registry that cannot be read names no pair; it is asked again after the next scan.
            emptyList()
        }
    }

    override suspend fun followedTracks(): List<SupersededTrack>? = withContext(Dispatchers.IO) {
        try {
            identities.followed()
        } catch (_: java.io.IOException) {
            null
        }
    }

    override suspend fun stillSuperseded(tracks: Collection<SupersededTrack>): List<SupersededTrack> =
        withContext(Dispatchers.IO) {
            try {
                identities.stillSuperseded(tracks)
            } catch (_: java.io.IOException) {
                emptyList()
            }
        }

    override suspend fun forgetSuperseded(tracks: Collection<SupersededTrack>): Unit = withContext(Dispatchers.IO) {
        try {
            identities.forgetSuperseded(tracks)
        } catch (_: java.io.IOException) {
            // Still on record as waiting: reported again, and acting on a pair twice changes nothing.
        }
    }

    /**
     * Whether MediaStore has an album-artist column. It is public from API 30, but the scanner filled
     * `album_artist` long before. Below 30 it is used only when the provider actually has it;
     * otherwise tag enrichment reads the file (spec §3.5). A query naming a missing column throws.
     *
     * Only a definitive answer is remembered: a scan before the storage grant throws a
     * SecurityException or gets no cursor, and that must not read as "no column" for the life of
     * the process. Such a scan goes without the column and probes again at the next one.
     */
    @Volatile
    private var albumArtistColumnKnown: Boolean? = null

    private fun albumArtistColumn(): Boolean {
        albumArtistColumnKnown?.let { return it }
        if (android.os.Build.VERSION.SDK_INT >= android.os.Build.VERSION_CODES.R) {
            albumArtistColumnKnown = true
            return true
        }
        return try {
            val cursor = context.contentResolver.query(
                MediaStore.Audio.Media.EXTERNAL_CONTENT_URI, arrayOf(ALBUM_ARTIST), "0", null, null,
            )
            if (cursor == null) {
                false
            } else {
                cursor.close()
                albumArtistColumnKnown = true
                true
            }
        } catch (_: IllegalArgumentException) {
            albumArtistColumnKnown = false
            false
        } catch (_: android.database.sqlite.SQLiteException) {
            albumArtistColumnKnown = false
            false
        } catch (_: Exception) {
            false
        }
    }
    private val hiddenFile = java.io.File(context.filesDir, HIDDEN_FILE_NAME)
    private val excludedSourcesFile = java.io.File(context.filesDir, EXCLUDED_SOURCES_FILE_NAME)
    private val coverOverrides = TrackCoverOverrides(
        directory = java.io.File(context.filesDir, TRACK_COVERS_DIRECTORY),
        readCover = ::readEmbeddedCover,
    )

    override suspend fun scan(): LibraryScan = withContext(Dispatchers.IO) {
        val excludedSources = visibilityMutex.withLock { readExcludedSourceIds() }
        val snapshot = queryTracks()
        val hidden = hiddenIdsAfterScan()
        val shown = snapshot.tracks.filterNot { track ->
            track.id.value in hidden || sourceId(track.folderPath) in excludedSources
        }
        // The songs of a card the system no longer lists: no scan will show them until it is back, and this one is no
        // evidence about them. Null when the registry cannot say.
        val outOfReach = try {
            tracksOnUnlistedVolumes()
        } catch (_: java.io.IOException) {
            null
        }
        val onCardsAway = outOfReach.orEmpty() - snapshot.tracks.mapTo(HashSet()) { it.id }
        snapshot.copy(
            tracks = shown,
            // Out of sight, not gone: with these a complete scan no longer reads as "their files were deleted".
            notShown = notShownIds(known = snapshot.tracks, shown = shown) + onCardsAway,
            outOfReach = onCardsAway.filterNotTo(HashSet()) { it.value in hidden },
            // MediaStore answers for mounted volumes only. With a card out, ejected or still being checked after a
            // boot, its songs are simply absent from the rows: such a scan is no evidence that they are gone. Taken
            // for a complete one, it let the analysis of every song on the card be dropped, to be done again from
            // scratch when the card came back.
            complete = snapshot.complete && outOfReach != null && !storageMayBeMissing(),
        )
    }

    override suspend fun indexNewFiles(): Unit = withContext(Dispatchers.IO) {
        try {
            val roots = storageRoots()
            if (roots.isEmpty()) return@withContext
            // From Android 10 the scanner walks a folder it is given, skips unchanged files and honours
            // .nomedia itself, so each volume's root is enough. It must be: from Android 11 an app
            // cannot even list a file MediaStore does not know, the storage layer hides it. Before 10
            // the scanner takes single files only, and an app sees every file, so LatentJam hands it
            // exactly the ones it is missing.
            val paths = if (android.os.Build.VERSION.SDK_INT >= android.os.Build.VERSION_CODES.Q) {
                roots.map(java.io.File::getPath)
            } else {
                unindexedAudioFiles(roots, knownAudioPaths())
            }
            if (paths.isEmpty()) return@withContext
            // A scanner that goes quiet must not hold the Refresh forever. It keeps indexing in the
            // background, and the next scan the app makes shows what it has added since.
            withTimeoutOrNull(INDEXING_WAIT_MS) { scanFiles(paths) }
        } catch (cancelled: CancellationException) {
            throw cancelled
        } catch (failure: Exception) {
            // The Refresh still re-reads what MediaStore has; only the new files wait for the system.
            println("Library: could not ask the media scanner to index new files: $failure")
        }
    }

    /** Hands [paths] to the media scanner in one call and returns after its last callback. */
    private suspend fun scanFiles(paths: List<String>): Unit = suspendCancellableCoroutine { continuation ->
        val remaining = AtomicInteger(paths.size)
        MediaScannerConnection.scanFile(context, paths.toTypedArray(), null) { _, _ ->
            if (remaining.decrementAndGet() == 0 && continuation.isActive) continuation.resume(Unit)
        }
    }

    /** The root of every mounted storage volume: the device's own and any SD card or USB drive. */
    private fun storageRoots(): List<java.io.File> {
        if (android.os.Build.VERSION.SDK_INT >= android.os.Build.VERSION_CODES.R) {
            val volumes = context.getSystemService(StorageManager::class.java)?.storageVolumes.orEmpty()
            return volumes
                .filter { it.state == Environment.MEDIA_MOUNTED || it.state == Environment.MEDIA_MOUNTED_READ_ONLY }
                .mapNotNull { it.directory }
        }
        // Before Android 11 a volume does not name its directory; each app-specific one sits inside it.
        return context.getExternalFilesDirs(null).filterNotNull()
            .mapNotNull { storageVolumeRoot(it.path) }
            .distinct()
            .map { java.io.File(it) }
    }

    /**
     * Every audio-named path MediaStore has a row for, filed as audio or not: a file the scanner
     * has seen and filed as something else (an Opus file on Android 7) is not handed to it again.
     */
    private fun knownAudioPaths(): Set<String> {
        @Suppress("DEPRECATION") val data = MediaStore.Files.FileColumns.DATA
        val (selection, arguments) = audioPathSelection(data)
        return context.contentResolver.query(
            MediaStore.Files.getContentUri("external"),
            arrayOf(data),
            selection,
            arguments,
            null,
        )?.use { cursor ->
            buildSet(cursor.count) {
                while (cursor.moveToNext()) cursor.getString(0)?.let(::add)
            }
        } ?: throw IllegalStateException("MediaStore gave no cursor")
    }

    override suspend fun tracks(): List<TrackDescriptor> = scan().tracks

    override suspend fun allKnownTracks(): List<TrackDescriptor> =
        withContext(Dispatchers.IO) { queryTracks().tracks }

    override suspend fun missingTrackIds(ids: Collection<TrackId>): Set<TrackId> =
        withContext(Dispatchers.IO) {
            if (ids.isEmpty()) return@withContext emptySet()
            // MediaStore answers for mounted volumes only. A card that is out keeps its rows, and
            // its songs come back under the same ids when it returns: nothing is certain until then.
            if (storageMayBeMissing()) return@withContext emptySet()
            try {
                val present = audioRowIds()?.mapTo(HashSet()) { identities.logicalId(it.value) }
                    ?: return@withContext emptySet()
                // Nor of a song on a card the system no longer lists, which nothing above can see is out.
                val outOfReach = tracksOnUnlistedVolumes()
                provablyMissing(ids, present) { it !in outOfReach }
            } catch (_: java.io.IOException) {
                // A registry that cannot be read names no track for any row: nothing is certain, and a restore
                // that asks what this device still holds must not fail on it.
                emptySet()
            }
        }

    /**
     * Every audio row MediaStore holds, music or not, in the trash or still being written: a row in
     * any of those states is a file on the device. Null when the provider could not be asked, or without music
     * access, when it names the app's own files alone ([mayReadAudio]).
     *
     * The rows in the trash and the pending ones can be asked for from Android 11 only. Before, a row that is not
     * in this set may still be such a file, and the identity registry is told so (`allRowsIncludeTrash`): it
     * supersedes no track there.
     */
    private fun audioRowIds(): Set<TrackId>? = if (!mayReadAudio()) null else try {
        val projection = arrayOf(MediaStore.Audio.Media._ID)
        val cursor = if (android.os.Build.VERSION.SDK_INT >= android.os.Build.VERSION_CODES.R) {
            val arguments = android.os.Bundle().apply {
                putInt(MediaStore.QUERY_ARG_MATCH_TRASHED, MediaStore.MATCH_INCLUDE)
                putInt(MediaStore.QUERY_ARG_MATCH_PENDING, MediaStore.MATCH_INCLUDE)
            }
            context.contentResolver.query(MediaStore.Audio.Media.EXTERNAL_CONTENT_URI, projection, arguments, null)
        } else {
            context.contentResolver.query(MediaStore.Audio.Media.EXTERNAL_CONTENT_URI, projection, null, null, null)
        }
        cursor?.use {
            val idColumn = it.getColumnIndexOrThrow(MediaStore.Audio.Media._ID)
            HashSet<TrackId>(it.count).apply {
                while (it.moveToNext()) add(TrackId(it.getLong(idColumn).toString()))
            }
        }
    } catch (_: Exception) {
        null
    }

    /**
     * The state of every storage volume the system knows of now, and from Android 11 of every one
     * it saw within the last week too (a card taken out stays listed, unmounted). Before Android 11
     * a card that is physically out is not listed at all, nor is one out for longer than that week: only the
     * registry still names it ([tracksOnUnlistedVolumes]).
     */
    private fun recentVolumes(): List<VolumeState> = try {
        val storage = context.getSystemService(android.os.storage.StorageManager::class.java)
        when {
            storage == null -> listOf(VolumeState(null, null))
            android.os.Build.VERSION.SDK_INT >= android.os.Build.VERSION_CODES.R ->
                storage.recentStorageVolumes.map { VolumeState(volumeId(it), it.state) }
            else -> storage.storageVolumes.map { VolumeState(volumeId(it), it.state) }
        }
    } catch (_: Exception) {
        listOf(VolumeState(null, null))
    }

    /** A volume's name as a scanned track's [TrackDescriptor.storageVolume] holds it; null when it has none. */
    private fun volumeId(volume: android.os.storage.StorageVolume): String? = when {
        volume.isPrimary -> FolderTree.PRIMARY_VOLUME
        android.os.Build.VERSION.SDK_INT >= android.os.Build.VERSION_CODES.R -> volume.mediaStoreVolumeName?.lowercase()
        // MediaStore names a card by its lowercase id before Android 11 too.
        else -> volume.uuid?.lowercase()
    }

    /**
     * [storageMayBeMissing] for the volumes the system lists now and the ones the registry knows songs on. A registry
     * that cannot be read knows nothing, and then every volume that is away counts, as it did before.
     */
    private fun storageMayBeMissing(): Boolean {
        val known = try {
            identities.volumes()
        } catch (_: java.io.IOException) {
            null
        }
        return storageMayBeMissing(recentVolumes(), known)
    }

    /**
     * The songs the registry has on a volume the system does not list at all ([unlistedVolumes]). Such a card does
     * not make a scan incomplete, as one it lists as out does: it may never come back, and then no deleted song
     * would ever leave the library's stores. Its own songs are only not to be taken for deleted. An IOException when
     * the registry cannot be read.
     */
    private fun tracksOnUnlistedVolumes(): Set<TrackId> =
        identities.tracksOn(unlistedVolumes(recentVolumes(), identities.volumes()))

    /**
     * Whether music access is granted now. Without it a query need not fail: from Android 10 it answers with the rows
     * of the files the app itself made (audio taken out of a video, a file added to the library) and nothing else,
     * which looks exactly like a library of those files alone.
     */
    private fun mayReadAudio(): Boolean =
        context.checkSelfPermission(audioReadPermission(android.os.Build.VERSION.SDK_INT)) ==
            android.content.pm.PackageManager.PERMISSION_GRANTED

    private suspend fun queryTracks(): LibraryScan {
        val job = currentCoroutineContext()
        return synchronized(scanLock) {
            val granted = mayReadAudio()
            var durable = true
            var whole = true
            mediaStoreLibraryScan(granted = granted, durable = { durable && whole }) {
                val read = readWhole(::musicRowIds, ::queryRawTracks) ?: return@mediaStoreLibraryScan null
                val tracks = read.tracks
                whole = read.whole
                val version = providerVersion()
                val rowIds = rowIds(current = version, recorded = recordedProviderVersion())
                val resolved = try {
                    val probe = identities.needsRelocationProbe(tracks, rowIds)
                    identities.resolve(
                        tracks,
                        allAudioIds = if (probe) audioRowIds()?.mapTo(HashSet(), TrackId::value) else null,
                        storageAvailable = probe && whole && !storageMayBeMissing(),
                        rowIds = rowIds,
                        cancellationCheck = { job.ensureActive() },
                    )
                } catch (_: java.io.IOException) {
                    // A registry that could not be read or committed (storage full, a damaged file) is not an
                    // authoritative scan, but the music is still there: an empty answer emptied the library on
                    // screen and SMART's. The rows go by the ids already on storage, and the scan is not complete.
                    durable = false
                    identities.durable(tracks, rowIds)
                }
                // A pair waits for the app, new from this scan or left over by a pass that could not finish: said
                // here, because the list of tracks may be the same as before and tells nobody.
                if (durable) {
                    val waiting = try {
                        identities.superseded().isNotEmpty()
                    } catch (_: java.io.IOException) {
                        false
                    }
                    if (waiting) supersededSeen.value += 1
                }
                // Only now that the registry holds this scan's rows and has listed the ones it did not hold: recorded
                // before, a scan that then failed would leave the next one believing ids it never checked. Not while a
                // volume with songs on it is away either: those rows are checked by a scan that can see them. A
                // version that cannot be kept is checked again. And not before what is kept beside the registry is on
                // storage too: after a restart the evidence of the songs that lost their numbers in this scan is taken
                // up only by a scan that judges those numbers again.
                val saved = durable && whole && granted && identities.evidenceSaved()
                if (version != null && recordsProviderVersion(rowIds, saved, ::storageMayBeMissing)) {
                    runCatching { providerVersionFile.atomicReplaceText(version) }
                }
                // Only a complete scan may tell the cover overrides which songs are gone: one that is not durable dates
                // a missing song at most, and it is undated again by the next scan that holds it.
                coverOverrides.apply(withAlbumArtVersions(resolved))
            }
        }
    }

    /** The row ids of every song, in order, for [readWhole]; null when MediaStore cannot be asked. */
    private fun musicRowIds(): LongArray? = context.contentResolver.query(
        MediaStore.Audio.Media.EXTERNAL_CONTENT_URI,
        arrayOf(MediaStore.Audio.Media._ID),
        MUSIC_SELECTION,
        null,
        null,
    )?.use { cursor ->
        val ids = LongArray(cursor.count)
        var count = 0
        while (count < ids.size && cursor.moveToNext()) ids[count++] = cursor.getLong(0)
        ids.copyOf(count).apply { sort() }
    }

    private fun queryRawTracks(): List<TrackDescriptor>? {
        val tracks = mutableListOf<TrackDescriptor>()
        // GENRE joined into the audio table only since API 30.
        val genreSupported = android.os.Build.VERSION.SDK_INT >= android.os.Build.VERSION_CODES.R
        val projection = buildList {
            add(MediaStore.Audio.Media._ID)
            add(MediaStore.Audio.Media.TITLE)
            add(MediaStore.Audio.Media.ARTIST)
            add(MediaStore.Audio.Media.ALBUM)
            add(MediaStore.Audio.Media.ALBUM_ID)
            add(MediaStore.Audio.Media.DURATION)
            add(MediaStore.Audio.Media.DATE_ADDED)
            add(MediaStore.Audio.Media.DATE_MODIFIED)
            add(MediaStore.Audio.Media.SIZE)
            add(MediaStore.Audio.Media.DISPLAY_NAME)
            add(MediaStore.Audio.Media.YEAR)
            add(MediaStore.Audio.Media.TRACK)
            if (android.os.Build.VERSION.SDK_INT >= android.os.Build.VERSION_CODES.R) {
                add(MediaStore.Audio.Media.GENERATION_MODIFIED)
            }
            if (android.os.Build.VERSION.SDK_INT >= android.os.Build.VERSION_CODES.Q) {
                add(MediaStore.Audio.Media.RELATIVE_PATH)
                add(MediaStore.Audio.Media.VOLUME_NAME)
            } else {
                @Suppress("DEPRECATION")
                add(MediaStore.Audio.Media.DATA)
            }
            if (genreSupported) add(MediaStore.Audio.Media.GENRE)
            if (albumArtistColumn()) add(ALBUM_ARTIST)
        }.toTypedArray()
        val cursor = context.contentResolver.query(
            MediaStore.Audio.Media.EXTERNAL_CONTENT_URI,
            projection,
            MUSIC_SELECTION,
            null,
            "${MediaStore.Audio.Media.TITLE} COLLATE NOCASE ASC",
        ) ?: return null
        cursor.use { cursor ->
            val idColumn = cursor.getColumnIndexOrThrow(MediaStore.Audio.Media._ID)
            val titleColumn = cursor.getColumnIndexOrThrow(MediaStore.Audio.Media.TITLE)
            val artistColumn = cursor.getColumnIndexOrThrow(MediaStore.Audio.Media.ARTIST)
            val albumColumn = cursor.getColumnIndexOrThrow(MediaStore.Audio.Media.ALBUM)
            val albumIdColumn = cursor.getColumnIndexOrThrow(MediaStore.Audio.Media.ALBUM_ID)
            val durationColumn = cursor.getColumnIndexOrThrow(MediaStore.Audio.Media.DURATION)
            val addedColumn = cursor.getColumnIndexOrThrow(MediaStore.Audio.Media.DATE_ADDED)
            val modifiedColumn = cursor.getColumnIndexOrThrow(MediaStore.Audio.Media.DATE_MODIFIED)
            val sizeColumn = cursor.getColumnIndexOrThrow(MediaStore.Audio.Media.SIZE)
            val nameColumn = cursor.getColumnIndex(MediaStore.Audio.Media.DISPLAY_NAME)
            val yearColumn = cursor.getColumnIndexOrThrow(MediaStore.Audio.Media.YEAR)
            val trackColumn = cursor.getColumnIndex(MediaStore.Audio.Media.TRACK)
            val generationColumn = if (android.os.Build.VERSION.SDK_INT >= android.os.Build.VERSION_CODES.R) {
                cursor.getColumnIndex(MediaStore.Audio.Media.GENERATION_MODIFIED)
            } else {
                -1
            }
            val folderColumn = if (android.os.Build.VERSION.SDK_INT >= android.os.Build.VERSION_CODES.Q) {
                cursor.getColumnIndex(MediaStore.Audio.Media.RELATIVE_PATH)
            } else {
                @Suppress("DEPRECATION")
                cursor.getColumnIndex(MediaStore.Audio.Media.DATA)
            }
            // Before Android 10 the volume is read off the same DATA path the folder comes from.
            val volumeColumn = if (android.os.Build.VERSION.SDK_INT >= android.os.Build.VERSION_CODES.Q) {
                cursor.getColumnIndex(MediaStore.Audio.Media.VOLUME_NAME)
            } else {
                -1
            }
            val genreColumn = if (genreSupported) cursor.getColumnIndex(MediaStore.Audio.Media.GENRE) else -1
            val albumArtistIndex = cursor.getColumnIndex(ALBUM_ARTIST)
            // Every row reads its artist, album, genre, folder and volume as a new String; an album's
            // songs then hold as many equal copies. One instance per value: ~650 KB per 1,000 songs.
            val pool = HashMap<String, String>()
            fun String?.shared(): String? = this?.let { pool.getOrPut(it) { it } }
            // Older providers may return album art for the song endpoint. Keep the song id in
            // its locator on every API so a missing thumbnail can still try that file's tags.
            while (cursor.moveToNext()) {
                val id = cursor.getLong(idColumn)
                val albumId = cursor.getLong(albumIdColumn)
                val position = if (trackColumn >= 0 && !cursor.isNull(trackColumn)) {
                    TrackNumbers.fromMediaStore(cursor.getInt(trackColumn))
                } else {
                    TrackPosition()
                }
                // A compact descriptor: its URI, cover locator and revision are formed from these numbers when read.
                tracks += MediaStoreTrackDescriptor.fromMediaStore(
                    sourceId = id,
                    albumId = albumId,
                    title = cursor.getString(titleColumn).knownTagOrNull(),
                    artist = cursor.getString(artistColumn).knownTagOrNull().shared(),
                    album = cursor.getString(albumColumn).knownTagOrNull().shared(),
                    genre = if (genreColumn >= 0) cursor.getString(genreColumn).knownTagOrNull().shared() else null,
                    albumArtist = if (albumArtistIndex >= 0) cursor.getString(albumArtistIndex).knownTagOrNull().shared() else null,
                    durationMs = cursor.getLong(durationColumn).takeIf { it > 0 },
                    // The song's own cover (the descriptor's artworkUri); its album's, which grouping compares, is the fallback.
                    albumArtworkUri = albumId.takeIf { it > 0 }?.let(MediaStoreArtwork::albumCover).shared(),
                    // MediaStore stores DATE_ADDED in epoch seconds.
                    addedAtMs = cursor.getLong(addedColumn).takeIf { it > 0 }?.times(1000),
                    folderPath = mediaStoreFolderPath(
                        cursor.getString(folderColumn),
                        relativePath = android.os.Build.VERSION.SDK_INT >= android.os.Build.VERSION_CODES.Q,
                    ).shared(),
                    storageVolume = mediaStoreStorageVolume(
                        volumeName = if (volumeColumn >= 0) cursor.getString(volumeColumn) else null,
                        dataPath = if (volumeColumn < 0) cursor.getString(folderColumn) else null,
                    ).shared(),
                    year = cursor.getInt(yearColumn).takeIf { it > 0 },
                    sizeBytes = cursor.getLong(sizeColumn).takeIf { it > 0 },
                    fileName = if (nameColumn >= 0) cursor.getString(nameColumn).knownOrNull() else null,
                    trackNumber = position.trackNumber,
                    discNumber = position.discNumber,
                    revisionSize = cursor.getLong(sizeColumn).takeIf { it >= 0 },
                    revisionModified = cursor.getLong(modifiedColumn).takeIf { it > 0 },
                    revisionGeneration = if (generationColumn >= 0) {
                        cursor.getLong(generationColumn).takeIf { it > 0 }
                    } else {
                        null
                    },
                )
            }
        }
        return tracks
    }

    override val recordsCovers: Boolean get() = true

    override suspend fun coverSaved(trackIds: Collection<TrackId>, cover: CoverEdit): Boolean =
        withContext(Dispatchers.IO) {
            // A cover that cannot be kept costs only the song's own cover: it shows its album's.
            // A failed write left the index as it was, so nothing a scan shows changed.
            runCatching {
                // MediaProvider (Android 11+) regenerates the album's art from the changed file, so
                // the album's other songs are pinned to their own pictures first: read once each,
                // here only, and never when the save covered the whole album.
                val siblings = if (cover == CoverEdit.Keep) emptyList() else albumSiblings(trackIds, albumRows())
                coverOverrides.record(trackIds, cover, siblings, ::readOwnCover)
            }.getOrDefault(false)
        }

    /** (id, album id) of every song, for [albumSiblings]; none when MediaStore cannot be asked. */
    private fun albumRows(): List<Pair<TrackId, Long>> = runCatching {
        context.contentResolver.query(
            MediaStore.Audio.Media.EXTERNAL_CONTENT_URI,
            arrayOf(MediaStore.Audio.Media._ID, MediaStore.Audio.Media.ALBUM_ID),
            MUSIC_SELECTION,
            null,
            null,
        )?.use { cursor ->
            val idColumn = cursor.getColumnIndexOrThrow(MediaStore.Audio.Media._ID)
            val albumColumn = cursor.getColumnIndexOrThrow(MediaStore.Audio.Media.ALBUM_ID)
            buildList(cursor.count) {
                while (cursor.moveToNext()) add(identities.logicalId(cursor.getLong(idColumn).toString()) to cursor.getLong(albumColumn))
            }
        }
    }.getOrNull().orEmpty()

    /** The picture song [id]'s own file holds, for pinning it; null when none or unreadable. */
    private fun readOwnCover(id: TrackId): CoverPicture? = try {
        val uri = ContentUris.withAppendedId(MediaStore.Audio.Media.EXTERNAL_CONTENT_URI, identities.sourceId(id).toLong())
        context.contentResolver.openFileDescriptor(uri, "r")?.use {
            // Not closed: closing a stream over this descriptor closes the descriptor itself.
            TagCodecs.readCover(ChannelSource(FileInputStream(it.fileDescriptor).channel))
        }
    } catch (cancelled: CancellationException) {
        throw cancelled
    } catch (_: Throwable) {
        // A sibling that cannot be read keeps its album's art, as before this save.
        null
    }

    override suspend fun coverKept(saved: Collection<TrackDescriptor>): Unit =
        withContext(Dispatchers.IO) {
            // Not trusting an entry costs one read of its file at the next scan, nothing more.
            runCatching { coverOverrides.kept(saved) }
        }

    /** The cover [track]'s file holds now, for re-checking its override after the file changed. */
    private fun readEmbeddedCover(track: TrackDescriptor): FileCover = try {
        val uri = track.audioUri?.takeIf(String::isNotBlank)?.let(Uri::parse)
        val descriptor = uri?.let { context.contentResolver.openFileDescriptor(it, "r") }
        descriptor?.use {
            // Not closed: closing a stream over this descriptor closes the descriptor itself, which
            // is the ParcelFileDescriptor's job.
            val snapshot = TagCodecs.read(ChannelSource(FileInputStream(it.fileDescriptor).channel))
            if (snapshot == null) FileCover.Unrecognised else FileCover.Read(snapshot.cover?.crc32)
        } ?: FileCover.Unreadable
    } catch (cancelled: CancellationException) {
        throw cancelled
    } catch (_: Throwable) {
        // A file another app wrote (a huge picture, a pathologically nested tag) must not fail the
        // scan: its override is kept and checked again next time.
        FileCover.Unreadable
    }

    override suspend fun hide(trackId: TrackId): Unit = withContext(Dispatchers.IO) {
        visibilityMutex.withLock {
            val hidden = readHiddenIds().toMutableSet()
            if (hidden.add(trackId.value)) writeHiddenIds(hidden)
        }
    }

    override suspend fun hide(trackIds: Collection<TrackId>): Unit = withContext(Dispatchers.IO) {
        visibilityMutex.withLock {
            val hidden = readHiddenIds().toMutableSet()
            if (hidden.addAll(trackIds.map(TrackId::value))) writeHiddenIds(hidden)
        }
    }

    override suspend fun unhide(trackId: TrackId): Unit = withContext(Dispatchers.IO) {
        visibilityMutex.withLock {
            val hidden = readHiddenIds().toMutableSet()
            if (hidden.remove(trackId.value)) writeHiddenIds(hidden)
        }
    }

    override suspend fun unhide(trackIds: Collection<TrackId>): Unit = withContext(Dispatchers.IO) {
        visibilityMutex.withLock {
            val hidden = readHiddenIds().toMutableSet()
            if (hidden.removeAll(trackIds.map(TrackId::value).toSet())) writeHiddenIds(hidden)
        }
    }

    override suspend fun hiddenTracks(): List<TrackDescriptor> = withContext(Dispatchers.IO) {
        val hidden = visibilityMutex.withLock { readHiddenIds() }
        if (hidden.isEmpty()) emptyList()
        else queryTracks().tracks.filter { it.id.value in hidden }
    }

    override suspend fun filePaths(ids: List<TrackId>): Map<TrackId, String> =
        withContext(Dispatchers.IO) {
            if (ids.isEmpty()) return@withContext emptyMap()
            val wanted = ids.toHashSet()
            val paths = LinkedHashMap<TrackId, String>(ids.size)
            runCatching {
                context.contentResolver.query(
                    MediaStore.Audio.Media.EXTERNAL_CONTENT_URI,
                    arrayOf(
                        MediaStore.Audio.Media._ID,
                        @Suppress("DEPRECATION") MediaStore.Audio.Media.DATA,
                    ),
                    null,
                    null,
                    null,
                )?.use { cursor ->
                    val idColumn = cursor.getColumnIndexOrThrow(MediaStore.Audio.Media._ID)
                    val dataColumn = cursor.getColumnIndex(
                        @Suppress("DEPRECATION") MediaStore.Audio.Media.DATA,
                    )
                    if (dataColumn < 0) return@use
                    while (cursor.moveToNext()) {
                        val id = identities.logicalId(cursor.getLong(idColumn).toString())
                        if (id !in wanted) continue
                        cursor.getString(dataColumn)
                            ?.takeIf { it.isNotBlank() }
                            ?.let { paths[id] = it }
                    }
                }
            }
            paths
        }

    override suspend fun hiddenTrackIds(): Set<TrackId> = withContext(Dispatchers.IO) {
        visibilityMutex.withLock { readHiddenIds().mapTo(linkedSetOf(), ::TrackId) }
    }

    override suspend fun hasHiddenTracks(): Boolean = withContext(Dispatchers.IO) {
        val hidden = visibilityMutex.withLock { readHiddenIds() }
        if (hidden.isEmpty()) return@withContext false
        // The ids of hidden files that were deleted since stay on record (a card that is out brings its songs
        // back under them), and the page that lists hidden tracks shows none of them. Only what is certain
        // counts: with storage away, or a provider that cannot be asked, the answer stays "there are".
        if (storageMayBeMissing()) return@withContext true
        val present = try {
            audioRowIds()?.mapTo(HashSet()) { identities.logicalId(it.value) }
        } catch (_: java.io.IOException) {
            null
        } ?: return@withContext true
        anyStillOnDevice(hidden.map(::TrackId), present)
    }

    override suspend fun unhideAll(): Unit = withContext(Dispatchers.IO) {
        visibilityMutex.withLock { writeHiddenIds(emptySet()) }
    }

    override suspend fun replaceHidden(trackIds: Set<TrackId>): Unit = withContext(Dispatchers.IO) {
        visibilityMutex.withLock {
            writeHiddenIds(trackIds.mapTo(linkedSetOf(), TrackId::value))
        }
    }

    override suspend fun sources(): List<LibrarySource> = withContext(Dispatchers.IO) {
        val excluded = visibilityMutex.withLock { readExcludedSourceIds() }
        queryTracks().tracks
            .groupBy { track -> sourceId(track.folderPath) }
            .map { (id, sourceTracks) ->
                LibrarySource(
                    id = id,
                    name = sourceTracks.firstOrNull()?.folderPath,
                    trackCount = sourceTracks.size,
                    enabled = id !in excluded,
                )
            }
            .sortedWith(
                compareByDescending<LibrarySource> { it.enabled }
                    .thenBy { it.name.orEmpty().lowercase() },
            )
    }

    override suspend fun storageVolumeNames(): Map<String, String> = withContext(Dispatchers.IO) {
        try {
            val storage = context.getSystemService(StorageManager::class.java) ?: return@withContext emptyMap()
            storage.storageVolumes.mapNotNull { volume ->
                val id = when {
                    volume.isPrimary -> FolderTree.PRIMARY_VOLUME
                    android.os.Build.VERSION.SDK_INT >= android.os.Build.VERSION_CODES.R -> volume.mediaStoreVolumeName
                    // MediaStore names a card by its lowercase id before Android 11 too.
                    else -> volume.uuid?.lowercase()
                } ?: return@mapNotNull null
                val description = volume.getDescription(context)?.takeIf(String::isNotBlank) ?: return@mapNotNull null
                id to description
            }.toMap()
        } catch (cancelled: CancellationException) {
            throw cancelled
        } catch (failure: Exception) {
            println("Library: could not read the storage volumes' names: $failure")
            emptyMap()
        }
    }

    override suspend fun setSourceEnabled(sourceId: String, enabled: Boolean): Unit =
        withContext(Dispatchers.IO) {
            visibilityMutex.withLock {
                val excluded = readExcludedSourceIds().toMutableSet()
                val changed = if (enabled) excluded.remove(sourceId) else excluded.add(sourceId)
                if (changed) writeExcludedSourceIds(excluded)
            }
        }

    private fun readHiddenIds(): Set<String> =
        if (hiddenFile.exists()) hiddenFile.readLines().filter(String::isNotBlank).toSet()
        else emptySet()

    /**
     * The hidden ids for the scan just made. A hidden song whose file MediaStore only numbered anew is hidden under
     * its new id from here on, in one write that takes the old one out: done again it changes nothing, also when the
     * listener has shown the song again since. A set that cannot be saved holds for this scan, and the app leaves
     * the pair alone until a later one saves it.
     */
    private suspend fun hiddenIdsAfterScan(): Set<String> = visibilityMutex.withLock {
        val hidden = readHiddenIds()
        if (hidden.isEmpty()) return@withLock hidden
        val pairs = try {
            identities.superseded()
        } catch (_: java.io.IOException) {
            return@withLock hidden
        }
        val now = hiddenUnderNewIds(hidden, pairs)
        if (now != hidden) {
            try {
                writeHiddenIds(now)
            } catch (_: java.io.IOException) {
                // Tried again by the next scan.
            }
        }
        now
    }

    private fun writeHiddenIds(ids: Set<String>) {
        hiddenFile.atomicReplaceText(ids.sorted().joinToString("\n"))
    }

    private fun readExcludedSourceIds(): Set<String> =
        if (excludedSourcesFile.exists()) {
            excludedSourcesFile.readLines().filter(String::isNotBlank).toSet()
        } else {
            emptySet()
        }

    private fun writeExcludedSourceIds(ids: Set<String>) {
        excludedSourcesFile.atomicReplaceText(ids.sorted().joinToString("\n"))
    }

    private fun sourceId(folderPath: String?): String = SOURCE_PREFIX + folderPath.orEmpty()

    /** MediaStore reports missing tags as the literal string "<unknown>". */
    private fun String?.knownOrNull(): String? =
        this?.takeIf { it.isNotBlank() && it != MediaStore.UNKNOWN_STRING }

    /**
     * As [knownOrNull], plus mojibake repair.
     *
     * MediaStore's title/artist/album/genre columns are UTF-8 bytes read back
     * as if they were Latin-1 whenever the underlying tag reader on the
     * device made that mistake, so "üß" comes back as "Ã¼ÃŸ". File names are
     * deliberately left to [knownOrNull] alone: they are not tag text, and
     * "repairing" one could point at the wrong file.
     */
    private fun String?.knownTagOrNull(): String? = knownOrNull()?.let(TextRepair::repair)

    private companion object {
        /**
         * Music only (audit 07 #5): IS_MUSIC, and none of the system's podcast / audiobook / recording flags where the
         * platform has them (IS_PODCAST always, IS_AUDIOBOOK from API 29, IS_RECORDING from API 31). A NULL flag is
         * "not marked".
         */
        val MUSIC_SELECTION: String = buildString {
            append("${MediaStore.Audio.Media.IS_MUSIC} != 0")
            append(" AND (${MediaStore.Audio.Media.IS_PODCAST} IS NULL OR ${MediaStore.Audio.Media.IS_PODCAST} = 0)")
            if (android.os.Build.VERSION.SDK_INT >= android.os.Build.VERSION_CODES.Q) {
                append(" AND (${MediaStore.Audio.Media.IS_AUDIOBOOK} IS NULL OR ${MediaStore.Audio.Media.IS_AUDIOBOOK} = 0)")
            }
            if (android.os.Build.VERSION.SDK_INT >= android.os.Build.VERSION_CODES.S) {
                append(" AND (${MediaStore.Audio.Media.IS_RECORDING} IS NULL OR ${MediaStore.Audio.Media.IS_RECORDING} = 0)")
            }
        }

        /** MediaStore.Audio.AudioColumns.ALBUM_ARTIST, whose constant is hidden below API 30. */
        const val ALBUM_ARTIST = "album_artist"
        const val HIDDEN_FILE_NAME = "hidden_tracks.txt"
        const val EXCLUDED_SOURCES_FILE_NAME = "excluded_music_sources.txt"
        const val SOURCE_PREFIX = "folder:"
        const val TRACK_COVERS_DIRECTORY = "track-covers"

        /** How long a Refresh waits for the media scanner: 3,000 new songs took 6-22 s on emulators. */
        const val INDEXING_WAIT_MS = 120_000L
    }
}

/** Positional reads over a `ParcelFileDescriptor`'s channel, for the tag codecs. */
private class ChannelSource(private val channel: FileChannel) : RandomAccessSource {
    override val length: Long = channel.size()

    override fun read(offset: Long, count: Int): ByteArray? {
        if (offset < 0 || count < 0 || offset + count > length) return null
        val buffer = ByteBuffer.allocate(count)
        var position = offset
        while (buffer.hasRemaining()) {
            val read = channel.read(buffer, position)
            if (read < 0) return null
            position += read
        }
        return buffer.array()
    }
}

/** The songs one scan read; [whole] is false where songs that are there may be missing from [tracks]. */
internal class RowsRead(val tracks: List<TrackDescriptor>, val whole: Boolean)

/**
 * Reads every song's row with [rows], and again where one was passed over. Null when [rows] could not be read.
 *
 * MediaStore hands a long list over in parts, and each further part is asked for by its place in the list as it is
 * then. With songs added in between (the system still indexing a large copy) places move: some rows come twice, and
 * as many others, songs that were there all along, never come, with no error. Taken for a complete scan, such a read
 * put those songs out of the library and the queue and had their analysis deleted.
 *
 * What shows it is a row whose id [ids] (ascending) gives both before and after the read. A song added or deleted
 * meanwhile is no such row: the next scan shows it, as ever, so that a scan during a long copy still ends.
 *
 * A song one read passed over is taken from the reads before it, so that a long copy, which disturbs every one, does
 * not put it off the screen either. With songs deleted in between, the list is shorter than the count it began with
 * and the cursor throws: that is a disturbed read as well, and only the last one's error is the scan's.
 */
internal fun readWhole(
    ids: () -> LongArray?,
    rows: () -> List<TrackDescriptor>?,
    attempts: Int = MAX_ROW_READS,
): RowsRead? {
    var before = ids()
    var kept: List<TrackDescriptor>? = null
    var left = attempts
    while (true) {
        left--
        val read = try {
            rows() ?: return null
        } catch (disturbed: IllegalStateException) {
            if (left <= 0 && kept == null) throw disturbed
            null
        }
        val after = ids()
        val tracks = when {
            read == null -> kept
            kept == null || after == null -> read
            else -> withPassedOver(read, kept, after)
        }
        val whole = tracks != null && before != null && after != null && holdsAll(tracks, before, after)
        // Ids that could not be asked for prove nothing, and reading again would not change that.
        if (tracks != null && (whole || before == null || after == null || left <= 0)) return RowsRead(tracks, whole)
        kept = tracks
        before = after
    }
}

/** [read] and the songs only [earlier] holds that are still there ([after]), by title as MediaStore gives them. */
private fun withPassedOver(read: List<TrackDescriptor>, earlier: List<TrackDescriptor>, after: LongArray): List<TrackDescriptor> {
    val held = read.idsAscending()
    val missed = earlier.filter { track ->
        val id = track.id.value.toLong()
        held.binarySearch(id) < 0 && after.binarySearch(id) >= 0
    }
    return if (missed.isEmpty()) read else (read + missed).sortedBy { it.title.orEmpty().lowercase() }
}

private fun List<TrackDescriptor>.idsAscending(): LongArray = LongArray(size) { this[it].id.value.toLong() }.apply { sort() }

/** Whether [tracks] hold every id that is in both [before] and [after]. */
private fun holdsAll(tracks: List<TrackDescriptor>, before: LongArray, after: LongArray): Boolean {
    val read = tracks.idsAscending()
    return before.all { read.binarySearch(it) >= 0 || after.binarySearch(it) < 0 }
}

private const val MAX_ROW_READS = 3

/** The permission that lets an app read audio other apps made: its own from Android 13, all shared storage before. */
internal fun audioReadPermission(sdk: Int): String =
    if (sdk >= 33) "android.permission.READ_MEDIA_AUDIO" else "android.permission.READ_EXTERNAL_STORAGE"

/**
 * Converts Android's ambiguous provider outcomes into an explicitly incomplete snapshot: no answer, a refused query,
 * and an answer given without music access, whose rows are the app's own files alone. Those rows are still shown.
 * A successfully returned empty list remains complete and can prove that the library is empty.
 */
internal fun mediaStoreLibraryScan(
    /** Whether the app may read all audio; asked before [query], whose rows a grant given meanwhile does not add to. */
    granted: Boolean = true,
    /** Asked after [query]: false when its rows go by ids the identity registry could not put on storage. */
    durable: () -> Boolean = { true },
    query: () -> List<TrackDescriptor>?,
): LibraryScan = try {
    val tracks = query()
    if (tracks == null) LibraryScan(tracks = emptyList(), complete = false, answered = false)
    else LibraryScan(tracks = tracks, complete = granted && durable(), audioAccess = granted)
} catch (_: SecurityException) {
    LibraryScan(tracks = emptyList(), complete = false, answered = false)
}

/**
 * The identity tags [read] finds in [source]; null, as for a file that could not be opened, when memory ran out on
 * a tag of ordinary size.
 *
 * The registry records a file whose read ends in an Error as read, with no tags: a tag too large for the heap fails
 * the same way at every launch. But the heap can also be full of something else (the analysis, on a 48 MB heap)
 * while a file with ordinary tags is read, and recorded like that the song could not be relocated by its
 * MusicBrainz id again until its file changed. What tells the two apart is how much of the file the reader had asked
 * for when memory ran out: it reads a tag whole, pictures included, and never more than its own bound of 8 MiB.
 * Under [ORDINARY_TAG_BYTES] the tag was not what filled the heap, and the file is left to be read again; reading
 * it again costs no more than that much.
 */
internal fun identityTagsOf(
    source: RandomAccessSource,
    read: (RandomAccessSource) -> TrackIdentityTags? = ::readTrackIdentityTags,
): TrackIdentityTags? {
    var asked = 0L
    val counted = object : RandomAccessSource {
        override val length: Long get() = source.length
        override fun read(offset: Long, count: Int): ByteArray? {
            // What the source refuses outright (a range past the end of the file) it never allocates.
            if (count > 0 && offset >= 0 && count <= length - offset) asked += count
            return source.read(offset, count)
        }
    }
    return try {
        read(counted)
    } catch (failure: OutOfMemoryError) {
        if (asked >= ORDINARY_TAG_BYTES) throw failure
        null
    }
}

/**
 * A tag's text and one cover as LatentJam itself embeds them fit in this twice over: its covers are at most 1,000
 * pixels on the long edge, and a picture kept as it was is at most 500 KiB (TAG_COVER_PNG_KEEP_BYTES in the app).
 */
private const val ORDINARY_TAG_BYTES = 1024L * 1024

/**
 * [hidden] with each track of [pairs] whose very file has another id now ([SupersededTrack.sameFile]) under that id.
 * A copy is another file, and is not hidden for its original.
 */
internal fun hiddenUnderNewIds(hidden: Set<String>, pairs: List<SupersededTrack>): Set<String> {
    val renumbered = pairs.filter { it.sameFile && it.gone.value in hidden }
    if (renumbered.isEmpty()) return hidden
    return hidden - renumbered.mapTo(HashSet()) { it.gone.value } + renumbered.map { it.successor.value }
}

/**
 * Whether a scan may record MediaStore's version as the one the registry was saved under; see [RowIds]. Only a scan
 * under a new database has one to record, and [storageMayBeMissing] is asked for no other.
 */
internal fun recordsProviderVersion(rowIds: RowIds, durable: Boolean, storageMayBeMissing: () -> Boolean): Boolean =
    durable && rowIds == RowIds.NEW_DATABASE && !storageMayBeMissing()

/** A storage volume the system lists: its name as tracks carry it (null when it has none) and its state. */
internal class VolumeState(val id: String?, val state: String?) {
    val mounted: Boolean
        get() = state == android.os.Environment.MEDIA_MOUNTED || state == android.os.Environment.MEDIA_MOUNTED_READ_ONLY
}

/**
 * Whether storage that holds songs of the library is not readable now: a volume the system lists that is not
 * mounted (taken out, being checked after it came back, ejected or unreadable) and that [known], the volumes the
 * identity registry has songs on, names. A state the system did not give counts as not mounted.
 *
 * Only such a volume can make a scan miss songs. Counting every one made each scan incomplete for a week after any
 * card or USB stick was taken out, and for good with a card the phone cannot read, whether or not music was ever on
 * it: nothing deleted left the library's stores, and a playlist file opened from another app was never offered.
 *
 * A volume with no name (a card whose file system cannot be read) may be any volume of [known] that is not mounted
 * now. A null [known] (the registry could not be read) vouches for nothing: every volume that is away counts.
 */
internal fun storageMayBeMissing(volumes: List<VolumeState>, known: Set<String>?): Boolean {
    val away = volumes.filterNot { it.mounted }
    if (away.isEmpty()) return false
    if (known == null) return true
    val here = volumes.filter { it.mounted }.mapNotNullTo(HashSet()) { it.id }
    val unaccounted = known.any { it !in here }
    return away.any { volume -> if (volume.id == null) unaccounted else volume.id in known }
}

/**
 * Those of [known], the volumes the identity registry has songs on, that the system does not list among [volumes]: a
 * card that is out, before Android 11 from the moment it is taken out and later once it was out for a week. What is
 * on a listed volume is told by its state ([storageMayBeMissing]): mounted, a file that is not found there is gone.
 */
internal fun unlistedVolumes(volumes: List<VolumeState>, known: Set<String>): Set<String> =
    known - volumes.mapNotNullTo(HashSet()) { it.id }

/** Pure MediaStore path projection, shared with host regressions for removable-volume paths. */
internal fun mediaStoreFolderPath(rawPath: String?, relativePath: Boolean): String? {
    val normalized = rawPath?.replace('\\', '/')?.trimEnd('/').orEmpty()
    if (normalized.isBlank()) return null
    if (relativePath) return normalized

    val parent = normalized.substringBeforeLast('/', "")
    // A file at the root of a volume is in no folder at all: without this the generic cases below
    // turned the mount path into one, and such a file was listed under a folder named "sdcard", or
    // "0" for /storage/emulated/0.
    if (parent.isBlank() || isVolumeRoot(parent)) return null
    // The device's own storage as each user sees it: /storage/emulated/<user>. Read as user 0's alone, a second
    // user, a work profile or a "second space" got its user number as the top folder of every track.
    val ownStorage = EMULATED_USER_ROOT.find(parent)
    val relative = when {
        ownStorage != null -> parent.substring(ownStorage.value.length)
        parent.startsWith("/sdcard/") -> parent.removePrefix("/sdcard/")
        parent.startsWith("/storage/") -> {
            // `/storage/<volume-id>/…`: remove both the mount root and opaque volume segment.
            parent.removePrefix("/storage/").substringAfter('/', missingDelimiterValue = "")
        }
        else -> parent
    }
    return relative.trim('/').takeIf(String::isNotBlank)
}

/**
 * The storage volume a MediaStore row is on, as [TrackDescriptor.storageVolume] names it: the
 * row's VOLUME_NAME from Android 10 on, else the volume the legacy DATA path is mounted from. A path
 * nothing can be read from is taken to be on the device's own storage, where nearly all music is.
 */
internal fun mediaStoreStorageVolume(volumeName: String?, dataPath: String?): String =
    volumeName?.trim()?.takeIf(String::isNotEmpty)?.lowercase()
        ?: FolderTree.locate(
            volume = null,
            folderPath = dataPath?.replace('\\', '/')?.substringBeforeLast('/', missingDelimiterValue = ""),
        ).volume
        ?: FolderTree.PRIMARY_VOLUME

/**
 * True for a path that is a storage volume's own mount root rather than a folder inside it:
 * `/storage/<volume>` (removable media, and `/storage/emulated/0`), plus the legacy `/sdcard` and
 * `/mnt/sdcard` aliases that older `DATA` values hold.
 */
private fun isVolumeRoot(parent: String): Boolean = when {
    parent == "/sdcard" || parent == "/mnt/sdcard" || EMULATED_USER_ROOT.matches("$parent/") -> true
    parent.startsWith("/storage/") -> !parent.removePrefix("/storage/").contains('/')
    else -> false
}

/** `/storage/emulated/<user>/`, the start of a path on the device's own storage. */
private val EMULATED_USER_ROOT = Regex("^/storage/emulated/\\d+/")

/** Versioned and delimiter-safe because every component is a nullable decimal integer. */
internal fun androidMediaSourceRevision(
    sizeBytes: Long?,
    modifiedAtSeconds: Long?,
    generationModified: Long?,
): String = "android-mediastore-v1:" +
    listOf(sizeBytes, modifiedAtSeconds, generationModified).joinToString(":") { it?.toString() ?: "-" }

/** Whole-file rewrite; playlists are few and short. */
internal class FilePlaylistStore(private val context: Context) : PlaylistStore {

    private val file get() = java.io.File(context.filesDir, FILE_NAME)

    override suspend fun read(): List<String> = withContext(Dispatchers.IO) {
        if (!file.exists()) emptyList() else file.readLines()
    }

    override suspend fun write(lines: List<String>): Unit = withContext(Dispatchers.IO) {
        file.atomicReplaceText(lines.joinToString("\n"))
    }

    private companion object {
        const val FILE_NAME = "playlists.txt"
    }
}

public actual fun musicLibraryModule(): Module = module {
    single<MusicLibrary> { MediaStoreMusicLibrary(context = get()) }
    single<PlaylistStore> { FilePlaylistStore(context = get()) }
    single<Playlists> { DefaultPlaylists(store = get()) }
}

public actual fun nowMillis(): Long = System.currentTimeMillis()
