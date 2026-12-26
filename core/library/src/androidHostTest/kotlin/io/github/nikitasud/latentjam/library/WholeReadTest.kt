/*
 * Copyright (c) 2026 LatentJam Project
 * SPDX-License-Identifier: Apache-2.0
 */
package io.github.nikitasud.latentjam.library

import kotlin.test.Test
import kotlin.test.assertEquals
import kotlin.test.assertFalse
import kotlin.test.assertNull
import kotlin.test.assertTrue

/** A long list of songs read in parts while the system adds to it. */
internal class WholeReadTest {
    /** Songs by title order, handed over in parts of [window] by place, with the count of the first part, as a cursor does. */
    private class Store(var songs: List<Int>, val window: Int = 4) {
        var reads = 0
        val between = ArrayDeque<() -> Unit>()

        fun ids(): LongArray = songs.map(Int::toLong).sorted().toLongArray()

        fun rows() = buildList {
            reads++
            val count = songs.size
            var at = 0
            while (at < count) {
                val part = songs.drop(at).take(window).take(count - at)
                if (part.isEmpty()) break
                part.forEach { add(identityRow(it.toString(), "$it.mp3", 200, 1_000)) }
                at += part.size
                if (at < count) between.removeFirstOrNull()?.invoke()
            }
        }
    }

    private fun RowsRead.ids() = tracks.map { it.id.value.toInt() }.toSet()

    @Test
    fun songsPassedOverWhileOthersWereAddedAreReadAgain() {
        // Added before the place read so far: two rows come twice and the last two never.
        val twice = Store((1..10).toList())
        twice.between += { twice.songs = listOf(101, 102) + twice.songs }
        val first = readWhole(twice::ids, twice::rows)!!
        assertTrue(first.whole)
        assertEquals((1..10).toSet() + setOf(101, 102), first.ids())
        assertEquals(2, twice.reads)
        // Added past it: no row comes twice, and the last two are missing all the same.
        val once = Store((1..10).toList())
        once.between += { once.songs = once.songs.take(6) + listOf(101, 102) + once.songs.drop(6) }
        assertEquals((1..10).toSet() + setOf(101, 102), readWhole(once::ids, once::rows)!!.ids())
    }

    @Test
    fun aReadThatIsDisturbedEveryTimeIsNotWhole() {
        val store = Store((1..10).toList())
        repeat(9) { n -> store.between += { store.songs = listOf(100 + n) + store.songs } }
        assertFalse(readWhole(store::ids, store::rows)!!.whole)
        assertEquals(3, store.reads)
    }

    @Test
    fun aReadIsDoneOnceWhereNoSongWasPassedOver() {
        val quiet = Store((1..10).toList())
        assertTrue(readWhole(quiet::ids, quiet::rows)!!.whole)
        assertEquals(1, quiet.reads)
        // Songs added at the end, and one deleted that was read already, take none from the scan.
        val changed = Store((1..10).toList(), window = 10)
        val read = readWhole(changed::ids, { changed.rows().also { changed.songs = changed.songs.drop(1) + 101 } })!!
        assertTrue(read.whole)
        assertEquals(1, changed.reads)
        assertTrue(readWhole({ LongArray(0) }, { emptyList() })!!.whole)
    }

    @Test
    fun withoutTheIdsAReadProvesNothing() {
        val store = Store((1..10).toList())
        assertFalse(readWhole({ null }, store::rows)!!.whole)
        assertEquals(1, store.reads)
        assertNull(readWhole(store::ids, { null }))
    }
}
