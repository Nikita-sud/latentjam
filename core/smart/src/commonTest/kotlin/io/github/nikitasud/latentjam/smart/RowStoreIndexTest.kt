/*
 * Copyright (c) 2026 LatentJam Project
 * SPDX-License-Identifier: Apache-2.0
 */
package io.github.nikitasud.latentjam.smart

import kotlin.random.Random
import kotlin.test.Test
import kotlin.test.assertContentEquals
import kotlin.test.assertEquals
import kotlin.test.assertNotNull
import kotlin.test.assertNull
import kotlin.test.assertTrue

/**
 * An index over a store that keeps its own copies and hands out no heap arrays (the shape of Android's mapped store)
 * must answer exactly as the heap store does, and a row handed out must keep reading its floats after the id is
 * replaced or removed and the store compacted (a snapshot holds such rows).
 */
internal class RowStoreIndexTest {

    private val dim = 9

    @Test
    fun anOffHeapStoreAnswersAsTheHeapStoreThroughUpdatesRemovalsAndCompaction() {
        val heap = InMemoryVectorIndex(dim)
        val store = CopyingRowStore(dim)
        val copying = InMemoryVectorIndex(dim, store)
        val random = Random(20261020)
        val held = ArrayList<Pair<StoredVectorRow, FloatArray>>()
        repeat(6_000) { step ->
            val id = TrackId("t${random.nextInt(1_500)}")
            when (random.nextInt(10)) {
                in 0..5 -> {
                    val v = FloatArray(dim) { random.nextFloat() - 0.5f }
                    if (step % 2 == 0) {
                        heap.upsert(id, v)
                        copying.upsert(id, v)
                    } else {
                        heap.adopt(id, v.copyOf())
                        copying.adopt(id, v.copyOf())
                    }
                }
                else -> assertEquals(heap.remove(id), copying.remove(id))
            }
            if (step % 97 == 0) copying.storedRow(id)?.let { held += it to it.toFloatArray() }
        }
        assertTrue(store.compactions > 0, "the run reaches compaction")
        assertEquals(heap.size, copying.size)
        assertEquals(heap.storedEntries().keys.toList(), copying.storedEntries().keys.toList(), "iteration order")
        for ((id, vector) in heap.storedEntries()) {
            assertContentEquals(vector.map(Float::toRawBits), copying.storedEntries()[id]!!.map(Float::toRawBits))
            assertContentEquals(vector.map(Float::toRawBits), assertNotNull(copying.storedRow(id)).toFloatArray().map(Float::toRawBits))
        }
        assertEquals(heap.entries().keys, copying.entries().keys)
        repeat(20) {
            val query = FloatArray(dim) { random.nextFloat() - 0.5f }
            val exclude = setOf(TrackId("t${random.nextInt(1_500)}"))
            assertEquals(heap.nearest(query, 25, exclude), copying.nearest(query, 25, exclude))
        }
        for ((row, floats) in held) assertContentEquals(floats.map(Float::toRawBits), row.toFloatArray().map(Float::toRawBits))
        assertTrue(store.rowCount <= 2 * copying.size + 1_024, "dead rows are reclaimed (${store.rowCount} rows for ${copying.size})")

        copying.clear()
        assertEquals(0, copying.size)
        assertNull(copying.storedRow(TrackId("t1")))
        for ((row, floats) in held) assertContentEquals(floats.map(Float::toRawBits), row.toFloatArray().map(Float::toRawBits))
    }

    private fun vectorOf(i: Int) = FloatArray(dim) { d -> if (d == i % dim) 1f else (i + 1) / 10_000f }

    @Test
    fun aStoreThatCannotCompactLeavesEveryIdItsOwnVector() {
        val store = CopyingRowStore(dim)
        val index = InMemoryVectorIndex(dim, store)
        val expected = InMemoryVectorIndex(dim)
        for (i in 0 until 3_000) {
            index.upsert(TrackId("t$i"), vectorOf(i))
            expected.upsert(TrackId("t$i"), vectorOf(i))
        }
        store.failures = 1
        fun check(from: Int) {
            for (i in from until 3_000) {
                assertContentEquals(expected.vector(TrackId("t$i")), index.vector(TrackId("t$i")), "t$i")
            }
        }
        // Compaction is due at the 1,500th removal and fails; it is only an optimisation, so the removal stands.
        for (i in 0 until 1_600) assertTrue(index.remove(TrackId("t$i")))
        assertEquals(1, store.compactionsTried, "a failed compaction is not repeated at every removal")
        assertEquals(0, store.compactions)
        check(1_600)
        // Later it is tried again, from numbers that are still right.
        for (i in 1_600 until 2_999) assertTrue(index.remove(TrackId("t$i")))
        index.upsert(TrackId("t2999"), vectorOf(2_999))
        for (i in 0 until 1_100) index.upsert(TrackId("t2999"), vectorOf(2_999))
        assertTrue(store.compactions > 0)
        check(2_999)
    }

    @Test
    fun anIndexIsEmptiedEvenWhenItsStoreCannotStartAfresh() {
        val store = CopyingRowStore(dim)
        val index = InMemoryVectorIndex(dim, store)
        for (i in 0 until 2_000) index.upsert(TrackId("t$i"), vectorOf(i))
        store.failures = 1
        index.clear()
        assertEquals(0, index.size)
        // The rows left behind count as dead, so the next compaction reclaims them.
        index.upsert(TrackId("a"), vectorOf(1))
        index.upsert(TrackId("a"), vectorOf(2))
        assertEquals(1, store.rowCount)
        assertContentEquals(InMemoryVectorIndex(dim).also { it.upsert(TrackId("a"), vectorOf(2)) }.vector(TrackId("a")), index.vector(TrackId("a")))
    }
}
