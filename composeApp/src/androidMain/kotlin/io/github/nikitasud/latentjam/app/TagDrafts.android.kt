/*
 * Copyright (c) 2026 LatentJam Project
 * SPDX-License-Identifier: Apache-2.0
 */
package io.github.nikitasud.latentjam.app

import java.io.File
import java.io.IOException

internal actual val tagDraftFiles: TagDraftFiles? = object : TagDraftFiles {
    override fun write(name: String, bytes: ByteArray) = store().write(name, bytes)
    override fun read(name: String): ByteArray? = store().read(name)
    override fun delete(name: String) = store().delete(name)
}

/** Deletes the drafts no editor came back for. Off the main thread. */
internal fun pruneStaleTagDrafts() = store().prune(System.currentTimeMillis() - TAG_DRAFT_STALE_MS)

/** Beside the tag saves' own files, which no backup takes either: a draft means nothing on another phone. */
private fun store() = TagDraftDirectory(File(AndroidAppContext.value.noBackupFilesDir, "tag-drafts"))

/** [TagDraftFiles] in one directory. */
internal class TagDraftDirectory(private val directory: File) : TagDraftFiles {
    override fun write(name: String, bytes: ByteArray) {
        directory.mkdirs()
        val partial = File(directory, "$name.partial")
        try {
            partial.writeBytes(bytes)
            // Whole or not at all: a rename within one directory replaces the older draft.
            if (!partial.renameTo(File(directory, name))) throw IOException("cannot keep $name")
        } catch (failure: Throwable) {
            partial.delete()
            throw failure
        }
    }

    override fun read(name: String): ByteArray? = File(directory, name).takeIf { it.isFile }?.readBytes()

    override fun delete(name: String) {
        File(directory, name).delete()
    }

    fun prune(before: Long) {
        directory.listFiles()?.forEach { if (it.isFile && it.lastModified() < before) it.delete() }
    }
}
