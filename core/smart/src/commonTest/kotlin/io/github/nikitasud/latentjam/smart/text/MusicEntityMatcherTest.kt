/*
 * Copyright (c) 2026 LatentJam Project
 * SPDX-License-Identifier: Apache-2.0
 */
package io.github.nikitasud.latentjam.smart.text

import kotlin.test.Test
import kotlin.test.assertEquals
import kotlin.test.assertFalse
import kotlin.test.assertTrue

class MusicEntityMatcherTest {
    private class Counted(private val data: ByteArray) : AssetBytes {
        var reads = 0
        override val size = data.size
        override fun get(index: Int): Byte {
            reads++
            return data[index]
        }
    }

    private fun data() = Counted(
        EntityIndexBytes.of(
            "the" to IntArray(19_531) { it * 2 },
            "first" to intArrayOf(0),
            "last" to intArrayOf(39_060),
            "miss" to intArrayOf(39_059),
            "group" to intArrayOf(33, 39_060),
            "separate" to intArrayOf(7, 19),
            entityCount = 40_000,
        ),
    )

    @Test
    fun commonAliasIsDecodedOnceAndRepeatingArtistsNeedNoReads() {
        val bytes = data()
        val resolver = MusicEntityResolver { bytes }
        val match = resolver.searchMatcher()
        assertFalse(match("the", null))
        assertFalse(match("the", " "))
        assertEquals(0, bytes.reads)
        assertTrue(match("the", "First"))
        bytes.reads = 0
        assertTrue(match("the", "Last"))
        assertTrue(match("the", "Group"))
        assertFalse(match("the", "Miss"))
        assertFalse(match("the", "Separate"))
        assertTrue(bytes.reads in 1..256, "the 19,531 IDs were read again")
        bytes.reads = 0
        repeat(1_000) {
            assertTrue(match("the", "Last"))
            assertFalse(match("the", "Miss"))
        }
        assertEquals(0, bytes.reads)
        repeat(300) { assertFalse(match("the", "other $it")) }
        bytes.reads = 0
        assertTrue(match("the", "First"))
        assertTrue(bytes.reads in 1..128, "a bounded artist cache should evict old entries")
    }

    @Test
    fun phrasesAndOverlappingSearchesDoNotShareAnswers() {
        val bytes = data()
        val resolver = MusicEntityResolver { bytes }
        val first = resolver.searchMatcher()
        val second = resolver.searchMatcher()
        assertFalse(first("the 1985", "Last"))
        assertTrue(first("the", "Last"))
        assertFalse(second("first", "Last"))
        assertTrue(first("the", "Last"))
        assertFalse(first("the 1985", "Last"))
        assertTrue(second("group", "Last"))
        assertFalse(MusicEntityResolver { null }.searchMatcher()("the", "Last"))
    }
}
