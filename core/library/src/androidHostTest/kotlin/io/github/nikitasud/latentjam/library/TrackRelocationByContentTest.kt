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
import kotlin.test.assertFalse
import kotlin.test.assertTrue

/**
 * Issue #17: a file with no MusicBrainz id, moved by copying it and deleting the original (a file manager, a sync
 * tool, a transfer from a computer), keeps its app id when both changes fall into one scan. Its content mark is
 * the evidence, under the vetoes the release-track id has.
 */
internal class TrackRelocationByContentTest {
    /** Files that carry no MusicBrainz id at all. */
    private val untagged = TrackIdentityTags()
    private val tagged = TrackIdentityTags("7058f71b-a82e-32b4-99fd-15a408ecb732", "b1a9c0e9-d987-4042-ae91-78d6a3267d69")
    private fun track(id: String, revision: String = "v1") = identityTrack(id, revision)
    private fun row(id: String, size: Long, name: String = "song.mp3", seconds: Int = 200, generation: Long = 7) =
        identityRow(id, name, seconds, size, generation = generation)

    /** A fixture where the rows [copies] hold the bytes of the row [of], as [of] was first scanned. */
    private fun IdentityFixture.copy(of: TrackDescriptor, vararg copies: String) {
        val original = IdentityFixture.ownMark(of)
        val before = marker
        marker = { if (it.id.value in copies) original else before(it) }
    }

    @Test fun aFileWithNoIdsCopiedAndDeletedWithinOneScanKeepsItsAppId() {
        val f = IdentityFixture(untagged)
        val original = track("10")
        f.scan(original, track("11")); f.remember()
        f.restart()
        f.copy(of = original, "20")
        val moved = track("20").copy(folderPath = "Music/Sorted/", fileName = "renamed.m4a")
        assertTrue(f.registry.needsRelocationProbe(listOf(moved, track("11"))))
        val resolved = f.scan(moved, track("11"))
        assertEquals(listOf(TrackId("10"), TrackId("11")), resolved.map { it.id })
        assertEquals(moved.audioUri, resolved[0].audioUri)
        assertEquals(1, f.reads - 2, "only the new file is opened")
        assertEquals(0, f.tagReads - 2, "and no tag is read where no release-track id is missing")
        assertEquals(TrackId("10"), f.registry.logicalId("20"))
        // It is on storage, and the row is the track's from now on.
        f.restart()
        assertEquals(TrackId("10"), f.scan(moved, track("11")).first().id)
        f.remember()
        assertEquals(1, f.reads - 2, "the mark read in the scan was kept")
    }

    @Test fun aMovedFileWithARealSizeIsFollowedTheSameWay() {
        val f = IdentityFixture(untagged)
        val original = row("10", size = 4_800_000)
        f.scan(original, row("11", size = 5_100_000)); f.remember()
        f.copy(of = original, "20")
        assertEquals(TrackId("10"), f.scan(row("20", size = 4_800_000, generation = 9), row("11", size = 5_100_000)).first().id)
    }

    @Test fun twoByteIdenticalRegisteredFilesVeto() {
        // Two registered files with one mark: nothing says which of them the new file is.
        val f = IdentityFixture(untagged)
        val original = track("10")
        f.copy(of = original, "11", "20")
        f.scan(original, track("11")); f.remember()
        assertEquals(TrackId("20"), f.scan(track("20")).single().id)
        // Also when only one of them went: the other is still a second copy on record.
        val g = IdentityFixture(untagged)
        g.copy(of = original, "11", "20")
        g.scan(original, track("11")); g.remember()
        assertEquals(listOf(TrackId("11"), TrackId("20")), g.scan(track("11"), track("20")).map { it.id })
    }

    @Test fun twoNewFilesWithTheMarkVeto() {
        val f = IdentityFixture(untagged)
        val original = track("10")
        f.scan(original); f.remember()
        f.copy(of = original, "20", "21")
        assertEquals(listOf(TrackId("20"), TrackId("21")), f.scan(track("20"), track("21")).map { it.id })
    }

    @Test fun equalSizeButAnotherDigestIsNoMatch() {
        val f = IdentityFixture(untagged)
        f.scan(row("10", size = 4_800_000)); f.remember()
        // As large to the byte, and as long: other bytes. The file is opened, and is not the one that went.
        val other = row("20", size = 4_800_000, generation = 9)
        assertTrue(f.registry.needsRelocationProbe(listOf(other)))
        assertEquals(TrackId("20"), f.scan(other).single().id)
        assertEquals(2, f.reads)
    }

    @Test fun aNewFileOfAnotherSizeIsNotEvenOpened() {
        // Deleted files stay on record. A new file is read during a scan only when it is as large as one of them.
        val f = IdentityFixture(untagged)
        val rows = arrayOf(row("10", size = 4_800_000), row("11", size = 5_100_000))
        f.scan(*rows); f.remember()
        assertFalse(f.registry.needsRelocationProbe(rows.toList()), "nothing went and nothing came")
        assertFalse(f.registry.needsRelocationProbe(listOf(rows[1])), "a file went, none came")
        val added = row("20", size = 6_000_000)
        assertFalse(f.registry.needsRelocationProbe(listOf(rows[1], added)), "the new file is not as large as the one that went")
        assertEquals(TrackId("20"), f.scan(rows[1], added).last().id)
        assertEquals(2, f.reads, "no file is read in such a scan")
        assertFalse(f.registry.needsRelocationProbe(listOf(rows[0], rows[1], added)), "a file came, none went")
        // A row that names no size may be any file.
        assertTrue(f.registry.needsRelocationProbe(listOf(rows[1], track("21"))))
    }

    @Test fun aRetagBetweenScansChangesTheMarkAndNothingIsMatchedByTheOldOne() {
        val f = IdentityFixture(untagged)
        val original = track("10")
        f.scan(original); f.remember()
        // Retagged where it lies, and gone before the background pass read it again: its bytes of before are no
        // longer its mark, and a file that holds those bytes is not it.
        f.scan(track("10", "v2"))
        f.copy(of = original, "30")
        assertEquals(TrackId("30"), f.scan(track("30")).single().id)
        // Read again after the retag, it is followed by its new bytes.
        val g = IdentityFixture(untagged)
        g.scan(original); g.remember()
        val retagged = track("10", "v2")
        g.scan(retagged); g.remember()
        g.copy(of = original, "30")
        g.copy(of = retagged, "31")
        assertEquals(listOf(TrackId("30"), TrackId("10")), g.scan(track("30"), track("31")).map { it.id })
    }

    @Test fun anUnreadableCurrentFileThatCouldBeASecondCopyVetoes() {
        val original = row("10", size = 4_800_000)
        fun fixture(unread: TrackDescriptor) = IdentityFixture(untagged).also { f ->
            f.marker = { if (it.id.value == unread.id.value) throw IOException("unreadable") else IdentityFixture.ownMark(it) }
            f.scan(original, unread); f.remember()
            f.copy(of = original, "20")
        }
        val moved = row("20", size = 4_800_000, generation = 9)
        // As large as the track that moved, or of no known size: it may hold the same bytes.
        for (unread in listOf(row("5", size = 4_800_000, name = "a.mp3", seconds = 300), track("5"), row("5", size = 4_800_000, name = "b.flac"))) {
            assertEquals(TrackId("20"), fixture(unread).scan(moved, unread).first().id, "unread ${unread.sourceRevision}")
        }
        // Of another size it cannot, however long it is.
        val other = row("5", size = 4_800_001)
        assertEquals(TrackId("10"), fixture(other).scan(moved, other).first().id)
        // And on another volume it is no copy the match looks at, as for the release-track id.
        val card = row("5", size = 4_800_000).copy(storageVolume = "1234-abcd")
        assertEquals(TrackId("10"), fixture(card).scan(moved, card).first().id)
    }

    @Test fun aNewFileThatCannotBeReadIsNotMatched() {
        val f = IdentityFixture(untagged)
        f.scan(track("10")); f.remember()
        f.marker = { throw IOException("unreadable") }
        assertEquals(TrackId("20"), f.scan(track("20")).single().id)
    }

    @Test fun anotherVolumeAnotherFormatAndAnotherLengthAreNotMatched() {
        val original = track("10")
        val candidates = listOf(
            track("20").copy(storageVolume = "1234-abcd"),
            track("20").copy(fileName = "song.mp4"),
            track("20").copy(durationMs = 181_100), track("20").copy(durationMs = null), track("20").copy(durationMs = 0),
        )
        for (candidate in candidates) {
            val f = IdentityFixture(untagged)
            f.scan(original); f.remember()
            f.copy(of = original, "20")
            assertEquals(TrackId("20"), f.scan(candidate).single().id, "$candidate")
        }
        // The length MediaStore reads for one file may move a little.
        val f = IdentityFixture(untagged)
        f.scan(original); f.remember()
        f.copy(of = original, "20")
        assertEquals(TrackId("10"), f.scan(track("20").copy(durationMs = 180_900)).single().id)
    }

    @Test fun theOriginalInTheTrashOrOnStorageThatIsAwayIsNotGone() {
        val original = track("10")
        for (scenario in 0..2) {
            val f = IdentityFixture(untagged)
            f.scan(original); f.remember()
            f.copy(of = original, "20")
            val result = when (scenario) {
                // Trashed, pending, or no longer music: the row is still among all the audio rows.
                0 -> f.scan(track("20"), present = setOf("10", "20"))
                1 -> f.scan(track("20"), present = null)
                else -> f.scan(track("20"), storage = false)
            }
            assertEquals(TrackId("20"), result.single().id, "scenario $scenario")
            assertEquals(1, f.reads, "and no file is read for a match that cannot be made")
        }
    }

    @Test fun aTrackWhoseRowWentToAnotherFileKeepsNoMarkInThisProcessOrTheNext() {
        // Two files with the same bytes; the row of one is handed to another file. The mark is kept for a row at a
        // revision, so the entry that lost its row has none after a restart: it must have none before one either,
        // or the same library would be matched one way today and another way tomorrow.
        for (restarted in listOf(false, true)) {
            val f = IdentityFixture(untagged)
            f.rowIds = RowIds.NEW_DATABASE
            val first = row("10", size = 4_800_000)
            val twin = row("11", size = 4_800_000)
            f.copy(of = first, "11", "30")
            f.scan(first, twin); f.remember()
            val other = row("10", size = 31_000_000, name = "another.flac", seconds = 300, generation = 2)
            f.scan(other, twin); f.remember()
            if (restarted) f.restart()
            // The twin is moved by copy and delete: its mark is on one registered file now.
            val moved = f.scan(other, row("30", size = 4_800_000, generation = 9))
            assertEquals(TrackId("11"), moved[1].id, "restarted: $restarted")
        }
    }

    @Test fun anEmptyFileIsNoOnesCopy() {
        val f = IdentityFixture(untagged)
        f.marker = { ContentMark.NONE }
        f.scan(track("10")); f.remember()
        assertFalse(f.registry.needsRelocationProbe(listOf(track("20"))))
        assertEquals(TrackId("20"), f.scan(track("20")).single().id)
    }

    @Test fun aMarkFollowsAFileWhoseReleaseTrackIdIsOnTwoFiles() {
        // The same release track twice, as MP3 and as a second rip: by the id alone neither can be followed. The
        // copy of one of them holds its bytes, and those are on one registered file only.
        val f = IdentityFixture(tagged)
        val original = track("10")
        f.scan(original, track("11")); f.remember()
        f.copy(of = original, "20")
        assertEquals(listOf(TrackId("11"), TrackId("10")), f.scan(track("11"), track("20")).map { it.id })
    }

    @Test fun twoKindsOfEvidenceNamingTwoTracksAreBelievedNeither() {
        val other = TrackIdentityTags("11111111-1111-4111-8111-111111111111")
        val f = IdentityFixture(tagged)
        val first = track("10")
        val second = track("11")
        f.reader = { if (it.id.value == "11") other else tagged }
        f.scan(first, second); f.remember()
        // The new file carries the release-track id of the first and the bytes of the second.
        f.copy(of = second, "20")
        assertEquals(TrackId("20"), f.scan(track("20")).single().id)
        // And one registered track named by two new files, by its id and by its bytes, is neither of them.
        val g = IdentityFixture(tagged)
        g.scan(first); g.remember()
        g.reader = { if (it.id.value == "21") other else tagged }
        g.copy(of = first, "21")
        assertEquals(listOf(TrackId("20"), TrackId("21")), g.scan(track("20"), track("21")).map { it.id })
    }

    @Test fun aRecordingIdThatDiffersVetoesAMatchByTheMarkToo() {
        val f = IdentityFixture(tagged)
        val original = track("10")
        f.scan(original); f.remember()
        f.copy(of = original, "20")
        f.reader = { tagged.copy(recording = "11111111-1111-4111-8111-111111111111") }
        assertEquals(TrackId("20"), f.scan(track("20")).single().id)
    }

    @Test fun aRegistryOf096FollowsAFileOnceItsMarkWasLearned() {
        val v1 = Revision.of("v1")
        val f = IdentityFixture(untagged)
        f.disk.payload = Registry096.write(listOf(
            Registry096.Entry("10", "10", "external_primary", "m4a", 180_000, v1, v1, untagged),
        ))
        f.restart()
        val original = track("10")
        f.scan(original); f.remember()
        f.copy(of = original, "20")
        assertEquals(TrackId("10"), f.scan(track("20")).single().id)
        assertEquals(setOf("10"), Registry096.read(f.disk.payload!!).keys)
        assertEquals(f.disk.payload, Registry096.rewritten(f.disk.payload!!))
        // Before the pass ran there is nothing to know it by, as in 0.9.6.
        val g = IdentityFixture(untagged)
        g.disk.payload = Registry096.write(listOf(
            Registry096.Entry("10", "10", "external_primary", "m4a", 180_000, v1, v1, untagged),
        ))
        g.restart()
        g.copy(of = original, "20")
        assertEquals(TrackId("20"), g.scan(track("20")).single().id)
    }
}
