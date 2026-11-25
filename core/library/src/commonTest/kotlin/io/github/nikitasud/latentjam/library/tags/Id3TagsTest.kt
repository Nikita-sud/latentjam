/*
 * Copyright (c) 2026 LatentJam Project
 * SPDX-License-Identifier: Apache-2.0
 */
package io.github.nikitasud.latentjam.library.tags

import io.github.nikitasud.latentjam.library.tags.Id3TestTags.artFrame
import io.github.nikitasud.latentjam.library.tags.Id3TestTags.commentFrame
import io.github.nikitasud.latentjam.library.tags.Id3TestTags.latin1Body
import io.github.nikitasud.latentjam.library.tags.Id3TestTags.mp3Payload
import io.github.nikitasud.latentjam.library.tags.Id3TestTags.utf16Body
import io.github.nikitasud.latentjam.library.tags.Id3TestTags.utf8Body
import kotlin.test.Test
import kotlin.test.assertContentEquals
import kotlin.test.assertEquals
import kotlin.test.assertNotEquals
import kotlin.test.assertNotNull
import kotlin.test.assertNull
import kotlin.test.assertTrue

internal class Id3TagsTest {

    private val versions = listOf(3, 4)

    // ---------------------------------------------------------------- preservation

    @Test
    fun noOpRoundTripIsByteIdentical() {
        for (major in versions) {
            val file = Id3TestTags.build(
                major = major,
                frames = listOf(
                    TestFrame("TIT2", latin1Body("Original")),
                    artFrame(size = 600),
                    commentFrame("ripped 2004"),
                    TestFrame("TXXX", latin1Body("replaygain_track_gain") + latin1Body("-6.34 dB")),
                ),
                padding = 64,
            ) + mp3Payload()

            val out = assertNotNull(updateId3Tag(file, TagEdits()), "v2.$major")
            assertContentEquals(file, out, "no-op rewrite must not touch a single byte (v2.$major)")
        }
    }

    @Test
    fun editingTitleLeavesEveryOtherFrameByteIdentical() {
        for (major in versions) {
            val art = artFrame(size = 5000)
            val comment = commentFrame("do not lose me")
            val file = Id3TestTags.build(
                major = major,
                frames = listOf(TestFrame("TIT2", latin1Body("Old")), art, comment),
            ) + mp3Payload()

            val out = assertNotNull(updateId3Tag(file, TagEdits(title = "New")), "v2.$major")

            assertContentEquals(art.body, Id3TestTags.frameBody(out, "APIC"), "album art (v2.$major)")
            assertContentEquals(comment.body, Id3TestTags.frameBody(out, "COMM"), "comment (v2.$major)")
            assertEquals("New", assertNotNull(Id3Tags.read(out)).title)
        }
    }

    @Test
    fun unknownFrameOrderIsPreserved() {
        val file = Id3TestTags.build(
            major = 3,
            frames = listOf(
                commentFrame("first"),
                TestFrame("TIT2", latin1Body("Old")),
                artFrame(size = 200),
                TestFrame("WXXX", latin1Body("http://example.invalid")),
            ),
        ) + mp3Payload()

        val out = assertNotNull(updateId3Tag(file, TagEdits(title = "New")))
        assertEquals(listOf("COMM", "TIT2", "APIC", "WXXX"), assertNotNull(Id3Tags.read(out)).frameIds)
    }

    @Test
    fun duplicateManagedFramesCollapseIntoOne() {
        val file = Id3TestTags.build(
            major = 3,
            frames = listOf(
                TestFrame("TIT2", latin1Body("First")),
                artFrame(size = 100),
                TestFrame("TIT2", latin1Body("Second")),
            ),
        ) + mp3Payload()

        val info = assertNotNull(Id3Tags.read(assertNotNull(updateId3Tag(file, TagEdits(title = "Only")))))
        assertEquals(listOf("TIT2", "APIC"), info.frameIds)
        assertEquals("Only", info.title)
    }

    // ---------------------------------------------------------------- text encoding

    @Test
    fun cyrillicAndJapaneseSurviveAWriteReadCycleInBothVersions() {
        val titles = listOf(
            "Кино — Группа крови",
            "君の名は。",
            "初音ミク",
            "Ce seară",
            "Пикник",
        )
        for (major in versions) {
            for (title in titles) {
                val file = Id3TestTags.build(
                    major = major,
                    frames = listOf(TestFrame("TIT2", latin1Body("placeholder")), artFrame(size = 300)),
                ) + mp3Payload()

                val out = assertNotNull(
                    updateId3Tag(file, TagEdits(title = title, artist = title, album = title)),
                    "v2.$major $title",
                )
                val info = assertNotNull(Id3Tags.read(out))
                assertEquals(title, info.title, "title v2.$major")
                assertEquals(title, info.artist, "artist v2.$major")
                assertEquals(title, info.album, "album v2.$major")
            }
        }
    }

    @Test
    fun v23NeverWritesUtf8AndV24Does() {
        val title = "Группа крови"

        val v23 = assertNotNull(
            updateId3Tag(Id3TestTags.build(3, emptyList()) + mp3Payload(), TagEdits(title = title)),
        )
        // Encoding 3 (UTF-8) is not a legal ID3v2.3 encoding: a conforming reader
        // decodes those bytes as ISO-8859-1 and the title turns to mojibake.
        assertEquals(
            Id3Text.UTF_16_WITH_BOM,
            assertNotNull(Id3TestTags.frameBody(v23, "TIT2"))[0].toInt(),
            "v2.3 non-Latin text must go out as UTF-16",
        )

        val v24 = assertNotNull(
            updateId3Tag(Id3TestTags.build(4, emptyList()) + mp3Payload(), TagEdits(title = title)),
        )
        assertEquals(
            Id3Text.UTF_8,
            assertNotNull(Id3TestTags.frameBody(v24, "TIT2"))[0].toInt(),
            "v2.4 non-Latin text should go out as UTF-8",
        )
    }

    @Test
    fun asciiTextUsesTheCompactLatin1Encoding() {
        for (major in versions) {
            val out = assertNotNull(
                updateId3Tag(Id3TestTags.build(major, emptyList()) + mp3Payload(), TagEdits(title = "Plain Title")),
            )
            val body = assertNotNull(Id3TestTags.frameBody(out, "TIT2"))
            assertEquals(Id3Text.ISO_8859_1, body[0].toInt(), "v2.$major")
            assertEquals("Plain Title", assertNotNull(Id3Tags.read(out)).title)
        }
    }

    @Test
    fun latin1AccentsRoundTripThroughTheSingleByteEncoding() {
        val title = "Björk — Jóga"
        for (major in versions) {
            val out = assertNotNull(
                updateId3Tag(Id3TestTags.build(major, emptyList()) + mp3Payload(), TagEdits(title = title)),
            )
            assertEquals(title, assertNotNull(Id3Tags.read(out)).title, "v2.$major")
        }
    }

    @Test
    fun latin1TextWhoseBytesAlsoReadAsUtf8GoesOutAsUnicode() {
        // "É" and a no-break space are the Latin-1 bytes C9 A0, which are also well-formed UTF-8
        // for "ɠ". The reader takes such encoding-0 bytes as UTF-8, so the writer must not
        // produce them: the save would read back as "LIBERTɠ!" and fail verification.
        val title = "LIBERTÉ\u00A0!"
        for ((major, encoding) in listOf(3 to Id3Text.UTF_16_WITH_BOM, 4 to Id3Text.UTF_8)) {
            val out = assertNotNull(
                updateId3Tag(
                    Id3TestTags.build(major, emptyList()) + mp3Payload(),
                    TagEdits(title = title, lyrics = title),
                ),
            )
            assertEquals(encoding, assertNotNull(Id3TestTags.frameBody(out, "TIT2"))[0].toInt(), "TIT2 v2.$major")
            assertEquals(encoding, assertNotNull(Id3TestTags.frameBody(out, "USLT"))[0].toInt(), "USLT v2.$major")
            assertEquals(title, assertNotNull(Id3Tags.read(out)).title, "v2.$major")
        }
        // Latin-1 accents that cannot pass for UTF-8 keep the compact encoding.
        val cafe = assertNotNull(
            updateId3Tag(Id3TestTags.build(3, emptyList()) + mp3Payload(), TagEdits(title = "Café Müller")),
        )
        assertEquals(Id3Text.ISO_8859_1, assertNotNull(Id3TestTags.frameBody(cafe, "TIT2"))[0].toInt())
    }

    @Test
    fun existingUtf16AndUtf8FramesAreReadCorrectly() {
        val title = "Всё идёт по плану"
        assertEquals(
            title,
            assertNotNull(Id3Tags.read(Id3TestTags.build(3, listOf(TestFrame("TIT2", utf16Body(title)))))).title,
        )
        assertEquals(
            title,
            assertNotNull(Id3Tags.read(Id3TestTags.build(4, listOf(TestFrame("TIT2", utf8Body(title)))))).title,
        )
        assertEquals(
            title,
            assertNotNull(
                Id3Tags.read(Id3TestTags.build(4, listOf(TestFrame("TIT2", Id3TestTags.utf16beBody(title))))),
            ).title,
        )
    }

    @Test
    fun emojiAndSurrogatePairsSurvive() {
        val title = "Song 🎵 Two"
        for (major in versions) {
            val out = assertNotNull(
                updateId3Tag(Id3TestTags.build(major, emptyList()) + mp3Payload(), TagEdits(title = title)),
            )
            assertEquals(title, assertNotNull(Id3Tags.read(out)).title, "v2.$major")
        }
    }

    // ---------------------------------------------------------------- frame sizes

    @Test
    fun framesLongerThan127BytesParseUnderBothSizeConventions() {
        // Under 128 the two encodings coincide, so only a longer frame can tell
        // a syncsafe reader from a plain one.
        for (major in versions) {
            val file = Id3TestTags.build(
                major = major,
                frames = listOf(artFrame(size = 300), TestFrame("TIT2", latin1Body("After the art"))),
            ) + mp3Payload()

            val info = assertNotNull(Id3Tags.read(file), "v2.$major")
            assertEquals(listOf("APIC", "TIT2"), info.frameIds, "v2.$major")
            assertEquals("After the art", info.title, "v2.$major")
        }
    }

    @Test
    fun v24TagWrittenWithPlainSizesIsStillRecovered() {
        // A large family of taggers writes plain big-endian sizes into 2.4 tags.
        // 300 bytes is the nasty case: read as syncsafe it yields 172, which
        // parses without error and lands in the middle of the frame body.
        val file = Id3TestTags.build(
            major = 4,
            frames = listOf(
                TestFrame("APIC", ByteArray(300) { 1 }),
                TestFrame("TIT2", latin1Body("Recovered")),
            ),
            sizes = FrameSizes.PLAIN,
        ) + mp3Payload()

        val info = assertNotNull(Id3Tags.read(file), "plain-sized 2.4 tag should still be readable")
        assertEquals(listOf("APIC", "TIT2"), info.frameIds)
        assertEquals("Recovered", info.title)
    }

    @Test
    fun aRewrittenV24TagUsesSyncsafeFrameSizes() {
        val file = Id3TestTags.build(
            major = 4,
            frames = listOf(TestFrame("APIC", ByteArray(300) { 1 }), TestFrame("TIT2", latin1Body("x"))),
            sizes = FrameSizes.PLAIN,
        ) + mp3Payload()

        val out = assertNotNull(updateId3Tag(file, TagEdits(title = "y")))
        assertContentEquals(
            Id3TestTags.syncsafe(300),
            Id3TestTags.rawSizeFieldOf(out, "APIC"),
            "the rewrite must repair the size encoding, not copy the wrong one",
        )
        assertNotEquals(
            Id3TestTags.plain(300).toList(),
            Id3TestTags.rawSizeFieldOf(out, "APIC").toList(),
        )
    }

    @Test
    fun aRewrittenV23TagUsesPlainFrameSizes() {
        val file = Id3TestTags.build(
            major = 3,
            frames = listOf(TestFrame("APIC", ByteArray(300) { 1 }), TestFrame("TIT2", latin1Body("x"))),
            sizes = FrameSizes.SYNCSAFE,
        ) + mp3Payload()

        val out = assertNotNull(updateId3Tag(file, TagEdits(title = "y")))
        assertContentEquals(Id3TestTags.plain(300), Id3TestTags.rawSizeFieldOf(out, "APIC"))
    }

    @Test
    fun tagSizeFieldIsAlwaysSyncsafe() {
        for (major in versions) {
            val out = assertNotNull(
                updateId3Tag(
                    Id3TestTags.build(major, listOf(artFrame(size = 40_000))) + mp3Payload(),
                    TagEdits(title = "Big"),
                ),
            )
            // Every byte of the tag size field has its high bit clear, in both
            // versions — unlike frame sizes, this one is never plain.
            for (i in 6 until 10) {
                assertEquals(0, out[i].toInt() and 0x80, "tag size byte $i (v2.$major)")
            }
            assertEquals(out.size - mp3Payload().size, assertNotNull(Id3Tags.tagLength(out)))
        }
    }

    // ---------------------------------------------------------------- growth

    @Test
    fun growingWithinPaddingKeepsTheTagFootprint() {
        val file = Id3TestTags.build(
            major = 3,
            frames = listOf(TestFrame("TIT2", latin1Body("ab"))),
            padding = 512,
        ) + mp3Payload()
        val originalTagLength = assertNotNull(Id3Tags.tagLength(file))

        val update = assertNotNull(Id3Tags.buildUpdate(file, TagEdits(title = "a considerably longer title")))
        assertTrue(update.isSameLength, "padding should absorb the growth")
        assertEquals(originalTagLength, update.tag.size)

        val out = assertNotNull(updateId3Tag(file, TagEdits(title = "a considerably longer title")))
        assertEquals(file.size, out.size)
        assertContentEquals(mp3Payload(), out.copyOfRange(originalTagLength, out.size), "audio must not move")
    }

    @Test
    fun growingBeyondPaddingGrowsTheTagAndKeepsTheAudio() {
        val file = Id3TestTags.build(
            major = 3,
            frames = listOf(TestFrame("TIT2", latin1Body("ab")), artFrame(size = 2000)),
            padding = 0,
        ) + mp3Payload()
        val originalTagLength = assertNotNull(Id3Tags.tagLength(file))

        val title = "T".repeat(5000)
        val update = assertNotNull(Id3Tags.buildUpdate(file, TagEdits(title = title)))
        assertTrue(update.tag.size > originalTagLength, "tag should have grown")
        assertEquals(originalTagLength, update.replacedLength)

        val out = assertNotNull(updateId3Tag(file, TagEdits(title = title)))
        val info = assertNotNull(Id3Tags.read(out))
        assertEquals(title, info.title)
        assertContentEquals(mp3Payload(), out.copyOfRange(info.totalLength, out.size), "audio must survive intact")
        assertContentEquals(artFrame(size = 2000).body, Id3TestTags.frameBody(out, "APIC"))
    }

    @Test
    fun shrinkingKeepsTheFootprintAndPadsTheRemainder() {
        val file = Id3TestTags.build(
            major = 3,
            frames = listOf(TestFrame("TIT2", latin1Body("a very long title indeed"))),
            padding = 0,
        ) + mp3Payload()
        val originalTagLength = assertNotNull(Id3Tags.tagLength(file))

        val out = assertNotNull(updateId3Tag(file, TagEdits(title = "s")))
        assertEquals(file.size, out.size, "a shrunk tag keeps its footprint so the audio never moves")
        assertEquals("s", assertNotNull(Id3Tags.read(out)).title)
        assertContentEquals(mp3Payload(), out.copyOfRange(originalTagLength, out.size))
    }

    @Test
    fun aNewTagIsCreatedWhenTheFileHasNone() {
        val audio = mp3Payload()
        val out = assertNotNull(
            updateId3Tag(audio, TagEdits(title = "Заголовок", artist = "Artist", album = "Album", year = "2001")),
        )

        val info = assertNotNull(Id3Tags.read(out))
        assertEquals(Id3Version.V2_3, info.version)
        assertEquals("Заголовок", info.title)
        assertEquals("Artist", info.artist)
        assertEquals("2001", info.year)
        assertContentEquals(audio, out.copyOfRange(info.totalLength, out.size), "audio must be untouched")
        assertEquals(0, assertNotNull(Id3Tags.buildUpdate(audio, TagEdits(title = "x"))).replacedLength)
    }

    @Test
    fun aNoOpOnUntaggedCompatibleAudioIsByteIdentical() {
        val audio = mp3Payload()
        assertContentEquals(audio, assertNotNull(updateId3Tag(audio, TagEdits())))
    }

    @Test
    fun aNewTagCanBeCreatedAtV24OnRequest() {
        val out = assertNotNull(
            updateId3Tag(mp3Payload(), TagEdits(title = "君の名は。"), newTagVersion = Id3Version.V2_4),
        )
        val info = assertNotNull(Id3Tags.read(out))
        assertEquals(Id3Version.V2_4, info.version)
        assertEquals("君の名は。", info.title)
    }

    @Test
    fun aNewTagCanBeCreatedOnAnAdtsAacStream() {
        // MPEG-4 AAC-LC, 44.1 kHz, stereo, one 7-byte ADTS frame.
        val adts = byteArrayOf(
            0xFF.toByte(), 0xF1.toByte(), 0x50.toByte(), 0x80.toByte(), 0x00.toByte(),
            0xFF.toByte(), 0xFC.toByte(),
        ) + ByteArray(64)

        val out = assertNotNull(updateId3Tag(adts, TagEdits(title = "AAC title")))
        assertEquals("AAC title", assertNotNull(Id3Tags.read(out)).title)
    }

    // ---------------------------------------------------------------- years

    @Test
    fun yearGoesToTyerOnV23AndTdrcOnV24() {
        val v23 = assertNotNull(updateId3Tag(Id3TestTags.build(3, emptyList()) + mp3Payload(), TagEdits(year = "2001")))
        assertEquals(listOf("TYER"), assertNotNull(Id3Tags.read(v23)).frameIds)

        val v24 = assertNotNull(updateId3Tag(Id3TestTags.build(4, emptyList()) + mp3Payload(), TagEdits(year = "2001")))
        assertEquals(listOf("TDRC"), assertNotNull(Id3Tags.read(v24)).frameIds)

        assertEquals("2001", assertNotNull(Id3Tags.read(v23)).year)
        assertEquals("2001", assertNotNull(Id3Tags.read(v24)).year)
    }

    @Test
    fun theOtherVersionsYearFrameIsRemovedSoTheyCannotDisagree() {
        val file = Id3TestTags.build(
            major = 3,
            frames = listOf(TestFrame("TYER", latin1Body("1999")), TestFrame("TDRC", latin1Body("1999-01-01"))),
        ) + mp3Payload()

        val info = assertNotNull(Id3Tags.read(assertNotNull(updateId3Tag(file, TagEdits(year = "2001")))))
        assertEquals(listOf("TYER"), info.frameIds)
        assertEquals("2001", info.year)
    }

    @Test
    fun aFullTimestampIsNarrowedForTyerButKeptForTdrc() {
        val v23 = assertNotNull(
            updateId3Tag(Id3TestTags.build(3, emptyList()) + mp3Payload(), TagEdits(year = "2001-05-03")),
        )
        assertEquals("2001", assertNotNull(Id3Tags.read(v23)).year, "TYER is defined as exactly four characters")

        val v24 = assertNotNull(
            updateId3Tag(Id3TestTags.build(4, emptyList()) + mp3Payload(), TagEdits(year = "2001-05-03")),
        )
        assertEquals("2001-05-03", assertNotNull(Id3Tags.read(v24)).year)
    }

    // ---------------------------------------------------------------- removal

    @Test
    fun anEmptyStringRemovesAFrameAndNullLeavesItAlone() {
        val file = Id3TestTags.build(
            major = 3,
            frames = listOf(
                TestFrame("TIT2", latin1Body("Title")),
                TestFrame("TPE1", latin1Body("Artist")),
                artFrame(size = 100),
            ),
        ) + mp3Payload()

        val cleared = assertNotNull(Id3Tags.read(assertNotNull(updateId3Tag(file, TagEdits(title = "")))))
        assertEquals(listOf("TPE1", "APIC"), cleared.frameIds, "an empty edit removes the frame")
        assertNull(cleared.title)
        assertEquals("Artist", cleared.artist, "an untouched field must survive")

        val untouched = assertNotNull(Id3Tags.read(assertNotNull(updateId3Tag(file, TagEdits()))))
        assertEquals(listOf("TIT2", "TPE1", "APIC"), untouched.frameIds)
    }

    @Test
    fun aV24GenreWithSeveralValuesKeepsThemSeparateWhenEdited() {
        val file = Id3TestTags.build(
            major = 4,
            frames = listOf(
                TestFrame("TPE1", Id3TestTags.utf8Body("A\u0000B")),
                TestFrame("TCON", Id3TestTags.utf8Body("Rock\u0000Pop")),
            ),
        ) + mp3Payload()
        assertEquals("Rock; Pop", assertNotNull(Id3Tags.read(file)).genre)

        val edited = assertNotNull(updateId3Tag(file, TagEdits(artist = "A; Имя", genre = "Rock; Pop; Indie")))
        val tag = assertNotNull(Id3Tags.read(edited))
        assertEquals("Rock; Pop; Indie", tag.genre)
        assertEquals("A; Имя", tag.artist)
        // Three genres with a NUL between them, not one text with semicolons; the artist is one text.
        assertTrue(edited.containsRun("Rock\u0000Pop\u0000Indie".encodeToByteArray()))
        assertTrue(edited.containsRun("A; Имя".encodeToByteArray()))
        // Typed any other way it is one text, as before, and so is a single name.
        val typed = assertNotNull(updateId3Tag(file, TagEdits(genre = "Rock;Pop", artist = "Solo")))
        assertEquals("Rock;Pop", assertNotNull(Id3Tags.read(typed)).genre)
        assertEquals("Solo", assertNotNull(Id3Tags.read(typed)).artist)
    }

    @Test
    fun aFrameWithOneValueAndEveryV23FrameIsWrittenAsTyped() {
        val one = Id3TestTags.build(major = 4, frames = listOf(TestFrame("TCON", Id3TestTags.utf8Body("Rock")))) + mp3Payload()
        val editedOne = assertNotNull(updateId3Tag(one, TagEdits(genre = "Rock; Pop")))
        assertTrue(editedOne.containsRun("Rock; Pop".encodeToByteArray()))
        val old = Id3TestTags.build(major = 3, frames = listOf(TestFrame("TCON", latin1Body("Rock\u0000Pop")))) + mp3Payload()
        val editedOld = assertNotNull(updateId3Tag(old, TagEdits(genre = "Rock; Pop; Indie")))
        assertTrue(editedOld.containsRun("Rock; Pop; Indie".encodeToByteArray()))
        assertEquals("Rock; Pop; Indie", assertNotNull(Id3Tags.read(editedOld)).genre)
    }

    private fun ByteArray.containsRun(run: ByteArray): Boolean =
        (0..size - run.size).any { at -> run.indices.all { this[at + it] == run[it] } }

    // ---------------------------------------------------------------- refusals

    @Test
    fun aTruncatedTagIsRefusedRatherThanGuessedAt() {
        val file = Id3TestTags.build(
            major = 3,
            frames = listOf(artFrame(size = 4000)),
        ) + mp3Payload()

        val short = file.copyOfRange(0, 200)
        assertNull(updateId3Tag(short, TagEdits(title = "x")))
        assertEquals(Id3Refusal.TRUNCATED, Id3Tags.refusalOf(short))
        assertNull(Id3Tags.read(short))
    }

    @Test
    fun aTagWhoseFramesDoNotAddUpIsRefusedWholesale() {
        // Garbage where a frame header should be. Stopping here and keeping the
        // frames read so far would silently delete the album art on write.
        val junk = ByteArray(40) { 0x7F }
        val body = ArrayList<Byte>()
        body.addAll("TIT2".map { it.code.toByte() })
        body.addAll(Id3TestTags.plain(4).toList())
        body.add(0)
        body.add(0)
        body.addAll(latin1Body("ok").toList().take(4))
        body.addAll(junk.toList())
        val tag = byteArrayOf(
            'I'.code.toByte(), 'D'.code.toByte(), '3'.code.toByte(), 3, 0, 0,
        ) + Id3TestTags.syncsafe(body.size) + body.toByteArray()

        assertNull(updateId3Tag(tag + mp3Payload(), TagEdits(title = "x")))
        assertEquals(Id3Refusal.MALFORMED_FRAMES, Id3Tags.refusalOf(tag + mp3Payload()))
    }

    @Test
    fun nonZeroBytesAfterTheFramesAreRefusedNotTreatedAsPadding() {
        val frames = listOf(TestFrame("TIT2", latin1Body("Title")))
        val good = Id3TestTags.build(3, frames, padding = 32)
        val poisoned = good.copyOf()
        poisoned[poisoned.size - 5] = 0x41 // a stray byte inside what claims to be padding
        assertEquals(Id3Refusal.MALFORMED_FRAMES, Id3Tags.refusalOf(poisoned + mp3Payload()))
        assertNull(updateId3Tag(poisoned + mp3Payload(), TagEdits(title = "x")))
    }

    @Test
    fun aTagBodyThatStartsWithPaddingButIsNotCleanIsRefused() {
        // The frame walk's very first step has no preceding frame to bound it,
        // so this is the only path where the padding check itself is what stands
        // between a damaged tag and a rewrite that drops whatever follows.
        val poisoned = Id3TestTags.build(3, emptyList(), padding = 32).copyOf()
        poisoned[poisoned.size - 5] = 0x41
        assertEquals(Id3Refusal.MALFORMED_FRAMES, Id3Tags.refusalOf(poisoned + mp3Payload()))
        assertNull(updateId3Tag(poisoned + mp3Payload(), TagEdits(title = "x")))

        // Clean padding with no frames at all is perfectly legal, though.
        val clean = Id3TestTags.build(3, emptyList(), padding = 32)
        assertNull(Id3Tags.refusalOf(clean + mp3Payload()))
        assertEquals("x", assertNotNull(Id3Tags.read(assertNotNull(updateId3Tag(clean + mp3Payload(), TagEdits(title = "x"))))).title)
    }

    @Test
    fun aTagBodyTooShortToHoldAFrameHeaderMustStillBeClean() {
        // Fewer than ten bytes left and none of them zero: not a frame, not
        // padding, so the tag is not something this codec can account for.
        val junk = byteArrayOf(0x41, 0x42, 0x43, 0x44)
        val tag = byteArrayOf('I'.code.toByte(), 'D'.code.toByte(), '3'.code.toByte(), 3, 0, 0) +
            Id3TestTags.syncsafe(junk.size) + junk
        assertEquals(Id3Refusal.MALFORMED_FRAMES, Id3Tags.refusalOf(tag + mp3Payload()))
        assertNull(updateId3Tag(tag + mp3Payload(), TagEdits(title = "x")))
    }

    @Test
    fun unsynchronisedTagsAreRefusedRatherThanMangled() {
        val file = Id3TestTags.build(
            major = 3,
            frames = listOf(TestFrame("TIT2", latin1Body("Title")), artFrame(size = 300)),
            headerFlags = 0x80,
        ) + mp3Payload()

        assertEquals(Id3Refusal.UNSYNCHRONISED, Id3Tags.refusalOf(file))
        assertNull(updateId3Tag(file, TagEdits(title = "x")), "refusing is correct; mangling is not")
    }

    @Test
    fun id3v22AndFutureVersionsAreRefused() {
        for (major in listOf(2, 5)) {
            val file = Id3TestTags.build(major, listOf(TestFrame("TIT2", latin1Body("x")))) + mp3Payload()
            assertEquals(Id3Refusal.UNSUPPORTED_VERSION, Id3Tags.refusalOf(file), "v2.$major")
            assertNull(updateId3Tag(file, TagEdits(title = "y")), "v2.$major")
        }
    }

    @Test
    fun unknownHeaderFlagsAreRefused() {
        val file = Id3TestTags.build(3, listOf(TestFrame("TIT2", latin1Body("x"))), headerFlags = 0x08) + mp3Payload()
        assertEquals(Id3Refusal.UNKNOWN_HEADER_FLAGS, Id3Tags.refusalOf(file))
        assertNull(updateId3Tag(file, TagEdits(title = "y")))
    }

    @Test
    fun foreignContainersNeverGetAnId3TagStapledOn() {
        val flac = "fLaC".encodeToByteArray() + ByteArray(500) { 7 }
        val ogg = "OggS".encodeToByteArray() + ByteArray(500) { 7 }
        val wav = "RIFF".encodeToByteArray() + ByteArray(500) { 7 }
        val m4a = ByteArray(4) { 0 } + "ftyp".encodeToByteArray() + ByteArray(500) { 7 }
        for (data in listOf(flac, ogg, wav, m4a)) {
            assertNull(updateId3Tag(data, TagEdits(title = "x")), data.decodeToString(0, 4))
        }
    }

    @Test
    fun arbitraryUntaggedBytesAreRefusedEvenWithoutAKnownContainerMagic() {
        val unknown = "not-a-known-container".encodeToByteArray() + ByteArray(500) { 7 }
        assertNull(updateId3Tag(unknown, TagEdits(title = "x")))
    }

    @Test
    fun malformedMpegSyncWordsAreNotEnoughToAuthorizePrepending() {
        val reservedVersion = byteArrayOf(0xFF.toByte(), 0xEB.toByte(), 0x90.toByte(), 0x00) + ByteArray(100)
        val invalidBitrate = byteArrayOf(0xFF.toByte(), 0xFB.toByte(), 0xF0.toByte(), 0x00) + ByteArray(100)
        assertNull(updateId3Tag(reservedVersion, TagEdits(title = "x")))
        assertNull(updateId3Tag(invalidBitrate, TagEdits(title = "x")))
    }

    @Test
    fun emptyAndTinyInputsAreRefusedNotCrashed() {
        for (data in listOf(ByteArray(0), ByteArray(1), ByteArray(3) { 'I'.code.toByte() })) {
            assertNull(updateId3Tag(data, TagEdits(title = "x")))
        }
    }

    @Test
    fun everyTruncationOfARealTagIsHandledWithoutThrowing() {
        // The reader must survive arbitrary garbage: a file can be truncated
        // anywhere, and a tag editor that throws mid-scan is a crashed app.
        val file = Id3TestTags.build(
            major = 4,
            frames = listOf(TestFrame("TIT2", utf8Body("Название")), artFrame(size = 900), commentFrame("hi")),
            padding = 16,
        ) + mp3Payload(64)

        for (length in 0..file.size) {
            val prefix = file.copyOfRange(0, length)
            Id3Tags.read(prefix)
            Id3Tags.tagLength(prefix)
            Id3Tags.refusalOf(prefix)
            val out = updateId3Tag(prefix, TagEdits(title = "T"))
            // Whatever comes back must itself be a readable tag.
            if (out != null) assertNotNull(Id3Tags.read(out), "output at truncation $length")
        }
    }

    @Test
    fun corruptedBytesAnywhereNeverProduceGarbageOutput() {
        val file = Id3TestTags.build(
            major = 3,
            frames = listOf(TestFrame("TIT2", latin1Body("Title")), artFrame(size = 400)),
            padding = 8,
        ) + mp3Payload(32)

        for (index in file.indices step 7) {
            for (value in listOf(0x00, 0x01, 0x7F, 0x80, 0xFF)) {
                val mutated = file.copyOf()
                mutated[index] = value.toByte()
                val out = updateId3Tag(mutated, TagEdits(title = "T"))
                if (out != null) {
                    val info = assertNotNull(Id3Tags.read(out), "index $index value $value")
                    assertEquals("T", info.title, "index $index value $value")
                }
            }
        }
    }

    // ---------------------------------------------------------------- exotic headers

    @Test
    fun aV23ExtendedHeaderIsSkippedAndDropped() {
        // 2.3: a plain big-endian size that excludes its own four bytes.
        val ext = Id3TestTags.plain(6) + byteArrayOf(0, 0) + Id3TestTags.plain(0)
        val file = Id3TestTags.build(
            major = 3,
            frames = listOf(TestFrame("TIT2", latin1Body("Old")), artFrame(size = 300)),
            headerFlags = 0x40,
            extendedHeader = ext,
        ) + mp3Payload()

        val info = assertNotNull(Id3Tags.read(file), "extended header should not defeat the parse")
        assertEquals(listOf("TIT2", "APIC"), info.frameIds)

        val out = assertNotNull(updateId3Tag(file, TagEdits(title = "New")))
        assertEquals(0, out[5].toInt() and 0x40, "the rewritten tag declares no extended header")
        assertEquals("New", assertNotNull(Id3Tags.read(out)).title)
        assertContentEquals(artFrame(size = 300).body, Id3TestTags.frameBody(out, "APIC"))
    }

    @Test
    fun aV24ExtendedHeaderIsSkippedAndDropped() {
        // 2.4: a syncsafe size that includes its own four bytes.
        val ext = Id3TestTags.syncsafe(6) + byteArrayOf(1, 0)
        val file = Id3TestTags.build(
            major = 4,
            frames = listOf(TestFrame("TIT2", utf8Body("Old")), artFrame(size = 300)),
            headerFlags = 0x40,
            extendedHeader = ext,
        ) + mp3Payload()

        assertEquals(listOf("TIT2", "APIC"), assertNotNull(Id3Tags.read(file)).frameIds)
        val out = assertNotNull(updateId3Tag(file, TagEdits(title = "New")))
        assertEquals(0, out[5].toInt() and 0x40)
        assertContentEquals(artFrame(size = 300).body, Id3TestTags.frameBody(out, "APIC"))
    }

    @Test
    fun aNoOpPreservesExtendedHeadersAndFootersByteForByte() {
        val v23Extended = Id3TestTags.plain(6) + byteArrayOf(0, 0) + Id3TestTags.plain(0)
        val withExtendedHeader = Id3TestTags.build(
            major = 3,
            frames = listOf(TestFrame("TIT2", latin1Body("Old")), artFrame(size = 64)),
            headerFlags = 0x40,
            extendedHeader = v23Extended,
            padding = 17,
        ) + mp3Payload()
        val withFooter = Id3TestTags.build(
            major = 4,
            frames = listOf(TestFrame("TIT2", utf8Body("Old")), artFrame(size = 64)),
            withFooter = true,
            padding = 17,
        ) + mp3Payload()

        for (file in listOf(withExtendedHeader, withFooter)) {
            assertContentEquals(file, assertNotNull(updateId3Tag(file, TagEdits())))
        }
    }

    @Test
    fun anImplausibleExtendedHeaderIsRefused() {
        val ext = Id3TestTags.plain(9999) + byteArrayOf(0, 0)
        val file = Id3TestTags.build(
            major = 3,
            frames = listOf(TestFrame("TIT2", latin1Body("x"))),
            headerFlags = 0x40,
            extendedHeader = ext,
        ) + mp3Payload()

        assertEquals(Id3Refusal.BAD_EXTENDED_HEADER, Id3Tags.refusalOf(file))
        assertNull(updateId3Tag(file, TagEdits(title = "y")))
    }

    @Test
    fun aV24FooterIsAccountedForSoTheAudioIsNotClipped() {
        val audio = mp3Payload()
        val file = Id3TestTags.build(
            major = 4,
            frames = listOf(TestFrame("TIT2", utf8Body("Old")), artFrame(size = 200)),
            withFooter = true,
        ) + audio

        val tagLength = assertNotNull(Id3Tags.tagLength(file))
        assertEquals(file.size - audio.size, tagLength, "the footer counts towards the tag length")

        val out = assertNotNull(updateId3Tag(file, TagEdits(title = "New")))
        val info = assertNotNull(Id3Tags.read(out))
        assertEquals("New", info.title)
        assertContentEquals(audio, out.copyOfRange(info.totalLength, out.size), "audio must not be clipped or doubled")
        assertEquals(0, out[5].toInt() and 0x10, "the rewritten tag declares no footer")
    }

    @Test
    fun aV24FooterFlagWithoutAFooterIsRefusedInsteadOfDeletingAudio() {
        val tag = Id3TestTags.build(
            major = 4,
            frames = listOf(TestFrame("TIT2", utf8Body("Old"))),
        ).also { it[5] = (it[5].toInt() or 0x10).toByte() }
        val audio = mp3Payload()
        val file = tag + audio

        assertEquals(tag.size + Id3Codec.FOOTER_SIZE, Id3Tags.tagLength(file))
        assertEquals(Id3Refusal.BAD_FOOTER, Id3Tags.refusalOf(file))
        assertNull(updateId3Tag(file, TagEdits(title = "New")))
        assertContentEquals(audio, file.copyOfRange(tag.size, file.size))
    }

    @Test
    fun anInconsistentV24FooterIsRefused() {
        val file = Id3TestTags.build(
            major = 4,
            frames = listOf(TestFrame("TIT2", utf8Body("Old"))),
            withFooter = true,
        ) + mp3Payload()
        val footer = assertNotNull(Id3Tags.tagLength(file)) - Id3Codec.FOOTER_SIZE
        val corrupt = file.copyOf().also { it[footer + 9] = (it[footer + 9].toInt() xor 1).toByte() }

        assertEquals(Id3Refusal.BAD_FOOTER, Id3Tags.refusalOf(corrupt))
        assertNull(updateId3Tag(corrupt, TagEdits(artist = "New")))
    }

    // ---------------------------------------------------------------- id3v1 trailer

    @Test
    fun anEditThatChangesSomethingRemovesTheId3v1Trailer() {
        for (major in versions) {
            val audio = mp3Payload()
            val file = Id3TestTags.build(
                major = major,
                frames = listOf(TestFrame("TIT2", latin1Body("Old")), artFrame(size = 200)),
            ) + audio + Id3TestTags.v1Trailer(title = "Old v1 title")

            val out = assertNotNull(updateId3Tag(file, TagEdits(title = "New")), "v2.$major")
            val info = assertNotNull(Id3Tags.read(out))

            assertEquals("New", info.title, "v2.$major")
            assertEquals(0, Id3v1.trailerLength(out), "the stale v1 trailer must be gone (v2.$major)")
            assertContentEquals(
                audio,
                out.copyOfRange(info.totalLength, out.size),
                "only the trailer goes — the audio is untouched (v2.$major)",
            )
        }
    }

    @Test
    fun aNoOpEditLeavesTheId3v1TrailerExactlyWhereItWas() {
        val file = Id3TestTags.build(
            major = 3,
            frames = listOf(TestFrame("TIT2", latin1Body("Old")), artFrame(size = 200)),
            padding = 64,
        ) + mp3Payload() + Id3TestTags.v1Trailer()

        val out = assertNotNull(updateId3Tag(file, TagEdits()))
        assertContentEquals(file, out, "a no-op rewrite must stay usable as a probe")
        assertEquals(Id3v1.TRAILER_SIZE, Id3v1.trailerLength(out))
    }

    @Test
    fun anEnhancedTrailerIsRefusedUntilItsExtraFieldsCanBePreserved() {
        val file = Id3TestTags.build(3, listOf(TestFrame("TIT2", latin1Body("Old")))) +
            mp3Payload() + Id3TestTags.v1ExtendedTrailer() + Id3TestTags.v1Trailer()
        assertNull(updateId3Tag(file, TagEdits(artist = "New")))
        assertContentEquals(file, updateId3Tag(file, TagEdits()))
    }

    @Test
    fun stackedId3v1TrailersAllGoTogether() {
        // A tagger that appends a block without removing the old one. Only the
        // last is ever read, so removing just that one promotes an older lie.
        val audio = mp3Payload()
        val file = Id3TestTags.build(3, listOf(TestFrame("TIT2", latin1Body("Old")))) + audio +
            Id3TestTags.v1Trailer(title = "Older", artist = "Older artist") +
            Id3TestTags.v1Trailer(title = "Newer", artist = "Newer artist")

        assertEquals(2 * Id3v1.TRAILER_SIZE, Id3v1.trailerLength(file))

        val out = assertNotNull(updateId3Tag(file, TagEdits(title = "New")))
        val info = assertNotNull(Id3Tags.read(out))
        assertEquals(0, Id3v1.trailerLength(out))
        assertContentEquals(audio, out.copyOfRange(info.totalLength, out.size))
    }

    @Test
    fun stackingDeeperThanTheCapIsReportedUpToTheCap() {
        // The cap is what lets a caller holding only the tail of a file get the
        // same answer as one holding all of it.
        val audio = mp3Payload()
        var file = Id3TestTags.build(3, listOf(TestFrame("TIT2", latin1Body("Old")))) + audio
        repeat(Id3v1.MAX_STACKED_TRAILERS + 1) { file += Id3TestTags.v1Trailer() }

        assertEquals(Id3v1.MAX_STACKED_TRAILERS * Id3v1.TRAILER_SIZE, Id3v1.trailerLength(file))
        assertEquals(
            Id3v1.trailerLength(file),
            Id3v1.trailerLength(file.copyOfRange(file.size - Id3v1.MAX_TRAILER_SIZE, file.size)),
            "the tail alone must answer the same as the whole file",
        )
    }

    @Test
    fun aTagPlusBlockWithNoTrailerBehindItIsNotTouched() {
        val audio = mp3Payload()
        val orphan = Id3TestTags.v1ExtendedTrailer()
        val file = Id3TestTags.build(3, listOf(TestFrame("TIT2", latin1Body("Old")))) + audio + orphan

        // Found only by counting back from a `TAG` block, so without one there is
        // nothing here this codec claims to recognise.
        assertEquals(0, Id3v1.trailerLength(file))

        val out = assertNotNull(updateId3Tag(file, TagEdits(title = "New")))
        val info = assertNotNull(Id3Tags.read(out))
        assertContentEquals(audio + orphan, out.copyOfRange(info.totalLength, out.size))
    }

    @Test
    fun aFileWithOnlyAnId3v1TrailerGainsAV2TagAndLosesTheV1() {
        val audio = mp3Payload()
        val file = audio + Id3TestTags.v1Trailer(title = "Only v1")

        val out = assertNotNull(updateId3Tag(file, TagEdits(title = "Fresh")))
        val info = assertNotNull(Id3Tags.read(out))
        assertEquals("Fresh", info.title)
        assertEquals(0, Id3v1.trailerLength(out))
        assertContentEquals(audio, out.copyOfRange(info.totalLength, out.size))
    }

    @Test
    fun aTrailerThatWouldOverlapTheTagIsIgnoredRatherThanCutAudio() {
        // Almost all tag, and `TAG` falls 128 bytes from the end by coincidence —
        // inside the tag's own frame data, not after the audio.
        val tag = Id3TestTags.build(3, listOf(TestFrame("TXXX", ByteArray(300) { 1 })))
        val audio = mp3Payload(size = 60)
        val file = tag + audio
        val at = file.size - Id3v1.TRAILER_SIZE
        assertTrue(at in Id3Codec.HEADER_SIZE until tag.size, "fixture must put the match inside the tag")
        for (i in "TAG".indices) file[at + i] = "TAG"[i].code.toByte()

        assertEquals(Id3v1.TRAILER_SIZE, Id3v1.trailerLength(file), "the coincidence does look like a trailer")

        val out = assertNotNull(updateId3Tag(file, TagEdits(title = "New")))
        val info = assertNotNull(Id3Tags.read(out))
        assertContentEquals(
            file.copyOfRange(tag.size, file.size),
            out.copyOfRange(info.totalLength, out.size),
            "no audio may be cut on the strength of three bytes",
        )
        assertContentEquals(
            file.copyOfRange(Id3Codec.HEADER_SIZE + Id3Codec.FRAME_HEADER_SIZE, tag.size),
            Id3TestTags.frameBody(out, "TXXX"),
            "and the frame those bytes really belong to is intact",
        )
    }

    @Test
    fun theStreamingPathDropsTheSameTrailerAsAWholeFileRewrite() {
        val audio = mp3Payload()
        val file = Id3TestTags.build(3, listOf(TestFrame("TIT2", latin1Body("Old")), artFrame(size = 300))) +
            audio + Id3TestTags.v1Trailer()
        val edits = TagEdits(title = "New")

        // What a streaming caller does at both ends: header, then exactly the
        // tag, then just enough of the tail to know where to stop.
        val tagLength = assertNotNull(Id3Tags.tagLength(file.copyOfRange(0, Id3Tags.HEADER_SIZE)))
        val tail = file.copyOfRange(file.size - Id3v1.MAX_TRAILER_SIZE, file.size)
        val update = assertNotNull(Id3Tags.buildUpdate(file.copyOfRange(0, tagLength), edits, tail = tail))

        assertEquals(Id3v1.TRAILER_SIZE, Id3Tags.droppedTrailerLength(tail, edits))
        assertEquals(0, Id3Tags.droppedTrailerLength(tail, TagEdits()), "nothing changed, nothing went stale")

        val rebuilt = update.tag +
            file.copyOfRange(update.replacedLength, file.size - Id3Tags.droppedTrailerLength(tail, edits))
        assertContentEquals(updateId3Tag(file, edits), rebuilt)
    }

    // ---------------------------------------------------------------- api shape

    @Test
    fun buildUpdateWorksFromTheLeadingBytesAlone() {
        val audio = mp3Payload()
        val file = Id3TestTags.build(3, listOf(TestFrame("TIT2", latin1Body("Old")), artFrame(size = 300))) + audio

        // What a streaming caller does: read the header, ask how long the tag
        // is, read exactly that much, and never load the audio at all.
        val header = file.copyOfRange(0, Id3Codec.HEADER_SIZE)
        val tagLength = assertNotNull(Id3Tags.tagLength(header))
        val prefix = file.copyOfRange(0, tagLength)

        val update = assertNotNull(Id3Tags.buildUpdate(prefix, TagEdits(title = "New")))
        assertEquals(tagLength, update.replacedLength)

        val rebuilt = update.tag + file.copyOfRange(update.replacedLength, file.size)
        assertContentEquals(updateId3Tag(file, TagEdits(title = "New")), rebuilt)
        assertContentEquals(audio, rebuilt.copyOfRange(update.tag.size, rebuilt.size))
    }

    @Test
    fun tagLengthReportsZeroForAnUntaggedFileAndNullWhenTooShort() {
        assertEquals(0, Id3Tags.tagLength(mp3Payload()))
        assertNull(Id3Tags.tagLength(ByteArray(2)))
        assertNull(Id3Tags.tagLength("ID3".encodeToByteArray()))
    }

    @Test
    fun refusalIsNullForHealthyAndUntaggedInput() {
        assertNull(Id3Tags.refusalOf(mp3Payload()))
        assertNull(Id3Tags.refusalOf(Id3TestTags.build(3, listOf(TestFrame("TIT2", latin1Body("x")))) + mp3Payload()))
    }

    @Test
    fun tagEditsKnowsWhenItIsEmpty() {
        assertTrue(TagEdits().isEmpty)
        assertTrue(!TagEdits(title = "").isEmpty)
    }

    @Test
    fun aByteOrderMarkBeforeEachUtf16ValueIsNotPartOfTheValue() {
        // A tagger may write the mark before every string of a multi-value frame (ID3v2.4 names the encoding
        // "UTF-16 with BOM" per string). Read as text, the second mark is an invisible first letter: a second
        // "Pop" that is not the first one.
        val tag = Id3TestTags.build(
            major = 4,
            frames = listOf(
                TestFrame("TPE1", Id3TestTags.utf16Body("Gorillaz\u0000\uFEFFBootie Brown")),
                TestFrame("TCON", Id3TestTags.utf16Body("Rock\u0000\uFEFFPop")),
            ),
        )
        assertEquals(listOf("Gorillaz", "Bootie Brown"), Id3Tags.textValues(tag, "TPE1"))
        assertEquals(listOf("Rock", "Pop"), GenreTags.id3Genres(tag))
    }
}
