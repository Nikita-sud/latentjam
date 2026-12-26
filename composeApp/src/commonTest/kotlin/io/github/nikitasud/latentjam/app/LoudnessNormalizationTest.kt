/*
 * Copyright (c) 2026 LatentJam Project
 * SPDX-License-Identifier: Apache-2.0
 */
package io.github.nikitasud.latentjam.app

import io.github.nikitasud.latentjam.library.AlbumSort
import io.github.nikitasud.latentjam.library.SongSort
import io.github.nikitasud.latentjam.playback.FadeEnd
import io.github.nikitasud.latentjam.playback.IntegratedLoudness
import kotlin.test.assertFalse
import kotlinx.coroutines.awaitCancellation
import io.github.nikitasud.latentjam.playback.NowPlaying
import io.github.nikitasud.latentjam.playback.PlaybackController
import io.github.nikitasud.latentjam.playback.RepeatMode
import io.github.nikitasud.latentjam.playback.ShuffleMode
import io.github.nikitasud.latentjam.playback.SoundSpan
import io.github.nikitasud.latentjam.smart.AudioCarryOver
import io.github.nikitasud.latentjam.smart.AudioCarryOverResult
import io.github.nikitasud.latentjam.smart.TrackDescriptor
import io.github.nikitasud.latentjam.smart.TrackId
import kotlin.math.abs
import kotlin.test.Test
import kotlin.test.assertEquals
import kotlin.test.assertTrue
import kotlinx.coroutines.CompletableDeferred
import kotlinx.coroutines.ExperimentalCoroutinesApi
import kotlinx.coroutines.flow.MutableStateFlow
import kotlinx.coroutines.test.runCurrent
import kotlinx.coroutines.test.runTest

internal class LoudnessNormalizationTest {

    @Test
    fun loudnessMapRoundTripsThroughItsPayloadIncludingHostileIds() {
        val original = mapOf(
            "42" to StoredTrackLoudness(IntegratedLoudness(-8.5f, -2f), "media-v1|42"),
            "path|with|pipes\nand lines 🎧" to StoredTrackLoudness(
                IntegratedLoudness(-17.25f, -3.75f),
                "identity|with|pipes\nand lines",
            ),
        )
        val decoded = decodeTrackLoudness(encodeTrackLoudness(original))
        assertEquals(original.keys, decoded.keys)
        original.forEach { (id, measurement) ->
            assertTrue(
                abs(decoded.getValue(id).measurement.lufs - measurement.measurement.lufs) < 0.011f,
                "$id: ${decoded[id]}",
            )
            assertEquals(measurement.measurement.truePeakDbtp, decoded.getValue(id).measurement.truePeakDbtp)
            assertEquals(measurement.audioIdentity, decoded.getValue(id).audioIdentity)
        }
    }

    @Test
    fun soundEdgesRoundTripAndRowsFromBeforeThemStayReadable() {
        val original = mapOf(
            "edges" to StoredTrackLoudness(IntegratedLoudness(-9f, -1.5f, SoundSpan(1_250, 201_400)), "e-v1"),
            "silent" to StoredTrackLoudness(IntegratedLoudness(-9f, -1.5f, sound = null), "s-v1"),
            "legacy" to StoredTrackLoudness(IntegratedLoudness(-9f, -1.5f), "l-v1", soundMeasured = false),
        )
        val payload = encodeTrackLoudness(original)
        assertEquals(original, decodeTrackLoudness(payload))
        // A legacy row is written in the format older builds read.
        assertTrue(payload.lines().single { it.startsWith("r128-v1|") }.split('|').size == 5)
        assertEquals(mapOf("edges" to SoundSpan(1_250, 201_400)), soundSpans(decodeTrackLoudness(payload)))
    }

    @Test
    fun trackEndingsRoundTripAndRowsFromBeforeThemAreMarked() {
        val fade = FadeEnd(lastSoundMs = 201_400, kneeLeadMs = 14_000, visibleLeadMs = null)
        val original = mapOf(
            "fades" to StoredTrackLoudness(IntegratedLoudness(-9f, -1.5f, SoundSpan(1_250, 201_400), fade), "f-v1"),
            "cold" to StoredTrackLoudness(IntegratedLoudness(-9f, -1.5f, SoundSpan(0, 180_000)), "c-v1"),
        )
        val decoded = decodeTrackLoudness(encodeTrackLoudness(original))
        assertEquals(original, decoded)
        assertEquals(mapOf("fades" to fade), fadeEnds(decoded))
        // A row an earlier build wrote keeps its edges, and is known to lack its ending.
        val older = decodeTrackLoudness("r128-v2|6f6c64|6f2d7631|-900|-150|0|180000")
        assertEquals(false, older.getValue("old").fadeMeasured)
        assertEquals(SoundSpan(0, 180_000), older.getValue("old").measurement.sound)
    }

    @OptIn(ExperimentalCoroutinesApi::class)
    @Test
    fun withFadeEntriesOffNoEndingIsKeptOrWritten() = runTest {
        val settings = ThrowingSettings()
        settings.crossfadeSeconds.value = 6
        val fade = FadeEnd(lastSoundMs = 160_000, kneeLeadMs = 9_000, visibleLeadMs = 8_000)
        val old = audioTrack("old", "revision-1")
        // A row a test build with fade entries on wrote: its ending is dropped, its loudness and edges kept.
        settings.storedLoudness = encodeTrackLoudness(
            mapOf("old" to StoredTrackLoudness(IntegratedLoudness(-9f, -1f, SoundSpan(0, 150_000), fade), old.loudnessAudioIdentity())),
        )
        val playback = FakePlayback()
        // A meter that reports an ending anyway: nothing of it may stay.
        val meter = object : TrackLoudnessMeter {
            override suspend fun measure(track: TrackDescriptor) = IntegratedLoudness(-8f, -2f, SoundSpan(900, 170_000), fade)
        }
        LoudnessNormalizer(settings, playback, meter, fadeEntries = FADE_ENTRIES_ON).start(backgroundScope)
        runCurrent()
        playback.nowPlaying.value = NowPlaying(track = audioTrack("song", "revision-1"))
        runCurrent()

        assertEquals(false, FADE_ENTRIES_ON)
        val written = settings.attemptedLoudness.orEmpty()
        val rows = decodeTrackLoudness(written)
        assertEquals(setOf("old", "song"), rows.keys)
        assertTrue(rows.values.all { it.measurement.fade == null && !it.fadeMeasured && it.soundMeasured }, "$rows")
        // The cache holds rows with sound edges and no ending.
        assertTrue(written.lines().all { it.startsWith("r128-v4|") }, written)
        assertEquals(SoundSpan(0, 150_000), rows.getValue("old").measurement.sound)
    }

    @OptIn(ExperimentalCoroutinesApi::class)
    @Test
    fun smoothTransitionsAloneMeasureSoundEdgesWithoutChangingAnyVolume() = runTest {
        val settings = ThrowingSettings()
        settings.normalizeVolume.value = false
        settings.crossfadeSeconds.value = 6
        val playback = FakePlayback()
        val statuses = mutableListOf<NormalizationStatus>()
        val meter = object : TrackLoudnessMeter {
            override suspend fun measure(track: TrackDescriptor) = IntegratedLoudness(-8f, -2f, SoundSpan(900, 170_000))
        }
        LoudnessNormalizer(settings, playback, meter, statuses::add).start(backgroundScope)
        runCurrent()
        playback.nowPlaying.value = NowPlaying(track = audioTrack("song", "revision-1"))
        runCurrent()

        assertEquals(mapOf("song" to SoundSpan(900, 170_000)), playback.spanUpdates.last())
        assertTrue(playback.volumeUpdates.all { it.isEmpty() })
        assertTrue(statuses.all { it.phase == NormalizationPhase.OFF }, "$statuses")
    }

    @OptIn(ExperimentalCoroutinesApi::class)
    @Test
    fun aRowFromBeforeSoundEdgesIsMeasuredAgainKeepingItsVolumeMeanwhile() = runTest {
        val settings = ThrowingSettings()
        settings.crossfadeSeconds.value = 6
        val track = audioTrack("song", "revision-1")
        settings.storedLoudness = encodeTrackLoudness(
            mapOf("song" to StoredTrackLoudness(IntegratedLoudness(-8f, -2f), track.loudnessAudioIdentity(), soundMeasured = false)),
        )
        val playback = FakePlayback()
        val pending = CompletableDeferred<IntegratedLoudness?>()
        val meter = object : TrackLoudnessMeter {
            override suspend fun measure(track: TrackDescriptor) = pending.await()
        }
        LoudnessNormalizer(settings, playback, meter).start(backgroundScope)
        runCurrent()
        playback.nowPlaying.value = NowPlaying(track = track)
        runCurrent()
        // Measuring again: the stored loudness still plays.
        val volume = IntegratedLoudness(-8f, -2f).normalizationVolume()
        assertEquals(mapOf("song" to volume), playback.volumeUpdates.last())

        pending.complete(IntegratedLoudness(-8f, -2f, SoundSpan(0, 150_000)))
        runCurrent()
        assertEquals(mapOf("song" to SoundSpan(0, 150_000)), playback.spanUpdates.last())
        assertEquals(mapOf("song" to volume), playback.volumeUpdates.last())
    }

    @OptIn(ExperimentalCoroutinesApi::class)
    @Test
    fun aRowFromBeforeMonoWasCountedAsItPlaysIsMeasuredAgainKeepingItsVolumeMeanwhile() = runTest {
        // Until 0.9.6 a one-channel file read 3 LU low. A stored row does not say how many channels its file has,
        // so every row from before is measured once more; a two-channel file comes out the same.
        val settings = ThrowingSettings()
        val track = audioTrack("song", "revision-1")
        val identity = track.loudnessAudioIdentity()
        settings.storedLoudness = encodeTrackLoudness(
            mapOf(
                "song" to StoredTrackLoudness(
                    IntegratedLoudness(-11f, -2f, SoundSpan(0, 118_000)), identity, fadeMeasured = false, monoAsPlayed = false,
                ),
            ),
        )
        // The row 0.9.5 wrote.
        assertTrue(settings.storedLoudness.orEmpty().startsWith("r128-v2|"), settings.storedLoudness)
        val playback = FakePlayback()
        val pending = CompletableDeferred<IntegratedLoudness?>()
        var scans = 0
        val meter = object : TrackLoudnessMeter {
            override suspend fun measure(track: TrackDescriptor): IntegratedLoudness? {
                scans++
                return pending.await()
            }
        }
        LoudnessNormalizer(settings, playback, meter).start(backgroundScope)
        runCurrent()
        playback.nowPlaying.value = NowPlaying(track = track)
        runCurrent()
        // Measuring again: the stored loudness still plays.
        assertEquals(1, scans)
        assertEquals(mapOf("song" to IntegratedLoudness(-11f, -2f).normalizationVolume()), playback.volumeUpdates.last())

        // The same file, its one channel now counted as it plays: 3 LU up, 3 dB further down.
        val again = IntegratedLoudness(-8f, -2f, SoundSpan(0, 118_000))
        pending.complete(again)
        runCurrent()
        assertEquals(mapOf("song" to again.normalizationVolume()), playback.volumeUpdates.last())
        val written = decodeTrackLoudness(settings.attemptedLoudness.orEmpty()).getValue("song")
        assertEquals(StoredTrackLoudness(again, identity, fadeMeasured = false), written)
        assertTrue(written.monoAsPlayed)
        assertTrue(settings.attemptedLoudness.orEmpty().startsWith("r128-v4|"), settings.attemptedLoudness)

        // Once: the row it wrote is not measured again.
        playback.nowPlaying.value = NowPlaying()
        runCurrent()
        playback.nowPlaying.value = NowPlaying(track = track)
        runCurrent()
        assertEquals(1, scans)
    }

    @OptIn(ExperimentalCoroutinesApi::class)
    @Test
    fun aTagSaveOfThePlayingSongKeepsItsLevelAndAnotherRecordingDoesNot() = runTest {
        val settings = ThrowingSettings()
        val before = audioTrack("song", "revision-1").copy(sizeBytes = 5_000)
        val loud = IntegratedLoudness(-8f, -2f, SoundSpan(0, 118_000))
        settings.storedLoudness = encodeTrackLoudness(mapOf("song" to StoredTrackLoudness(loud, before.loudnessAudioIdentity())))
        val playback = FakePlayback()
        var scans = 0
        val meter = object : TrackLoudnessMeter {
            override suspend fun measure(track: TrackDescriptor): IntegratedLoudness? {
                scans++
                return CompletableDeferred<IntegratedLoudness?>().await()
            }
        }
        val saves = AudioCarryOverStore(read = { null }, write = {})
        LoudnessNormalizer(settings, playback, meter, tagSaveOf = saves::saveOf).start(backgroundScope)
        runCurrent()
        playback.nowPlaying.value = NowPlaying(track = before)
        runCurrent()

        // Two saves, the library read again after the second only; the index is done with them before that.
        val first = AudioCarryOver(before.id, "revision-1", 5_100)
        val second = AudioCarryOver(before.id, "revision-1", 5_200)
        saves.add(listOf(SavedAudio(first, 5_000)))
        saves.add(listOf(SavedAudio(second, 5_000)))
        saves.settle(saves.pending(), AudioCarryOverResult(setOf(before.id), setOf(before.id)), setOf(before.id)) { false }
        val saved = before.copy(sourceRevision = "revision-3", sizeBytes = 5_200, durationMs = 120_020)
        playback.nowPlaying.value = NowPlaying(track = saved)
        runCurrent()
        assertEquals(0, scans)
        assertEquals(mapOf("song" to loud.normalizationVolume()), playback.volumeUpdates.last())
        assertEquals(saved.loudnessAudioIdentity(), decodeTrackLoudness(settings.attemptedLoudness.orEmpty()).getValue("song").audioIdentity)

        // Another recording put in its place by something else.
        playback.nowPlaying.value = NowPlaying(track = saved.copy(sourceRevision = "revision-4", sizeBytes = 9_000))
        runCurrent()
        assertEquals(1, scans)
        assertEquals(emptyMap(), playback.volumeUpdates.last())
    }

    @OptIn(ExperimentalCoroutinesApi::class)
    @Test
    fun aCurrentRowIsNotDecodedAgain() = runTest {
        val settings = ThrowingSettings()
        val track = audioTrack("song", "revision-1")
        settings.storedLoudness = encodeTrackLoudness(
            mapOf("song" to StoredTrackLoudness(IntegratedLoudness(-8f, -2f, SoundSpan(0, 118_000)), track.loudnessAudioIdentity())),
        )
        val playback = FakePlayback()
        var measured = 0
        val meter = object : TrackLoudnessMeter {
            override suspend fun measure(track: TrackDescriptor): IntegratedLoudness? {
                measured++
                return null
            }
        }
        LoudnessNormalizer(settings, playback, meter).start(backgroundScope)
        runCurrent()
        playback.nowPlaying.value = NowPlaying(track = track)
        runCurrent()
        assertEquals(0, measured)
    }

    @OptIn(ExperimentalCoroutinesApi::class)
    @Test
    fun withNormalizationOffARowFromBeforeMonoWasCountedIsNotDecodedAgain() = runTest {
        // Smooth transitions alone use the row's sound edges, which are right as they are.
        val settings = ThrowingSettings()
        settings.normalizeVolume.value = false
        settings.crossfadeSeconds.value = 6
        val track = audioTrack("song", "revision-1")
        settings.storedLoudness = encodeTrackLoudness(
            mapOf(
                "song" to StoredTrackLoudness(
                    IntegratedLoudness(-11f, -2f, SoundSpan(0, 118_000)), track.loudnessAudioIdentity(),
                    fadeMeasured = false, monoAsPlayed = false,
                ),
            ),
        )
        val playback = FakePlayback()
        var measured = 0
        val meter = object : TrackLoudnessMeter {
            override suspend fun measure(track: TrackDescriptor): IntegratedLoudness? {
                measured++
                return null
            }
        }
        LoudnessNormalizer(settings, playback, meter).start(backgroundScope)
        runCurrent()
        playback.nowPlaying.value = NowPlaying(track = track)
        runCurrent()
        assertEquals(0, measured)

        // Switched on while the track plays: now its loudness is used, and it is measured.
        settings.normalizeVolume.value = true
        runCurrent()
        assertEquals(1, measured)
    }

    @Test
    fun rowsFromBeforeMonoWasCountedAsItPlaysAreMarkedAndKeepTheirOldForm() {
        val identity = "6f2d7631"
        val older = decodeTrackLoudness(
            listOf(
                "r128-v1|6131|$identity|-900|-150",
                "r128-v2|6132|$identity|-900|-150|0|180000",
                "r128-v3|6133|$identity|-900|-150|0|180000|179000|9000|-1",
                "r128-v4|6134|$identity|-900|-150|0|180000",
                "r128-v5|6135|$identity|-900|-150|0|180000|179000|9000|-1",
            ).joinToString("\n"),
        )
        assertEquals(listOf("a1", "a2", "a3", "a4", "a5"), older.keys.toList())
        assertEquals(listOf(false, false, false, true, true), older.values.map { it.monoAsPlayed })
        assertEquals(listOf(false, true, true, true, true), older.values.map { it.soundMeasured })
        assertEquals(listOf(false, false, true, false, true), older.values.map { it.fadeMeasured })
        // Written back as they were read: a row not measured again yet stays one an older build reads.
        assertEquals(older, decodeTrackLoudness(encodeTrackLoudness(older)))
        assertEquals(
            listOf("r128-v1", "r128-v2", "r128-v3", "r128-v4", "r128-v5"),
            encodeTrackLoudness(older).lines().map { it.substringBefore('|') },
        )
        // A layout that does not belong to its version is no row.
        assertTrue(decodeTrackLoudness("r128-v4|6134|$identity|-900|-150").isEmpty())
        assertTrue(decodeTrackLoudness("r128-v5|6135|$identity|-900|-150|0|180000").isEmpty())
    }

    @Test
    fun corruptPayloadLinesDropIndividually() {
        val good = "42".encodeToByteArray().joinToString("") { byte ->
            (byte.toInt() and 0xff).toString(16).padStart(2, '0')
        }
        val identity = "source".encodeToByteArray().joinToString("") { byte ->
            (byte.toInt() and 0xff).toString(16).padStart(2, '0')
        }
        val decoded = decodeTrackLoudness(
            "nonsense\nr128-v1|zz|$identity|-850|-200\n$good|-850\n$good|$identity|-850\n" +
                "r128-v1|$good|$identity|-850|-200\nr128-v1|$good|$identity|notanumber|-200\n" +
                "r128-v1|$good|$identity|10000|-200\nr128-v1|$good|$identity|-850|10000\n",
        )
        assertEquals(
            mapOf("42" to StoredTrackLoudness(IntegratedLoudness(-8.5f, -2f), "source", soundMeasured = false)),
            decoded,
        )
    }

    @Test
    fun volumesAreEmptyWhenTheFeatureIsOff() {
        val loudness = mapOf(
            "a" to StoredTrackLoudness(IntegratedLoudness(-8f, -2f), "a-v1"),
            "b" to StoredTrackLoudness(IntegratedLoudness(-20f, -2f), "b-v1"),
        )
        assertEquals(emptyMap(), normalizationVolumes(loudness, enabled = false))
        val enabled = normalizationVolumes(loudness, enabled = true)
        assertEquals(IntegratedLoudness(-8f, -2f).normalizationVolume(), enabled.getValue("a"))
        assertEquals(1f, enabled.getValue("b"))
    }

    @Test
    fun audioIdentityChangesWhenUnderlyingBytesChangeAtTheSameTrackId() {
        val original = TrackDescriptor(
            id = TrackId("42"),
            audioUri = "content://media/42",
            durationMs = 180_000,
            sourceRevision = "size:1|generation:7",
        )

        assertTrue(
            original.loudnessAudioIdentity() !=
                original.copy(sourceRevision = "size:2|generation:8").loudnessAudioIdentity(),
        )
        assertEquals(
            original.loudnessAudioIdentity(),
            original.copy(title = "Retagged").loudnessAudioIdentity(),
        )
    }

    @OptIn(ExperimentalCoroutinesApi::class)
    @Test
    fun persistenceFailureDoesNotStopLaterTracksBeingMeasured() = runTest {
        val settings = ThrowingSettings()
        val playback = FakePlayback()
        val measuredIds = mutableListOf<String>()
        val meter = object : TrackLoudnessMeter {
            override suspend fun measure(track: TrackDescriptor): IntegratedLoudness {
                measuredIds += track.id.value
                return IntegratedLoudness(-8f, -2f)
            }
        }
        val normalizer = LoudnessNormalizer(settings, playback, meter)
        normalizer.start(backgroundScope)
        runCurrent()

        playback.nowPlaying.value = NowPlaying(track = audioTrack("first", "revision-1"))
        runCurrent()
        playback.nowPlaying.value = NowPlaying(track = audioTrack("second", "revision-1"))
        runCurrent()

        assertEquals(listOf("first", "second"), measuredIds)
        assertEquals(2, settings.writeAttempts)
        assertEquals(setOf("first", "second"), playback.volumeUpdates.last().keys)
    }

    @OptIn(ExperimentalCoroutinesApi::class)
    @Test
    fun statusDistinguishesMeasuringQuietLoudAndFailedTracks() = runTest {
        val settings = ThrowingSettings()
        val playback = FakePlayback()
        val pending = CompletableDeferred<IntegratedLoudness?>()
        val statuses = mutableListOf<NormalizationStatus>()
        val meter = object : TrackLoudnessMeter {
            override suspend fun measure(track: TrackDescriptor): IntegratedLoudness? = when (track.id.value) {
                "loud" -> pending.await()
                "quiet" -> IntegratedLoudness(-22f, -2f)
                else -> null
            }
        }
        LoudnessNormalizer(settings, playback, meter, statuses::add).start(backgroundScope)
        runCurrent()
        assertEquals(NormalizationPhase.WAITING, statuses.last().phase)
        playback.nowPlaying.value = NowPlaying(track = audioTrack("loud", "one"))
        runCurrent()
        assertEquals(NormalizationPhase.MEASURING, statuses.last().phase)
        pending.complete(IntegratedLoudness(-8f, -2f))
        runCurrent()
        assertEquals(NormalizationPhase.READY, statuses.last().phase)
        assertTrue(abs(statuses.last().reductionDb - 6f) < 0.01f)
        playback.nowPlaying.value = NowPlaying(track = audioTrack("quiet", "one"))
        runCurrent()
        assertEquals(NormalizationStatus(NormalizationPhase.READY), statuses.last())
        playback.nowPlaying.value = NowPlaying(track = audioTrack("broken", "one"))
        runCurrent()
        assertEquals(NormalizationPhase.UNAVAILABLE, statuses.last().phase)
        settings.normalizeVolume.value = false
        runCurrent()
        assertEquals(NormalizationPhase.OFF, statuses.last().phase)
        assertEquals(emptyMap(), playback.volumeUpdates.last())
    }

    @OptIn(ExperimentalCoroutinesApi::class)
    @Test
    fun switchingOffDuringMeasurementCannotPublishAStaleReadyStatus() = runTest {
        val settings = ThrowingSettings()
        val playback = FakePlayback()
        val pending = CompletableDeferred<IntegratedLoudness?>()
        val statuses = mutableListOf<NormalizationStatus>()
        val meter = object : TrackLoudnessMeter {
            override suspend fun measure(track: TrackDescriptor): IntegratedLoudness? = pending.await()
        }
        LoudnessNormalizer(settings, playback, meter, statuses::add).start(backgroundScope)
        playback.nowPlaying.value = NowPlaying(track = audioTrack("loud", "one"))
        runCurrent()
        settings.normalizeVolume.value = false
        runCurrent()
        pending.complete(IntegratedLoudness(-8f, -2f))
        runCurrent()
        assertEquals(NormalizationPhase.OFF, statuses.last().phase)
        assertEquals(emptyMap(), playback.volumeUpdates.last())
    }

    @Test
    fun sampledRmsCacheIsNeverReinterpretedAsLufs() {
        assertEquals(emptyMap(), decodeTrackLoudness("3432|736f75726365|-850\n3432|-850"))
    }

    @OptIn(ExperimentalCoroutinesApi::class)
    @Test
    fun changingTracksCancelsMeasurementAndDoesNotStoreItsPartialResult() = runTest {
        val settings = ThrowingSettings()
        val playback = FakePlayback()
        var cancelled = false
        val meter = object : TrackLoudnessMeter {
            override suspend fun measure(track: TrackDescriptor): IntegratedLoudness? {
                if (track.id.value == "first") {
                    try { awaitCancellation() } finally { cancelled = true }
                }
                return IntegratedLoudness(-8f, -2f)
            }
        }
        LoudnessNormalizer(settings, playback, meter).start(backgroundScope)
        playback.nowPlaying.value = NowPlaying(track = audioTrack("first", "one"))
        runCurrent()
        playback.nowPlaying.value = NowPlaying(track = audioTrack("second", "one"))
        runCurrent()
        assertTrue(cancelled)
        assertFalse(playback.volumeUpdates.any { "first" in it })
        assertEquals(setOf("second"), playback.volumeUpdates.last().keys)
    }

    @OptIn(ExperimentalCoroutinesApi::class)
    @Test
    fun theNextQueuedTrackIsMeasuredBeforeItPlays() = runTest {
        val settings = ThrowingSettings()
        val playback = FakePlayback()
        val measuredIds = mutableListOf<String>()
        val statuses = mutableListOf<NormalizationStatus>()
        val meter = object : TrackLoudnessMeter {
            override suspend fun measure(track: TrackDescriptor): IntegratedLoudness {
                measuredIds += track.id.value
                return IntegratedLoudness(if (track.id.value == "second") -8f else -20f, -2f)
            }
        }
        LoudnessNormalizer(settings, playback, meter, statuses::add).start(backgroundScope)
        val first = audioTrack("first", "one")
        val second = audioTrack("second", "one")
        playback.nowPlaying.value = NowPlaying(track = first, queue = listOf(first, second), queueIndex = 0)
        runCurrent()
        assertEquals(listOf("first", "second"), measuredIds)
        assertTrue("second" in playback.volumeUpdates.last(), "the next track's gain is ready before it starts")
        assertEquals(NormalizationStatus(NormalizationPhase.READY), statuses.last(), "the lookahead does not overwrite the playing track's status")

        playback.nowPlaying.value = NowPlaying(track = second, queue = listOf(first, second), queueIndex = 1)
        runCurrent()
        assertEquals(listOf("first", "second"), measuredIds, "no second scan when it starts")
        assertTrue(abs(statuses.last().reductionDb - 6f) < 0.01f)
    }

    @OptIn(ExperimentalCoroutinesApi::class)
    @Test
    fun theNextTracksScanCarriesOnWhenItStartsPlaying() = runTest {
        val settings = ThrowingSettings()
        val playback = FakePlayback()
        val pending = CompletableDeferred<IntegratedLoudness?>()
        var secondScans = 0
        var secondCancelled = false
        val statuses = mutableListOf<NormalizationStatus>()
        val meter = object : TrackLoudnessMeter {
            override suspend fun measure(track: TrackDescriptor): IntegratedLoudness? {
                if (track.id.value != "second") return IntegratedLoudness(-20f, -2f)
                secondScans++
                try { return pending.await() } catch (cancelled: Throwable) { secondCancelled = true; throw cancelled }
            }
        }
        LoudnessNormalizer(settings, playback, meter, statuses::add).start(backgroundScope)
        val first = audioTrack("first", "one")
        val second = audioTrack("second", "one")
        playback.nowPlaying.value = NowPlaying(track = first, queue = listOf(first, second), queueIndex = 0)
        runCurrent()
        assertEquals(1, secondScans)

        playback.nowPlaying.value = NowPlaying(track = second, queue = listOf(first, second), queueIndex = 1)
        runCurrent()
        assertFalse(secondCancelled, "the lookahead scan is not dropped when its track starts")
        assertEquals(NormalizationPhase.MEASURING, statuses.last().phase)
        pending.complete(IntegratedLoudness(-8f, -2f))
        runCurrent()
        assertEquals(1, secondScans, "no second decode from zero")
        assertTrue("second" in playback.volumeUpdates.last())
        assertTrue(abs(statuses.last().reductionDb - 6f) < 0.01f)
    }

    @OptIn(ExperimentalCoroutinesApi::class)
    @Test
    fun aLateNextRowDoesNotRestartThePlayingTracksScan() = runTest {
        val settings = ThrowingSettings()
        val playback = FakePlayback()
        val pending = CompletableDeferred<IntegratedLoudness?>()
        var firstScans = 0
        val measuredIds = mutableListOf<String>()
        val meter = object : TrackLoudnessMeter {
            override suspend fun measure(track: TrackDescriptor): IntegratedLoudness? {
                measuredIds += track.id.value
                if (track.id.value == "first") { firstScans++; return pending.await() }
                return IntegratedLoudness(-8f, -2f)
            }
        }
        LoudnessNormalizer(settings, playback, meter).start(backgroundScope)
        val first = audioTrack("first", "one")
        val appended = audioTrack("appended", "one")
        playback.nowPlaying.value = NowPlaying(track = first, queue = listOf(first), queueIndex = 0)
        runCurrent()
        playback.nowPlaying.value = NowPlaying(track = first, queue = listOf(first, appended), queueIndex = 0)
        runCurrent()
        assertEquals(1, firstScans)
        pending.complete(IntegratedLoudness(-8f, -2f))
        runCurrent()
        assertEquals(listOf("first", "appended"), measuredIds)
    }

    private fun audioTrack(id: String, revision: String): TrackDescriptor = TrackDescriptor(
        id = TrackId(id),
        audioUri = "content://media/$id",
        durationMs = 120_000,
        sourceRevision = revision,
    )

    private class ThrowingSettings : AppSettings {
        override val themeMode = MutableStateFlow(ThemeMode.SYSTEM)
        override fun setThemeMode(mode: ThemeMode) { themeMode.value = mode }
        override val startPage = MutableStateFlow(StartPage.TRACKS)
        override fun setStartPage(page: StartPage) { startPage.value = page }
        override val pageLayout = MutableStateFlow(PageLayout())
        override fun setPageLayout(layout: PageLayout) { pageLayout.value = layout.normalized() }
        override val trackColorMode = MutableStateFlow(TrackColorMode.DYNAMIC)
        override fun setTrackColorMode(mode: TrackColorMode) { trackColorMode.value = mode }
        override val pageHeaderStyle = MutableStateFlow(PageHeaderStyle.DOTS)
        override fun setPageHeaderStyle(style: PageHeaderStyle) { pageHeaderStyle.value = style }
        override val smartQueueLength = MutableStateFlow(DEFAULT_SMART_QUEUE_LENGTH)
        override fun setSmartQueueLength(length: Int) { smartQueueLength.value = length }
        override val artistVariety = MutableStateFlow(DEFAULT_ARTIST_VARIETY)
        override fun setArtistVariety(level: Int) { artistVariety.value = level }
        override val includeNoveltyMixes = MutableStateFlow(false)
        override fun setIncludeNoveltyMixes(enabled: Boolean) { includeNoveltyMixes.value = enabled }
        override val normalizeVolume = MutableStateFlow(true)
        override fun setNormalizeVolume(enabled: Boolean) { normalizeVolume.value = enabled }
        override val crossfadeSeconds = MutableStateFlow(0)
        override fun setCrossfadeSeconds(seconds: Int) { crossfadeSeconds.value = seconds }
        override val adaptiveCrossfade = MutableStateFlow(DEFAULT_ADAPTIVE_CROSSFADE)
        override fun setAdaptiveCrossfade(enabled: Boolean) { adaptiveCrossfade.value = enabled }
        override val relativePlaylistPaths = MutableStateFlow(false)
        override fun setRelativePlaylistPaths(enabled: Boolean) { relativePlaylistPaths.value = enabled }
        override val songSort = MutableStateFlow(DEFAULT_SONG_SORT)
        override fun setSongSort(choice: SortChoice<SongSort>) { songSort.value = choice }
        override val albumSort = MutableStateFlow(DEFAULT_ALBUM_SORT)
        override fun setAlbumSort(choice: SortChoice<AlbumSort>) { albumSort.value = choice }
        override val artistAlbumSort = MutableStateFlow(DEFAULT_ARTIST_ALBUM_SORT)
        override val groupSortOrders = MutableStateFlow(GroupSortOrders())
        override fun setGroupSortOrders(orders: GroupSortOrders) { groupSortOrders.value = orders }
        override fun setArtistAlbumSort(choice: SortChoice<AlbumSort>) { artistAlbumSort.value = choice }
        override val playlistSortOrders = MutableStateFlow(PlaylistSortOrders())
        override fun setPlaylistSortOrders(orders: PlaylistSortOrders) { playlistSortOrders.value = orders }
        var storedLoudness: String? = null
        override fun readTrackLoudnessPayload(): String? = storedLoudness
        var writeAttempts = 0
        /** What the last write tried to store, before it failed. */
        var attemptedLoudness: String? = null
        override fun writeTrackLoudnessPayload(payload: String) {
            writeAttempts++
            attemptedLoudness = payload
            error("disk unavailable")
        }

        private var trackGenresPayload: String? = null
        override fun readTrackGenresPayload(): String? = trackGenresPayload
        override fun writeTrackGenresPayload(payload: String) {
            trackGenresPayload = payload
        }
        override fun readAudioCarryOversPayload(): String? = null
        override fun writeAudioCarryOversPayload(payload: String) = Unit
        private var duplicateDismissalsPayload: String? = null
        override fun readDuplicateDismissalsPayload(): String? = duplicateDismissalsPayload
        override fun writeDuplicateDismissalsPayload(payload: String) {
            duplicateDismissalsPayload = payload
        }
        override val saveListeningHistory = MutableStateFlow(true)
        override suspend fun setSaveListeningHistory(enabled: Boolean): Result<Unit> =
            Result.success(Unit)
        override val rememberSearches = MutableStateFlow(true)
        override suspend fun setRememberSearches(enabled: Boolean): Result<Unit> =
            Result.success(Unit)
        override val resumePlayback = MutableStateFlow<ResumePlayback?>(null)
        override fun setResumePlayback(state: ResumePlayback?) { resumePlayback.value = state }
    }

    private class FakePlayback : PlaybackController {
        val nowPlaying = MutableStateFlow(NowPlaying())
        override val state = nowPlaying
        val volumeUpdates = mutableListOf<Map<String, Float>>()
        val spanUpdates = mutableListOf<Map<String, SoundSpan>>()

        override suspend fun setTrackVolumes(volumes: Map<String, Float>) {
            volumeUpdates += volumes
        }

        override suspend fun setTrackSoundSpans(spans: Map<String, SoundSpan>) {
            spanUpdates += spans
        }

        override suspend fun setSmartLibrary(tracks: List<TrackDescriptor>) = Unit
        override suspend fun setSmartQueueLength(length: Int) = Unit
        override suspend fun invalidateSmartFuture() = Unit
        override suspend fun play(
            tracks: List<TrackDescriptor>,
            startIndex: Int,
            smartPlanPositions: Map<TrackId, Int>,
        ) = Unit
        override suspend fun togglePlayPause() = Unit
        override suspend fun pause() = Unit
        override suspend fun next() = Unit
        override suspend fun previous() = Unit
        override suspend fun seekTo(positionMs: Long) = Unit
        override suspend fun playAt(queueIndex: Int) = Unit
        override suspend fun cycleShuffleMode(): ShuffleMode = ShuffleMode.OFF
        override suspend fun setShuffleMode(mode: ShuffleMode) = Unit
        override suspend fun restoreQueue(
            tracks: List<TrackDescriptor>,
            startIndex: Int,
            positionMs: Long,
            sourceTracks: List<TrackDescriptor>?,
            smartContinuationIds: Set<TrackId>,
            smartPlanPositions: Map<TrackId, Int>,
        ) = Unit
        override suspend fun cycleRepeatMode(): RepeatMode = RepeatMode.OFF
        override suspend fun retainQueue(trackIds: Set<TrackId>) = Unit
        override suspend fun refreshTracks(tracks: List<TrackDescriptor>) = Unit
        override suspend fun playNext(track: TrackDescriptor) = Unit
        override suspend fun addToQueue(track: TrackDescriptor) = Unit
        override suspend fun moveQueueItem(from: Int, to: Int) = Unit
        override suspend fun removeQueueItem(index: Int) = Unit
    }
}
