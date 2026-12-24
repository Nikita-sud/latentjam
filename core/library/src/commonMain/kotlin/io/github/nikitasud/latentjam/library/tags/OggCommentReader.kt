/*
 * Copyright (c) 2026 LatentJam Project
 * SPDX-License-Identifier: Apache-2.0
 */
package io.github.nikitasud.latentjam.library.tags

/**
 * The comments of an Ogg stream (Opus or Vorbis) for readers that change nothing, wherever in the
 * header they lie.
 *
 * An Ogg cover is one of the comments, as base64 text, and any tool may write it first. So the
 * comment packet is followed page by page and entry by entry, and an entry nobody asked for (the
 * cover above all) is passed over by its length: its pages are skipped unread. What is held at any
 * moment is one page (64 KiB at most) and the entries asked for, whose size is bounded too.
 *
 * More forgiving than [OggTagCodec], which must be able to write the header back: checksums and
 * page numbers are not checked, pages of other streams in between are passed over, and a header that
 * is cut short gives what came before the cut, marked [GenreTags.INCOMPLETE]. Of a chained file only
 * the first link is read.
 */
internal object OggCommentReader {

    /** How far into the file the comment header may start: the first pages of every stream come before it. */
    private const val MAX_SEARCH_BYTES = 512L * 1024

    /** The tag codec's own bound of a header ([OggTagCodec]); no real cover comes near it. */
    private const val MAX_HEADER_BYTES = 64L shl 20

    /** Pages looked at in all, those of other streams included: a file of empty pages must have an end. */
    private const val MAX_PAGES = 1 shl 16
    private const val MAX_COMMENTS = 512L

    /** A field name is read for this many bytes; one that is longer names nothing the app knows. */
    private const val MAX_KEY_BYTES = 256

    /** Embedded pictures: `METADATA_BLOCK_PICTURE`, and the older fields some tools still write. */
    private val PICTURES = setOf("METADATA_BLOCK_PICTURE", "COVERART", "COVERARTMIME")

    private val MARKERS = listOf("OpusTags".encodeToByteArray(), byteArrayOf(3) + "vorbis".encodeToByteArray())

    /**
     * The entries whose upper-cased name [wanted] takes, in file order, never a picture's; null when
     * no comment header is found. [source] stands after the four bytes "OggS" that open the file.
     *
     * An entry longer than [maxEntryBytes] is passed over like one not asked for. When the entries
     * together would pass [maxTotalBytes], the ones that no longer fit are passed over and the list
     * is marked [GenreTags.INCOMPLETE], as it is when the header is cut short.
     */
    fun read(
        source: GenreTags.ByteSource,
        maxEntryBytes: Int,
        maxTotalBytes: Int,
        wanted: (key: String) -> Boolean = { true },
    ): List<Pair<String, String>>? {
        val packet = findComments(Pages(source)) ?: return null
        val vendor = packet.le32() ?: return null
        if (!packet.skip(vendor)) return null
        val count = packet.le32() ?: return null
        if (count > MAX_COMMENTS) return null
        val entries = ArrayList<Pair<String, String>>()
        var left = maxTotalBytes
        var complete = true
        for (i in 0 until count) {
            val length = packet.le32()
            val head = length?.let { packet.read(minOf(it, MAX_KEY_BYTES.toLong()).toInt()) }
            if (length == null || head == null) {
                complete = false
                break
            }
            val rest = length - head.size
            val equals = head.indexOf('='.code.toByte())
            val key = if (equals > 0) head.decodeToString(0, equals) else null
            val takes = key != null && length <= maxEntryBytes && key.uppercase().let { it !in PICTURES && wanted(it) }
            if (key != null && takes && length <= left) {
                val tail = packet.read(rest.toInt())
                if (tail == null) {
                    complete = false
                    break
                }
                left -= length.toInt()
                entries += key to (if (tail.isEmpty()) head else head + tail).decodeToString(equals + 1)
            } else {
                if (takes) complete = false
                if (!packet.skip(rest)) {
                    complete = false
                    break
                }
            }
        }
        if (!complete) entries += GenreTags.INCOMPLETE to ""
        return entries
    }

    /** The first comment packet in the file, just past its marker. A packet that opens with one starts on some page. */
    private fun findComments(pages: Pages): Packet? {
        while (pages.bytes < MAX_SEARCH_BYTES && pages.next()) {
            val payload = pages.payload()
            var segment = 0
            var start = 0
            // The page may open with the end of a packet from the page before.
            if (pages.continues) {
                while (segment < pages.segments) {
                    val value = pages.lacing(segment++)
                    start += value
                    if (value < 255) break
                }
            }
            while (segment < pages.segments && start < payload.size) {
                val marker = MARKERS.firstOrNull { payload.startsWith(it, start) }
                if (marker != null) return Packet(pages, segment, start).takeIf { it.skip(marker.size.toLong()) }
                while (segment < pages.segments) {
                    val value = pages.lacing(segment++)
                    start += value
                    if (value < 255) break
                }
            }
        }
        return null
    }

    private fun ByteArray.startsWith(prefix: ByteArray, at: Int): Boolean =
        size - at >= prefix.size && prefix.indices.all { this[at + it] == prefix[it] }

    /** The pages one after another, their payloads loaded only when asked for. */
    private class Pages(private val source: GenreTags.ByteSource) {
        private var header = ByteArray(OggPages.HEADER_SIZE)
        private var table = ByteArray(0)
        private var loaded: ByteArray? = null
        private var pages = 0

        /** Bytes of the file passed so far, the current page included. */
        var bytes = 0L
            private set
        var payloadSize = 0
            private set
        val serial: Int get() = OggPages.le32(header, 14)
        val continues: Boolean get() = header[5].toInt() and 1 != 0
        val segments: Int get() = table.size

        fun lacing(segment: Int): Int = table[segment].toInt() and 0xFF

        /** Moves to the next page; false when there is none, or the walk has gone on for too long. */
        fun next(): Boolean {
            if (pages >= MAX_PAGES || bytes >= MAX_HEADER_BYTES) return false
            if (pages > 0 && loaded == null && !source.skip(payloadSize.toLong())) return false
            // The caller has read the first page's "OggS" already.
            val magic = if (pages == 0) MAGIC else source.read(MAGIC.size) ?: return false
            if (!magic.contentEquals(MAGIC)) return false
            val rest = source.read(OggPages.HEADER_SIZE - MAGIC.size) ?: return false
            header = magic + rest
            table = source.read(header[26].toInt() and 0xFF) ?: return false
            payloadSize = table.sumOf { it.toInt() and 0xFF }
            loaded = null
            pages++
            bytes += OggPages.HEADER_SIZE + table.size + payloadSize
            return true
        }

        /** The current page's payload; shorter than [payloadSize] when the file ends inside it. */
        fun payload(): ByteArray = loaded ?: source.readUpTo(payloadSize).also { loaded = it }
    }

    /** One packet, read front to back across the pages of its own stream. */
    private class Packet(private val pages: Pages, segment: Int, private var at: Int) {
        private val serial = pages.serial

        /** Bytes of the packet still ahead on the current page, and whether it ends there. */
        private var left = 0
        private var closed = false

        init {
            measure(segment)
        }

        private fun measure(from: Int) {
            left = 0
            closed = false
            var segment = from
            while (segment < pages.segments && !closed) {
                val value = pages.lacing(segment++)
                left += value
                closed = value < 255
            }
        }

        /** Makes sure a byte of the packet is ahead; false at its end, or where the stream breaks off. */
        private fun advance(): Boolean {
            while (left == 0) {
                if (closed) return false
                do {
                    if (!pages.next()) return false
                } while (pages.serial != serial)
                if (!pages.continues) {
                    closed = true
                    return false
                }
                at = 0
                measure(0)
            }
            return true
        }

        fun read(count: Int): ByteArray? {
            val out = ByteArray(count)
            var done = 0
            while (done < count) {
                if (!advance()) return null
                val take = minOf(left, count - done)
                val payload = pages.payload()
                if (at + take > payload.size) return null
                payload.copyInto(out, done, at, at + take)
                done += take
                at += take
                left -= take
            }
            return out
        }

        fun skip(count: Long): Boolean {
            var remaining = count
            while (remaining > 0) {
                if (!advance()) return false
                val take = minOf(left.toLong(), remaining).toInt()
                remaining -= take
                at += take
                left -= take
            }
            return true
        }

        fun le32(): Long? = read(4)?.let { OggPages.le32(it, 0).toLong() and 0xFFFFFFFFL }
    }

    private val MAGIC = "OggS".encodeToByteArray()
}
