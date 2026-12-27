/*
 * Copyright (c) 2026 LatentJam Project
 * SPDX-License-Identifier: Apache-2.0
 */
package io.github.nikitasud.latentjam.smart.text

import kotlin.test.Test
import kotlin.test.assertContentEquals
import kotlin.test.assertNotNull
import kotlin.test.assertNull
import kotlin.test.assertTrue

class AliasReaderTest {
    private val records = 24 + 65_537 * 3
    private val offsets = records + 43
    private val payload = offsets + 6
    private val key = 0xffff_000001L

    private fun ByteArray.put(at: Int, value: Int, width: Int = 4) {
        repeat(width) { this[at + it] = (value ushr (8 * it)).toByte() }
    }

    /** Last bucket, one inline answer and two users of [1,6]. Low bits 01,10 and high ones at positions 0,2. */
    private fun fixture(limit: Int = 8, count: Int = 2, bits: Int = 0x59): ByteArray {
        val bytes = ByteArray(payload + 3)
        "LJX4".encodeToByteArray().copyInto(bytes)
        bytes.put(8, 3)
        bytes.put(12, 1)
        bytes.put(16, limit)
        bytes.put(20, 3)
        bytes.put(records - 3, 3, 3)
        for (i in 0..2) {
            val entry = (if (i == 0) 0L else limit.toLong() shl 24) or (i + 1).toLong()
            for (j in 0 until 43) {
                val bit = i * 43 + j
                if ((entry ushr j) and 1L != 0L) {
                    val at = records + bit / 8
                    bytes[at] = (bytes[at].toInt() or (1 shl (bit % 8))).toByte()
                }
            }
        }
        bytes.put(offsets + 3, 3, 3)
        bytes.put(payload, count, 2)
        bytes[payload + 2] = bits.toByte()
        return bytes
    }

    private fun read(bytes: ByteArray) = AliasReader.parse(AssetBytes.of(bytes))

    @Test
    fun singletonSharedListAndEmptyBuckets() {
        val reader = assertNotNull(read(fixture()))
        assertContentEquals(intArrayOf(0), reader.lookup(key))
        val first = reader.lookup(key + 1)
        assertContentEquals(intArrayOf(1, 6), first)
        first[0] = 5
        assertContentEquals(intArrayOf(1, 6), reader.lookup(key + 2))
        for (absent in listOf(-1L, 0L, key - 1, key + 3, 1L shl 40)) {
            assertTrue(reader.lookup(absent).isEmpty())
        }
        val dense = assertNotNull(read(fixture(limit = 3, count = 3, bits = 0x15)))
        assertContentEquals(intArrayOf(0, 1, 2), dense.lookup(key + 1))
    }

    @Test
    fun corruptHeadersDirectoriesEntriesAndOffsetsFailClosed() {
        val good = fixture()
        for (length in listOf(0, 7, 23, records - 1, records, offsets, payload, good.size - 1)) {
            assertNull(MusicEntityIndex.parse(good.copyOf(length)))
        }
        fun reject(where: Int, value: Int, width: Int = 4) {
            assertNull(MusicEntityIndex.parse(good.copyOf().also { it.put(where, value, width) }))
        }
        reject(4, 1)
        for (field in listOf(8, 12, 16, 20)) {
            reject(field, Int.MAX_VALUE)
            reject(field, -1)
        }
        reject(16, 0)
        reject(16, 1 shl 19)
        reject(24, 1, 3)
        reject(27, 1, 3) // backwards at bucket 2
        reject(records - 3, 4, 3)
        reject(records, 2, 3) // duplicate suffix
        reject(records + 3, 9, 1) // ref past list count
        reject(offsets, 1, 3)
        reject(offsets + 3, 2, 3)
        reject(offsets + 3, 4, 3)
    }

    @Test
    fun malformedEliasFanoListCannotEscapeOrDamageOtherKeys() {
        for (bad in listOf(
            fixture(count = 0), fixture(count = 1), fixture(count = 65535),
            fixture(limit = 300_000), // too few bytes for the low bits
            fixture(bits = 0), // no high parts
            fixture(bits = 0x30), // duplicate IDs
            fixture(bits = 0x33), // descending IDs
            fixture(bits = 0x99), // high part past the ID bound
            fixture(bits = 0xd9), // nonzero padding
        )) {
            val reader = assertNotNull(read(bad))
            assertTrue(reader.lookup(key + 1).isEmpty())
            assertContentEquals(intArrayOf(0), reader.lookup(key))
        }
    }
}
