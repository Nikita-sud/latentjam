/*
 * Copyright (c) 2026 LatentJam Project
 * SPDX-License-Identifier: Apache-2.0
 */
package io.github.nikitasud.latentjam.app

import kotlin.test.Test
import kotlin.test.assertEquals
import kotlin.test.assertFalse
import kotlin.test.assertTrue

class VideoAudioImportTest {

    @Test
    fun `the track is named after the video with the audio extension`() {
        assertEquals("Evening talk.m4a", audioFileNameOfVideo("Evening talk.mp4"))
        assertEquals("Evening talk.m4a", audioFileNameOfVideo("Evening talk.MOV"))
        assertEquals("clip.final.m4a", audioFileNameOfVideo("clip.final.m4v"))
        // What a provider hands over as a path keeps only its last part.
        assertEquals("Evening talk.m4a", audioFileNameOfVideo("primary:Movies/Evening talk.mp4"))
    }

    @Test
    fun `a name without an extension keeps all of itself`() {
        assertEquals("Lecture 12.m4a", audioFileNameOfVideo("Lecture 12"))
        // Not an extension: too long, or not letters and digits.
        assertEquals("Vol. 2 - the long one.m4a", audioFileNameOfVideo("Vol. 2 - the long one"))
        assertEquals("version 1.0 beta.m4a", audioFileNameOfVideo("version 1.0 beta"))
    }

    @Test
    fun `characters a file name cannot hold are replaced`() {
        assertEquals("What_ A _talk_ _1_2_.m4a", audioFileNameOfVideo("What? A \"talk\" <1|2>.mp4"))
        assertEquals("a_b_c.m4a", audioFileNameOfVideo("a\tb\u0000c.mp4"))
        assertEquals("C__clips_talk.m4a", audioFileNameOfVideo("C:\\clips\\talk.mp4"))
        // Digits alone are a number at the end of a name, not an extension.
        assertEquals("Lecture.12.m4a", audioFileNameOfVideo("Lecture.12"))
    }

    @Test
    fun `a name that leaves nothing gets a plain one`() {
        assertEquals("Video.m4a", audioFileNameOfVideo(null))
        assertEquals("Video.m4a", audioFileNameOfVideo(""))
        assertEquals("Video.m4a", audioFileNameOfVideo("   "))
        assertEquals("Video.m4a", audioFileNameOfVideo(".mp4"))
        assertEquals("Video.m4a", audioFileNameOfVideo("..."))
    }

    @Test
    fun `a hidden or padded name is brought into the open`() {
        assertEquals("hidden.m4a", audioFileNameOfVideo(".hidden.mp4"))
        assertEquals("padded.m4a", audioFileNameOfVideo("  padded .mp4"))
    }

    @Test
    fun `a very long name is cut without splitting a character`() {
        val long = audioFileNameOfVideo("я".repeat(300) + ".mp4")
        assertEquals("я".repeat(VIDEO_AUDIO_NAME_LENGTH) + ".m4a", long)
        // An emoji is two UTF-16 units; the cut must not leave half of one.
        val emoji = audioFileNameOfVideo("a" + "\uD83C\uDFB5".repeat(200) + ".mp4")
        assertTrue(emoji.endsWith(".m4a"))
        assertFalse(emoji.removeSuffix(".m4a").last().isHighSurrogate())
        assertTrue(emoji.removeSuffix(".m4a").length <= VIDEO_AUDIO_NAME_LENGTH)
    }

    @Test
    fun `a long name in a script of many bytes a character still fits a file name`() {
        // A file name is limited in bytes, not characters, and these scripts take three for each.
        for (character in listOf("語", "한", "क", "ก")) {
            val stem = audioFileNameOfVideo(character.repeat(100) + ".mp4").removeSuffix(".m4a")
            assertEquals(character.repeat(VIDEO_AUDIO_NAME_BYTES / 3), stem)
            assertTrue(stem.encodeToByteArray().size <= VIDEO_AUDIO_NAME_BYTES)
        }
        // Four bytes each, two UTF-16 units each: the cut keeps whole characters.
        val notes = audioFileNameOfVideo("\uD83C\uDFB5".repeat(80) + ".mp4").removeSuffix(".m4a")
        assertEquals("\uD83C\uDFB5".repeat(VIDEO_AUDIO_NAME_BYTES / 4), notes)
    }

    @Test
    fun `only files named as videos are taken for their sound`() {
        assertTrue(isVideoFileName("talk.mp4"))
        assertTrue(isVideoFileName("TALK.MOV"))
        assertTrue(isVideoFileName("clip.m4v"))
        // The other names of the same two containers: a picker that offers MPEG-4 and QuickTime movies offers these.
        assertTrue(isVideoFileName("clip.mpg4"))
        assertTrue(isVideoFileName("clip.QT"))
        assertFalse(isVideoFileName("song.m4a"))
        assertFalse(isVideoFileName("song.mp3"))
        assertFalse(isVideoFileName("mp4"))
        assertFalse(isVideoFileName(null))
    }
}

class VideoAudioImportMessageTest {
    @Test
    fun `every way an import ends has a message of its own`() {
        val messages = VideoAudioImportOutcome.entries.map(::videoAudioImportMessage)
        assertEquals(VideoAudioImportOutcome.entries.size, messages.toSet().size)
    }
}
