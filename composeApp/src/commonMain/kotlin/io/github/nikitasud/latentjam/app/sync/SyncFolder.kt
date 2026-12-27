/*
 * Copyright (c) 2026 LatentJam Project
 * SPDX-License-Identifier: Apache-2.0
 */
package io.github.nikitasud.latentjam.app.sync

/** A file in the folder the listener chose. */
internal data class SyncFolderFile(val name: String, val size: Long, val modifiedMs: Long)

/** The folder the listener chose. Every call may take long and throws [SyncFolderException] when the folder is no use. */
internal interface SyncFolder {
    suspend fun files(): List<SyncFolderFile>

    /** Hands over the lines of [name] until [line] returns false. */
    suspend fun read(name: String, line: (String) -> Boolean)

    /** Makes [lines] the whole content of [name]. A failure may leave the file cut short, but never removes it. */
    suspend fun write(name: String, lines: Sequence<String>)

    suspend fun delete(name: String)

    /** Removes every file [own] says is this device's, also what is not listed. Throws when one stays. */
    suspend fun deleteAll(own: (name: String) -> Boolean) {
        for (file in files()) if (own(file.name)) delete(file.name)
    }
}

internal enum class SyncProblem {
    /** The system no longer lets the app into the folder: it has to be chosen again. */
    NO_ACCESS,

    /** The folder is not there: deleted, moved, or on a card that is out. */
    FOLDER_MISSING,

    /** The folder is there, but reading or writing failed. */
    FAILED,

    /** The music library has no songs yet, so nothing can be taken over. */
    NO_LIBRARY,

    /** A file was written by a later version of the app. */
    LATER_VERSION,
}

internal class SyncFolderException(val problem: SyncProblem, cause: Throwable? = null) :
    Exception("The sync folder is no use: $problem", cause)
