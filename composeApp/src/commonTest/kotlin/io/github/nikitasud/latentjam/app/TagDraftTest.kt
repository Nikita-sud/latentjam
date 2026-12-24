/*
 * Copyright (c) 2026 LatentJam Project
 * SPDX-License-Identifier: Apache-2.0
 */
package io.github.nikitasud.latentjam.app

import kotlin.test.Test
import kotlin.test.assertEquals
import kotlin.test.assertNull
import kotlin.test.assertTrue

class TagDraftTest {

    private class MemoryFiles : TagDraftFiles {
        val files = HashMap<String, ByteArray>()
        var full = false
        override fun write(name: String, bytes: ByteArray) {
            if (full) throw IllegalStateException("no room")
            files[name] = bytes
        }
        override fun read(name: String): ByteArray? = files[name]
        override fun delete(name: String) {
            files.remove(name)
        }
    }

    private val files = MemoryFiles()
    private val song = TagEditorForm(title = "Song", lyrics = "la la\n".repeat(400))
    private val book = TagEditorForm(title = "Book", lyrics = "слово ".repeat(50_000) + "lone \uD800", cover = CoverChoice.Remove)

    @Test
    fun ordinaryLyricsAreSavedAsTheyAlwaysWere() {
        val draft = TagDraft(files)
        assertEquals(song.toSaveable(), draft.save(song.toSaveable()))
        assertEquals(song, TagEditorForm.fromSaveable(TagDraft(files).restore(song.toSaveable())))
        assertTrue(files.files.isEmpty())
    }

    @Test
    fun aBooksTextIsKeptInAFileAndComesBackWhole() {
        val saved = TagDraft(files).save(book.toSaveable())
        assertTrue(saved.sumOf { it.length } < 100, "${saved.sumOf { it.length }} chars in the saved state")
        // Another process, and the edit goes on from there: one file, always the newest text.
        val restored = TagDraft(files)
        assertEquals(book, TagEditorForm.fromSaveable(restored.restore(saved)))
        val typed = book.copy(title = "Book two")
        assertEquals(saved, restored.save(typed.toSaveable()))
        assertEquals(typed, TagEditorForm.fromSaveable(TagDraft(files).restore(saved)))
        assertEquals(1, files.files.size)
        restored.forget()
        assertTrue(files.files.isEmpty())
    }

    @Test
    fun twoFormsOfOneEditorDoNotShareAFile() {
        val form = TagDraft(files).save(book.toSaveable())
        val baseline = TagDraft(files).save(book.copy(title = "Before").toSaveable())
        assertEquals(book, TagEditorForm.fromSaveable(TagDraft(files).restore(form)))
        assertEquals("Before", TagEditorForm.fromSaveable(TagDraft(files).restore(baseline))?.title)
    }

    @Test
    fun aDraftThatCannotBeKeptOrReadIsNoForm() {
        val saved = TagDraft(files).save(book.toSaveable())
        files.files.values.single().let { files.files[files.files.keys.single()] = it.copyOf(it.size - 3) }
        assertNull(TagEditorForm.fromSaveable(TagDraft(files).restore(saved)))
        files.files.clear()
        assertNull(TagEditorForm.fromSaveable(TagDraft(files).restore(saved)))
        assertNull(TagEditorForm.fromSaveable(TagDraft(files).restore(listOf(saved[0], "../settings"))))
        files.full = true
        assertEquals(emptyList(), TagDraft(files).save(book.toSaveable()))
    }

    @Test
    fun withoutFilesTheStateTakesEverything() {
        assertEquals(book.toSaveable(), TagDraft(null).save(book.toSaveable()))
    }

    @Test
    fun theBulkFormGoesTheSameWay() {
        val form = BulkTagForm().typed(BulkField.GENRE, "x".repeat(300_000)).remove(BulkField.YEAR)
        val saved = TagDraft(files).save(form.toSaveable())
        assertTrue(saved.sumOf { it.length } < 100)
        assertEquals(form, BulkTagForm.fromSaveable(TagDraft(files).restore(saved)))
    }
}
