/*
 * Copyright (c) 2026 LatentJam Project
 * SPDX-License-Identifier: Apache-2.0
 */
package io.github.nikitasud.latentjam.app

import androidx.compose.runtime.Composable
import io.github.nikitasud.latentjam.library.tags.Lyrics
import io.github.nikitasud.latentjam.smart.TrackDescriptor
import io.github.nikitasud.latentjam.smart.TrackId
import kotlin.io.encoding.Base64
import kotlin.time.Duration.Companion.minutes
import kotlin.time.TimeMark
import kotlin.time.TimeSource
import kotlinx.coroutines.CancellationException
import kotlinx.coroutines.currentCoroutineContext
import kotlinx.coroutines.ensureActive
import kotlinx.coroutines.sync.Mutex
import kotlinx.coroutines.sync.withLock
import kotlinx.coroutines.yield

/** A rebuildable, private on-device cache. Implementations use atomic writes off the UI thread. */
internal interface LyricsSearchStorage {
    suspend fun read(): String?
    suspend fun write(payload: String)
}

@Composable
internal expect fun rememberLyricsSearchStorage(): LyricsSearchStorage

/**
 * Which songs Search's list does not show and the lyrics index still keeps, by the library as last scanned: the
 * ones that may be out of sight ([mayBeOutOfSight]), and the ones it lists by now, since the list Search shows is
 * built from a scan a moment later. The scan before that knows nothing of a card taken out since.
 */
internal fun AutomaticIndexingRequest?.unlistedSongsToKeep(): (TrackId) -> Boolean {
    val listed by lazy(LazyThreadSafetyMode.NONE) { this?.tracks.orEmpty().mapTo(HashSet()) { it.id } }
    return { id -> mayBeOutOfSight(id) || id in listed }
}

/** Lives for the process; reopening Search neither reopens files nor renormalizes known lyrics. */
internal class LyricsSearchCache(private val clock: TimeSource = TimeSource.Monotonic) {
    /** [sidecar] is the fingerprint the song's `.lrc` files had when [document] was read. */
    private data class Entry(val revision: String, val sidecar: String, val document: LyricSearchDocument?)
    private val mutex = Mutex()
    private var entries: MutableMap<String, Entry>? = null
    private var dirty = false
    /** Songs read since the cache was last written, by this pass or by one cancelled before it. */
    private var unsavedReads = 0
    private var lastWrite: TimeMark? = null
    /** False once a write ran out of memory: see [save]. */
    private var writable = true
    private var lastSidecarPass: TimeMark? = null

    /**
     * Cancellation stops between files, retaining completed work in memory. Missing lyrics are
     * cached; failed reads are retried next time. A revision/URI change invalidates either result,
     * and so does a change of [sourcesRevision] (see [rememberLyricsSourcesRevision]): lyrics can
     * come from outside the song's file, and granting a folder must re-read the songs cached as
     * having none. Batches publish useful results while a large library is being scanned for the
     * first time.
     *
     * A `.lrc` added, edited or deleted beside a song changes none of that, so each entry also
     * keeps the song's [sidecarFingerprints] value from when it was read, and a song whose
     * fingerprint differs now is read again — that song alone. The fingerprints are metadata
     * lookups (see [rememberSidecarFingerprints]), never a read of the audio, but over a whole
     * library they are still work, so the batch runs after the cached results are published and
     * [reading] has said false, and at most once per [SIDECAR_RECHECK] in this process; between
     * those passes only the songs about to be read are fingerprinted. When the fingerprints
     * cannot be taken, or one song's is missing from the answer, the entry stays as it is: a
     * failed lookup is not a changed file.
     *
     * [reading] is true only while songs are actually being read, so Search does not show a
     * lyrics search as pending while the index merely checks its sidecars.
     *
     * An entry of a song that is not among [songs] goes, unless the song [mayBeOutOfSight]: it is then on the device
     * or on a card that is out, and would only be read again when it is back. Nothing is published for it.
     */
    suspend fun load(
        songs: List<TrackDescriptor>,
        storage: LyricsSearchStorage,
        readLyrics: suspend (TrackDescriptor) -> Lyrics?,
        sourcesRevision: String,
        sidecarFingerprints: suspend (List<TrackDescriptor>) -> Map<TrackId, String> = { emptyMap() },
        reading: (Boolean) -> Unit = {},
        mayBeOutOfSight: (TrackId) -> Boolean = { false },
        publish: (Map<TrackId, LyricSearchDocument>) -> Unit,
    ) = mutex.withLock {
        // No songs is "the library is not here yet" as well as "there is none": Search that came back open after
        // the process had gone is composed before its library. Pruned against that, the whole index went, in
        // memory and on disk, and every track's lyrics were read again once the library arrived. An index kept
        // for a library that really is empty costs nothing, and is pruned by the next one that is not.
        if (songs.isEmpty()) {
            publish(emptyMap())
            reading(false)
            return@withLock
        }
        val cache = entries ?: try {
            decode(storage.read()).also { entries = it }
        } catch (cancelled: CancellationException) {
            throw cancelled
        } catch (_: Throwable) {
            // An Error too: the file is the whole cache in one string, and [save] already knows a heap
            // that cannot hold it. Read as an Exception only, that ended the app each time Search opened.
            mutableMapOf<String, Entry>().also { entries = it }
        }
        val ids = songs.mapTo(HashSet()) { it.id.value }
        if (cache.keys.retainAll { it in ids || mayBeOutOfSight(TrackId(it)) }) dirty = true
        // Don't publish a stale lyric match while the replacement file is being read.
        songs.forEach { track ->
            if (cache[track.id.value]?.revision != track.lyricsRevision(sourcesRevision)) {
                if (cache.remove(track.id.value) != null) dirty = true
            }
        }
        fun snapshot(): Map<TrackId, LyricSearchDocument> = songs.mapNotNull { track ->
            cache[track.id.value]?.document?.let { track.id to it }
        }.toMap()
        publish(snapshot())
        // Songs already known to need a read keep "Loading" on through the sidecar check before it,
        // rather than flashing "No matches" for its length.
        reading(songs.any { it.id.value !in cache })
        suspend fun fingerprints(of: List<TrackDescriptor>): Map<TrackId, String>? = try {
            sidecarFingerprints(of)
        } catch (cancelled: CancellationException) {
            throw cancelled
        } catch (_: Exception) {
            null
        }
        val due = lastSidecarPass?.let { it.elapsedNow() >= SIDECAR_RECHECK } ?: true
        var sidecars = if (due) fingerprints(songs) else null
        if (sidecars != null) {
            lastSidecarPass = clock.markNow()
            var shown = false
            songs.forEach { track ->
                val entry = cache[track.id.value] ?: return@forEach
                val now = sidecars[track.id] ?: return@forEach
                if (entry.sidecar != now) {
                    cache.remove(track.id.value)
                    dirty = true
                    if (entry.document != null) shown = true
                }
            }
            if (shown) publish(snapshot())
        }
        val pending = songs.filter { it.id.value !in cache }
        if (pending.isEmpty()) {
            save(storage, cache)
            return@withLock
        }
        if (!due) sidecars = fingerprints(pending)
        reading(true)
        if (lastWrite == null) lastWrite = clock.markNow()
        var scanned = 0
        for (track in pending) {
            currentCoroutineContext().ensureActive()
            try {
                val lyrics = readLyrics(track)
                cache[track.id.value] = Entry(
                    track.lyricsRevision(sourcesRevision),
                    // Without a fingerprint, the entry records no sidecar; a later pass that sees
                    // one reads the song once more.
                    sidecars?.get(track.id).orEmpty(),
                    lyrics?.let { LyricSearchDocument.build(it.text) },
                )
                dirty = true
                unsavedReads++
            } catch (cancelled: CancellationException) {
                throw cancelled
            } catch (_: Throwable) {
                // An unreadable file must not permanently become a cached "no lyrics". Nor may one
                // song end the index and the app: a tag too large for the heap is an Error.
            }
            scanned++
            if (scanned % 64 == 0) {
                publish(snapshot())
                if (worthSaving(cache.size)) save(storage, cache)
            }
            yield()
        }
        publish(snapshot())
        reading(false)
        save(storage, cache)
    }

    /**
     * Whether the songs read since the last write are worth another one. Each write is the whole cache anew, so one
     * every 256 songs wrote gigabytes in the first pass over a large library. The cache first grows by a quarter, or
     * a minute passes: a process that dies loses at most that much reading.
     */
    private fun worthSaving(cached: Int): Boolean = unsavedReads >= SAVE_MIN_READS &&
        (unsavedReads >= (cached - unsavedReads) / 4 || lastWrite?.let { it.elapsedNow() >= SAVE_INTERVAL } == true)

    private suspend fun save(storage: LyricsSearchStorage, cache: Map<String, Entry>) {
        if (!dirty || !writable) return
        // A write that fails counts too: the next one is as far away as after one that did not.
        unsavedReads = 0
        lastWrite = clock.markNow()
        try {
            storage.write(encode(cache))
            dirty = false
        } catch (cancelled: CancellationException) {
            throw cancelled
        } catch (_: Exception) {
            // Results remain usable; a later pass retries the derived-cache write.
        } catch (exhausted: Error) {
            // The payload is the whole cache in one string (over a megabyte for a few thousand
            // songs), and a heap that cannot hold it once will not hold it at the next checkpoint
            // either. Search keeps using the lyrics in memory; this process stops writing them, and
            // the next launch starts from the file as it was last written.
            writable = false
            println("Lyrics search: cache not written, out of memory (${exhausted::class.simpleName})")
        }
    }

    private fun encode(cache: Map<String, Entry>): String = buildString {
        append("lyrics-v2\n")
        cache.forEach { (id, entry) ->
            append(Base64.encode(id.encodeToByteArray())).append('\t')
            append(Base64.encode(entry.revision.encodeToByteArray())).append('\t')
            append(Base64.encode(entry.document?.text.orEmpty().encodeToByteArray())).append('\t')
            append(Base64.encode(entry.sidecar.encodeToByteArray())).append('\n')
        }
    }

    private fun decode(payload: String?): MutableMap<String, Entry> {
        val result = mutableMapOf<String, Entry>()
        // v1 predates sidecar fingerprints: its entries read as having seen no `.lrc`.
        val columns = when {
            payload == null -> return result
            payload.startsWith("lyrics-v2\n") -> 4
            payload.startsWith("lyrics-v1\n") -> 3
            else -> return result
        }
        payload.lineSequence().drop(1).forEach { line ->
            val fields = line.split('\t')
            if (fields.size != columns) return@forEach
            try {
                val id = Base64.decode(fields[0]).decodeToString()
                val revision = Base64.decode(fields[1]).decodeToString()
                val text = Base64.decode(fields[2]).decodeToString()
                val sidecar = if (columns == 4) Base64.decode(fields[3]).decodeToString() else ""
                result[id] = Entry(revision, sidecar, LyricSearchDocument.build(text))
            } catch (_: IllegalArgumentException) {
                // An individual corrupt entry is rebuilt without discarding the whole library.
            }
        }
        return result
    }
}

/**
 * How long a sidecar check of the whole library stays fresh in this process. Opening Search again
 * sooner reuses it: a `.lrc` copied in is found within minutes, and flipping between tabs does not
 * cost a pass over every song each time.
 */
private val SIDECAR_RECHECK = 5.minutes

/** See [LyricsSearchCache.worthSaving]. */
private const val SAVE_MIN_READS = 256
private val SAVE_INTERVAL = 1.minutes

/**
 * Bumped when reading a file's own lyrics changes what it finds, so every entry cached by the
 * older reader is read again once. "read2": M4A lyrics, and UTF-8 text in Latin-1 ID3 frames
 * decoded as such — 0.6.0 cached those songs as having no lyrics, or with garbled ones.
 */
private const val LYRICS_READER_VERSION = "read2"

/**
 * [LYRICS_READER_VERSION] of an Ogg file. "read3": lyrics stored behind a large cover, where 0.9.9
 * stopped reading and cached the song as having none. Its own number, so no other file is read again.
 */
private const val OGG_LYRICS_READER_VERSION = "read3"

/**
 * The file's identity, [LYRICS_READER_VERSION], and [sourcesRevision] when anything beyond the
 * file can supply lyrics.
 */
private fun TrackDescriptor.lyricsRevision(sourcesRevision: String): String =
    "${io.github.nikitasud.latentjam.smart.ContainerPaths.relative(audioUri).orEmpty()}\u0000${sourceRevision ?: "${sizeBytes.orEmptyRevision()}:${durationMs.orEmptyRevision()}"}" +
        "\u0000${if (isOggFile()) OGG_LYRICS_READER_VERSION else LYRICS_READER_VERSION}" +
        (if (sourcesRevision.isEmpty()) "" else "\u0000$sourcesRevision")

private fun Long?.orEmptyRevision(): String = this?.toString().orEmpty()

/** Pre-normalized phrase search. Never runs fuzzy edit distance over thousands of lyric words. */
internal class LyricSearchDocument private constructor(
    val text: String,
    private val normalized: String,
    /**
     * Three numbers a word, in order: where it starts in [normalized], and where it starts and ends
     * in [text]. One array, not an object per word: the index holds every song's document for the
     * life of the process, and at 28 bytes a word the objects outweighed the lyrics themselves.
     */
    private val words: IntArray,
) {
    private val wordCount: Int get() = words.size / 3

    private fun normalizedStart(word: Int): Int = words[word * 3]

    private fun sourceStart(word: Int): Int = words[word * 3 + 1]

    private fun sourceEnd(word: Int): Int = words[word * 3 + 2]

    /** The last word that starts at or before [position] in [normalized]; -1 when none does. */
    private fun wordAt(position: Int): Int {
        var low = 0
        var high = wordCount - 1
        while (low <= high) {
            val middle = (low + high) ushr 1
            if (normalizedStart(middle) <= position) low = middle + 1 else high = middle - 1
        }
        return high
    }

    /** Match whole words, permitting the final word to be unfinished while the listener types. */
    fun snippet(query: String): String? = snippetNormalized(normalizeLyricQuery(query))

    internal fun snippetNormalized(needle: String): String? = snippetOf(needle) ?: unfinishedPhSnippet(needle)

    /**
     * The same for a line typed as far as the "p" of a "ph", as in a name (`unfinishedPhRank`): "telephone" is held as
     * "telefone", so "telep" stands nowhere. Only where the word itself is written with a "ph".
     */
    private fun unfinishedPhSnippet(needle: String): String? {
        if (!needle.endsWith('p')) return null
        val last = needle.substringAfterLast(' ')
        return snippetOf(needle.dropLast(1) + "f") { word ->
            writtenReadings(text.substring(sourceStart(word), sourceEnd(word))).any { it.startsWith(last) }
        }
    }

    /** [accepts] is asked about the last word of a match. */
    private fun snippetOf(needle: String, accepts: (Int) -> Boolean = { true }): String? {
        val unspacedScript = needle.any { it in '\u3040'..'\u30ff' || it in '\u3400'..'\u9fff' || it in '\uac00'..'\ud7af' }
        if (needle.length < if (unspacedScript) 2 else 3) return null
        var from = 0
        while (from < normalized.length) {
            val at = normalized.indexOf(needle, from)
            if (at < 0) return null
            if (unspacedScript || at == 0 || normalized[at - 1] == ' ') {
                val first = wordAt(at)
                val end = at + needle.length
                var last = first
                while (last + 1 < wordCount && normalizedStart(last + 1) < end) last++
                if (first >= 0 && accepts(last)) {
                    val startChar = sourceStart(first) +
                        (if (unspacedScript) at - normalizedStart(first) else 0)
                            .coerceAtMost(sourceEnd(first) - sourceStart(first))
                    val endChar = if (unspacedScript) {
                        (startChar + needle.length).coerceAtMost(text.length)
                    } else {
                        sourceEnd(last)
                    }
                    val excerptStart = (startChar - 36).coerceAtLeast(0)
                    val excerptEnd = maxOf(endChar, startChar + 124).coerceAtMost(text.length)
                    return (if (excerptStart > 0) "…" else "") +
                        excerptBetweenCharacters(text, excerptStart, excerptEnd).trim() +
                        (if (excerptEnd < text.length) "…" else "")
                }
            }
            from = at + 1
        }
        return null
    }

    companion object {
        // Malformed embedded tags must not retain megabytes per track in the search index.
        private const val MAX_TEXT_CHARS = 64 * 1024

        fun build(raw: String): LyricSearchDocument? {
            val text = raw.take(MAX_TEXT_CHARS).replace(Regex("\\s+"), " ").trim()
            if (text.isEmpty()) return null
            var words = IntArray(3 * 64)
            var filled = 0
            val normalized = buildString {
                lyricWordRanges(text).forEach { range ->
                    val word = normalizeSearchText(text.substring(range))
                    if (word.isNotEmpty()) {
                        if (isNotEmpty()) append(' ')
                        if (filled + 3 > words.size) words = words.copyOf(words.size * 2)
                        words[filled] = length
                        words[filled + 1] = range.first
                        words[filled + 2] = range.last + 1
                        filled += 3
                        append(word)
                    }
                }
            }
            return normalized.takeIf { it.isNotEmpty() }?.let { LyricSearchDocument(text, it, words.copyOf(filled)) }
        }
    }
}

private fun lyricWordRanges(text: String): Sequence<IntRange> = sequence {
    var start = -1
    text.forEachIndexed { index, ch ->
        // Keep apostrophes inside contractions; punctuation and line breaks separate words.
        // A spacing mark too: most Indic vowel signs are one, and cut the word where they stood.
        val partOfWord = ch.isLetterOrDigit() || ch in "'’‘ʼ" ||
            ch.category == CharCategory.NON_SPACING_MARK || ch.category == CharCategory.COMBINING_SPACING_MARK
        if (partOfWord && start < 0) start = index
        if (!partOfWord && start >= 0) {
            yield(start until index)
            start = -1
        }
    }
    if (start >= 0) yield(start until text.length)
}

private fun normalizeLyricQuery(query: String): String =
    lyricWordRanges(query).map { normalizeSearchText(query.substring(it)) }
        .filter { it.isNotEmpty() }.joinToString(" ")

internal fun searchLyrics(
    documents: Map<TrackId, LyricSearchDocument>,
    query: String,
    checkCancelled: () -> Unit = {},
): Map<TrackId, String> {
    val needle = normalizeLyricQuery(query)
    return buildMap {
        documents.forEach { (id, document) ->
            checkCancelled()
            document.snippetNormalized(needle)?.let { put(id, it) }
        }
    }
}
