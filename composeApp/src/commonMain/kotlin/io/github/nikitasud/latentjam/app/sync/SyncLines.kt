/*
 * Copyright (c) 2026 LatentJam Project
 * SPDX-License-Identifier: Apache-2.0
 */
package io.github.nikitasud.latentjam.app.sync

/**
 * Cuts the bytes of a file into lines as they are read. A file in the folder may be anything: one without a line feed
 * is given up at [LONGEST] bytes instead of filling the memory.
 */
internal class SyncLines(private val line: (String) -> Boolean) {
    private var open = ByteArray(0)

    /** False once the reader wants no more lines. */
    fun accept(bytes: ByteArray, count: Int): Boolean {
        var from = 0
        for (at in 0 until count) {
            if (bytes[at] != LINE_FEED) continue
            val text = if (open.isEmpty()) bytes.decodeToString(from, at) else (open + bytes.copyOfRange(from, at)).decodeToString()
            open = ByteArray(0)
            from = at + 1
            if (!line(text)) return false
        }
        if (from < count) {
            if (open.size + count - from > LONGEST) throw SyncFormatException("line too long")
            open += bytes.copyOfRange(from, count)
        }
        return true
    }

    fun end() {
        if (open.isNotEmpty()) line(open.decodeToString())
    }

    private companion object {
        const val LINE_FEED = '\n'.code.toByte()
        const val LONGEST = 256 * 1024
    }
}
