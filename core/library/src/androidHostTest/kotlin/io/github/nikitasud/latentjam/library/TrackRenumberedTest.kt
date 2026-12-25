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

    /** A song and its own file under the number a new database gave it ([sameFile]), or a copy of it. */
    private fun pair(gone: String, successor: String, sameFile: Boolean = true) =
        SupersededTrack(TrackId(gone), TrackId(successor), sameFile)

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
        assertEquals(listOf(pair("10", "20", sameFile = false)), f.registry.superseded())
        f.rowIds = RowIds.NEW_DATABASE
        // The number of the song that went is another file's, and its successor's file has a new number.
        assertEquals(listOf("relocated:10:0", "20"), f.scan(song(12, id = 10), song(10, id = 57)).map { it.id.value })
        // The successor is a copy all the same: that the number went later does not make it the song's own file.
        assertEquals(listOf(pair("10", "20", sameFile = false)), f.registry.superseded())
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

    /** An MP3 at row [id] with a length and a size of its own. */
    private fun mp3(id: Int, ms: Long?, size: Long, modified: Long = 1_700_000_000, generation: Long = 7): TrackDescriptor =
        identityRow(id.toString(), "song.mp3", seconds = 0, size = size, modified = modified, generation = generation).copy(durationMs = ms)

    @Test fun twoSongsAboutAsLongThatSwapNumbersKeepTheirIds() {
        // Lengths less than a second apart are common in a library of some size: they do not make one file of two.
        val f = fixture()
        f.scan(mp3(10, 200_000, 4_800_000), mp3(11, 200_600, 5_100_000)); f.remember()
        f.later(days = 1)
        f.rowIds = RowIds.NEW_DATABASE
        val swapped = arrayOf(mp3(10, 200_600, 5_100_000, generation = 1), mp3(11, 200_000, 4_800_000, generation = 2))
        assertEquals(listOf("11", "10"), f.scan(*swapped).map { it.id.value })
        // One of them deleted meanwhile, each way round: what is on record of the other still tells.
        for ((row, id) in listOf(mp3(10, 200_600, 5_100_000, generation = 1) to "11", mp3(11, 200_000, 4_800_000, generation = 1) to "10")) {
            val g = fixture()
            g.scan(mp3(10, 200_000, 4_800_000), mp3(11, 200_600, 5_100_000)); g.remember()
            g.later(days = 1)
            g.rowIds = RowIds.NEW_DATABASE
            assertEquals(id, g.scan(row).single().id.value)
        }
    }

    @Test fun aNewFileAboutAsLongDoesNotTakeOverASongThatIsStillThere() {
        // The file at number 10 is on no record; the song that had the number is at 57.
        val f = fixture()
        f.scan(mp3(10, 200_000, 4_800_000)); f.remember()
        f.later(days = 1)
        f.rowIds = RowIds.NEW_DATABASE
        val rows = arrayOf(mp3(10, 200_600, 5_100_000, modified = 1_700_050_000, generation = 1), mp3(57, 200_000, 4_800_000, generation = 2))
        assertEquals(listOf("relocated:10:0", "10"), f.scan(*rows).map { it.id.value })
    }

    @Test fun aRetagInPlaceTogetherWithAProviderUpdateKeepsTheId() {
        val retagged = mp3(10, 200_400, 4_810_000, modified = 1_700_050_000, generation = 90)
        // Also beside another song about as long, and beside a copy of the file as it was, with its date.
        for (beside in listOf(emptyList(), listOf(mp3(11, 200_600, 5_100_000)), listOf(mp3(11, 200_000, 4_800_000)))) {
            val f = fixture()
            f.scan(mp3(10, 200_000, 4_800_000), *beside.toTypedArray()); f.remember()
            f.later(days = 1)
            f.rowIds = RowIds.NEW_DATABASE
            assertEquals(listOf("10") + beside.map { it.id.value }, f.scan(retagged, *beside.toTypedArray()).map { it.id.value })
        }
    }

    @Test fun aLengthThatIsNotKnownIsNoAgreementUnderANewDatabase() {
        for ((before, after) in listOf(200_000L to null, null to 200_000L, null to null)) {
            fun scanned(mode: RowIds, row: TrackDescriptor): String {
                val f = fixture()
                f.scan(mp3(10, before, 4_800_000)); f.remember()
                f.rowIds = mode
                return f.scan(row).single().id.value
            }
            assertEquals("relocated:10:0", scanned(RowIds.NEW_DATABASE, mp3(10, after, 5_100_000, generation = 1)))
            // The size still is one, and where the provider names no database nothing changes.
            assertEquals("10", scanned(RowIds.NEW_DATABASE, mp3(10, after, 4_800_000, generation = 1)))
            assertEquals("10", scanned(RowIds.UNVERSIONED, mp3(10, after, 15_100_000, generation = 1)))
        }
    }

    @Test fun aNumberFreeSinceTheRebuildIsNotBelievedForALengthAlone() {
        // Song 11 was deleted before the rebuild. Its number waits to be checked, and falls to a new file much later.
        fun afterTheRebuild() = fixture().also { f ->
            f.scan(mp3(10, 300_000, 7_000_000), mp3(11, 200_000, 4_800_000)); f.remember()
            f.later(days = 1)
            f.rowIds = RowIds.NEW_DATABASE
            f.scan(mp3(10, 300_000, 7_000_000, generation = 1))
            f.rowIds = RowIds.SAME_DATABASE
            f.later(days = 1)
        }
        val stays = mp3(10, 300_000, 7_000_000, generation = 1)
        val new = mp3(11, 200_600, 5_100_000, modified = 1_700_050_000, generation = 9)
        assertEquals(listOf("10", "relocated:11:0"), afterTheRebuild().scan(stays, new).map { it.id.value })
        // The song itself, indexed late.
        assertEquals(listOf("10", "11"), afterTheRebuild().scan(stays, mp3(11, 200_000, 4_800_000, generation = 9)).map { it.id.value })
        // A list that is lost says nothing of a row: an edit in place keeps its id then.
        val f = afterTheRebuild()
        f.unchecked = null
        f.restart()
        assertEquals(listOf("10", "11"), f.scan(stays, new).map { it.id.value })
    }

    @Test fun whatIsReadFromAFileOfAnotherSizeIsNotKept() {
        // The database was rebuilt while the background pass ran: number 10 opens song 11's file by then.
        val f = fixture(tagged)
        f.scan(song(10, 10), song(11, 11))
        val right = f.marker
        f.marker = { row -> right(if (row.id.value == "10") song(11, 10) else row) }
        f.remember()
        assertEquals(listOf("11"), f.markLines().map { it.substringBefore('|') })
        assertEquals(mapOf("10" to null, "11" to tagged), Registry096.read(f.disk.payload!!).mapValues { it.value.tags })
        // Nothing was recorded as read: the file is opened again, and kept when it is the one the row names.
        f.marker = right
        f.remember()
        assertEquals(listOf("10", "11"), f.markLines().map { it.substringBefore('|') })
        assertEquals(tagged, Registry096.read(f.disk.payload!!).getValue("10").tags)
    }

    @Test fun aFileIsOfAnotherSizeOnlyWhereBothSizesAreKnown() {
        val row = mp3(10, 200_000, 4_800_000)
        assertTrue(isOtherSize(row, 4_800_001))
        assertTrue(!isOtherSize(row, 4_800_000))
        // An empty file, or a mark that says there is none, and a row that names no size.
        assertTrue(!isOtherSize(row, 0))
        assertTrue(!isOtherSize(row.copy(sourceRevision = "android-mediastore-v1:-:1700000000:7"), 4_800_001))
        assertTrue(!isOtherSize(row.copy(sourceRevision = null), 4_800_001))
    }

    @Test fun aClockFarBehindDropsNothingOfTheSongsThatWait() {
        // The battery ran empty: the phone starts in 1970, and the app scans before the network sets the clock.
        val f = rebuilt(*(1..40).toList().toIntArray())
        val rows = (1..40).map { song(41 - it, id = it, generation = it.toLong()) }.toTypedArray()
        f.scan(*rows); f.remember()
        f.rowIds = RowIds.SAME_DATABASE
        val clock = f.now
        f.now = IdentityFixture.DAY_MS
        f.scan(*rows)
        assertEquals(40 - SCAN_MARK_READS, f.waiting().size)
        assertEquals(emptyList(), f.registry.superseded())
        f.now = clock + IdentityFixture.DAY_MS
        f.scan(*rows)
        assertEquals(40 - SCAN_MARK_READS, f.registry.superseded().size)
    }

    @Test fun aSongFoundRenumberedByAClockFarBehindStillWaits() {
        // Missed by the first scan of the new database, and its number is another song's when the clock is wrong.
        val f = rebuilt(10, 11)
        val stays = song(11, id = 11)
        f.scan(stays)
        f.rowIds = RowIds.SAME_DATABASE
        val clock = f.now
        f.now = IdentityFixture.DAY_MS
        f.scan(stays, song(12, id = 10))
        assertEquals(1, f.waiting().size)
        f.now = clock + IdentityFixture.DAY_MS
        assertEquals(listOf("11", "relocated:10:0", "10"), f.scan(stays, song(12, id = 10), song(10, id = 57)).map { it.id.value })
    }

    @Test fun aDeathBetweenTheTwoFilesDoesNotLoseTheSongsThatWait() {
        // The registry is saved with forty songs numbered anew, and what is kept beside it is not: the storage is
        // full by then, or the process ends. That file still names the songs by the numbers they had.
        for (trashVisible in listOf(true, false)) {
            val f = rebuilt(*(1..40).toList().toIntArray(), trashVisible = trashVisible)
            val rows = (1..40).map { song(41 - it, id = it, generation = it.toLong()) }.toTypedArray()
            f.marks.fail = true
            val first = f.scan(*rows).map { it.id }
            f.restart()
            f.marks.fail = false
            f.later(ms = 5_000)
            // The version was not recorded: this scan is under a new database again.
            assertEquals(first, f.scan(*rows).map { it.id })
            assertEquals(40 - SCAN_MARK_READS, f.waiting().size)
            f.restart()
            f.rowIds = RowIds.SAME_DATABASE
            f.scan(*rows); f.remember()
            f.later(days = 1)
            val last = f.scan(*rows).map { it.id }
            assertEquals(first, last)
            val owners = f.registry.superseded().associate { it.successor to it.gone }
            assertEquals((1..40).map { (41 - it).toString() }, last.map { (owners[it] ?: it).value })
            // A song that was followed in the first scan is as old as it was.
            val followed = first.first { it.value.startsWith("relocated").not() && it !in owners }
            assertEquals((f.now - 2 * IdentityFixture.DAY_MS - 5_000).toString(), f.firstSeen()[f.registry.sourceId(followed)])
        }
    }

    /**
     * Songs 10 and 11, a rebuilt database that the first scan met with no row yet, and then a scan under what is by
     * now the same database, whose evidence is not saved: song 10's number is another song's. The process ends.
     */
    private fun cutShort(vararg rows: TrackDescriptor, storage: Boolean, listFails: Boolean): IdentityFixture {
        val f = rebuilt(10, 11)
        f.scan()
        f.rowIds = RowIds.SAME_DATABASE
        f.later(ms = 5_000)
        f.marks.fail = true
        f.uncheckedFails = listFails
        runCatching { f.scan(*rows, storage = storage) }
        f.restart()
        f.marks.fail = false
        f.uncheckedFails = false
        f.later(ms = 5_000)
        return f
    }

    @Test fun aDeathBetweenTheTwoFilesDoesNotLoseASongRenumberedAfterTheFirstScan() {
        val rows = arrayOf(song(12, id = 10), song(11, id = 11))
        // The process ended before the list of unchecked rows was written, or the storage was full for one file only.
        for (listFails in listOf(true, false)) for (listLost in listOf(false, true)) {
            val f = cutShort(*rows, storage = true, listFails = listFails)
            if (listLost) f.unchecked = null
            // The song's file is indexed later still.
            assertEquals(listOf("relocated:10:0", "11"), f.scan(*rows).map { it.id.value })
            assertEquals(1, f.waiting().size, "$listFails $listLost")
            assertEquals(IdentityFixture.UNCHECKED_NONE, f.unchecked, "saved: every row has been judged")
            f.restart()
            assertEquals("10", f.scan(*rows, song(10, id = 57)).last().id.value, "$listFails $listLost")
        }
    }

    @Test fun aSongIsFollowedToARowTheScanThatWasCutShortRegistered() {
        val rows = arrayOf(song(12, id = 10), song(11, id = 11), song(10, id = 57))
        for (listFails in listOf(true, false)) {
            // With a card out nothing is linked in that scan: the file at row 57 is registered as a song of its own.
            val f = cutShort(*rows, storage = false, listFails = listFails)
            f.scan(*rows); f.remember()
            f.later(days = 1)
            f.scan(*rows)
            assertEquals(listOf(pair("10", "57")), f.registry.superseded(), "$listFails")
        }
    }

    @Test fun theListOfUncheckedRowsKeepsWhatItNamesUntilTheEvidenceIsSaved() {
        val f = rebuilt(10, 11)
        f.scan()
        val both = f.unchecked
        f.rowIds = RowIds.SAME_DATABASE
        f.marks.fail = true
        val rows = arrayOf(song(12, id = 10), song(11, id = 11))
        val ids = f.scan(*rows).map { it.id }
        assertEquals(both, f.unchecked)
        f.marks.fail = false
        assertEquals(ids, f.scan(*rows).map { it.id })
        assertEquals(IdentityFixture.UNCHECKED_NONE, f.unchecked)
        assertEquals(1, f.waiting().size)
    }

    @Test fun aSongLetGoOnPurposeIsNotTakenUpFromAnOldFile() {
        // Deleted long before the rebuild, its number taken by it, and the file beside the registry not saved.
        val f = fixture()
        f.scan(song(10, 10), song(11, 11)); f.remember()
        f.scan(song(11, 11))
        f.later(days = 400)
        f.rowIds = RowIds.NEW_DATABASE
        f.marks.fail = true
        val rows = arrayOf(song(12, id = 10), song(11, id = 11))
        f.scan(*rows)
        f.restart()
        f.marks.fail = false
        f.scan(*rows)
        assertEquals(emptyList(), f.waiting())
        assertEquals("57", f.scan(*rows, song(10, id = 57)).last().id.value)
    }

    @Test fun theRegistrySaysWhenWhatIsBesideItIsNotOnStorage() {
        // The library does not record the provider's version then, and the next scan is under a new database again.
        val f = rebuilt(10, 11)
        f.marks.fail = true
        val rows = arrayOf(song(11, id = 10), song(10, id = 11))
        f.scan(*rows)
        assertTrue(!f.registry.evidenceSaved())
        f.marks.fail = false
        f.scan(*rows)
        assertTrue(f.registry.evidenceSaved())
    }

    @Test fun aSongFollowedToItsNewNumberIsToldFromACopy() {
        // First scanned with the card out, so that the song is followed by its pair, a day or forty days later.
        for (days in listOf(1, 40)) {
            val f = rebuilt(10, 11)
            val rows = arrayOf(song(12, id = 10), song(11, id = 11), song(10, id = 57))
            f.scan(*rows, storage = false); f.remember()
            f.rowIds = RowIds.SAME_DATABASE
            f.later(days = days)
            f.scan(*rows)
            assertEquals(listOf(pair("10", "57")), f.registry.superseded(), "$days")
            // The same after a restart, a later scan and its question whether the pair still stands.
            f.restart()
            f.later(days = 1)
            f.scan(*rows)
            assertEquals(listOf(pair("10", "57")), f.registry.stillSuperseded(f.registry.superseded()), "$days")
            // Then that file is copied and deleted: where the song ends now is a copy.
            f.scan(*rows, song(10, id = 58)); f.remember()
            f.later(days = 1)
            f.scan(rows[0], rows[1], song(10, id = 58))
            assertEquals(
                setOf(pair("10", "58", sameFile = false), pair("57", "58", sameFile = false)),
                f.registry.superseded().toSet(), "$days",
            )
            // Once the app has acted, nothing is kept for longer than before.
            f.forget("10", "57")
            f.later(days = 31)
            f.scan(rows[0], rows[1], song(10, id = 58))
            assertEquals(emptyList(), f.waiting(), "$days")
        }
    }

    @Test fun aSongWhoseNumberWasNotDealtAgainIsNotToldFromACopy() {
        // Its row is only missing, as after a copy and a deletion: nothing on record says more.
        val f = rebuilt(10, 11)
        val rows = arrayOf(song(11, id = 11), song(10, id = 57))
        f.scan(*rows, storage = false); f.remember()
        f.later(days = 1)
        f.scan(*rows)
        assertEquals(listOf(pair("10", "57", sameFile = false)), f.registry.superseded())
    }

    @Test fun aHiddenSongIsHiddenUnderItsNewIdAndNoOtherIs() {
        val pairs = listOf(pair("10", "57"), pair("11", "58"), pair("20", "30", sameFile = false))
        assertEquals(setOf("57", "20", "99"), hiddenUnderNewIds(setOf("10", "20", "99"), pairs))
        // Repeated, and after the listener showed the song again, it changes nothing.
        assertEquals(setOf("57", "20", "99"), hiddenUnderNewIds(setOf("57", "20", "99"), pairs))
        assertEquals(setOf("20", "99"), hiddenUnderNewIds(setOf("20", "99"), pairs))
        assertEquals(emptySet(), hiddenUnderNewIds(emptySet(), pairs))
    }
}
