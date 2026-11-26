/*
 * Copyright (c) 2026 LatentJam Project
 * SPDX-License-Identifier: Apache-2.0
 */
package io.github.nikitasud.latentjam.library.tags

import kotlin.test.Test
import kotlin.test.assertEquals
import kotlin.test.assertNull

internal class Id3LyricsTest {

    private fun latin1(text: String) = ByteArray(text.length) { text[it].code.toByte() }

    private fun utf16le(text: String): ByteArray {
        val out = ArrayList<Byte>()
        out.add(0xFF.toByte())
        out.add(0xFE.toByte())
        for (c in text) {
            out.add((c.code and 0xFF).toByte())
            out.add(((c.code shr 8) and 0xFF).toByte())
        }
        return out.toByteArray()
    }

    @Test
    fun readsLatin1LyricsAfterTheDescriptor() {
        val body = byteArrayOf(0) + latin1("eng") + latin1("desc") + byteArrayOf(0) +
            latin1("First line\nSecond line")
        val tag = Id3TestTags.build(major = 3, frames = listOf(TestFrame("USLT", body)))
        assertEquals("First line\nSecond line", Id3Tags.lyrics(tag))
    }

    @Test
    fun readsUtf16LyricsBehindTheDoubleByteTerminator() {
        val body = byteArrayOf(1) + latin1("rus") + utf16le("описание") + byteArrayOf(0, 0) +
            utf16le("Так хочется жить")
        val tag = Id3TestTags.build(major = 4, frames = listOf(TestFrame("USLT", body)))
        assertEquals("Так хочется жить", Id3Tags.lyrics(tag))
    }

    @Test
    fun anEmptyDescriptorIsTheCommonCaseAndStillWorks() {
        val body = byteArrayOf(3) + latin1("eng") + byteArrayOf(0) + "текст".encodeToByteArray()
        val tag = Id3TestTags.build(major = 4, frames = listOf(TestFrame("USLT", body)))
        assertEquals("текст", Id3Tags.lyrics(tag))
    }

    @Test
    fun filesWithoutLyricsOrWithEmptyOnesReadAsNull() {
        val noUslt = Id3TestTags.build(
            major = 3,
            frames = listOf(TestFrame("TIT2", Id3TestTags.latin1Body("Title"))),
        )
        assertNull(Id3Tags.lyrics(noUslt))

        val emptyText = byteArrayOf(0) + latin1("eng") + latin1("d") + byteArrayOf(0)
        val emptyTag = Id3TestTags.build(major = 3, frames = listOf(TestFrame("USLT", emptyText)))
        assertNull(Id3Tags.lyrics(emptyTag))

        assertNull(Id3Tags.lyrics(ByteArray(3)))
    }

    @Test
    fun utf16LyricsWithNoMarkOfTheirOwnTakeTheDescriptorsByteOrder() {
        // Some writers put the byte order mark once, before the descriptor, and none before the text. Read with
        // the default order instead, every letter came out as another one.
        val unmarked = utf16le("Так хочется жить").drop(2).toByteArray()
        val body = byteArrayOf(1) + latin1("rus") + utf16le("описание") + byteArrayOf(0, 0) + unmarked
        val tag = Id3TestTags.build(major = 3, frames = listOf(TestFrame("USLT", body)))
        assertEquals("Так хочется жить", Id3Tags.lyrics(tag))
        // The same in a user text frame: the credited artists, a genre, a MusicBrainz id.
        val plain = utf16le("A; B").drop(2).toByteArray()
        val user = byteArrayOf(1) + utf16le("ARTISTS") + byteArrayOf(0, 0) + plain
        val userTag = Id3TestTags.build(major = 3, frames = listOf(TestFrame("TXXX", user)))
        assertEquals(listOf("ARTISTS" to "A; B"), Id3Tags.userTexts(userTag))
        // A descriptor with no mark either is big-endian, as before.
        val be = byteArrayOf(1) + byteArrayOf(0, 'D'.code.toByte()) + byteArrayOf(0, 0) + byteArrayOf(0, 'X'.code.toByte(), 0, 'Y'.code.toByte())
        assertEquals(listOf("D" to "XY"), Id3Tags.userTexts(Id3TestTags.build(major = 3, frames = listOf(TestFrame("TXXX", be)))))
    }
}
