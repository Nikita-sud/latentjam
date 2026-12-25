/*
 * Copyright (c) 2026 LatentJam Project
 * SPDX-License-Identifier: Apache-2.0
 */
package io.github.nikitasud.latentjam.library

import io.github.nikitasud.latentjam.library.tags.TrackIdentityTags
import io.github.nikitasud.latentjam.smart.PayloadHex
import java.io.IOException
import java.security.MessageDigest
import kotlin.test.Test
import kotlin.test.assertEquals
import kotlin.test.assertFailsWith
import kotlin.test.assertNotEquals
import kotlin.test.assertNull
import kotlin.test.assertTrue

/** The content mark as the registry learns it, keeps it and loses it: issue #17, files with no MusicBrainz id. */
internal class TrackContentMarksTest {
    private val tags = TrackIdentityTags("7058f71b-a82e-32b4-99fd-15a408ecb732", "b1a9c0e9-d987-4042-ae91-78d6a3267d69")
    private fun track(id: String, revision: String = "v1") = identityTrack(id, revision)

    /** A registry file of [lines] as any build since 0.9.6 frames it: header, digest of the body, body. */
    private fun registryText(lines: List<String>): String {
        val body = lines.joinToString("\n")
        val digest = MessageDigest.getInstance("SHA-256").digest(body.encodeToByteArray())
            .joinToString("") { "%02x".format(it.toInt() and 255) }
        return "latentjam-track-identities-v1\n$digest\n$body"
    }

    private fun linesOf(payload: String): List<String> = payload.split('\n').drop(2)

    @Test fun theMarkIsLearnedInTheSameOpeningAsTheTagsAndKeptBesideTheRegistry() {
        val f = IdentityFixture(tags)
        val tracks = (1..5).map { track(it.toString()) }.toTypedArray()
        f.scan(*tracks)
        assertEquals(0, f.reads, "a scan reads no file")
        assertEquals(emptyList(), f.markLines())
        f.remember()
        assertEquals(5, f.reads, "one opening a file")
        assertEquals(5, f.tagReads)
        // A new process knows them: nothing is opened again.
        f.restart(); f.scan(*tracks); f.remember()
        assertEquals(5, f.reads)
        // One line a row, with when it was first seen; then, by its revision, its size and the sixteen bytes as two
        // numbers.
        val own = IdentityFixture.ownMark(track("3"))
        val lines = f.marks.payload!!.split('\n')
        assertEquals("latentjam-track-evidence-v3", lines[0])
        assertEquals(5, lines.size - 2)
        assertTrue("r|3||${f.now}||v1|${own.size}|${own.high}|${own.low}" in lines, f.marks.payload)
        assertEquals(5, f.markLines().size)
    }

    @Test fun theRegistryItselfIsWrittenAs096WroteIt() {
        // The marks are not in it: every line still has the ten fields 0.9.6 asks for, and 0.9.6 writes the file back
        // byte for byte.
        val f = IdentityFixture(tags)
        f.scan(track("10"), track("11")); f.remember()
        val payload = f.disk.payload!!
        assertEquals(setOf("10", "11"), Registry096.read(payload).keys)
        assertEquals(payload, Registry096.rewritten(payload))
        assertTrue(linesOf(payload).all { line -> line.count { it == '|' } == 9 })
    }

    @Test fun release096RefusesALineWithOneMoreFieldAndALineItDoesNotKnow() {
        // What made the marks a file of their own: the reader of 0.9.6 takes neither an eleventh field nor a line
        // of another kind, and a registry it cannot read is a library served under row numbers.
        val f = IdentityFixture(tags)
        f.scan(track("10"), track("11")); f.remember()
        val lines = linesOf(f.disk.payload!!)
        assertEquals(2, Registry096.read(registryText(lines)).size)
        val eleventh = lines.map { "$it|${PayloadHex.encode("1000:1:2")}" }
        assertFailsWith<IOException> { Registry096.read(registryText(eleventh)) }
        assertFailsWith<IOException> { Registry096.read(registryText(lines + "mark ${PayloadHex.encode("10")}")) }
        assertFailsWith<IOException> { Registry096.read(registryText(lines + PayloadHex.encode("mark"))) }
        // This build reads the registry the same way, so a newer one must keep to the ten fields too.
        f.disk.payload = registryText(eleventh)
        f.restart()
        assertFailsWith<IOException> { f.scan(track("10")) }
    }

    @Test fun aRegistryWrittenBy096LoadsWithNoMarksAndGainsThemWithoutBeingRewritten() {
        val v1 = Revision.of("v1")
        val written = Registry096.write(listOf(
            Registry096.Entry("10", "10", "external_primary", "m4a", 180_000, v1, v1, tags),
            Registry096.Entry("11", "11", "external_primary", "m4a", 180_000, v1, v1, TrackIdentityTags()),
            // A file that had moved: its id is not its row.
            Registry096.Entry("7", "12", "external_primary", "m4a", 180_000, v1, v1, tags.copy(releaseTrack = null)),
        ))
        val f = IdentityFixture(tags)
        f.disk.payload = written
        f.restart()
        val rows = arrayOf(track("10"), track("11"), track("12"))
        assertEquals(listOf("10", "11", "7"), f.scan(*rows).map { it.id.value })
        assertEquals(0, f.reads)
        f.remember()
        // Their tags are on record: each file is opened for its mark alone.
        assertEquals(3, f.reads)
        assertEquals(0, f.tagReads)
        assertEquals(written, f.disk.payload)
        assertEquals(0, f.disk.writes, "the registry has nothing new to hold")
        assertEquals(1, f.marks.writes)
        f.restart(); f.scan(*rows); f.remember()
        assertEquals(3, f.reads)
        assertEquals(written, Registry096.rewritten(f.disk.payload!!))
    }

    @Test fun aMissingOrDamagedListOfMarksIsNoMarksAndIsBuiltAgain() {
        val rows = arrayOf(track("10"), track("11"))
        val intact = IdentityFixture(tags).also { it.scan(*rows); it.remember() }
        val whole = intact.marks.payload!!
        val damaged = listOf(
            null, "", "not the list", "latentjam-content-marks-v1", whole + "x", whole.dropLast(3),
            whole.substringBeforeLast('\n'), whole.replace("|v1|", "|v1||"), whole.replaceFirst("1000", "1001"),
            // Marks of the scheme before this one (three slices of 64 KiB) are not this scheme's: a file that says
            // it holds them holds nothing that can be compared.
            whole.replaceFirst("latentjam-track-evidence-v3", "latentjam-track-evidence-v1"),
            whole.replaceFirst("latentjam-track-evidence-v3", "latentjam-content-marks-v1"),
            // And a file whose lines are laid out as they were before each named its track.
            whole.replaceFirst("latentjam-track-evidence-v3", "latentjam-track-evidence-v2"),
        )
        assertEquals(
            listOf("latentjam-track-evidence-v1", "latentjam-content-marks-v1", "latentjam-track-evidence-v2"),
            damaged.takeLast(3).map { it!!.substringBefore('\n') },
        )
        for (lost in damaged) {
            val f = IdentityFixture(tags)
            f.scan(*rows); f.remember()
            val registry = f.disk.payload
            f.marks.payload = lost
            f.restart()
            assertEquals(rows.toList(), f.scan(*rows), "$lost")
            f.remember()
            assertEquals(4, f.reads, "every file is marked again: $lost")
            assertEquals(2, f.tagReads, "and no tag is read again: $lost")
            assertEquals(intact.markLines(), f.markLines())
            // When the rows were first seen is lost for good: they are rows from before any time was kept.
            assertEquals(mapOf("10" to "0", "11" to "0"), f.firstSeen(), "$lost")
            assertEquals(registry, f.disk.payload)
        }
    }

    @Test fun whatIsKeptForARowIsKeptForItsTrackAndGivenToNoOther() {
        // MediaStore rebuilt its database and numbers the files anew: row 10 is another file now, and so another
        // track. The file beside the registry could not be written then, and the process died. What it still holds
        // for row 10 is the old track's: the new one was not first seen when that one was. The next scan is under a
        // new database again and dates it by itself; were it not, its time would stay unknown.
        for (next in listOf(RowIds.NEW_DATABASE, RowIds.SAME_DATABASE)) {
            val f = IdentityFixture(tags)
            f.rowIds = RowIds.NEW_DATABASE
            f.scan(identityRow("10", "song.m4a", seconds = 180, size = 4_000_000)); f.remember()
            assertEquals(mapOf("10" to f.now.toString()), f.firstSeen())
            f.later(days = 5)
            f.marks.fail = true
            val other = identityRow("10", "other.mp3", seconds = 240, size = 6_000_000, generation = 9)
            assertEquals("relocated:10:0", f.scan(other).single().id.value)
            f.marks.fail = false
            f.restart()
            f.rowIds = next
            assertEquals("relocated:10:0", f.scan(other).single().id.value)
            f.remember()
            val seen = if (next == RowIds.NEW_DATABASE) f.now.toString() else "-"
            assertEquals(seen, f.firstSeen()["10"], "$next")
            // The line names the track where its id is not the row's number, as the registry writes an id.
            val line = f.marks.payload!!.split('\n').single { it.startsWith("r|10|") }
            assertTrue(line.startsWith("r|10|${PayloadHex.encode("relocated:10:0")}|$seen|"), line)
            // And the old track's evidence is its own again, or gone.
            assertEquals(if (next == RowIds.NEW_DATABASE) 2 else 1, f.markLines().size, "$next")
        }
    }

    @Test fun aReadingThatFailedOnceDoesNotCostTheFileBesideTheRegistry() {
        // An error of the storage that the next reading does not meet: the file is intact, and taking it for lost
        // had the next save write an empty one over it, with every time and every pair gone.
        val f = IdentityFixture(tags)
        f.scan(track("10")); f.remember()
        val saved = f.marks.payload
        f.later(days = 2)
        f.restart()
        f.marksReadFailure = java.io.IOException("EIO")
        f.scan(track("10")); f.remember()
        assertEquals(1, f.reads, "nothing is read again")
        assertEquals(saved, f.marks.payload)
        // And a reading that ended the scan (no memory for it) leaves nothing half loaded: the next scan reads
        // the registry and the file beside it again, as if the first had not been.
        f.restart()
        f.marksReadFailure = OutOfMemoryError("no memory")
        assertFailsWith<OutOfMemoryError> { f.scan(track("10")) }
        f.scan(track("10")); f.remember()
        assertEquals(1, f.reads, "nothing is read again")
        assertEquals(saved, f.marks.payload)
    }

    @Test fun marksThatCannotBeSavedFailNeitherTheScanNorThePass() {
        val f = IdentityFixture(tags)
        val rows = arrayOf(track("10"), track("11"))
        f.marks.fail = true
        f.scan(*rows)
        f.remember()
        assertNull(f.marks.payload)
        val registry = f.disk.payload!!
        assertEquals(listOf<TrackIdentityTags?>(tags, tags), Registry096.read(registry).values.map { it.tags }, "the tags are kept")
        // In this process they are known, and the next thing saved takes them along.
        f.marks.fail = false
        f.scan(*rows, track("12")); f.remember()
        assertEquals(3, f.reads)
        assertEquals(3, f.markLines().size)
        // Lost with the process, they are read again.
        val g = IdentityFixture(tags)
        g.marks.fail = true
        g.scan(*rows); g.remember()
        g.marks.fail = false
        g.restart(); g.scan(*rows); g.remember()
        assertEquals(4, g.reads)
        assertEquals(2, g.tagReads)
        assertEquals(2, g.markLines().size)
    }

    @Test fun aFileChangedInPlaceIsMarkedAgainAndItsOldMarkIsNotKept() {
        val f = IdentityFixture(tags)
        f.scan(track("10"), track("11")); f.remember()
        val before = IdentityFixture.ownMark(track("10"))
        // Retagged where it lies: the same row, another revision, other bytes.
        val retagged = track("10", "v2")
        f.scan(retagged, track("11"))
        f.remember()
        assertEquals(3, f.reads, "only the file that changed")
        val after = IdentityFixture.ownMark(retagged)
        assertNotEquals(before, after)
        val lines = f.markLines()
        assertTrue("10|v2|${after.size}|${after.high}|${after.low}" in lines)
        assertTrue(lines.none { it.startsWith("10|v1|") })
        // A mark saved for another revision of the row is not this file's: the list is older than the registry here.
        val g = IdentityFixture(tags)
        g.scan(track("10"), track("11")); g.remember()
        val stale = g.marks.payload
        g.scan(retagged, track("11"))
        g.marks.payload = stale
        g.restart(); g.scan(retagged, track("11")); g.remember()
        assertEquals(3, g.reads)
        assertTrue("10|v2|${after.size}|${after.high}|${after.low}" in g.markLines())
    }

    @Test fun aFileThatCannotBeMarkedIsTriedAgainForItsMarkAlone() {
        val f = IdentityFixture(tags)
        f.marker = { if (it.id.value == "11") throw IOException("cut") else IdentityFixture.ownMark(it) }
        f.scan(track("10"), track("11")); f.remember()
        assertEquals(2, f.reads)
        assertEquals(2, f.tagReads)
        assertEquals(1, f.markLines().size, "an unreadable file is unknown, never a guess")
        f.scan(track("10"), track("11")); f.remember()
        assertEquals(3, f.reads)
        assertEquals(2, f.tagReads, "its tags are on record")
        // And a file with nothing in it is recorded as read: it is evidence of nothing, and not opened again.
        val g = IdentityFixture(tags)
        g.marker = { if (it.id.value == "11") ContentMark.NONE else IdentityFixture.ownMark(it) }
        g.scan(track("10"), track("11")); g.remember()
        g.restart(); g.scan(track("10"), track("11")); g.remember()
        assertEquals(2, g.reads)
    }

    @Test fun theBackgroundPassSavesItsMarksAsItGoesAndAPassThatDiedIsNotStartedOver() {
        // A first pass over a large library reads a quarter of a megabyte a file. Saved once at its end, all of
        // it was lost with a process that was killed on the way, and every launch began again.
        val chunk = REMEMBER_MARKS_PER_COMMIT
        val count = 2 * chunk + 100
        val rows = (1..count).map { track(it.toString()) }.toTypedArray()
        val f = IdentityFixture(tags)
        f.scan(*rows)
        val registryWrites = f.disk.writes
        // What is on storage when the pass opens a file: what a process killed at that moment leaves behind.
        val onStorage = ArrayList<Triple<Int, String?, String?>>()
        val marksSaved = ArrayList<Int>()
        f.marker = {
            onStorage += Triple(f.disk.writes, f.disk.payload, f.marks.payload)
            marksSaved += f.markLines().size
            IdentityFixture.ownMark(it)
        }
        f.remember()
        assertEquals(count, f.markReads)
        // While the pass is still running the marks of each full chunk are there, and the registry was not written
        // for them: a mark changes no line of it.
        assertEquals(0, marksSaved[chunk - 1])
        assertEquals(chunk, marksSaved[chunk])
        assertEquals(chunk, marksSaved[2 * chunk - 1])
        assertEquals(2 * chunk, marksSaved[2 * chunk])
        assertEquals(2 * chunk, marksSaved.last())
        assertTrue(onStorage.all { it.first == registryWrites })
        assertEquals(count, f.markLines().size)
        assertEquals(registryWrites + 1, f.disk.writes, "the tags are saved once, at the end")
        // The process is killed after the first chunk: the next one reads only the rest for their marks.
        val killed = onStorage[chunk + 7]
        val g = IdentityFixture(tags)
        g.disk.payload = killed.second
        g.marks.payload = killed.third
        g.restart()
        g.scan(*rows); g.remember()
        assertEquals(count - chunk, g.markReads)
        assertEquals(count, g.markLines().size)
        assertEquals(f.marks.payload, g.marks.payload)
        assertEquals(f.disk.payload, g.disk.payload)
        // A pass that is cancelled saves what it read up to then, as it did, and the next reads the rest.
        val h = IdentityFixture(tags)
        h.scan(*rows)
        var checks = 0
        assertFailsWith<kotlinx.coroutines.CancellationException> {
            h.registry.remember { if (++checks > chunk + 30) throw kotlinx.coroutines.CancellationException("the library was published again") }
        }
        assertEquals(chunk + 30, h.markReads)
        assertEquals(chunk + 30, h.markLines().size)
        h.restart(); h.scan(*rows); h.remember()
        assertEquals(count, h.markReads)
        assertEquals(f.marks.payload, h.marks.payload)
        // Every save writes the whole file: a very large library is saved in larger steps, 64 times a pass.
        assertEquals(chunk, marksPerCommit(count))
        assertEquals(chunk, marksPerCommit(64 * chunk))
        assertEquals(1_562, marksPerCommit(100_000))
    }

    @Test fun aRowWithNoRevisionIsMarkedAtEveryPassAndItsMarkIsNotSaved() {
        // Nothing says whether such a file changed since it was read: as for its tags.
        val f = IdentityFixture(tags)
        val undated = track("10", "")
        f.scan(undated, track("11")); f.remember()
        f.scan(undated, track("11")); f.remember()
        assertEquals(3, f.reads)
        assertEquals(listOf("11"), f.markLines().map { it.substringBefore('|') })
    }
}
