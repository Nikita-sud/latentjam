/*
 * Copyright (c) 2026 LatentJam Project
 * SPDX-License-Identifier: Apache-2.0
 */
package io.github.nikitasud.latentjam.library

import kotlin.test.Test
import kotlin.test.assertEquals
import kotlin.test.assertFailsWith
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
        // The last song is passed over in every read.
        val store = Store((1..10).toList())
        repeat(9) { n -> store.between += { store.songs = listOf(100 + n) + store.songs } }
        assertFalse(readWhole(store::ids, store::rows)!!.whole)
        assertEquals(3, store.reads)
    }

    @Test
    fun aSongOneReadPassedOverIsTakenFromAnother() {
        fun row(id: Int) = identityRow(id.toString(), "$id.mp3", 200, 1_000).copy(title = "Song $id")
        val reads = ArrayDeque(listOf(listOf(1, 2, 4, 9), listOf(1, 3, 4)))
        val ids = ArrayDeque(listOf(longArrayOf(1, 2, 3, 4, 9), longArrayOf(1, 2, 3, 4, 9), longArrayOf(1, 2, 3, 4)))
        val read = readWhole(ids::removeFirst, { reads.removeFirst().map(::row) })!!
        assertTrue(read.whole)
        // In title order, and without the one that was deleted since.
        assertEquals(listOf("1", "2", "3", "4"), read.tracks.map { it.id.value })
    }

    @Test
    fun aReadThatBreaksOffBecauseSongsWereDeletedIsDoneAgain() {
        val store = Store((1..10).toList())
        var broken = 1
        val rows = { if (broken-- > 0) error("Couldn't read row 4500 from CursorWindow") else store.rows() }
        assertTrue(readWhole(store::ids, rows)!!.whole)
        broken = 3
        assertFailsWith<IllegalStateException> { readWhole(store::ids, rows) }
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
