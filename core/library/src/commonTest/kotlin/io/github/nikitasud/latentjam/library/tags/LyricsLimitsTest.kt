/*
 * Copyright (c) 2026 LatentJam Project
 * SPDX-License-Identifier: Apache-2.0
 */
package io.github.nikitasud.latentjam.library.tags

import kotlin.test.Test
import kotlin.test.assertEquals
import kotlin.test.assertNotNull
import kotlin.test.assertNull
import kotlin.test.assertTrue

/** What is built from a lyrics text stays bounded, far above any real lyrics, wherever the text came from. */
internal class LyricsLimitsTest {

    private val chorus = (0 until 1000).joinToString("") { "[${it / 60}:${it % 60}]" } + "la ".repeat(33_000)

    private fun assertBounded(lyrics: Lyrics?) {
        assertNotNull(lyrics)
        assertTrue(lyrics.lines.size <= 20_000, "${lyrics.lines.size} lines")
        assertTrue(lyrics.lines.sumOf { it.text.length } <= SidecarLyrics.MAX_BYTES, "too much text")
        assertTrue(lyrics.text.startsWith("la la"))
    }

    @Test
    fun aLongLineUnderManyStampsIsNotRepeatedWithoutEnd() {
        assertBounded(SidecarLyrics.decode(chorus.encodeToByteArray()))
        val flac = FlacFixtures.file(FlacFixtures.VORBIS_COMMENT to FlacFixtures.comments("LYRICS" to chorus))
        assertBounded(EmbeddedLyrics.read(ByteArraySource(flac)))
        assertBounded(EmbeddedLyrics.read(ByteArraySource(OggFixtures.opus("LYRICS" to chorus))))
        val m4a = Mp4Fixtures.file(listOf(Mp4Fixtures.text("©lyr", chorus)))
        assertBounded(EmbeddedLyrics.read(ByteArraySource(m4a)))
    }

    @Test
    fun aFileOfStampsOrOfShortLinesIsBounded() {
        assertBounded(SidecarLyrics.decode(("la la" + "\n[00:01]".repeat(120_000)).encodeToByteArray()))
        assertBounded(SidecarLyrics.decode(("[00:01]".repeat(140_000) + "la la").encodeToByteArray()))
        assertBounded(SidecarLyrics.decode("la la\n".repeat(170_000).encodeToByteArray()))
    }

    @Test
    fun aFileOfLineBreaksHoldsNoLyrics() {
        assertNull(SidecarLyrics.decode(ByteArray(1_000_000) { '\n'.code.toByte() }))
        val spaced = SidecarLyrics.decode(("one" + "\n".repeat(900_000) + "two\n\n").encodeToByteArray())
        assertEquals(listOf("one", "", "two"), spaced?.lines?.map { it.text })
    }

    @Test
    fun aWholeBookReadsInFull() {
        val lines = (0 until 15_000).map { "[${it * 4 / 60}:${it * 4 % 60}]Line number $it of a very long book" }
        assertEquals(15_000, SidecarLyrics.decode(lines.joinToString("\n").encodeToByteArray())?.lines?.size)
    }
}
