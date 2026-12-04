/*
 * Copyright (c) 2026 LatentJam Project
 * SPDX-License-Identifier: Apache-2.0
 */
package io.github.nikitasud.latentjam.playback

import androidx.media3.common.C
import androidx.media3.common.Format
import androidx.media3.common.MimeTypes
import androidx.media3.common.audio.AudioProcessor
import androidx.media3.common.audio.AudioProcessor.StreamMetadata
import androidx.media3.exoplayer.audio.AudioSink
import java.lang.reflect.Proxy
import java.nio.ByteBuffer
import java.nio.ByteOrder
import java.util.concurrent.atomic.AtomicBoolean
import kotlin.math.PI
import kotlin.math.abs
import kotlin.math.sin
import kotlin.test.Test
import kotlin.test.assertEquals
import kotlin.test.assertFailsWith
import kotlin.test.assertTrue

internal class EqualizerAudioProcessorTest {
    private fun buffer(samples: List<Int>): ByteBuffer = ByteBuffer.allocateDirect(samples.size * 2)
        .order(ByteOrder.nativeOrder()).apply { samples.forEach { putShort(it.toShort()) }; flip() }

    private fun read(buffer: ByteBuffer): List<Int> = buildList { while (buffer.hasRemaining()) add(buffer.short.toInt()) }

    @Test fun disabledProcessorPreservesEveryPcm16ValueAndRemainsInTheChain() {
        val processor = EqualizerAudioProcessor { SoftwareEqualizerSettings() }
        val format = AudioProcessor.AudioFormat(48000, 2, C.ENCODING_PCM_16BIT)
        assertEquals(format, processor.configure(format))
        assertTrue(processor.isActive)
        processor.flush(StreamMetadata.DEFAULT)
        val input = (-32768..32767).toList()
        processor.queueInput(buffer(input))
        val result = read(processor.output)
        processor.queueEndOfStream()
        assertEquals(input, result + read(processor.output))
        assertTrue(processor.isEnded)
    }

    @Test fun emptyDrainBuffersDoNotCopyTheSharedSingletonOrDiscardPendingOutput() {
        val processor = EqualizerAudioProcessor { SoftwareEqualizerSettings() }
        processor.configure(AudioProcessor.AudioFormat(48000, 2, C.ENCODING_PCM_16BIT))
        processor.flush(StreamMetadata.DEFAULT)
        processor.queueInput(AudioProcessor.EMPTY_BUFFER)
        assertTrue(!processor.output.hasRemaining())
        processor.queueInput(buffer(listOf(123, -456)))
        processor.queueInput(AudioProcessor.EMPTY_BUFFER)
        assertTrue(!processor.output.hasRemaining())
        processor.queueEndOfStream()
        assertEquals(listOf(123, -456), read(processor.output))
        processor.queueInput(AudioProcessor.EMPTY_BUFFER)
        assertTrue(processor.isEnded)
    }

    @Test fun realPcmChangesLiveAndSettingsSurviveAFlush() {
        var settings = SoftwareEqualizerSettings()
        val processor = EqualizerAudioProcessor { settings }
        processor.configure(AudioProcessor.AudioFormat(48000, 2, C.ENCODING_PCM_16BIT))
        processor.flush(StreamMetadata.DEFAULT)
        val tone = (0 until 4800).flatMap { i -> listOf((10000 * sin(2 * PI * i / 48)).toInt(), 0) }
        processor.queueInput(buffer(tone))
        val initial = read(processor.output)
        assertEquals(tone.take(initial.size), initial)
        settings = SoftwareEqualizerSettings(true, List(10) { if (it == 5) -1200 else 0 })
        processor.queueInput(buffer(tone))
        val changed = read(processor.output)
        assertTrue(changed.drop(4000).filterIndexed { i, _ -> i % 2 == 0 }.maxOf(::abs) < 2700)
        assertTrue(changed.filterIndexed { i, _ -> i % 2 == 1 }.all { it == 0 })
        processor.flush(StreamMetadata.DEFAULT)
        processor.queueInput(buffer(tone))
        assertTrue(read(processor.output).drop(4000).maxOf(::abs) < 2700)
    }

    @Test fun theMeterKnowsTheLevelOfTheProcessedAudioUntilRelease() {
        val meter = EqualizerMeter()
        var preamp = -600
        val processor = EqualizerAudioProcessor(meter) { SoftwareEqualizerSettings(preamp = preamp) }
        assertEquals(EqualizerMeter.NOTHING_PROCESSED, meter.bufferedPreamp())
        processor.configure(AudioProcessor.AudioFormat(48000, 1, C.ENCODING_PCM_16BIT))
        processor.flush(StreamMetadata.DEFAULT)
        processor.queueInput(buffer(List(100) { 1000 }))
        assertEquals(-600, meter.bufferedPreamp())
        preamp = -1800
        processor.flush(StreamMetadata.DEFAULT)
        assertEquals(-600, meter.bufferedPreamp(), "a flush between tracks keeps the output buffer, and its level")
        processor.queueInput(buffer(List(100) { 1000 }))
        assertEquals(-600, meter.bufferedPreamp(), "the louder audio of a moment ago may still be queued")
        processor.reset()
        assertEquals(EqualizerMeter.NOTHING_PROCESSED, meter.bufferedPreamp())
    }

    @Test fun aRefusedFloatTrackSwitchesTheStageTo16BitOnceForGood() {
        AndroidFloatOutput.resetForTest()
        try {
            val processor = EqualizerAudioProcessor(outputEncoding = C.ENCODING_PCM_FLOAT, floatAllowed = { AndroidFloatOutput.allowed }) {
                SoftwareEqualizerSettings(preamp = -600)
            }
            val format = AudioProcessor.AudioFormat(48000, 2, C.ENCODING_PCM_16BIT)
            assertEquals(C.ENCODING_PCM_FLOAT, processor.configure(format).encoding)
            assertTrue(!AndroidFloatOutput.isRestarted(7L), "no fallback: the app's own recovery handles a failure")
            assertTrue(AndroidFloatOutput.onTrackFailed())
            assertTrue(!AndroidFloatOutput.onTrackFailed(), "only the first failure is the fallback")
            assertTrue(AndroidFloatOutput.takeRestart(errorTimestampMs = 7L), "the service restarts the track once")
            assertTrue(!AndroidFloatOutput.takeRestart(errorTimestampMs = 9L))
            assertTrue(AndroidFloatOutput.isRestarted(7L), "the app lets exactly that error pass, whenever it arrives")
            assertTrue(!AndroidFloatOutput.isRestarted(9L), "any other error is the app's to handle")
            assertEquals(C.ENCODING_PCM_16BIT, processor.configure(format).encoding)
            processor.flush(StreamMetadata.DEFAULT)
            processor.queueInput(buffer(List(400) { 1000 }))
            processor.queueEndOfStream()
            assertEquals(400, read(processor.output).size, "16-bit samples out, frames intact")
        } finally {
            AndroidFloatOutput.resetForTest()
        }
    }

    @Test fun theSinkSwitchesToSixteenBitOnlyWhenAFloatTrackWouldNotStart() {
        var fail = true
        val inner = java.lang.reflect.Proxy.newProxyInstance(
            androidx.media3.exoplayer.audio.AudioSink::class.java.classLoader,
            arrayOf(androidx.media3.exoplayer.audio.AudioSink::class.java),
        ) { _, method, _ ->
            when (method.name) {
                "handleBuffer" -> if (fail) {
                    throw androidx.media3.exoplayer.audio.AudioSink.InitializationException(
                        "refused", 0, androidx.media3.common.Format.Builder().build(), false, null,
                    )
                } else true
                "getAudioTrackBufferSizeUs" -> 250_000L
                else -> when (method.returnType) {
                    java.lang.Boolean.TYPE -> false
                    java.lang.Integer.TYPE -> 0
                    java.lang.Long.TYPE -> 0L
                    java.lang.Float.TYPE -> 0f
                    else -> null
                }
            }
        } as androidx.media3.exoplayer.audio.AudioSink
        val meter = EqualizerMeter()
        val sink = PcmOnlyAudioSink(inner, streams = PcmStreams(), meter = meter)
        val pcm = { ByteBuffer.allocateDirect(4).order(ByteOrder.nativeOrder()) }
        try {
            AndroidFloatOutput.resetForTest()
            AndroidFloatOutput.floatInUse = false
            runCatching { sink.handleBuffer(pcm(), 0L, 1) }
            assertTrue(AndroidFloatOutput.allowed, "a 16-bit track that fails is not float's fault")
            AndroidFloatOutput.floatInUse = true
            assertTrue(runCatching { sink.handleBuffer(pcm(), 0L, 1) }.isFailure, "the player still hears the failure")
            assertTrue(!AndroidFloatOutput.allowed, "a float track that fails switches float off")
            assertTrue(AndroidFloatOutput.takeRestart(errorTimestampMs = 1L), "and asks the service to restart in place")
            AndroidFloatOutput.floatInUse = false
            fail = false
            assertTrue(sink.handleBuffer(pcm(), 0L, 1))
            assertEquals(250_000L, meter.outputBufferUs, "the guard learns the real buffer")
        } finally {
            AndroidFloatOutput.resetForTest()
        }
    }

    @Test fun theStageCountsTheAudioTheOutputHasTakenAndTheSinkEachTimeItIsEmptied() {
        val meter = EqualizerMeter()
        var preamp = 0
        var takenWhenTheLevelWasRead = -1L
        val processor = EqualizerAudioProcessor(meter) {
            takenWhenTheLevelWasRead = meter.stageTakenUs
            SoftwareEqualizerSettings(preamp = preamp)
        }
        processor.configure(AudioProcessor.AudioFormat(48000, 2, C.ENCODING_PCM_16BIT))
        processor.flush(StreamMetadata.DEFAULT)
        assertEquals(0L, meter.stageTakenUs)
        assertEquals(0L, meter.stageWrittenUs)
        // A tenth of a second, both channels. The limiter keeps the last 5 ms back until more comes.
        val tenth = List(4800 * 2) { 1000 }
        processor.queueInput(buffer(tenth))
        assertEquals(100_000L, meter.stageTakenUs, "everything rendered so far lies before this")
        assertEquals(0L, meter.stageWrittenUs, "put out, but the output is not known to have it")
        read(processor.output)
        // Asked for the next block, so the output has all of the one before: 95 ms came out of it.
        processor.queueInput(buffer(tenth))
        assertEquals(95_000L, meter.stageWrittenUs)
        assertEquals(95_000L + 5_000L + 100_000L, meter.stageTakenUs, "what was held back and the new block, at the most")
        // The end of the stream pushes the held 5 ms out; the next track's first block finds all of it taken.
        processor.queueEndOfStream()
        assertEquals(95_000L, meter.stageWrittenUs, "nothing is confirmed by an end")
        read(processor.output)
        processor.flush(StreamMetadata.DEFAULT)
        processor.queueInput(buffer(tenth))
        assertEquals(95_000L, meter.stageWrittenUs, "what was put out before a flush may have been dropped with it")
        read(processor.output)
        processor.queueInput(buffer(tenth))
        assertEquals(190_000L, meter.stageWrittenUs, "the continued stream's first block: the limiter holds 5 ms back again")
        // A level lowered now: the audio rendered before lies before what was taken.
        val taken = meter.stageTakenUs
        preamp = -1800
        assertTrue(meter.stageWrittenUs < taken, "the audio rendered before lies before what was taken")
        read(processor.output)
        processor.queueInput(buffer(tenth))
        assertEquals(290_000L, meter.stageWrittenUs)
        // And a block is counted before its level is read: whoever lowers the level after that read finds the block
        // among the audio rendered before.
        assertEquals(meter.stageTakenUs, takenWhenTheLevelWasRead, "the block was already counted when its level was read")
        assertTrue(takenWhenTheLevelWasRead > taken)

        val inner = Proxy.newProxyInstance(AudioSink::class.java.classLoader, arrayOf(AudioSink::class.java)) { _, method, _ ->
            when (method.returnType) {
                java.lang.Boolean.TYPE -> false
                java.lang.Integer.TYPE -> 0
                java.lang.Long.TYPE -> 0L
                java.lang.Float.TYPE -> 0f
                else -> null
            }
        } as AudioSink
        val sink = PcmOnlyAudioSink(inner, meter = meter)
        assertEquals(0, meter.outputFlushes)
        sink.flush()
        assertEquals(1, meter.outputFlushes, "emptied: nothing rendered before is left in it")
    }

    @Test fun theSinkAsksForALookAtTheRouteForEveryBufferPausedToo() {
        val inner = Proxy.newProxyInstance(AudioSink::class.java.classLoader, arrayOf(AudioSink::class.java)) { _, method, _ ->
            when (method.returnType) {
                java.lang.Boolean.TYPE -> false
                java.lang.Integer.TYPE -> 0
                java.lang.Long.TYPE -> 0L
                java.lang.Float.TYPE -> 0f
                else -> null
            }
        } as AudioSink
        var asked = 0
        val sink = PcmOnlyAudioSink(inner, onSinkWrite = { asked++ })
        val pcm = ByteBuffer.allocateDirect(4).order(ByteOrder.nativeOrder())
        // Not yet playing, or paused: Media3 still offers the buffer that waits, about once a second. An output that
        // changed without notice meanwhile must be known before Play, not in the call that starts the track.
        repeat(3) { sink.handleBuffer(pcm, 0L, 1) }
        assertEquals(3, asked)
        sink.play()
        repeat(2) { sink.handleBuffer(pcm, 0L, 1) }
        assertEquals(5, asked)
        sink.pause()
        repeat(3) { sink.handleBuffer(pcm, 0L, 1) }
        assertEquals(8, asked, "paused: the waiting buffer still asks")
    }

    @Test fun theFirstTrackOfAProcessIsKnownAsFloatBeforeAnyFlush() {
        AndroidFloatOutput.resetForTest()
        try {
            val processor = EqualizerAudioProcessor(
                outputEncoding = C.ENCODING_PCM_FLOAT,
                floatAllowed = { AndroidFloatOutput.allowed },
                onOutputEncoding = { AndroidFloatOutput.floatInUse = it == C.ENCODING_PCM_FLOAT },
            ) { SoftwareEqualizerSettings() }
            // A sink builds its first AudioTrack from the configuration, before the pipeline is flushed.
            processor.configure(AudioProcessor.AudioFormat(48000, 2, C.ENCODING_PCM_16BIT))
            assertTrue(AndroidFloatOutput.floatInUse, "a refused first track is float's")
            assertTrue(AndroidFloatOutput.onTrackFailed())
            processor.configure(AudioProcessor.AudioFormat(48000, 2, C.ENCODING_PCM_16BIT))
            assertTrue(!AndroidFloatOutput.floatInUse, "the restart configures 16-bit")
        } finally {
            AndroidFloatOutput.resetForTest()
        }
    }

    @Test fun theFailureCountsOnlyInARowAndOnlyWhen16BitPlays() {
        val values = mutableMapOf<String, Any>()
        val prefs = memoryPreferences(values)
        try {
            fun session(version: Long = 1L) { AndroidFloatOutput.resetForTest(); AndroidFloatOutput.loadFrom(prefs, version) }
            session()
            AndroidFloatOutput.floatInUse = true
            AndroidFloatOutput.onTrackFailed()
            AndroidFloatOutput.floatInUse = false
            AndroidFloatOutput.onSixteenBitFailed()
            AndroidFloatOutput.onTrackWorking()
            assertEquals(0, values["float_output_failures"] ?: 0, "16-bit failed too: the output, not float")
            session()
            AndroidFloatOutput.floatInUse = true
            AndroidFloatOutput.onTrackFailed()
            AndroidFloatOutput.floatInUse = false
            AndroidFloatOutput.onTrackWorking()
            assertEquals(1, values["float_output_failures"], "16-bit played: float's failure")
            session()
            assertTrue(AndroidFloatOutput.allowed, "one failure does not cost float")
            AndroidFloatOutput.floatInUse = true
            AndroidFloatOutput.onTrackWorking()
            assertEquals(0, values["float_output_failures"], "a float track that plays clears the count")
            repeat(2) {
                session()
                AndroidFloatOutput.floatInUse = true
                AndroidFloatOutput.onTrackFailed()
                AndroidFloatOutput.floatInUse = false
                AndroidFloatOutput.onTrackWorking()
            }
            session()
            assertTrue(!AndroidFloatOutput.allowed, "two in a row: 16-bit until an update")
            session(version = 2L)
            assertTrue(AndroidFloatOutput.allowed, "an update tries float again")
        } finally {
            AndroidFloatOutput.resetForTest()
        }
    }

    @Test fun aStaleLouderStartLevelNeverWinsOverALowerOne() {
        val core = NativeEqualizer(48000, 1, SoftwareEqualizerSettings(preamp = -3000), startLevel = 1.0)
        try {
            assertTrue(abs(core.level - Math.pow(10.0, -1.5)) < 1e-12, "stopped at 0 dB, now on IEMs at -30 dB: -30 from the start")
        } finally {
            core.close()
        }
    }

    @Test fun aRaiseMadeWhilePausedRisesInTheNextTrackButALouderOutputStartsAtItsLevel() {
        for (listenerRaised in listOf(true, false)) {
            var settings = SoftwareEqualizerSettings(preamp = -2400)
            val processor = EqualizerAudioProcessor(carryPendingRaise = { listenerRaised }) { settings }
            processor.configure(AudioProcessor.AudioFormat(48000, 1, C.ENCODING_PCM_16BIT))
            processor.flush(StreamMetadata.DEFAULT)
            processor.queueInput(buffer(List(4800) { 10000 }))
            read(processor.output)
            // Paused: the level goes to 0 dB with nothing rendered, then Next (a new core for the new stream).
            settings = settings.copy(preamp = 0)
            processor.flush(StreamMetadata.DEFAULT)
            processor.queueInput(buffer(List(4800) { 10000 }))
            val after = read(processor.output)
            if (listenerRaised) {
                assertTrue(after.isNotEmpty() && after.last() < 2000, "the listener's raise still rises: ${after.lastOrNull()}")
            } else {
                assertEquals(10000, after.last(), "a louder output chosen while stopped starts at its own level")
            }
        }
        // Also when playback already stopped/reset BEFORE the raise, and across a double onReset() or second flush.
        var stoppedSettings = SoftwareEqualizerSettings(preamp = -2400)
        var pendingStoppedRaise: Double? = null
        var epoch = 1L
        val format = AudioProcessor.AudioFormat(48000, 1, C.ENCODING_PCM_16BIT)
        val stopped = EqualizerAudioProcessor(
            carryPendingRaise = { pendingStoppedRaise != null },
            takeStoppedRaiseLevel = { pendingStoppedRaise.also { pendingStoppedRaise = null } },
            routeEpoch = { epoch },
        ) { stoppedSettings }
        stopped.configure(format)
        stopped.flush(StreamMetadata.DEFAULT)
        stopped.queueInput(buffer(List(4800) { 10000 }))
        read(stopped.output)
        // Queue ends / player resets while still at -24 dB, then reset is called twice.
        stopped.reset()
        stopped.reset()
        // Listener raises to 0 dB while stopped, then starts a track (Media3 issues two flushes before PCM).
        pendingStoppedRaise = Math.pow(10.0, -24.0 / 20.0)
        stoppedSettings = SoftwareEqualizerSettings(preamp = 0)
        stopped.configure(format)
        stopped.flush(StreamMetadata.DEFAULT)
        stopped.flush(StreamMetadata.DEFAULT)
        stopped.queueInput(buffer(List(4800) { 10000 }))
        val afterStoppedRaise = read(stopped.output)
        assertTrue(afterStoppedRaise.isNotEmpty() && afterStoppedRaise.last() < 2000, "stopped raise still rises: ${afterStoppedRaise.lastOrNull()}")

        // Double onReset() mid-rise preserves reachedBeforeReset unless the route changes before the next flush.
        stopped.reset()
        stopped.reset()
        epoch++ // route changed to 0 dB Speaker while reset
        stopped.configure(format)
        stopped.flush(StreamMetadata.DEFAULT)
        stopped.queueInput(buffer(List(1000) { 10000 }))
        assertEquals(10000, read(stopped.output).first(), "route switch discards pre-reset rise")
    }

    @Test fun aQuickLowerThenRaiseWhilePlayingNeverDipsBelowWhereTheLevelWas() {
        var settings = SoftwareEqualizerSettings(preamp = 0)
        var pending: Double? = null
        val processor = EqualizerAudioProcessor(
            carryPendingRaise = { pending != null },
            takeStoppedRaiseLevel = { pending.also { pending = null } },
        ) { settings }
        processor.configure(AudioProcessor.AudioFormat(48000, 1, C.ENCODING_PCM_16BIT))
        processor.flush(StreamMetadata.DEFAULT)
        repeat(3) { processor.queueInput(buffer(List(960) { 10000 })); read(processor.output) }
        // Mid-playback the slider goes to -24 dB and back up to -6 dB before the next buffer: the raise starts from
        // -24 dB, a level this playing core never reached; it must fall from where it is, not step down to -24 dB.
        pending = Math.pow(10.0, -2400 / 2000.0)
        settings = settings.copy(preamp = -600)
        processor.queueInput(buffer(List(4800) { 10000 }))
        val after = read(processor.output)
        assertTrue(after.min() > 4800, "no step down to -24 dB while playing: ${after.min()}")
        assertTrue(after.last() in 4900..5100, "settles at -6 dB: ${after.last()}")
    }

    @Test fun aRendererResetDuringARiseStartsTheNextCoreWhereTheRiseHadGot() {
        var settings = SoftwareEqualizerSettings(preamp = -2400)
        val processor = EqualizerAudioProcessor { settings }
        val format = AudioProcessor.AudioFormat(48000, 1, C.ENCODING_PCM_16BIT)
        processor.configure(format)
        processor.flush(StreamMetadata.DEFAULT)
        processor.queueInput(buffer(List(4800) { 10000 }))
        read(processor.output)
        settings = settings.copy(preamp = 0)
        processor.queueInput(buffer(List(4800) { 10000 }))
        read(processor.output)
        processor.reset()
        processor.configure(format)
        processor.flush(StreamMetadata.DEFAULT)
        processor.queueInput(buffer(List(4800) { 10000 }))
        val after = read(processor.output)
        assertTrue(after.isNotEmpty() && after.last() < 2000, "still well down after the reset: ${after.lastOrNull()}")
    }

    private fun memoryPreferences(values: MutableMap<String, Any>): android.content.SharedPreferences =
        Proxy.newProxyInstance(
            android.content.SharedPreferences::class.java.classLoader,
            arrayOf(android.content.SharedPreferences::class.java),
        ) { _, method, args ->
            when (method.name) {
                "getInt", "getLong", "getString" -> values[args!![0] as String] ?: args[1]
                "edit" -> {
                    val pending = mutableMapOf<String, Any?>()
                    val removed = mutableSetOf<String>()
                    lateinit var editor: android.content.SharedPreferences.Editor
                    editor = Proxy.newProxyInstance(
                        android.content.SharedPreferences.Editor::class.java.classLoader,
                        arrayOf(android.content.SharedPreferences.Editor::class.java),
                    ) { _, m, a ->
                        when (m.name) {
                            "putInt", "putLong", "putString" -> {
                                val k = a!![0] as String
                                removed -= k
                                pending[k] = a[1]
                                editor
                            }
                            "remove" -> {
                                val k = a!![0] as String
                                pending.remove(k)
                                removed += k
                                editor
                            }
                            "apply" -> {
                                removed.forEach(values::remove)
                                pending.forEach { (k, v) -> if (v == null) values.remove(k) else values[k] = v }
                                null
                            }
                            else -> error("Unexpected editor call ${m.name}")
                        }
                    } as android.content.SharedPreferences.Editor
                    editor
                }
                else -> error("Unexpected preferences call ${method.name}")
            }
        } as android.content.SharedPreferences

    @Test fun aSeekDuringARiseStartsTheNewStreamWhereTheRiseHadGot() {
        var settings = SoftwareEqualizerSettings(preamp = -2400)
        val processor = EqualizerAudioProcessor { settings }
        processor.configure(AudioProcessor.AudioFormat(48000, 1, C.ENCODING_PCM_16BIT))
        processor.flush(StreamMetadata.DEFAULT)
        processor.queueInput(buffer(List(4800) { 10000 }))
        read(processor.output)
        settings = settings.copy(preamp = 0)
        processor.queueInput(buffer(List(4800) { 10000 }))
        read(processor.output)
        // A seek inside the second of the rise: a new core for the new stream.
        processor.flush(StreamMetadata.DEFAULT)
        processor.queueInput(buffer(List(4800) { 10000 }))
        val after = read(processor.output)
        assertTrue(after.isNotEmpty() && after.last() < 2000, "still well down after the seek: ${after.lastOrNull()}")
        assertTrue(after.last() > 10000 * 0.063, "and above where it started")
    }

    @Test fun theMeterKnowsWhatARiseReachedNotWhereItIsHeading() {
        val meter = EqualizerMeter()
        var preamp = -3000
        val processor = EqualizerAudioProcessor(meter) { SoftwareEqualizerSettings(preamp = preamp) }
        processor.configure(AudioProcessor.AudioFormat(48000, 1, C.ENCODING_PCM_16BIT))
        processor.flush(StreamMetadata.DEFAULT)
        val tenth = List(4800) { 1000 }
        processor.queueInput(buffer(tenth))
        assertEquals(-3000, meter.bufferedPreamp())
        // Raised to 0 dB by mistake. The rise takes a second: a tenth of a second in, the audio is 3 dB up, and a
        // block that may be on its way while a lower level is set can add 3 more. Nothing is anywhere near 0 dB.
        preamp = 0
        processor.queueInput(buffer(tenth))
        assertTrue(meter.bufferedPreamp() in -2401..-2399, "3 dB reached, 3 more for the block after: ${meter.bufferedPreamp()}")
        // Taken straight back: what is buffered is what the rise reached, and the guard is measured from that.
        preamp = -3000
        processor.queueInput(buffer(tenth))
        assertTrue(meter.bufferedPreamp() in -2701..-2699, "the loudest audio rendered: ${meter.bufferedPreamp()}")
        // The end of a stream pushes out the frames the limiter held; mid-rise they are a little louder still.
        preamp = 0
        processor.queueInput(buffer(tenth))
        processor.queueEndOfStream()
        assertTrue(meter.bufferedPreamp() in -2401..-2399, "${meter.bufferedPreamp()}")
        processor.reset()
        assertEquals(EqualizerMeter.NOTHING_PROCESSED, meter.bufferedPreamp(), "a released output holds nothing, expected or rendered")
    }

    @Test fun aGainInMillibelsIsNeverQuieterThanTheGain() {
        for (level in -3000..0 step 50) {
            assertEquals(level, EqualizerMeter.millibelsAtLeast(Math.pow(10.0, level / 2000.0)), "a steady level is itself")
        }
        assertEquals(-599, EqualizerMeter.millibelsAtLeast(Math.pow(10.0, -599.5 / 2000.0)), "between two: the louder")
        assertEquals(0, EqualizerMeter.millibelsAtLeast(1.0))
        assertEquals(0, EqualizerMeter.millibelsAtLeast(Double.NaN), "unknown is as loud as it gets")
        assertEquals(SoftwareEqualizerSettings.MIN_PREAMP_MILLIBELS, EqualizerMeter.millibelsAtLeast(1e-9))
        // A block being rendered counts before it is recorded, and nothing expected outlives a release.
        val meter = EqualizerMeter()
        meter.expectProcessed(-1200)
        assertEquals(-1200, meter.bufferedPreamp(), "the first block, while it renders")
        meter.recordProcessed(-1800, nowMs = 1_000L)
        assertEquals(-1200, meter.bufferedPreamp())
        meter.expectProcessed(-2400)
        assertEquals(-1800, meter.bufferedPreamp(), "what was rendered stays for as long as it may be buffered")
        meter.forgetProcessed()
        assertEquals(EqualizerMeter.NOTHING_PROCESSED, meter.bufferedPreamp())
    }

    @Test fun theMeterKeepsTheLoudestLevelOfTheLastSecondAndAHalfOfAudio() {
        val meter = EqualizerMeter()
        meter.recordProcessed(0, nowMs = 10_000L)
        // A slider drag: many levels in a row do not push the louder one out.
        for (k in 1..200) meter.recordProcessed(-10 * k, nowMs = 10_000L + k * 2)
        assertEquals(0, meter.bufferedPreamp())
        meter.recordProcessed(-1800, nowMs = 10_400L + EqualizerMeter.BUFFERED_WINDOW_MS + 200)
        assertEquals(-1800, meter.bufferedPreamp(), "the 0 dB audio has had time to play")
        // Paused right after lowering: the window counts back from the newest audio, not from the clock.
        val paused = EqualizerMeter()
        paused.recordProcessed(0, nowMs = 50_000L)
        paused.recordProcessed(-1800, nowMs = 50_300L)
        assertEquals(0, paused.bufferedPreamp(), "however long the pause, that 0 dB audio is still queued")
        // Negative JVM nanoTime origins must never underflow the slot index or lose bucket tags.
        val negative = EqualizerMeter()
        negative.recordProcessed(-600, nowMs = -25_350L)
        negative.recordProcessed(-1800, nowMs = -25_050L)
        assertEquals(-600, negative.bufferedPreamp())
    }

    @Test fun configureTimeFloatRefusalRetriesInSixteenBitWithoutRaisingAnErrorAndSticksPerRoute() {
        val values = mutableMapOf<String, Any>()
        val prefs = memoryPreferences(values)
        try {
            var activeRoute = "usb:quirky"
            AndroidFloatOutput.resetForTest()
            AndroidFloatOutput.loadFrom(prefs, 1L)
            val processor = EqualizerAudioProcessor(
                outputEncoding = C.ENCODING_PCM_FLOAT,
                floatAllowed = { AndroidFloatOutput.isAllowed(activeRoute) },
                onOutputEncoding = { AndroidFloatOutput.floatInUse = it == C.ENCODING_PCM_FLOAT },
            ) { SoftwareEqualizerSettings() }
            var configureCalls = 0
            val inner = Proxy.newProxyInstance(AudioSink::class.java.classLoader, arrayOf(AudioSink::class.java)) { _, method, _ ->
                when (method.name) {
                    "configure" -> {
                        configureCalls++
                        val format = processor.configure(AudioProcessor.AudioFormat(48000, 2, C.ENCODING_PCM_16BIT))
                        if (format.encoding == C.ENCODING_PCM_FLOAT && activeRoute == "usb:quirky") {
                            throw IllegalStateException("AudioTrack.getMinBufferSize returned ERROR_BAD_VALUE")
                        }
                        null
                    }
                    "handleBuffer" -> true
                    "getAudioTrackBufferSizeUs" -> 250_000L
                    else -> null
                }
            } as AudioSink
            val sink = PcmOnlyAudioSink(inner, streams = PcmStreams(), currentRouteKey = { activeRoute })
            val inputFormat = Format.Builder().setSampleMimeType(MimeTypes.AUDIO_RAW).setPcmEncoding(C.ENCODING_PCM_16BIT)
                .setSampleRate(48000).setChannelCount(2).build()
            sink.configure(inputFormat, 0, null)
            assertEquals(2, configureCalls, "retried synchronously in 16-bit")
            assertTrue(!AndroidFloatOutput.floatInUse)
            assertTrue(!AndroidFloatOutput.takeRestart(1L), "no player error raised, so no error restart armed")
            assertTrue(sink.handleBuffer(ByteBuffer.allocateDirect(4), 0L, 1))

            // A second session where Speaker plays float first must NOT wipe the quirky USB route's failure count.
            AndroidFloatOutput.resetForTest()
            AndroidFloatOutput.loadFrom(prefs, 1L)
            activeRoute = "speaker"
            sink.configure(inputFormat, 0, null)
            assertTrue(AndroidFloatOutput.floatInUse, "speaker still gets 32-bit float")
            assertTrue(sink.handleBuffer(ByteBuffer.allocateDirect(8), 0L, 1))
            activeRoute = "usb:quirky"
            sink.configure(inputFormat, 0, null)
            assertTrue(!AndroidFloatOutput.floatInUse, "quirky USB falls back again")
            assertTrue(sink.handleBuffer(ByteBuffer.allocateDirect(4), 0L, 1))

            // Third session: quirky USB goes straight to 16-bit while Speaker still gets float.
            AndroidFloatOutput.resetForTest()
            AndroidFloatOutput.loadFrom(prefs, 1L)
            assertTrue(AndroidFloatOutput.isAllowed("speaker"))
            assertTrue(!AndroidFloatOutput.isAllowed("usb:quirky"))
        } finally {
            AndroidFloatOutput.resetForTest()
        }
    }

    @Test fun steadyAttenuationDoesNotMuffleANewLouderStreamAndPreFirstFrameDropsSettleImmediately() {
        var settings = SoftwareEqualizerSettings(preamp = -2400)
        val processor = EqualizerAudioProcessor { settings }
        val format = AudioProcessor.AudioFormat(48000, 1, C.ENCODING_PCM_16BIT)
        processor.configure(format)
        processor.flush(StreamMetadata.DEFAULT)
        processor.queueInput(buffer(List(4800) { 10000 }))
        read(processor.output)
        // Unplugged steady -24 dB IEMs -> reset -> playing on 0 dB Speaker: full 0 dB from the first frame.
        processor.reset()
        settings = SoftwareEqualizerSettings(preamp = 0)
        processor.configure(format)
        processor.flush(StreamMetadata.DEFAULT)
        processor.queueInput(buffer(List(1000) { 10000 }))
        val speakerOut = read(processor.output)
        assertTrue(speakerOut.isNotEmpty() && speakerOut.all { it == 10000 }, "steady old level never triggers a 1s fade: ${speakerOut.first()}")

        // Route drops from 0 dB to -24 dB AFTER onFlush built the core, BEFORE the first PCM buffer arrives.
        processor.flush(StreamMetadata.DEFAULT)
        settings = SoftwareEqualizerSettings(preamp = -2400)
        processor.queueInput(buffer(List(1000) { 10000 }))
        val settledOut = read(processor.output)
        val ceiling = (10000 * Math.pow(10.0, -24.0 / 20.0)).toInt() + 2
        assertTrue(settledOut.isNotEmpty() && settledOut.all { abs(it) <= ceiling }, "settled from frame 0 without a 20 ms 0 dB blast")

        // NativeEqualizer also enforces output ByteBuffer limit(), not only capacity().
        val limitedOut = ByteBuffer.allocateDirect(400).order(ByteOrder.nativeOrder()).apply { limit(4) }
        val eq = NativeEqualizer(48000, 1, SoftwareEqualizerSettings())
        try {
            assertFailsWith<IllegalArgumentException> { eq.processPcm16(buffer(List(10) { 100 }), limitedOut) }
            assertFailsWith<IllegalArgumentException> { eq.processPcm16ToFloat(buffer(List(10) { 100 }), limitedOut) }
        } finally {
            eq.close()
        }
    }

    @Test fun formatChangeResetsChannelHistoriesAndHandlesMono() {
        val processor = EqualizerAudioProcessor { SoftwareEqualizerSettings().withPreset(1) }
        processor.configure(AudioProcessor.AudioFormat(48000, 2, C.ENCODING_PCM_16BIT))
        processor.flush(StreamMetadata.DEFAULT)
        processor.queueInput(buffer(List(400) { 10000 }))
        read(processor.output)
        processor.configure(AudioProcessor.AudioFormat(16000, 1, C.ENCODING_PCM_16BIT))
        processor.flush(StreamMetadata.DEFAULT)
        processor.queueInput(buffer(List(100) { 0 }))
        val result = read(processor.output)
        processor.queueEndOfStream()
        assertEquals(List(100) { 0 }, result + read(processor.output))
    }

    @Test fun lookaheadPreservesShortStreamsAndPendingOutputAtEndOfStream() {
        for (length in listOf(1, 239, 240, 241, 1200)) {
            val processor = EqualizerAudioProcessor { SoftwareEqualizerSettings() }
            processor.configure(AudioProcessor.AudioFormat(48000, 1, C.ENCODING_PCM_16BIT))
            processor.flush(StreamMetadata.DEFAULT)
            val samples = List(length) { it % 100 - 50 }
            processor.queueInput(buffer(samples))
            // EOS before getOutput must append the delayed tail instead of replacing pending PCM.
            processor.queueEndOfStream()
            assertEquals(samples, read(processor.output), "Length=$length")
            assertTrue(processor.isEnded)
            processor.queueEndOfStream()
            assertTrue(!processor.output.hasRemaining())
        }
    }

    @Test fun delayedOutputIsIndependentOfInputChunkBoundaries() {
        val samples = List(4000) { (10000 * sin(2 * PI * 40 * it / 48000)).toInt() }
        fun render(chunkSize: Int): List<Int> {
            val processor = EqualizerAudioProcessor { SoftwareEqualizerSettings().withPreset(1).copy(bass = 1000) }
            processor.configure(AudioProcessor.AudioFormat(48000, 1, C.ENCODING_PCM_16BIT))
            processor.flush(StreamMetadata.DEFAULT)
            return buildList {
                for (chunk in samples.chunked(chunkSize)) {
                    processor.queueInput(buffer(chunk))
                    addAll(read(processor.output))
                }
                processor.queueEndOfStream()
                addAll(read(processor.output))
                assertTrue(processor.isEnded)
            }
        }
        val oneBuffer = render(samples.size)
        assertEquals(samples.size, oneBuffer.size)
        assertEquals(oneBuffer, render(137))
        assertEquals(oneBuffer, render(1))
    }

    @Test fun pcm16ShippingPathLimitsBoostedPeaksBeforeIntegerQuantization() {
        val processor = EqualizerAudioProcessor { SoftwareEqualizerSettings(true, List(10) { 1500 }, 1000) }
        processor.configure(AudioProcessor.AudioFormat(48000, 2, C.ENCODING_PCM_16BIT))
        processor.flush(StreamMetadata.DEFAULT)
        val samples = (0 until 48000).flatMap { frame ->
            val sample = (30000 * sin(2 * PI * 40 * frame / 48000)).toInt()
            listOf(sample, -sample / 4)
        }
        val actual = buildList {
            for (chunk in samples.chunked(1024)) {
                processor.queueInput(buffer(chunk))
                addAll(read(processor.output))
            }
            processor.queueEndOfStream()
            addAll(read(processor.output))
        }
        assertEquals(samples.size, actual.size)
        val peak = actual.maxOf(::abs)
        assertTrue(peak in 30000..30936, "Peak must approach the -0.5 dB ceiling without clipping: $peak")
        assertTrue(actual.chunked(2).all { abs(it[0] / 4.0 + it[1]) < 4 }, "Stereo gain must remain linked")
        processor.reset()
    }

    @Test fun jniRejectsMismatchedLayoutsAndInvalidResponseRatesBeforeAccessingBuffers() {
        assertFailsWith<IllegalArgumentException> { NativeEqualizerJni.create(0, 2) }
        val handle = NativeEqualizerJni.create(48000, 2)
        try {
            assertFailsWith<IllegalArgumentException> { NativeEqualizerJni.processFloat(handle, floatArrayOf(0f), 1, 1) }
            val input = buffer(listOf(1))
            val output = buffer(listOf(0))
            assertFailsWith<IllegalArgumentException> { NativeEqualizerJni.processPcm16(handle, input, 0, output, 0, 1, 1) }
            assertFailsWith<IllegalArgumentException> { NativeEqualizerJni.drain(handle, output, 0, 1, 1) }
            val gains = floatArrayOf(123f)
            assertFailsWith<IllegalArgumentException> { NativeEqualizerJni.response(0, true, IntArray(10), 0, floatArrayOf(1000f), gains) }
            assertEquals(123f, gains[0])
        } finally { NativeEqualizerJni.destroy(handle) }
    }

    @Test fun unsupportedInputIsRejectedInsteadOfSilentlyBypassingEffects() {
        val processor = EqualizerAudioProcessor { SoftwareEqualizerSettings() }
        assertFailsWith<AudioProcessor.UnhandledAudioFormatException> {
            processor.configure(AudioProcessor.AudioFormat(48000, 2, C.ENCODING_PCM_FLOAT))
        }
    }

    @Test fun compressedPassthroughAndOffloadCannotBypassTheProcessor() {
        val delegate = Proxy.newProxyInstance(AudioSink::class.java.classLoader, arrayOf(AudioSink::class.java)) { _, method, _ ->
            when (method.name) {
                "getFormatSupport" -> AudioSink.SINK_FORMAT_SUPPORTED_DIRECTLY
                else -> error("Unexpected delegation to ${method.name}")
            }
        } as AudioSink
        val sink = PcmOnlyAudioSink(delegate)
        for (mime in listOf(MimeTypes.AUDIO_AC3, MimeTypes.AUDIO_E_AC3, MimeTypes.AUDIO_AAC, MimeTypes.AUDIO_MPEG)) {
            val format = Format.Builder().setSampleMimeType(mime).build()
            assertTrue(!sink.supportsFormat(format))
            assertTrue(!sink.getFormatOffloadSupport(format).isFormatSupported)
        }
        assertTrue(sink.supportsFormat(Format.Builder().setSampleMimeType(MimeTypes.AUDIO_RAW).build()))
    }

    @Test fun aRendererFlushFadesTheNextStreamInWhileOtherFlushesStayBitExact() {
        val restart = AtomicBoolean(false)
        val delegate = Proxy.newProxyInstance(AudioSink::class.java.classLoader, arrayOf(AudioSink::class.java)) { _, method, _ ->
            if (method.name == "flush") null else error("Unexpected delegation to ${method.name}")
        } as AudioSink
        val processor = EqualizerAudioProcessor(restart = restart) { SoftwareEqualizerSettings() }
        processor.configure(AudioProcessor.AudioFormat(48000, 2, C.ENCODING_PCM_16BIT))
        val steady = List(2400 * 2) { 20000 }

        PcmOnlyAudioSink(delegate, restart).flush()
        processor.flush(StreamMetadata.DEFAULT)
        assertTrue(!restart.get())
        processor.queueInput(buffer(steady))
        val faded = read(processor.output)
        val fadeFrames = 48000 / 200
        assertTrue(abs(faded[0]) < 200, "starts from near silence")
        assertTrue((1 until fadeFrames).all { faded[2 * it] >= faded[2 * (it - 1)] }, "rises monotonically")
        assertTrue(faded.size > fadeFrames * 2 && faded.drop(fadeFrames * 2).all { it == 20000 }, "bit-exact after the fade")

        // Media3's own reconfiguration flush (no renderer reposition) keeps the stream untouched.
        processor.flush(StreamMetadata.DEFAULT)
        processor.queueInput(buffer(steady))
        val plain = read(processor.output)
        assertEquals(steady.take(plain.size), plain)
    }

    @Test fun theFadeSurvivesTheSecondFlushMedia3IssuesOnceTheNewTrackStarts() {
        val restart = AtomicBoolean(false)
        val delegate = Proxy.newProxyInstance(AudioSink::class.java.classLoader, arrayOf(AudioSink::class.java)) { _, method, _ ->
            if (method.name == "flush") null else error("Unexpected delegation to ${method.name}")
        } as AudioSink
        val processor = EqualizerAudioProcessor(restart = restart) { SoftwareEqualizerSettings() }
        processor.configure(AudioProcessor.AudioFormat(48000, 2, C.ENCODING_PCM_16BIT))
        val steady = List(2400 * 2) { 20000 }

        // DefaultAudioSink.flush() flushes the chain, then initializeAudioOutput's first buffer
        // flushes it again (setupAudioProcessors) before any PCM arrives.
        PcmOnlyAudioSink(delegate, restart).flush()
        processor.flush(StreamMetadata.DEFAULT)
        processor.flush(StreamMetadata.DEFAULT)
        processor.queueInput(buffer(steady))
        val faded = read(processor.output)
        val fadeFrames = 48000 / 200
        assertTrue(abs(faded[0]) < 200, "starts from near silence")
        assertTrue((1 until fadeFrames).all { faded[2 * it] >= faded[2 * (it - 1)] }, "rises monotonically")

        // Once PCM has played, a later internal flush is bit-exact again.
        processor.flush(StreamMetadata.DEFAULT)
        processor.queueInput(buffer(steady))
        val plain = read(processor.output)
        assertEquals(steady.take(plain.size), plain)
    }

    private val bassCurve = SoftwareEqualizerSettings().withPreset(1)
    private val lookahead = 48000 / 200

    /** A tone of [period] frames, exactly periodic; each channel is a quarter cycle and some level apart. */
    private fun tone(frames: Int, channels: Int, amplitude: Int = 16384, period: Int = 800, from: Int = 0): List<Int> =
        (from until from + frames).flatMap { frame ->
            List(channels) { channel ->
                (amplitude * (1 - 0.25 * channel) * sin(2 * PI * ((frame + channel * period / 4) % period) / period)).toInt()
            }
        }

    private fun processor(rate: Int, channels: Int, restart: AtomicBoolean = AtomicBoolean(false), settings: () -> SoftwareEqualizerSettings = { bassCurve }) =
        EqualizerAudioProcessor(restart = restart, readSettings = settings)
            .also { it.configure(AudioProcessor.AudioFormat(rate, channels, C.ENCODING_PCM_16BIT)) }

    /** Media3 at the end of a stream: end of input, every frame read out. A stream gives back as many frames as it took. */
    private fun EqualizerAudioProcessor.finish(queued: Int, already: List<Int>): List<Int> {
        queueEndOfStream()
        val all = already + read(output)
        assertEquals(queued, all.size, "a stream gives back every frame before it ends")
        assertTrue(isEnded)
        return all
    }

    /** [streams] as an automatic track change hands them over: each ends, is read out, and an internal flush opens the next. */
    private fun EqualizerAudioProcessor.play(streams: List<List<Int>>): List<Int> = streams.flatMap { stream ->
        flush(StreamMetadata.DEFAULT)
        if (stream.isNotEmpty()) queueInput(buffer(stream))
        finish(stream.size, read(output))
    }

    private fun assertSamePcm(expected: List<Int>, actual: List<Int>, channels: Int, what: String) {
        assertEquals(expected.size, actual.size, "$what: length")
        val first = expected.indices.firstOrNull { expected[it] != actual[it] } ?: return
        val differing = expected.indices.count { expected[it] != actual[it] }
        val widest = expected.indices.maxOf { abs(expected[it] - actual[it]) }
        throw AssertionError(
            "$what: $differing samples differ, first at frame ${first / channels} " +
                "(expected ${expected[first]}, was ${actual[first]}), widest by $widest",
        )
    }

    private fun rendererFlush(restart: AtomicBoolean) {
        val delegate = Proxy.newProxyInstance(AudioSink::class.java.classLoader, arrayOf(AudioSink::class.java)) { _, method, _ ->
            if (method.name == "flush") null else error("Unexpected delegation to ${method.name}")
        } as AudioSink
        PcmOnlyAudioSink(delegate, restart).flush()
    }

    @Test fun anAutomaticTrackChangeContinuesTheEqualizedStreamFrameForFrame() {
        for (channels in listOf(1, 2)) {
            val samples = tone(48000, channels)
            val whole = processor(48000, channels).play(listOf(samples))
            // Frame 24200 is a crest of the 60 Hz tone: the worst place for the filters to forget their past.
            val cut = 24200 * channels
            val split = processor(48000, channels).play(listOf(samples.take(cut), samples.drop(cut)))
            assertSamePcm(whole, split, channels, "$channels ch, two streams against one")
        }
    }

    @Test fun aStreamShorterThanTheLookaheadAndAnEmptyOneAreContinuedToo() {
        for (channels in listOf(1, 2)) {
            val samples = tone(48000, channels)
            val whole = processor(48000, channels).play(listOf(samples))
            val cuts = listOf(0, 24200, 24300, 24300, 24301, 48000).map { it * channels }
            val split = processor(48000, channels).play(cuts.zipWithNext { from, to -> samples.subList(from, to) })
            assertSamePcm(whole, split, channels, "$channels ch, five streams against one")
        }
    }

    @Test fun aCurveChangeUnderWayAtTheTrackChangeGoesOnWhereItWas() {
        val samples = tone(48000, 2)
        // The new curve is taken up 100 frames before the seam (its 20 ms blend is then cut by it) or right at it.
        for (before in listOf(100, 0)) {
            val cut = 24200 * 2
            val parts = listOf(samples.take(cut - before * 2), samples.subList(cut - before * 2, cut), samples.drop(cut))
            fun render(seam: Boolean): List<Int> {
                var settings = bassCurve
                val processor = processor(48000, 2) { settings }
                processor.flush(StreamMetadata.DEFAULT)
                val first = buildList {
                    processor.queueInput(buffer(parts[0])); addAll(read(processor.output))
                    if (before > 0) {
                        settings = SoftwareEqualizerSettings().withPreset(3)
                        processor.queueInput(buffer(parts[1])); addAll(read(processor.output))
                    }
                }
                if (!seam) {
                    settings = SoftwareEqualizerSettings().withPreset(3)
                    processor.queueInput(buffer(parts[2]))
                    return processor.finish(samples.size, first + read(processor.output))
                }
                val ended = processor.finish(cut, first)
                processor.flush(StreamMetadata.DEFAULT)
                settings = SoftwareEqualizerSettings().withPreset(3)
                processor.queueInput(buffer(parts[2]))
                return ended + processor.finish(parts[2].size, read(processor.output))
            }
            assertSamePcm(render(seam = false), render(seam = true), 2, "curve changed $before frames before the seam")
        }
    }

    @Test fun theLimiterGoesOnHoldingAndReleasingAcrossTheTrackChange() {
        val loudCurve = SoftwareEqualizerSettings(true, List(10) { 1500 }, 1000)
        for (channels in listOf(1, 2)) {
            // The loud stream's peaks are held for 20 ms and released over 100 ms: both run into the quiet one.
            val loud = tone(24000, channels, amplitude = 30000, period = 48)
            val quiet = tone(24000, channels, amplitude = 1000)
            val whole = processor(48000, channels) { loudCurve }.play(listOf(loud + quiet))
            val split = processor(48000, channels) { loudCurve }.play(listOf(loud, quiet))
            assertSamePcm(whole, split, channels, "$channels ch, loud into quiet")
        }
    }

    /**
     * A stream must be given back whole before the next one is known, so its last 5 ms are limited
     * as if silence followed. When the next track opens louder than the ceiling, one stream would
     * already have turned those 5 ms down for it; two cannot. Everything else is the same.
     */
    @Test fun onlyTheLastLookaheadOfAStreamIsLimitedWithoutKnowingTheNextOne() {
        val loudCurve = SoftwareEqualizerSettings(true, List(10) { 1500 }, 1000)
        for (channels in listOf(1, 2)) {
            val quiet = tone(24000, channels, amplitude = 1000)
            val loud = tone(24000, channels, amplitude = 30000, period = 48)
            val whole = processor(48000, channels) { loudCurve }.play(listOf(quiet + loud))
            val split = processor(48000, channels) { loudCurve }.play(listOf(quiet, loud))
            val alone = processor(48000, channels) { loudCurve }.play(listOf(quiet))
            val tail = (24000 - lookahead) * channels
            assertSamePcm(whole.take(tail), split.take(tail), channels, "$channels ch, the first stream up to its last 5 ms")
            assertSamePcm(whole.drop(quiet.size), split.drop(quiet.size), channels, "$channels ch, the whole second stream")
            assertSamePcm(alone.drop(tail), split.subList(tail, quiet.size), channels, "$channels ch, the last 5 ms end as the stream alone ends")
            assertTrue(whole.subList(tail, quiet.size) != split.subList(tail, quiet.size), "one stream turns the last 5 ms down for the loud entry")
        }
    }

    @Test fun aRepositionAfterAnEndedStreamStillStartsFreshAndFadesIn() {
        for (flushes in listOf(1, 2)) {
            val samples = tone(48000, 2)
            val cut = 24200 * 2
            val restart = AtomicBoolean(false)
            val processor = processor(48000, 2, restart)
            processor.play(listOf(samples.take(cut)))
            rendererFlush(restart)
            repeat(flushes) { processor.flush(StreamMetadata.DEFAULT) }
            processor.queueInput(buffer(samples.drop(cut)))
            val resumed = read(processor.output)

            val freshRestart = AtomicBoolean(false)
            val fresh = processor(48000, 2, freshRestart)
            rendererFlush(freshRestart)
            fresh.flush(StreamMetadata.DEFAULT)
            fresh.queueInput(buffer(samples.drop(cut)))
            assertSamePcm(read(fresh.output), resumed, 2, "$flushes flushes: a reposition is a fresh faded start")
            assertTrue(abs(resumed[0]) < 200 && abs(resumed[1]) < 200, "starts from near silence")

            val continued = processor(48000, 2)
            continued.play(listOf(samples.take(cut)))
            continued.flush(StreamMetadata.DEFAULT)
            continued.queueInput(buffer(samples.drop(cut)))
            assertTrue(read(continued.output) != resumed, "and is not the continued stream")
        }
    }

    @Test fun aFadeInCutShortByATrackChangeFinishesInTheNextStream() {
        // Quiet enough to stay under the limiter: the 100 frames then end the same with or without what follows.
        val samples = tone(4800, 2, amplitude = 4000)
        fun render(streams: List<List<Int>>): List<Int> {
            val restart = AtomicBoolean(false)
            val processor = processor(48000, 2, restart)
            rendererFlush(restart)
            return processor.play(streams)
        }
        val whole = render(listOf(samples))
        assertTrue(abs(whole[0]) < 200 && abs(whole[1]) < 200, "starts from near silence")
        // The reposition's 240-frame rise is 100 frames in when the track ends.
        assertSamePcm(whole, render(listOf(samples.take(200), samples.drop(200))), 2, "a 100-frame stream after a reposition, then the next")
    }

    @Test fun aFormatChangeAfterAnEndedStreamStartsFreshFilters() {
        for ((rate, channels) in listOf(48000 to 1, 44100 to 2, 16000 to 1)) {
            val processor = processor(48000, 2)
            processor.play(listOf(tone(24200, 2)))
            processor.configure(AudioProcessor.AudioFormat(rate, channels, C.ENCODING_PCM_16BIT))
            val next = tone(4800, channels, from = 24200)
            assertSamePcm(processor(rate, channels).play(listOf(next)), processor.play(listOf(next)), channels, "$rate Hz, $channels ch after 48000 Hz stereo")
        }
    }

    @Test fun aFlushThatDropsTheLookaheadStartsFreshFilters() {
        val samples = tone(48000, 2)
        val cut = 24200 * 2
        val processor = processor(48000, 2)
        processor.flush(StreamMetadata.DEFAULT)
        processor.queueInput(buffer(samples.take(cut)))
        read(processor.output)
        // No end of stream: the delayed frames are thrown away, so what follows does not continue them.
        val next = samples.drop(cut)
        assertSamePcm(processor(48000, 2).play(listOf(next)), processor.play(listOf(next)), 2, "after a flush in mid-stream")
    }

    private fun readFloats(buffer: ByteBuffer): List<Float> = buildList {
        while (buffer.hasRemaining()) add(buffer.float)
    }

    @Test fun floatOutputPreservesFullDynamicRangeUnderDeepPreampAttenuationThroughDefaultAudioSink() {
        val meter = EqualizerMeter()
        val settings = CrossfadeSettings()
        val streams = PcmStreams()
        val eqSettings = SoftwareEqualizerSettings(enabled = false, preamp = -2400) // -24 dB for sensitive IEMs
        var observedEncoding = C.ENCODING_INVALID
        val captured = ArrayList<Float>()

        val provider = object : androidx.media3.exoplayer.audio.AudioOutputProvider {
            override fun getFormatSupport(formatConfig: androidx.media3.exoplayer.audio.AudioOutputProvider.FormatConfig) =
                androidx.media3.exoplayer.audio.AudioOutputProvider.FormatSupport.Builder()
                    .setFormatSupportLevel(androidx.media3.exoplayer.audio.AudioOutputProvider.FORMAT_SUPPORTED_DIRECTLY)
                    .build()
            override fun getOutputConfig(formatConfig: androidx.media3.exoplayer.audio.AudioOutputProvider.FormatConfig) =
                androidx.media3.exoplayer.audio.AudioOutputProvider.OutputConfig.Builder()
                    .setEncoding(formatConfig.format.pcmEncoding)
                    .setSampleRate(formatConfig.format.sampleRate)
                    .setChannelMask(android.media.AudioFormat.CHANNEL_OUT_STEREO)
                    .setBufferSize(formatConfig.format.sampleRate * 8)
                    .build()
            override fun getAudioOutput(config: androidx.media3.exoplayer.audio.AudioOutputProvider.OutputConfig): androidx.media3.exoplayer.audio.AudioOutput {
                observedEncoding = config.encoding
                return object : androidx.media3.exoplayer.audio.AudioOutput {
                    private var frames = 0L
                    override fun play() = Unit
                    override fun pause() = Unit
                    override fun write(buffer: ByteBuffer, encodedAccessUnitCount: Int, presentationTimeUs: Long): Boolean {
                        val floats = buffer.duplicate().order(ByteOrder.nativeOrder()).asFloatBuffer()
                        while (floats.hasRemaining()) captured += floats.get()
                        frames += buffer.remaining() / 8
                        buffer.position(buffer.limit())
                        return true
                    }
                    override fun flush() { frames = 0L }
                    override fun stop() = Unit
                    override fun release() = Unit
                    override fun setVolume(volume: Float) = Unit
                    override fun isOffloadedPlayback() = false
                    override fun getAudioSessionId() = config.audioSessionId
                    override fun getSampleRate() = config.sampleRate
                    override fun getBufferSizeInFrames() = (config.bufferSize / 8).toLong()
                    override fun getPositionUs() = frames * 1_000_000L / config.sampleRate
                    override fun getPlaybackParameters() = androidx.media3.common.PlaybackParameters.DEFAULT
                    override fun isStalled() = false
                    override fun addListener(listener: androidx.media3.exoplayer.audio.AudioOutput.Listener) = Unit
                    override fun removeListener(listener: androidx.media3.exoplayer.audio.AudioOutput.Listener) = Unit
                    override fun setPlaybackParameters(playbackParams: androidx.media3.common.PlaybackParameters) = Unit
                    override fun setOffloadDelayPadding(delayInFrames: Int, paddingInFrames: Int) = Unit
                    override fun setOffloadEndOfStream() = Unit
                    override fun attachAuxEffect(effectId: Int) = Unit
                    override fun setAuxEffectSendLevel(level: Float) = Unit
                    override fun setPreferredDevice(preferredDevice: android.media.AudioDeviceInfo?) = Unit
                }
            }
            override fun addListener(listener: androidx.media3.exoplayer.audio.AudioOutputProvider.Listener) = Unit
            override fun removeListener(listener: androidx.media3.exoplayer.audio.AudioOutputProvider.Listener) = Unit
            override fun release() = Unit
        }

        val sink = androidx.media3.exoplayer.audio.DefaultAudioSink.Builder(android.content.ContextWrapper(null))
            .setEnableFloatOutput(false)
            .setAudioProcessorChain(
                CrossfadeProcessorChain(
                    CrossfadeAudioProcessor(settings, streams),
                    EqualizerAudioProcessor(meter = meter, outputEncoding = C.ENCODING_PCM_FLOAT) { eqSettings },
                ),
            )
            .setAudioOutputProvider(provider)
            .build()

        val format = Format.Builder()
            .setSampleMimeType(MimeTypes.AUDIO_RAW)
            .setPcmEncoding(C.ENCODING_PCM_16BIT)
            .setSampleRate(48000)
            .setChannelCount(2)
            .build()
        sink.configure(format, 0, null)
        sink.play()
        // Feed 1-LSB stereo samples (1 and -1): in 16-bit output -24 dB would crush 1 LSB to 0,
        // whereas 32-bit float output preserves the exact attenuated sample.
        val frames = 2000
        val pcm = ByteBuffer.allocateDirect(frames * 4).order(ByteOrder.LITTLE_ENDIAN)
        repeat(frames) { pcm.putShort(1); pcm.putShort(-1) }
        pcm.flip()
        assertTrue(sink.handleBuffer(pcm, 0L, 1))
        sink.playToEndOfStream()

        assertEquals(C.ENCODING_PCM_FLOAT, observedEncoding)
        assertEquals(frames * 2, captured.size)
        val expected = ((1.0 / 32768.0) * Math.pow(10.0, -24.0 / 20.0)).toFloat()
        // DefaultAudioSink's maybeRampUpVolume fades the first 20 ms (960 frames at 48 kHz) from 0;
        // every steady-state frame after that preserves full 1-LSB precision in float32.
        val rampFrames = 48000 * 20 / 1000
        for (i in rampFrames until frames) {
            assertTrue(abs(captured[2 * i] - expected) < 1e-9f, "Left sample $i: got=${captured[2 * i]}, expected=$expected")
            assertTrue(abs(captured[2 * i + 1] + expected) < 1e-9f, "Right sample $i: got=${captured[2 * i + 1]}, expected=${-expected}")
        }

        // Also verify direct float streaming seam continuation (unclipped across all frames, and limited across cut).
        for (amplitude in listOf(8000, 16384)) {
            val whole = EqualizerAudioProcessor(outputEncoding = C.ENCODING_PCM_FLOAT) { bassCurve.copy(preamp = -1200) }
                .also { it.configure(AudioProcessor.AudioFormat(48000, 2, C.ENCODING_PCM_16BIT)) }
            val split = EqualizerAudioProcessor(outputEncoding = C.ENCODING_PCM_FLOAT) { bassCurve.copy(preamp = -1200) }
                .also { it.configure(AudioProcessor.AudioFormat(48000, 2, C.ENCODING_PCM_16BIT)) }
            val signal = tone(4000, 2, amplitude = amplitude)
            whole.flush(StreamMetadata.DEFAULT)
            whole.queueInput(buffer(signal))
            val wholeOut = readFloats(whole.output).let { whole.queueEndOfStream(); it + readFloats(whole.output) }
            split.flush(StreamMetadata.DEFAULT)
            split.queueInput(buffer(signal.take(2100 * 2)))
            val firstPart = readFloats(split.output).let { split.queueEndOfStream(); it + readFloats(split.output) }
            split.flush(StreamMetadata.DEFAULT)
            split.queueInput(buffer(signal.drop(2100 * 2)))
            val secondPart = readFloats(split.output).let { split.queueEndOfStream(); it + readFloats(split.output) }
            val combined = firstPart + secondPart
            if (amplitude == 8000) {
                assertEquals(wholeOut, combined)
            } else {
                // At amplitude 16384 (+8 dB 60 Hz exceeds -0.5 dBFS BEFORE the -12 dB output level), only the drained
                // 5 ms lookahead differs because stream 1 ended before stream 2 arrived; stream 2 continues bit-exactly.
                assertEquals(wholeOut.take((2100 - lookahead) * 2), combined.take((2100 - lookahead) * 2))
                assertEquals(wholeOut.drop(2100 * 2), combined.drop(2100 * 2))
            }
        }
    }
}
