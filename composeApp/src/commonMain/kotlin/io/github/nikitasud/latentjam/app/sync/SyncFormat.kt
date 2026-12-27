/*
 * Copyright (c) 2026 LatentJam Project
 * SPDX-License-Identifier: Apache-2.0
 */
package io.github.nikitasud.latentjam.app.sync

import io.github.nikitasud.latentjam.history.ListenEvent
import io.github.nikitasud.latentjam.history.ListenOrigin
import io.github.nikitasud.latentjam.history.ListenStart
import io.github.nikitasud.latentjam.history.PickSurface
import io.github.nikitasud.latentjam.library.Playlist
import io.github.nikitasud.latentjam.library.tags.Crc32
import io.github.nikitasud.latentjam.smart.TrackId

// The files of a sync folder, described for other programs in docs/folder-sync-format.md. Change both together.

/** The first line of a file: whose it is, and a hash by which a reader knows whether it has read this content. */
internal data class SyncHeader(
    val kind: SyncFileKind,
    val deviceId: String,
    val deviceName: String,
    /** Grows with every file its device writes. */
    val counter: Long,
    val writtenAtMs: Long,
    val content: String,
)

internal enum class SyncFileKind(val word: String) { STATE("state"), HISTORY("history") }

/** The file is damaged, was not transferred whole, or is none of ours: nothing of it is used. */
internal class SyncFormatException(message: String) : Exception(message)

/** The file is of a later format than this version reads. */
internal class SyncLaterFormatException : Exception("The sync file is of a later format")

/** Names of the files in the folder. Nothing else there is read, a carrier's temporary and conflict copies included. */
internal object SyncNames {
    private val STATE = Regex("latentjam-([0-9a-f]{16})\\.ljsync")
    private val HISTORY = Regex("latentjam-([0-9a-f]{16})-([0-9]{4}-[0-9]{2})\\.ljhist")

    fun state(deviceId: String): String = "latentjam-$deviceId.ljsync"

    fun history(deviceId: String, month: String): String = "latentjam-$deviceId-$month.ljhist"

    /** The device a state file is of, or null for any other file. */
    fun deviceOfState(name: String): String? = STATE.matchEntire(name)?.groupValues?.get(1)

    /** The device and the month a history file is of, or null for any other file. */
    fun deviceAndMonth(name: String): Pair<String, String>? =
        HISTORY.matchEntire(name)?.groupValues?.let { it[1] to it[2] }
}

internal object SyncFormat {
    private const val MARK = "LATENTJAM-SYNC"
    private const val VERSION = 1
    private const val MAX_LINE_CHARS = 64 * 1024

    /** 2200-01-01. A later moment is damage, and one near the largest number would stop every clock. */
    const val LATEST_STAMP: Long = 7_258_118_400_000L

    const val MAX_SONGS: Int = 200_000
    private const val MAX_LISTS = 10_000
    private const val MAX_ROWS = 2_000_000

    /** A hash of [lines] that any two devices compute alike; 64-bit FNV-1a over their UTF-8 bytes, each with a line feed. */
    fun contentHash(lines: Sequence<String>): String {
        var hash = -0x340d631b7bdddcdbL
        for (line in lines) {
            for (byte in line.encodeToByteArray()) hash = (hash xor (byte.toLong() and 0xff)) * 0x100000001b3L
            hash = (hash xor 0x0aL) * 0x100000001b3L
        }
        return hash.toULong().toString(16).padStart(16, '0')
    }

    /** The whole file, line by line: [header], [content] and the last line, by which a reader knows it has all of it. */
    fun file(header: SyncHeader, content: Sequence<String>): Sequence<String> = sequence {
        val checksum = Crc32()
        var count = 0
        val first = line(
            MARK, VERSION.toString(), header.kind.word, header.deviceId, header.deviceName,
            header.counter.toString(), header.writtenAtMs.toString(), header.content,
        )
        for (text in sequenceOf(first) + content) {
            checksum.update((text + "\n").encodeToByteArray())
            count++
            yield(text)
        }
        yield(line("Z", count.toString(), checksum.value.toString(16).padStart(8, '0')))
    }

    fun header(line: String): SyncHeader {
        val fields = fields(line)
        if (fields.size < 2 || fields[0] != MARK) damaged("not a sync file")
        val version = fields[1].toIntOrNull() ?: damaged("no version")
        if (version > VERSION) throw SyncLaterFormatException()
        if (fields.size < 8) damaged("short first line")
        val kind = SyncFileKind.entries.firstOrNull { it.word == fields[2] } ?: damaged("unknown kind")
        return SyncHeader(kind, fields[3], fields[4].take(100), number(fields[5]), number(fields[6]), fields[7])
    }

    /**
     * Reads a file handed over line by line: [accept] for each line, then [end], which throws unless the file is whole.
     * What was read is not to be used before that.
     */
    class Reader(private val content: (fields: List<String>) -> Unit) {
        var header: SyncHeader? = null
            private set
        private val checksum = Crc32()
        private var count = 0
        private var ended = false

        fun accept(line: String) {
            if (ended) {
                if (line.isEmpty()) return
                damaged("lines after the last one")
            }
            if (line.length > MAX_LINE_CHARS) damaged("line too long")
            if (header == null) {
                header = header(line)
            } else {
                val fields = fields(line)
                if (fields[0] == "Z") {
                    if (fields.size < 3 || fields[1] != count.toString() || fields[2] != checksum.value.toString(16).padStart(8, '0')) {
                        damaged("the content does not fit the last line")
                    }
                    ended = true
                    return
                }
                content(fields)
            }
            checksum.update((line + "\n").encodeToByteArray())
            count++
        }

        fun end(): SyncHeader {
            if (!ended) damaged("the end is missing")
            return header!!
        }
    }

    // ---- Playlists and favourites

    /** What a device publishes: the same state gives the same lines. Songs without a name are left out. */
    fun published(state: SyncState): Sequence<String> {
        val used = HashSet(state.hearts.keys)
        state.lists.values.forEach { list -> list.rows.keys.forEach { used += it.song } }
        val references = HashMap<String, String>()
        val songs = used.filter { state.songs[it]?.named == true }.sorted()
        songs.forEachIndexed { index, song -> references[song] = "r$index" }
        return sequence {
            for (song in songs) yield(song(references.getValue(song), state.songs.getValue(song)))
            yieldAll(marks(state) { references[it] })
        }
    }

    private fun song(reference: String, facts: SongFacts): String =
        line("S", reference, facts.title.orEmpty(), facts.artist.orEmpty(), facts.album.orEmpty(), facts.durationMs?.toString().orEmpty())

    private fun marks(state: SyncState, reference: (String) -> String?): Sequence<String> = sequence {
        for (song in state.hearts.keys.sorted()) {
            val mark = state.hearts.getValue(song)
            yield(line("H", reference(song) ?: continue, bit(mark.on), mark.stamp.toString()))
        }
        for (uid in state.aliases.keys.sorted()) yield(line("A", uid, state.aliases.getValue(uid)))
        for (uid in state.lists.keys.sorted()) {
            val list = state.lists.getValue(uid)
            yield(
                line(
                    "P", uid, list.createdAtMs.toString(), list.name, list.nameStamp.toString(), bit(list.smart),
                    list.smartStamp.toString(), bit(list.deleted), list.deletedStamp.toString(),
                ),
            )
            for (key in list.rows.keys.sortedWith(compareBy<RowKey> { it.song }.thenBy { it.occurrence })) {
                val mark = list.rows.getValue(key)
                yield(
                    line(
                        "E", uid, reference(key.song) ?: continue, key.occurrence.toString(), bit(mark.present),
                        mark.stamp.toString(), mark.place, mark.placeStamp.toString(),
                    ),
                )
            }
        }
    }

    /** Fills [state] from the lines of a published file; used after [Reader.end] alone. */
    fun stateReader(state: SyncState): (List<String>) -> Unit {
        var rows = 0
        return { f ->
            when (f[0]) {
                "S" -> {
                    need(f, 6)
                    if (state.songs.size >= MAX_SONGS) damaged("too many songs")
                    state.songs[f[1]] = facts(f)
                }
                "H" -> {
                    need(f, 4)
                    state.hearts[f[1]] = HeartMark(bit(f[2]), stamp(f[3]))
                }
                "A" -> {
                    need(f, 3)
                    if (f[2] >= f[1]) damaged("an alias leads to a larger id")
                    state.aliases[f[1]] = f[2]
                }
                "P" -> {
                    need(f, 9)
                    if (state.lists.size >= MAX_LISTS) damaged("too many playlists")
                    if (f[1].isBlank()) damaged("a playlist without an id")
                    state.lists[f[1]] = ListMark(
                        createdAtMs = number(f[2]), name = f[3], nameStamp = stamp(f[4]), smart = bit(f[5]),
                        smartStamp = stamp(f[6]), deleted = bit(f[7]), deletedStamp = stamp(f[8]),
                    )
                }
                "E" -> {
                    need(f, 8)
                    if (++rows > MAX_ROWS) damaged("too many playlist rows")
                    val list = state.lists[f[1]] ?: damaged("a row of an unknown playlist")
                    val occurrence = f[3].toIntOrNull()?.takeIf { it in 1..MAX_ROWS } ?: damaged("a row without a number")
                    if (!SyncPlaces.isPlace(f[6])) damaged("a row without a place")
                    list.rows[RowKey(f[2], occurrence)] = RowMark(bit(f[4]), stamp(f[5]), f[6], stamp(f[7]))
                }
            }
            state.clock = maxOf(state.clock, highest(f))
        }
    }

    private fun highest(f: List<String>): Long = when (f[0]) {
        "H" -> stamp(f[3])
        "P" -> maxOf(stamp(f[4]), stamp(f[6]), stamp(f[8]))
        "E" -> maxOf(stamp(f[5]), stamp(f[7]))
        else -> 0
    }

    // ---- The device's own copy: the same records with songs named by local ids, and what is nobody else's business

    fun kept(state: SyncState): Sequence<String> = sequence {
        yield(line("I", state.deviceId, state.clock.toString(), bit(state.first), state.comparedAtMs.toString()))
        for ((id, facts) in state.songs) yield(song(id, facts))
        yieldAll(marks(state) { it })
        for ((uid, list) in state.lists) list.localId?.let { yield(line("L", uid, it)) }
        for (id in state.retired) yield(line("R", id))
        state.before?.let { before ->
            yield(line("B"))
            for (song in before.hearts) yield(line("BH", song))
            for (list in before.playlists) {
                yield(line("BP", list.id, list.name, bit(list.includeInSmart)))
                for (song in list.trackIds) yield(line("BE", song))
            }
        }
    }

    fun keptReader(state: SyncState): (List<String>) -> Unit {
        val shared = stateReader(state)
        val hearts = ArrayList<String>()
        val playlists = ArrayList<Playlist>()
        var rows = ArrayList<String>()
        return { f ->
            when (f[0]) {
                "I" -> {
                    need(f, 5)
                    state.deviceId = f[1]
                    state.clock = maxOf(state.clock, stamp(f[2]))
                    state.first = bit(f[3])
                    state.comparedAtMs = number(f[4])
                }
                "L" -> {
                    need(f, 3)
                    state.lists[f[1]]?.localId = f[2]
                }
                "R" -> state.retired += f.getOrNull(1) ?: damaged("short line")
                "B" -> state.before = StoreView(hearts, playlists)
                "BH" -> hearts += f.getOrNull(1) ?: damaged("short line")
                "BP" -> {
                    need(f, 4)
                    rows = ArrayList()
                    playlists += Playlist(id = f[1], name = f[2], includeInSmart = bit(f[3]), trackIds = rows)
                }
                "BE" -> rows += f.getOrNull(1) ?: damaged("short line")
                else -> shared(f)
            }
        }
    }

    // ---- Listens

    fun song(index: Int, facts: SongFacts): String = song("r$index", facts)

    fun listen(reference: String, event: ListenEvent): String {
        val origin = event.origin
        return line(
            "L", reference, event.startedAtMs.toString(), event.playedMs.toString(), event.trackDurationMs?.toString().orEmpty(),
            bit(event.completed), bit(event.skipped), event.shuffleMode.orEmpty(), event.listenedMs?.toString().orEmpty(),
            bit(origin != null), origin?.start?.name.orEmpty(), origin?.smartPlanPosition?.toString().orEmpty(),
            origin?.parentId.orEmpty(), origin?.pickSurface?.name.orEmpty(), origin?.personalChanged?.let(::bit).orEmpty(),
            event.leftAtMs?.toString().orEmpty(),
        )
    }

    /** The listen of a line [listen] wrote; its track is the reference. */
    fun listen(f: List<String>): ListenEvent {
        need(f, 16)
        fun optional(text: String): Long? = text.takeIf(String::isNotEmpty)?.let(::number)
        val played = number(f[3])
        return ListenEvent(
            trackId = TrackId(f[1]),
            startedAtMs = number(f[2]),
            playedMs = played,
            trackDurationMs = optional(f[4]),
            completed = bit(f[5]),
            skipped = bit(f[6]),
            shuffleMode = f[7].takeIf(String::isNotEmpty),
            listenedMs = optional(f[8]),
            origin = if (!bit(f[9])) null else ListenOrigin(
                // A name of a later version is unknown here, as in the listening log.
                start = ListenStart.entries.firstOrNull { it.name == f[10] },
                smartPlanPosition = f[11].toIntOrNull()?.takeIf { it >= 1 },
                parentId = f[12].takeIf(String::isNotEmpty),
                pickSurface = PickSurface.entries.firstOrNull { it.name == f[13] },
                personalChanged = f[14].takeIf(String::isNotEmpty)?.let(::bit),
            ),
            leftAtMs = optional(f[15])?.takeIf { it < played },
        )
    }

    fun facts(f: List<String>): SongFacts {
        need(f, 6)
        fun text(at: Int) = f[at].takeIf(String::isNotEmpty)
        return SongFacts(text(2), text(3), text(4), text(5)?.let(::number))
    }

    // ---- Lines: fields between tabs, with \\, \t, \n and \r for the characters that would break them

    private fun line(vararg fields: String): String = buildString {
        fields.forEachIndexed { index, field ->
            if (index > 0) append('\t')
            for (char in field) when (char) {
                '\\' -> append("\\\\")
                '\t' -> append("\\t")
                '\n' -> append("\\n")
                '\r' -> append("\\r")
                else -> append(char)
            }
        }
    }

    private fun fields(line: String): List<String> = line.split('\t').map { field ->
        if ('\\' !in field) return@map field
        buildString {
            var at = 0
            while (at < field.length) {
                val char = field[at++]
                if (char != '\\') append(char) else append(
                    when (field.getOrNull(at++)) {
                        '\\' -> '\\'
                        't' -> '\t'
                        'n' -> '\n'
                        'r' -> '\r'
                        else -> damaged("an unknown escape")
                    },
                )
            }
        }
    }

    private fun need(fields: List<String>, count: Int) {
        if (fields.size < count) damaged("short line")
    }

    private fun bit(value: Boolean): String = if (value) "1" else "0"

    private fun bit(text: String): Boolean = when (text) {
        "1" -> true
        "0" -> false
        else -> damaged("neither yes nor no")
    }

    private fun number(text: String): Long = text.toLongOrNull()?.takeIf { it >= 0 } ?: damaged("not a number")

    private fun stamp(text: String): Long = number(text).also { if (it > LATEST_STAMP) damaged("a moment too late") }

    private fun damaged(what: String): Nothing = throw SyncFormatException(what)
}
