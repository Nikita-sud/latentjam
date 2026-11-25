/*
 * Copyright (c) 2026 LatentJam Project
 * SPDX-License-Identifier: Apache-2.0
 */
package io.github.nikitasud.latentjam.library

import io.github.nikitasud.latentjam.library.tags.ByteArraySource
import io.github.nikitasud.latentjam.library.tags.RandomAccessSource
import io.github.nikitasud.latentjam.library.tags.TrackIdentityTags
import java.io.IOException
import kotlin.test.Test
import kotlin.test.assertEquals
import kotlin.test.assertFailsWith
import kotlin.test.assertNotEquals
import kotlin.test.assertNull
import kotlin.test.assertTrue

internal class ContentMarkTest {
    private val slice = ContentMark.SLICE

    /** [size] bytes that differ from place to place, so that no two slices of them are alike. */
    private fun file(size: Int, seed: Int = 7): ByteArray {
        var state = seed
        return ByteArray(size) {
            state = state * 1_103_515_245 + 12_345
            (state ushr 16).toByte()
        }
    }

    private fun markOf(bytes: ByteArray) = contentMarkOf(ByteArraySource(bytes))

    /** Every read the mark of [bytes] asks for, as offset to count. */
    private fun readsOf(bytes: ByteArray): List<Pair<Long, Int>> {
        val reads = ArrayList<Pair<Long, Int>>()
        val inner = ByteArraySource(bytes)
        contentMarkOf(object : RandomAccessSource {
            override val length: Long get() = inner.length
            override fun read(offset: Long, count: Int): ByteArray? {
                reads += offset to count
                return inner.read(offset, count)
            }
        })
        return reads
    }

    @Test fun theMarkIsTheSizeAndSixteenBytesOfADigest() {
        val bytes = file(5_000)
        val mark = markOf(bytes)
        assertEquals(5_000L, mark.size)
        assertEquals(mark, markOf(bytes.copyOf()))
        assertTrue(mark.high != 0L || mark.low != 0L)
    }

    @Test fun aFileNoLongerThanThreeSlicesIsMarkedByAllOfIt() {
        val bytes = file(3 * slice)
        assertEquals(listOf(0L to 3 * slice), readsOf(bytes))
        for (place in listOf(0, slice + 17, 3 * slice - 1)) {
            val changed = bytes.copyOf().also { it[place] = (it[place] + 1).toByte() }
            assertNotEquals(markOf(bytes), markOf(changed), "byte $place")
        }
    }

    @Test fun aLongerFileIsMarkedByItsStartItsMiddleAndItsEnd() {
        val size = 10 * slice + 123
        val bytes = file(size)
        val middle = (size - slice) / 2
        assertEquals(listOf(0L to slice, middle.toLong() to slice, (size - slice).toLong() to slice), readsOf(bytes))
        for (place in listOf(0, slice - 1, middle, middle + slice - 1, size - slice, size - 1)) {
            val changed = bytes.copyOf().also { it[place] = (it[place] + 1).toByte() }
            assertNotEquals(markOf(bytes), markOf(changed), "byte $place")
        }
        // Between the slices nothing is read: the price of never reading a whole file.
        val between = bytes.copyOf().also { it[2 * slice] = (it[2 * slice] + 1).toByte() }
        assertEquals(markOf(bytes), markOf(between))
    }

    @Test fun theSizeIsPartOfTheDigest() {
        // Silence: every slice of the one is every slice of the other, and only the size tells them apart.
        val shorter = markOf(ByteArray(10 * slice))
        val longer = markOf(ByteArray(10 * slice + 1))
        assertNotEquals(shorter.size, longer.size)
        assertTrue(shorter.high != longer.high || shorter.low != longer.low)
    }

    @Test fun filesOfOneSizeWithOtherBytesHaveOtherMarks() {
        val one = markOf(file(10 * slice, seed = 1))
        val other = markOf(file(10 * slice, seed = 2))
        assertEquals(one.size, other.size)
        assertNotEquals(one, other)
    }

    @Test fun anEmptyFileIsEvidenceOfNothing() {
        assertEquals(ContentMark.NONE, markOf(ByteArray(0)))
    }

    @Test fun aSliceThatCannotBeReadIsAnErrorAndNeverAGuess() {
        val cut = object : RandomAccessSource {
            override val length: Long = 10L * slice
            override fun read(offset: Long, count: Int): ByteArray? = if (offset == 0L) ByteArray(count) else null
        }
        assertFailsWith<IOException> { contentMarkOf(cut) }
        // A source that hands back fewer bytes than it was asked for is no better.
        val short = object : RandomAccessSource {
            override val length: Long = 10L * slice
            override fun read(offset: Long, count: Int): ByteArray = ByteArray(count - 1)
        }
        assertFailsWith<IOException> { contentMarkOf(short) }
    }

    @Test fun theMarkAndTheTagsOfOneFileFailApart() {
        val tags = TrackIdentityTags("7058f71b-a82e-32b4-99fd-15a408ecb732")
        val mark = ContentMark(10, 1, 2)
        val both = fileEvidence(mark = { mark }, tags = { tags })
        assertEquals(mark, both.mark)
        assertEquals(tags, both.tags)
        val unreadTags = fileEvidence(mark = { mark }, tags = { throw IOException("fragmented") })
        assertEquals(mark, unreadTags.mark)
        assertNull(unreadTags.tags)
        assertTrue(unreadTags.tagsFailure is IOException)
        val tooLarge = fileEvidence(mark = { mark }, tags = { throw OutOfMemoryError("a cover larger than the heap") })
        assertTrue(tooLarge.tagsFailure is OutOfMemoryError)
        val unreadMark = fileEvidence(mark = { throw IOException("cut") }, tags = { tags })
        assertNull(unreadMark.mark)
        assertEquals(tags, unreadMark.tags)
        val notAsked = fileEvidence(mark = { mark }, tags = null)
        assertNull(notAsked.tags)
        assertNull(notAsked.tagsFailure)
    }
}
