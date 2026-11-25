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
 * Issue #17, the other half: the copy was scanned and registered as a track of its own while the original was
 * still there, and the original went later. No row changes hands then. The registry says that the track that went
 * is superseded by the one that stays, and the app moves what it kept for it.
 */
internal class TrackSupersededTest {
    private val untagged = TrackIdentityTags()
    private val tagged = TrackIdentityTags("7058f71b-a82e-32b4-99fd-15a408ecb732", "b1a9c0e9-d987-4042-ae91-78d6a3267d69")
    private fun track(id: String, revision: String = "v1") = identityTrack(id, revision)
    private fun pair(gone: String, successor: String) = SupersededTrack(TrackId(gone), TrackId(successor))
    private fun ids(vararg gone: String) = gone.map(::TrackId)

    private fun IdentityFixture.copy(of: TrackDescriptor, vararg copies: String) {
        val original = IdentityFixture.ownMark(of)
        val before = marker
        marker = { if (it.id.value in copies) original else before(it) }
    }

    /** The original at row 10 and its copy at row 20, both scanned and read: two tracks, as in 0.9.6. */
    private fun bothSeen(tags: TrackIdentityTags = untagged, copy: TrackDescriptor = track("20")) = IdentityFixture(tags).also { f ->
        f.scan(track("10")); f.remember()
        f.copy(of = track("10"), "20")
        assertEquals(listOf(TrackId("10"), TrackId("20")), f.scan(track("10"), copy).map { it.id })
        f.remember()
    }

    @Test fun theCopySeenFirstAndTheOriginalGoneLaterIsOneSupersededPairUntilItIsAcknowledged() {
        val f = bothSeen()
        assertEquals(emptyList(), f.registry.superseded())
        val reads = f.reads
        assertTrue(f.registry.needsRelocationProbe(listOf(track("20"))))
        // No row changes hands: the copy keeps the id it was given.
        assertEquals(listOf(TrackId("20")), f.scan(track("20")).map { it.id })
        assertEquals(reads, f.reads, "what the registry holds is enough: no file is opened")
        assertEquals(listOf(pair("10", "20")), f.registry.superseded())
        // Said again for as long as nobody acted on it: by the next call, after the next scan, after the process died.
        assertEquals(listOf(pair("10", "20")), f.registry.superseded())
        f.scan(track("20"))
        assertEquals(listOf(pair("10", "20")), f.registry.superseded())
        f.restart()
        assertEquals(listOf(pair("10", "20")), f.registry.superseded())
        f.scan(track("20"))
        assertEquals(listOf(pair("10", "20")), f.registry.superseded())
        // And never after.
        f.registry.forgetSuperseded(ids("10"))
        assertEquals(emptyList(), f.registry.superseded())
        f.scan(track("20"))
        assertEquals(emptyList(), f.registry.superseded())
        f.restart()
        assertEquals(emptyList(), f.registry.superseded())
        f.scan(track("20")); f.remember()
        assertEquals(emptyList(), f.registry.superseded())
        assertFalse(f.registry.needsRelocationProbe(listOf(track("20"))), "nothing is left to look for")
    }

    @Test fun aReleaseTrackIdOnBothIsEvidenceToo() {
        // The copy was retagged on the way (other bytes), and carries the id the original carried.
        val f = IdentityFixture(tagged)
        f.scan(track("10")); f.remember()
        f.scan(track("10"), track("20")); f.remember()
        f.scan(track("20"))
        assertEquals(listOf(pair("10", "20")), f.registry.superseded())
    }

    @Test fun twoCopiesInTheLibraryAndOneDeletedIsTheSameCase() {
        val f = IdentityFixture(untagged)
        f.copy(of = track("10"), "11")
        f.scan(track("10"), track("11")); f.remember()
        f.scan(track("10"))
        assertEquals(listOf(pair("11", "10")), f.registry.superseded())
    }

    @Test fun aThirdRegisteredFileWithTheEvidenceVetoesPresentOrNot() {
        // Three files with the same bytes: which of the two that stay takes the place of the one that went?
        val present = IdentityFixture(untagged)
        present.copy(of = track("10"), "20", "21")
        present.scan(track("10"), track("20"), track("21")); present.remember()
        assertFalse(present.registry.needsRelocationProbe(listOf(track("20"), track("21"))))
        present.scan(track("20"), track("21"))
        assertEquals(emptyList(), present.registry.superseded())
        // And when one of them goes too, the two that went cannot both be the one that stays.
        present.scan(track("21"))
        assertEquals(emptyList(), present.registry.superseded())
        // The same by the release-track id.
        val byId = IdentityFixture(tagged)
        byId.scan(track("10"), track("20"), track("21")); byId.remember()
        byId.scan(track("20"), track("21"))
        byId.scan(track("21"))
        assertEquals(emptyList(), byId.registry.superseded())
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
        f.reader = { if (it.id.value == "20") tagged.copy(recording = "11111111-1111-4111-8111-111111111111") else tagged }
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
        h.reader = { if (it.id.value == "21") throw IOException("fragmented") else tagged }
        h.scan(track("10"), track("20"), track("21")); h.remember()
        h.scan(track("20"), track("21"))
        assertEquals(emptyList(), h.registry.superseded())
        h.scan(track("20"), track("21").copy(durationMs = 303_000))
        assertEquals(listOf(pair("10", "20")), h.registry.superseded())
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
        f.copy(of = track("10"), "20")
        assertEquals(TrackId("10"), f.scan(track("20")).single().id)
        assertEquals(emptyList(), f.registry.superseded())
    }

    @Test fun twoKindsOfEvidenceNamingTwoSuccessorsNameNone() {
        val other = TrackIdentityTags("11111111-1111-4111-8111-111111111111")
        val f = IdentityFixture(tagged)
        // 20 carries the release-track id of 10, and 21 holds its bytes.
        f.reader = { if (it.id.value == "21") other else tagged }
        f.copy(of = track("10"), "21")
        f.scan(track("10"), track("20"), track("21")); f.remember()
        f.scan(track("20"), track("21"))
        assertEquals(emptyList(), f.registry.superseded())
    }

    @Test fun theSuccessorCanBeFollowedAgainBecauseTheTrackThatWentNoLongerVetoes() {
        // Before: the original stayed on record with its mark, a "known duplicate", and the copy could never be
        // relocated by it again.
        for (acknowledged in listOf(true, false)) {
            val f = bothSeen()
            f.scan(track("20"))
            if (acknowledged) f.registry.forgetSuperseded(ids("10"))
            // The copy is moved in its turn, by copy and delete within one scan.
            f.copy(of = track("10"), "30")
            assertEquals(TrackId("20"), f.scan(track("30")).single().id, "acknowledged: $acknowledged")
            assertEquals(if (acknowledged) emptyList() else listOf(pair("10", "20")), f.registry.superseded())
        }
    }

    @Test fun theIdOfTheTrackThatWentStaysReservedAndItsRowComingBackIsANewTrack() {
        val f = bothSeen()
        f.scan(track("20"))
        f.registry.forgetSuperseded(ids("10"))
        // A rebuilt provider hands the number 10 out again, to this file or another.
        val back = f.scan(track("10"), track("20"))
        assertEquals(TrackId("20"), back[1].id)
        assertTrue(back[0].id != TrackId("10") && back[0].id != TrackId("20"), "${back[0].id}")
        assertEquals("10", f.registry.sourceId(back[0].id))
        f.restart()
        assertEquals(back, f.scan(track("10"), track("20")))
        assertEquals(emptyList(), f.registry.superseded())
    }

    @Test fun aSuccessorSupersededInItsTurnIsFollowedToTheEnd() {
        val f = bothSeen()
        f.scan(track("20"))
        // Nobody acted yet, and the copy is copied again, seen, and deleted.
        f.copy(of = track("10"), "30")
        f.scan(track("20"), track("30")); f.remember()
        f.scan(track("30"))
        assertEquals(setOf(pair("10", "30"), pair("20", "30")), f.registry.superseded().toSet())
        f.registry.forgetSuperseded(ids("20"))
        assertEquals(listOf(pair("10", "30")), f.registry.superseded())
        f.restart()
        assertEquals(listOf(pair("10", "30")), f.registry.superseded())
        f.registry.forgetSuperseded(ids("10"))
        assertEquals(emptyList(), f.registry.superseded())
    }

    @Test fun anAcknowledgementThatCannotBeSavedLeavesThePairToBeSaidAgain() {
        val f = bothSeen()
        f.scan(track("20"))
        val saved = f.disk.payload
        f.disk.fail = true
        assertFailsWith<IOException> { f.registry.forgetSuperseded(ids("10")) }
        assertEquals(saved, f.disk.payload)
        assertEquals(listOf(pair("10", "20")), f.registry.superseded())
        f.disk.fail = false
        f.restart()
        assertEquals(listOf(pair("10", "20")), f.registry.superseded())
        // What is not a pair that waits is not touched, and nothing is written for it.
        val writes = f.disk.writes
        f.registry.forgetSuperseded(ids("20", "never-seen"))
        assertEquals(writes, f.disk.writes)
        f.registry.forgetSuperseded(ids("10"))
        f.registry.forgetSuperseded(ids("10"))
        assertEquals(writes + 1, f.disk.writes)
    }

    @Test fun aScanThatCannotBeSavedSupersedesNothing() {
        val f = bothSeen()
        val saved = f.disk.payload
        f.disk.fail = true
        assertFailsWith<IOException> { f.scan(track("20")) }
        assertEquals(saved, f.disk.payload)
        assertEquals(emptyList(), f.registry.superseded())
        f.disk.fail = false
        f.scan(track("20"))
        assertEquals(listOf(pair("10", "20")), f.registry.superseded())
    }

    @Test fun release096ReadsARegistryWithSupersededTracksAndWritesItBackUnchanged() {
        // What the registry relies on in the reader of 0.9.6: it keeps an entry that has no row, whatever text its
        // revision is, and gives it no part in anything. The pair is in that text.
        val f = bothSeen(tags = tagged)
        f.scan(track("20"))
        val pending = f.disk.payload!!
        val old = Registry096.read(pending)
        assertEquals(setOf("10", "20"), old.keys)
        assertEquals("", old.getValue("10").source)
        assertEquals(null, old.getValue("10").tags, "no evidence is left on it: it is no one's duplicate in 0.9.6 either")
        assertEquals("20", old.getValue("20").source)
        assertEquals(pending, Registry096.rewritten(pending))
        // After a stay on 0.9.6 the pair still waits.
        f.disk.payload = Registry096.rewritten(pending)
        f.restart()
        assertEquals(listOf(pair("10", "20")), f.registry.superseded())
        f.registry.forgetSuperseded(ids("10"))
        val settled = f.disk.payload!!
        assertEquals(settled, Registry096.rewritten(settled))
        f.disk.payload = Registry096.rewritten(settled)
        f.restart()
        assertEquals(emptyList(), f.registry.superseded())
        assertEquals(listOf(TrackId("20")), f.scan(track("20")).map { it.id })
    }

    @Test fun aSuccessorTheRegistryNoLongerHoldsIsNotReported() {
        // App data restored from elsewhere, or a file edited by hand: a pair with no one to receive is not said.
        val f = bothSeen()
        f.scan(track("20"))
        f.disk.payload = Registry096.write(Registry096.read(f.disk.payload!!).values.filter { it.id == "10" })
        f.restart()
        assertEquals(emptyList(), f.registry.superseded())
    }
}
