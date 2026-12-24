/*
 * Copyright (c) 2026 LatentJam Project
 * SPDX-License-Identifier: Apache-2.0
 */
package io.github.nikitasud.latentjam.playback

import android.os.Handler
import android.os.Message
import androidx.media3.common.C
import androidx.media3.common.MediaItem
import androidx.media3.common.PlaybackParameters
import androidx.media3.common.Player
import androidx.media3.common.Timeline
import androidx.media3.common.util.Clock
import androidx.media3.common.util.HandlerWrapper
import androidx.media3.common.util.StuckPlayerDetector
import androidx.media3.exoplayer.ExoPlayer
import androidx.media3.exoplayer.source.SinglePeriodTimeline
import androidx.media3.extractor.DefaultExtractorInput
import androidx.media3.extractor.PositionHolder
import androidx.media3.extractor.mp3.Mp3Extractor
import java.io.ByteArrayOutputStream
import java.lang.reflect.Proxy
import kotlin.math.abs
import kotlin.test.Test
import kotlin.test.assertEquals
import kotlin.test.assertFalse
import kotlin.test.assertNotEquals
import kotlin.test.assertNull
import kotlin.test.assertTrue

internal class StatedLengthTest {

    // --- Media3's own detector, driven by a clock of its own ---

    /** Media3's real detector over a track that states [statedMs] and plays [realMs]; when it gives up, or null. */
    private fun stuckAtMs(timeoutMs: Int, statedMs: Long, realMs: Long): Long? {
        val timeline = SinglePeriodTimeline(statedMs * 1000L, true, false, false, null, MediaItem.EMPTY)
        var nowMs = 0L
        var listener: Player.Listener? = null
        val player = Proxy.newProxyInstance(Player::class.java.classLoader, arrayOf(Player::class.java)) { _, method, args ->
            when (method.name) {
                "addListener" -> { listener = args[0] as Player.Listener; null }
                "getCurrentTimeline" -> timeline
                "getPlaybackParameters" -> PlaybackParameters.DEFAULT
                "getCurrentPosition" -> nowMs
                "isPlaying", "getPlayWhenReady" -> true
                "getPlaybackState" -> Player.STATE_READY
                "getCurrentAdGroupIndex", "getCurrentAdIndexInAdGroup" -> C.INDEX_UNSET
                else -> when (method.returnType) {
                    Boolean::class.javaPrimitiveType -> false
                    Int::class.javaPrimitiveType -> 0
                    Long::class.javaPrimitiveType -> 0L
                    else -> null
                }
            }
        } as Player
        val due = sortedMapOf<Int, Long>()
        var callback: Handler.Callback? = null
        val handler = Proxy.newProxyInstance(HandlerWrapper::class.java.classLoader, arrayOf(HandlerWrapper::class.java)) { _, method, args ->
            when (method.name) {
                "sendEmptyMessageDelayed" -> { due[args[0] as Int] = nowMs + (args[1] as Int); true }
                "removeMessages" -> { due.remove(args[0] as Int); null }
                else -> null
            }
        } as HandlerWrapper
        val clock = Proxy.newProxyInstance(Clock::class.java.classLoader, arrayOf(Clock::class.java)) { _, method, args ->
            when (method.name) {
                "elapsedRealtime", "currentTimeMillis", "uptimeMillis" -> nowMs
                "createHandler" -> { callback = args[1] as Handler.Callback; handler }
                else -> null
            }
        } as Clock
        var stuck: Long? = null
        // The other three timeouts are out of the way: this position moves, as the sound does.
        StuckPlayerDetector(player, { if (stuck == null) stuck = nowMs }, clock, NEVER, NEVER, timeoutMs, NEVER)
        listener!!.onEvents(player, Player.Events(androidx.media3.common.FlagSet.Builder().build()))
        while (stuck == null) {
            val (what, atMs) = due.entries.minByOrNull { it.value } ?: break
            if (atMs > realMs) break
            due.remove(what)
            nowMs = atMs
            callback!!.handleMessage(Message().apply { this.what = what })
        }
        return stuck
    }

    @Test
    fun aTrackThatOutlastsItsStatedLengthIsNotCutOffAsStuck() {
        // Media3's own figure, as the bug was: a minute past the stated end of a 240 s track.
        assertEquals(159_000L, stuckAtMs(ExoPlayer.DEFAULT_STUCK_PLAYING_NOT_ENDING_TIMEOUT_MS, statedMs = 99_000, realMs = 240_000))
        assertNull(stuckAtMs(PLAYING_PAST_STATED_END_TIMEOUT_MS, statedMs = 99_000, realMs = 240_000))
        // A long recording at the extreme: 320 kbps in the first frame, 32 on average.
        assertNull(stuckAtMs(PLAYING_PAST_STATED_END_TIMEOUT_MS, statedMs = 3_600_000, realMs = 36_000_000))
        // Not "off", which would take Media3's default wake lock away with it.
        assertNotEquals(Int.MAX_VALUE, PLAYING_PAST_STATED_END_TIMEOUT_MS)
    }

    // --- What the loader finds out ---

    /** An MP3 of silent-sized frames at [firstKbps], then [restKbps], with no Xing or VBRI header. */
    private fun mp3(firstKbps: Int, restKbps: Int, frames: Int): ByteArray = ByteArrayOutputStream().apply {
        repeat(frames) { index ->
            val kbps = if (index == 0) firstKbps else restKbps
            val frame = ByteArray(144 * kbps * 1000 / 44_100)
            frame[0] = 0xFF.toByte()
            frame[1] = 0xFB.toByte()
            frame[2] = (BITRATES.indexOf(kbps) + 1 shl 4).toByte()
            write(frame)
        }
    }.toByteArray()

    private fun readThrough(bytes: ByteArray): Pair<UnderstatedLengths, Capture> {
        val lengths = UnderstatedLengths()
        val output = Capture()
        runExtractor(DecodedPcmExtractor(Mp3Extractor(), length = StatedLengthCheck(URI, lengths)), bytes, output)
        return lengths to output
    }

    @Test
    fun anMp3WithoutASeekHeaderIsFoundToOutlastTheLengthItsFirstFrameStates() {
        val (lengths, output) = readThrough(mp3(firstKbps = 256, restKbps = 96, frames = 2_000))
        val statedUs = output.seekMap!!.durationUs
        val lastUs = output.tracks.values.single().times.last()
        assertTrue(statedUs < 20_000_000L && lastUs > 52_000_000L, "states $statedUs, holds $lastUs")
        assertTrue(lengths.contains(URI, statedUs))
        assertFalse(lengths.contains(URI, lastUs), "another length of the same address is another file")
        assertFalse(lengths.contains("content://media/2", statedUs))
    }

    /**
     * [mp3] bytes behind a Xing header that states their true length, with a seek table that takes the bitrate for
     * constant: times after a seek are off by far more than a real, merely coarse table makes them.
     */
    private fun withXingHeader(frames: ByteArray, count: Int): ByteArray {
        val header = ByteArray(144 * 128 * 1000 / 44_100)
        header[0] = 0xFF.toByte()
        header[1] = 0xFB.toByte()
        header[2] = (BITRATES.indexOf(128) + 1 shl 4).toByte()
        java.nio.ByteBuffer.wrap(header).apply {
            position(4 + 32)
            put("Xing".toByteArray())
            putInt(7)
            putInt(count)
            putInt(header.size + frames.size)
            repeat(100) { put((it * 256 / 100).toByte()) }
        }
        return header + frames
    }

    /** Opens [bytes], and like the player goes on at [seekUs] once the length is known; [released] when closed. */
    private fun play(bytes: ByteArray, lengths: UnderstatedLengths, seekUs: List<Long>, whileOpen: (Long) -> Unit): Long {
        val output = Capture()
        val extractor = DecodedPcmExtractor(Mp3Extractor(), length = StatedLengthCheck(URI, lengths))
        extractor.init(output)
        if (seekUs.isEmpty()) {
            readToEnd(extractor, bytes, 0L)
        } else {
            val input = DefaultExtractorInput(ArrayReader(bytes, 0), 0L, bytes.size.toLong())
            while (output.seekMap == null) extractor.read(input, PositionHolder())
        }
        for (timeUs in seekUs) {
            val point = output.seekMap!!.getSeekPoints(timeUs).first
            extractor.seek(point.position, timeUs)
            readToEnd(extractor, bytes, point.position)
        }
        val statedUs = output.seekMap!!.durationUs
        whileOpen(statedUs)
        extractor.release()
        return statedUs
    }

    @Test
    fun whatASeekMadeOfATrueLengthIsForgottenWithThatPlay() {
        // 26 s at 256 kbps, then 26 s at 64: half the time is four fifths of the bytes.
        val bytes = withXingHeader(mp3(256, 256, 1_000) + mp3(64, 64, 1_000), 2_000)
        val lengths = UnderstatedLengths()
        val statedUs = play(bytes, lengths, seekUs = listOf(20_000_000L)) { stated ->
            assertTrue(lengths.contains(URI, stated), "in this play the sound outlasts the position")
        }
        assertEquals(52L, statedUs / 1_000_000L)
        assertFalse(lengths.contains(URI, statedUs), "the play is over")
        play(bytes, lengths, seekUs = emptyList()) { assertFalse(lengths.contains(URI, it), "from the start its times are true") }
        play(bytes, lengths, seekUs = listOf(20_000_000L, 0L)) {
            assertFalse(lengths.contains(URI, it), "back at the start they are true again")
        }
    }

    @Test
    fun aLengthTooShortIsStillFoundAfterASeek() {
        val bytes = mp3(firstKbps = 256, restKbps = 96, frames = 2_000)
        val lengths = UnderstatedLengths()
        // Two seeks: what the first found holds through the second.
        val statedUs = play(bytes, lengths, seekUs = listOf(5_000_000L, 18_000_000L)) {
            assertTrue(lengths.contains(URI, it))
        }
        // A play that ran from the start knows it for good.
        play(bytes, lengths, seekUs = emptyList()) {}
        assertTrue(lengths.contains(URI, statedUs))
    }

    @Test
    fun onePlayClosedDoesNotTakeAwayWhatAnotherFound() {
        val lengths = UnderstatedLengths()
        val plays = List(2) { StatedLengthCheck(URI, lengths) }
        for (play in plays) {
            play.stated(50_000_000L)
            play.sought(10_000_000L)
            play.read(60_000_000L)
        }
        plays[0].released()
        assertTrue(lengths.contains(URI, 50_000_000L))
        plays[1].released()
        assertFalse(lengths.contains(URI, 50_000_000L))
    }

    @Test
    fun aTrueLengthOrOneThatIsTooLongIsLeftAlone() {
        for (first in listOf(96, 32)) {
            val (lengths, output) = readThrough(mp3(firstKbps = first, restKbps = 96, frames = 2_000))
            val statedUs = output.seekMap!!.durationUs
            assertTrue(statedUs >= output.tracks.values.single().times.last() || abs(statedUs - 52_244_000L) < 100_000L)
            assertFalse(lengths.contains(URI, statedUs))
        }
    }

    @Test
    fun audioAMomentPastTheStatedEndIsTheContainersRounding() {
        val lengths = UnderstatedLengths()
        val check = StatedLengthCheck(URI, lengths)
        check.stated(C.TIME_UNSET)
        check.read(50_000_000L)
        assertFalse(lengths.contains(URI, C.TIME_UNSET), "no length stated, none to outlast")
        check.stated(50_000_000L)
        check.read(52_000_000L)
        assertFalse(lengths.contains(URI, 50_000_000L))
        check.read(52_000_001L)
        assertTrue(lengths.contains(URI, 50_000_000L))
        // The extractor corrects the length a little at the end of the file: still too short.
        check.stated(49_900_000L)
        assertTrue(lengths.contains(URI, 49_900_000L))
    }

    @Test
    fun aPlaceSavedPastTheStatedLengthStartsTheTrackAgainInsteadOfSkippingIt() {
        assertEquals(0L, reachableStartMs(150_000L, 99_000L))
        // Everywhere else the place is kept, the very end included: Play there moves on, as before.
        assertEquals(98_000L, reachableStartMs(98_000L, 99_000L))
        assertEquals(99_000L, reachableStartMs(99_000L, 99_000L))
        assertEquals(150_000L, reachableStartMs(150_000L, null))
        assertEquals(150_000L, reachableStartMs(150_000L, 0L))
    }

    private companion object {
        const val URI = "content://media/1"
        const val NEVER = Int.MAX_VALUE

        /** MPEG-1 Layer III, by header index from 1. */
        val BITRATES = listOf(32, 40, 48, 56, 64, 80, 96, 112, 128, 160, 192, 224, 256, 320)
    }
}
