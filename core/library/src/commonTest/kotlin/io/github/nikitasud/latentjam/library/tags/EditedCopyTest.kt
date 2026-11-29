/*
 * Copyright (c) 2026 LatentJam Project
 * SPDX-License-Identifier: Apache-2.0
 */
package io.github.nikitasud.latentjam.library.tags

import kotlin.test.Test
import kotlin.test.assertContentEquals
import kotlin.test.assertEquals
import kotlin.test.assertFalse
import kotlin.test.assertIs
import kotlin.test.assertTrue

/** A tag edit written as a new file: the same bytes the in-place writers produce, the source only read. */
internal class EditedCopyTest {

    private val named = TagEdits(title = "A talk", artist = "The speaker", album = "Evenings")

    private fun copyOf(file: ByteArray, edits: TagEdits): ByteArray {
        val sink = ByteArraySink()
        assertTrue(writeEditedCopy(ByteArraySource(file), edits, sink))
        return sink.toByteArray()
    }

    @Test
    fun aFileWhoseTagsGrowAtItsEndIsCopiedWithThem() {
        // What a muxer writes: the audio first, the index last, no tags at all.
        val file = Mp4Fixtures.file(items = null, moovFirst = false)
        val plan = Mp4TagCodec.plan(ByteArraySource(file), named)
        assertIs<WritePlan.InPlacePatch>(plan)
        assertTrue(plan.newLength > file.size)

        val copy = copyOf(file, named)

        assertContentEquals(WritePlans.applyInMemory(file, plan), copy)
        val read = Mp4TagCodec.read(ByteArraySource(copy))
        assertEquals("A talk", read.title)
        assertEquals("The speaker", read.artist)
        assertEquals("Evenings", read.album)
    }

    @Test
    fun aFileThatHasToBeLaidOutAnewIsCopiedWithItsTags() {
        val file = Mp4Fixtures.file(items = null)
        val plan = Mp4TagCodec.plan(ByteArraySource(file), named)
        assertIs<WritePlan.StreamingRewrite>(plan)

        val copy = copyOf(file, named)

        assertContentEquals(WritePlans.applyInMemory(file, plan), copy)
        assertEquals("A talk", Mp4TagCodec.read(ByteArraySource(copy)).title)
    }

    @Test
    fun anEditThatChangesNothingCopiesTheFileAsItIs() {
        val file = Mp4Fixtures.file(items = listOf(Mp4Fixtures.text("©nam", "Song")))
        assertContentEquals(file, copyOf(file, TagEdits()))
        assertContentEquals(file, copyOf(file, TagEdits(title = "Song")))
    }

    @Test
    fun aFileNoCodecKnowsIsNotCopied() {
        val sink = ByteArraySink()
        assertFalse(writeEditedCopy(ByteArraySource(ByteArray(300) { 7 }), named, sink))
        assertEquals(0, sink.toByteArray().size)
    }

    @Test
    fun aRefusedEditWritesNothing() {
        val sink = ByteArraySink()
        val file = Mp4Fixtures.file(items = null)
        assertFalse(writeEditedCopy(ByteArraySource(file), TagEdits(trackNumber = "none"), sink))
        assertEquals(0, sink.toByteArray().size)
    }

    @Test
    fun aPatchIsStreamedInFileOrderWithTheSourceBetweenItsWrites() {
        val file = ByteArray(40) { (it + 1).toByte() }
        // Out of order on purpose, one write inside the file, one over its end, and a cut tail.
        val shorter = WritePlan.InPlacePatch(
            writes = listOf(ByteWrite(20, byteArrayOf(-1, -2, -3)), ByteWrite(4, byteArrayOf(-9))),
            newLength = 30,
        )
        val longer = WritePlan.InPlacePatch(
            writes = listOf(ByteWrite(38, byteArrayOf(-1, -2, -3, -4)), ByteWrite(50, byteArrayOf(-5))),
            newLength = 52,
        )
        for (plan in listOf(shorter, longer)) {
            val sink = ByteArraySink()
            assertTrue(streamPatched(ByteArraySource(file), plan, sink))
            assertContentEquals(WritePlans.applyInMemory(file, plan), sink.toByteArray())
        }
    }

    @Test
    fun aPatchWhoseWritesOverlapIsNotStreamed() {
        val file = ByteArray(40) { it.toByte() }
        val plan = WritePlan.InPlacePatch(
            writes = listOf(ByteWrite(10, ByteArray(8)), ByteWrite(14, ByteArray(8))),
            newLength = 40,
        )
        val sink = ByteArraySink()
        assertFalse(streamPatched(ByteArraySource(file), plan, sink))
        assertEquals(0, sink.toByteArray().size)
    }
}
