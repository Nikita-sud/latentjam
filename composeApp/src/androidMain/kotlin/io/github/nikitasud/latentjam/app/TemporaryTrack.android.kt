/*
 * Copyright (c) 2026 LatentJam Project
 * SPDX-License-Identifier: Apache-2.0
 */
package io.github.nikitasud.latentjam.app

import android.content.Context
import android.media.MediaMetadataRetriever
import android.net.Uri
import android.os.Build
import android.os.Bundle
import android.os.CancellationSignal
import android.provider.MediaStore
import android.provider.OpenableColumns
import android.webkit.MimeTypeMap
import io.github.nikitasud.latentjam.library.tags.GenreTags
import io.github.nikitasud.latentjam.library.tags.TagCodecs
import io.github.nikitasud.latentjam.smart.TrackDescriptor
import io.github.nikitasud.latentjam.smart.TrackId
import kotlinx.coroutines.CancellationException
import kotlinx.coroutines.CompletableDeferred
import kotlinx.coroutines.ExperimentalCoroutinesApi
import kotlinx.coroutines.CoroutineScope
import kotlinx.coroutines.CoroutineStart
import kotlinx.coroutines.Deferred
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.Job
import kotlinx.coroutines.async
import kotlinx.coroutines.coroutineScope
import kotlinx.coroutines.currentCoroutineContext
import kotlinx.coroutines.delay
import kotlinx.coroutines.ensureActive
import kotlinx.coroutines.launch
import kotlinx.coroutines.sync.Mutex
import kotlinx.coroutines.sync.withLock
import kotlinx.coroutines.withContext
import java.io.Closeable
import java.io.File
import java.io.IOException
import java.io.RandomAccessFile
import java.util.concurrent.ConcurrentHashMap
import java.util.concurrent.atomic.AtomicBoolean
import java.util.concurrent.atomic.AtomicLong
import java.util.concurrent.atomic.AtomicReference

/** Where the copy of the last file opened from another app lives: the cache, which the system may clear. */
private fun temporaryTrackCache(context: Context) = TemporaryTrackCache(File(context.cacheDir, TEMPORARY_TRACK_FOLDER))

/**
 * One piece of work per key at a time, shared by everyone who asks for that key while it runs, in [scope] and not in
 * the asker's own: an asker that is cancelled and asks again (the screen that asked was rebuilt, the library list it
 * waited on was published anew, the app came back from the background) joins the work under way instead of starting
 * it over, and is handed what it made when it has ended meanwhile. Asking for another key cancels the work for the
 * key before it and forgets what it made, which nobody can use any more: [onDiscard] is told of a result that is
 * forgotten that way without having been used.
 */
internal class SharedWork<T : Any>(private val scope: CoroutineScope, private val onDiscard: (T) -> Unit = {}) {
    private val lock = Any()
    private var running: Pair<String, Deferred<T?>>? = null
    private var finished: Pair<String, T>? = null

    /**
     * What [work] answers for [key]; null also when the work was cancelled meanwhile while this asker lives on. What
     * an earlier run for [key] made is handed out again, without a new run, for as long as it is [stillGood] and
     * nobody has said it was used ([forget]).
     */
    suspend fun run(key: String, stillGood: (T) -> Boolean = { true }, work: suspend () -> T?): T? {
        val shared: Deferred<T?> = synchronized(lock) {
            val made = finished
            if (made != null && made.first == key && stillGood(made.second)) return made.second
            finished = null
            // A result for the same key that is no longer good is made again in its place: nothing to discard.
            if (made != null && made.first != key) onDiscard(made.second)
            val now = running
            if (now != null && now.first == key && now.second.isActive) {
                now.second
            } else {
                now?.second?.cancel()
                lateinit var mine: Deferred<T?>
                mine = scope.async(start = CoroutineStart.LAZY) {
                    work()?.also { result ->
                        // Kept only while this run is still the one wanted: a cancelled run leaves nothing to hand out.
                        synchronized(lock) { if (running?.second === mine) finished = key to result }
                    }
                }
                running = key to mine
                mine
            }
        }
        shared.start()
        return try {
            shared.await()
        } catch (cancelled: CancellationException) {
            // The asker's own cancellation goes on up; the work's (another key took its place) is just no answer.
            currentCoroutineContext().ensureActive()
            null
        }
    }

    /** Ends the work under way and forgets what was made, unless it is for [key]; with null, whatever the key. */
    fun cancelUnless(key: String?) = synchronized(lock) {
        val now = running
        if (now != null && (key == null || now.first != key)) {
            now.second.cancel()
            running = null
        }
        val made = finished
        if (made != null && (key == null || made.first != key)) {
            finished = null
            onDiscard(made.second)
        }
    }

    /** What was made has been used: the next asker for the same key gets a new run. */
    fun forget() = synchronized(lock) { finished = null }

    /** What a run made that is still waiting for its asker to come back, if anything is. */
    fun waiting(): T? = synchronized(lock) { finished?.second }
}

/**
 * Runs [work] and ends it through [stop] when it has made no progress for [limitMs] ([lastProgress] and [now] are
 * read on the same clock, every [checkMs]) or when the caller is cancelled. A sender that stops answering holds a
 * blocking read for ever: only closing what is being read, which is what [stop] does, ends it. [stop] is also called
 * once when [work] has ended by itself, where it has nothing left to do. Time the process itself was not running
 * (the system suspends an app in the background) is no silence of the sender's: when the watch finds that it was not
 * run for far longer than [checkMs], it counts from that moment on.
 *
 * Some calls cannot be ended at all: a documents provider is not told that its query was cancelled. [work] therefore
 * runs apart from the caller, who gets an [IOException] when it has not ended [graceMs] after [stop], and who, when
 * cancelled, does not wait for it. What such a call answers later goes to [onUndelivered].
 */
@OptIn(ExperimentalCoroutinesApi::class)
internal suspend fun <T> withStallWatch(
    limitMs: Long,
    checkMs: Long,
    now: () -> Long,
    lastProgress: () -> Long,
    stop: () -> Unit,
    graceMs: Long = STOPPED_WORK_GRACE_MS,
    onUndelivered: (T) -> Unit = {},
    work: suspend () -> T,
): T {
    // Awaited in place of the work's own job, which has not ended while a blocking call in it has not.
    val answer = CompletableDeferred<T>()
    // Set once the scope has returned: a caller cancelled while it ends gets nothing, though the answer was there.
    var delivered = false
    try {
        return awaitWatched(answer, limitMs, checkMs, now, lastProgress, stop, graceMs, onUndelivered, work)
            .also { delivered = true }
    } finally {
        if (!delivered) {
            // Cancelled first, so that an answer comes either before this line or to the work itself.
            answer.cancel()
            if (answer.getCompletionExceptionOrNull() == null) onUndelivered(answer.getCompleted())
        }
    }
}

private suspend fun <T> awaitWatched(
    answer: CompletableDeferred<T>,
    limitMs: Long,
    checkMs: Long,
    now: () -> Long,
    lastProgress: () -> Long,
    stop: () -> Unit,
    graceMs: Long,
    onUndelivered: (T) -> Unit,
    work: suspend () -> T,
): T = coroutineScope {
    val apart = CoroutineScope(currentCoroutineContext().minusKey(Job)).launch {
        try {
            val made = work()
            if (!answer.complete(made)) onUndelivered(made)
        } catch (failure: Throwable) {
            answer.completeExceptionally(failure)
        }
    }
    // At once: cancelled before its first step, it would never tell the work to stop.
    val watch = launch(start = CoroutineStart.UNDISPATCHED) {
        try {
            var lastCheck = now()
            var awakeSince = lastCheck
            while (true) {
                val time = now()
                if (time - lastCheck > checkMs * ASLEEP_FACTOR) awakeSince = time
                lastCheck = time
                if (time - maxOf(lastProgress(), awakeSince) > limitMs) break
                delay(checkMs)
            }
        } finally {
            stop()
        }
        delay(graceMs)
        answer.completeExceptionally(IOException("the sender does not answer"))
    }
    try {
        answer.await()
    } finally {
        watch.cancel()
        apart.cancel()
    }
}

/** How long a call that was told to stop may take to do so. */
private const val STOPPED_WORK_GRACE_MS = 2_000L

/** A check this many times later than asked for was not late: the process was not running. */
private const val ASLEEP_FACTOR = 5

private fun monotonicMs(): Long = System.nanoTime() / 1_000_000

/** A sender that hands over nothing for this long is taken for one that never will. */
private const val COPY_STALL_LIMIT_MS = 60_000L
private const val COPY_STALL_CHECK_MS = 1_000L

// Made on first use: the app's scope exists only in the running app.
private val temporaryOpens by lazy {
    SharedWork<TrackDescriptor>(
        scope = AppGraph.appScope,
        // A copy made ready for a file the listener has since replaced with another, and never played.
        onDiscard = { track ->
            AppGraph.appScope.launch(Dispatchers.IO) {
                if (track.id.value !in namedTemporaryTracks(null, AppGraph.playback.state.value)) {
                    temporaryTrackCache(AndroidAppContext.value).remove(track.id.value)
                }
            }
        },
    )
}

/** What a finished copy made is handed to an asker who comes back within this time; later the file is read again. */
private const val FINISHED_COPY_GOOD_MS = 10 * 60_000L

/**
 * Makes the file another app opened ([source], a `content://` URI whose grant still holds) a temporary track: copies
 * it into the cache, reads its tags, title, cover and length from the copy, and keeps it.
 * Null when it cannot be read, is too large ([TemporaryTrackCache.MAX_BYTES]), or is no audio the platform or the tag
 * readers recognise; nothing of it is left behind then, and the copies kept before stay. One copy of a file runs at a
 * time and is joined by whoever asks for the same file meanwhile ([SharedWork]); opening another file cancels it.
 */
internal suspend fun openTemporaryTrack(context: Context, source: String): TrackDescriptor? {
    // Only a provider's file: a bare path is readable only with storage access, and no sender may hand one over now.
    if (!isProviderFile(source)) return null
    val appContext = context.applicationContext
    // Off the main thread: whether a finished copy is still good is asked of the storage.
    return withContext(Dispatchers.IO) {
        temporaryOpens.run(
            key = source,
            // A copy the system cleared, or one let go since, is made again; so is one from long enough ago that
            // the sender may serve other bytes under the same address by now.
            stillGood = { track ->
                val keptAt = temporaryTrackCache(appContext).keptAt(track.id.value)
                keptAt != null && System.currentTimeMillis() - keptAt < FINISHED_COPY_GOOD_MS
            },
        ) { copyAsTemporaryTrack(appContext, source) }
    }
}

private suspend fun copyAsTemporaryTrack(context: Context, source: String): TrackDescriptor? = withContext(Dispatchers.IO) {
    val uri = Uri.parse(source)
    val resolver = context.contentResolver
    var displayName: String? = null
    var declaredSize: Long? = null
    var statedType: String? = null
    val cache = temporaryTrackCache(context)
    val copying = currentCoroutineContext()
    // The sender may stop answering at any point, and neither its answers, its open nor its reads can be asked to
    // give up: the watch cancels what is being asked and closes the stream, which ends a read that is waiting.
    val opening = CancellationSignal()
    val reading = AtomicReference<Closeable?>()
    val progress = AtomicLong(monotonicMs())
    val stopped = AtomicBoolean(false)
    val staged = try {
        withStallWatch(
            limitMs = COPY_STALL_LIMIT_MS,
            checkMs = COPY_STALL_CHECK_MS,
            now = ::monotonicMs,
            lastProgress = progress::get,
            stop = {
                // Said first: a sender that answers only now, after the watch has gone, is not read from either.
                stopped.set(true)
                opening.cancel()
                try { reading.get()?.close() } catch (_: Exception) { /* It is being let go either way. */ }
            },
            onUndelivered = { copy -> copy?.let(cache::drop) },
        ) {
            try {
                resolver.query(
                    uri, arrayOf(OpenableColumns.DISPLAY_NAME, OpenableColumns.SIZE), null, null, null, opening,
                )?.use { cursor ->
                    if (cursor.moveToFirst()) {
                        val nameIndex = cursor.getColumnIndex(OpenableColumns.DISPLAY_NAME)
                        val sizeIndex = cursor.getColumnIndex(OpenableColumns.SIZE)
                        if (nameIndex >= 0 && !cursor.isNull(nameIndex)) displayName = cursor.getString(nameIndex)
                        if (sizeIndex >= 0 && !cursor.isNull(sizeIndex)) declaredSize = cursor.getLong(sizeIndex).takeIf { it > 0 }
                    }
                }
            } catch (_: Exception) {
                // Some providers answer no query: the copy itself still tells the size, the tags the title. A query
                // ended by the watch is followed by an open that ends the same way.
                copying.ensureActive()
            }
            statedType = try { resolver.getType(uri) } catch (_: Exception) { null }
            progress.set(monotonicMs())
            val descriptor = resolver.openAssetFileDescriptor(uri, "r", opening)
            val stream = try {
                descriptor?.createInputStream()
            } catch (failure: Exception) {
                try { descriptor?.close() } catch (_: Exception) { /* The first failure is the one to report. */ }
                throw failure
            }
            stream?.use { input ->
                reading.set(input)
                if (stopped.get()) throw IOException("the sender answered too late")
                cache.stage(
                    input = input,
                    declaredSize = declaredSize,
                    freeBytes = { cacheFreeBytes(context.cacheDir) },
                    checkActive = {
                        copying.ensureActive()
                        if (stopped.get()) throw IOException("the sender stopped answering")
                        progress.set(monotonicMs())
                    },
                )
            }
        } ?: return@withContext null
    } catch (cancelled: CancellationException) {
        throw cancelled
    } catch (failure: Exception) {
        // A stream closed because the open was cancelled reads as a failure of the stream: it is a cancellation.
        copying.ensureActive()
        println("Open: the file could not be copied: ${failure.message ?: failure::class.simpleName}")
        return@withContext null
    }
    // Whatever ends this before the copy is kept, an Error included, takes the staged file with it.
    var kept = false
    try {
        val read = readTemporaryAudio(staged.file) ?: return@withContext null
        currentCoroutineContext().ensureActive()
        val extensionType = displayName?.substringAfterLast('.', "")?.lowercase()?.takeIf { it.isNotEmpty() }
            ?.let { MimeTypeMap.getSingleton().getMimeTypeFromExtension(it) }
        val info = read.info.copy(
            title = temporaryTrackTitle(read.info.title, displayName),
            displayName = displayName,
            mimeType = temporaryTrackMimeType(read.info.mimeType, statedType, extensionType),
        )
        val entry = cache.keep(staged, info, read.cover)
        kept = true
        withoutAddOffer(entry, libraryCopies(context))
        entry.descriptor()
    } catch (cancelled: CancellationException) {
        throw cancelled
    } catch (failure: Exception) {
        println("Open: the copied file could not be kept: ${failure.message ?: failure::class.simpleName}")
        null
    } catch (_: OutOfMemoryError) {
        println("Open: the copied file needs more memory than there is")
        null
    } finally {
        if (!kept) cache.drop(staged)
    }
}

/** The room left on the storage the cache is on; the whole of it where the platform cannot tell. */
private fun cacheFreeBytes(cacheRoot: File): Long = try {
    cacheRoot.usableSpace.takeIf { it > 0 } ?: Long.MAX_VALUE
} catch (_: Exception) {
    Long.MAX_VALUE
}

private class TemporaryAudioRead(val info: TemporaryTrackInfo, val cover: ByteArray?)

/**
 * What the copied [file] says of itself, or null when it is no audio: neither the platform's reader finds a sound
 * track in it nor does one of the app's tag readers recognise its container. The app's own tag readers decide the
 * words where they read the file (they handle every text encoding the formats allow); the platform's reader gives the
 * length, the type found in the bytes, and the words and cover of the formats the app's readers do not know.
 */
private fun readTemporaryAudio(file: File): TemporaryAudioRead? {
    // The tag readers take a tag whole: one as large as the heap must read as no tags, not end the process.
    val tags = readOrNull {
        RandomAccessFile(file, "r").use { access ->
            val source = FileChannelSource(access.channel)
            TagCodecs.read(source)?.let { snapshot -> snapshot to readOrNull { TagCodecs.readCover(source)?.bytes } }
        }
    }
    val retriever = MediaMetadataRetriever()
    try {
        val platform = try {
            retriever.setDataSource(file.path)
            true
        } catch (_: Exception) {
            false
        }
        fun meta(key: Int): String? = if (!platform) null else try {
            retriever.extractMetadata(key)?.trim()?.takeIf { it.isNotEmpty() }
        } catch (_: Exception) {
            null
        }
        val hasAudio = meta(MediaMetadataRetriever.METADATA_KEY_HAS_AUDIO) == "yes"
        if (!hasAudio && tags == null) return null
        val snapshot = tags?.first
        val info = TemporaryTrackInfo(
            title = snapshot?.title.clean() ?: meta(MediaMetadataRetriever.METADATA_KEY_TITLE),
            artist = snapshot?.artist.clean() ?: meta(MediaMetadataRetriever.METADATA_KEY_ARTIST),
            album = snapshot?.album.clean() ?: meta(MediaMetadataRetriever.METADATA_KEY_ALBUM),
            albumArtist = snapshot?.albumArtist.clean() ?: meta(MediaMetadataRetriever.METADATA_KEY_ALBUMARTIST),
            genre = genreNames(snapshot?.genre) ?: genreNames(meta(MediaMetadataRetriever.METADATA_KEY_GENRE)),
            year = yearOf(snapshot?.year) ?: yearOf(meta(MediaMetadataRetriever.METADATA_KEY_YEAR)),
            trackNumber = snapshot?.trackNumber ?: leadingNumber(meta(MediaMetadataRetriever.METADATA_KEY_CD_TRACK_NUMBER)),
            discNumber = snapshot?.discNumber ?: leadingNumber(meta(MediaMetadataRetriever.METADATA_KEY_DISC_NUMBER)),
            durationMs = meta(MediaMetadataRetriever.METADATA_KEY_DURATION)?.toLongOrNull()?.takeIf { it > 0 },
            mimeType = meta(MediaMetadataRetriever.METADATA_KEY_MIMETYPE),
        )
        // The platform hands the picture over whole, before its size can be asked.
        val cover = tags?.second ?: if (!platform) null else readOrNull {
            retriever.embeddedPicture?.takeIf { it.size <= TagCodecs.MAX_COVER_BYTES }
        }
        return TemporaryAudioRead(info, cover)
    } finally {
        try {
            retriever.release()
        } catch (_: Exception) {
            // Nothing read above depends on how the reader is let go.
        }
    }
}

/** A genre field as the library shows it: "(17)" and "17" are Rock. The tag editor's reader keeps the field as it stands. */
internal fun genreNames(field: String?): String? = GenreTags.canonical(GenreTags.split(field))

private fun String?.clean(): String? = this?.trim()?.takeIf { it.isNotEmpty() }

private fun yearOf(text: String?): Int? = text?.trim()?.take(4)?.toIntOrNull()?.takeIf { it in 1..9999 }

/** "3/12" and "3" are track 3. */
private fun leadingNumber(text: String?): Int? = text?.substringBefore('/')?.trim()?.toIntOrNull()?.takeIf { it > 0 }

internal actual suspend fun savedTemporaryTrack(id: String): TrackDescriptor? = withContext(Dispatchers.IO) {
    try {
        val context = AndroidAppContext.value
        temporaryTrackCache(context).entry(id)?.also { withoutAddOffer(it, libraryCopies(context)) }?.descriptor()
    } catch (_: Exception) {
        null
    }
}

/**
 * "Add to library" is not offered for a copy that was added already (the mark is kept beside the copy, so a restart
 * does not offer it a second time) nor for one whose audio type nobody could tell: the library takes a file only
 * under a type, and an action that can only fail is not shown. It is offered again once the listener has deleted the
 * library's copy ([stillThere] says of a place noted then whether a file is there).
 */
internal fun withoutAddOffer(entry: TemporaryTrackEntry, stillThere: (String) -> Boolean) {
    val id = TrackId(entry.id)
    when {
        entry.info.mimeType == null || isAdded(entry, stillThere) -> TemporaryTracksAdded.add(id)
        // Only a mark that no longer holds is taken away: a copy may be on its way into the library right now.
        entry.info.addedToLibrary || addedThisRun.containsKey(entry.id) -> TemporaryTracksAdded.remove(id)
    }
}

/** Whether the library has the copy that was made of [entry]; one made with no note of its place counts as there. */
private fun isAdded(entry: TemporaryTrackEntry, stillThere: (String) -> Boolean): Boolean {
    val thisRun = addedThisRun[entry.id]
    if (thisRun == null && !entry.info.addedToLibrary) return false
    return (thisRun ?: entry.info.libraryCopy)?.takeIf(String::isNotEmpty)?.let(stillThere) ?: true
}

/**
 * Whether a file added to the library is still at the place noted when it was added: a row of the app's own, which
 * MediaStore shows with or without music access, or a path in the app's folder. In the system's trash it is not. A
 * provider that cannot be asked leaves the answer at yes: a second copy is the worse mistake.
 */
private fun libraryCopies(context: Context): (String) -> Boolean = { place ->
    if (!place.startsWith("content:")) File(place).isFile else try {
        val columns = arrayOf(MediaStore.MediaColumns._ID)
        val cursor = if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.R) {
            val arguments = Bundle().apply { putInt(MediaStore.QUERY_ARG_MATCH_TRASHED, MediaStore.MATCH_EXCLUDE) }
            context.contentResolver.query(Uri.parse(place), columns, arguments, null)
        } else {
            context.contentResolver.query(Uri.parse(place), columns, null, null, null)
        }
        cursor?.use { it.count > 0 } ?: true
    } catch (_: Exception) {
        true
    }
}

internal actual suspend fun temporaryTrackStarted(track: TrackDescriptor): Unit = withContext(Dispatchers.IO) {
    temporaryOpens.forget()
    temporaryTrackCache(AndroidAppContext.value).retainOnly(track.id.value)
}

internal actual fun temporaryOpenSuperseded(exceptUri: String?) = temporaryOpens.cancelUnless(exceptUri)

internal actual suspend fun temporaryTrackNotPlayed(track: TrackDescriptor): Unit = withContext(Dispatchers.IO) {
    temporaryOpens.forget()
    temporaryTrackCache(AndroidAppContext.value).remove(track.id.value)
}

internal actual suspend fun temporaryTracksLeftTheQueue(): Unit = withContext(Dispatchers.IO) {
    temporaryTrackCache(AndroidAppContext.value).releaseUnused(
        keptBefore = System.currentTimeMillis() - TEMPORARY_COPY_FRESH_MS,
        keep = waitingCopy(),
    )
}

/** The copy a finished open holds for an asker that has not come back for it yet. */
private fun waitingCopy(): Set<String> = setOfNotNull(temporaryOpens.waiting()?.id?.value)

internal actual suspend fun temporaryCopiesAtLaunch(named: Set<String>): Unit = withContext(Dispatchers.IO) {
    val now = System.currentTimeMillis()
    temporaryTrackCache(AndroidAppContext.value).releaseUnused(
        keptBefore = now - TEMPORARY_COPY_FRESH_MS,
        keep = named + waitingCopy(),
        // A copy under way is written to all the time, and one that is not for a minute is cut off.
        stagedBefore = now - 2 * COPY_STALL_LIMIT_MS,
    )
}

/** One "Add to library" at a time: a second tap waits for the first and finds the copy already made. */
private val addToLibraryLock = Mutex()

/** The temporary tracks copied into the library in this run and where to; written only under [addToLibraryLock]. */
private val addedThisRun = ConcurrentHashMap<String, String>()

/**
 * Puts the kept copy of the temporary track [id] into the library through [copy], once: it answers where the file
 * now is, or null when it failed. A copy already made (in this run or an earlier one) is not made again and answers
 * true, as long as it is [stillThere]. While [copy] runs and once it succeeds, [id] is in [TemporaryTracksAdded], so
 * the action is not offered meanwhile; a failure takes it out again. False when there is no kept copy or [copy] failed.
 */
internal suspend fun addTemporaryCopyOnce(
    cache: TemporaryTrackCache,
    id: TrackId,
    stillThere: (String) -> Boolean = { true },
    copy: suspend (TemporaryTrackEntry) -> String?,
): Boolean = addToLibraryLock.withLock {
    val entry = cache.entry(id.value) ?: return@withLock false
    TemporaryTracksAdded.add(id)
    if (isAdded(entry, stillThere)) return@withLock true
    val place = try {
        copy(entry)
    } catch (failure: Throwable) {
        TemporaryTracksAdded.remove(id)
        throw failure
    }
    if (place != null) {
        // Remembered here too: this run makes no second copy even where the mark beside the file could not be written.
        addedThisRun[id.value] = place
        cache.markAdded(id.value, place)
    } else {
        TemporaryTracksAdded.remove(id)
    }
    place != null
}

/**
 * A plain copy of the temporary track's file into the library's folder (`Music/LatentJam` through MediaStore from
 * Android 10, the app's own media folder before), filed under its own type, then a scan of the library. The track
 * that is playing goes on playing from the cache as the temporary track it is; the library row the scan finds is a
 * track of its own, and opening the same file again later finds it there.
 */
internal actual suspend fun addTemporaryTrackToLibrary(track: TrackDescriptor): Boolean = withContext(Dispatchers.IO) {
    val context = AndroidAppContext.value
    addTemporaryCopyOnce(temporaryTrackCache(context), track.id, libraryCopies(context)) { entry -> copyIntoLibrary(context, entry) }
}

/** Where the library's copy is ([PendingAudio.publishedAt]), or null when none could be made. */
private suspend fun copyIntoLibrary(context: Context, entry: TemporaryTrackEntry): String? {
    val mimeType = entry.info.mimeType ?: return null
    val place = if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.Q) {
        MediaStoreAudioPlace(context.contentResolver, mimeType)
    } else {
        AppMediaFolderPlace(appMediaFolder(context)) { file -> awaitIndexed(context, file, mimeType) }
    }
    val extension = MimeTypeMap.getSingleton().getExtensionFromMimeType(mimeType)
    val pending = try {
        place.begin(libraryFileName(entry.info.displayName, entry.info.title, extension))
    } catch (cancelled: CancellationException) {
        throw cancelled
    } catch (failure: Exception) {
        println("Add to library: no place for the file: ${failure.message ?: failure::class.simpleName}")
        return null
    }
    try {
        pending.output().use { output -> entry.audio.inputStream().use { input -> input.copyTo(output) } }
        pending.publish()
    } catch (cancelled: CancellationException) {
        pending.discard()
        throw cancelled
    } catch (failure: Exception) {
        pending.discard()
        println("Add to library: the file could not be copied: ${failure.message ?: failure::class.simpleName}")
        return null
    }
    val published = pending.publishedAt.orEmpty()
    // Before the scan that lists it.
    AppGraph.library.showAdded(published)
    AndroidTagWrites.requestLibraryRescan()
    return published
}

private const val TEMPORARY_TRACK_FOLDER = "external-track"
