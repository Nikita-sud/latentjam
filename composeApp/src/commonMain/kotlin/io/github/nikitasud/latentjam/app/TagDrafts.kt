/*
 * Copyright (c) 2026 LatentJam Project
 * SPDX-License-Identifier: Apache-2.0
 */
package io.github.nikitasud.latentjam.app

import kotlin.uuid.ExperimentalUuidApi
import kotlin.uuid.Uuid

/**
 * The most characters one form, or one save's edits, puts into the saved state. A Bundle takes two
 * bytes for each, and past about half a megabyte in all Android ends an app that is only being left.
 * A song's lyrics are a few thousand characters; the text of an audiobook is hundreds of thousands.
 */
internal const val SAVED_TEXT_LIMIT = 16_000

internal fun outgrowsSavedState(texts: List<String?>): Boolean = texts.sumOf { (it?.length ?: 0).toLong() } > SAVED_TEXT_LIMIT

/** App-private files for what an open tag editor holds and the saved state cannot. */
internal interface TagDraftFiles {
    fun write(name: String, bytes: ByteArray)
    fun read(name: String): ByteArray?
    fun delete(name: String)
}

/** Null where the saved state has no size limit and never leaves the process (iOS). */
internal expect val tagDraftFiles: TagDraftFiles?

/** A draft no editor came back for (the process died with it open) is deleted after this long. */
internal const val TAG_DRAFT_STALE_MS = 24L * 60 * 60 * 1000

private val TAG_DRAFT_NAME = Regex("[0-9a-f-]{36}")

/**
 * One form's way through the saved state. Texts within [SAVED_TEXT_LIMIT] go into it as they are;
 * longer ones go into a file of [files] as the state is taken, and the state holds the file's name.
 * That write is on the caller's thread: it must be done before the process may be ended.
 *
 * The file is deleted by [forget], when the editor is left for good, and not when its composition
 * goes: a rotation takes that away too, and reads the file right after.
 */
@OptIn(ExperimentalUuidApi::class)
internal class TagDraft(private val files: TagDraftFiles?) {
    private var name = Uuid.random().toString()
    private var written = false

    /** What to save for [texts]; empty, which restores as nothing, when they could not be kept. */
    fun save(texts: List<String>): List<String> {
        if (files == null || !outgrowsSavedState(texts)) return texts
        return try {
            written = true
            files.write(name, encodeTagWriteKeys(texts))
            listOf(IN_FILE, name)
        } catch (_: Throwable) {
            // No room, or no memory for the copy: the editor then opens from the music file again.
            emptyList()
        }
    }

    /** The texts [save] was given; empty when their file is gone or damaged. */
    fun restore(saved: List<String>): List<String> {
        if (saved.size != 2 || saved[0] != IN_FILE) return saved
        val kept = saved[1].takeIf(TAG_DRAFT_NAME::matches) ?: return emptyList()
        name = kept
        written = true
        return try {
            files?.read(kept)?.let(::decodeTagWriteKeys).orEmpty()
        } catch (_: Throwable) {
            emptyList()
        }
    }

    fun forget() {
        if (!written) return
        written = false
        files?.delete(name)
    }

    private companion object {
        const val IN_FILE = "in-file"
    }
}
