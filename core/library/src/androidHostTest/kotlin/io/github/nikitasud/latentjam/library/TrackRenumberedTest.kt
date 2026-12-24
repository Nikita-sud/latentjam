/*
 * Copyright (c) 2026 LatentJam Project
 * SPDX-License-Identifier: Apache-2.0
 */
package io.github.nikitasud.latentjam.library

import io.github.nikitasud.latentjam.library.tags.TrackIdentityTags
import io.github.nikitasud.latentjam.smart.TrackDescriptor
import io.github.nikitasud.latentjam.smart.TrackId
import kotlin.test.Test
import kotlin.test.assertEquals
import kotlin.test.assertTrue

/**
 * MediaStore rebuilt its database and numbered the files anew: a song's old number is another song's now. That says
 * nothing of where the first song's file is, and what is on record of its bytes still finds it.
 */
internal class TrackRenumberedTest {
    private val untagged = TrackIdentityTags()
    private val tagged = TrackIdentityTags("7058f71b-a82e-32b4-99fd-15a408ecb732", "b1a9c0e9-d987-4042-ae91-78d6a3267d69")

    /** Song [song] at row [id]. A song is told by its size: no two songs here are as large or as long. */
    private fun song(song: Int, id: Int, generation: Long = 7): TrackDescriptor =
        identityRow(id.toString(), "song.mp3", seconds = 180 + 2 * song, size = 4_000_000L + 10_000 * song, generation = generation)

    /** Files whose bytes follow from their size, wherever they lie. */
    private fun fixture(tags: TrackIdentityTags = untagged, trashVisible: Boolean = true) =
        IdentityFixture(tags, trashVisible).also { f ->
            f.marker = { row -> Revision.of(row.sourceRevision.orEmpty()).bytes!!.let { ContentMark(it, it * 31, 7) } }
        }

    /** The songs [songs] at the rows of their numbers, scanned and read, and a day later a rebuilt database. */
    private fun rebuilt(vararg songs: Int, tags: TrackIdentityTags = untagged, trashVisible: Boolean = true) =
        fixture(tags, trashVisible).also { f ->
            f.scan(*songs.map { song(it, it) }.toTypedArray()); f.remember()
            f.later(days = 1)
            f.rowIds = RowIds.NEW_DATABASE
        }

    private fun pair(gone: String, successor: String) = SupersededTrack(TrackId(gone), TrackId(successor))

    /** The lines beside the registry for tracks that wait for their file. */
    private fun IdentityFixture.waiting(): List<String> = marks.payload!!.split('\n').filter { it.startsWith("r|gone:") }

    @Test fun twoSongsThatSwapNumbersKeepTheirIds() {
        for (tags in listOf(untagged, tagged)) {
            val f = rebuilt(10, 11, tags = tags)
            val swapped = arrayOf(song(11, id = 10, generation = 1), song(10, id = 11, generation = 2))
            assertEquals(listOf("11", "10"), f.scan(*swapped).map { it.id.value })
            assertEquals("11", f.registry.sourceId(TrackId("10")))
            assertEquals("10", f.registry.sourceId(TrackId("11")))
            f.restart()
            f.rowIds = RowIds.SAME_DATABASE
            assertEquals(listOf("11", "10"), f.scan(*swapped).map { it.id.value })
            assertEquals(emptyList(), f.waiting())
        }
    }

    @Test fun fortySongsNumberedAnewAreAllFollowed() {
        // More than one scan opens: the rest are linked once the background pass has read them, whether or not the
        // process lived through it, and also where the trash cannot be seen.
        for (trashVisible in listOf(true, false)) for (dies in listOf(false, true)) {
            val f = rebuilt(*(1..40).toList().toIntArray(), trashVisible = trashVisible)
            val rows = (1..40).map { song(41 - it, id = it, generation = it.toLong()) }.toTypedArray()
            val first = f.scan(*rows)
            assertEquals(40 + SCAN_MARK_READS, f.markReads, "a scan opens no more files than before")
            assertEquals(40, first.map { it.id }.toSet().size)
            if (dies) f.restart()
            f.rowIds = RowIds.SAME_DATABASE
            f.scan(*rows); f.remember()
            if (dies) f.restart()
            f.later(days = 1)
            val last = f.scan(*rows)
            assertEquals(first.map { it.id }, last.map { it.id })
            val owners = f.registry.superseded().associate { it.successor to it.gone }
            assertEquals(40 - SCAN_MARK_READS, owners.size)
            assertEquals((1..40).map { (41 - it).toString() }, last.map { (owners[it.id] ?: it.id).value })
            assertEquals(f.disk.payload, Registry096.rewritten(f.disk.payload!!))
        }
    }

    @Test fun equalFilesAreNotLinked() {
        // Rows 10 and 11 held the same bytes; song 12 has row 10 now.
        fun twins() = fixture().also { f ->
            f.scan(song(10, 10), song(10, 11), song(12, 12)); f.remember()
            f.later(days = 1)
            f.rowIds = RowIds.NEW_DATABASE
        }
        for (rows in listOf(
            arrayOf(song(12, 10), song(10, 20), song(10, 21)),
            // Only one of the two is still there: nothing says which.
            arrayOf(song(12, 10), song(10, 20)),
            arrayOf(song(12, 10), song(13, 11), song(10, 20)),
        )) {
            val f = twins()
            val ids = f.scan(*rows).map { it.id.value }
            assertEquals("12", ids.first())
            assertTrue(ids.none { it == "10" || it == "11" }, "$ids")
            f.rowIds = RowIds.SAME_DATABASE
            f.remember(); f.later(days = 1)
            assertEquals(ids, f.scan(*rows).map { it.id.value })
            assertEquals(emptyList(), f.registry.superseded())
        }
    }

    @Test fun aSongWhoseFileIsIndexedLaterIsFollowedThen() {
        // The first scan met a provider that was still indexing: song 10's number is taken, its file not there yet.
        val f = rebuilt(10, 11)
        val other = song(12, id = 10)
        val stays = song(11, id = 11)
        assertEquals("relocated:10:0", f.scan(other, stays).first().id.value)
        val line = f.waiting().single()
        // Nine fields, as release 0.9.9 reads them, under a row number no file has.
        assertEquals(9, line.split('|').size, line)
        f.restart()
        f.rowIds = RowIds.SAME_DATABASE
        f.later(days = 1)
        assertEquals(listOf("relocated:10:0", "11", "10"), f.scan(other, stays, song(10, id = 57)).map { it.id.value })
        assertEquals(emptyList(), f.waiting())
    }

    @Test fun aSongFirstMissedAndThenFoundRenumberedIsFollowed() {
        // Song 10's row was not in the first scan of the new database at all, and is another song's in the next.
        val f = rebuilt(10, 11)
        val stays = song(11, id = 11)
        f.scan(stays)
        f.rowIds = RowIds.SAME_DATABASE
        f.later(days = 1)
        assertEquals(listOf("11", "relocated:10:0", "10"), f.scan(stays, song(12, id = 10), song(10, id = 57)).map { it.id.value })
    }

    @Test fun whileACardIsOutNothingIsLinkedAndTheEvidenceWaits() {
        for (days in listOf(1, 40)) {
            val f = rebuilt(10, 11)
            val rows = arrayOf(song(12, id = 10), song(11, id = 11), song(10, id = 57))
            assertEquals(listOf("relocated:10:0", "11", "57"), f.scan(*rows, storage = false).map { it.id.value })
            f.remember()
            f.restart()
            // However late the next scan is, the evidence is tried once before it is dropped.
            f.later(days = days)
            f.scan(*rows)
            assertEquals(listOf(pair("10", "57")), f.registry.superseded(), "$days")
        }
    }

    @Test fun aSongDeletedLongAgoClaimsNoNewFile() {
        // Deleted about when the database was rebuilt: its number is taken, and its file never comes.
        val f = rebuilt(10, 11)
        val rows = arrayOf(song(12, id = 10), song(11, id = 11))
        f.scan(*rows); f.remember()
        f.rowIds = RowIds.SAME_DATABASE
        f.later(days = 31)
        assertEquals("57", f.scan(*rows, song(10, id = 57)).last().id.value)
        assertEquals(emptyList(), f.registry.superseded())
        // The evidence was dropped with that scan, and no later one looks for the song again.
        f.remember(); f.scan(*rows, song(10, id = 57))
        assertEquals(emptyList(), f.registry.superseded())
        assertEquals(emptyList(), f.waiting())
        assertTrue(!f.registry.needsRelocationProbe(rows.toList() + song(10, id = 57), f.rowIds))
        // Deleted long before the rebuild, and its number taken by it.
        val g = fixture()
        g.scan(song(10, 10), song(11, 11)); g.remember()
        g.scan(song(11, 11))
        g.later(days = 400)
        g.rowIds = RowIds.NEW_DATABASE
        assertEquals("57", g.scan(*rows, song(10, id = 57)).last().id.value)
        assertEquals(emptyList(), g.waiting())
    }

    @Test fun aCopyKeptBesideTheSongIsNotTakenForItsRenumberedFile() {
        // Song 10 and a copy of it, first seen a day later: the copy keeps its row, the song's file is not indexed yet.
        val f = fixture()
        f.scan(song(10, 10)); f.remember()
        f.later(days = 1)
        f.scan(song(10, 10), song(10, 20)); f.remember()
        f.later(days = 1)
        f.rowIds = RowIds.NEW_DATABASE
        val rows = arrayOf(song(12, id = 10), song(10, 20))
        f.scan(*rows); f.remember()
        f.rowIds = RowIds.SAME_DATABASE
        f.later(days = 1)
        f.scan(*rows)
        assertEquals(emptyList(), f.registry.superseded())
    }

    @Test fun anotherRecordingIdVetoesTheMatch() {
        val f = rebuilt(10, tags = tagged)
        f.reader = { tagged.copy(recording = "11111111-1111-4111-8111-111111111111") }
        val rows = arrayOf(song(12, id = 10), song(10, id = 57))
        assertEquals("57", f.scan(*rows).last().id.value)
        f.remember(); f.later(days = 1)
        f.scan(*rows)
        assertEquals(emptyList(), f.registry.superseded())
    }

    @Test fun aSupersededSongWhoseNumberIsTakenStaysSuperseded() {
        val f = fixture()
        f.scan(song(10, 10)); f.remember()
        f.later(days = 1)
        f.scan(song(10, 10), song(10, 20)); f.remember()
        f.later(days = 1)
        f.scan(song(10, 20))
        assertEquals(listOf(pair("10", "20")), f.registry.superseded())
        f.rowIds = RowIds.NEW_DATABASE
        // The number of the song that went is another file's, and its successor's file has a new number.
        assertEquals(listOf("relocated:10:0", "20"), f.scan(song(12, id = 10), song(10, id = 57)).map { it.id.value })
        assertEquals(listOf(pair("10", "20")), f.registry.superseded())
        assertEquals(emptyList(), f.waiting())
    }

    @Test fun aNumberThatIsARowOutsideTheLibraryIsNotTakenForGone() {
        // Not music, or in the trash: it may be the song's own file, as after an update of the provider.
        val f = rebuilt(10)
        assertEquals("57", f.scan(song(10, id = 57), present = setOf("10", "57")).single().id.value)
    }

    @Test fun underTheSameDatabaseANumberIsStillBelieved() {
        for (mode in listOf(RowIds.SAME_DATABASE, RowIds.UNVERSIONED)) {
            val f = rebuilt(10, 11)
            f.rowIds = mode
            val rows = arrayOf(song(11, id = 10), song(10, id = 11), song(10, id = 57))
            assertEquals(listOf("10", "11", "57"), f.scan(*rows).map { it.id.value }, "$mode")
            assertEquals(emptyList(), f.waiting())
        }
    }
}
