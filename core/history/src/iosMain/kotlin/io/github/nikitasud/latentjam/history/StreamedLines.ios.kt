/*
 * Copyright (c) 2026 LatentJam Project
 * SPDX-License-Identifier: Apache-2.0
 */
package io.github.nikitasud.latentjam.history

import kotlinx.cinterop.ExperimentalForeignApi
import kotlinx.cinterop.addressOf
import kotlinx.cinterop.usePinned
import platform.posix.ENOENT
import platform.posix.errno
import platform.posix.fclose
import platform.posix.ferror
import platform.posix.fflush
import platform.posix.fileno
import platform.posix.fopen
import platform.posix.fread
import platform.posix.fsync
import platform.posix.fwrite
import platform.posix.remove
import platform.posix.rename

/**
 * Hands [consume] the lines of the file at [path] in order, reading it in pieces. As [storedLines] gives them: a carriage
 * return before the line feed is dropped, the last line needs no line feed (a write may have been cut short), bytes that
 * are no UTF-8 become U+FFFD. No file is no lines; a read that fails throws, the lines so far are not the whole file.
 */
@OptIn(ExperimentalForeignApi::class)
internal fun readFileLines(path: String, what: String, consume: (String) -> Unit) {
    val input = fopen(path, "rb") ?: run {
        check(errno == ENOENT) { "Could not open $what" }
        return
    }
    try {
        val buffer = ByteArray(STREAM_BYTES)
        var carry = ByteArray(0)
        buffer.usePinned { pinned ->
            while (true) {
                val count = fread(pinned.addressOf(0), 1u, STREAM_BYTES.toULong(), input).toInt()
                if (count < STREAM_BYTES) check(ferror(input) == 0) { "Could not read $what" }
                if (count == 0) break
                var from = 0
                for (at in 0 until count) {
                    if (buffer[at] != LINE_FEED) continue
                    val line = if (carry.isEmpty()) buffer.decodeToString(from, at) else (carry + buffer.copyOfRange(from, at)).decodeToString()
                    if (carry.isNotEmpty()) carry = ByteArray(0)
                    from = at + 1
                    consume(line.removeSuffix("\r"))
                }
                if (from < count) carry += buffer.copyOfRange(from, count)
            }
        }
        if (carry.isNotEmpty()) consume(carry.decodeToString().removeSuffix("\r"))
    } finally {
        fclose(input)
    }
}

/**
 * Makes [lines], each ended by a line feed, the content of the file at [path], writing them as they are asked for. They go
 * to a file beside it that takes its place once it is whole and on storage: a failure leaves the old file as it was.
 */
@OptIn(ExperimentalForeignApi::class)
internal fun replaceFileLines(path: String, lines: List<String>, what: String) {
    val temporary = "$path.tmp"
    var replaced = false
    try {
        val output = fopen(temporary, "wb") ?: error("Could not write $what")
        var open = true
        try {
            val pending = StringBuilder()
            fun flush() {
                if (pending.isEmpty()) return
                val bytes = pending.toString().encodeToByteArray()
                pending.clear()
                val written = bytes.usePinned { fwrite(it.addressOf(0), 1u, bytes.size.toULong(), output) }
                check(written == bytes.size.toULong()) { "Could not write $what" }
            }
            for (line in lines) {
                pending.append(line).append('\n')
                if (pending.length >= STREAM_BYTES) flush()
            }
            flush()
            check(fflush(output) == 0 && fsync(fileno(output)) == 0) { "Could not write $what" }
            open = false
            check(fclose(output) == 0) { "Could not write $what" }
        } finally {
            if (open) fclose(output)
        }
        check(rename(temporary, path) == 0) { "Could not write $what" }
        replaced = true
    } finally {
        if (!replaced) remove(temporary)
    }
}

private const val STREAM_BYTES = 64 * 1024
private const val LINE_FEED = '\n'.code.toByte()
