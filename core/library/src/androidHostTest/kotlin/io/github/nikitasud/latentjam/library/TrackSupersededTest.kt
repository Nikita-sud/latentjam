/*
 * Copyright (c) 2026 LatentJam Project
 * SPDX-License-Identifier: Apache-2.0
 */
package io.github.nikitasud.latentjam.library

import io.github.nikitasud.latentjam.library.tags.TrackIdentityTags
import io.github.nikitasud.latentjam.smart.TrackDescriptor
import io.github.nikitasud.latentjam.smart.TrackId
import java.io.IOException
import kotlin.test.Test
import kotlin.test.assertEquals
import kotlin.test.assertFailsWith
import kotlin.test.assertFalse
import kotlin.test.assertTrue

/**
 * Issue #17, the other half: a file is moved by copying it and deleting the original, and the app scans in
 * between. The copy is then a track of its own, and no row changes hands when the original goes. The registry says
 * that the track that went is superseded by the copy, and the app moves what it kept for it.
 *
 * Only a move is followed: the copy was first seen after the original, and not long before the original went. Two
 * copies a listener keeps are two tracks, whichever of them is deleted one day.
 */
internal class TrackSupersededTest {
    private val untagged = TrackIdentityTags()
    private val tagged = TrackIdentityTags("7058f71b-a82e-32b4-99fd-15a408ecb732", "b1a9c0e9-d987-4042-ae91-78d6a3267d69")
    private fun track(id: String, revision: String = "v1") = identityTrack(id, revision)
    private fun pair(gone: String, successor: String) = SupersededTrack(TrackId(gone), TrackId(successor))

    private fun IdentityFixture.copy(of: TrackDescriptor, vararg copies: String) {
        val original = IdentityFixture.ownMark(of)
        val before = marker
        marker = { if (it.id.value in copies) original else before(it) }
    }

    /**
     * The original at row 10 and, first seen a day later, its copy at row 20, both scanned and read: two tracks, as
     * in 0.9.6. A further day has passed since.
     */
    private fun bothSeen(
        tags: TrackIdentityTags = untagged,
        copy: TrackDescriptor = track("20"),
        trashVisible: Boolean = true,
    ) = IdentityFixture(tags, trashVisible).also { f ->
        f.scan(track("10")); f.remember()
        f.later(days = 1)
        f.copy(of = track("10"), "20")
        assertEquals(listOf(TrackId("10"), TrackId("20")), f.scan(track("10"), copy).map { it.id })
        f.remember()
        f.later(days = 1)
    }

    /** A registry as 0.9.6 left it: [rows], all read, with [tags]. No time is on record for any of them. */
    private fun from096(tags: TrackIdentityTags, vararg rows: String) = IdentityFixture(tags).also { f ->
        val v1 = Revision.of("v1")
        f.disk.payload = Registry096.write(rows.map { Registry096.Entry(it, it, "external_primary", "m4a", 180_000, v1, v1, tags) })
        f.restart()
    }

    @Test fun theCopySeenAfterTheOriginalWhichThenGoesIsOnePairUntilItIsAcknowledged() {
        val f = bothSeen()
        assertEquals(emptyList(), f.registry.superseded())
        val reads = f.reads
        assertTrue(f.registry.needsRelocationProbe(listOf(track("20"))))
        // No row changes hands: the copy keeps the id it was given.
        assertEquals(listOf(TrackId("20")), f.scan(track("20")).map { it.id })
        assertEquals(reads, f.reads, "what the registry holds is enough: no file is opened")
        assertEquals(listOf(pair("10", "20")), f.registry.superseded())
        assertEquals(mapOf(("10" to "20") to false), f.pairLines())
        // Asked about one pair, the registry says the same as in the whole list.
        val others = listOf(pair("10", "30"), pair("20", "10"), pair("99", "20"))
        assertEquals(listOf(pair("10", "20")), f.registry.stillSuperseded(others + pair("10", "20")))
        // Said again for as long as nobody acted on it: by the next call, after the next scan, after the process died.
        assertEquals(listOf(pair("10", "20")), f.registry.superseded())
        f.scan(track("20"))
        assertEquals(listOf(pair("10", "20")), f.registry.superseded())
        f.restart()
        assertEquals(listOf(pair("10", "20")), f.registry.superseded())
        f.scan(track("20"))
        assertEquals(listOf(pair("10", "20")), f.registry.superseded())
        // And never after.
        f.forget("10")
        assertEquals(emptyList(), f.registry.superseded())
        assertEquals(emptyList(), f.registry.stillSuperseded(listOf(pair("10", "20"))))
        assertEquals(mapOf(("10" to "20") to true), f.pairLines())
        f.scan(track("20"))
        assertEquals(emptyList(), f.registry.superseded())
        f.restart()
        assertEquals(emptyList(), f.registry.superseded())
        f.scan(track("20")); f.remember()
        assertEquals(emptyList(), f.registry.superseded())
        assertFalse(f.registry.needsRelocationProbe(listOf(track("20"))), "nothing is left to look for")
    }

    @Test fun theRegistryOfALibraryWithPairsIsExactlyWhat096Writes() {
        // The pair is kept beside the registry. The track that went stays in it as 0.9.6 would have left it: an
        // entry whose row is not there, with its row number, its revision and what was read of it.
        val v1 = Revision.of("v1")
        val as096 = Registry096.write(listOf(
            Registry096.Entry("10", "10", "external_primary", "m4a", 180_000, v1, v1, tagged),
            Registry096.Entry("20", "20", "external_primary", "m4a", 180_000, v1, v1, tagged),
        ))
        val f = bothSeen(tags = tagged)
        assertEquals(as096, f.disk.payload)
        f.scan(track("20"))
        assertEquals(listOf(pair("10", "20")), f.registry.superseded())
        assertEquals(as096, f.disk.payload, "a pair that waits")
        f.forget("10")
        f.scan(track("20")); f.remember()
        assertEquals(as096, f.disk.payload, "a pair the app was told of")
        assertEquals(as096, Registry096.rewritten(f.disk.payload!!))
    }

    @Test fun aStayOn096KeepsThePairs() {
        // 0.9.6 reads the registry, writes it back, and does not know the file beside it.
        val f = bothSeen()
        f.scan(track("20"))
        f.disk.payload = Registry096.rewritten(f.disk.payload!!)
        f.restart()
        assertEquals(listOf(pair("10", "20")), f.registry.superseded())
        f.forget("10")
        f.disk.payload = Registry096.rewritten(f.disk.payload!!)
        f.restart()
        assertEquals(emptyList(), f.registry.superseded())
        assertEquals(listOf(TrackId("20")), f.scan(track("20")).map { it.id })
    }

    @Test fun twoCopiesTheListenerKeepsAreTwoTracksWhicheverIsDeleted() {
        // Registered in one scan: neither was seen after the other.
        for (deleted in listOf("10", "11")) {
            val f = IdentityFixture(untagged)
            f.copy(of = track("10"), "11")
            f.scan(track("10"), track("11")); f.remember()
            f.later(days = 2)
            val stays = track(if (deleted == "10") "11" else "10")
            assertFalse(f.registry.needsRelocationProbe(listOf(stays)), "deleted: $deleted")
            f.scan(stays)
            assertEquals(emptyList(), f.registry.superseded(), "deleted: $deleted")
            assertEquals(emptyMap(), f.pairLines())
        }
    }

    @Test fun theNewerCopyDeletedIsNotSuperseded() {
        // The listener made a copy and deleted the copy: nothing moved anywhere.
        val f = bothSeen()
        assertFalse(f.registry.needsRelocationProbe(listOf(track("10"))))
        f.scan(track("10"))
        assertEquals(emptyList(), f.registry.superseded())
        // And the track that stays is the track it was.
        assertEquals(listOf(TrackId("10")), f.scan(track("10")).map { it.id })
    }

    @Test fun aCopyOlderThanTheWindowIsASecondCopyAndNotAMoveInProgress() {
        fun copyAged(days: Int, ms: Long = 0) = IdentityFixture(untagged).also { f ->
            f.scan(track("10")); f.remember()
            f.later(days = 1)
            f.copy(of = track("10"), "20")
            f.scan(track("10"), track("20")); f.remember()
            f.later(days = days, ms = ms)
        }
        assertEquals(30 * IdentityFixture.DAY_MS, SUPERSEDING_WINDOW_MS)
        // Thirty days to the millisecond is still a move.
        val within = copyAged(days = 30)
        assertTrue(within.registry.needsRelocationProbe(listOf(track("20"))))
        within.scan(track("20"))
        assertEquals(listOf(pair("10", "20")), within.registry.superseded())
        // A millisecond more is not, at this scan or at any later one.
        val past = copyAged(days = 30, ms = 1)
        assertFalse(past.registry.needsRelocationProbe(listOf(track("20"))))
        past.scan(track("20"))
        assertEquals(emptyList(), past.registry.superseded())
        past.later(days = 400)
        assertFalse(past.registry.needsRelocationProbe(listOf(track("20"))))
        past.scan(track("20"))
        assertEquals(emptyList(), past.registry.superseded())
        // A clock that went back says nothing of how old the copy is.
        val back = copyAged(days = -3)
        assertFalse(back.registry.needsRelocationProbe(listOf(track("20"))))
        back.scan(track("20"))
        assertEquals(emptyList(), back.registry.superseded())
    }

    @Test fun theWindowRunsToTheDayTheOriginalLeftTheLibraryNotToTheDayItsFileIsGone() {
        // Deleted on the phone, the original lies in the system's trash for thirty days: an audio row still, and so
        // not gone. When the trash lets go the copy is thirty days older, and it is the same move.
        val f = bothSeen()
        f.scan(track("20"), present = setOf("10", "20"))
        assertEquals(emptyList(), f.registry.superseded())
        assertEquals(mapOf("10" to f.now.toString(), "20" to ""), f.left())
        f.later(days = 30)
        f.restart()
        assertTrue(f.registry.needsRelocationProbe(listOf(track("20"))))
        f.scan(track("20"))
        assertEquals(listOf(pair("10", "20")), f.registry.superseded())
        // A row that is in the library again has not left it: the time is the one of its last leaving.
        val g = bothSeen()
        g.scan(track("20"), present = setOf("10", "20"))
        g.scan(track("10"), track("20"))
        assertEquals(mapOf("10" to "", "20" to ""), g.left())
        g.later(days = 30)
        assertFalse(g.registry.needsRelocationProbe(listOf(track("20"))))
        g.scan(track("20"))
        assertEquals(emptyList(), g.registry.superseded())
    }

    @Test fun aCopyFirstSeenWhileTheOriginalLayInTheTrashIsItsSuccessor() {
        fun copiedAfter(days: Int) = IdentityFixture(untagged).also { f ->
            f.scan(track("10")); f.remember()
            f.later(days = 1)
            // In the trash: out of the library, and an audio row still.
            f.scan(present = setOf("10"))
            f.later(days = days)
            f.copy(of = track("10"), "20")
            assertEquals(TrackId("20"), f.scan(track("20"), present = setOf("10", "20")).single().id)
            f.remember()
            f.later(days = 1)
        }
        val soon = copiedAfter(days = 2)
        assertTrue(soon.registry.needsRelocationProbe(listOf(track("20"))))
        soon.scan(track("20"))
        assertEquals(listOf(pair("10", "20")), soon.registry.superseded())
        // A file that turns up longer after the original left than a trash holds anything is not its move.
        val late = copiedAfter(days = 31)
        assertFalse(late.registry.needsRelocationProbe(listOf(track("20"))))
        late.scan(track("20"))
        assertEquals(emptyList(), late.registry.superseded())
    }

    @Test fun nothingIsSupersededAmongTheRowsOfARegistryFromBeforeTimesWereKept() {
        // Two files with one release-track id, there since 0.9.6, and one of them deleted long ago: at the first
        // scan after the upgrade, and at every later one, they are what they were.
        val f = from096(tagged, "10", "20")
        assertFalse(f.registry.needsRelocationProbe(listOf(track("20"))))
        f.scan(track("20")); f.remember()
        assertEquals(emptyList(), f.registry.superseded())
        f.later(days = 1)
        assertFalse(f.registry.needsRelocationProbe(listOf(track("20"))))
        f.scan(track("20"))
        assertEquals(emptyList(), f.registry.superseded())
        assertEquals(emptyMap(), f.pairLines())
        // The same for two that are both there at the upgrade, with one bytes, when one is deleted afterwards.
        val g = from096(untagged, "10", "20")
        g.copy(of = track("10"), "20")
        g.scan(track("10"), track("20")); g.remember()
        assertEquals(mapOf("10" to "0", "20" to "0"), g.firstSeen())
        g.later(days = 1)
        assertFalse(g.registry.needsRelocationProbe(listOf(track("20"))))
        g.scan(track("20"))
        assertEquals(emptyList(), g.registry.superseded())
    }

    @Test fun aTrackThatMovedWithinOneScanIsNoNewerForIt() {
        // Two files with one release-track id, there since 0.9.6, and one of them deleted long ago. The other is
        // then moved by copy and delete within one scan: followed by its bytes, it keeps its id, and it keeps the
        // time it was first seen. It is not a copy made since, and the deletion of long ago moves nothing.
        val f = from096(tagged, "10", "20")
        f.scan(track("10")); f.remember()
        f.later(days = 1)
        f.copy(of = track("10"), "30")
        assertEquals(TrackId("10"), f.scan(track("30")).single().id)
        f.remember()
        assertEquals("0", f.firstSeen()["30"])
        assertFalse(f.registry.needsRelocationProbe(listOf(track("30"))))
        f.scan(track("30"))
        assertEquals(emptyList(), f.registry.superseded())
        assertEquals(emptyMap(), f.pairLines())
        // And a track with a time on record keeps that time through its move.
        val g = IdentityFixture(untagged)
        g.scan(track("10")); g.remember()
        val first = g.now
        g.later(days = 3)
        g.copy(of = track("10"), "30")
        assertEquals(TrackId("10"), g.scan(track("30")).single().id)
        assertEquals(first.toString(), g.firstSeen()["30"])
    }

    @Test fun aTrackFromBeforeTimesWereKeptIsSupersededByACopyMadeAfterwards() {
        // The case the feature is for, on a library that came from 0.9.6.
        val f = from096(untagged, "10")
        f.scan(track("10")); f.remember()
        f.later(days = 1)
        f.copy(of = track("10"), "20")
        f.scan(track("10"), track("20")); f.remember()
        assertEquals(mapOf("10" to "0", "20" to f.now.toString()), f.firstSeen())
        f.later(days = 1)
        f.scan(track("20"))
        assertEquals(listOf(pair("10", "20")), f.registry.superseded())
    }

    @Test fun aRowWhoseFirstScanIsNotOnRecordIsNeitherSupersededNorASuccessor() {
        // The copy was registered, and the file beside the registry could not be written until the process died:
        // nothing says when it was first seen, and it is not taken for older than everything.
        val f = IdentityFixture(untagged)
        f.scan(track("10")); f.remember()
        f.later(days = 1)
        f.copy(of = track("10"), "20")
        f.marks.fail = true
        f.scan(track("10"), track("20")); f.remember()
        f.marks.fail = false
        f.restart()
        f.scan(track("10"), track("20")); f.remember()
        assertEquals(mapOf("10" to (f.now - IdentityFixture.DAY_MS).toString(), "20" to "-"), f.firstSeen())
        f.later(days = 1)
        // The copy goes: nothing says it was seen before the original. The original goes: its copy has no time.
        for (stays in listOf("10", "20")) {
            f.restart()
            assertFalse(f.registry.needsRelocationProbe(listOf(track(stays))), "stays: $stays")
            f.scan(track(stays))
            assertEquals(emptyList(), f.registry.superseded(), "stays: $stays")
            f.scan(track("10"), track("20"))
        }
        // A row 0.9.6 registered during a stay on it is such a row too.
        val g = IdentityFixture(untagged)
        g.scan(track("10")); g.remember()
        val v1 = Revision.of("v1")
        g.disk.payload = Registry096.write(
            Registry096.read(g.disk.payload!!).values + Registry096.Entry("30", "30", "external_primary", "m4a", 180_000, v1, v1, untagged),
        )
        g.restart()
        g.copy(of = track("10"), "30")
        g.later(days = 1)
        g.scan(track("10"), track("30")); g.remember()
        assertEquals("-", g.firstSeen()["30"])
        g.later(days = 1)
        assertFalse(g.registry.needsRelocationProbe(listOf(track("30"))))
        g.scan(track("30"))
        assertEquals(emptyList(), g.registry.superseded())
    }

    @Test fun belowAndroid11ACopyMadeOnAnotherDaySupersedesNothing() {
        // There the set of all audio rows does not hold the rows in the trash: a row that is not in it may be a
        // file the listener can still restore. (Rows that went and came in one scan are another matter: see
        // TrackScanReadsTest.)
        val f = bothSeen(trashVisible = false)
        assertFalse(f.registry.needsRelocationProbe(listOf(track("20"))))
        f.scan(track("20"))
        assertEquals(emptyList(), f.registry.superseded())
        assertEquals(emptyMap(), f.pairLines())
        // A move within one scan is followed as it was.
        val g = IdentityFixture(untagged, trashVisible = false)
        g.scan(track("10")); g.remember()
        g.copy(of = track("10"), "20")
        assertTrue(g.registry.needsRelocationProbe(listOf(track("20"))))
        assertEquals(TrackId("10"), g.scan(track("20")).single().id)
    }

    @Test fun aRowThatComesBackIsTheTrackItWasAndThePairIsGone() {
        // A file manager's own recycle bin, a .nomedia dropped and removed, a folder renamed to a dot-folder and
        // back: the row leaves the audio table and returns. In 0.9.6 it came back as itself.
        for (told in listOf(false, true)) {
            val f = bothSeen()
            f.scan(track("20"))
            assertEquals(listOf(pair("10", "20")), f.registry.superseded())
            if (told) f.forget("10")
            val registry = f.disk.payload
            assertEquals(listOf(TrackId("10"), TrackId("20")), f.scan(track("10"), track("20")).map { it.id }, "told: $told")
            assertEquals(registry, f.disk.payload)
            assertEquals(emptyList(), f.registry.superseded(), "told: $told")
            assertEquals(emptyMap(), f.pairLines(), "told: $told")
            f.restart()
            assertEquals(listOf(TrackId("10"), TrackId("20")), f.scan(track("10"), track("20")).map { it.id })
            assertEquals(emptyList(), f.registry.superseded())
            // It counts as a file with these bytes again: the copy, moved within one scan, is not followed past it.
            val g = IdentityFixture(untagged).also { it.disk.payload = f.disk.payload; it.marks.payload = f.marks.payload; it.now = f.now }
            g.restart()
            g.copy(of = track("10"), "20", "30")
            assertEquals(listOf(TrackId("10"), TrackId("30")), g.scan(track("10"), track("30")).map { it.id }, "told: $told")
            // Gone again while its copy is still new, it is superseded again, and then the copy can be followed.
            f.scan(track("20"))
            assertEquals(listOf(pair("10", "20")), f.registry.superseded(), "told: $told")
            f.copy(of = track("10"), "30")
            assertEquals(TrackId("20"), f.scan(track("30")).single().id, "told: $told")
        }
    }

    @Test fun whatWentToTheCopyComesBackToAReturnedOriginalWhenTheCopyIsDeleted() {
        // The original's row left the audio table (a .nomedia, a file manager's bin) while its copy was new: a
        // pair, and the app moved the playlists and listens to the copy. The row comes back, and the listener
        // deletes the copy that is no longer needed. In 0.9.6 the original still had everything; here it gets it
        // back, however long the two then lay side by side.
        for (told in listOf(true, false)) {
            val f = bothSeen()
            f.scan(track("20"))
            if (told) f.forget("10")
            f.scan(track("10"), track("20"))
            assertEquals(emptyList(), f.registry.superseded(), "told: $told")
            assertEquals(setOf("10" to "20"), f.endedPairs())
            f.later(days = 100)
            f.restart()
            assertTrue(f.registry.needsRelocationProbe(listOf(track("10"))), "told: $told")
            assertEquals(TrackId("10"), f.scan(track("10")).single().id)
            assertEquals(listOf(pair("20", "10")), f.registry.superseded(), "told: $told")
            f.forget("20")
            assertEquals(emptyList(), f.registry.superseded())
        }
        // Every other rule still holds for it: a third file with these bytes vetoes.
        val g = bothSeen()
        g.scan(track("20"))
        g.forget("10")
        g.copy(of = track("10"), "30")
        g.scan(track("10"), track("20"), track("30")); g.remember()
        g.scan(track("10"), track("30"))
        assertEquals(emptyList(), g.registry.superseded())
    }

    @Test fun theOriginalBackAndTheCopyGoneInOneScanIsFollowedInThatScan() {
        // Restored from a bin and the needless copy deleted before the app looked again: the scan that ends the
        // pair is the one that must find the way back, and it has to know to ask which rows exist.
        val f = bothSeen()
        f.scan(track("20"))
        f.forget("10")
        f.later(days = 100)
        assertEquals(TrackId("10"), f.scan(track("10")).single().id)
        assertEquals(listOf(pair("20", "10")), f.registry.superseded())
    }

    @Test fun belowAndroid11AReturnedOriginalTakesBackWhatWentToItsCopyToo() {
        // There a pair is made only for a copy first seen in the scan that first missed the original. What the app
        // moved for it must find its way back all the same.
        val f = IdentityFixture(untagged, trashVisible = false)
        f.scan(track("10")); f.remember()
        f.later(days = 1)
        f.copy(of = track("10"), "20")
        // The provider could not say which rows exist: nothing is relocated in this scan.
        assertEquals(TrackId("20"), f.scan(track("20"), present = null).single().id)
        f.remember()
        f.later(days = 1)
        f.scan(track("20"))
        assertEquals(listOf(pair("10", "20")), f.registry.superseded())
        f.forget("10")
        f.scan(track("10"), track("20"))
        f.scan(track("10"))
        assertEquals(listOf(pair("20", "10")), f.registry.superseded())
    }

    @Test fun aPairThatCanNeverBeMadeDoesNotMakeEveryScanAskForAllRows() {
        // The copy is a second longer than the original: a scan refuses it, at this scan and at every later one,
        // and what the registry holds says so beforehand.
        val longer = track("20").copy(durationMs = 181_100)
        val f = bothSeen(copy = longer)
        assertFalse(f.registry.needsRelocationProbe(listOf(longer)))
        f.scan(longer)
        assertEquals(emptyList(), f.registry.superseded())
        // A pair that waits, with its successor gone too: nobody will act on it, and nothing is asked for it.
        val g = bothSeen()
        g.scan(track("20"))
        g.scan()
        g.later(days = 400)
        assertFalse(g.registry.needsRelocationProbe(emptyList()))
        // Back in the library, it waits for the app again, and the scans ask again.
        assertTrue(g.registry.needsRelocationProbe(listOf(track("20"))))
    }

    @Test fun anAcknowledgementIsForThePairThatWasReported() {
        // The app read the pair, and before it was done the copy was copied again and deleted in its turn: what the
        // app moved lies under the first copy, and saying so must not settle the pair that now ends elsewhere.
        val f = bothSeen()
        f.scan(track("20"))
        val read = f.registry.superseded()
        assertEquals(listOf(pair("10", "20")), read)
        f.copy(of = track("10"), "30")
        f.scan(track("20"), track("30")); f.remember()
        f.later(days = 1)
        f.scan(track("30"))
        val writes = f.marks.writes
        f.registry.forgetSuperseded(read)
        assertEquals(writes, f.marks.writes)
        assertEquals(setOf(pair("10", "30"), pair("20", "30")), f.registry.superseded().toSet())
    }

    @Test fun aPairTheAppWasToldOfIsStillKnownAndNoOther() {
        val f = bothSeen()
        f.scan(track("20"))
        assertEquals(emptyList(), f.registry.followed())
        f.forget("10")
        assertEquals(listOf("10" to "20"), f.registry.followed().map { it.gone.value to it.successor.value })
        // The track that went is in the library again: the pair ended.
        f.scan(track("10"), track("20"))
        assertEquals(emptyList(), f.registry.followed())
    }

    @Test fun aRowThatIsBackInAnyAudioRowEndsThePairToo() {
        // Back as a row that is not music, or in the system's trash: not a row of the scan, and yet a file that is
        // there. What was kept for it is not moved while it is.
        val f = bothSeen()
        f.scan(track("20"))
        assertEquals(listOf(pair("10", "20")), f.registry.superseded())
        f.scan(track("20"), present = setOf("10", "20"))
        assertEquals(emptyList(), f.registry.superseded())
        assertEquals(emptyMap(), f.pairLines())
        // Once the app has acted there is nothing left to hold back, and a scan no longer asks for every audio
        // row on the pair's account: it stands until the row is in the library again.
        val g = bothSeen()
        g.scan(track("20"))
        g.forget("10")
        assertFalse(g.registry.needsRelocationProbe(listOf(track("20"))))
        g.scan(track("20"), present = setOf("10", "20"))
        assertEquals(mapOf(("10" to "20") to true), g.pairLines())
        g.scan(track("10"), track("20"))
        assertEquals(emptyMap(), g.pairLines())
    }

    @Test fun whileThePairStandsTheTrackThatWentDoesNotVetoWhatItsSuccessorDoesNext() {
        // In 0.9.6 the original stayed on record with its evidence, a "known duplicate", and its copy could never
        // be followed again.
        for (told in listOf(true, false)) {
            val f = bothSeen()
            f.scan(track("20"))
            if (told) f.forget("10")
            // The copy is moved in its turn, by copy and delete within one scan.
            f.copy(of = track("10"), "30")
            assertEquals(TrackId("20"), f.scan(track("30")).single().id, "told: $told")
            assertEquals(if (told) emptyList() else listOf(pair("10", "20")), f.registry.superseded())
            // The track that went is not looked for again. While the app has not acted, a scan still asks which
            // rows exist: the pair must end if that track's row is anywhere again.
            assertEquals(!told, f.registry.needsRelocationProbe(listOf(track("30"))))
            assertEquals(!told, f.registry.needsRelocationProbe(listOf(track("30"), track("40"))))
        }
    }

    @Test fun aLostOrDamagedFileBesideTheRegistryLosesThePairsAndTheTrackThatWentVetoesAsIn096() {
        // The safe direction: nothing moves that was not moved yet, and the track that went is a known duplicate
        // again, by what the registry itself holds of it. Here that is its release-track id; the copy and the file
        // it becomes cannot be read for a mark.
        for (lost in listOf<(String) -> String?>({ null }, { it.dropLast(2) }, { "$it\np|3130|3330|0" })) {
            val f = IdentityFixture(tagged)
            f.marker = { if (it.id.value == "10") IdentityFixture.ownMark(it) else throw IOException("unreadable") }
            f.scan(track("10")); f.remember()
            f.later(days = 1)
            f.scan(track("10"), track("20")); f.remember()
            f.later(days = 1)
            f.scan(track("20"))
            assertEquals(listOf(pair("10", "20")), f.registry.superseded())
            f.marks.payload = lost(f.marks.payload!!)
            f.restart()
            assertEquals(emptyList(), f.registry.superseded())
            // The pair is not found again either: no time is on record for the copy now.
            assertFalse(f.registry.needsRelocationProbe(listOf(track("20"))))
            f.scan(track("20")); f.remember()
            assertEquals(emptyList(), f.registry.superseded())
            // The copy is moved within one scan: two registered files carry its release-track id, as in 0.9.6.
            assertEquals(TrackId("30"), f.scan(track("30")).single().id)
        }
        // With the pair on record the same move is followed.
        val f = IdentityFixture(tagged)
        f.marker = { if (it.id.value == "10") IdentityFixture.ownMark(it) else throw IOException("unreadable") }
        f.scan(track("10")); f.remember()
        f.later(days = 1)
        f.scan(track("10"), track("20")); f.remember()
        f.later(days = 1)
        f.scan(track("20")); f.remember()
        f.restart()
        assertEquals(TrackId("20"), f.scan(track("30")).single().id)
    }

    @Test fun aThirdRegisteredFileWithTheEvidenceVetoesPresentOrNot() {
        // Three files with the same bytes: which of the two that stay takes the place of the one that went?
        val present = IdentityFixture(untagged)
        present.scan(track("10")); present.remember()
        present.later(days = 1)
        present.copy(of = track("10"), "20", "21")
        present.scan(track("10"), track("20"), track("21")); present.remember()
        present.later(days = 1)
        assertFalse(present.registry.needsRelocationProbe(listOf(track("20"), track("21"))))
        present.scan(track("20"), track("21"))
        assertEquals(emptyList(), present.registry.superseded())
        // And when one of them goes too, the two that went cannot both be the one that stays.
        present.scan(track("21"))
        assertEquals(emptyList(), present.registry.superseded())
        // The same by the release-track id.
        val byId = IdentityFixture(tagged)
        byId.marker = { throw IOException("unreadable") }
        byId.scan(track("10")); byId.remember()
        byId.later(days = 1)
        byId.scan(track("10"), track("20"), track("21")); byId.remember()
        byId.later(days = 1)
        byId.scan(track("20"), track("21"))
        byId.scan(track("21"))
        assertEquals(emptyList(), byId.registry.superseded())
    }

    /** Rows 10 and 20 with one release-track id, 20 first seen a day after 10; a day later 10 is gone. */
    private fun sharedReleaseTrackId(marker: (TrackDescriptor) -> ContentMark?) = IdentityFixture(tagged).also { f ->
        f.marker = marker
        f.scan(track("10")); f.remember()
        f.later(days = 1)
        f.scan(track("10"), track("20")); f.remember()
        f.later(days = 1)
    }

    @Test fun aReleaseTrackIdOnBothIsEvidenceWhileTheirBytesAreNotKnownToDiffer() {
        // The copy cannot be read for a mark, or the original could not: the id is all there is, as in a relocation.
        for (unmarked in listOf("10", "20")) {
            val f = sharedReleaseTrackId { if (it.id.value == unmarked) throw IOException("unreadable") else IdentityFixture.ownMark(it) }
            assertTrue(f.registry.needsRelocationProbe(listOf(track("20"))), "unmarked: $unmarked")
            f.scan(track("20"))
            assertEquals(listOf(pair("10", "20")), f.registry.superseded(), "unmarked: $unmarked")
        }
        // Uncompressed audio, which has no mark, is such a file too.
        val pcm = sharedReleaseTrackId { ContentMark.NONE }
        pcm.scan(track("20"))
        assertEquals(listOf(pair("10", "20")), pcm.registry.superseded())
        // And with one mark on both, the id and the bytes say the same.
        val same = sharedReleaseTrackId { IdentityFixture.ownMark(track("10")) }
        same.scan(track("20"))
        assertEquals(listOf(pair("10", "20")), same.registry.superseded())
    }

    @Test fun tagsCopiedFromOneFileOntoAnotherAreNotEnoughToMoveItsHistory() {
        // A tag editor copies all of one file's tags onto another: two different songs then carry one
        // release-track id and one recording id. Both were read, and their bytes differ.
        val f = sharedReleaseTrackId { IdentityFixture.ownMark(it) }
        assertFalse(f.registry.needsRelocationProbe(listOf(track("20"))))
        f.scan(track("20"))
        assertEquals(emptyList(), f.registry.superseded())
        assertEquals(emptyMap(), f.pairLines())
        // A move within one scan is still followed by the id, as in 0.9.6: there the file went and came in one
        // step, retagged on the way.
        val g = IdentityFixture(tagged)
        g.scan(track("10")); g.remember()
        assertEquals(TrackId("10"), g.scan(track("20")).single().id)
    }

    @Test fun theTagsOfTheTrackThatWentCountOnlyAsReadAtItsLastRevision() {
        // The original was changed where it lay after its tags were read, and was gone before it was read again:
        // what it carried then is not known to be what it carried at the end. No file here can be read for a mark.
        fun changedInPlace(readAgain: Boolean) = IdentityFixture(tagged).also { f ->
            f.marker = { throw IOException("unreadable") }
            f.scan(track("10")); f.remember()
            f.later(days = 1)
            f.scan(track("10"), track("20")); f.remember()
            f.scan(track("10", "v2"), track("20"))
            if (readAgain) f.remember()
            f.later(days = 1)
        }
        val stale = changedInPlace(readAgain = false)
        assertFalse(stale.registry.needsRelocationProbe(listOf(track("20"))))
        stale.scan(track("20"))
        assertEquals(emptyList(), stale.registry.superseded())
        val read = changedInPlace(readAgain = true)
        assertTrue(read.registry.needsRelocationProbe(listOf(track("20"))))
        read.scan(track("20"))
        assertEquals(listOf(pair("10", "20")), read.registry.superseded())
    }

    @Test fun theOriginalAndItsCopyGoneTogetherLeaveNoOneToFollow() {
        val f = bothSeen()
        f.scan(track("11"))
        assertEquals(emptyList(), f.registry.superseded())
    }

    @Test fun anotherVolumeAnotherFormatAndAnotherLengthAreNotSuccessors() {
        val copies = listOf(
            track("20").copy(storageVolume = "1234-abcd"),
            track("20").copy(fileName = "song.mp4"),
            track("20").copy(durationMs = 181_100), track("20").copy(durationMs = null),
        )
        for (copy in copies) {
            val f = bothSeen(copy = copy)
            f.scan(copy)
            assertEquals(emptyList(), f.registry.superseded(), "$copy")
        }
        // A recording id that differs, on files that carry one release-track id.
        val f = IdentityFixture(tagged)
        f.marker = { throw IOException("unreadable") }
        f.reader = { if (it.id.value == "20") tagged.copy(recording = "11111111-1111-4111-8111-111111111111") else tagged }
        f.scan(track("10")); f.remember()
        f.later(days = 1)
        f.scan(track("10"), track("20")); f.remember()
        f.scan(track("20"))
        assertEquals(emptyList(), f.registry.superseded())
        // Volume and format are known to the registry: such a scan does not even ask which rows exist.
        val g = bothSeen(copy = copies[0])
        assertFalse(g.registry.needsRelocationProbe(listOf(copies[0])))
    }

    @Test fun theOriginalInTheTrashOrOnStorageThatIsAwayIsNotGone() {
        val f = bothSeen()
        // In the system's trash the row is still an audio row.
        f.scan(track("20"), present = setOf("10", "20"))
        assertEquals(emptyList(), f.registry.superseded())
        f.scan(track("20"), present = null)
        assertEquals(emptyList(), f.registry.superseded())
        f.scan(track("20"), storage = false)
        assertEquals(emptyList(), f.registry.superseded())
        // Restored from the trash it is the track it was.
        assertEquals(listOf(TrackId("10"), TrackId("20")), f.scan(track("10"), track("20")).map { it.id })
        assertEquals(emptyList(), f.registry.superseded())
        // Emptied from the trash it is gone.
        f.scan(track("20"))
        assertEquals(listOf(pair("10", "20")), f.registry.superseded())
    }

    @Test fun aCurrentFileThatMayBeASecondCopyVetoesUntilItIsRead() {
        val f = bothSeen()
        // A third file arrived, not read yet: of no known size, it may hold the same bytes.
        f.scan(track("10"), track("20"), track("21"))
        val reads = f.reads
        f.scan(track("20"), track("21"))
        assertEquals(emptyList(), f.registry.superseded())
        assertEquals(reads, f.reads, "looking for a successor opens no file: the background pass does")
        // Read, it is a file of its own, and the next scan finds the successor.
        f.remember()
        f.scan(track("20"), track("21"))
        assertEquals(listOf(pair("10", "20")), f.registry.superseded())
        // A file that stays unreadable and may be a copy vetoes for good.
        val g = bothSeen()
        g.marker = { if (it.id.value == "21") throw IOException("unreadable") else IdentityFixture.ownMark(track("10")) }
        g.scan(track("10"), track("20"), track("21")); g.remember()
        g.scan(track("20"), track("21")); g.remember()
        g.scan(track("20"), track("21"))
        assertEquals(emptyList(), g.registry.superseded())
        // By the release-track id: a file whose tags cannot be read and that is as long.
        val h = IdentityFixture(tagged)
        h.marker = { throw IOException("unreadable") }
        h.reader = { if (it.id.value == "21") throw IOException("fragmented") else tagged }
        h.scan(track("10")); h.remember()
        h.later(days = 1)
        h.scan(track("10"), track("20"), track("21")); h.remember()
        h.scan(track("20"), track("21"))
        assertEquals(emptyList(), h.registry.superseded())
        h.scan(track("20"), track("21").copy(durationMs = 303_000))
        assertEquals(listOf(pair("10", "20")), h.registry.superseded())
        val there = track("21").copy(storageVolume = "1234-5678")
        h.scan(track("10"), track("20"), there); h.remember()
        h.scan(track("20"), there)
        assertEquals(emptyList(), h.registry.superseded(), "a file of unreadable tags on another volume")
        // On another volume too. Once read there, a third copy vetoes as a third registered file; the answer
        // must not depend on how far the background pass has got.
        val card = track("21").copy(storageVolume = "1234-5678")
        val k = bothSeen()
        k.scan(track("10"), track("20"), card)
        k.scan(track("20"), card)
        assertEquals(emptyList(), k.registry.superseded())
        k.remember()
        k.scan(track("20"), card)
        assertEquals(listOf(pair("10", "20")), k.registry.superseded())
    }

    @Test fun anUnreadRowVetoesOnlyWhenItIsAsLargeAsTheFileThatWent() {
        // Rows as MediaStore reports them, with their sizes. A file can hold the bytes of another only when it is
        // as large to the byte.
        fun moved(third: Long) = IdentityFixture(untagged).also { f ->
            val original = identityRow("10", "song.m4a", seconds = 180, size = 4_000_000)
            val copy = identityRow("20", "song.m4a", seconds = 180, size = 4_000_000, generation = 8)
            f.scan(original); f.remember()
            f.later(days = 1)
            f.marker = {
                when (it.id.value) {
                    "20" -> IdentityFixture.ownMark(original)
                    "21" -> throw IOException("unreadable")
                    else -> IdentityFixture.ownMark(it)
                }
            }
            f.scan(original, copy); f.remember()
            f.later(days = 1)
            // A third file arrives with the original's going, and cannot be read.
            val reads = f.reads
            f.scan(copy, identityRow("21", "new.m4a", seconds = 180, size = third))
            assertEquals(if (third == 4_000_000L) 1 else 0, f.reads - reads, "only a file of that size is opened at all")
        }
        assertEquals(emptyList(), moved(third = 4_000_000).registry.superseded())
        assertEquals(listOf(pair("10", "20")), moved(third = 4_000_001).registry.superseded())
    }

    @Test fun theSuccessorMustHoldTheEvidenceNow() {
        // The copy was changed in place after it was read, and not read since: what it held is not what it holds.
        val f = bothSeen()
        f.scan(track("10"), track("20", "v2"))
        f.scan(track("20", "v2"))
        assertEquals(emptyList(), f.registry.superseded())
    }

    @Test fun aCopyThatAppearsInTheScanTheOriginalGoesIsFollowedAndNotSuperseded() {
        val f = IdentityFixture(untagged)
        f.scan(track("10")); f.remember()
        f.later(days = 1)
        f.copy(of = track("10"), "20")
        assertEquals(TrackId("10"), f.scan(track("20")).single().id)
        assertEquals(emptyList(), f.registry.superseded())
    }

    @Test fun twoKindsOfEvidenceNamingTwoSuccessorsNameNone() {
        val other = TrackIdentityTags("11111111-1111-4111-8111-111111111111")
        val f = IdentityFixture(tagged)
        // 20 carries the release-track id of 10, and 21 holds its bytes.
        f.reader = { if (it.id.value == "21") other else tagged }
        f.scan(track("10")); f.remember()
        f.later(days = 1)
        f.copy(of = track("10"), "21")
        f.scan(track("10"), track("20"), track("21")); f.remember()
        f.scan(track("20"), track("21"))
        assertEquals(emptyList(), f.registry.superseded())
    }

    @Test fun aSuccessorSupersededInItsTurnIsFollowedToTheEnd() {
        val f = bothSeen()
        f.scan(track("20"))
        // Nobody acted yet, and the copy is copied again, seen, and deleted.
        f.copy(of = track("10"), "30")
        f.scan(track("20"), track("30")); f.remember()
        f.later(days = 1)
        f.scan(track("30"))
        assertEquals(setOf(pair("10", "30"), pair("20", "30")), f.registry.superseded().toSet())
        f.forget("20")
        assertEquals(listOf(pair("10", "30")), f.registry.superseded())
        f.restart()
        assertEquals(listOf(pair("10", "30")), f.registry.superseded())
        f.forget("10")
        assertEquals(emptyList(), f.registry.superseded())
    }

    @Test fun aPairWhoseSuccessorIsNotInTheLibraryWaits() {
        // Nobody acted on the pair yet, and the copy is deleted too, or its card is taken out: what was kept for
        // the original is not moved onto a track that is not there. With the original back one day, it is all
        // still its own.
        val f = bothSeen()
        f.scan(track("20"))
        assertEquals(listOf(pair("10", "20")), f.registry.superseded())
        f.scan()
        assertEquals(emptyList(), f.registry.superseded())
        f.restart()
        assertEquals(emptyList(), f.registry.superseded())
        f.scan(storage = false)
        assertEquals(emptyList(), f.registry.superseded())
        // Waiting, not forgotten: said again when the copy is in the library again.
        f.scan(track("20"))
        assertEquals(listOf(pair("10", "20")), f.registry.superseded())
    }

    @Test fun anAcknowledgementThatCannotBeSavedLeavesThePairToBeSaidAgain() {
        val f = bothSeen()
        f.scan(track("20"))
        val saved = f.marks.payload
        f.marks.fail = true
        assertFailsWith<IOException> { f.forget("10") }
        assertEquals(saved, f.marks.payload)
        assertEquals(listOf(pair("10", "20")), f.registry.superseded())
        f.marks.fail = false
        f.restart()
        assertEquals(listOf(pair("10", "20")), f.registry.superseded())
        // What is not a pair that waits is not touched, and nothing is written for it.
        val writes = f.marks.writes
        val registryWrites = f.disk.writes
        f.forget("20", "never-seen")
        assertEquals(writes, f.marks.writes)
        f.forget("10")
        f.forget("10")
        assertEquals(writes + 1, f.marks.writes)
        assertEquals(registryWrites, f.disk.writes, "the registry is not written for it")
    }

    @Test fun aPairThatCouldNotBeSavedIsFoundAgainByTheNextScan() {
        val f = bothSeen()
        f.marks.fail = true
        f.scan(track("20"))
        // In this process it is known, and the next thing saved takes it along.
        assertEquals(listOf(pair("10", "20")), f.registry.superseded())
        f.restart()
        assertEquals(emptyList(), f.registry.superseded())
        f.marks.fail = false
        assertTrue(f.registry.needsRelocationProbe(listOf(track("20"))))
        f.scan(track("20"))
        assertEquals(listOf(pair("10", "20")), f.registry.superseded())
        assertEquals(mapOf(("10" to "20") to false), f.pairLines())
    }

    @Test fun aScanThatCannotBeSavedSupersedesNothing() {
        // The copy changed where it lies, so the scan has a registry to write, and cannot.
        val f = bothSeen()
        val saved = f.disk.payload
        val longer = track("20").copy(durationMs = 180_500)
        f.disk.fail = true
        assertFailsWith<IOException> { f.scan(longer) }
        assertEquals(saved, f.disk.payload)
        assertEquals(emptyList(), f.registry.superseded())
        assertEquals(emptyMap(), f.pairLines())
        f.disk.fail = false
        f.scan(longer)
        assertEquals(listOf(pair("10", "20")), f.registry.superseded())
    }

    @Test fun aSuccessorTheRegistryNoLongerHoldsIsNotReported() {
        // App data restored from elsewhere, or a file edited by hand: a pair with no one to receive is not said.
        val f = bothSeen()
        f.scan(track("20"))
        f.disk.payload = Registry096.write(Registry096.read(f.disk.payload!!).values.filter { it.id == "10" })
        f.restart()
        assertEquals(emptyList(), f.registry.superseded())
    }

    @Test fun askingAgainForEachOfManyPairsTakesATimeInStepWithTheirNumber() {
        // The app asks for each successor's pairs before it moves them. One pair on record ended, as one stays for good.
        val count = 20_000
        val f = IdentityFixture(TrackIdentityTags())
        val size = { row: TrackDescriptor -> Revision.of(row.sourceRevision.orEmpty()).bytes!! }
        f.marker = { ContentMark(size(it), 1, 1) }
        fun row(id: Int, song: Int) = identityRow(id.toString(), "song.mp3", seconds = 200, size = 1_000_000L + song)
        val originals = (1..count).map { row(it, it) }
        val copies = (1..count).map { row(count + it, it) }
        f.scan(*originals.toTypedArray()); f.remember()
        f.later(days = 1)
        f.scan(*(originals + copies).toTypedArray()); f.remember()
        f.later(days = 1)
        f.scan(*copies.toTypedArray())
        f.scan(*(copies + originals.first()).toTypedArray())
        val pairs = f.registry.superseded()
        assertEquals(count - 1, pairs.size)
        val started = System.nanoTime()
        for (pair in pairs) assertEquals(listOf(pair), f.registry.stillSuperseded(listOf(pair)))
        val ms = (System.nanoTime() - started) / 1_000_000
        // 20,000 looks into a map: some milliseconds. With a walk over every pair for each it is 400 million steps.
        assertTrue(ms < 1_000, "$ms ms for $count pairs")
    }
}
