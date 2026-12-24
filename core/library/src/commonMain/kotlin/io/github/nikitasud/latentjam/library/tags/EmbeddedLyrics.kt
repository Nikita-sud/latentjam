/*
 * Copyright (c) 2026 LatentJam Project
 * SPDX-License-Identifier: Apache-2.0
 */
package io.github.nikitasud.latentjam.library.tags

/** One line of lyrics; [timeMs] is where it starts when the file carries LRC timing, else null. */
public data class LyricLine(
    public val timeMs: Long?,
    public val text: String,
)

/** Lyrics as lines. [synced] when at least one line knows when it is sung. */
public data class Lyrics(
    public val lines: List<LyricLine>,
) {
    public val synced: Boolean
        get() = lines.any { it.timeMs != null }

    /** The plain text, one line per row, blank rows kept as stanza breaks. */
    public val text: String
        get() = lines.joinToString("\n") { it.text }
}

/**
 * Lyrics embedded in the track's own file, across the containers the library holds.
 *
 * MP3 keeps them in the ID3 `USLT` frame; FLAC and Ogg/Opus keep them as Vorbis comments —
 * `LYRICS` (plain) or `SYNCEDLYRICS`/`LYRICS` in LRC form. Any field may carry LRC: taggers
 * routinely write timed text into the plain field. Whatever the field, the LRC is parsed into
 * [Lyrics]: `[mm:ss.xx]` stamps become line times, `[ar:…]`/`[by:…]`-style ID tags are dropped
 * (an `[offset:…]` tag is applied first), a line carrying several stamps is a chorus sung
 * several times and is expanded, and word-level `<mm:ss.xx>` marks are stripped from the words.
 */
public object EmbeddedLyrics {

    /**
     * The lyrics, or null when the container is unknown or carries none. Sniffs the first bytes
     * and handles all four containers: `ftyp` at offset 4 means MP4, read through the same
     * `moov`-only codec the tag editor uses (the audio is never streamed); FLAC, Ogg and ID3 reuse
     * the sequential parsers below through [SequentialSource], a one-pass view over [source]. A
     * malformed MP4 already yields null without throwing — the codec answers with a refusal
     * snapshot rather than raising — so nothing here catches exceptions; a genuine I/O failure
     * from the platform source propagates just like it does for the other three containers, which
     * is what lets callers such as the lyrics search index tell "unreadable" apart from "no lyrics".
     */
    public fun read(source: RandomAccessSource): Lyrics? {
        val head = source.read(0, 8)
        if (head != null && Mp4TagCodec.recognizes(head)) {
            return Mp4TagCodec.readLyrics(source)?.let(::parse)
        }
        return readSequential(SequentialSource(source))
    }

    /** FLAC, Ogg/Opus and ID3 (MP3) all read this way, one pass over the stream. */
    private fun readSequential(source: GenreTags.ByteSource): Lyrics? {
        val magic = source.read(4) ?: return null
        return when {
            magic.contentEquals(FLAC_MAGIC) ->
                fromComments(GenreTags.flacCommentsAfterMagic(source))
            magic.contentEquals(OGG_MAGIC) ->
                fromComments(OggCommentReader.read(source, MAX_OGG_LYRICS, 2 * MAX_OGG_LYRICS) { it in PLAIN_KEYS || it in SYNCED_KEYS })
            magic.size == 4 && magic[0] == 'I'.code.toByte() &&
                magic[1] == 'D'.code.toByte() && magic[2] == '3'.code.toByte() -> {
                val headerRest = source.read(Id3Tags.HEADER_SIZE - 4) ?: return null
                val header = magic + headerRest
                val tagLength = Id3Tags.tagLength(header) ?: return null
                if (tagLength <= header.size || tagLength > MAX_ID3_PREFIX) return null
                val body = source.read(tagLength - header.size) ?: return null
                Id3Tags.lyrics(header + body)?.let(::parse)
            }
            else -> null
        }
    }

    /** Adapts random access to the one-pass [GenreTags.ByteSource] the sequential parsers expect. */
    private class SequentialSource(private val source: RandomAccessSource) : GenreTags.ByteSource {
        private var position = 0L

        override fun read(count: Int): ByteArray? {
            val bytes = source.read(position, count) ?: return null
            position += count
            return bytes
        }

        override fun readUpTo(count: Int): ByteArray {
            val available = (source.length - position).coerceIn(0L, count.toLong()).toInt()
            val bytes = source.read(position, available) ?: return ByteArray(0)
            position += bytes.size
            return bytes
        }

        override fun skip(count: Long): Boolean {
            if (position + count > source.length) return false
            position += count
            return true
        }
    }

    /**
     * Timed text wins whichever field holds it; otherwise the plain field, then whatever the
     * synced field says even without usable stamps.
     */
    internal fun fromComments(comments: List<Pair<String, String>>?): Lyrics? {
        if (comments == null) return null
        var plain: String? = null
        var synced: String? = null
        for ((key, value) in comments) {
            when (key.uppercase()) {
                in PLAIN_KEYS ->
                    if (plain == null) plain = value.trim().takeIf { it.isNotEmpty() }
                in SYNCED_KEYS ->
                    if (synced == null) synced = value.trim().takeIf { it.isNotEmpty() }
            }
        }
        val parsedSynced = synced?.let(::parse)
        val parsedPlain = plain?.let(::parse)
        return listOfNotNull(parsedSynced, parsedPlain).firstOrNull { it.synced }
            ?: parsedPlain
            ?: parsedSynced
    }

    /**
     * LRC or plain text into lines; null when nothing but ID tags and blanks remains. No more than [MAX_LINES]
     * lines and [MAX_TEXT] characters come of any text, a line counted once for each of its stamps: a file of line
     * breaks, or one long line under a thousand stamps, otherwise grows to many times its size. What is past the
     * limit is left out.
     */
    internal fun parse(value: String): Lyrics? {
        var offsetMs = 0L
        class Raw(val times: List<Long>, val text: String)
        val raws = ArrayList<Raw>()
        var linesLeft = MAX_LINES
        var textLeft = MAX_TEXT
        // Blank rows show as one at most (below); a run of them is not collected to be dropped there.
        fun afterBlank(): Boolean = raws.lastOrNull()?.let { it.times.isEmpty() && it.text.isEmpty() } ?: true
        // A byte-order mark a tag reader left at the start of the value is no character of the first line: with it
        // there, a first line that is a stamp or a tag was shown as text in brackets (trim() does not take it).
        for (rawLine in value.removePrefix("\uFEFF").lineSequence()) {
            val line = rawLine.trim()
            if (line.isEmpty() && afterBlank()) continue
            // Only what LRC itself names is a tag. A section header of plain lyrics has the same shape ("[Chorus:
            // Rihanna]", "[Intro: Dr. Dre]"), and is a line of the lyrics.
            val idTag = ID_TAG.matchEntire(line)?.takeIf { it.groupValues[1].lowercase() in LRC_ID_TAGS }
            if (idTag != null) {
                if (idTag.groupValues[1].equals("offset", ignoreCase = true)) {
                    offsetMs = idTag.groupValues[2].trim().toLongOrNull() ?: 0L
                }
                continue
            }
            val times = ArrayList<Long>(0)
            var cursor = 0
            while (true) {
                val hours = HOUR_STAMP.matchAt(line, cursor)
                val match = hours ?: TIMESTAMP.matchAt(line, cursor) ?: break
                if (times.size < linesLeft) times += if (hours != null) hourStampMs(hours) else stampMs(match)
                cursor = match.range.last + 1
                while (cursor < line.length && line[cursor].isWhitespace()) cursor++
            }
            // Retain one original string while scanning: repeated chorus stamps must not copy
            // the entire remaining suffix once per stamp (quadratic for large embedded tags).
            val text = INLINE_STAMP.replace(line.substring(cursor), "").trim()
            if (times.isEmpty() && text.isEmpty() && afterBlank()) continue
            val fits = if (text.isEmpty()) linesLeft else minOf(linesLeft, textLeft / text.length)
            val count = minOf(maxOf(times.size, 1), fits)
            if (count == 0) break
            raws += Raw(if (count < times.size) times.subList(0, count) else times, text)
            linesLeft -= count
            textLeft -= count * text.length
            if (linesLeft == 0) break
        }

        // Expand chorus stamps, keep unstamped lines beside the stamped line they follow, and
        // sort by time; LRC files are usually in order already, but a chorus written once with
        // three stamps is not.
        class Keyed(val line: LyricLine, val key: Long, val order: Int)
        val keyed = ArrayList<Keyed>()
        var lastKey = 0L
        for (raw in raws) {
            if (raw.times.isEmpty()) {
                keyed += Keyed(LyricLine(null, raw.text), lastKey, keyed.size)
            } else {
                for (time in raw.times) {
                    val shifted = when {
                        offsetMs >= time -> 0L
                        offsetMs < 0L && time > Long.MAX_VALUE + offsetMs -> Long.MAX_VALUE
                        else -> time - offsetMs
                    }
                    keyed += Keyed(LyricLine(shifted, raw.text), shifted, keyed.size)
                    // An out-of-order verse still owns the unstamped translation below it.
                    // Using the greatest timestamp seen so far attaches it to a later verse.
                    lastKey = shifted
                }
            }
        }
        val synced = keyed.any { it.line.timeMs != null }
        val ordered = if (synced) keyed.sortedWith(compareBy({ it.key }, { it.order })) else keyed
        val lines = ArrayList<LyricLine>()
        for (item in ordered) {
            val line = item.line
            // Blank unstamped rows are stanza breaks: at most one in a row, none at the edges.
            if (line.timeMs == null && line.text.isEmpty()) {
                if (lines.isNotEmpty() && lines.last().text.isNotEmpty()) lines += line
                continue
            }
            lines += line
        }
        while (lines.isNotEmpty() && lines.last().text.isEmpty() && lines.last().timeMs == null) {
            lines.removeAt(lines.lastIndex)
        }
        if (lines.none { it.text.isNotBlank() }) return null
        return Lyrics(lines)
    }

    private fun hourStampMs(match: MatchResult): Long =
        match.groupValues[1].toLong() * 3_600_000L +
            match.groupValues[2].toLong() * 60_000L +
            match.groupValues[3].toLong() * 1_000L +
            fractionMs(match.groupValues[4])

    private fun stampMs(match: MatchResult): Long =
        match.groupValues[1].toLong() * 60_000L + match.groupValues[2].toLong() * 1_000L + fractionMs(match.groupValues[3])

    private fun fractionMs(fraction: String): Long = when (fraction.length) {
        0 -> 0L
        1 -> fraction.toLong() * 100
        2 -> fraction.toLong() * 10
        else -> fraction.take(3).toLong()
    }

    /**
     * `[hh:mm:ss.xx]`, as tools that count hours write a long recording. Only with a decimal point or comma before the
     * fraction: three parts joined by colons alone are minutes, seconds and hundredths ([TIMESTAMP]).
     */
    private val HOUR_STAMP = Regex("""\[(\d{1,2}):(\d{1,2}):(\d{1,2})[.,](\d{1,3})\]""")

    /**
     * `[mm:ss.xx]`, `[mm:ss]`, `[mm:ss:xx]`, and `[mm:ss,xx]` as tools set to a decimal comma write it; minutes may
     * run past 99 in long recordings.
     */
    private val TIMESTAMP = Regex("""\[(\d{1,3}):(\d{1,2})(?:[.:,](\d{1,3}))?\]""")

    /** Enhanced-LRC word timing inside a line, with hours too (`<01:02:03.45>`), as [HOUR_STAMP] reads the line's. */
    private val INLINE_STAMP = Regex("""<\d{1,3}:\d{1,2}(?:[.:,]\d{1,3}){0,2}>""")

    /** A whole-line ID tag: `[ar:…]`, `[ti:…]`, `[by:@LosslessRobot]`, `[offset:+500]`. */
    private val ID_TAG = Regex("""^\[([A-Za-z#][A-Za-z0-9_#]*):([^\]]*)\]$""")

    /** The ID tags of LRC files and their common extensions; anything else in brackets with a colon is text. */
    private val LRC_ID_TAGS = setOf(
        "ar", "ti", "al", "au", "lr", "by", "re", "tool", "ve", "la", "length", "offset", "id", "key", "#",
    )

    private val FLAC_MAGIC = byteArrayOf(0x66, 0x4C, 0x61, 0x43)
    private val OGG_MAGIC = byteArrayOf(0x4F, 0x67, 0x67, 0x53)

    /** The Vorbis comments that hold lyrics, upper-cased. */
    private val PLAIN_KEYS = setOf("LYRICS", "UNSYNCEDLYRICS", "UNSYNCED LYRICS")
    private val SYNCED_KEYS = setOf("SYNCEDLYRICS", "SYNCED LYRICS")

    /** A line every four seconds for 22 hours; a song has a few hundred. */
    private const val MAX_LINES = 20_000

    /** The characters of all lines together: as many as the largest lyrics file ([SidecarLyrics.MAX_BYTES]) can hold. */
    private const val MAX_TEXT = SidecarLyrics.MAX_BYTES

    /** The longest lyrics read from an Ogg file: a megabyte, the bound of a FLAC file's whole comment block. */
    private const val MAX_OGG_LYRICS = 1 shl 20
    private const val MAX_ID3_PREFIX = 8 * 1024 * 1024
}
