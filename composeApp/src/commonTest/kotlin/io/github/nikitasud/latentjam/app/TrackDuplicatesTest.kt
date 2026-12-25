/*
 * Copyright (c) 2026 LatentJam Project
 * SPDX-License-Identifier: Apache-2.0
 */
package io.github.nikitasud.latentjam.app

import io.github.nikitasud.latentjam.history.DefaultFavorites
import io.github.nikitasud.latentjam.history.Favorites
import io.github.nikitasud.latentjam.history.FavoritesStore
import io.github.nikitasud.latentjam.history.DefaultListeningHistory
import io.github.nikitasud.latentjam.history.HistoryStore
import io.github.nikitasud.latentjam.history.ListenEvent
import io.github.nikitasud.latentjam.history.ListeningHistory
import io.github.nikitasud.latentjam.history.TrackStats
import io.github.nikitasud.latentjam.library.DefaultPlaylists
import io.github.nikitasud.latentjam.library.PlaylistStore
import io.github.nikitasud.latentjam.library.Playlists
import io.github.nikitasud.latentjam.smart.TrackDescriptor
import io.github.nikitasud.latentjam.smart.TrackId
import kotlinx.coroutines.test.runTest
import kotlin.test.Test
import kotlin.test.assertEquals
import kotlin.test.assertFalse
import kotlin.test.assertFailsWith
import kotlin.test.assertIs
import kotlin.test.assertNull
import kotlin.test.assertTrue

internal class TrackDuplicatesTest {

    private fun unit(x: Float, y: Float): FloatArray {
        val norm = kotlin.math.sqrt(x * x + y * y)
        return floatArrayOf(x / norm, y / norm)
    }

    @Test
    fun nearIdenticalVectorsGroupTogether() {
        val groups = audioDuplicateGroups(
            vectors = mapOf(
                TrackId("a") to unit(1f, 0f),
                TrackId("a-copy") to unit(1f, 0.01f),
                TrackId("far") to unit(0f, 1f),
            ),
        )
        assertEquals(1, groups.size)
        assertEquals(setOf(TrackId("a"), TrackId("a-copy")), groups.single().toSet())
    }

    @Test
    fun transitiveNeighborsFormOneGroupNotTwoPairs() {
        // b sits between a and c: one cluster of three, not overlapping pairs.
        val groups = audioDuplicateGroups(
            vectors = mapOf(
                TrackId("a") to unit(1f, 0f),
                TrackId("b") to unit(1f, 0.008f),
                TrackId("c") to unit(1f, 0.016f),
            ),
        )
        assertEquals(1, groups.size)
        assertEquals(3, groups.single().size)
    }

    @Test
    fun bridgeChainNeverGroupsEndpointsThatMissTheThreshold() {
        // a≈b and b≈c, but a is not a duplicate of c. A connected component would make it
        // possible to keep a and hide c; complete-link grouping must never do that.
        val a = TrackId("a")
        val c = TrackId("c")
        val groups = audioDuplicateGroups(
            vectors = mapOf(
                a to unit(1f, 0f),
                TrackId("b") to unit(1f, 0.12f),
                c to unit(1f, 0.24f),
            ),
        )

        assertTrue(groups.none { a in it && c in it })
        assertEquals(listOf(listOf(a, TrackId("b"))), groups)
    }

    @Test
    fun distinctTracksProduceNoGroups() {
        val groups = audioDuplicateGroups(
            vectors = mapOf(
                TrackId("a") to unit(1f, 0f),
                TrackId("b") to unit(0.5f, 1f),
                TrackId("c") to unit(0f, 1f),
            ),
        )
        assertTrue(groups.isEmpty())
    }

    @Test
    fun biggestGroupComesFirst() {
        val groups = audioDuplicateGroups(
            vectors = mapOf(
                TrackId("p1") to unit(0f, 1f),
                TrackId("p2") to unit(0.005f, 1f),
                TrackId("t1") to unit(1f, 0f),
                TrackId("t2") to unit(1f, 0.005f),
                TrackId("t3") to unit(1f, 0.01f),
            ),
        )
        assertEquals(listOf(3, 2), groups.map { it.size })
    }

    @Test
    fun dismissedPairsNeverRegroupAndProgressReachesTheTotal() {
        val a = TrackId("a")
        val b = TrackId("b")
        val c = TrackId("c")
        val vectors = mapOf(a to unit(1f, 0f), b to unit(1f, 0.005f), c to unit(1f, 0.01f))
        val progress = mutableListOf<Pair<Int, Int>>()

        val groups = audioDuplicateGroups(
            vectors = vectors,
            dismissed = DuplicateDismissals.decode(DuplicateDismissals.remember(null, listOf(c, a))),
            onProgress = { done, total -> progress += done to total },
        )

        // a and c may never share a group; b joins whichever complete-link group it fits first.
        assertTrue(groups.none { a in it && c in it })
        assertEquals(listOf(listOf(a, b)), groups)
        assertEquals(3 to 3, progress.last())
        assertEquals(listOf(listOf(a, b, c)), audioDuplicateGroups(vectors))
    }

    @Test
    fun dismissalsRoundTripOpaqueIdsThroughTheirPayload() {
        val ids = listOf(TrackId("42"), TrackId("Imported/Ночь|с трубой.flac"), TrackId("7"))
        val decoded = DuplicateDismissals.decode(DuplicateDismissals.remember(null, ids))
        for (a in ids) for (b in ids) {
            if (a != b) assertTrue(decoded.excludes(a, b))
        }
        assertTrue(DuplicateDismissals.decode(null).isEmpty())
        assertTrue(DuplicateDismissals.decode("v1|zz|00\nnonsense").isEmpty())
    }

    @Test
    fun degenerateOrNonFiniteVectorsNeverRecommendRemovingTracks() {
        val invalidRows = listOf(
            floatArrayOf(),
            floatArrayOf(0f, 0f),
            floatArrayOf(Float.NaN, 0f),
            floatArrayOf(Float.POSITIVE_INFINITY, 0f),
        )
        invalidRows.forEach { row ->
            assertTrue(audioDuplicateGroups(mapOf(TrackId("a") to row, TrackId("b") to row)).isEmpty())
        }
        // Zero rows can share the index with normal audio; they still have no audio evidence.
        assertTrue(audioDuplicateGroups(mapOf(
            TrackId("zero") to floatArrayOf(0f, 0f),
            TrackId("valid") to unit(1f, 0f),
        )).isEmpty())
        assertFailsWith<IllegalArgumentException> {
            audioDuplicateGroups(emptyMap(), threshold = Float.NaN)
        }
    }

    @Test
    fun vectorMagnitudeCannotCreateOrHideADuplicate() {
        val vectors = mapOf(
            TrackId("a") to floatArrayOf(0.001f, 0f),
            TrackId("b") to floatArrayOf(0f, 0.001f),
            TrackId("c") to floatArrayOf(10f, 0f),
        )
        assertEquals(listOf(listOf(TrackId("a"), TrackId("c"))), audioDuplicateGroups(vectors))
        assertTrue(audioDuplicateGroups(mapOf(
            TrackId("large") to floatArrayOf(Float.MAX_VALUE, 0f),
            TrackId("small") to floatArrayOf(0f, Float.MIN_VALUE),
        )).isEmpty())
    }

    @Test
    fun aLargeDismissalSurvivesRestartAsOneWholeVerdict() {
        // 64 tracks require 2,016 pairs: the old 2,000-pair cap immediately forgot 16 of them.
        val ids = (0 until 100).map { TrackId("copy-$it") }
        val payload = DuplicateDismissals.remember(null, ids)
        assertEquals(1, payload.lineSequence().count())
        val dismissed = DuplicateDismissals.decode(payload)
        for (a in ids) for (b in ids) {
            if (a != b) assertTrue(dismissed.excludes(a, b), "$a / $b")
        }
        assertTrue(audioDuplicateGroups(ids.associateWith { unit(1f, 0f) }, dismissed = dismissed).isEmpty())
        assertFalse(dismissed.excludes(ids.first(), TrackId("new-copy")))
    }

    @Test
    fun dismissalsReadLegacyPairsAndRejectMalformedIdsWithoutInventingTracks() {
        val legacy = "v1|61|62"
        val current = DuplicateDismissals.remember(legacy, listOf(TrackId("c"), TrackId("d")))
        val dismissed = DuplicateDismissals.decode(current)
        assertTrue(dismissed.excludes(TrackId("a"), TrackId("b")))
        assertTrue(dismissed.excludes(TrackId("c"), TrackId("d")))
        assertFalse(dismissed.excludes(TrackId("a"), TrackId("c")))
        assertTrue(DuplicateDismissals.decode("v1|ff|61\nv1|-1|61\nv1|61|61").isEmpty())
        assertEquals(current, DuplicateDismissals.remember(current, listOf(TrackId("d"), TrackId("c"))))
    }

    @Test
    fun decodeAndEncodeKeepOnlyBoundedWholeRecentVerdicts() {
        val oversizedLegacy = (0 until 2_500).joinToString("\n") { index ->
            "v1|${index.toString().encodeToByteArray().joinToString("") { it.toString(16).padStart(2, '0') }}|78"
        }
        val legacy = DuplicateDismissals.decode(oversizedLegacy)
        assertFalse(legacy.excludes(TrackId("0"), TrackId("x")))
        assertTrue(legacy.excludes(TrackId("2499"), TrackId("x")))

        var payload = ""
        for (index in 0 until 100) {
            payload = DuplicateDismissals.remember(payload, listOf(TrackId("a-$index-" + "x".repeat(2_000)), TrackId("b-$index")))
        }
        assertTrue(payload.length <= 262_144)
        val bounded = DuplicateDismissals.decode(payload)
        assertFalse(bounded.excludes(TrackId("a-0-" + "x".repeat(2_000)), TrackId("b-0")))
        assertTrue(bounded.excludes(TrackId("a-99-" + "x".repeat(2_000)), TrackId("b-99")))
    }

    @Test
    fun restoredVerdictsMergeWithoutRepeatsAndBeforeTheDevicesOwn() {
        fun ids(vararg values: String) = values.map(::TrackId)
        var payload: String? = null
        payload = DuplicateDismissals.remember(payload, ids("a", "b", "c"))
        payload = DuplicateDismissals.remember(payload, ids("x", "y"))

        val merged = DuplicateDismissals.merged(
            payload,
            listOf(
                ids("y", "x"), // equal to a stored verdict
                ids("b", "a"), // every pair already kept apart by {a, b, c}
                ids("e", "f"),
                ids("f", "e", "f"), // the one above again, repeated inside
                ids("a", "d"), // new: a and d were never judged
                ids("solo"), // keeps nothing apart
            ),
        )

        // The restored verdicts come first, as older ones; the device's own keep their order last.
        assertEquals(
            listOf(ids("e", "f"), ids("a", "d"), ids("a", "b", "c"), ids("x", "y")),
            DuplicateDismissals.verdicts(merged),
        )
        // Merging the same verdicts again adds nothing.
        assertEquals(merged, DuplicateDismissals.merged(merged, listOf(ids("e", "f"), ids("d", "a"))))
    }

    @Test
    fun aVerdictFollowsASongWhoseFileWasReplacedByACopy() {
        fun ids(vararg values: String) = values.map(::TrackId)
        val moves = mapOf(TrackId("a") to TrackId("a2"))
        var payload = DuplicateDismissals.remember(null, ids("a", "b"))
        payload = DuplicateDismissals.remember(payload, ids("a", "a2"))
        payload = DuplicateDismissals.remember(payload, ids("x", "y"))
        payload = DuplicateDismissals.remember(payload, ids("a2", "b"))

        val moved = DuplicateDismissals.withSuccessors(payload, moves)
        // A song and its own copy need no verdict, and two that say the same are one.
        assertEquals(listOf(ids("x", "y"), ids("a2", "b")), DuplicateDismissals.verdicts(moved))
        assertTrue(DuplicateDismissals.decode(moved).excludes(TrackId("a2"), TrackId("b")))
        assertEquals(moved, DuplicateDismissals.withSuccessors(moved, moves), "said twice, it changes nothing")
        assertNull(DuplicateDismissals.withSuccessors(null, moves))
    }

    @Test
    fun aFullStoreKeepsEveryVerdictOfItsOwnAndLeavesTheRestoredOnesOut() {
        var payload = ""
        repeat(DuplicateDismissals.MAX_VERDICTS) { index ->
            payload = DuplicateDismissals.remember(payload, listOf(TrackId("own-$index"), TrackId("pair-$index")))
        }
        val stored = DuplicateDismissals.verdicts(payload)
        assertEquals(DuplicateDismissals.MAX_VERDICTS, stored.size)

        val merged = DuplicateDismissals.merged(payload, listOf(listOf(TrackId("new-a"), TrackId("new-b"))))

        assertEquals(stored, DuplicateDismissals.verdicts(merged))
    }

    @Test
    fun opaqueIdsHaveCollisionFreeGroupKeysAndAConsistentRecommendation() {
        fun group(vararg ids: String) = describeDuplicateGroup(
            ids.map { TrackDescriptor(id = TrackId(it)) }, emptyMap(), emptySet(), emptyMap(),
        )
        assertFalse(group("a\nb", "c").key == group("a", "b\nc").key)
        // The old mixed numeric/text comparator formed a cycle: 2 < 10 < 1x < 2.
        val ids = listOf("2", "10", "1x")
        for (a in ids) for (b in ids.filterNot { it == a }) {
            val c = ids.single { it != a && it != b }
            assertEquals(TrackId("2"), group(a, b, c).recommended.track.id)
        }
        assertEquals(TrackId("02"), group("2", "02").recommended.track.id)
        assertEquals(TrackId("02"), group("02", "2").recommended.track.id)
    }

    @Test
    fun copyFactsComeFromFileNameSizeAndDuration() {
        val flac = TrackDescriptor(
            id = TrackId("1"),
            durationMs = 240_000,
            sizeBytes = 30_000_000,
            fileName = "05. Dirty Harry.flac",
        )
        assertEquals("FLAC", copyFormat(flac))
        assertEquals(1_000, estimatedBitrateKbps(flac))
        assertEquals(
            "OPUS",
            copyFormat(TrackDescriptor(id = TrackId("2"), audioUri = "file:///Documents/a/b.opus")),
        )
        assertNull(copyFormat(TrackDescriptor(id = TrackId("3"), audioUri = "content://media/3")))
        assertNull(copyFormat(TrackDescriptor(id = TrackId("4"), fileName = "no-extension")))
        assertNull(estimatedBitrateKbps(TrackDescriptor(id = TrackId("5"), sizeBytes = 10)))
        // A one-argument call follows the language of whatever machine runs the suite, so the
        // expectation is built from the same rule instead of freezing a full stop a comma locale
        // would contradict.
        val separator = currentDecimalSeparator()
        assertEquals("34${separator}2", megabytesLabel(34_200_000))
        assertEquals("120", megabytesLabel(120_400_000))
        assertEquals("0${separator}0", megabytesLabel(0))
        // Just under 100 MB rounds to it, and is then written as 100 MB is: no "100.0".
        assertEquals("100", megabytesLabel(99_960_000))
        assertEquals("99${separator}9", megabytesLabel(99_940_000))
    }

    @Test
    fun sizeLabelsWriteTheDecimalSeparatorOfTheirLanguage() {
        // The label is dropped into a translated sentence ("34,2 МБ"), so the separator has to be
        // the language's own: a full stop there is simply the wrong number.
        assertEquals("34,2", megabytesLabel(34_200_000, separator = decimalSeparatorFor("ru")))
        assertEquals("0,0", megabytesLabel(0, separator = decimalSeparatorFor("ru")))
        assertEquals("34.2", megabytesLabel(34_200_000, separator = decimalSeparatorFor("en")))
        assertEquals(',', decimalSeparatorFor("DE"))
        assertEquals('\u066B', decimalSeparatorFor("ar"))

        // Both size labels in the app are driven by that one rule: the explicit separator wins, and
        // the default is the one the current language writes.
        assertEquals(
            "FLAC · 1 010 kbps · 34,2 MB",
            fileFormatLabel("01 - Blue Hour.flac", 34_200_000L, 270_890L, separator = ','),
        )
        assertEquals(
            "FLAC · 1 010 kbps · 34${currentDecimalSeparator()}2 MB",
            fileFormatLabel("01 - Blue Hour.flac", 34_200_000L, 270_890L),
        )
    }

    @Test
    fun recommendationPrefersLosslessThenBitrateThenWhatTheListenerLoves() {
        fun copy(
            id: String,
            format: String?,
            sizeBytes: Long?,
            durationMs: Long? = 200_000,
            plays: Int = 0,
            favorite: Boolean = false,
            playlists: Int = 0,
            addedAtMs: Long? = null,
        ) = describeDuplicateGroup(
            group = listOf(
                TrackDescriptor(
                    id = TrackId(id),
                    durationMs = durationMs,
                    sizeBytes = sizeBytes,
                    fileName = format?.let { "$id.$it" },
                    addedAtMs = addedAtMs,
                ),
            ),
            stats = if (plays > 0) mapOf(TrackId(id) to TrackStats(plays, plays, 0, 0, 0)) else emptyMap(),
            favorites = if (favorite) setOf(TrackId(id)) else emptySet(),
            playlistCounts = mapOf(TrackId(id) to playlists),
        ).copies.single()

        val flacSmall = copy("flac", "flac", sizeBytes = 20_000_000)
        val mp3Big = copy("mp3", "mp3", sizeBytes = 8_000_000, plays = 50, favorite = true)
        val mp3Small = copy("mp3-128", "mp3", sizeBytes = 3_200_000)
        assertEquals("flac", recommendedCopy(listOf(mp3Big, mp3Small, flacSmall)).track.id.value)
        assertEquals("mp3", recommendedCopy(listOf(mp3Small, mp3Big)).track.id.value)

        // Same quality: the loved copy, then the older file.
        val loved = copy("loved", "mp3", sizeBytes = 8_000_000, favorite = true, addedAtMs = 2_000)
        val older = copy("older", "mp3", sizeBytes = 8_000_000, addedAtMs = 1_000)
        assertEquals("loved", recommendedCopy(listOf(older, loved)).track.id.value)
        assertEquals("older", recommendedCopy(listOf(copy("newer", "mp3", 8_000_000, addedAtMs = 3_000), older)).track.id.value)

        // A 128 kbps MP3 transcoded from a 135 kbps Opus must not beat its source: the codec
        // scale puts Opus ahead. A 320 kbps MP3 still beats a 96 kbps Opus.
        val opus = copy("opus", "opus", sizeBytes = 3_410_910, durationMs = 202_000)
        val mp3FromOpus = copy("mp3-transcode", "mp3", sizeBytes = 3_711_857, durationMs = 202_000)
        assertEquals("opus", recommendedCopy(listOf(mp3FromOpus, opus)).track.id.value)
        val mp3High = copy("mp3-320", "mp3", sizeBytes = 8_000_000)
        val opusLow = copy("opus-96", "opus", sizeBytes = 2_400_000)
        assertEquals("mp3-320", recommendedCopy(listOf(opusLow, mp3High)).track.id.value)

        // Exact copies with numeric ids: the row scanned first wins, as a number, not as text.
        val first = copy("987", "mp3", sizeBytes = 8_000_000)
        val later = copy("1234", "mp3", sizeBytes = 8_000_000)
        assertEquals("987", recommendedCopy(listOf(later, first)).track.id.value)

        // Facts unknown everywhere: deterministic by id, never a crash.
        val blankA = copy("a", null, null, durationMs = null)
        val blankB = copy("b", null, null, durationMs = null)
        assertEquals("a", recommendedCopy(listOf(blankB, blankA)).track.id.value)

        val group = DuplicateGroup(listOf(flacSmall, mp3Big, mp3Small), flacSmall)
        assertEquals(11_200_000, group.reclaimableBytes)
        assertEquals(23_200_000, group.reclaimableBytes(mp3Big.track.id))
    }

    @Test
    fun aRescanKeepsTheCopiesTheListenerChoseToKeep() {
        // Merging one group rescans the library, and the page reads its groups again. The copies the listener had
        // picked in the other groups went back to the recommended ones without a sign, and the next "Keep selected"
        // or "Keep recommended" hid or deleted the copy they meant to keep.
        fun file(id: String, bytes: Long) =
            TrackDescriptor(id = TrackId(id), durationMs = 200_000, sizeBytes = bytes, fileName = "$id.mp3")
        fun group(vararg files: TrackDescriptor) = describeDuplicateGroup(files.toList(), emptyMap(), emptySet(), emptyMap())
        val first = group(file("a", 9_000_000), file("b", 8_000_000), file("x", 7_000_000))
        val second = group(file("c", 9_000_000), file("d", 8_000_000))
        assertEquals("a", first.recommended.track.id.value)
        val picked = picksAfterChoosing(emptySet(), first, TrackId("b"))

        // Read again after a rescan: the pick holds, and the group nobody touched takes its recommendation.
        val after = picksAfterScan(picked, listOf(first, second))
        assertEquals("b", chosenSurvivor(first, after).track.id.value)
        assertEquals("c", chosenSurvivor(second, after).track.id.value)
        // "Hide this copy" on another copy changes the group, not the pick.
        val smaller = group(file("a", 9_000_000), file("b", 8_000_000))
        assertEquals("b", chosenSurvivor(smaller, picksAfterScan(picked, listOf(smaller, second))).track.id.value)
        // Picking again in the group replaces the pick; a picked copy that is gone leaves the recommendation.
        assertEquals(setOf(TrackId("a")), picksAfterChoosing(picked, first, TrackId("a")))
        assertEquals(emptySet(), picksAfterScan(picked, listOf(second)))
        assertEquals("a", chosenSurvivor(group(file("a", 9_000_000), file("x", 7_000_000)), picksAfterScan(picked, listOf(second))).track.id.value)
    }

    @Test
    fun aScanOfTracksNotAllAnalysedDoesNotCallThemUnique() {
        // With nothing analysed yet the page said "every track sounds unique", and went on saying it.
        assertTrue(DuplicateScanCoverage(tracks = 3, analysed = 0).partial)
        assertTrue(DuplicateScanCoverage(tracks = 3, analysed = 2).partial)
        assertFalse(DuplicateScanCoverage(tracks = 3, analysed = 3).partial)
        assertFalse(DuplicateScanCoverage(tracks = 0, analysed = 0).partial)
    }

    @Test
    fun noTrackIsCalledUniqueBeforeTheLibraryIsRead() {
        fun view(
            library: LibraryReading,
            scanning: Boolean = false,
            scanFailed: Boolean = false,
            songs: Int = 3,
            groups: Int = 0,
            coverage: DuplicateScanCoverage = DuplicateScanCoverage(),
        ) = duplicatesView(library, scanning, scanFailed, songs, groups, coverage)
        assertEquals(DuplicatesView.SCANNING, view(LibraryReading.UNDER_WAY))
        assertEquals(DuplicatesView.SCANNING, view(LibraryReading.UNDER_WAY, scanning = true))
        // No library is coming: the page says so with a way to try again, and does not wait for ever.
        assertEquals(DuplicatesView.FAILED, view(LibraryReading.FAILED, scanning = true))

        assertEquals(DuplicatesView.SCANNING, view(LibraryReading.DONE, scanning = true))
        assertEquals(DuplicatesView.FAILED, view(LibraryReading.DONE, scanFailed = true))
        // Read and empty, as without access to the music: nothing was compared either.
        assertEquals(DuplicatesView.NO_SONGS, view(LibraryReading.DONE, songs = 0))
        assertEquals(DuplicatesView.NONE, view(LibraryReading.DONE, coverage = DuplicateScanCoverage(3, 3)))
        assertEquals(DuplicatesView.NONE_SO_FAR, view(LibraryReading.DONE, coverage = DuplicateScanCoverage(3, 2)))
        assertEquals(DuplicatesView.GROUPS, view(LibraryReading.DONE, groups = 1, coverage = DuplicateScanCoverage(3, 2)))
    }

    @Test
    fun aPartialScanIsMadeAgainOnceTheAnalysisHasEnded() {
        val partial = DuplicateScanCoverage(tracks = 3, analysed = 2)
        assertTrue(partial.scanAgain(analysisRanSince = true, analysisRunning = false, deciding = false))
        assertFalse(partial.scanAgain(analysisRanSince = true, analysisRunning = true, deciding = false))
        assertFalse(partial.scanAgain(analysisRanSince = true, analysisRunning = false, deciding = true))
        // A track the analysis failed on for good: no analysis has run since, so the page does not scan for ever.
        assertFalse(partial.scanAgain(analysisRanSince = false, analysisRunning = false, deciding = false))
        val whole = DuplicateScanCoverage(tracks = 3, analysed = 3)
        assertFalse(whole.scanAgain(analysisRanSince = true, analysisRunning = false, deciding = false))
    }

    @Test
    fun keepingTheRecommendedCopiesLeavesOutAGroupWhereAnotherCopyWasPicked() {
        // The button and its dialog promise the recommended copy; the groups were handed over with the picked one.
        fun file(id: String, bytes: Long) =
            TrackDescriptor(id = TrackId(id), durationMs = 200_000, sizeBytes = bytes, fileName = "$id.mp3")
        fun group(vararg files: TrackDescriptor) = describeDuplicateGroup(files.toList(), emptyMap(), emptySet(), emptyMap())
        val first = group(file("a", 9_000_000), file("b", 8_000_000))
        val second = group(file("c", 9_000_000), file("d", 8_000_000))
        val groups = listOf(first, second)
        fun kept(picks: Set<TrackId>) = recommendedMerges(groups, picks).map { (group, copy) -> group.key to copy.track.id.value }

        assertEquals(listOf(first.key to "a", second.key to "c"), kept(emptySet()))
        assertEquals(listOf(second.key to "c"), kept(setOf(TrackId("b"))))
        // The recommended copy picked by hand is still the recommended one.
        assertEquals(listOf(first.key to "a", second.key to "c"), kept(setOf(TrackId("a"))))
        assertEquals(emptyList(), kept(setOf(TrackId("b"), TrackId("d"))))
    }

    @Test
    fun copyCountsTheListensTheTrackPageShowsNotEveryStart() {
        // Issue #40: a file started 109 times, 17 of them skipped past, says 92 on its own page.
        fun file(id: String) = TrackDescriptor(
            id = TrackId(id),
            durationMs = 200_000,
            sizeBytes = 8_000_000,
            fileName = "$id.mp3",
            addedAtMs = 1_000,
        )
        fun started(times: Int, skipped: Int) = TrackStats(
            plays = times,
            completions = times - skipped,
            skips = skipped,
            totalPlayedMs = 0,
            lastPlayedAtMs = 0,
            listens = times - skipped,
        )
        val group = describeDuplicateGroup(
            group = listOf(file("original"), file("skipped-often"), file("heard")),
            stats = mapOf(
                TrackId("original") to started(times = 109, skipped = 17),
                TrackId("skipped-often") to started(times = 9, skipped = 7),
                TrackId("heard") to started(times = 5, skipped = 1),
            ),
            favorites = emptySet(),
            playlistCounts = emptyMap(),
        )
        assertEquals(listOf(92, 2, 4), group.copies.map { it.plays })

        // The same count breaks a tie between equal files: skipping a copy is not loving it.
        val equals = group.copies.filter { it.track.id.value != "original" }
        assertEquals("heard", recommendedCopy(equals).track.id.value)
    }

    @Test
    fun knownDurationsExcludeRecordingsThatCannotBeTheSameCopy() {
        val a = TrackId("a")
        val b = TrackId("b")
        val groups = audioDuplicateGroups(
            vectors = mapOf(a to unit(1f, 0f), b to unit(1f, 0f)),
            durationsMs = mapOf(a to 60_000L, b to 90_000L),
        )
        assertTrue(groups.isEmpty())
    }
}

internal class DuplicateMergeTest {

    private class MemoryPlaylistStore : PlaylistStore {
        var lines: List<String> = emptyList()
        override suspend fun read(): List<String> = lines
        override suspend fun write(lines: List<String>) { this.lines = lines }
    }

    private class MemoryFavoritesStore : FavoritesStore {
        var ids: List<String> = emptyList()
        override suspend fun read(): List<String> = ids
        override suspend fun write(ids: List<String>) { this.ids = ids }
    }

    private fun track(id: String) = TrackDescriptor(id = TrackId(id), title = id)

    private class MemoryHistoryStore : HistoryStore {
        val lines = mutableListOf<String>()
        override suspend fun append(line: String) { lines += line }
        override suspend fun readAll(): List<String> = lines.toList()
        override suspend fun clear() { lines.clear() }
    }

    private fun listen(id: String, startedAt: Long, completed: Boolean = true) = ListenEvent(
        trackId = TrackId(id),
        startedAtMs = startedAt,
        playedMs = if (completed) 200_000 else 10_000,
        trackDurationMs = 200_000,
        completed = completed,
        skipped = !completed,
    )

    private suspend fun historyOf(vararg events: ListenEvent): DefaultListeningHistory =
        DefaultListeningHistory(MemoryHistoryStore()).also { history -> events.forEach { history.record(it) } }

    @Test
    fun rejectedPlaylistCasAbortsBeforeFavoritesOrTracksAreRemoved() = runTest {
        val backingPlaylists = DefaultPlaylists(MemoryPlaylistStore())
        backingPlaylists.create("Mix", listOf(TrackId("duplicate")))
        val playlists = object : Playlists by backingPlaylists {
            override suspend fun replaceTracksIfUnchanged(
                id: String,
                expected: List<TrackId>,
                replacement: List<TrackId>,
                expectedAddedOrder: List<TrackId>?,
                replacementAddedOrder: List<TrackId>?,
            ): Boolean = false
        }
        val favorites = DefaultFavorites(MemoryFavoritesStore()).also {
            it.replace(listOf(TrackId("duplicate")))
        }
        val hidden = mutableListOf<TrackId>()
        val survivor = track("survivor")
        val history = historyOf(listen("duplicate", 1_000))
        var failure: Throwable? = null

        try {
            mergeDuplicateGroup(
                group = listOf(survivor, track("duplicate")),
                survivor = survivor,
                playlists = playlists,
                favorites = favorites,
                history = history,
                onHideTrack = { hidden += it.id },
            )
        } catch (problem: Throwable) {
            failure = problem
        }

        assertIs<IllegalStateException>(failure)
        assertEquals(listOf(TrackId("duplicate")), favorites.all())
        assertTrue(hidden.isEmpty())
        // A refused merge leaves every copy with its own listens.
        assertEquals(setOf(TrackId("duplicate")), history.stats().keys)
    }

    @Test
    fun rejectedFavoritesCasAbortsBeforeTracksAreRemoved() = runTest {
        val playlists = DefaultPlaylists(MemoryPlaylistStore())
        val created = playlists.create("Mix", listOf(TrackId("duplicate")))
        val backingFavorites = DefaultFavorites(MemoryFavoritesStore()).also {
            it.replace(listOf(TrackId("duplicate")))
        }
        val favorites = object : Favorites by backingFavorites {
            override suspend fun replaceIfUnchanged(
                expected: List<TrackId>,
                replacement: List<TrackId>,
            ): Boolean = false
        }
        val hidden = mutableListOf<TrackId>()
        val survivor = track("survivor")
        val history = historyOf(listen("duplicate", 1_000))
        var failure: Throwable? = null

        try {
            mergeDuplicateGroup(
                group = listOf(survivor, track("duplicate")),
                survivor = survivor,
                playlists = playlists,
                favorites = favorites,
                history = history,
                onHideTrack = { hidden += it.id },
            )
        } catch (problem: Throwable) {
            failure = problem
        }

        assertIs<IllegalStateException>(failure)
        assertEquals(listOf("survivor"), playlists.all().single { it.id == created.id }.trackIds)
        assertEquals(listOf(TrackId("duplicate")), backingFavorites.all())
        assertTrue(hidden.isEmpty())
        assertEquals(setOf(TrackId("duplicate")), history.stats().keys)
    }

    @Test
    fun successfulMergeRewritesReferencesBeforeHidingLosers() = runTest {
        val playlists = DefaultPlaylists(MemoryPlaylistStore())
        val created = playlists.create(
            "Mix",
            listOf(TrackId("before"), TrackId("duplicate"), TrackId("survivor")),
        )
        val favorites = DefaultFavorites(MemoryFavoritesStore()).also {
            it.replace(listOf(TrackId("duplicate")))
        }
        val survivor = track("survivor")
        val hidden = mutableListOf<TrackId>()
        // Issue #40: thirty plays of the kept copy and fifteen of the copy that goes make forty-five.
        val log = List(30) { listen("survivor", 1_000L + it) } +
            List(15) { listen("duplicate", 5_000L + it, completed = it < 10) } +
            listen("before", 9_000)
        val history = historyOf(*log.toTypedArray())

        val moved = mergeDuplicateGroup(
            group = listOf(survivor, track("duplicate")),
            survivor = survivor,
            playlists = playlists,
            favorites = favorites,
            history = history,
            onHideTrack = { loser ->
                assertEquals(listOf("before", "survivor"), playlists.all().single { it.id == created.id }.trackIds)
                assertEquals(listOf(TrackId("survivor")), favorites.all())
                // The listens are the survivor's before the copy goes.
                assertEquals(setOf(TrackId("survivor"), TrackId("before")), history.stats().keys)
                hidden += loser.id
            },
        )

        assertEquals(listOf(TrackId("duplicate")), hidden)
        assertEquals(15, moved)
        val kept = history.stats().getValue(TrackId("survivor"))
        assertEquals(45, kept.plays)
        assertEquals(40, kept.completions)
        assertEquals(5, kept.skips)
        assertEquals(5_014, kept.lastPlayedAtMs)
        // Every listen keeps its own time and length, in the order it was recorded.
        val expected = log.map { if (it.trackId.value == "duplicate") it.copy(trackId = TrackId("survivor")) else it }
        assertEquals(expected, history.allEvents())
        assertEquals(1, history.stats().getValue(TrackId("before")).plays)
    }

    @Test
    fun aMergeTakenUpAgainMovesNoListenTwice() = runTest {
        val playlists = DefaultPlaylists(MemoryPlaylistStore())
        val favorites = DefaultFavorites(MemoryFavoritesStore())
        val survivor = track("survivor")
        val history = historyOf(listen("survivor", 1_000), listen("duplicate", 2_000))
        val group = listOf(survivor, track("duplicate"))

        // The first try got as far as the listens and then could not hide the copy.
        assertFailsWith<IllegalStateException> {
            mergeDuplicateGroup(group, survivor, playlists, favorites, history, onHideTrack = { error("could not hide") })
        }
        val after = history.allEvents()
        assertEquals(listOf("survivor", "survivor"), after.map { it.trackId.value })

        assertEquals(0, mergeDuplicateGroup(group, survivor, playlists, favorites, history, onHideTrack = {}))
        assertEquals(after, history.allEvents())
        assertEquals(2, history.stats().getValue(TrackId("survivor")).plays)
    }

    @Test
    fun aHistoryThatCannotBeWrittenStopsTheMergeBeforeAnyCopyGoes() = runTest {
        val playlists = DefaultPlaylists(MemoryPlaylistStore())
        val favorites = DefaultFavorites(MemoryFavoritesStore())
        val survivor = track("survivor")
        val backing = historyOf(listen("duplicate", 2_000))
        val history = object : ListeningHistory by backing {
            override suspend fun merge(
                imported: List<ListenEvent>,
                maxEvents: Int,
                combine: (existing: List<ListenEvent>, imported: List<ListenEvent>) -> List<ListenEvent>,
            ): Int = error("disk unavailable")
        }
        val hidden = mutableListOf<TrackId>()

        assertFailsWith<IllegalStateException> {
            mergeDuplicateGroup(
                listOf(survivor, track("duplicate")), survivor, playlists, favorites, history,
                onHideTrack = { hidden += it.id },
            )
        }
        assertTrue(hidden.isEmpty())
        assertEquals(setOf(TrackId("duplicate")), backing.stats().keys)
    }
}

internal class MergedMembershipTest {

    private fun id(value: String) = io.github.nikitasud.latentjam.smart.TrackId(value)

    @kotlin.test.Test
    fun duplicatesBecomeTheSurvivorInPlaceAndRepeatsCollapse() {
        val merged = mergedMembership(
            current = listOf(id("a"), id("dup1"), id("b"), id("dup2"), id("keep")),
            duplicates = setOf(id("dup1"), id("dup2")),
            survivor = id("keep"),
        )
        // dup1 becomes the surviving row at its original position; the later copies collapse.
        assertEquals(listOf(id("a"), id("keep"), id("b")), merged)
    }

    @kotlin.test.Test
    fun listsWithoutTheGroupNeedNoWrite() {
        assertNull(
            mergedMembership(
                current = listOf(id("a"), id("b")),
                duplicates = setOf(id("dup")),
                survivor = id("keep"),
            ),
        )
    }

    @kotlin.test.Test
    fun survivorAlreadyFirstMeansTheDuplicateRowSimplyDrops() {
        val merged = mergedMembership(
            current = listOf(id("keep"), id("a"), id("dup")),
            duplicates = setOf(id("dup")),
            survivor = id("keep"),
        )
        assertEquals(listOf(id("keep"), id("a")), merged)
    }
}
