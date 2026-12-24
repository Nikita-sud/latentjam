/*
 * Copyright (c) 2026 LatentJam Project
 * SPDX-License-Identifier: Apache-2.0
 */
package io.github.nikitasud.latentjam.library.tags

import kotlin.test.Test
import kotlin.test.assertEquals

/** Clearing the total of a "number/total" text whose first half is no number saves, and keeps that half. */
internal class ClearedTotalTest {

    private fun vorbis(vararg pairs: Pair<String, String>): List<Pair<TagCodec, ByteArray>> = listOf(
        FlacTagCodec to FlacFixtures.file(
            FlacFixtures.VORBIS_COMMENT to FlacFixtures.comments("TITLE" to "Old", *pairs),
            FlacFixtures.PADDING to ByteArray(500),
        ),
        OggTagCodec to OggFixtures.opus("TITLE" to "Old", *pairs),
    )

    private fun stored(codec: TagCodec, file: ByteArray, key: String): List<String> {
        val source = ByteArraySource(file)
        val comments = if (codec === FlacTagCodec) FlacTagCodec.identityComments(source) else OggTagCodec.identityComments(source)
        return comments!!.filter { it.first == key }.map { it.second }
    }

    @Test
    fun flacAndOpusKeepWhatStandsBeforeTheTotal() {
        val cases = listOf("A1/12" to listOf("A1"), "/12" to emptyList(), " / 12" to emptyList(), "3/12" to listOf("3"), "1200/12" to listOf("1200"))
        for ((raw, left) in cases) {
            for ((codec, file) in vorbis("TRACKNUMBER" to raw, "DISCNUMBER" to raw)) {
                val out = CodecAssertions.assertWriteMatchesExpectation(
                    codec, file, TagEdits(title = "New", trackTotal = "", discTotal = ""),
                )
                assertEquals(left, stored(codec, out, "TRACKNUMBER"), raw)
                assertEquals(left, stored(codec, out, "DISCNUMBER"), raw)
                CodecAssertions.assertWriteMatchesExpectation(codec, file, TagEdits(title = "New", trackTotal = "15"))
            }
        }
    }

    @Test
    fun aTotalFieldBesideThePairAndAnEmptyEntryBeforeItAreClearedToo() {
        for ((codec, file) in vorbis("TRACKNUMBER" to "A1/12", "TRACKTOTAL" to "10") + vorbis("TRACKNUMBER" to "", "TRACKNUMBER" to "3/12")) {
            CodecAssertions.assertWriteMatchesExpectation(codec, file, TagEdits(trackTotal = ""))
        }
    }

    @Test
    fun mp3KeepsWhatStandsBeforeTheTotal() {
        for ((raw, left) in listOf("A1/12" to "A1", "A1" to "A1", "/12" to null, "1200/1300" to "1200", "3/12" to "3")) {
            for (major in listOf(3, 4)) {
                val frames = listOf("TRCK", "TPOS").map { TestFrame(it, Id3TestTags.latin1Body(raw)) }
                val file = Id3TestTags.build(major, frames, padding = 512) + Id3TestTags.mp3Payload()
                val out = CodecAssertions.assertWriteMatchesExpectation(
                    Id3TagCodec, file, TagEdits(title = "New", trackTotal = "", discTotal = ""),
                )
                val fields = Id3Tags.readFields(out)!!
                assertEquals(left, fields.track, raw)
                assertEquals(left, fields.disc, raw)
            }
        }
    }
}
