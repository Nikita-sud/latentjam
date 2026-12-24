/*
 * Copyright (c) 2026 LatentJam Project
 * SPDX-License-Identifier: Apache-2.0
 */
package io.github.nikitasud.latentjam.library.tags

/**
 * Whether an MP4 file names an album (`©alb`), and the lists it stores as several values, read with
 * positional reads of box headers only.
 *
 * MediaStore files a song without an album under its folder's name (issue #12), and the one-pass
 * facts reader has no MP4 path, so this answers that one question for M4A files. It walks
 * `moov` → (`udta` →) `meta` → `ilst` → `©alb` → `data` and skips every other box by its size: the
 * cover (`covr`) and the sample tables are never read, whatever their size.
 *
 * Of a genre or artist stored as several `data` boxes the system scanner keeps one, while the tag
 * editor shows and saves them all, so the library reads those from here. A field with one value is
 * left to the scanner, which reads it whole.
 */
internal object Mp4AlbumProbe {
    /** Boxes looked at per level; a real file has a handful, a corrupt one must not loop. */
    private const val MAX_BOXES = 4_096
    private const val MAX_ALBUM_BYTES = 4 * 1024
    private const val DATA_UTF8 = 1L
    private const val DATA_UTF16 = 2L

    /** Values of one file's lists that are read; the facts keep fewer still. */
    private const val MAX_VALUES = 64

    /** A day: longer is a broken header, not a track. */
    private const val MAX_DURATION_MS = 24L * 60 * 60 * 1000

    /**
     * [EmbeddedTagFacts] with only [EmbeddedTagFacts.album], the length and the fields stored as lists
     * set; its album is null when the file is well-formed and names none. Null when [source] is not MP4 or its boxes cannot be followed:
     * not knowing must not read as "no album".
     */
    fun read(source: RandomAccessSource): EmbeddedTagFacts? = try {
        // A movie header that cannot be followed costs the length only: the album answer stands as it did.
        album(source)?.let { facts ->
            val length = try { durationMs(source) } catch (_: Malformed) { null }
            val lists = try { lists(source) } catch (_: Malformed) { EmbeddedTagFacts() }
            facts.copy(
                durationMs = length,
                genres = lists.genres,
                artists = lists.artists,
                albumArtist = lists.albumArtist,
            )
        }
    } catch (_: Malformed) {
        null
    }

    /**
     * The movie's length from `moov/mvhd`, or null when the header gives none (no box, a zero timescale, the
     * "unknown" all-ones duration of a fragmented file).
     */
    private fun durationMs(source: RandomAccessSource): Long? {
        val moov = child(source, 0, source.length, "moov") ?: return null
        val mvhd = child(source, moov.body, moov.end, "mvhd") ?: return null
        val version = (source.read(mvhd.body, 1) ?: throw Malformed)[0].toInt()
        // Version and flags, then creation and modification times (four bytes each, eight in version 1), the
        // timescale, and the duration (four bytes, eight in version 1).
        val (timescale, duration) = if (version == 1) {
            if (mvhd.end - mvhd.body < 32) throw Malformed
            val fields = source.read(mvhd.body + 20, 12) ?: throw Malformed
            fields.u32(0) to ((fields.u32(4) shl 32) or fields.u32(8))
        } else {
            if (mvhd.end - mvhd.body < 20) throw Malformed
            val fields = source.read(mvhd.body + 12, 8) ?: throw Malformed
            fields.u32(0) to fields.u32(4).let { if (it == 0xFFFFFFFFL) -1L else it }
        }
        if (timescale <= 0L || duration <= 0L) return null
        // Seconds first: duration times a thousand overflows for a long file with a fine timescale.
        val ms = duration / timescale * 1000 + duration % timescale * 1000 / timescale
        return ms.takeIf { it in 1..MAX_DURATION_MS }
    }

    /** The fields of [LISTS] that hold several values, as the facts of any other container; empty for all others. */
    private fun lists(source: RandomAccessSource): EmbeddedTagFacts {
        val moov = child(source, 0, source.length, "moov") ?: return EmbeddedTagFacts()
        val metas = listOfNotNull(
            child(source, moov.body, moov.end, "udta")?.let { child(source, it.body, it.end, "meta") },
            child(source, moov.body, moov.end, "meta"),
        )
        val ilst = metas.firstNotNullOfOrNull { child(source, metaBody(source, it), it.end, "ilst") } ?: return EmbeddedTagFacts()
        val values = ArrayList<Pair<String, String>>()
        var looked = 0
        var position = ilst.body
        while (values.size < MAX_VALUES) {
            val item = child(source, position, ilst.end, LISTS.keys) ?: break
            var at = item.body
            while (values.size < MAX_VALUES) {
                if (++looked > MAX_BOXES) throw Malformed
                val data = child(source, at, item.end, "data") ?: break
                val type = (source.read(data.body, 4) ?: throw Malformed).u32(0) and 0xFFFFFF
                if (type == DATA_UTF8) {
                    text(source, data.body + 8, data.end) { it.decodeToString() }?.let { values += LISTS.getValue(item.type) to it }
                }
                at = data.end
            }
            position = item.end
        }
        return TagFacts.fromComments(values.filter { (key, _) -> values.count { it.first == key } > 1 })
    }

    private fun album(source: RandomAccessSource): EmbeddedTagFacts? {
        val head = source.read(0, 8) ?: return null
        if (head.ascii(4) != "ftyp") return null
        val moov = child(source, 0, source.length, "moov") ?: return null
        val udta = child(source, moov.body, moov.end, "udta")
        val metas = listOfNotNull(
            udta?.let { child(source, it.body, it.end, "meta") },
            child(source, moov.body, moov.end, "meta"),
        )
        for (meta in metas) {
            val ilst = child(source, metaBody(source, meta), meta.end, "ilst") ?: continue
            val item = child(source, ilst.body, ilst.end, ALBUM) ?: continue
            // The first `data` that holds text: a blank one before it is no album.
            var position = item.body
            while (true) {
                val data = child(source, position, item.end, "data") ?: break
                // A data box's payload starts with a type indicator and a locale, four bytes each.
                val text = text(source, data.body + 8, data.end) { bytes ->
                    // The well-known type: the low 24 bits of the indicator; 1 is UTF-8, 2 UTF-16BE.
                    val type = (source.read(data.body, 4) ?: throw Malformed).u32(0) and 0xFFFFFF
                    if (type == DATA_UTF16) utf16(bytes) else bytes.decodeToString()
                }
                if (text != null) return EmbeddedTagFacts(album = text)
                position = data.end
            }
        }
        // 3GPP's own album box, which the system scanner reads too: version and flags, a language
        // code, then the title.
        udta?.let { child(source, it.body, it.end, "albm") }?.let { albm ->
            text(source, albm.body + 6, albm.end) { it.decodeToString().trimEnd('\u0000') }
                ?.let { return EmbeddedTagFacts(album = it) }
        }
        // Well-formed, and no album anywhere the system scanner would look: the file names none.
        return EmbeddedTagFacts()
    }

    /** The trimmed text from [start] to [end] (bounded), or null when blank. */
    private fun text(source: RandomAccessSource, start: Long, end: Long, decode: (ByteArray) -> String): String? {
        val count = (end - start).coerceIn(0, MAX_ALBUM_BYTES.toLong()).toInt()
        val bytes = source.read(start, count) ?: throw Malformed
        return decode(bytes).trim().takeIf { it.isNotEmpty() }
    }

    /** A box that runs past its parent or the file: the structure cannot be followed. */
    private object Malformed : Exception()

    private class Box(val type: String, val body: Long, val end: Long)

    /**
     * The first box of [type] directly inside [start] until [end]; null when there is none. A box
     * that does not fit its parent throws [Malformed].
     */
    private fun child(source: RandomAccessSource, start: Long, end: Long, type: String): Box? =
        child(source, start, end, setOf(type))

    /** [child], for the first box of any of [types]. */
    private fun child(source: RandomAccessSource, start: Long, end: Long, types: Set<String>): Box? {
        var position = start
        repeat(MAX_BOXES) {
            if (position == end) return null
            // Fewer than a header's bytes left: QuickTime ends `udta` with a four-byte zero
            // terminator, so trailing zeros are the box's end; anything else is a broken box.
            if (position + 8 > end) {
                val rest = source.read(position, (end - position).toInt()) ?: throw Malformed
                if (rest.all { it == 0.toByte() }) return null
                throw Malformed
            }
            val header = source.read(position, 8) ?: throw Malformed
            val size32 = header.u32(0)
            val (headerSize, size) = when (size32) {
                0L -> 8L to end - position
                1L -> {
                    val large = source.read(position + 8, 8) ?: throw Malformed
                    16L to ((large.u32(0) shl 32) or large.u32(4))
                }
                else -> 8L to size32
            }
            if (size < headerSize || size > end - position) throw Malformed
            val type = header.ascii(4)
            if (type in types) return Box(type, position + headerSize, position + size)
            position += size
        }
        throw Malformed
    }

    /**
     * Where a `meta` box's children start: ISO `meta` is a full box with four bytes of version and
     * flags first, while QuickTime's has its `hdlr` right away.
     */
    private fun metaBody(source: RandomAccessSource, meta: Box): Long {
        val peek = source.read(meta.body, 8) ?: throw Malformed
        return if (peek.ascii(4) == "hdlr") meta.body else meta.body + 4
    }

    private fun ByteArray.u32(at: Int): Long =
        ((this[at].toLong() and 0xFF) shl 24) or ((this[at + 1].toLong() and 0xFF) shl 16) or
            ((this[at + 2].toLong() and 0xFF) shl 8) or (this[at + 3].toLong() and 0xFF)

    private fun ByteArray.ascii(at: Int): String = CharArray(4) { (this[at + it].toInt() and 0xFF).toChar() }.concatToString()

    private fun utf16(bytes: ByteArray): String =
        CharArray(bytes.size / 2) { (((bytes[2 * it].toInt() and 0xFF) shl 8) or (bytes[2 * it + 1].toInt() and 0xFF)).toChar() }
            .concatToString()

    private const val ALBUM = "©alb"

    /** The items that may be lists, by the name the facts know each field by. */
    private val LISTS = mapOf("©gen" to "GENRE", "©ART" to "ARTIST", "aART" to "ALBUMARTIST")
}
