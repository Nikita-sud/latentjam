/*
 * Copyright (c) 2026 LatentJam Project
 * SPDX-License-Identifier: Apache-2.0
 */
package io.github.nikitasud.latentjam.app

import io.github.nikitasud.latentjam.library.SupersededTrack
import io.github.nikitasud.latentjam.smart.TrackDescriptor
import io.github.nikitasud.latentjam.smart.TrackId
import kotlinx.coroutines.test.runTest
import kotlin.test.Test
import kotlin.test.assertEquals
import kotlin.test.assertFalse
import kotlin.test.assertTrue

internal class DuplicateMergesTest {

    private fun id(value: String) = TrackId(value)

    private fun merged(vararg pairs: Pair<String, String>) = pairs.map { (copy, survivor) -> id(copy) to id(survivor) }

    @Test
    fun aMergedCopyStandsAsTheTrackItWentInto() {
        val map = DuplicateMerges.decode(DuplicateMerges.remember(null, merged("copy" to "kept")))
        assertEquals(id("kept"), map.survivorOf(id("copy")))
        assertEquals(id("kept"), map.survivorOf(id("kept")))
        assertEquals(id("other"), map.survivorOf(id("other")))
    }

    @Test
    fun aChainOfMergesLeadsToTheLastSurvivor() {
        // a went into b, and later b itself went into c: a listen of a is c's now.
        val first = DuplicateMerges.remember(null, merged("a" to "b"))
        val map = DuplicateMerges.decode(DuplicateMerges.remember(first, merged("b" to "c")))
        assertEquals(id("c"), map.survivorOf(id("a")))
        assertEquals(id("c"), map.survivorOf(id("b")))
        assertEquals(2, map.size)
    }

    @Test
    fun aCopyShownAgainIsItselfAgain() {
        val stored = DuplicateMerges.remember(null, merged("a" to "b", "b" to "c", "x" to "y"))
        // The listener un-hid b: it is a track of its own again, and a, merged into it, stays with it.
        val map = DuplicateMerges.decode(DuplicateMerges.forget(stored, setOf(id("b"))))
        assertEquals(id("b"), map.survivorOf(id("b")))
        assertEquals(id("b"), map.survivorOf(id("a")))
        assertEquals(id("y"), map.survivorOf(id("x")))
        // Before the store has dropped it: whoever knows b is shown reads the same.
        val early = DuplicateMerges.decode(stored)
        assertEquals(id("b"), early.survivorOf(id("a")) { it == id("b") })
        assertEquals(id("b"), early.survivorOf(id("b")) { it == id("b") })
        // Nothing to drop leaves the payload as it was.
        assertEquals(stored, DuplicateMerges.forget(stored, setOf(id("c"), id("nobody"))))
    }

    @Test
    fun aSongUnderAnotherIdIsFollowedLikeAMergeAndToldFromOne() {
        val stored = DuplicateMerges.rememberSuperseded(null, merged("old" to "new"))
        val map = DuplicateMerges.decode(stored)
        assertEquals(id("new"), map.survivorOf(id("old")))
        assertEquals(listOf(id("new")), map.takersOf(id("old")))
        assertFalse(map.mergedInto(id("old"), id("new")))
        // Read and written again, and beside a merge stored later, it is what it was.
        val beside = DuplicateMerges.remember(stored, merged("a" to "b"))
        assertFalse(DuplicateMerges.decode(beside).mergedInto(id("old"), id("new")))
        assertTrue(DuplicateMerges.decode(beside).mergedInto(id("a"), id("b")))
        // Release 0.9.9 reads the lines it knows and skips any other.
        assertEquals("k1|\ns1|${hex("old")}|${hex("new")}\nm1|${hex("a")}|${hex("b")}", beside)
    }

    @Test
    fun whatAnEarlierReleaseWroteForAFollowedSongIsToldFromAMergeOnce() = runTest {
        val settings = MergeSettings()
        fun line(copy: String, kept: String) = "m1|${hex(copy)}|${hex(kept)}"
        // "old" was followed to "new", and from there to "newer"; "a" was merged into "b"; "h" was merged and is hidden.
        val stored = listOf(line("old", "new"), line("a", "b"), line("h", "k")).joinToString("\n")
        settings.writeDuplicateMergesPayload(stored)
        val followed = listOf(
            SupersededTrack(id("old"), id("new")), SupersededTrack(id("new"), id("newer")),
            SupersededTrack(id("a"), id("other")), SupersededTrack(id("h"), id("k")),
        )
        DuplicateMerges.tellApartIn(settings, { null }) { emptySet() }
        assertEquals(stored, settings.readDuplicateMergesPayload())
        DuplicateMerges.tellApartIn(settings, { followed }) { setOf(id("h")) }
        val map = DuplicateMerges.read(settings)
        assertFalse(map.mergedInto(id("old"), id("new")))
        assertTrue(map.mergedInto(id("a"), id("b")))
        assertTrue(map.mergedInto(id("h"), id("k")))
        // Once: a merge made from now on is one, whatever became of its files.
        DuplicateMerges.rememberIn(settings, merged("x" to "y"))
        DuplicateMerges.tellApartIn(settings, { listOf(SupersededTrack(id("x"), id("y"))) }) { emptySet() }
        assertTrue(DuplicateMerges.read(settings).mergedInto(id("x"), id("y")))
    }

    @Test
    fun aSongUnderAnotherIdThatIsThenMergedIsAMergedCopy() {
        // The listener merged the song's track of now into another one.
        val moved = DuplicateMerges.rememberSuperseded(null, merged("old" to "new"))
        val later = DuplicateMerges.decode(DuplicateMerges.remember(moved, merged("new" to "kept")))
        assertEquals(id("kept"), later.survivorOf(id("old")))
        assertTrue(later.mergedInto(id("old"), id("kept")))
        // Merged into the very track that stands for it, in either order.
        val after = DuplicateMerges.decode(DuplicateMerges.remember(moved, merged("old" to "new")))
        assertTrue(after.mergedInto(id("old"), id("new")))
        val before = DuplicateMerges.remember(null, merged("old" to "new"))
        assertEquals(before, DuplicateMerges.rememberSuperseded(before, merged("old" to "new")))
        // The track it was merged into has another id now: still a merged copy.
        val on = DuplicateMerges.decode(DuplicateMerges.rememberSuperseded(before, merged("new" to "newer")))
        assertTrue(on.mergedInto(id("old"), id("newer")))
        assertFalse(on.mergedInto(id("new"), id("newer")))
        assertFalse(on.mergedInto(id("other"), id("newer")))
    }

    @Test
    fun aHiddenCopyWhoseFileHasAnotherIdNowStillLeadsToTheTrackItWasMergedInto() = runTest {
        val settings = MergeSettings()
        DuplicateMerges.rememberIn(settings, merged("copy" to "kept"))
        // The whole library is numbered anew: the hidden copy, and the track it went into.
        DuplicateMerges.supersededIn(settings, merged("copy" to "copy2", "kept" to "kept2")) { setOf(id("copy2")) }
        for (one in listOf("copy", "copy2", "kept")) {
            assertEquals(id("kept2"), DuplicateMerges.read(settings).survivorOf(id(one)), one)
        }
        assertTrue(DuplicateMerges.read(settings).mergedInto(id("copy2"), id("kept2")))
        // Told of the same again (the app ended before the library knew), nothing changes.
        val stored = settings.readDuplicateMergesPayload()
        DuplicateMerges.supersededIn(settings, merged("copy" to "copy2", "kept" to "kept2")) { setOf(id("copy2")) }
        assertEquals(stored, settings.readDuplicateMergesPayload())
        // And once more under another id.
        DuplicateMerges.supersededIn(settings, merged("copy2" to "copy3")) { setOf(id("copy3")) }
        assertEquals(id("kept2"), DuplicateMerges.read(settings).survivorOf(id("copy")))
        assertEquals(id("kept2"), DuplicateMerges.read(settings).survivorOf(id("copy3")))
        // Shown again it is a track of its own, for what names it by its first id too.
        val shown = listOf(TrackDescriptor(id = id("copy3")))
        DuplicateMerges.forgetShownIn(settings, shown, hidden = { emptySet() }, gone = { emptySet() })
        assertEquals(id("copy3"), DuplicateMerges.read(settings).survivorOf(id("copy3")))
        assertEquals(id("copy3"), DuplicateMerges.read(settings).survivorOf(id("copy")))
    }

    @Test
    fun aMergedCopyFollowedToATrackThatIsShownStopsThere() = runTest {
        // The merge deleted the copy's file, and another file of it, which the library shows, took its place.
        val settings = MergeSettings()
        DuplicateMerges.rememberIn(settings, merged("copy" to "kept"))
        DuplicateMerges.supersededIn(settings, merged("copy" to "copy2")) { emptySet() }
        assertEquals(id("copy2"), DuplicateMerges.read(settings).survivorOf(id("copy")))
        assertEquals(id("copy2"), DuplicateMerges.read(settings).survivorOf(id("copy2")))
    }

    @Test
    fun aMergeNeverClosesACircle() {
        // b went into a; b came back, the store had not heard of it yet, and now a goes into b.
        val first = DuplicateMerges.remember(null, merged("b" to "a"))
        val map = DuplicateMerges.decode(DuplicateMerges.remember(first, merged("a" to "b")))
        assertEquals(id("b"), map.survivorOf(id("a")))
        assertEquals(id("b"), map.survivorOf(id("b")))
        // A track is never merged into itself.
        assertTrue(DuplicateMerges.decode(DuplicateMerges.remember(null, merged("a" to "a"))).isEmpty())
        // A payload that holds a circle all the same (damaged, edited) ends: each track is itself.
        val circle = DuplicateMerges.decode("m1|${hex("a")}|${hex("b")}\nm1|${hex("b")}|${hex("a")}")
        assertEquals(id("a"), circle.survivorOf(id("a")))
        assertEquals(id("b"), circle.survivorOf(id("b")))
    }

    @Test
    fun thePayloadRoundTripsAnyIdAndKeepsTheNewestMerges() {
        val odd = "file:\nКИНО|1"
        val stored = DuplicateMerges.remember(null, merged(odd to "kept\t2"))
        assertEquals(id("kept\t2"), DuplicateMerges.decode(stored).survivorOf(id(odd)))
        // Decoded and written again, it is the same payload.
        assertEquals(stored, DuplicateMerges.remember(stored, emptyList()))

        // Bounded: past the limit the oldest merges leave first.
        val many = List(DuplicateMerges.MAX_MERGES + 10) { "copy$it" to "kept$it" }
        val bounded = DuplicateMerges.decode(DuplicateMerges.remember(null, merged(*many.toTypedArray())))
        assertEquals(DuplicateMerges.MAX_MERGES, bounded.size)
        assertEquals(id("copy9"), bounded.survivorOf(id("copy9")))
        assertEquals(id("kept10"), bounded.survivorOf(id("copy10")))
        val last = DuplicateMerges.MAX_MERGES + 9
        assertEquals(id("kept$last"), bounded.survivorOf(id("copy$last")))
        // A copy merged again moves to the newest end instead of being counted twice.
        val again = DuplicateMerges.decode(DuplicateMerges.remember(stored, merged(odd to "elsewhere")))
        assertEquals(1, again.size)
        assertEquals(id("elsewhere"), again.survivorOf(id(odd)))
    }

    @Test
    fun aBigFolderMovedDoesNotPushOutWhatTheListenerMerged() {
        val before = DuplicateMerges.remember(null, merged("copy" to "kept"))
        // The kept song moved with the rest, and it was the first of them.
        val moved = listOf("kept" to "kept2") + List(DuplicateMerges.MAX_MERGES + 50) { "old$it" to "new$it" }
        val after = DuplicateMerges.decode(DuplicateMerges.rememberSuperseded(before, merged(*moved.toTypedArray())))
        assertEquals(DuplicateMerges.MAX_MERGES, after.size)
        assertEquals(id("kept2"), after.survivorOf(id("copy")))
        assertTrue(after.mergedInto(id("copy"), id("kept2")))
        val last = DuplicateMerges.MAX_MERGES + 49
        assertEquals(id("new$last"), after.survivorOf(id("old$last")))
    }

    @Test
    fun aDamagedPayloadReadsAsEmpty() {
        for (damaged in listOf("", "garbage", "m1|zz|61", "m1|61", "m1|61|62|63", "m2|61|62", "m1||", "m1|6|62")) {
            assertTrue(DuplicateMerges.decode(damaged).isEmpty(), damaged)
        }
        assertTrue(DuplicateMerges.decode(null).isEmpty())
        // A damaged line costs that line only.
        val mixed = DuplicateMerges.decode("garbage\nm1|${hex("a")}|${hex("b")}\nm1|zz|zz")
        assertEquals(1, mixed.size)
        assertEquals(id("b"), mixed.survivorOf(id("a")))
    }

    @Test
    fun aRestoredListHoldsTheSurvivorOnceWhereACopyStood() {
        val map = DuplicateMerges.decode(DuplicateMerges.remember(null, merged("copy" to "kept", "copy2" to "kept")))
        val survivorOf = { track: TrackId -> map.survivorOf(track) }
        fun ids(vararg values: String) = values.map(::id)
        // The copy alone becomes the survivor, in its place.
        assertEquals(ids("x", "kept", "y"), ids("x", "copy", "y").withMergedCopies(survivorOf))
        // Beside the survivor it collapses into it, wherever the survivor stands.
        assertEquals(ids("x", "kept"), ids("copy", "x", "kept").withMergedCopies(survivorOf))
        assertEquals(ids("kept", "x"), ids("copy", "copy2", "x").withMergedCopies(survivorOf))
        // A list that names no copy is left alone, rows it holds twice included.
        val untouched = ids("x", "kept", "x")
        assertTrue(untouched.withMergedCopies(survivorOf) === untouched)
        assertEquals(ids("x", "kept", "x"), ids("x", "copy", "x").withMergedCopies(survivorOf))
    }

    @Test
    fun aDeletedCopyKeepsItsMergeThoughTheLibraryWasReadWhileTheSystemAsked() = runTest {
        val settings = MergeSettings()
        val library = listOf("gone", "spared", "kept").map { TrackDescriptor(id = id(it), title = it) }
        DuplicateMerges.rememberIn(settings, merged("gone" to "kept", "spared" to "kept"), deleting = true)
        // The system's prompt is up: both copies are listed, neither is hidden and both files are there.
        DuplicateMerges.forgetShownIn(settings, library, hidden = { emptySet() }, gone = { emptySet() })
        assertEquals(id("gone"), DuplicateMerges.read(settings).survivorOf(id("gone")))

        DuplicateMerges.deletionEndedIn(settings, setOf(id("gone"), id("spared")), setOf(id("gone")))
        assertEquals(id("kept"), DuplicateMerges.read(settings).survivorOf(id("gone")))
        assertEquals(id("spared"), DuplicateMerges.read(settings).survivorOf(id("spared")))

        // The copy that was spared is a track of its own: deleted later, it went nowhere.
        DuplicateMerges.deletionEndedIn(settings, setOf(id("spared")), setOf(id("spared")))
        assertEquals(id("spared"), DuplicateMerges.read(settings).survivorOf(id("spared")))
    }

    @Test
    fun aSongDeletedInTheAppTakesTheMergesIntoItAlong() {
        val merged = DuplicateMerges.remember(null, listOf(id("copy") to id("kept"), id("other") to id("stays")))
        val after = DuplicateMerges.decode(DuplicateMerges.forgetInto(merged, setOf(id("kept"))))
        assertEquals(id("copy"), after.survivorOf(id("copy")))
        assertEquals(id("stays"), after.survivorOf(id("other")))
        // A copy that is deleted is no such song, and neither is one song under another id.
        assertEquals(merged, DuplicateMerges.forgetInto(merged, setOf(id("copy"))))
        val moved = DuplicateMerges.rememberSuperseded(null, listOf(id("old") to id("new")))
        assertEquals(moved, DuplicateMerges.forgetInto(moved, setOf(id("new"))))
    }

    @Test
    fun aDeletionThatEndsLeavesTheMergesOfTheOthersUnderWay() = runTest {
        // One merge waits for the system's answer; another, and a song that no merge named, are deleted meanwhile.
        val settings = MergeSettings()
        val library = listOf("one", "two", "other", "kept").map { TrackDescriptor(id = id(it), title = it) }
        DuplicateMerges.rememberIn(settings, merged("one" to "kept"), deleting = true)
        DuplicateMerges.rememberIn(settings, merged("two" to "kept"), deleting = true)
        DuplicateMerges.forgetShownIn(settings, library, hidden = { emptySet() }, gone = { emptySet() })

        for (copy in listOf("other", "two", "one")) {
            DuplicateMerges.deletionEndedIn(settings, setOf(id(copy)), setOf(id(copy)))
        }
        assertEquals(id("kept"), DuplicateMerges.read(settings).survivorOf(id("one")))
        assertEquals(id("kept"), DuplicateMerges.read(settings).survivorOf(id("two")))
    }

    @Test
    fun copiesMergedEarlierIntoADeletedCopyFollowItToTheTrackKeptNow() = runTest {
        val settings = MergeSettings()
        DuplicateMerges.rememberIn(settings, merged("early" to "copy"))
        DuplicateMerges.rememberIn(settings, merged("copy" to "kept"), deleting = true)
        // The library is looked at while the system asks: the copy is still a track of it.
        val library = listOf("copy", "kept").map { TrackDescriptor(id = id(it), title = it) }
        DuplicateMerges.forgetShownIn(settings, library, hidden = { setOf(id("early")) }, gone = { emptySet() })
        DuplicateMerges.deletionEndedIn(settings, setOf(id("copy")), setOf(id("copy")))
        assertEquals(id("kept"), DuplicateMerges.read(settings).survivorOf(id("early")))

        DuplicateMerges.deletionEndedIn(settings, setOf(id("kept")), setOf(id("kept")))
        assertEquals(id("early"), DuplicateMerges.read(settings).survivorOf(id("early")))
    }

    @Test
    fun aCopyWhoseFileIsNotDeletedAfterAllStandsForItself() = runTest {
        val settings = MergeSettings()
        DuplicateMerges.rememberIn(settings, merged("one" to "kept"))
        DuplicateMerges.rememberIn(settings, merged("two" to "kept"), deleting = true)
        DuplicateMerges.stayedIn(settings, setOf(id("two")))
        assertEquals(id("two"), DuplicateMerges.standingFor(settings, id("two")))
        // Asked for, and the file could not be deleted.
        DuplicateMerges.rememberIn(settings, merged("two" to "kept"), deleting = true)
        DuplicateMerges.deletionEndedIn(settings, setOf(id("two")), emptySet())
        assertEquals(id("two"), DuplicateMerges.standingFor(settings, id("two")))
        assertEquals(id("kept"), DuplicateMerges.standingFor(settings, id("one")))
    }

    private class MergeSettings : AppSettings by GenreEnrichmentTest.MemorySettings() {
        private var payload: String? = null
        override fun readDuplicateMergesPayload(): String? = payload
        override fun writeDuplicateMergesPayload(payload: String) {
            this.payload = payload
        }
    }

    private fun hex(value: String): String = value.encodeToByteArray().joinToString("") {
        (it.toInt() and 0xff).toString(16).padStart(2, '0')
    }
}
