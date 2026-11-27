/*
 * Copyright (c) 2026 LatentJam Project
 * SPDX-License-Identifier: Apache-2.0
 */
package io.github.nikitasud.latentjam.app

import kotlinx.cinterop.ExperimentalForeignApi
import kotlinx.cinterop.addressOf
import kotlinx.cinterop.usePinned
import platform.AVFoundation.AVMediaTypeAudio
import platform.AVFoundation.AVMediaTypeVideo
import platform.AVFoundation.AVMetadataCommonKeyAlbumName
import platform.AVFoundation.AVMetadataCommonKeyArtist
import platform.AVFoundation.AVMetadataCommonKeyTitle
import platform.AVFoundation.AVMetadataItem
import platform.AVFoundation.AVURLAsset
import platform.AVFoundation.commonKey
import platform.AVFoundation.commonMetadata
import platform.AVFoundation.duration
import platform.AVFoundation.stringValue
import platform.AVFoundation.tracksWithMediaType
import platform.CoreMedia.CMTimeGetSeconds
import platform.Foundation.NSData
import platform.Foundation.NSFileManager
import platform.Foundation.NSTemporaryDirectory
import platform.Foundation.NSURL
import platform.Foundation.NSUUID
import platform.Foundation.dataWithBytes
import platform.posix.memcpy
import kotlin.io.encoding.Base64
import kotlin.test.Test
import kotlin.test.assertEquals
import kotlin.test.assertFalse
import kotlin.test.assertTrue

/**
 * The sound of a picked video, taken into the imported folder (issue #44). The videos are real ones, two seconds of
 * a black 16 by 16 picture made with ffmpeg, one with a quiet 440 Hz tone in AAC and one with no audio track.
 */
@OptIn(ExperimentalForeignApi::class)
class VideoAudioImportIosTest {
    private val manager = NSFileManager.defaultManager

    private fun withFiles(block: (String, String) -> Unit) {
        val root = NSTemporaryDirectory() + "latentjam-video-import-test-${NSUUID().UUIDString}"
        val source = "$root/source"
        val target = "$root/imported"
        assertTrue(manager.createDirectoryAtPath(source, true, null, null))
        assertTrue(manager.createDirectoryAtPath(target, true, null, null))
        try { block(source, target) } finally { manager.removeItemAtPath(root, null) }
    }

    private fun write(path: String, bytes: ByteArray) {
        val data = bytes.usePinned { NSData.dataWithBytes(it.addressOf(0), bytes.size.toULong()) }
        assertTrue(manager.createFileAtPath(path, data, null))
    }

    /** The file's bytes as text of one character each, to look for what must and must not be in it. */
    private fun fileText(path: String): String {
        val data = manager.contentsAtPath(path) ?: return ""
        val bytes = ByteArray(data.length.toInt())
        if (bytes.isNotEmpty()) bytes.usePinned { memcpy(it.addressOf(0), data.bytes, data.length) }
        return CharArray(bytes.size) { (bytes[it].toInt() and 0xFF).toChar() }.concatToString()
    }

    private fun names(directory: String): List<String> =
        manager.contentsOfDirectoryAtPath(directory, null).orEmpty().map { it as String }.sorted()

    private fun stagingLeftovers(): List<String> =
        names(NSTemporaryDirectory()).filter { it.startsWith("latentjam-video-audio-") }

    private fun importVideo(source: String, target: String, name: String, consumeSource: Boolean = false) =
        importSoundOfVideo(
            manager,
            NSURL.fileURLWithPath(target, isDirectory = true),
            NSURL.fileURLWithPath("$source/$name"),
            consumeSource,
        )

    @Test
    fun aVideoBecomesAnM4aThatHoldsItsSoundAndNoPicture() = withFiles { source, target ->
        write("$source/Evening talk.mp4", Base64.decode(VIDEO_WITH_SOUND))

        assertEquals(ImportOutcome.IMPORTED, importVideo(source, target, "Evening talk.mp4"))

        assertEquals(listOf("Evening talk.m4a"), names(target))
        val track = AVURLAsset(NSURL.fileURLWithPath("$target/Evening talk.m4a"), null)
        assertEquals(1, track.tracksWithMediaType(AVMediaTypeAudio).size)
        assertEquals(0, track.tracksWithMediaType(AVMediaTypeVideo).size)
        val seconds = CMTimeGetSeconds(track.duration)
        assertTrue(seconds in 1.8..2.3, "the track is $seconds s long")
        // Not the picker's copy: the listener's own file stays.
        assertTrue(manager.fileExistsAtPath("$source/Evening talk.mp4"))
        assertEquals(emptyList(), stagingLeftovers())
    }

    @Test
    fun theTitleOfTheVideoIsTheTitleOfTheTrack() = withFiles { source, target ->
        write("$source/clip.mov", Base64.decode(VIDEO_WITH_SOUND))

        assertEquals(ImportOutcome.IMPORTED, importVideo(source, target, "clip.mov"))

        val track = AVURLAsset(NSURL.fileURLWithPath("$target/clip.m4a"), null)
        val title = track.commonMetadata.map { it as AVMetadataItem }
            .firstOrNull { it.commonKey == AVMetadataCommonKeyTitle }?.stringValue
        assertEquals("An evening talk", title)
    }

    @Test
    fun aVideoWithoutSoundImportsNothing() = withFiles { source, target ->
        write("$source/mute.mp4", Base64.decode(VIDEO_WITHOUT_SOUND))

        assertEquals(ImportOutcome.FAILED, importVideo(source, target, "mute.mp4"))

        assertEquals(emptyList(), names(target))
        assertEquals(emptyList(), stagingLeftovers())
    }

    @Test
    fun aFileThatIsNoVideoImportsNothing() = withFiles { source, target ->
        write("$source/notes.mp4", ByteArray(4096) { (it * 7).toByte() })

        assertEquals(ImportOutcome.FAILED, importVideo(source, target, "notes.mp4"))

        assertEquals(emptyList(), names(target))
        assertEquals(emptyList(), stagingLeftovers())
    }

    @Test
    fun thePickersCopyOfAVideoIsGoneAfterwardsWhateverTheOutcome() = withFiles { source, target ->
        write("$source/talk.mp4", Base64.decode(VIDEO_WITH_SOUND))
        write("$source/mute.mp4", Base64.decode(VIDEO_WITHOUT_SOUND))

        assertEquals(ImportOutcome.IMPORTED, importVideo(source, target, "talk.mp4", consumeSource = true))
        assertEquals(ImportOutcome.FAILED, importVideo(source, target, "mute.mp4", consumeSource = true))

        assertFalse(manager.fileExistsAtPath("$source/talk.mp4"))
        assertFalse(manager.fileExistsAtPath("$source/mute.mp4"))
        assertEquals(listOf("talk.m4a"), names(target))
    }

    @Test
    fun aSecondVideoOfTheSameNameDoesNotReplaceTheFirstTrack() = withFiles { source, target ->
        write("$source/talk.mp4", Base64.decode(VIDEO_WITH_SOUND))
        write("$target/talk.m4a", byteArrayOf(1, 2, 3))

        assertEquals(ImportOutcome.IMPORTED, importVideo(source, target, "talk.mp4"))

        assertEquals(listOf("talk (2).m4a", "talk.m4a"), names(target))
        assertEquals(3UL, manager.contentsAtPath("$target/talk.m4a")?.length)
    }

    @Test
    fun onlyTheTitleArtistAndAlbumOfTheVideoGoIntoTheTrack() = withFiles { source, target ->
        write("$source/walk.mov", Base64.decode(CAMERA_VIDEO))

        assertEquals(ImportOutcome.IMPORTED, importVideo(source, target, "walk.mov"))

        val track = AVURLAsset(NSURL.fileURLWithPath("$target/walk.m4a"), null)
        val common = track.commonMetadata.map { it as AVMetadataItem }
        assertEquals("A walk", common.firstOrNull { it.commonKey == AVMetadataCommonKeyTitle }?.stringValue)
        assertEquals("The walker", common.firstOrNull { it.commonKey == AVMetadataCommonKeyArtist }?.stringValue)
        assertEquals("Walks", common.firstOrNull { it.commonKey == AVMetadataCommonKeyAlbumName }?.stringValue)
        // Where, when and with what the video was recorded stays with the video: a track gets shared.
        val text = fileText("$target/walk.m4a")
        for (kept in listOf("A walk", "The walker", "Walks")) assertTrue(text.contains(kept), "the track lacks $kept")
        for (private in listOf("48.8584", "TestMake", "TestModel", "2026-01-02", "TestComment")) {
            assertFalse(text.contains(private), "the track holds $private")
        }
    }

    @Test
    fun tagsWithNoCommonNameDoNotReachTheTrack() = withFiles { source, target ->
        // The other way a place gets into a video. Handed over as they are, these tags were all in the track; the
        // track is built from the three common names only, so none of them is, the title included: the track then
        // goes by the video's file name.
        write("$source/keyed.mov", Base64.decode(KEYED_TAGS_VIDEO))

        assertEquals(ImportOutcome.IMPORTED, importVideo(source, target, "keyed.mov"))

        val text = fileText("$target/keyed.m4a")
        for (private in listOf("48.8584", "TestMake", "TestModel", "2026-01-02")) {
            assertFalse(text.contains(private), "the track holds $private")
        }
    }

    private companion object {
        /** ffmpeg: 2 s, H.264 16x16 at 1 fps, AAC 8 kHz mono, title "An evening talk", artist "The speaker". */
        const val VIDEO_WITH_SOUND =
            "AAAAIGZ0eXBpc29tAAACAGlzb21pc28yYXZjMW1wNDEAAAAIZnJlZQAACthtZGF03gIATGF2YzYyLjExLjEwMAAB9GVRmHAU2jLr+Ge/1LuXJE" +
            "iRIkSRA2atmrZq2atmraNjo2OjY6NbNWzVs1np2enZ6wz07PTs9YWdnZ2dnZ2dnmwEjwygn+TAwMDAxsGBpQYGllllllllllllllllllllllll" +
            "llllllllllllllllllllllllllllllllllllllllllllllllllllllllllllllllllllllllllllllllllllllllllllllllllllllllllllll" +
            "llllllllllllllllllllllllllllll4AAAAq8GBf//q9xF6b3m2Ui3lizYINkj7u94MjY0IC0gY29yZSAxNjUgcjMyMjIgYjM1NjA1YSAtIEgu" +
            "MjY0L01QRUctNCBBVkMgY29kZWMgLSBDb3B5bGVmdCAyMDAzLTIwMjUgLSBodHRwOi8vd3d3LnZpZGVvbGFuLm9yZy94MjY0Lmh0bWwgLSBvcH" +
            "Rpb25zOiBjYWJhYz0xIHJlZj0xNiBkZWJsb2NrPTE6MDowIGFuYWx5c2U9MHgzOjB4MTMzIG1lPXVtaCBzdWJtZT0xMCBwc3k9MSBwc3lfcmQ9" +
            "MS4wMDowLjAwIG1peGVkX3JlZj0xIG1lX3JhbmdlPTI0IGNocm9tYV9tZT0xIHRyZWxsaXM9MiA4eDhkY3Q9MSBjcW09MCBkZWFkem9uZT0yMS" +
            "wxMSBmYXN0X3Bza2lwPTEgY2hyb21hX3FwX29mZnNldD0tMiB0aHJlYWRzPTEgbG9va2FoZWFkX3RocmVhZHM9MSBzbGljZWRfdGhyZWFkcz0w" +
            "IG5yPTAgZGVjaW1hdGU9MSBpbnRlcmxhY2VkPTAgYmx1cmF5X2NvbXBhdD0wIGNvbnN0cmFpbmVkX2ludHJhPTAgYmZyYW1lcz04IGJfcHlyYW" +
            "1pZD0yIGJfYWRhcHQ9MiBiX2JpYXM9MCBkaXJlY3Q9MyB3ZWlnaHRiPTEgb3Blbl9nb3A9MCB3ZWlnaHRwPTIga2V5aW50PTI1MCBrZXlpbnRf" +
            "bWluPTEgc2NlbmVjdXQ9NDAgaW50cmFfcmVmcmVzaD0wIHJjX2xvb2thaGVhZD02MCByYz1jcmYgbWJ0cmVlPTEgY3JmPTIzLjAgcWNvbXA9MC" +
            "42MCBxcG1pbj0wIHFwbWF4PTY5IHFwc3RlcD00IGlwX3JhdGlvPTEuNDAgYXE9MToxLjAwAIAAAAAQZYiBAALf/vfTP8yy7JolgQDSMoDkGxIE" +
            "LmKQvb/+1/58a/Aee73JE5EsO5JRA58hzSWCwfMS8E4GB1DQDVD1w8GIrtPU9oDs/3LaAro7DgDSMoDkGxEIKCEAyN8f/2//K9eePYUUUNp81d" +
            "knd0hqtAksTYb4mgS0UUUUIBEYyAbtgA4QBHWyAdBzQFeeff9oF+m/2DABfhKDgADMMoDoGxMIKCEAmFQ2F1//c/+6eb+BeHfloDHVK4dnmUBt" +
            "60pRObe0WWCU10101s5kcoCUR5EP4If8QBHskBX7dgDI46DXgAAAA5PMVwAAAAGQs0AAOADOMoDoGxIMJiEAyN7f/H+LPu+gBgYHBJ7xDSexJ9" +
            "F7eTs8QJeOuqEo0HoIpOBgYGBgYG5mQSiOVABztEA1O4wAjpZAOPsAV7p+Z7QK+xf4vMBfiKDgAMwygOgbEgwYIQMIQCorC1//Z/+Wc+fifQmS" +
            "/KVpwv6QaqsNZIjKQ1kDlyaB+Z+U/Kd9mmmmOLBKIkGuQB54AK+gAfdIC/36AGUZ5GvAAAALa5aE8lgAAAGSSaAAHADSMoDkGxEIKCEAyN8f/2" +
            "/++uPavoTzzwmSq9zNmWuCYyTqRMuK4OWB555556REoDngFc7MA38YAcUAaG0BXnnv+0C/TfumAC+qoOAAzDKA7BsTCCghALisLr/+3/98e3Xs" +
            "FhYlndEXmDC9adMtZMTyWkm+LPIUTyzyzrCwqUCUBjIBuzAL4AA8LABXusABlGeRrwAAAClihRPBQAAABkRHAADgAM4ygOgbEwgoIQCYpC+v/7" +
            "3/23fl9AJCQmmsV2d2D8VaY2EiKAQ0U/xR4CrDHCaRnZ2GkAgPIh/DD/JD8kPN9wV557/tAr5r3ewF+OoOAAAACUGaCC2IK//+8ADQMoDoGxEI" +
            "KGEAqKwvb/0/nXXD9RevdtC5Ir/MmZ66J3xlThpHE9Qt2AdA8888884CXcHdIBx4ADwAHcAPIAMozyNeAAAAW88KJ5LAAAAEjE0AAOAAzjKA6B" +
            "sSCCghAMje3/9z/53f1fwJZfkb8kOqND8Ua9WyZCEtY3lKah+f+R/I5ZZZBSAz2AG7mgG/UAK7GwDmc0BXun5ntAv7H+PZAM/eqDgAzjKA6BsS" +
            "DCYhAKisLX/8X/tqr8v1ASEhLE0u6MZ63O5c6yCGTt90PAIQkJCQkJyeaQUDmAK8ACvaAO4AeYAZRnka8AAAAFmhBPAAAAACRUcAAOAAzDKA9j" +
            "QYMEIGEIBUVhef/7n/zVc+fZ+4NMHQI0EDkTD90brlIsIuieRr4bmVcHKPpn0zVl69ezzWBEUDEADwgBXyAHkAOzkAG1xQ4FYAAAAzojxEUAAA" +
            "AB8KEAADgADSMoDkGxEMGCEDCEAuKwuP/r/5XOevifgRRRPDzNL/oCq8yuSgthydNQtiiiiiiiiVCgUiNSQC+cAvrgB0UAvs4AMrg73eQAAADH" +
            "dL5FcAAAABJBHAADgAzjKA6BsSDBghAwhAMjdf9v9qzOPh9xdCdcuaIyNYNzSmCoQkZXKCHae8EGRskF8p+k6pCQm7k+SwUBEa0AG/mgF8AAc8" +
            "AaO0BXnn3/aBfwf9myAZ+SgOAMYyrdSWclazP0rv9P8dSsulTXMyIkSIgIXKpCOEmKOTq3CdyqTjAIGnEL2FIYW4QmCJooE7+HJ3a2P4xA0wha" +
            "wBC/XwCOTiYQnmNET0OTJ2yEI2IIZ3TkMdg8Ank4NwnjcqTyeHwOiQZSIYHDkMLbrCQTg2CeIx+Bgzf7YQCPHgt2fSyYiExg3dggyB1fZI1/Vk" +
            "xlJkB9F0gQHMI4vBd9vU8EIKqAF93JjJj8Wm8gFIKWQSTgF1gJkKTMLoO6AEBkx4L3nif/P7PH3GH4D4iPeD9X6HDZD0TjC3i/v+hw3AeidAW5" +
            "Pq+VlWTaMYTX9rsZVcxFgJk5+PCkJyMBk5+PCkJyMBs+12M1ZNorAtnxasJg0UAs25sJg0UAs25tBg0lLLKc7M5SyynPPOUsspzzzlLLKc7M1L" +
            "LKc885Syyg881LLKDzzUrsoPPNSyyg881LLKDzzUssoPPNSyyhc8xLLJFzzGMskXPMYyyRc8xjLJFzzG7LJLM8xuyySzPMbsskszzG7LJLM5Ru" +
            "ynSzOUbsskszzG7KdLM5RuynZc5RuynSzPMbsp0szlGMp0szlG7KdrM5XuynOzpK92U52ZyvdlOdnAAQ4ykRQy0VSqu9zeruS5IkiRIiQBpoUd" +
            "GmhTQ1mJoayKaGsimhprXWyitWrhlnWderf3vPq05MqTJwRpvOWRvPDkbzw5G88ORvPDkNnh+G88Pw3nh+G/eH4b9y+De5ZDe5fBvcvg3uXwb3" +
            "L4N7l8G9y+De5fBvcvg3uXwb3L4HuXwb3L4HvN8Qe83wn3P8J9z/Cfc/wn3P8J9z/Cfc/wn3P8J9z/Cfc/wn3P8J9z/Cfd/4d93/h33f+Hfd/4" +
            "d938zuh/M7ofzcAAAAXtbW9vdgAAAGxtdmhkAAAAAAAAAAAAAAAAAAAD6AAAB9AAAQAAAQAAAAAAAAAAAAAAAAEAAAAAAAAAAAAAAAAAAAABAA" +
            "AAAAAAAAAAAAAAAABAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAwAAAmF0cmFrAAAAXHRraGQAAAADAAAAAAAAAAAAAAABAAAAAAAA" +
            "B9AAAAAAAAAAAAAAAAAAAAAAAAEAAAAAAAAAAAAAAAAAAAABAAAAAAAAAAAAAAAAAABAAAAAABAAAAAQAAAAAAAkZWR0cwAAABxlbHN0AAAAAA" +
            "AAAAEAAAfQAAAAAAABAAAAAAHZbWRpYQAAACBtZGhkAAAAAAAAAAAAAAAAAABAAAAAgABVxAAAAAAALWhkbHIAAAAAAAAAAHZpZGUAAAAAAAAA" +
            "AAAAAABWaWRlb0hhbmRsZXIAAAABhG1pbmYAAAAUdm1oZAAAAAEAAAAAAAAAAAAAACRkaW5mAAAAHGRyZWYAAAAAAAAAAQAAAAx1cmwgAAAAAQ" +
            "AAAURzdGJsAAAAwHN0c2QAAAAAAAAAAQAAALBhdmMxAAAAAAAAAAEAAAAAAAAAAAAAAAAAAAAAABAAEABIAAAASAAAAAAAAAABDExhdmMgbGli" +
            "eDI2NAAAAAAAAAAAAAAAAAAAAAAAAAAAGP//AAAANmF2Y0MBZAAK/+EAGWdkAAqscgRewEQAAAMABAAAAwAIPEiWEYABAAZo6EOPLIv9+PgAAA" +
            "AAEHBhc3AAAAABAAAAAQAAABRidHJ0AAAAAAAAC1AAAAAAAAAAGHN0dHMAAAAAAAAAAQAAAAIAAEAAAAAAFHN0c3MAAAAAAAAAAQAAAAEAAAAc" +
            "c3RzYwAAAAAAAAABAAAAAQAAAAEAAAABAAAAHHN0c3oAAAAAAAAAAAAAAAIAAALHAAAADQAAABhzdGNvAAAAAAAAAAIAAAEPAAAGXQAAApF0cm" +
            "FrAAAAXHRraGQAAAADAAAAAAAAAAAAAAACAAAAAAAAB9AAAAAAAAAAAAAAAAEBAAAAAAEAAAAAAAAAAAAAAAAAAAABAAAAAAAAAAAAAAAAAABA" +
            "AAAAAAAAAAAAAAAAAAAkZWR0cwAAABxlbHN0AAAAAAAAAAEAAAfQAAAEAAABAAAAAAIJbWRpYQAAACBtZGhkAAAAAAAAAAAAAAAAAAAfQAAAQo" +
            "BVxAAAAAAALWhkbHIAAAAAAAAAAHNvdW4AAAAAAAAAAAAAAABTb3VuZEhhbmRsZXIAAAABtG1pbmYAAAAQc21oZAAAAAAAAAAAAAAAJGRpbmYA" +
            "AAAcZHJlZgAAAAAAAAABAAAADHVybCAAAAABAAABeHN0YmwAAAB+c3RzZAAAAAAAAAABAAAAbm1wNGEAAAAAAAAAAQAAAAAAAAAAAAEAEAAAAA" +
            "AfQAAAAAAANmVzZHMAAAAAA4CAgCUAAgAEgICAF0AVAAAAAAAfQAAAHgQFgICABRWIVuUABoCAgAECAAAAFGJ0cnQAAAAAAAAfQAAAHgQAAAAg" +
            "c3R0cwAAAAAAAAACAAAAEAAABAAAAAABAAACgAAAAChzdHNjAAAAAAAAAAIAAAABAAAAAQAAAAEAAAACAAAACAAAAAEAAABYc3RzegAAAAAAAA" +
            "AAAAAAEQAAAN8AAAA/AAAASwAAAFcAAABWAAAAXgAAAEwAAABYAAAATgAAAFUAAABRAAAAVAAAAF8AAABYAAAAWAAAAcUAAADIAAAAHHN0Y28A" +
            "AAAAAAAAAwAAADAAAAPWAAAGagAAABpzZ3BkAQAAAHJvbGwAAAACAAAAAf//AAAAHHNiZ3AAAAAAcm9sbAAAAAEAAAARAAAAAQAAAId1ZHRhAA" +
            "AAf21ldGEAAAAAAAAAIWhkbHIAAAAAAAAAAG1kaXJhcHBsAAAAAAAAAAAAAAAAUmlsc3QAAAAnqW5hbQAAAB9kYXRhAAAAAQAAAABBbiBldmVu" +
            "aW5nIHRhbGsAAAAjqUFSVAAAABtkYXRhAAAAAQAAAABUaGUgc3BlYWtlcg=="

        /**
         * ffmpeg: 1 s of AAC 8 kHz mono in a QuickTime file tagged the way a camera tags its videos: title "A walk",
         * artist, album, and with them a place, the camera's make and model, the day of the recording and a comment.
         */
        const val CAMERA_VIDEO =
            "AAAAFGZ0eXBxdCAgAAACAHF0ICAAAAAId2lkZQAABXFtZGF03gIATGF2YzYyLjExLjEwMAACFGVRmHAk01xW5+2V49pLlyREiRIkSQGjJoya" +
            "MtmrZq2a5VlOVZTlWU4rE4rE4rEx0bHRs9O2Kw2Kw4rEs7Ozs7Ozs7SY4Co//2xImSiSgiBgYGBgY2DAxuU3LLKDSyyyyyyyyyyyyyyyyyyy" +
            "yyyyyyyyyyyyyyyyyyyyyyyyyyyyyyyyyyyyyyyyyyyyyyyyyyyyyyyyyyyyyyyyyyyyyyyyyyyyyyyyyyyyyyyyyyyyyyyyyyyyyyyyyyyy" +
            "yyyyyyyyyyyyyyyyyyyyyyyyyyyyy8AA1DKA7BsTDBQhAIhAwhALisL9f/9H/67vxXH31+4WFiy70S3wZAJk9BAKbpqo6jQSiRIyLCbf2d/Z" +
            "ksLCwsLBkTEgoCI6QBu7WAG7jgE+3AC/m6YCcT4OW36CYOIOIOP9HgUqrhhxBxBxGL3dREHEH4AA2DKA6BsSDBQhAIhAxhALisL6//q//nvj" +
            "c49tfcTTf5quyTqLfPbWhyuKZku1YuD/J/m/zTTTTTHjgMQZoB3RydoB0drADPvpAR9GQFfedsAUvUJbQ2iygKLB7lEZAQlgCiwLAEO8GQAA" +
            "cADWMoD2NhgwQgMQgIwgFxWF8f/1f/1vnvXHtf6g0wVEzRUrnrhvaXusmNRT8omyNI5YRr3a91Pn11010kZG7LAuE04CfdHE2gK8nBgBv8AA" +
            "n1UAK+doAFKfAy2t9GmAYBgnMlSx49KAAADXrkdCaABwANQygPY2GDBCAxCAhCAXFYXt//V//dU9+p97+4EHERoE9OYnxp639QrVCO0ykpz5" +
            "6XhNlnlnlnCwsLCwsKgBNIJRHGgBXk0QDU9TACPkyAeH5gD1x5Q5ZqAAAAynYOVwJwAAADGe1BjAAOAA1DKA9jYYBEIIEIBEIGMThsTj/+l/" +
            "+s55m/vz9/vsFijHTx1xQ2qsc7C1+L9xIWg1QuDhJo1aNXHVNJNIgoLDYFhYMsR36BEAaewBXkxANb0cgAAAD/pSwAAAAD3Jo3WAAAABlGdB" +
            "rwAAAC2OWgLywAAADISaAAHAAOIygKIQDY0GChCARCBjCAXFYX0//vf/nl7r64n+gKM2TNk9qTdhUk19XtcAep2Xg8iSwDtv9X+olevXr14s" +
            "KhkiO/gHSAV5MwDf1wBHg5gHWc4BvVoaX4kfDmGmGmTmdW5MY5DTDTDTDVOogKBphpnAAM4yrVRWGk1ZNv01v/9v/urzlJtEiRIkSBLhSYzW" +
            "8C7D5XP+6IEBJ46HEQCT6GxyXQDqm7weee4ZPB89Ug8hk+1Y8JUY/9/wG8fQ/1HFv7/1DnH//6WoALnTOhzq0Ekmk8+Rjl/RENxe4L17X6EN" +
            "m+shniw9P5F1jn73nDzW64pj4CU3GWMysZRw2IgaeuKVaSU3dLGY2d1Gds9jz2DlfVc0tyZ20WOWR1CxFJXIlkdQtRSVyNKOoWowVyKQfULI" +
            "4K5GlHULI4K5FJHULI8K5FJjULI8K5FJjULIxFcikH4FkdSuRSV8i1GpXIpK7BZHUDiKSuw2jqNkUldgsjqNkUldgsjqNkSldgsj8BsikrsU" +
            "kdQsZSVyNKU4WopK+00kdQsjSV+AARwyi+YVTM9fP78a1LkkkkSJERAa58rTnNuca58rTObc4rnytMm3OBL7sIytM5tyIYMrTc25yGB9pubc" +
            "5DBlabmdchgfa55nXOaB9rnmdc5oH2uebc5zbn2ueZ1zm3Ptc+VbnNufa58q3Obchrnyrc5tyGufK05zbnGufK0zm3IVz5Wmc25xXPlaZzbn" +
            "FQZWm+bc5Dz5Wm5tzkMGVpubc5DBlabm3OQwZWm5tznNA+03M65zQPtc83AAAAQFbW9vdgAAAGxtdmhkAAAAAAAAAAAAAAAAAAAD6AAAA+gA" +
            "AQAAAQAAAAAAAAAAAAAAAAEAAAAAAAAAAAAAAAAAAAABAAAAAAAAAAAAAAAAAABAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAgAA" +
            "AsV0cmFrAAAAXHRraGQAAAADAAAAAAAAAAAAAAABAAAAAAAAA+gAAAAAAAAAAAAAAAEBAAAAAAEAAAAAAAAAAAAAAAAAAAABAAAAAAAAAAAA" +
            "AAAAAABAAAAAAAAAAAAAAAAAAAAkZWR0cwAAABxlbHN0AAAAAAAAAAEAAAPoAAAEAAABAAAAAAI9bWRpYQAAACBtZGhkAAAAAAAAAAAAAAAA" +
            "AAAfQAAAI0B//wAAAAAALWhkbHIAAAAAbWhscnNvdW4AAAAAAAAAAAAAAAAMU291bmRIYW5kbGVyAAAB6G1pbmYAAAAQc21oZAAAAAAAAAAA" +
            "AAAALGhkbHIAAAAAZGhscnVybCAAAAAAAAAAAAAAAAALRGF0YUhhbmRsZXIAAAAkZGluZgAAABxkcmVmAAAAAAAAAAEAAAAMdXJsIAAAAAEA" +
            "AAGAc3RibAAAALpzdHNkAAAAAAAAAAEAAACqbXA0YQAAAAAAAAABAAEAAAAAAAAAAQAQ//4AAB9AAAAAAAQAAAAAAAAAAAAAAAACAAAAXndh" +
            "dmUAAAAMZnJtYW1wNGEAAAAMbXA0YQAAAAAAAAA2ZXNkcwAAAAADgICAJQABAASAgIAXQBUAAAAAACZeAAAmXgWAgIAFFYhW5QAGgICAAQIA" +
            "AAAIAAAAAAAAABhjaGFuAAAAAABkAAEAAAAAAAAAAAAAACBzdHRzAAAAAAAAAAIAAAAIAAAEAAAAAAEAAANAAAAAHHN0c2MAAAAAAAAAAQAA" +
            "AAEAAAAJAAAAAQAAADhzdHN6AAAAAAAAAAAAAAAJAAAA5gAAAHIAAABrAAAAcQAAAGsAAAB5AAAAcgAAASYAAAC5AAAAFHN0Y28AAAAAAAAA" +
            "AQAAACQAAAAac2dwZAEAAAByb2xsAAAAAgAAAAH//wAAABxzYmdwAAAAAHJvbGwAAAABAAAACQAAAAEAAADMdWR0YQAAABapQVJUAApVxFRo" +
            "ZSB3YWxrZXIAAAASqW5hbQAGVcRBIHdhbGsAAAARqWFsYgAFVcRXYWxrcwAAABapZGF5AApVxDIwMjYtMDEtMDIAAAAXqWRlcwALVcRUZXN0" +
            "Q29tbWVudAAAABepY210AAtVxFRlc3RDb21tZW50AAAAFKltYWsACFXEVGVzdE1ha2UAAAAVqW1vZAAJVcRUZXN0TW9kZWwAAAAeqXh5egAS" +
            "VcQrNDguODU4NCswMDIuMjk0NS8="

        /**
         * ffmpeg (`-movflags use_metadata_tags`): the same second of sound with the same facts written as keyed tags
         * (`com.apple.quicktime.location.ISO6709`, `.make`, `.model`, `.creationdate`, `.title`). AVFoundation reads
         * every one of them as a tag with no common name.
         */
        const val KEYED_TAGS_VIDEO =
            "AAAAFGZ0eXBxdCAgAAACAHF0ICAAAAAId2lkZQAABXFtZGF03gIATGF2YzYyLjExLjEwMAACFGVRmHAk01xW5+2V49pLlyREiRIkSQGjJoya" +
            "MtmrZq2a5VlOVZTlWU4rE4rE4rEx0bHRs9O2Kw2Kw4rEs7Ozs7Ozs7SY4Co//2xImSiSgiBgYGBgY2DAxuU3LLKDSyyyyyyyyyyyyyyyyyyy" +
            "yyyyyyyyyyyyyyyyyyyyyyyyyyyyyyyyyyyyyyyyyyyyyyyyyyyyyyyyyyyyyyyyyyyyyyyyyyyyyyyyyyyyyyyyyyyyyyyyyyyyyyyyyyyy" +
            "yyyyyyyyyyyyyyyyyyyyyyyyyyyyy8AA1DKA7BsTDBQhAIhAwhALisL9f/9H/67vxXH31+4WFiy70S3wZAJk9BAKbpqo6jQSiRIyLCbf2d/Z" +
            "ksLCwsLBkTEgoCI6QBu7WAG7jgE+3AC/m6YCcT4OW36CYOIOIOP9HgUqrhhxBxBxGL3dREHEH4AA2DKA6BsSDBQhAIhAxhALisL6//q//nvj" +
            "c49tfcTTf5quyTqLfPbWhyuKZku1YuD/J/m/zTTTTTHjgMQZoB3RydoB0drADPvpAR9GQFfedsAUvUJbQ2iygKLB7lEZAQlgCiwLAEO8GQAA" +
            "cADWMoD2NhgwQgMQgIwgFxWF8f/1f/1vnvXHtf6g0wVEzRUrnrhvaXusmNRT8omyNI5YRr3a91Pn11010kZG7LAuE04CfdHE2gK8nBgBv8AA" +
            "n1UAK+doAFKfAy2t9GmAYBgnMlSx49KAAADXrkdCaABwANQygPY2GDBCAxCAhCAXFYXt//V//dU9+p97+4EHERoE9OYnxp639QrVCO0ykpz5" +
            "6XhNlnlnlnCwsLCwsKgBNIJRHGgBXk0QDU9TACPkyAeH5gD1x5Q5ZqAAAAynYOVwJwAAADGe1BjAAOAA1DKA9jYYBEIIEIBEIGMThsTj/+l/" +
            "+s55m/vz9/vsFijHTx1xQ2qsc7C1+L9xIWg1QuDhJo1aNXHVNJNIgoLDYFhYMsR36BEAaewBXkxANb0cgAAAD/pSwAAAAD3Jo3WAAAABlGdB" +
            "rwAAAC2OWgLywAAADISaAAHAAOIygKIQDY0GChCARCBjCAXFYX0//vf/nl7r64n+gKM2TNk9qTdhUk19XtcAep2Xg8iSwDtv9X+olevXr14s" +
            "KhkiO/gHSAV5MwDf1wBHg5gHWc4BvVoaX4kfDmGmGmTmdW5MY5DTDTDTDVOogKBphpnAAM4yrVRWGk1ZNv01v/9v/urzlJtEiRIkSBLhSYzW" +
            "8C7D5XP+6IEBJ46HEQCT6GxyXQDqm7weee4ZPB89Ug8hk+1Y8JUY/9/wG8fQ/1HFv7/1DnH//6WoALnTOhzq0Ekmk8+Rjl/RENxe4L17X6EN" +
            "m+shniw9P5F1jn73nDzW64pj4CU3GWMysZRw2IgaeuKVaSU3dLGY2d1Gds9jz2DlfVc0tyZ20WOWR1CxFJXIlkdQtRSVyNKOoWowVyKQfULI" +
            "4K5GlHULI4K5FJHULI8K5FJjULI8K5FJjULIxFcikH4FkdSuRSV8i1GpXIpK7BZHUDiKSuw2jqNkUldgsjqNkUldgsjqNkSldgsj8BsikrsU" +
            "kdQsZSVyNKU4WopK+00kdQsjSV+AARwyi+YVTM9fP78a1LkkkkSJERAa58rTnNuca58rTObc4rnytMm3OBL7sIytM5tyIYMrTc25yGB9pubc" +
            "5DBlabmdchgfa55nXOaB9rnmdc5oH2uebc5zbn2ueZ1zm3Ptc+VbnNufa58q3Obchrnyrc5tyGufK05zbnGufK0zm3IVz5Wmc25xXPlaZzbn" +
            "FQZWm+bc5Dz5Wm5tzkMGVpubc5DBlabm3OQwZWm5tznNA+03M65zQPtc83AAAAV3bW9vdgAAAGxtdmhkAAAAAAAAAAAAAAAAAAAD6AAAA+gA" +
            "AQAAAQAAAAAAAAAAAAAAAAEAAAAAAAAAAAAAAAAAAAABAAAAAAAAAAAAAAAAAABAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAgAA" +
            "AsV0cmFrAAAAXHRraGQAAAADAAAAAAAAAAAAAAABAAAAAAAAA+gAAAAAAAAAAAAAAAEBAAAAAAEAAAAAAAAAAAAAAAAAAAABAAAAAAAAAAAA" +
            "AAAAAABAAAAAAAAAAAAAAAAAAAAkZWR0cwAAABxlbHN0AAAAAAAAAAEAAAPoAAAEAAABAAAAAAI9bWRpYQAAACBtZGhkAAAAAAAAAAAAAAAA" +
            "AAAfQAAAI0B//wAAAAAALWhkbHIAAAAAbWhscnNvdW4AAAAAAAAAAAAAAAAMU291bmRIYW5kbGVyAAAB6G1pbmYAAAAQc21oZAAAAAAAAAAA" +
            "AAAALGhkbHIAAAAAZGhscnVybCAAAAAAAAAAAAAAAAALRGF0YUhhbmRsZXIAAAAkZGluZgAAABxkcmVmAAAAAAAAAAEAAAAMdXJsIAAAAAEA" +
            "AAGAc3RibAAAALpzdHNkAAAAAAAAAAEAAACqbXA0YQAAAAAAAAABAAEAAAAAAAAAAQAQ//4AAB9AAAAAAAQAAAAAAAAAAAAAAAACAAAAXndh" +
            "dmUAAAAMZnJtYW1wNGEAAAAMbXA0YQAAAAAAAAA2ZXNkcwAAAAADgICAJQABAASAgIAXQBUAAAAAACZeAAAmXgWAgIAFFYhW5QAGgICAAQIA" +
            "AAAIAAAAAAAAABhjaGFuAAAAAABkAAEAAAAAAAAAAAAAACBzdHRzAAAAAAAAAAIAAAAIAAAEAAAAAAEAAANAAAAAHHN0c2MAAAAAAAAAAQAA" +
            "AAEAAAAJAAAAAQAAADhzdHN6AAAAAAAAAAAAAAAJAAAA5gAAAHIAAABrAAAAcQAAAGsAAAB5AAAAcgAAASYAAAC5AAAAFHN0Y28AAAAAAAAA" +
            "AQAAACQAAAAac2dwZAEAAAByb2xsAAAAAgAAAAH//wAAABxzYmdwAAAAAHJvbGwAAAABAAAACQAAAAEAAAI+dWR0YQAAAjZtZXRhAAAAAAAA" +
            "ACFoZGxyAAAAAAAAAABtZHRhAAAAAAAAAAAAAAAAAAAAAQlrZXlzAAAAAAAAAAcAAAAhbWR0YWNvbS5hcHBsZS5xdWlja3RpbWUudGl0bGUA" +
            "AAAibWR0YWNvbS5hcHBsZS5xdWlja3RpbWUuYXJ0aXN0AAAAIW1kdGFjb20uYXBwbGUucXVpY2t0aW1lLmFsYnVtAAAALG1kdGFjb20uYXBw" +
            "bGUucXVpY2t0aW1lLmxvY2F0aW9uLklTTzY3MDkAAAAgbWR0YWNvbS5hcHBsZS5xdWlja3RpbWUubWFrZQAAACFtZHRhY29tLmFwcGxlLnF1" +
            "aWNrdGltZS5tb2RlbAAAAChtZHRhY29tLmFwcGxlLnF1aWNrdGltZS5jcmVhdGlvbmRhdGUAAAEAaWxzdAAAAB4AAAABAAAAFmRhdGEAAAAB" +
            "AAAAAEEgd2FsawAAACIAAAACAAAAGmRhdGEAAAABAAAAAFRoZSB3YWxrZXIAAAAdAAAAAwAAABVkYXRhAAAAAQAAAABXYWxrcwAAACoAAAAE" +
            "AAAAImRhdGEAAAABAAAAACs0OC44NTg0KzAwMi4yOTQ1LwAAACAAAAAFAAAAGGRhdGEAAAABAAAAAFRlc3RNYWtlAAAAIQAAAAYAAAAZZGF0" +
            "YQAAAAEAAAAAVGVzdE1vZGVsAAAAMAAAAAcAAAAoZGF0YQAAAAEAAAAAMjAyNi0wMS0wMlQwMzowNDowNSswMTAw"

        /** The same picture with no audio track. */
        const val VIDEO_WITHOUT_SOUND =
            "AAAAIGZ0eXBpc29tAAACAGlzb21pc28yYXZjMW1wNDEAAAAIZnJlZQAAAtxtZGF0AAACrwYF//+r3EXpvebZSLeWLNgg2SPu73gyNjQgLSBjb3" +
            "JlIDE2NSByMzIyMiBiMzU2MDVhIC0gSC4yNjQvTVBFRy00IEFWQyBjb2RlYyAtIENvcHlsZWZ0IDIwMDMtMjAyNSAtIGh0dHA6Ly93d3cudmlk" +
            "ZW9sYW4ub3JnL3gyNjQuaHRtbCAtIG9wdGlvbnM6IGNhYmFjPTEgcmVmPTE2IGRlYmxvY2s9MTowOjAgYW5hbHlzZT0weDM6MHgxMzMgbWU9dW" +
            "1oIHN1Ym1lPTEwIHBzeT0xIHBzeV9yZD0xLjAwOjAuMDAgbWl4ZWRfcmVmPTEgbWVfcmFuZ2U9MjQgY2hyb21hX21lPTEgdHJlbGxpcz0yIDh4" +
            "OGRjdD0xIGNxbT0wIGRlYWR6b25lPTIxLDExIGZhc3RfcHNraXA9MSBjaHJvbWFfcXBfb2Zmc2V0PS0yIHRocmVhZHM9MSBsb29rYWhlYWRfdG" +
            "hyZWFkcz0xIHNsaWNlZF90aHJlYWRzPTAgbnI9MCBkZWNpbWF0ZT0xIGludGVybGFjZWQ9MCBibHVyYXlfY29tcGF0PTAgY29uc3RyYWluZWRf" +
            "aW50cmE9MCBiZnJhbWVzPTggYl9weXJhbWlkPTIgYl9hZGFwdD0yIGJfYmlhcz0wIGRpcmVjdD0zIHdlaWdodGI9MSBvcGVuX2dvcD0wIHdlaW" +
            "dodHA9MiBrZXlpbnQ9MjUwIGtleWludF9taW49MSBzY2VuZWN1dD00MCBpbnRyYV9yZWZyZXNoPTAgcmNfbG9va2FoZWFkPTYwIHJjPWNyZiBt" +
            "YnRyZWU9MSBjcmY9MjMuMCBxY29tcD0wLjYwIHFwbWluPTAgcXBtYXg9NjkgcXBzdGVwPTQgaXBfcmF0aW89MS40MCBhcT0xOjEuMDAAgAAAAB" +
            "BliIEAAt/+99M/zLLsmiWBAAAACUGaCC2IK//+8AAAAw5tb292AAAAbG12aGQAAAAAAAAAAAAAAAAAAAPoAAAH0AABAAABAAAAAAAAAAAAAAAA" +
            "AQAAAAAAAAAAAAAAAAAAAAEAAAAAAAAAAAAAAAAAAEAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAACAAACXXRyYWsAAABcdGtoZAAAAA" +
            "MAAAAAAAAAAAAAAAEAAAAAAAAH0AAAAAAAAAAAAAAAAAAAAAAAAQAAAAAAAAAAAAAAAAAAAAEAAAAAAAAAAAAAAAAAAEAAAAAAEAAAABAAAAAA" +
            "ACRlZHRzAAAAHGVsc3QAAAAAAAAAAQAAB9AAAAAAAAEAAAAAAdVtZGlhAAAAIG1kaGQAAAAAAAAAAAAAAAAAAEAAAACAAFXEAAAAAAAtaGRscg" +
            "AAAAAAAAAAdmlkZQAAAAAAAAAAAAAAAFZpZGVvSGFuZGxlcgAAAAGAbWluZgAAABR2bWhkAAAAAQAAAAAAAAAAAAAAJGRpbmYAAAAcZHJlZgAA" +
            "AAAAAAABAAAADHVybCAAAAABAAABQHN0YmwAAADAc3RzZAAAAAAAAAABAAAAsGF2YzEAAAAAAAAAAQAAAAAAAAAAAAAAAAAAAAAAEAAQAEgAAA" +
            "BIAAAAAAAAAAEMTGF2YyBsaWJ4MjY0AAAAAAAAAAAAAAAAAAAAAAAAAAAY//8AAAA2YXZjQwFkAAr/4QAZZ2QACqxyBF7ARAAAAwAEAAADAAg8" +
            "SJYRgAEABmjoQ48si/34+AAAAAAQcGFzcAAAAAEAAAABAAAAFGJ0cnQAAAAAAAALUAAAAAAAAAAYc3R0cwAAAAAAAAABAAAAAgAAQAAAAAAUc3" +
            "RzcwAAAAAAAAABAAAAAQAAABxzdHNjAAAAAAAAAAEAAAABAAAAAgAAAAEAAAAcc3RzegAAAAAAAAAAAAAAAgAAAscAAAANAAAAFHN0Y28AAAAA" +
            "AAAAAQAAADAAAAA9dWR0YQAAADVtZXRhAAAAAAAAACFoZGxyAAAAAAAAAABtZGlyYXBwbAAAAAAAAAAAAAAAAAhpbHN0"
    }
}
