/*
 * Copyright (c) 2026 LatentJam Project
 * SPDX-License-Identifier: Apache-2.0
 */
package io.github.nikitasud.latentjam.app

import io.github.nikitasud.latentjam.library.IosPrivateFiles

/**
 * A rebuildable payload with a line per song, in a file of its own as on Android. NSUserDefaults takes a text of
 * 4 MiB or more without an error and has nothing after the next launch; the loudness of some thousand songs is that long.
 *
 * The value NSUserDefaults kept until now is read while there is no file, and removed once the first one is written.
 */
internal class IosPayloadFile(
    private val name: String,
    private val files: IosPrivateFiles?,
    private val readLegacy: () -> String?,
    private val removeLegacy: () -> Unit,
) {
    /** A file that cannot be read is no payload: the caller rebuilds it. */
    fun read(): String? {
        val bytes = try {
            files?.read(name)
        } catch (_: Exception) {
            return null
        }
        return bytes?.decodeToString() ?: readLegacy()
    }

    fun write(payload: String) {
        val hasLegacy = readLegacy() != null
        checkNotNull(files) { "no place for $name" }.write(name, payload.encodeToByteArray(), durable = hasLegacy)
        if (hasLegacy) removeLegacy()
    }
}

/**
 * A text that is short for nearly everyone and is kept in NSUserDefaults, beside the values it belongs to, and in a
 * file of its own when it is too long for it: a queue of ten thousand songs names as many paths.
 */
internal class IosLongText(
    private val name: String,
    private val files: IosPrivateFiles?,
    private val readShort: () -> String?,
    private val writeShort: (String?) -> Unit,
) {
    fun read(): String? = readShort() ?: try {
        files?.read(name)?.decodeToString()
    } catch (_: Exception) {
        null
    }

    fun write(text: String?) {
        if (text != null && text.length > SHORT_LENGTH) {
            val written = try {
                files?.write(name, text.encodeToByteArray())
                files != null
            } catch (_: Exception) {
                false
            }
            // Where the file cannot be written, an earlier text would bring back another queue.
            writeShort(null)
            if (!written) deleteFile()
        } else {
            writeShort(text)
            deleteFile()
        }
    }

    private fun deleteFile() {
        try {
            files?.delete(name)
        } catch (_: Exception) {
            // The short text, where there is one, is read first.
        }
    }

    internal companion object {
        /** NSUserDefaults drops a text of 4 MiB, which may hold two bytes for each of these. */
        const val SHORT_LENGTH = 500_000
    }
}
