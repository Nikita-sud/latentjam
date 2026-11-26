/*
 * Copyright (c) 2026 LatentJam Project
 * SPDX-License-Identifier: Apache-2.0
 */
package io.github.nikitasud.latentjam.library

import io.github.nikitasud.latentjam.library.tags.ByteArraySource
import io.github.nikitasud.latentjam.library.tags.RandomAccessSource
import io.github.nikitasud.latentjam.library.tags.TrackIdentityTags
import io.github.nikitasud.latentjam.smart.TrackDescriptor
import io.github.nikitasud.latentjam.smart.TrackId
import kotlin.test.Test
import kotlin.test.assertEquals
import kotlin.test.assertNull
import kotlin.test.assertTrue

/**
 * What a scan may read of the files themselves. It runs under the registry's monitor and the library's scan lock,
 * and release 0.9.6 opened no file for a library without MusicBrainz ids: a scan opens at most [SCAN_MARK_READS]
 * files for their content marks, and the background pass reads the rest.
 */
internal class TrackScanReadsTest {
    private val untagged = TrackIdentityTags()
    private val moved = 200

    private fun row(id: Int, size: Long, generation: Long = 7) = identityRow(id.toString(), "song.mp3", 200, size, generation = generation)

    /**
     * A library of [moved] files without ids, scanned and read, and then reorganised by copy and delete: file `i` was
     * row `1000 + i` and is row `5000 + i`, with the same bytes. [size] is each file's size.
     */
    private class Reorganised(val fixture: IdentityFixture, val before: List<TrackDescriptor>, val after: List<TrackDescriptor>)

    private fun reorganised(trashVisible: Boolean = true, size: (Int) -> Long): Reorganised {
        val f = IdentityFixture(untagged, trashVisible)
        val before = (0 until moved).map { row(1000 + it, size(it)) }
        f.scan(*before.toTypedArray()); f.remember()
        f.later(days = 1)
        val marks = before.associate { (it.id.value.toInt() + 4000).toString() to IdentityFixture.ownMark(it) }
        f.marker = { marks[it.id.value] ?: IdentityFixture.ownMark(it) }
        val after = (0 until moved).map { row(5000 + it, size(it), generation = 9) }
        return Reorganised(f, before, after)
    }

    /** No row of [resolved] goes by the id of a file other than the one it holds the bytes of. */
    private fun assertNoWrongMatch(resolved: List<TrackDescriptor>, after: List<TrackDescriptor>): Int {
        var followed = 0
        for ((index, track) in resolved.withIndex()) {
            val own = after[index].id.value
            val original = (own.toInt() - 4000).toString()
            assertTrue(track.id.value == own || track.id.value == original, "row $own goes by ${track.id.value}")
            if (track.id.value == original) followed++
        }
        return followed
    }

    @Test fun aScanOpensNoMoreFilesForTheirMarksThanTheCapAndTheRestAreSupersededLater() {
        assertTrue(moved > 6 * SCAN_MARK_READS)
        val library = reorganised { 4_000_000L + it }
        val f = library.fixture
        val after = library.after.toTypedArray()
        val reads = f.reads
        val markReads = f.markReads
        val resolved = f.scan(*after)
        assertEquals(SCAN_MARK_READS, f.reads - reads, "files opened by the scan")
        // Each file has a size of its own here: the files that were read are followed, and no row is given the id
        // of another file.
        assertEquals(SCAN_MARK_READS, assertNoWrongMatch(resolved, library.after))
        assertEquals(emptyList(), f.registry.superseded())
        // The rest were registered as new tracks. The background pass reads them, and the next scan links each to
        // the track it took the place of: first seen after it, and a day ago.
        f.remember()
        assertEquals(moved, f.markReads - markReads, "each file is read for its mark once in all")
        val again = f.scan(*after)
        assertEquals(resolved.map { it.id }, again.map { it.id })
        val pairs = f.registry.superseded()
        assertEquals(moved - SCAN_MARK_READS, pairs.size)
        val newIds = resolved.map { it.id }.toSet()
        for (pair in pairs) {
            assertEquals(pair.gone.value.toInt() + 4000, pair.successor.value.toInt())
            assertTrue(pair.successor in newIds)
        }
    }

    @Test fun belowAndroid11TheRowsLeftByTheCapAreLinkedTooBecauseOneScanSawBothEnds() {
        // There a row that is gone cannot be told from one in a trash, and a copy made on another day supersedes
        // nothing. These files went and came in one scan, which is all a relocation ever asks: only the cap
        // kept them from being followed in it.
        val library = reorganised(trashVisible = false) { 4_000_000L + it }
        val f = library.fixture
        val after = library.after.toTypedArray()
        val resolved = f.scan(*after)
        assertEquals(SCAN_MARK_READS, assertNoWrongMatch(resolved, library.after))
        f.remember()
        f.later(days = 3)
        f.restart()
        assertEquals(resolved.map { it.id }, f.scan(*after).map { it.id })
        val pairs = f.registry.superseded()
        assertEquals(moved - SCAN_MARK_READS, pairs.size)
        for (pair in pairs) assertEquals(pair.gone.value.toInt() + 4000, pair.successor.value.toInt())
    }

    @Test fun rowsLeftUnreadByTheCapVetoLikeAnyUnreadFileThatMayBeACopy() {
        // Every file as large as every other, to the byte: a row that was not read may hold the bytes of any of
        // them, so no file is followed in this scan at all, and none wrongly.
        val library = reorganised { 4_000_000L }
        val f = library.fixture
        val after = library.after.toTypedArray()
        val reads = f.reads
        val resolved = f.scan(*after)
        assertEquals(SCAN_MARK_READS, f.reads - reads)
        assertEquals(0, assertNoWrongMatch(resolved, library.after))
        // Read by the background pass, each is the one copy of one track that went.
        f.remember()
        f.scan(*after)
        val pairs = f.registry.superseded()
        assertEquals(moved, pairs.size)
        for (pair in pairs) assertEquals(pair.gone.value.toInt() + 4000, pair.successor.value.toInt())
    }

    @Test fun newRowsAreReadBeforeRowsThatOnlyMightBeSecondCopies() {
        // Two files moved, of two sizes. Forty registered files as large as the first were changed in place since
        // they were read, and each of them may now hold its bytes. Read in the order of the rows they would use up
        // the cap, and the second file, which none of them can be, would not be read at all.
        val f = IdentityFixture(untagged)
        val stale = (0 until 40).map { row(100 + it, 4_000_000L) }
        val first = row(900, 4_000_000L)
        val second = row(901, 7_000_000L)
        f.scan(*(stale + first + second).toTypedArray()); f.remember()
        val changed = stale.map { row(it.id.value.toInt(), 4_000_000L, generation = 8) }
        val opened = ArrayList<String>()
        f.marker = {
            opened += it.id.value
            when (it.id.value) {
                "950" -> IdentityFixture.ownMark(first)
                "951" -> IdentityFixture.ownMark(second)
                else -> IdentityFixture.ownMark(it)
            }
        }
        val reads = f.reads
        // The moved files sort last, as titles late in the alphabet do.
        val resolved = f.scan(*(changed + row(950, 4_000_000L, generation = 9) + row(951, 7_000_000L, generation = 9)).toTypedArray())
        assertEquals(SCAN_MARK_READS, f.reads - reads)
        assertEquals(listOf("950", "951"), opened.take(2))
        assertEquals(TrackId("901"), resolved.last().id, "the second file is followed")
        // Ten of the forty were not read and are as large as the first: it is not taken for the file that moved.
        assertEquals(TrackId("950"), resolved[resolved.size - 2].id)
    }

    @Test fun filesFollowedByTheirReleaseTrackIdsAreAllReadAsIn096() {
        // Release 0.9.6 reads the tags of every new file in the scan when a file with a release-track id is gone,
        // and follows each. That is kept: the cap is on what this version added, the reads for the mark.
        val f = IdentityFixture(untagged)
        fun release(id: String) = TrackIdentityTags("00000000-0000-4000-8000-%012d".format(id.toInt() % 4000))
        f.reader = { release(it.id.value) }
        val before = (0 until 100).map { row(1000 + it, 4_000_000L + it) }
        f.scan(*before.toTypedArray()); f.remember()
        val after = (0 until 100).map { row(5000 + it, 4_100_000L + it, generation = 9) }
        val reads = f.reads
        val markReads = f.markReads
        val resolved = f.scan(*after.toTypedArray())
        assertEquals(before.map { it.id }, resolved.map { it.id })
        assertEquals(100, f.reads - reads)
        assertEquals(0, f.markReads - markReads, "retagged on the way, none is as large as a file that went")
        // And where they are as large, the marks of no more than the cap are read with the tags.
        val g = IdentityFixture(untagged)
        g.reader = { release(it.id.value) }
        g.scan(*before.toTypedArray()); g.remember()
        val same = (0 until 100).map { row(5000 + it, 4_000_000L + it, generation = 9) }
        val marksBefore = g.markReads
        assertEquals(before.map { it.id }, g.scan(*same.toTypedArray()).map { it.id })
        assertEquals(SCAN_MARK_READS, g.markReads - marksBefore)
    }

    @Test fun aFileOpenedForItsTagsAloneIsNotReadForItsMark() {
        // In a scan: a new file that is not as large as the file that went.
        val tagged = TrackIdentityTags("7058f71b-a82e-32b4-99fd-15a408ecb732")
        val f = IdentityFixture(tagged)
        f.scan(row(10, 4_800_000), row(11, 5_100_000)); f.remember()
        assertEquals(2, f.markReads)
        f.scan(row(11, 5_100_000), row(20, 6_000_000))
        assertEquals(3, f.reads)
        assertEquals(3, f.tagReads)
        assertEquals(2, f.markReads)
        // In the background pass: a file whose mark is on record and whose tags are not.
        f.remember()
        assertEquals(4, f.reads)
        assertEquals(3, f.markReads)
        val registry = Registry096.read(f.disk.payload!!)
        f.disk.payload = Registry096.write(registry.values.map { if (it.id == "11") it.copy(checked = null, tags = null) else it })
        f.restart()
        f.scan(row(11, 5_100_000), row(20, 6_000_000)); f.remember()
        assertEquals(5, f.reads)
        assertEquals(4, f.tagReads)
        assertEquals(3, f.markReads)
    }

    @Test fun oneOpeningReadsOnlyWhatIsAskedOfIt() {
        val bytes = ByteArray(40 * ContentMark.SLICE) { (it * 31).toByte() }
        fun counted(reads: MutableList<Pair<Long, Int>>) = object : RandomAccessSource {
            private val inner = ByteArraySource(bytes)
            override val length: Long get() = inner.length
            override fun read(offset: Long, count: Int): ByteArray? {
                reads += offset to count
                return inner.read(offset, count)
            }
        }
        val tags = TrackIdentityTags("7058f71b-a82e-32b4-99fd-15a408ecb732")
        // A reader of tags that looks at the first ten bytes, as for a file with no tag.
        val readTags: (RandomAccessSource) -> TrackIdentityTags? = { it.read(0, 10); tags }
        val tagReads = ArrayList<Pair<Long, Int>>()
        val tagsOnly = fileEvidenceOf(counted(tagReads), mark = false, tags = true, readTags = readTags)
        assertEquals(listOf(0L to 10), tagReads, "no slice is read for a mark nobody asked for")
        assertNull(tagsOnly.mark)
        assertEquals(tags, tagsOnly.tags)
        val markReads = ArrayList<Pair<Long, Int>>()
        val markOnly = fileEvidenceOf(counted(markReads), mark = true, tags = false, readTags = readTags)
        assertEquals(ContentMark.SLICES, markReads.size)
        assertEquals(contentMarkOf(ByteArraySource(bytes)), markOnly.mark)
        assertNull(markOnly.tags)
        val bothReads = ArrayList<Pair<Long, Int>>()
        val both = fileEvidenceOf(counted(bothReads), mark = true, tags = true, readTags = readTags)
        assertEquals(ContentMark.SLICES + 1, bothReads.size)
        assertEquals(markOnly.mark, both.mark)
        assertEquals(tags, both.tags)
    }
}
