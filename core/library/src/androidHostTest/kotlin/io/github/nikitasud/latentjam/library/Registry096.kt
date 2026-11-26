/*
 * Copyright (c) 2026 LatentJam Project
 * SPDX-License-Identifier: Apache-2.0
 */
package io.github.nikitasud.latentjam.library

import io.github.nikitasud.latentjam.library.tags.TrackIdentityTags
import io.github.nikitasud.latentjam.smart.PayloadHex
import java.io.BufferedReader
import java.io.IOException
import java.io.Reader
import java.io.StringReader
import java.io.StringWriter
import java.io.Writer
import java.security.MessageDigest

/**
 * The identity registry's reader and writer as release 0.9.6 shipped them (tag v0.9.6, AndroidTrackIdentities.kt:
 * `line`, `encode`, `decode`), copied and never edited. A listener may go back to 0.9.6, and app data restored from
 * a backup may be older or newer than the app: whatever a later build stores must pass through this code unharmed.
 * The tests that say so run a later build's file through it.
 */
internal object Registry096 {
    data class Entry(
        val id: String,
        val source: String,
        val volume: String,
        val extension: String,
        private val durationValue: Long,
        val revision: Revision,
        val checked: Revision?,
        val tags: TrackIdentityTags?,
    ) {
        val duration: Long? get() = durationValue.takeIf { it != NO_DURATION }
    }

    fun read(payload: String): Map<String, Entry> = decode(StringReader(payload)) { it }

    fun write(entries: Collection<Entry>): String = StringWriter().also { encode(entries, it) }.toString()

    /** [payload] as 0.9.6 writes it back after reading it: what a downgrade leaves on storage. */
    fun rewritten(payload: String): String = write(read(payload).values)

    private const val HEADER = "latentjam-track-identities-v1"
    private const val NO_DURATION = Long.MIN_VALUE
    private const val HEX_DIGITS = "0123456789abcdef"

    private fun line(it: Entry): String = buildString {
        val fields = arrayOf(it.id, it.source, it.volume, it.extension, it.duration?.toString().orEmpty(),
            it.revision.toString(), it.checked?.toString().orEmpty(), if (it.tags != null) "1" else "0",
            it.tags?.releaseTrack.orEmpty(), it.tags?.recording.orEmpty())
        for ((index, field) in fields.withIndex()) {
            if (index > 0) append('|')
            append(PayloadHex.encode(field))
        }
    }

    private fun hexDigest(digest: MessageDigest): String {
        val bytes = digest.digest()
        val out = CharArray(bytes.size * 2)
        for (index in bytes.indices) {
            val byte = bytes[index].toInt() and 255
            out[index * 2] = HEX_DIGITS[byte ushr 4]
            out[index * 2 + 1] = HEX_DIGITS[byte and 15]
        }
        return out.concatToString()
    }

    private fun encode(values: Collection<Entry>, writer: Writer) {
        val sorted = values.sortedBy { it.id }
        val digest = MessageDigest.getInstance("SHA-256")
        for ((index, entry) in sorted.withIndex()) {
            if (index > 0) digest.update('\n'.code.toByte())
            digest.update(line(entry).encodeToByteArray())
        }
        writer.write(HEADER)
        writer.write("\n")
        writer.write(hexDigest(digest))
        writer.write("\n")
        for ((index, entry) in sorted.withIndex()) {
            if (index > 0) writer.write("\n")
            writer.write(line(entry))
        }
    }

    private fun decode(reader: Reader, shared: (String) -> String): MutableMap<String, Entry> {
        val input = if (reader is BufferedReader) reader else BufferedReader(reader, 16 * 1024)
        val digest = MessageDigest.getInstance("SHA-256")
        val result = LinkedHashMap<String, Entry>()
        val sources = HashSet<String>()
        val line = StringBuilder()
        var header: String? = null
        var expected: String? = null
        fun field(start: Int, end: Int): String =
            PayloadHex.decode(line, start, end) ?: throw IOException("Invalid identity field")
        fun entry() {
            digest.update(line.toString().encodeToByteArray())
            if (line.isEmpty()) return
            val fields = ArrayList<String>(10)
            var start = 0
            for (index in 0..line.length) {
                if (index == line.length || line[index] == '|') {
                    fields += field(start, index)
                    start = index + 1
                }
            }
            if (fields.size != 10 || fields[0].isEmpty() || fields[0] in result ||
                (fields[1].isNotEmpty() && !sources.add(fields[1]))) throw IOException("Invalid identity registry")
            val tags = if (fields[7] == "1") TrackIdentityTags(
                fields[8].ifEmpty { null }, fields[9].ifEmpty { null },
            ) else null
            val revision = Revision.of(fields[5])
            val checked = if (tags == null) null else if (fields[6] == fields[5]) revision else Revision.of(fields[6])
            result[fields[0]] = Entry(fields[0], fields[1], shared(fields[2]), shared(fields[3]),
                fields[4].toLongOrNull() ?: NO_DURATION, revision, checked, tags)
        }
        while (true) {
            val char = input.read()
            if (char < 0) break
            if (char != '\n'.code) {
                line.append(char.toChar())
                continue
            }
            when {
                header == null -> header = line.toString()
                expected == null -> expected = line.toString()
                else -> {
                    entry()
                    digest.update('\n'.code.toByte())
                }
            }
            line.setLength(0)
        }
        if (expected == null) throw IOException("Unreadable track identity registry; preserving the original")
        entry()
        if (header != HEADER || hexDigest(digest) != expected) {
            throw IOException("Unreadable track identity registry; preserving the original")
        }
        return result
    }
}
