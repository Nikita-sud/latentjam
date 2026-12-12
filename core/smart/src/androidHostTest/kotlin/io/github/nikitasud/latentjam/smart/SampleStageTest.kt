/*
 * Copyright (c) 2026 LatentJam Project
 * SPDX-License-Identifier: Apache-2.0
 */
package io.github.nikitasud.latentjam.smart

import java.nio.ByteBuffer
import kotlin.test.Test
import kotlin.test.assertEquals
import kotlin.test.assertFailsWith
import kotlin.test.assertSame

internal class SampleStageTest {

    /** A reader that behaves as MediaExtractor does: it refuses a buffer smaller than its sample. */
    private fun reader(sample: ByteArray, calls: MutableList<Int> = mutableListOf()): (ByteBuffer) -> Int = { into ->
        calls += into.capacity()
        if (into.capacity() < sample.size) throw IllegalArgumentException("buffer too small")
        into.clear()
        into.put(sample)
        sample.size
    }

    @Test
    fun aSampleThatFitsIsReadOnceAndLeftReadyToCopy() {
        val stage = SampleStage(initialBytes = 16, limitBytes = 64)
        val before = stage.buffer
        val size = stage.read(knownSize = 4, read = reader(byteArrayOf(1, 2, 3, 4)))
        assertEquals(4, size)
        assertSame(before, stage.buffer)
        assertEquals(0, stage.buffer.position())
        assertEquals(4, stage.buffer.limit())
    }

    @Test
    fun aKnownLargerSizeGrowsTheBufferBeforeTheRead() {
        val calls = mutableListOf<Int>()
        val stage = SampleStage(initialBytes = 16, limitBytes = 1024)
        val sample = ByteArray(100) { it.toByte() }
        assertEquals(100, stage.read(knownSize = 100, read = reader(sample, calls)))
        assertEquals(1, calls.size)
        assertEquals(true, calls[0] >= 100)
    }

    @Test
    fun anUnknownSizeGrowsAfterEachRefusalUntilTheSampleFits() {
        val calls = mutableListOf<Int>()
        val stage = SampleStage(initialBytes = 16, limitBytes = 1024)
        val sample = ByteArray(100) { it.toByte() }
        assertEquals(100, stage.read(knownSize = -1, read = reader(sample, calls)))
        assertEquals(listOf(16, 32, 64, 128), calls)
        val copy = ByteArray(100).also { stage.buffer.get(it) }
        assertEquals(sample.toList(), copy.toList())
    }

    @Test
    fun aKnownSizeAboveTheLimitIsRefusedWithoutAllocatingForIt() {
        val calls = mutableListOf<Int>()
        val stage = SampleStage(initialBytes = 16, limitBytes = 64)
        assertFailsWith<SampleTooLargeException> {
            stage.read(knownSize = 65, read = reader(ByteArray(65), calls))
        }
        assertEquals(emptyList(), calls)
        assertEquals(16, stage.buffer.capacity())
    }

    @Test
    fun anUnknownSizeStopsGrowingAtTheLimitAndPassesTheRefusalOn() {
        val calls = mutableListOf<Int>()
        val stage = SampleStage(initialBytes = 16, limitBytes = 64)
        assertFailsWith<IllegalArgumentException> {
            stage.read(knownSize = -1, read = reader(ByteArray(65), calls))
        }
        assertEquals(listOf(16, 32, 64), calls)
    }

    @Test
    fun aRefusalOfABufferTheSampleIsKnownToFitIsNotRetried() {
        var calls = 0
        val stage = SampleStage(initialBytes = 16, limitBytes = 64)
        assertFailsWith<IllegalArgumentException> {
            stage.read(knownSize = 4) { calls++; throw IllegalArgumentException("a read error") }
        }
        assertEquals(1, calls)
    }

    @Test
    fun theEndOfTheStreamIsPassedOn() {
        val stage = SampleStage(initialBytes = 16, limitBytes = 64)
        assertEquals(-1, stage.read(knownSize = -1) { -1 })
    }

    @Test
    fun theSampleIsCopiedToTheStartOfTheCodecsBuffer() {
        val stage = SampleStage(initialBytes = 16, limitBytes = 64)
        val size = stage.read(knownSize = 3, read = reader(byteArrayOf(7, 8, 9)))
        val codec = ByteBuffer.allocate(8)
        stage.copyInto(codec, size)
        assertEquals(listOf<Byte>(7, 8, 9), codec.array().take(3))
        // The stage can be copied again: the codec's buffer took a view of it.
        assertEquals(0, stage.buffer.position())
    }

    @Test
    fun aSampleLargerThanTheCodecsBufferIsRefusedBeforeAnyByteIsWritten() {
        val stage = SampleStage(initialBytes = 16, limitBytes = 64)
        val size = stage.read(knownSize = 9, read = reader(ByteArray(9) { 1 }))
        val codec = ByteBuffer.allocate(8)
        assertFailsWith<SampleTooLargeException> { stage.copyInto(codec, size) }
        assertEquals(List(8) { 0.toByte() }, codec.array().toList())
    }

    @Test
    fun inputRoomIsRaisedOnlyWhereTheContainerAsksForLess() {
        assertEquals(SampleStage.MIN_CODEC_INPUT_BYTES, codecInputRoom(declared = null))
        assertEquals(SampleStage.MIN_CODEC_INPUT_BYTES, codecInputRoom(declared = 5760))
        assertEquals(SampleStage.MIN_CODEC_INPUT_BYTES, codecInputRoom(declared = -1))
        assertEquals(200_000, codecInputRoom(declared = 200_000))
    }
}
