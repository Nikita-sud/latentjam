/*
 * Copyright (c) 2026 LatentJam Project
 * SPDX-License-Identifier: Apache-2.0
 */
package io.github.nikitasud.latentjam.library.tags

import kotlin.test.Test
import kotlin.test.assertEquals
import kotlin.test.assertFailsWith
import kotlin.test.assertFalse
import kotlin.test.assertNull
import kotlin.test.assertTrue

class EmbeddedLyricsTest {

    private fun leU32(value: Int) = byteArrayOf(
        (value and 0xFF).toByte(),
        ((value shr 8) and 0xFF).toByte(),
        ((value shr 16) and 0xFF).toByte(),
        ((value shr 24) and 0xFF).toByte(),
    )

    private fun vorbisComment(comments: List<String>): ByteArray {
        val vendor = "test".encodeToByteArray()
        var body = leU32(vendor.size) + vendor + leU32(comments.size)
        for (comment in comments) {
            val entry = comment.encodeToByteArray()
            body = body + leU32(entry.size) + entry
        }
        return body
    }

    private fun oggPrefix(comments: List<String>): ByteArray =
        "OggS".encodeToByteArray() + ByteArray(24) +
            "OpusTags".encodeToByteArray() + vorbisComment(comments)

    @Test
    fun opusPlainLyricsComeThrough() {
        // The Смешарики shape: a LYRICS field plus a SYNCEDLYRICS sibling — plain wins.
        val lyrics = EmbeddedLyrics.read(
            ByteArraySource(
                oggPrefix(
                    listOf(
                        "TITLE=От винта!",
                        "LYRICS=кто мечтает быть пилотом?\nочень смелый видно тот",
                        "SYNCEDLYRICS=[00:14.23] кто мечтает быть пилотом?",
                    ),
                ),
            ),
        )
        // Plain words next to a synced twin: the timed one is what the player shows.
        assertEquals(true, lyrics?.synced)
        assertEquals(listOf(14_230L), lyrics?.lines?.map { it.timeMs })
        assertEquals("кто мечтает быть пилотом?", lyrics?.text)
    }

    @Test
    fun syncedOnlyLyricsAreUnstamped() {
        val lyrics = EmbeddedLyrics.read(
            ByteArraySource(
                oggPrefix(
                    listOf(
                        "SYNCEDLYRICS=[00:14.23] первая строка\n[00:16.05] вторая строка\n[00:39.25] ",
                    ),
                ),
            ),
        )
        assertEquals(listOf(14_230L, 16_050L, 39_250L), lyrics?.lines?.map { it.timeMs })
        assertEquals(listOf("первая строка", "вторая строка", ""), lyrics?.lines?.map { it.text })
    }

    @Test
    fun aPlainFieldCarryingLrcIsUnstampedToo() {
        val lyrics = EmbeddedLyrics.read(
            ByteArraySource(oggPrefix(listOf("LYRICS=[00:01.00] слова\n[00:02.00] ещё слова"))),
        )
        assertEquals("слова\nещё слова", lyrics?.text)
        assertEquals(listOf(1_000L, 2_000L), lyrics?.lines?.map { it.timeMs })
    }

    @Test
    fun flacLyricsComeFromTheCommentBlock() {
        val comment = vorbisComment(listOf("UNSYNCEDLYRICS=text of the song"))
        val file = "fLaC".encodeToByteArray() + byteArrayOf(0, 0, 0, 34) + ByteArray(34) + byteArrayOf(
            (0x80 or 4).toByte(),
            ((comment.size shr 16) and 0xFF).toByte(),
            ((comment.size shr 8) and 0xFF).toByte(),
            (comment.size and 0xFF).toByte(),
        ) + comment
        val lyrics = EmbeddedLyrics.read(ByteArraySource(file))
        assertEquals("text of the song", lyrics?.text)
        assertFalse(lyrics!!.synced)
    }

    @Test
    fun lyricslessAndUnknownContainersDecline() {
        assertNull(EmbeddedLyrics.read(ByteArraySource(oggPrefix(listOf("TITLE=No words here")))))
        assertNull(EmbeddedLyrics.read(ByteArraySource("RIFFjunkjunk".encodeToByteArray())))
    }

    /** Wraps a payload into real Ogg pages (27-byte header + segment table), like encoders do. */
    private fun pagedOgg(payload: ByteArray, pageSize: Int): ByteArray {
        var out = ByteArray(0)
        var offset = 0
        while (offset < payload.size) {
            val chunk = minOf(pageSize, payload.size - offset)
            val segments = ArrayList<Int>()
            var remaining = chunk
            while (remaining >= 255) {
                segments.add(255)
                remaining -= 255
            }
            segments.add(remaining)
            val header = ByteArray(27)
            "OggS".encodeToByteArray().copyInto(header)
            header[26] = segments.size.toByte()
            out = out + header + ByteArray(segments.size) { segments[it].toByte() } +
                payload.copyOfRange(offset, offset + chunk)
            offset += chunk
        }
        return out
    }

    @Test
    fun lyricsSurviveRealOggPaging() {
        // The failure the real album exposed: encoders split the comment packet across ~4KB
        // pages, and a flat scan derails on the first in-stream page header. Bury the lyrics
        // behind a fat padding comment so they land pages deep.
        val padding = "PAD=" + "x".repeat(12_000)
        val packet = "OpusTags".encodeToByteArray() + vorbisComment(
            listOf(padding, "LYRICS=слова за границей страницы"),
        )
        val file = pagedOgg(packet, pageSize = 4080)
        assertEquals("слова за границей страницы", EmbeddedLyrics.read(ByteArraySource(file))?.text)
    }

    @Test
    fun idTagsAreDroppedOffsetAppliedAndChorusStampsExpanded() {
        val lyrics = EmbeddedLyrics.parse(
            """
            [ar:5sta Family]
            [ti:Снова вместе]
            [by:@LosslessRobot]
            [offset:+500]
            [00:10.00]Первый куплет
            [00:20.00][00:40.00]Припев
            [00:30.00]Второй <00:31.00>куплет <00:32.50>с пословными метками
            [00:50.5]Конец
            """.trimIndent(),
        )!!
        assertTrue(lyrics.synced)
        assertEquals(
            listOf("Первый куплет", "Припев", "Второй куплет с пословными метками", "Припев", "Конец"),
            lyrics.lines.map { it.text },
        )
        // Offset shifts every stamp; the chorus appears at both of its times, in time order.
        assertEquals(listOf(9_500L, 19_500L, 29_500L, 39_500L, 50_000L), lyrics.lines.map { it.timeMs })
        assertFalse(lyrics.text.contains("LosslessRobot"))
    }

    @Test
    fun aSectionHeaderOfPlainLyricsIsALineNotATag() {
        val lyrics = EmbeddedLyrics.parse("[ti:Love the Way You Lie]\n[Chorus: Rihanna]\nJust gonna stand there\n\n[Verse 1: Eminem]\nI can't tell you")!!
        assertFalse(lyrics.synced)
        // Only what LRC names is dropped; "[Chorus: Rihanna]" has the same shape and is part of the lyrics.
        assertEquals("[Chorus: Rihanna]\nJust gonna stand there\n\n[Verse 1: Eminem]\nI can't tell you", lyrics.text)
    }

    @Test
    fun plainLyricsLoseTheirIdTagsButKeepTheirStanzas() {
        val lyrics = EmbeddedLyrics.parse("[by:@LosslessRobot]\n\nVerse one\nline two\n\n\nChorus\n\n")!!
        assertFalse(lyrics.synced)
        assertEquals("Verse one\nline two\n\nChorus", lyrics.text)
        assertNull(EmbeddedLyrics.parse("[ar:Nobody]\n[by:bot]\n\n"))
    }

    @Test
    fun unstampedTranslationFollowsItsVerseAfterOutOfOrderCuesAreSorted() {
        val lyrics = EmbeddedLyrics.parse(
            "[00:40]Later verse\nLater translation\n[00:10]Earlier verse\nEarlier translation\n[00:20]Middle verse",
        )!!
        assertEquals(
            listOf("Earlier verse", "Earlier translation", "Middle verse", "Later verse", "Later translation"),
            lyrics.lines.map { it.text },
        )
    }

    @Test
    fun chorusTimestampsMayBeSeparatedByWhitespace() {
        val lyrics = EmbeddedLyrics.parse("[00:10.1]  [00:20:12]\t[00:30.123]Chorus")!!
        assertEquals(listOf(10_100L, 20_120L, 30_123L), lyrics.lines.map { it.timeMs })
        assertEquals(listOf("Chorus", "Chorus", "Chorus"), lyrics.lines.map { it.text })
    }

    @Test
    fun extremeOffsetsNeverWrapLaterCuesBackToTheBeginning() {
        assertEquals(
            Long.MAX_VALUE,
            EmbeddedLyrics.parse("[offset:${Long.MIN_VALUE}]\n[00:10]Later")!!.lines.single().timeMs,
        )
        assertEquals(
            0L,
            EmbeddedLyrics.parse("[offset:${Long.MAX_VALUE}]\n[00:10]Earlier")!!.lines.single().timeMs,
        )
        assertEquals(
            10_500L,
            EmbeddedLyrics.parse("[offset:-500]\n[00:10]Later")!!.lines.single().timeMs,
        )
    }

    @Test
    fun manyChorusStampsPreserveEveryCueAndOneSharedText() {
        // A long embedded field must scan stamp positions without repeatedly copying its suffix.
        val lyrics = EmbeddedLyrics.parse("[00:10]".repeat(10_000) + "Chorus")!!
        assertEquals(10_000, lyrics.lines.size)
        assertTrue(lyrics.lines.all { it.timeMs == 10_000L && it.text == "Chorus" })
    }

    // ------------------------------------------------------------------ MP4 (©lyr)

    @Test
    fun m4aPlainLyricsComeFromTheLyrAtom() {
        val file = Mp4Fixtures.file(listOf(Mp4Fixtures.text("©lyr", "Plain words, no timing")))
        val lyrics = EmbeddedLyrics.read(ByteArraySource(file))
        assertEquals("Plain words, no timing", lyrics?.text)
        assertFalse(lyrics!!.synced)
    }

    @Test
    fun m4aLrcLyricsInTheLyrAtomComeOutSynced() {
        val file = Mp4Fixtures.file(
            listOf(Mp4Fixtures.text("©lyr", "[00:01.00]First line\n[00:02.00]Second line")),
        )
        val lyrics = EmbeddedLyrics.read(ByteArraySource(file))
        assertTrue(lyrics!!.synced)
        assertEquals(listOf(1_000L, 2_000L), lyrics.lines.map { it.timeMs })
        assertEquals(listOf("First line", "Second line"), lyrics.lines.map { it.text })
    }

    @Test
    fun m4aWithoutALyrAtomHasNoLyrics() {
        val file = Mp4Fixtures.file(listOf(Mp4Fixtures.text("©nam", "Song")))
        assertNull(EmbeddedLyrics.read(ByteArraySource(file)))
    }

    @Test
    fun m4aLyricsComeThroughRegardlessOfMoovMdatOrder() {
        val items = listOf(Mp4Fixtures.text("©lyr", "Lyrics after the audio atom"))
        val file = Mp4Fixtures.file(items, moovFirst = false)
        assertEquals("Lyrics after the audio atom", EmbeddedLyrics.read(ByteArraySource(file))?.text)
    }

    @Test
    fun aMalformedMp4BoxYieldsNoLyricsWithoutThrowing() {
        // A trak child claiming a size that runs past its parent moov: Mp4Boxes.parse refuses it,
        // and the codec's read() answers with a refusal snapshot rather than throwing.
        val badMoov = Mp4Fixtures.leaf("moov", Mp4Fixtures.be32(100) + Mp4Fixtures.type("trak") + ByteArray(10))
        val file = Mp4Fixtures.ftyp() + badMoov
        assertNull(EmbeddedLyrics.read(ByteArraySource(file)))
    }

    /** Answers the initial 8-byte `ftyp` sniff, then fails every later read — an I/O error, not a
     *  malformed file. */
    private class ThrowingAfterSniffSource(private val bytes: ByteArray) : RandomAccessSource {
        override val length: Long get() = bytes.size.toLong()

        override fun read(offset: Long, count: Int): ByteArray? {
            if (offset == 0L && count == 8) return bytes.copyOfRange(0, 8)
            throw IllegalStateException("simulated read failure")
        }
    }

    @Test
    fun aReadFailureOnAnMp4SourcePropagatesRatherThanBeingSwallowed() {
        // The lyrics search index relies on this: reportReadFailures = true must see a genuine
        // I/O failure so an unreadable file is retried, never cached as "no lyrics".
        val file = Mp4Fixtures.file(listOf(Mp4Fixtures.text("©lyr", "text")))
        assertFailsWith<IllegalStateException> {
            EmbeddedLyrics.read(ThrowingAfterSniffSource(file))
        }
    }

    @Test
    fun aStampWrittenWithADecimalCommaIsAStamp() {
        // Tools set to a language that writes 12,34 write the stamps that way; the lines came through unsynced,
        // each with its raw stamp in front of the words.
        val lyrics = EmbeddedLyrics.parse("[00:12,34]Hello\n[00:20,5]there <00:21,00>friend")!!
        assertTrue(lyrics.synced)
        assertEquals(listOf("Hello", "there friend"), lyrics.lines.map { it.text })
        assertEquals(listOf(12_340L, 20_500L), lyrics.lines.map { it.timeMs })
    }

    @Test
    fun aStampWithHoursIsATimeAndNotTextInBrackets() {
        // A long recording, written by a tool that counts hours: hours, minutes, seconds and a fraction.
        val lyrics = EmbeddedLyrics.parse("[00:59:58.00]before the hour\n[01:02:03.45]after it\n[01:02:04,5]and on")!!
        assertEquals(
            listOf(3_598_000L to "before the hour", 3_723_450L to "after it", 3_724_500L to "and on"),
            lyrics.lines.map { it.timeMs to it.text },
        )
        // Three parts with no fraction stay minutes, seconds and hundredths, as before.
        assertEquals(62_030L, EmbeddedLyrics.parse("[01:02:03]line")!!.lines.single().timeMs)
    }

    @Test
    fun aWordTimeWithHoursIsNotLeftInTheLine() {
        val lyrics = EmbeddedLyrics.parse("[01:02:03.45]<01:02:03.45>after <01:02:03.90>it")!!
        assertEquals(listOf("after it"), lyrics.lines.map { it.text })
    }

    @Test
    fun aByteOrderMarkLeftAtTheStartOfAnEmbeddedValueIsNotPartOfItsFirstLine() {
        val lyrics = EmbeddedLyrics.parse("\uFEFF[00:12.00]first\n[00:15.00]second")!!
        assertEquals(listOf(12_000L to "first", 15_000L to "second"), lyrics.lines.map { it.timeMs to it.text })
        // And a tag line there is still a tag.
        assertEquals(listOf("words"), EmbeddedLyrics.parse("\uFEFF[ar:Someone]\nwords")!!.lines.map { it.text })
    }
}
