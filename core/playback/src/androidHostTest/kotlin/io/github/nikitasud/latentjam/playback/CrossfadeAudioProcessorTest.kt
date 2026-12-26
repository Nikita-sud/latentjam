/*
 * Copyright (c) 2026 LatentJam Project
 * SPDX-License-Identifier: Apache-2.0
 */
package io.github.nikitasud.latentjam.playback

import androidx.media3.common.C
import androidx.media3.common.audio.AudioProcessor
import androidx.media3.common.audio.AudioProcessor.StreamMetadata
import java.nio.ByteBuffer
import java.nio.ByteOrder
import kotlin.math.abs
import kotlin.test.Test
import kotlin.test.assertEquals
import kotlin.test.assertNull
import kotlin.test.assertNotNull
import kotlin.test.assertTrue

/**
 * Drives [CrossfadeAudioProcessor] the way DefaultAudioSink and the stream-tagging renderer do: a
 * reposition flush before the first track, then per gapless join a checkpoint
 * ([CrossfadeAudioProcessor.prepareSegment]), a drain and a flush. Mono at 1 kHz keeps frames and
 * milliseconds the same numbers.
 */
internal class CrossfadeAudioProcessorTest {
    private val settings = CrossfadeSettings()
    private val streams = PcmStreams()
    private val processor = CrossfadeAudioProcessor(settings, streams).apply {
        configure(AudioProcessor.AudioFormat(RATE, 1, C.ENCODING_PCM_16BIT))
    }
    private var nextKey = 1L

    private fun stream(id: String, durationMs: Long, row: Int = -1, understated: () -> Boolean = { false }) =
        PcmStream(nextKey++, id, duration = { durationMs * 1000L }, windowIndex = { row }, understated = understated)

    /** A seek, a skip or the first start: the renderer flushes the sink. */
    private fun reposition(stream: PcmStream, atMs: Long = 0L) {
        streams.current = stream
        streams.repositions++
        streams.bufferMediaUs = atMs * 1000L
        processor.flush(StreamMetadata.DEFAULT)
    }

    /** The player moved on by itself; returns the position offset the chain reports. */
    private fun join(stream: PcmStream): Long {
        streams.current = stream
        val skippedUs = processor.prepareSegment()
        processor.queueEndOfStream()
        processor.flush(StreamMetadata.DEFAULT)
        streams.bufferMediaUs = 0L
        return skippedUs
    }

    /**
     * Feeds [samples] starting at [fromMs] of the track in 100-frame buffers; returns the output.
     * [outPerBuffer] collects how many frames came out for each buffer in.
     */
    private fun feed(
        samples: (Int) -> Int,
        fromMs: Int,
        toMs: Int,
        outPerBuffer: MutableList<Int>? = null,
    ): List<Int> = buildList {
        var frame = fromMs
        while (frame < toMs) {
            val count = minOf(100, toMs - frame)
            streams.bufferMediaUs = frame * 1000L
            val input = ByteBuffer.allocateDirect(count * 2).order(ByteOrder.LITTLE_ENDIAN)
            repeat(count) { input.putShort(samples(frame + it).toShort()) }
            input.flip()
            processor.queueInput(input)
            val output = processor.output
            outPerBuffer?.add(output.remaining() / 2)
            while (output.hasRemaining()) add(output.short.toInt())
            frame += count
        }
    }

    private fun plan(
        outgoing: String,
        incoming: String,
        overlapMs: Long,
        frames: Int,
        outgoingEndMs: Long? = null,
        incomingStartFrame: Int = 0,
        holdsOutgoing: Boolean = false,
        adaptiveLength: Boolean = false,
        sampleRate: Int = RATE,
        samples: (Int) -> Int,
    ) =
        OverlapPlan(
            outgoingId = outgoing,
            incomingId = incoming,
            overlapUs = overlapMs * 1000L,
            sampleRate = sampleRate,
            channelCount = 1,
            pcm = ByteBuffer.allocateDirect(frames * 2).order(ByteOrder.LITTLE_ENDIAN).apply {
                repeat(frames) { putShort(samples(it).toShort()) }
                flip()
            },
            frames = frames,
            outgoingEndUs = outgoingEndMs?.times(1000L) ?: C.TIME_UNSET,
            incomingStartFrame = incomingStartFrame,
            adaptiveLength = adaptiveLength,
            holdsOutgoing = holdsOutgoing,
        )

    private val loud = { _: Int -> 1000 }
    private val ramp = { frame: Int -> frame }

    @Test
    fun theNextTracksOpeningSoundsUnderTheEndAndIsNotPlayedTwice() {
        settings.fadeMs = 2_000
        val a = stream("a", 10_000)
        val b = stream("b", 20_000)
        val overlap = plan("a", "b", overlapMs = 2_000, frames = 4_000, samples = ramp)
        settings.plan = overlap
        reposition(a, atMs = 5_000)
        val outgoing = feed(loud, 5_000, 10_000)

        // Untouched until the overlap; then both tracks at once on equal-power curves.
        assertTrue(outgoing.take(3_000).all { it == 1000 })
        val middle = outgoing[4_000]
        val expectedMiddle = 1000 * overlapOutGain(0.5f) + 1000 * overlapInGain(0.5f)
        assertTrue(abs(middle - expectedMiddle) <= 1f, "middle of the overlap was $middle")
        assertTrue(outgoing.last() in 1999..2000, "end of the overlap was ${outgoing.last()}")
        assertTrue(settings.mixing === overlap)

        // The join reports the 2000 frames already heard as played, also when the sink checkpoints
        // a second time before the first frame, and the track goes on from frame 2000 exactly.
        assertEquals(2_000_000L, join(b))
        assertEquals(2_000_000L, processor.prepareSegment())
        processor.flush(StreamMetadata.DEFAULT)
        val incoming = feed(ramp, 0, 5_000)
        assertEquals((2_000 until 5_000).toList(), incoming)
        // Processed ahead of the speaker: until the player reports the join, Next still lands in B.
        assertTrue(settings.mixing === overlap)
    }

    @Test
    fun aLoudnessMeasuredDuringTheOverlapIsReachedWithoutAStep() {
        settings.fadeMs = 2_000
        val a = stream("a", 10_000)
        settings.plan = plan("a", "b", overlapMs = 2_000, frames = 4_000, samples = { 10_000 })
        reposition(a, atMs = 5_000)
        feed({ 0 }, 5_000, 9_500)
        settings.trackGains = mapOf("b" to 0.4f)
        val after = feed({ 0 }, 9_500, 10_000)
        assertTrue(after.first() > 9_000, "the level fell at once to ${after.first()}")
        assertTrue(after.zipWithNext().all { (x, y) -> abs(x - y) < 100 }, "a step in the incoming song")
        assertTrue(after.last() in 3_900..4_010, "ended at ${after.last()}")
    }

    @Test
    fun aLoudnessMeasuredJustBeforeTheJoinGoesOnWithoutAStep() {
        settings.fadeMs = 2_000
        val a = stream("a", 10_000)
        settings.plan = plan("a", "b", overlapMs = 2_000, frames = 4_000, samples = { 10_000 })
        reposition(a, atMs = 5_000)
        feed({ 0 }, 5_000, 9_900)
        settings.trackGains = mapOf("b" to 0.4f)
        val end = feed({ 0 }, 9_900, 10_000)
        join(stream("b", 20_000))
        val heard = end + feed({ 10_000 }, 0, 5_000)
        assertTrue(heard.zipWithNext().all { (x, y) -> abs(x - y) < 100 }, "a step at the join")
        assertEquals(4_000, heard.last())
    }

    @Test
    fun aShortenedSeamAlsoShortensTheOutgoingFallbackFade() {
        settings.fadeMs = 12_000
        val a = stream("a", 180_000)
        // The 3 s seam cannot be mixed at this sample rate, so it falls back to single-track fades.
        settings.plan = plan(
            "a",
            "b",
            overlapMs = 3_000,
            frames = 6_000,
            adaptiveLength = true,
            sampleRate = RATE * 2,
            samples = loud,
        )
        reposition(a, atMs = 160_000)

        val outgoing = feed(loud, 160_000, 180_000)

        assertTrue(outgoing.subList(0, 17_000).all { it == 1000 }, "the outgoing track faded before the 3 s seam")
        assertEquals(500, outgoing[18_500], "the fallback fade should use the seam's 3 s duration")
        assertEquals(0, outgoing.last())
    }

    @Test
    fun theSliderStillDecidesAPlainFadeAfterItsEndWasSettled() {
        // No seam SMART fitted: a slider lowered under a fading track is the fade from then on.
        settings.fadeMs = 12_000
        val a = stream("a", 180_000)
        reposition(a, atMs = 160_000)
        val early = feed(loud, 160_000, 170_000)
        assertTrue(early.last() in 800..850, "the 12 s fade was at ${early.last()} with 10 s to go")

        settings.fadeMs = 2_000
        val late = feed(loud, 170_000, 180_000)

        assertEquals(1000, late[7_000], "the track did not come back to full level for the 2 s fade")
        assertEquals(500, late[9_000])
        assertTrue(late.last() <= 1, "the track ended at ${late.last()}")
    }

    @Test
    fun aFadeEntryLongerThanTheSliderRisesUnderTheOutgoingTracksOwnLevel() {
        settings.fadeMs = 2_000
        val a = stream("a", 20_000)
        // A fade entry of 6 s, three times the slider: decided that early, not missed as a late start.
        settings.plan = plan("a", "b", overlapMs = 6_000, frames = 12_000, holdsOutgoing = true, samples = { 500 })
        reposition(a, atMs = 10_000)
        val outgoing = feed(loud, 10_000, 20_000)

        assertTrue(outgoing.take(4_000).all { it == 1000 })
        // The outgoing track stays at its own level; only the next one moves.
        val expectedMiddle = 1000 + 500 * overlapInGain(0.5f)
        assertTrue(abs(outgoing[7_000] - expectedMiddle) <= 1f, "middle of the fade entry was ${outgoing[7_000]}")
        assertTrue(outgoing.last() in 1498..1500, "end of the fade entry was ${outgoing.last()}")
        assertEquals(6_000_000L, join(stream("b", 30_000)))
    }

    @Test
    fun anOverlapMeetsTheLastSoundOfOneTrackAndTheFirstSoundOfTheNext() {
        settings.fadeMs = 2_000
        val a = stream("a", 10_000)
        // B opens with 500 ms of silence; A's last 2 s are silence after its last sound at 8 s.
        val opening = { frame: Int -> if (frame < 500) 0 else frame }
        settings.plan = plan(
            "a", "b", overlapMs = 2_000, frames = 6_000, outgoingEndMs = 8_000, incomingStartFrame = 500,
            samples = opening,
        )
        reposition(a, atMs = 5_000)
        val outgoing = feed({ frame -> if (frame < 8_000) 1000 else 0 }, 5_000, 10_000)

        // Untouched until 2 s before A's last sound; then B from its first sound on the curves.
        assertTrue(outgoing.take(1_000).all { it == 1000 })
        val expectedMiddle = 1000 * overlapOutGain(0.5f) + 1500 * overlapInGain(0.5f)
        assertTrue(abs(outgoing[2_000] - expectedMiddle) <= 1f, "middle of the overlap was ${outgoing[2_000]}")
        // Over A's trailing silence B already plays alone, at full level.
        assertEquals((2_500 until 4_500).toList(), outgoing.subList(3_000, 5_000))

        // The join carries on from the frame of B heard last, the silence before it included.
        assertEquals(4_500_000L, join(stream("b", 20_000)))
        assertEquals((4_500 until 8_000).toList(), feed(opening, 0, 8_000))
    }

    @Test
    fun anOpeningStillBeingDecodedAfterASeekNearTheEndStillOverlapsLate() {
        settings.fadeMs = 2_000
        val a = stream("a", 10_000)
        // A seek to 7.5 s: the next track's opening is being decoded, not ready at the window (8 s).
        settings.preparingFor = "a"
        reposition(a, atMs = 7_500)
        val waiting = feed(loud, 7_500, 8_500)
        assertTrue(waiting.all { it == 1000 }, "played on at full level while the opening was decoded")

        // It arrives 500 ms into the overlap: B comes in where the overlap has got to.
        settings.plan = plan("a", "b", overlapMs = 2_000, frames = 4_000, samples = ramp)
        settings.preparingFor = null
        val outgoing = feed(loud, 8_500, 10_000)
        val expectedMiddle = 1000 * overlapOutGain(0.5f) + 1000 * overlapInGain(0.5f)
        assertTrue(abs(outgoing[500] - expectedMiddle) <= 2f, "middle of the late overlap was ${outgoing[500]}")
        // Coming in, the next track rises over a ramp, not a step.
        assertTrue(outgoing.take(50).zipWithNext().all { (x, y) -> abs(y - x) < 30 }, "${outgoing.take(50)}")
        assertEquals(2_000_000L, join(stream("b", 20_000)))
    }

    @Test
    fun aSeekDeepIntoTheWindowStillOverlapsWhenItsOpeningArrivesAMomentLater() {
        settings.fadeMs = 2_000
        val a = stream("a", 10_000)
        // A seek to 9.3 s, 1.3 s past where the overlap would have begun (8 s); the opening, decoded
        // again for the replanned seam, is ready 100 ms after the seek.
        settings.preparingFor = "a"
        reposition(a, atMs = 9_300)
        assertTrue(feed(loud, 9_300, 9_400).all { it == 1000 }, "played on while the opening was decoded")
        settings.plan = plan("a", "b", overlapMs = 2_000, frames = 4_000, samples = ramp)
        settings.preparingFor = null
        val outgoing = feed(loud, 9_400, 10_000)
        // B comes in where the overlap has got to (1.4 s of 2 s) instead of A fading alone.
        val expectedEnd = 1000 * overlapOutGain(0.999f) + 2000 * overlapInGain(0.999f)
        assertTrue(abs(outgoing.last() - expectedEnd) <= 30f, "end of the overlap was ${outgoing.last()}")
        assertTrue(settings.mixing != null, "the seam mixed")
        assertEquals(2_000_000L, join(stream("b", 20_000)))
    }

    @Test
    fun aSeekIntoAWindowThatATrailingSilenceMovedEarlierStillOverlaps() {
        settings.fadeMs = 2_000
        val a = stream("a", 10_000)
        // A's last sound is at 8 s, so its overlap runs 6–8 s; the file's own window starts at 8 s.
        // A seek to 6.8 s with the opening not decoded yet: nothing is settled until it comes.
        settings.preparingFor = "a"
        reposition(a, atMs = 6_800)
        assertTrue(feed(loud, 6_800, 6_900).all { it == 1000 })
        settings.plan = plan("a", "b", overlapMs = 2_000, frames = 6_000, outgoingEndMs = 8_000, samples = ramp)
        settings.preparingFor = null
        val outgoing = feed({ frame -> if (frame < 8_000) 1000 else 0 }, 6_900, 8_000)
        // 100 ms after the seek, not 900 ms after the overlap began: B comes in where the overlap has got to.
        assertTrue(settings.mixing != null, "the seam mixed")
        val expectedEnd = 1000 * overlapOutGain(0.999f) + 2000 * overlapInGain(0.999f)
        assertTrue(abs(outgoing.last() - expectedEnd) <= 30f, "end of the overlap was ${outgoing.last()}")
    }

    @Test
    fun aSeekIntoTheLastMomentsStillFadesOutWhenTheOpeningNeverComes() {
        settings.fadeMs = 2_000
        val a = stream("a", 10_000)
        // 300 ms left, less than the wait: waiting would end the track at full level.
        settings.preparingFor = "a"
        reposition(a, atMs = 9_700)
        val outgoing = feed(loud, 9_700, 10_000)
        assertTrue(outgoing.first() < 1000, "faded from the seek, first frame ${outgoing.first()}")
        assertTrue(outgoing.last() < 50, "end was ${outgoing.last()}")
    }

    @Test
    fun aShortTrackWhoseOpeningNeverArrivesStillFadesOutByItsEnd() {
        settings.fadeMs = 12_000
        val a = stream("a", 6_000)
        settings.preparingFor = "a"
        reposition(a, atMs = 0)
        val outgoing = feed(loud, 0, 6_000)
        assertEquals(1000, outgoing[5_500])
        assertTrue(outgoing.last() < 50, "end was ${outgoing.last()}")
    }

    @Test
    fun aSeekWaitIsBoundedByTheSeamsOverlapNotTheSlider() {
        settings.fadeMs = 6_000
        val a = stream("a", 20_000)
        // A 2 s overlap (a short next track) under a 6 s slider; the opening comes 1.2 s after the seek.
        settings.preparingFor = "a"
        reposition(a, atMs = 18_400)
        feed(loud, 18_400, 19_600)
        settings.plan = plan("a", "b", overlapMs = 2_000, frames = 4_000, samples = { 3000 })
        settings.preparingFor = null
        val outgoing = feed(loud, 19_600, 20_000)
        assertNull(settings.mixing, "1.2 s is past half the overlap: no late cut-in")
        assertTrue(outgoing.all { it <= 1000 }, "${outgoing.take(5)}")
    }

    @Test
    fun aSeekWaitWithinHalfTheOverlapStillMixes() {
        settings.fadeMs = 6_000
        val a = stream("a", 20_000)
        settings.preparingFor = "a"
        reposition(a, atMs = 18_400)
        feed(loud, 18_400, 19_300)
        settings.plan = plan("a", "b", overlapMs = 2_000, frames = 4_000, samples = { 3000 })
        settings.preparingFor = null
        feed(loud, 19_300, 20_000)
        assertTrue(settings.mixing != null, "0.9 s after the seek, within half the 2 s overlap")
    }

    @Test
    fun anOpeningThatNeverArrivesFallsBackToTheFadeSoonAfterTheWindow() {
        settings.fadeMs = 2_000
        val a = stream("a", 10_000)
        settings.preparingFor = "a"
        reposition(a, atMs = 7_500)
        val outgoing = feed(loud, 7_500, 10_000)
        // Waited at most half the fade (1 s), then faded out by the end.
        assertEquals(1000, outgoing[1_400])
        assertTrue(outgoing.last() < 50, "end was ${outgoing.last()}")
    }

    @Test
    fun aTrackThatEndsBeforeItsOverlapBringsTheNextOneInRisingFromItsFirstSound() {
        settings.fadeMs = 2_000
        val a = stream("a", 10_000)
        // B opens with 300 ms of silence.
        val opening = { frame: Int -> if (frame < 300) 0 else frame }
        settings.plan = plan(
            "a", "b", overlapMs = 2_000, frames = 6_000, incomingStartFrame = 300, samples = opening,
        )
        reposition(a, atMs = 5_000)
        // The stream ends at 7 s, before the 8 s window: nothing was mixed, nothing settled.
        assertTrue(feed(loud, 5_000, 7_000).all { it == 1000 })

        // B starts at its first sound, rising on the overlap's curve, its decoder's copy dropped.
        assertEquals(300_000L, join(stream("b", 20_000)))
        val incoming = feed(opening, 0, 8_000)
        assertEquals(7_700, incoming.size)
        assertEquals(0, incoming.first())
        val expectedMiddle = 1300 * overlapInGain(0.5f)
        assertTrue(abs(incoming[1_000] - expectedMiddle) <= 2f, "middle of the rise was ${incoming[1_000]}")
        assertEquals((2_300 until 8_000).toList(), incoming.subList(2_000, 7_700))
    }

    @Test
    fun aSeamWithoutMeasuredSoundEdgesOverlapsAtTheEndOfTheFile() {
        settings.fadeMs = 2_000
        val a = stream("a", 10_000)
        settings.plan = plan("a", "b", overlapMs = 2_000, frames = 4_000, samples = ramp)
        reposition(a, atMs = 5_000)
        val outgoing = feed(loud, 5_000, 10_000)
        assertTrue(outgoing.take(3_000).all { it == 1000 })
        assertEquals(2_000_000L, join(stream("b", 20_000)))
    }

    @Test
    fun theJoinKeepsTheSinkFedWhileTheDecodersCopyOfTheOpeningIsDropped() {
        settings.fadeMs = 2_000
        val a = stream("a", 10_000)
        settings.plan = plan("a", "b", overlapMs = 2_000, frames = 4_000, samples = ramp)
        reposition(a, atMs = 5_000)
        feed(loud, 5_000, 10_000)
        join(stream("b", 20_000))
        // Dropping the decoder's 4000 frames of the opening, every buffer in still puts the rest of
        // the opening out: the player never finds the sink empty and stops to rebuffer.
        val perBuffer = mutableListOf<Int>()
        val incoming = feed(ramp, 0, 6_000, perBuffer)
        assertTrue(perBuffer.take(40).all { it > 0 }, "frames out per buffer: $perBuffer")
        assertEquals(2_000, perBuffer.take(40).sum())
        assertEquals((2_000 until 6_000).toList(), incoming)
        // Afterwards the sink reports the next frame out exactly where the track is.
        assertEquals(0L, processor.prepareSegment())
    }

    @Test
    fun aCheckpointWhileTheOpeningPlaysOnKeepsThePositionTheTracksOwn() {
        settings.fadeMs = 2_000
        val a = stream("a", 10_000)
        settings.plan = plan("a", "b", overlapMs = 2_000, frames = 4_000, samples = ramp)
        reposition(a, atMs = 5_000)
        feed(loud, 5_000, 10_000)
        join(stream("b", 20_000))
        val before = feed(ramp, 0, 2_000)
        // 2000 frames in, 1000 of the opening out: the next frame out is 3000, the next in 2000.
        assertEquals((2_000 until 3_000).toList(), before)
        assertEquals(1_000_000L, processor.prepareSegment())
        processor.queueEndOfStream()
        processor.flush(StreamMetadata.DEFAULT)
        val after = feed(ramp, 2_000, 5_000)
        assertEquals((3_000 until 5_000).toList(), after)
    }

    @Test
    fun aTrackThatEndsEarlierThanItsHeaderSaysStillJoinsWhereTheOverlapReached() {
        settings.fadeMs = 2_000
        val a = stream("a", 10_000)
        settings.plan = plan("a", "b", overlapMs = 2_000, frames = 4_000, samples = ramp)
        reposition(a, atMs = 5_000)
        // The real stream ends 500 ms before its declared duration.
        feed(loud, 5_000, 9_500)
        assertEquals(1_500_000L, join(stream("b", 20_000)))
        val incoming = feed(ramp, 0, 5_000)
        // The rest of the overlap's rise continues on the live track, then full level.
        val expectedFirst = 1500 * overlapInGain(0.75f)
        assertTrue(abs(incoming.first() - expectedFirst) <= 1f, "rise carried over: ${incoming.first()}")
        assertEquals(3_500, incoming.size)
        assertEquals((2_000 until 5_000).toList(), incoming.takeLast(3_000))
    }

    @Test
    fun aWithdrawnPlanLetsTheOpeningGoAndTheNextTrackStartsFromItsBeginning() {
        settings.fadeMs = 2_000
        val a = stream("a", 10_000)
        settings.plan = plan("a", "b", overlapMs = 2_000, frames = 4_000) { 3000 }
        reposition(a, atMs = 5_000)
        feed(loud, 5_000, 8_500)
        settings.plan = null
        val rest = feed({ 0 }, 8_500, 10_000)
        // Within the cancel ramp the opening is gone.
        assertTrue(rest.drop(CROSSFADE_CANCEL_MS.toInt() + 100).all { it == 0 })
        assertEquals(0L, join(stream("c", 20_000)))
        assertEquals(0, feed(ramp, 0, 10).first())
    }

    @Test
    fun anAlbumSeamPlayedInOrderNeitherOverlapsNorFades() {
        settings.fadeMs = 2_000
        settings.edges = mapOf(0 to FadeEdges(fadeIn = true, fadeOut = false), 1 to FadeEdges(false, true))
        settings.plan = plan("a", "b", overlapMs = 2_000, frames = 4_000, samples = ramp)
        reposition(stream("a", 10_000, row = 0), atMs = 5_000)
        assertTrue(feed(loud, 5_000, 10_000).all { it == 1000 })
        assertEquals(0L, join(stream("b", 10_000, row = 1)))
        assertTrue(feed(loud, 0, 3_000).all { it == 1000 })
    }

    @Test
    fun aSongPlayingAtFullLevelStaysThereWhenTheQueueAboveItChanges() {
        settings.fadeMs = 12_000
        // It goes on from the album row above it: full level from its first sample.
        settings.edges = mapOf(0 to FadeEdges(fadeIn = false, fadeOut = true))
        reposition(stream("a", 240_000, row = 0))
        assertTrue(feed(loud, 0, 2_000).all { it == 1000 })
        // Shuffle or repeat-one: no album row above it any more.
        settings.edges = emptyMap()
        val after = feed(loud, 2_000, 14_000)
        assertTrue(after.all { it == 1000 }, "sank to ${after.min()}")
    }

    @Test
    fun aSongPlayingAtFullLevelStaysThereWhenTheSliderIsRaisedFromOff() {
        settings.fadeMs = 0
        reposition(stream("a", 240_000))
        assertTrue(feed(loud, 0, 2_000).all { it == 1000 })
        settings.fadeMs = 12_000
        val after = feed(loud, 2_000, 14_000)
        assertTrue(after.all { it == 1000 }, "sank to ${after.min()}")
    }

    /** A 4 s rise, changed by [change] at 1 s: it must go on as if nothing had happened. */
    private fun riseChangedUnderWay(change: () -> Unit) {
        settings.fadeMs = 4_000
        settings.edges = emptyMap()
        reposition(stream("a", 240_000, row = 0))
        assertEquals(250, feed(loud, 0, 1_001).last())
        change()
        val after = feed(loud, 1_001, 6_000)
        assertTrue(after.zipWithNext().all { (x, y) -> y - x in 0..1 }, "the level stepped or sank")
        assertEquals(500, after[2_000 - 1_001])
        assertEquals(750, after[3_000 - 1_001])
        assertTrue(after.drop(4_000 - 1_001).all { it == 1000 })
    }

    @Test
    fun aRiseUnderWayGoesOnWhenTheSongComesToFollowItsAlbum() = riseChangedUnderWay {
        settings.edges = mapOf(0 to FadeEdges(fadeIn = false, fadeOut = true))
    }

    @Test
    fun aRiseUnderWayGoesOnWhenTheSliderIsSetToOff() = riseChangedUnderWay { settings.fadeMs = 0 }

    @Test
    fun aRiseUnderWayKeepsItsLengthWhenTheSliderIsRaised() = riseChangedUnderWay { settings.fadeMs = 12_000 }

    @Test
    fun aRiseUnderWayKeepsItsLengthWhenTheSliderIsLowered() = riseChangedUnderWay { settings.fadeMs = 2_000 }

    @Test
    fun aReconfigurationInsideASongKeepsTheStartItHad() {
        settings.fadeMs = 4_000
        settings.edges = mapOf(0 to FadeEdges(fadeIn = false, fadeOut = true))
        reposition(stream("a", 240_000, row = 0))
        feed(loud, 0, 1_000)
        settings.edges = emptyMap()
        // The same stream checkpointed again: a new decoder or format, not a new start.
        assertEquals(0L, processor.prepareSegment())
        processor.flush(StreamMetadata.DEFAULT)
        assertTrue(feed(loud, 1_000, 5_000).all { it == 1000 })
    }

    @Test
    fun aSeekAndARepeatAreNewStartsAndTheEndStaysLive() {
        settings.fadeMs = 2_000
        settings.edges = mapOf(0 to FadeEdges(fadeIn = false, fadeOut = false))
        val a = stream("a", 10_000, row = 0)
        reposition(a)
        assertTrue(feed(loud, 0, 1_000).all { it == 1000 })
        settings.edges = emptyMap()
        // A seek back into the first seconds takes the level that place has in the queue as it is now.
        reposition(a, atMs = 500)
        assertEquals(250, feed(loud, 500, 600).first())
        // An end that no longer runs on into the album fades out, whatever the start was.
        settings.edges = mapOf(0 to FadeEdges(fadeIn = false, fadeOut = false))
        reposition(a)
        assertTrue(feed(loud, 0, 5_000).all { it == 1000 })
        settings.edges = emptyMap()
        val end = feed(loud, 5_000, 10_000)
        assertEquals(500, end[4_000])
        assertTrue(end.last() <= 1, "the track ended at ${end.last()}")
        // Repeat-one: the song again, by itself, from its start.
        join(stream("a", 10_000, row = 0))
        val again = feed(loud, 0, 2_000)
        assertEquals(0, again.first())
        assertEquals(500, again[1_000])
    }

    @Test
    fun withoutAPlanTheSeamFallsBackToFadingOutAndIn() {
        settings.fadeMs = 2_000
        reposition(stream("a", 10_000), atMs = 7_000)
        val outgoing = feed(loud, 7_000, 10_000)
        assertEquals(1000, outgoing[0])
        assertEquals(500, outgoing[2_000])
        join(stream("b", 10_000))
        val incoming = feed(loud, 0, 3_000)
        assertEquals(0, incoming[0])
        assertEquals(500, incoming[1_000])
        assertEquals(1000, incoming[2_500])
    }

    @Test
    fun aPlanForAnotherSampleRateIsNotMixed() {
        settings.fadeMs = 2_000
        settings.plan = plan("a", "b", 2_000, 4_000, samples = ramp).let {
            OverlapPlan(it.outgoingId, it.incomingId, it.overlapUs, RATE * 2, 1, it.pcm, it.frames)
        }
        reposition(stream("a", 10_000), atMs = 7_000)
        val outgoing = feed(loud, 7_000, 10_000)
        assertEquals(500, outgoing[2_000])
        assertEquals(0L, join(stream("b", 10_000)))
    }

    @Test
    fun eachTrackPlaysAtItsOwnLoudnessAndALaterMeasurementRamps() {
        settings.trackGains = mapOf("a" to 0.5f, "b" to 0.25f)
        reposition(stream("a", 100_000))
        assertEquals(500, feed(loud, 0, 10).first())
        join(stream("b", 100_000))
        // A new track's gain is installed before its first sample.
        assertEquals(250, feed(loud, 0, 10).first())
        settings.trackGains = mapOf("b" to 1f)
        val ramped = feed(loud, 10, 1_000)
        assertTrue(ramped.first() < 300)
        assertEquals(1000, ramped.last())
    }

    @Test
    fun aSeekBackOutOfTheOverlapReturnsToTheOutgoingTrackAlone() {
        settings.fadeMs = 2_000
        val a = stream("a", 10_000)
        settings.plan = plan("a", "b", overlapMs = 2_000, frames = 4_000, samples = ramp)
        reposition(a)
        feed(loud, 0, 9_000)
        reposition(a, atMs = 3_000)
        assertTrue(feed(loud, 3_000, 4_000).all { it == 1000 })
        assertEquals(null, settings.mixing)
    }

    @Test
    fun aMidTrackReconfigurationKeepsTheOverlapGoing() {
        settings.fadeMs = 2_000
        val a = stream("a", 10_000)
        settings.plan = plan("a", "b", overlapMs = 2_000, frames = 4_000, samples = ramp)
        reposition(a)
        feed(loud, 0, 9_000)
        // Same stream: a speed change or similar re-checkpoints without a join.
        assertEquals(0L, processor.prepareSegment())
        processor.flush(StreamMetadata.DEFAULT)
        val rest = feed(loud, 9_000, 10_000)
        assertTrue(rest.last() in 1999..2000)
        assertEquals(2_000_000L, join(stream("b", 20_000)))
    }

    @Test
    fun theSameTrackQueuedAgainElsewhereStillFadesAtItsOwnRow() {
        settings.fadeMs = 2_000
        // Row 0 continues its album; row 3, the same track queued again, does not.
        settings.edges = mapOf(0 to FadeEdges(fadeIn = false, fadeOut = false))
        reposition(stream("a", 10_000, row = 3), atMs = 7_000)
        assertEquals(500, feed(loud, 7_000, 10_000)[2_000])
    }

    @Test
    fun aPlanWithdrawnMidOverlapStopsCountingAsSounding() {
        settings.fadeMs = 2_000
        val overlap = plan("a", "b", overlapMs = 2_000, frames = 4_000) { 3000 }
        settings.plan = overlap
        reposition(stream("a", 10_000), atMs = 5_000)
        feed(loud, 5_000, 8_500)
        assertTrue(settings.mixing === overlap)
        // What the coordinator does when the sleep timer arms "end of track" or the queue changes.
        settings.plan = null
        val rest = feed({ 0 }, 8_500, 10_000)
        assertTrue(rest.drop(CROSSFADE_CANCEL_MS.toInt() + 100).all { it == 0 })
        assertEquals(null, settings.mixing, "Next no longer lands mid-track")
        // The player still moved on to B, whose opening was heard for 500 ms and then faded: B carries on from there
        // (the "song started again" report), never from its first frame.
        val heardMs = join(stream("b", 20_000)) / 1000L
        assertTrue(heardMs in 500L..500L + CROSSFADE_CANCEL_MS + 1, "carried on from $heardMs ms")
        val incoming = feed(ramp, 0, 5_000)
        assertEquals(5_000 - heardMs.toInt(), incoming.size)
        assertTrue(incoming.first() <= 1, "rises from silence, was ${incoming.first()}")
        assertEquals(heardMs.toInt() + 1_000, incoming[1_000], "past the rise the track is its own frames from the heard point")
    }

    @Test
    fun aLetGoOverlapIntoAnotherTrackStillStartsThatTrackAtItsBeginning() {
        settings.fadeMs = 2_000
        settings.plan = plan("a", "b", overlapMs = 2_000, frames = 4_000) { 3000 }
        reposition(stream("a", 10_000), atMs = 5_000)
        feed(loud, 5_000, 8_500)
        settings.plan = null
        feed({ 0 }, 8_500, 10_000)
        // A queue edit put C next: nothing of C was heard.
        assertEquals(0L, join(stream("c", 20_000)))
        assertEquals(0, feed(ramp, 0, 10).first())
    }

    @Test
    fun aSinkResetUnderAnOverlapKeepsItsPlanForTheErrorsRecovery() {
        settings.fadeMs = 2_000
        val overlap = plan("a", "b", overlapMs = 2_000, frames = 4_000) { 3000 }
        settings.plan = overlap
        reposition(stream("a", 10_000), atMs = 5_000)
        feed(loud, 5_000, 8_500)
        assertTrue(settings.mixing === overlap)
        // A playback error stops the renderers, which resets the sink, before the player reports the error.
        processor.reset()
        assertEquals(null, settings.mixing)
        assertTrue(settings.interruptedMix === overlap)
        // Where the recovery lands B: 500 ms of its overlap had been heard at 8.5 s of A's 10 s.
        val landing = assertNotNull(overlapLanding(overlap, index = 1, positionMs = 8_500, durationMs = 10_000))
        assertEquals(500L, landing.positionMs)
        assertEquals("b", landing.mediaId)
        assertEquals(2_000_000L, landing.riseUs)
        // Before the overlap's sound began there is nothing to continue: the default position.
        assertEquals(null, overlapLanding(overlap, index = 1, positionMs = 7_900, durationMs = 10_000))
        assertEquals(null, overlapLanding(overlap, index = 1, positionMs = 8_500, durationMs = C.TIME_UNSET))
        // A new start forgets it.
        configureAgain()
        reposition(stream("c", 10_000))
        feed(loud, 0, 100)
        assertEquals(null, settings.interruptedMix)
    }

    @Test
    fun anOverlapMeetingTheIncomingTracksFirstSoundLandsAfterItsLeadingSilence() {
        val overlap = plan("a", "b", overlapMs = 2_000, frames = 4_000, incomingStartFrame = 300) { 3000 }
        val landing = assertNotNull(overlapLanding(overlap, index = 4, positionMs = 9_000, durationMs = 10_000))
        // 1 s into the overlap, which began at B's first sound 300 ms in.
        assertEquals(1_300L, landing.positionMs)
        assertEquals(300_000L, landing.riseFromUs)
    }

    @Test
    fun aSinkErrorUnderOrRightAfterTheOverlapArmsTheResumeWhereTheOpeningHadGotTo() {
        settings.fadeMs = 2_000
        settings.plan = plan("a", "b", overlapMs = 2_000, frames = 4_000, samples = ramp)
        reposition(stream("a", 10_000), atMs = 5_000)
        feed(loud, 5_000, 9_000)
        // Under the overlap: 1000 frames of B's opening have sounded.
        assertEquals(HeardOpening("b", 1_000_000L), settings.heardOpening)
        feed(loud, 9_000, 10_000)
        assertEquals(2_000_000L, join(stream("b", 20_000)))
        feed(ramp, 0, 2_500)
        assertEquals(HeardOpening("b", 2_000_000L), settings.heardOpening)
        // A dead AudioTrack: the sink reports it before Media3 restarts B at 0:00 by itself, and the flush of that
        // restart keeps B's heard opening for the coordinator.
        settings.onSinkError()
        val join = assertNotNull(settings.interruptedJoin)
        assertEquals("b", join.mediaId)
        assertEquals(2_000_000L, join.positionUs)
        reposition(stream("b", 20_000))
        assertEquals("b", settings.heardOpening?.mediaId)
        // Any other new start of B (the resume's own seek, a listener's seek) ends it: it must not outlive B's start.
        settings.interruptedJoin = null
        reposition(stream("b", 20_000), atMs = 2_000)
        assertEquals(null, settings.heardOpening)
    }

    @Test
    fun wellIntoTheNextTrackASinkErrorArmsNothing() {
        settings.fadeMs = 2_000
        settings.plan = plan("a", "b", overlapMs = 2_000, frames = 4_000, samples = ramp)
        reposition(stream("a", 10_000), atMs = 5_000)
        feed(loud, 5_000, 10_000)
        join(stream("b", 20_000))
        feed(ramp, 0, 9_000)
        assertEquals(null, settings.heardOpening)
        settings.onSinkError()
        assertEquals(null, settings.interruptedJoin)
        // Nor in a track that began at its start, nor after a reset (a stop) alone.
        processor.reset()
        configureAgain()
        reposition(stream("c", 20_000))
        feed(loud, 0, 500)
        settings.onSinkError()
        assertEquals(null, settings.interruptedJoin)
    }

    @Test
    fun aLetGoOverlapWithCrossfadesTurnedOffStartsTheTrackFromItsStart() {
        settings.fadeMs = 2_000
        settings.plan = plan("a", "b", overlapMs = 2_000, frames = 4_000) { 3000 }
        reposition(stream("a", 10_000), atMs = 5_000)
        feed(loud, 5_000, 8_500)
        // The slider set to off under the overlap: the listener asked for plain track changes.
        settings.fadeMs = 0
        feed({ 0 }, 8_500, 10_000)
        assertEquals(0L, join(stream("b", 20_000)))
        assertEquals(0, feed(ramp, 0, 10).first())
    }

    private fun configureAgain() {
        processor.configure(AudioProcessor.AudioFormat(RATE, 1, C.ENCODING_PCM_16BIT))
        processor.flush(StreamMetadata.DEFAULT)
    }

    @Test
    fun aTrackNeverOverlapsItsOwnOpening() {
        settings.fadeMs = 2_000
        settings.plan = plan("a", "a", overlapMs = 2_000, frames = 4_000, samples = ramp)
        reposition(stream("a", 10_000), atMs = 7_000)
        // The plain fade-out, nothing mixed in.
        assertEquals(500, feed(loud, 7_000, 10_000)[2_000])
        assertEquals(0L, join(stream("a", 10_000)))
    }

    @Test
    fun nextDuringAnOverlapCarriesTheIncomingRiseOnThroughTheSeeksFlushes() {
        settings.fadeMs = 2_000
        val a = stream("a", 10_000)
        settings.plan = plan("a", "b", overlapMs = 2_000, frames = 4_000, samples = loud)
        reposition(a, atMs = 7_000)
        feed(loud, 7_000, 9_000)
        // Next: the coordinator records the rise, then seeks to b at the point heard, 1 s into the
        // 2 s overlap. The seek disables the renderer, flushing the chain while the outgoing stream
        // is still current, before b's own reposition: two data-less fresh segments.
        settings.pendingRise = PendingRise("b", positionUs = 1_000_000, riseUs = 2_000_000)
        reposition(a, atMs = 9_000)
        val b = stream("b", 20_000)
        reposition(b, atMs = 1_000)
        processor.prepareSegment()
        processor.flush(StreamMetadata.DEFAULT)
        val incoming = feed(loud, 1_000, 3_000)
        val expected = 1000 * overlapInGain(0.5f)
        assertTrue(abs(incoming.first() - expected) <= 1f, "rise continued at ${incoming.first()}, not ${1000 * 0.5f}")
        assertEquals(1000, incoming.last())
        assertEquals(null, settings.pendingRise, "taken once")
    }

    @Test
    fun aRecordedRiseLapsesWhenAnotherTrackPlaysFirst() {
        settings.fadeMs = 2_000
        settings.pendingRise = PendingRise("b", positionUs = 1_000_000, riseUs = 2_000_000)
        // A second Next, another pick or a new queue got there first: c keeps its plain fade-in...
        reposition(stream("c", 20_000), atMs = 1_000)
        assertEquals(500, feed(loud, 1_000, 1_100).first())
        assertEquals(null, settings.pendingRise)
        // ...and b, played later from its start, does not rise along the old overlap.
        reposition(stream("b", 20_000), atMs = 0)
        val opening = feed(loud, 0, 1_100)
        assertEquals(0, opening[0])
        assertEquals(500, opening[1_000], "the plain 2 s fade-in, halfway")
    }

    @Test
    fun aRecordedRiseIsTakenOnlyAtTheNextsLandingPoint() {
        settings.fadeMs = 0
        settings.pendingRise = PendingRise("b", positionUs = 1_000_000, riseUs = 2_000_000)
        // The same track, but from its start: not the Next's landing, so no rise — even with
        // smooth transitions off, it plays at full level.
        reposition(stream("b", 20_000), atMs = 0)
        assertEquals(1000, feed(loud, 0, 100).first())
        assertEquals(null, settings.pendingRise)
    }

    @Test
    fun aSliderLoweredAfterTheOpeningWasDecodedNeverCutsTheNextTrackInLate() {
        // The opening was decoded for a 2 s overlap; the slider then went down to 1 s.
        settings.fadeMs = 1_000
        settings.plan = plan("a", "b", overlapMs = 2_000, frames = 4_000) { 3000 }
        reposition(stream("a", 10_000), atMs = 7_000)
        val outgoing = feed(loud, 7_000, 10_000)
        // At the 1 s window the 2 s overlap's start has passed: the plain fade, nothing mixed in.
        assertEquals(1000, outgoing[1_999])
        assertEquals(500, outgoing[2_500])
        assertTrue(outgoing.all { it <= 1000 }, "no opening under the end")
        assertEquals(0L, join(stream("b", 20_000)))
    }

    @Test
    fun aMixCountsAsSoundingOnceItIsSettledBeforeItsFirstFrame() {
        // A 1 s overlap inside a 2 s slider: settled at the 2 s window, sounding 1 s later.
        settings.fadeMs = 2_000
        val overlap = plan("a", "b", overlapMs = 1_000, frames = 3_000, samples = ramp)
        settings.plan = overlap
        reposition(stream("a", 10_000), atMs = 7_000)
        val waiting = feed(loud, 7_000, 8_500)
        assertTrue(settings.mixing === overlap, "a slider drag here must not re-plan the seam")
        // Nothing of the next track yet, and no fade: the end waits for the overlap.
        assertTrue(waiting.all { it == 1000 })
    }

    @Test
    fun aLoudOutgoingAndAQuieterNormalisedNextTrackNeverClipHard() {
        settings.fadeMs = 2_000
        settings.trackGains = mapOf("b" to 0.8f)
        // Both masters at full scale: the sum peaks near 1.27 mid-overlap.
        settings.plan = plan("a", "b", overlapMs = 2_000, frames = 4_000) { Short.MAX_VALUE.toInt() }
        reposition(stream("a", 10_000), atMs = 7_000)
        val outgoing = feed({ Short.MAX_VALUE.toInt() }, 7_000, 10_000)
        val middle = outgoing.subList(1_800, 2_200)
        assertTrue(middle.all { it < 32_700 }, "mid-overlap peak ${middle.max()} hit the rail")
        assertTrue(middle.all { it > 29_000 }, "the limit is soft, not a dip: ${middle.min()}")
    }

    @Test
    fun aTrackThatOutlastsItsStatedLengthPlaysOnAtItsOwnLevel() {
        settings.fadeMs = 4_000
        // An MP3 that states 99 s and holds 240, found out by the loader long before the stated end.
        reposition(stream("a", 99_000, understated = { true }))
        val heard = feed(loud, 0, 240_000)
        assertTrue(heard.drop(4_000).all { it == 1000 }, "no fade towards the stated end, no silence after it")
        // The next track starts when this one really ends, from its first frame, with its plain rise.
        assertEquals(0L, join(stream("b", 20_000)))
        assertEquals(ramp(8_000), feed(ramp, 0, 8_001).last())
    }

    @Test
    fun aFadeToAStatedEndIsTakenBackWhenTheTrackTurnsOutLonger() {
        settings.fadeMs = 2_000
        var understated = false
        reposition(stream("a", 10_000, understated = { understated }), atMs = 7_000)
        assertEquals(500, feed(loud, 7_000, 9_001).last())
        understated = true
        val after = feed(loud, 9_001, 20_000)
        assertTrue(after.all { it >= 500 }, "never on down to silence: ${after.min()}")
        assertTrue(after.drop(400).all { it == 1000 })
    }

    @Test
    fun anOverlapAtAStatedEndIsLetGoWhenTheTrackTurnsOutLonger() {
        settings.fadeMs = 2_000
        settings.plan = plan("a", "b", overlapMs = 2_000, frames = 4_000) { 3000 }
        var understated = false
        reposition(stream("a", 10_000, understated = { understated }), atMs = 7_000)
        feed(loud, 7_000, 9_000)
        assertNotNull(settings.mixing)
        understated = true
        val after = feed(loud, 9_000, 20_000)
        assertTrue(after.drop(400).all { it == 1000 }, "this track alone, at its own level")
        assertNull(settings.mixing, "Next lands at the start of the next track again")
        assertNull(settings.heardOpening)
        // What was heard of the next track in the middle of this one is not taken off its start.
        assertEquals(0L, join(stream("b", 20_000)))
        assertEquals(20_000, feed(ramp, 0, 20_000).size)
    }

    private companion object {
        const val RATE = 1000
    }
}
