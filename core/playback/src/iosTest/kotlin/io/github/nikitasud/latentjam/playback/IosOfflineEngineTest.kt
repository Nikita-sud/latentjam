/* Copyright (c) 2026 LatentJam Project. SPDX-License-Identifier: Apache-2.0 */
@file:OptIn(kotlinx.cinterop.ExperimentalForeignApi::class)
package io.github.nikitasud.latentjam.playback

import platform.AVFAudio.AVAudioFormat
import platform.Foundation.NSDate
import platform.Foundation.NSRunLoop
import platform.Foundation.NSURL
import platform.Foundation.NSUserDefaults
import platform.Foundation.dateWithTimeIntervalSinceNow
import platform.Foundation.runUntilDate
import kotlinx.coroutines.flow.first
import kotlinx.coroutines.runBlocking
import kotlin.math.abs
import kotlin.math.pow
import kotlin.math.roundToInt
import kotlin.test.Test
import kotlin.test.assertEquals
import kotlin.test.assertFalse
import kotlin.test.assertNotNull
import kotlin.test.assertNull
import kotlin.test.assertTrue

/**
 * The app's own [IosAudioEngine], its whole graph (two decks, submixer, equalizer unit, main mixer), rendered offline:
 * no sound, no device, the framework's real nodes. Files hold the integer k in frame k, so what comes out says which
 * frame of which file it is. The equalizer unit delays everything by [DELAY] frames and, after a cue in the middle of a
 * file, fades the first few milliseconds in; tests look past both.
 */
internal class IosOfflineEngineTest {
    private val rate = 44100
    private val n = 22050

    private fun engine(block: (IosAudioEngine) -> Unit) {
        NSUserDefaults.standardUserDefaults.setBool(false, "ios_equalizer_enabled")
        val engine = IosAudioEngine(AVAudioFormat(standardFormatWithSampleRate = rate.toDouble(), channels = 2u))
        try { block(engine) } finally { engine.stop() }
    }

    /** Stereo, so that no mixer scales it (IosPlayerNodeFactsTest): frame k holds k - n. */
    private fun first(): NSURL = IosTestWaves.stereo(rate, n) { it - n }

    private fun IosAudioEngine.render(frames: Int): IntArray =
        renderOffline(frames).let { samples -> IntArray(frames) { (samples[it] * 32768f).roundToInt() } }

    /** Lets what the engine sent to the main queue (a segment's notice) run. */
    private fun pump() = NSRunLoop.mainRunLoop.runUntilDate(NSDate.dateWithTimeIntervalSinceNow(0.05))

    private fun assertCountsUp(values: IntArray, from: Int, firstValue: Int, count: Int, what: String) {
        for (i in 0 until count) assertEquals(firstValue + i, values[from + i], "$what, rendered frame ${from + i}")
    }

    private fun assertSilent(values: IntArray, from: Int, until: Int, what: String) {
        for (i in from until until) assertEquals(0, values[i], "$what, rendered frame $i")
    }

    @Test fun aFilePlaysSampleForSampleThroughTheWholeGraphAndReportsItsEndOnce() = engine { engine ->
        var ended = 0
        assertTrue(engine.load(first(), autoPlay = true) { ended++ })
        // Asked before anything was rendered: the cued place, and no exception from a render time that is not valid yet.
        assertEquals(0L, engine.positionMs())
        val values = engine.render(n + 2000)
        assertSilent(values, 0, DELAY, "the equalizer's delay")
        assertCountsUp(values, DELAY, -n, n, "the file")
        assertSilent(values, DELAY + n, values.size, "after the file")
        pump()
        assertEquals(1, ended)
        assertEquals(500L, engine.positionMs())
    }

    /**
     * Preparing an engine may activate the audio session, which stops another app's music, so neither the launch nor
     * a track cued paused does it. The equalizer unit names a sample rate only while its render resources are there.
     */
    @Test fun nothingIsPreparedUntilThePlayAndThePausedCueThenPlaysSampleForSample() = engine { engine ->
        fun unitRate(): Int? = runBlocking { engine.processing.first().sampleRateHz }
        assertNull(unitRate(), "an engine that was only built")
        assertTrue(engine.load(first(), autoPlay = false) {})
        assertNull(unitRate(), "a track cued paused")
        assertTrue(engine.play())
        assertNotNull(unitRate(), "a track that plays")
        val values = engine.render(n + 2000)
        assertSilent(values, 0, DELAY, "the equalizer's delay")
        assertCountsUp(values, DELAY, -n, n, "the file")
        assertSilent(values, DELAY + n, values.size, "after the file")
    }

    @Test fun theOutputLevelLowersEverySampleWithTheEqualizerOff() {
        val defaults = NSUserDefaults.standardUserDefaults
        val saved = defaults.objectForKey(PREAMP_ROUTES)
        defaults.removeObjectForKey(PREAMP_ROUTES)
        try {
            engine { engine ->
                engine.refreshOutputRoute(IosAudioEngine.DetectedRoute(EqualizerOutputKind.USB, "Test DAC"))
                runBlocking { engine.setPreamp(-1800) }
                assertEquals(-1800, engine.state.value.preampMillibels)
                assertFalse(engine.state.value.enabled, "the equalizer is off")
                assertTrue(engine.load(first(), autoPlay = true) {})
                val samples = engine.renderOffline(n)
                val gain = 10.0.pow(-18.0 / 20.0)
                // Past the unit's delay and any ramp: every sample is the file's, 18 dB down.
                for (i in DELAY + 2000 until n) {
                    val expected = (i - DELAY - n) / 32768.0 * gain
                    assertTrue(abs(samples[i] - expected) < 2e-6, "frame $i: ${samples[i]} vs $expected")
                }
            }
        } finally {
            if (saved == null) defaults.removeObjectForKey(PREAMP_ROUTES) else defaults.setObject(saved, PREAMP_ROUTES)
        }
    }

    @Test fun aQuieterOutputChosenWhilePausedHoldsFromTheFirstFrameAfterResume() {
        val defaults = NSUserDefaults.standardUserDefaults
        val saved = defaults.objectForKey(PREAMP_ROUTES)
        defaults.removeObjectForKey(PREAMP_ROUTES)
        try {
            engine { engine ->
                val dac = IosAudioEngine.DetectedRoute(EqualizerOutputKind.USB, "Test DAC")
                val speaker = IosAudioEngine.DetectedRoute(EqualizerOutputKind.SPEAKER, null)
                var route = dac
                engine.routeSource = { route }
                engine.refreshOutputRoute()
                runBlocking { engine.setPreamp(-1800) }
                route = speaker
                engine.refreshOutputRoute()
                assertTrue(engine.load(first(), autoPlay = true) {})
                val before = engine.renderOffline(4410)
                engine.pause()
                route = dac
                engine.refreshOutputRoute()
                assertTrue(engine.play())
                val after = engine.renderOffline(4410)
                for (i in DELAY until before.size) {
                    assertTrue(abs(before[i] - (i - DELAY - n) / 32768.0) < 2e-6, "speaker frame $i")
                }
                // Frames the limiter held over the pause included: none reaches the DAC at the speaker's level.
                val gain = 10.0.pow(-18.0 / 20.0)
                for (j in after.indices) {
                    val expected = (before.size + j - DELAY - n) / 32768.0 * gain
                    assertTrue(abs(after[j] - expected) < 2e-6, "frame $j after resume: ${after[j]} vs $expected")
                }
            }
        } finally {
            if (saved == null) defaults.removeObjectForKey(PREAMP_ROUTES) else defaults.setObject(saved, PREAMP_ROUTES)
        }
    }

    @Test fun anOutputThatChangedWithoutAnyNoticeGetsItsLevelBeforeTheFirstFrameOfAStart() {
        val defaults = NSUserDefaults.standardUserDefaults
        val saved = defaults.objectForKey(PREAMP_ROUTES)
        defaults.removeObjectForKey(PREAMP_ROUTES)
        try {
            engine { engine ->
                val dac = IosAudioEngine.DetectedRoute(EqualizerOutputKind.USB, "Test DAC")
                val speaker = IosAudioEngine.DetectedRoute(EqualizerOutputKind.SPEAKER, null)
                var route = dac
                engine.routeSource = { route }
                engine.refreshOutputRoute()
                runBlocking { engine.setPreamp(-1800) }
                route = speaker
                engine.refreshOutputRoute()
                assertTrue(engine.load(first(), autoPlay = true) {})
                val before = engine.renderOffline(4410)
                engine.pause()
                // The DAC joins while paused, and neither the notice nor a refresh reaches the engine before Play.
                route = dac
                assertTrue(engine.play())
                val after = engine.renderOffline(4410)
                val gain = 10.0.pow(-18.0 / 20.0)
                for (j in after.indices) {
                    val expected = (before.size + j - DELAY - n) / 32768.0 * gain
                    assertTrue(abs(after[j] - expected) < 2e-6, "frame $j after the start: ${after[j]} vs $expected")
                }
                assertEquals(0, engine.state.value.preampMillibels, "main-thread state is the refresh's job")
                engine.refreshOutputRoute()
                assertEquals(-1800, engine.state.value.preampMillibels)

                // A backup restored with a lower level for the output in use lowers it at once; a higher one does not raise it.
                runBlocking { engine.restoreOutputLevels(EqualizerPreampRoutes.encodePortable(mapOf("usb:test dac" to -2400))) }
                assertEquals(-2400, engine.state.value.preampMillibels)
                runBlocking { engine.restoreOutputLevels(EqualizerPreampRoutes.encodePortable(mapOf("usb:test dac" to -300))) }
                assertEquals(-2400, engine.state.value.preampMillibels)
                assertEquals(
                    mapOf("usb:test dac" to -2400),
                    EqualizerPreampRoutes.decodePortable(engine.exportOutputLevels()).filterKeys { it.startsWith("usb:") },
                )
            }
        } finally {
            if (saved == null) defaults.removeObjectForKey(PREAMP_ROUTES) else defaults.setObject(saved, PREAMP_ROUTES)
        }
    }

    @Test fun aQuieterOutputTakesItsLevelFromTheNoticeBeforeTheMainQueueRefresh() {
        val defaults = NSUserDefaults.standardUserDefaults
        val saved = defaults.objectForKey(PREAMP_ROUTES)
        defaults.removeObjectForKey(PREAMP_ROUTES)
        try {
            engine { engine ->
                val dac = IosAudioEngine.DetectedRoute(EqualizerOutputKind.USB, "Test DAC")
                val speaker = IosAudioEngine.DetectedRoute(EqualizerOutputKind.SPEAKER, null)
                var route = dac
                engine.routeSource = { route }
                engine.refreshOutputRoute()
                runBlocking { engine.setPreamp(-1800) }
                route = speaker
                engine.refreshOutputRoute()
                assertTrue(engine.load(first(), autoPlay = true) {})
                val before = engine.renderOffline(4410)
                route = dac
                // Only the posting-thread path: the main-queue refresh has not run yet.
                engine.applyQuieterRouteNow()
                val after = engine.renderOffline(4410)
                assertEquals(0, engine.state.value.preampMillibels, "main-thread state is the refresh's job")
                val gain = 10.0.pow(-18.0 / 20.0)
                for (j in after.indices) {
                    val expected = (before.size + j - DELAY - n) / 32768.0 * gain
                    assertTrue(abs(after[j] - expected) < 2e-6, "frame $j: ${after[j]} vs $expected")
                }
                // A track load on the main thread before the refresh must not put the speaker's 0 dB back.
                assertTrue(engine.load(first(), autoPlay = true) {})
                val reloaded = engine.renderOffline(4410)
                for (j in DELAY until reloaded.size) {
                    val expected = (j - DELAY - n) / 32768.0 * gain
                    assertTrue(abs(reloaded[j] - expected) < 2e-6, "reloaded frame $j: ${reloaded[j]} vs $expected")
                }
                engine.refreshOutputRoute()
                assertEquals(-1800, engine.state.value.preampMillibels)
            }
        } finally {
            if (saved == null) defaults.removeObjectForKey(PREAMP_ROUTES) else defaults.setObject(saved, PREAMP_ROUTES)
        }
    }

    @Test fun aRaiseMadeWhilePausedRisesInTheNextTrack() {
        val defaults = NSUserDefaults.standardUserDefaults
        val saved = defaults.objectForKey(PREAMP_ROUTES)
        defaults.removeObjectForKey(PREAMP_ROUTES)
        try {
            engine { engine ->
                runBlocking { engine.setPreamp(-2400) }
                assertTrue(engine.load(long(), autoPlay = true) {})
                engine.renderOffline(4410)
                engine.pause()
                // Paused: a stray tap toward 0 dB, then Next. Nothing rendered since, so no rise was under way yet.
                runBlocking { engine.setPreamp(-600) }
                assertTrue(engine.load(long(), autoPlay = true) {})
                val next = engine.renderOffline(4410)
                val j = next.size - 1
                val atTarget = (j - DELAY - LONG / 2) / 32768.0 * 10.0.pow(-6.0 / 20.0)
                assertTrue(abs(next[j]) < abs(atTarget) * 0.5, "still well below the target: ${next[j]} vs $atTarget")
                assertTrue(abs(next[j]) > abs(atTarget) * 10.0.pow(-18.0 / 20.0), "and above where it was")

                // Also when seeking while paused (same core, no deallocateRenderResources) after a stray raise.
                runBlocking { engine.setPreamp(-2400) }
                engine.renderOffline(rate)
                engine.pause()
                runBlocking { engine.setPreamp(-600) }
                engine.seekTo(100L, resume = false)
                assertTrue(engine.play())
                val sought = engine.renderOffline(4410)
                val k = sought.size - 1
                val soughtTarget = (4410 + k - DELAY - LONG / 2) / 32768.0 * 10.0.pow(-6.0 / 20.0)
                assertTrue(abs(sought[k]) < abs(soughtTarget) * 0.5, "seek while paused still rises gently: ${sought[k]} vs $soughtTarget")

                // And when raised while completely stopped (after stop() or before any core ever existed).
                runBlocking { engine.setPreamp(-2400) }
                engine.stop()
                runBlocking { engine.setPreamp(-600) }
                assertTrue(engine.load(long(), autoPlay = true) {})
                val fromStopped = engine.renderOffline(4410)
                assertTrue(abs(fromStopped[j]) < abs(atTarget) * 0.5, "stopped raise still rises gently: ${fromStopped[j]} vs $atTarget")
            }
            engine { cold ->
                runBlocking { cold.setPreamp(-2400) }
                runBlocking { cold.setPreamp(-600) }
                assertTrue(cold.load(long(), autoPlay = true) {})
                val fromCold = cold.renderOffline(4410)
                val j = fromCold.size - 1
                val atTarget = (j - DELAY - LONG / 2) / 32768.0 * 10.0.pow(-6.0 / 20.0)
                assertTrue(abs(fromCold[j]) < abs(atTarget) * 0.5, "pre-load raise still rises gently: ${fromCold[j]} vs $atTarget")
            }
        } finally {
            if (saved == null) defaults.removeObjectForKey(PREAMP_ROUTES) else defaults.setObject(saved, PREAMP_ROUTES)
        }
    }

    @Test fun aLouderOutputChosenWhilePausedStartsTheNextTrackAtItsOwnLevel() {
        val defaults = NSUserDefaults.standardUserDefaults
        val saved = defaults.objectForKey(PREAMP_ROUTES)
        defaults.removeObjectForKey(PREAMP_ROUTES)
        try {
            engine { engine ->
                val dac = IosAudioEngine.DetectedRoute(EqualizerOutputKind.USB, "Test DAC")
                val speaker = IosAudioEngine.DetectedRoute(EqualizerOutputKind.SPEAKER, null)
                var route = dac
                engine.routeSource = { route }
                engine.refreshOutputRoute()
                runBlocking { engine.setPreamp(-2400) }
                assertTrue(engine.load(long(), autoPlay = true) {})
                engine.renderOffline(4410)
                engine.pause()
                route = speaker
                engine.refreshOutputRoute()
                assertTrue(engine.load(first(), autoPlay = true) {})
                val next = engine.renderOffline(4410)
                for (j in DELAY until next.size) {
                    val expected = (j - DELAY - n) / 32768.0
                    assertTrue(abs(next[j] - expected) < 2e-6, "frame $j on the speaker: ${next[j]} vs $expected")
                }
            }
        } finally {
            if (saved == null) defaults.removeObjectForKey(PREAMP_ROUTES) else defaults.setObject(saved, PREAMP_ROUTES)
        }
    }

    @Test fun aRiseUnderWayCarriesOnIntoTheNextTrack() {
        val defaults = NSUserDefaults.standardUserDefaults
        val saved = defaults.objectForKey(PREAMP_ROUTES)
        defaults.removeObjectForKey(PREAMP_ROUTES)
        try {
            engine { engine ->
                runBlocking { engine.setPreamp(-2400) }
                assertTrue(engine.load(long(), autoPlay = true) {})
                engine.renderOffline(4410)
                runBlocking { engine.setPreamp(-600) }
                engine.renderOffline(4410)
                // Next inside the second of the rise: a new track, a new core, the same gentle climb.
                assertTrue(engine.load(long(), autoPlay = true) {})
                val next = engine.renderOffline(4410)
                val j = next.size - 1
                val atTarget = (j - DELAY - LONG / 2) / 32768.0 * 10.0.pow(-6.0 / 20.0)
                assertTrue(abs(next[j]) < abs(atTarget) * 0.5, "still well below the target: ${next[j]} vs $atTarget")
                assertTrue(abs(next[j]) > abs(atTarget) * 10.0.pow(-24.0 / 20.0 + 6.0 / 20.0), "and above where it started")
            }
        } finally {
            if (saved == null) defaults.removeObjectForKey(PREAMP_ROUTES) else defaults.setObject(saved, PREAMP_ROUTES)
        }
    }

    @Test fun aSteadyAttenuatedRouteDoesNotMuffleTheFirstSecondOfALouderSpeakerTrack() {
        val defaults = NSUserDefaults.standardUserDefaults
        val saved = defaults.objectForKey(PREAMP_ROUTES)
        defaults.removeObjectForKey(PREAMP_ROUTES)
        try {
            engine { engine ->
                val dac = IosAudioEngine.DetectedRoute(EqualizerOutputKind.USB, "Test DAC")
                val speaker = IosAudioEngine.DetectedRoute(EqualizerOutputKind.SPEAKER, null)
                var route = dac
                engine.routeSource = { route }
                engine.refreshOutputRoute()
                runBlocking { engine.setPreamp(-2400) }
                assertTrue(engine.load(long(), autoPlay = true) {})
                engine.renderOffline(4410)
                engine.pause()
                // Unplug DAC -> Speaker (0 dB), then start a track: full level from the first frame past delay.
                route = speaker
                engine.refreshOutputRoute()
                assertTrue(engine.load(first(), autoPlay = true) {})
                val speakerSamples = engine.renderOffline(2000)
                for (j in DELAY until speakerSamples.size) {
                    val expected = (j - DELAY - n) / 32768.0
                    assertTrue(abs(speakerSamples[j] - expected) < 2e-6, "speaker frame $j: ${speakerSamples[j]} vs $expected")
                }
            }
        } finally {
            if (saved == null) defaults.removeObjectForKey(PREAMP_ROUTES) else defaults.setObject(saved, PREAMP_ROUTES)
        }
    }

    @Test fun aNewTrackOnAQuieterOutputStartsAtItsLevelWhateverTheOldCoreHadReached() {
        val defaults = NSUserDefaults.standardUserDefaults
        val saved = defaults.objectForKey(PREAMP_ROUTES)
        defaults.removeObjectForKey(PREAMP_ROUTES)
        try {
            engine { engine ->
                val dac = IosAudioEngine.DetectedRoute(EqualizerOutputKind.USB, "Test DAC")
                val speaker = IosAudioEngine.DetectedRoute(EqualizerOutputKind.SPEAKER, null)
                var route = dac
                engine.routeSource = { route }
                engine.refreshOutputRoute()
                runBlocking { engine.setPreamp(-1800) }
                route = speaker
                engine.refreshOutputRoute()
                assertTrue(engine.load(long(), autoPlay = true) {})
                engine.renderOffline(4410)
                engine.pause()
                // Unplugged speaker → DAC while paused; the next track builds a new core from the old one's 0 dB.
                route = dac
                engine.refreshOutputRoute()
                assertTrue(engine.load(first(), autoPlay = true) {})
                val next = engine.renderOffline(4410)
                val gain = 10.0.pow(-18.0 / 20.0)
                for (j in DELAY until next.size) {
                    val expected = (j - DELAY - n) / 32768.0 * gain
                    assertTrue(abs(next[j] - expected) < 2e-6, "frame $j on the DAC: ${next[j]} vs $expected")
                }
            }
        } finally {
            if (saved == null) defaults.removeObjectForKey(PREAMP_ROUTES) else defaults.setObject(saved, PREAMP_ROUTES)
        }
    }

    @Test fun aRefreshThatReadsAnOlderRouteStillGivesTheQuieterDeviceInUseItsLevel() {
        val defaults = NSUserDefaults.standardUserDefaults
        val saved = defaults.objectForKey(PREAMP_ROUTES)
        defaults.removeObjectForKey(PREAMP_ROUTES)
        try {
            engine { engine ->
                val buds = IosAudioEngine.DetectedRoute(EqualizerOutputKind.BLUETOOTH, "Buds")
                val dac = IosAudioEngine.DetectedRoute(EqualizerOutputKind.USB, "Test DAC")
                val speaker = IosAudioEngine.DetectedRoute(EqualizerOutputKind.SPEAKER, null)
                var reads = mutableListOf(buds)
                var route = buds
                engine.routeSource = { reads.removeFirstOrNull() ?: route }
                engine.refreshOutputRoute()
                runBlocking { engine.setPreamp(-1000) }
                route = dac
                engine.refreshOutputRoute()
                runBlocking { engine.setPreamp(-1800) }
                route = speaker
                engine.refreshOutputRoute()
                assertTrue(engine.load(long(), autoPlay = true) {})
                engine.renderOffline(4410)
                // speaker → buds → DAC: this refresh still reads the buds, the DAC is already playing.
                reads = mutableListOf(buds)
                route = dac
                engine.refreshOutputRoute()
                val after = engine.renderOffline(4410)
                val gain = 10.0.pow(-18.0 / 20.0)
                for (j in after.indices) {
                    val expected = (4410 + j - DELAY - LONG / 2) / 32768.0 * gain
                    assertTrue(abs(after[j] - expected) < 2e-6, "frame $j on the DAC: ${after[j]} vs $expected")
                }
                engine.refreshOutputRoute()
                assertEquals(-1800, engine.state.value.preampMillibels, "the DAC's own refresh leaves its level, no floor")
            }
        } finally {
            if (saved == null) defaults.removeObjectForKey(PREAMP_ROUTES) else defaults.setObject(saved, PREAMP_ROUTES)
        }
    }

    @Test fun aDeviceMetOnlyInPassingLeavesNoFloorBehind() {
        val defaults = NSUserDefaults.standardUserDefaults
        val saved = defaults.objectForKey(PREAMP_ROUTES)
        defaults.removeObjectForKey(PREAMP_ROUTES)
        try {
            engine { engine ->
                val dac = IosAudioEngine.DetectedRoute(EqualizerOutputKind.USB, "Test DAC")
                val speaker = IosAudioEngine.DetectedRoute(EqualizerOutputKind.SPEAKER, null)
                var route = dac
                engine.routeSource = { route }
                engine.refreshOutputRoute()
                runBlocking { engine.setPreamp(-1800) }
                route = speaker
                engine.refreshOutputRoute()
                assertTrue(engine.load(long(), autoPlay = true) {})
                engine.renderOffline(2000)
                route = dac
                engine.applyQuieterRouteNow()
                route = speaker
                // The main-queue refresh sees the speaker it already had: the passing DAC's floor must not stay.
                engine.refreshOutputRoute()
                assertEquals(0, engine.state.value.preampMillibels)
                val later = engine.renderOffline(rate + 4410)
                val j = later.size - 1
                val expected = (2000 + j - DELAY - LONG / 2) / 32768.0
                assertTrue(abs(later[j] - expected) < 2e-6, "back at full level after the rise: ${later[j]} vs $expected")
            }
        } finally {
            if (saved == null) defaults.removeObjectForKey(PREAMP_ROUTES) else defaults.setObject(saved, PREAMP_ROUTES)
        }
    }

    @Test fun anOverlapsPositionAskedBeforeItsFirstRenderDoesNotRaise() = engine { engine ->
        assertTrue(engine.load(first(), autoPlay = true) {})
        engine.render(1000)
        assertEquals(500L, engine.prepareOverlap(IosTestWaves.stereo(rate, n) { it }))
        assertTrue(engine.startOverlap())
        assertEquals(0L, engine.standbyPositionMs())
        engine.render(4410)
        assertEquals(100L, engine.standbyPositionMs())
    }

    /** Longer than the second within which a stop counts as the end ([segmentEnd]): frame k holds k - LONG / 2. */
    private fun long(): NSURL = IosTestWaves.stereo(rate, LONG) { it - LONG / 2 }

    /** Plays 5,000 frames of [long] and has the system stop the engine under them. */
    private fun stoppedBySystem(engine: IosAudioEngine, onEnded: () -> Unit) {
        assertTrue(engine.load(long(), autoPlay = true, onEnded = onEnded))
        engine.render(5_000)
        assertEquals(113L, engine.positionMs())
        engine.stopEngineAsTheSystemDoes()
        assertFalse(engine.running)
        assertTrue(engine.playing, "the node goes on saying it plays")
        assertEquals(113L, engine.positionMs(), "the place it last sounded at, not the start of the track")
    }

    /** After a cue at frame 5,000: the delay, a short fade-in, then every frame from there to the file's end. */
    private fun assertGoesOnFromFrameFiveThousand(values: IntArray, what: String) {
        val settled = DELAY + 500
        assertCountsUp(values, settled, 5_000 + 500 - LONG / 2, LONG - 5_000 - 500, what)
    }

    @Test fun afterTheSystemStoppedTheEngineAPauseAndAPlaySoundAgainFromWhereItWas() = engine { engine ->
        var ended = 0
        stoppedBySystem(engine) { ended++ }
        // The interruption's way: the app pauses, later plays. No notice from the emptied node has been heard here
        // (on a device its notice may never come): the stopped engine under a playing node is evidence enough.
        engine.pause()
        assertEquals(113L, engine.positionMs())
        assertTrue(engine.play())
        assertGoesOnFromFrameFiveThousand(engine.render(LONG), "after pause and play")
        pump()
        assertEquals(1, ended, "the track's real end, once")
    }

    @Test fun theNoticeOfANodeTheSystemEmptiedIsNotTheEndOfTheTrack() = engine { engine ->
        var ended = 0
        stoppedBySystem(engine) { ended++ }
        // The emptied node reports its segment finished (it does, offline): mid-track that is no end.
        pump()
        assertEquals(0, ended)
        assertEquals(113L, engine.positionMs())
        assertTrue(engine.play())
        assertGoesOnFromFrameFiveThousand(engine.render(LONG), "after the notice and a play")
        pump()
        assertEquals(1, ended)
    }

    @Test fun theRecoveryCuesTheTrackAgainWhereItStoodAndItPlaysOn() = engine { engine ->
        var ended = 0
        stoppedBySystem(engine) { ended++ }
        assertTrue(engine.recueAfterSystemStop())
        assertFalse(engine.playing)
        assertEquals(113L, engine.positionMs())
        pump()
        assertEquals(0, ended, "the old segment's notice is a replaced one")
        assertTrue(engine.play())
        assertGoesOnFromFrameFiveThousand(engine.render(LONG), "after the recovery")
        pump()
        assertEquals(1, ended)
    }

    /** The refusal the controller must not hold against the file: the engine is not running, and says so. */
    @Test fun theNextTrackRefusedWhileTheSystemHasTheEngineStoppedJoinsAfterTheRecovery() {
        engine { engine ->
            stoppedBySystem(engine) {}
            assertNull(engine.prepareOverlap(second()))
            assertFalse(engine.running)
            assertTrue(engine.recueAfterSystemStop())
            assertNull(engine.prepareOverlap(second()), "cued again and not started yet")
            assertFalse(engine.running)
            assertTrue(engine.play())
            assertTrue(engine.running)
            assertEquals(500L, engine.prepareOverlap(second()))
            assertTrue(engine.startOverlap())
        }
        engine { engine ->
            stoppedBySystem(engine) {}
            assertFalse(engine.chainNext(second(), {}, {}))
            assertFalse(engine.running)
            assertTrue(engine.recueAfterSystemStop())
            assertTrue(engine.play())
            assertTrue(engine.chainNext(second(), {}, {}))
        }
    }

    @Test fun aSystemStopWithinTheLastSecondCountsAsTheEndAndAPlayOfTheLastFrameReportsItAgain() = engine { engine ->
        var ended = 0
        assertTrue(engine.load(first(), autoPlay = true) { ended++ })
        engine.render(n - 4410)
        assertEquals(400L, engine.positionMs())
        engine.stopEngineAsTheSystemDoes()
        pump()
        // A tenth of a second before the end: taken for the end, as it always was.
        assertEquals(1, ended)
        assertEquals(500L, engine.positionMs())
        // What a remembered end does on the next Play: the last frame once more, and its end is reported again.
        engine.seekTo(500L, resume = false)
        assertTrue(engine.play())
        engine.render(2048)
        pump()
        assertEquals(2, ended)
    }

    // ------------------------------------------------------------------ a seam without a gap

    /** Continues [first]: frame k holds k, so the two played one after the other count up by one throughout. */
    private fun second(): NSURL = IosTestWaves.stereo(rate, n) { it }

    private class Seam { var seams = 0; var firstEnded = 0; var secondEnded = 0 }

    /** Plays [first] to 0.2 s before its end and queues [second] behind it. */
    private fun chained(engine: IosAudioEngine, seam: Seam): IntArray {
        assertTrue(engine.load(first(), autoPlay = true) { seam.firstEnded++ })
        val head = engine.render(n - LEAD)
        assertEquals(300L, engine.positionMs())
        assertTrue(engine.chainNext(second(), onSeam = { seam.seams++ }, onEnded = { seam.secondEnded++ }))
        assertTrue(engine.hasChained)
        return head
    }

    @Test fun aTrackQueuedBehindTheCurrentOnePlaysOnWithoutAGapAndBecomesTheCurrentTrackAtTheSeam() = engine { engine ->
        val seam = Seam()
        val head = chained(engine, seam)
        // Up to a tenth of a second before the seam: still the first track.
        val beforeSeam = engine.render(LEAD - 4410)
        assertEquals(400L, engine.positionMs())
        assertEquals(500L, engine.durationMs())
        assertTrue(engine.hasChained)
        // Across the seam and a tenth of a second into the second track. The clock says where it is before any
        // notice has been heard: the position starts again at the seam.
        val acrossSeam = engine.render(2 * 4410)
        assertEquals(100L, engine.positionMs())
        assertFalse(engine.hasChained)
        val rest = engine.render(n - 4410 + 2000)
        pump()
        val values = head + beforeSeam + acrossSeam + rest
        assertSilent(values, 0, DELAY, "the equalizer's delay")
        // Every frame of both files once and in order: nothing inserted, dropped or repeated at the seam.
        assertCountsUp(values, DELAY, -n, 2 * n, "through the seam")
        assertSilent(values, DELAY + 2 * n, values.size, "after the second file")
        assertEquals(1, seam.seams, "the seam is reported once")
        assertEquals(0, seam.firstEnded, "the first track's end is the seam, not an end of playback")
        assertEquals(1, seam.secondEnded, "the second track ends as any track does")
        assertEquals(500L, engine.positionMs())
    }

    @Test fun theSeamIsTakenFromTheFirstSegmentsNoticeToo() = engine { engine ->
        val seam = Seam()
        chained(engine, seam)
        engine.render(LEAD + 4410)
        // Nobody has asked for the position: the first segment's notice alone makes the queued track current.
        pump()
        assertEquals(1, seam.seams)
        assertFalse(engine.hasChained)
        assertEquals(100L, engine.positionMs())
        assertEquals(0, seam.firstEnded)
        engine.render(n)
        pump()
        assertEquals(1, seam.seams)
        assertEquals(1, seam.secondEnded)
    }

    @Test fun aQueuedTrackTakenBackNeverSoundsAndTheCurrentOneEndsThePlainWay() = engine { engine ->
        val seam = Seam()
        chained(engine, seam)
        engine.render(4410)
        // The queue changed, repeat-one was switched on, the sleep timer holds: the join is taken back.
        engine.dropChained()
        assertFalse(engine.hasChained)
        assertTrue(engine.playing)
        assertEquals(400L, engine.positionMs())
        val values = engine.render(LEAD + 4000)
        pump()
        // After the cue (delay and fade-in): the first file from where it was to its end, then nothing of the second.
        val from = n - LEAD + 4410
        assertCountsUp(values, DELAY + 500, from + 500 - n, n - from - 500, "the first file's remainder")
        assertSilent(values, DELAY + (n - from), values.size, "the second file must not sound")
        assertEquals(0, seam.seams)
        assertEquals(1, seam.firstEnded)
        assertEquals(0, seam.secondEnded)
    }

    @Test fun aSeekOrAStopOfTheEngineDropsWhatWasQueued() = engine { engine ->
        val seam = Seam()
        chained(engine, seam)
        engine.seekTo(100L)
        assertFalse(engine.hasChained)
        val values = engine.render(n)
        pump()
        assertCountsUp(values, DELAY + 500, 4410 + 500 - n, n - 4410 - 500, "from the seek to the first file's end")
        assertSilent(values, DELAY + n - 4410, values.size, "nothing queued is left")
        assertEquals(0, seam.seams)
        assertEquals(1, seam.firstEnded)
    }

    @Test fun aSystemStopMidTrackDropsWhatWasQueuedAndIsNoSeamAndNoEnd() = engine { engine ->
        // Files longer than the second within which a stop counts as the end.
        val seam = Seam()
        assertTrue(engine.load(long(), autoPlay = true) { seam.firstEnded++ })
        engine.render(5_000)
        assertEquals(113L, engine.positionMs())
        assertTrue(engine.chainNext(long(), onSeam = { seam.seams++ }, onEnded = { seam.secondEnded++ }))
        engine.stopEngineAsTheSystemDoes()
        // Both segments report themselves finished: the first was emptied mid-track, the second never began.
        pump()
        assertFalse(engine.hasChained)
        assertEquals(0, seam.seams + seam.firstEnded + seam.secondEnded)
        assertEquals(113L, engine.positionMs())
        // Cued again, the first track plays on alone to its own end.
        assertTrue(engine.recueAfterSystemStop())
        assertTrue(engine.play())
        assertGoesOnFromFrameFiveThousand(engine.render(LONG), "after the stop")
        pump()
        assertEquals(1, seam.firstEnded)
        assertEquals(0, seam.seams + seam.secondEnded)
    }

    @Test fun aPauseKeepsTheQueuedTrackAndTheSeamStaysWhole() = engine { engine ->
        val seam = Seam()
        val head = chained(engine, seam)
        val more = engine.render(4410)
        engine.pause()
        assertTrue(engine.hasChained)
        assertEquals(400L, engine.positionMs())
        assertTrue(engine.play())
        val rest = engine.render(LEAD - 4410 + n + 2000)
        pump()
        val values = head + more + rest
        assertCountsUp(values, DELAY, -n, 2 * n, "through a pause and the seam")
        assertEquals(1, seam.seams)
        assertEquals(1, seam.secondEnded)
    }

    @Test fun onlyAFileOfTheSameRateAndLayoutIsQueuedBehind() = engine { engine ->
        assertTrue(engine.load(first(), autoPlay = true) {})
        engine.render(1000)
        assertFalse(engine.chainNext(IosTestWaves.mono(rate, n) { it }, {}, {}), "another channel count")
        assertFalse(engine.chainNext(IosTestWaves.stereo(48_000, n) { it }, {}, {}), "another sample rate")
        assertFalse(engine.chainNext(NSURL.fileURLWithPath("/nowhere/at/all.wav"), {}, {}), "a file that is not there")
        assertFalse(engine.hasChained)
        assertTrue(engine.chainNext(second(), {}, {}))
        assertFalse(engine.chainNext(second(), {}, {}), "one at a time")
        // Paused, nothing is queued either: the join is made while the track sounds.
        engine.dropChained()
        engine.pause()
        assertFalse(engine.chainNext(second(), {}, {}))
    }

    private companion object {
        /** How long before the first file's end the tests queue the second: 0.2 s. */
        const val LEAD = 8820

        /** The equalizer unit's delay at 44.1 kHz: a two-hundredth of a second. */
        const val DELAY = 220
        const val PREAMP_ROUTES = "ios_equalizer_preamp_routes"

        /** 1.2 s at 44.1 kHz. */
        const val LONG = 52_920
    }
}
