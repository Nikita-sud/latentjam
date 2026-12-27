/*
 * Copyright (c) 2026 LatentJam Project
 * SPDX-License-Identifier: Apache-2.0
 */
package io.github.nikitasud.latentjam.app

import io.github.nikitasud.latentjam.library.tags.TrackRecordingIds
import io.github.nikitasud.latentjam.smart.ArrayVectorRow
import io.github.nikitasud.latentjam.smart.TrackDescriptor
import io.github.nikitasud.latentjam.smart.TrackId
import kotlinx.coroutines.test.runTest
import kotlin.test.Test
import kotlin.test.assertEquals
import kotlin.test.assertTrue

/** Files the sound cannot tell apart: every track here has one sound and one length. */
internal class ReleasePartsTest {

    private fun track(
        path: String,
        title: String? = null,
        album: String? = null,
        number: Int? = null,
        disc: Int? = null,
    ) = TrackDescriptor(
        id = TrackId(path),
        title = title,
        artist = "Reader",
        album = album,
        trackNumber = number,
        discNumber = disc,
        durationMs = 300_000L,
        folderPath = path.substringBeforeLast('/', "").takeIf { it.isNotEmpty() },
        fileName = path.substringAfterLast('/'),
    )

    private fun groups(vararg tracks: TrackDescriptor): Set<Set<String>> = audioDuplicateGroups(
        vectors = tracks.associate { it.id to floatArrayOf(1f, 0f) },
        durationsMs = tracks.associate { it.id to it.durationMs },
        parts = ReleaseParts(tracks.toList()),
    ).map { group -> group.map { it.value }.toSet() }.toSet()

    private fun assertApart(vararg tracks: TrackDescriptor) = assertEquals(emptySet<Set<String>>(), groups(*tracks))

    private fun assertCopies(vararg tracks: TrackDescriptor) =
        assertEquals(setOf(tracks.map { it.id.value }.toSet()), groups(*tracks))

    @Test
    fun partsOfOneBookAreNoCopiesOfEachOther() {
        assertApart(
            track("Book/a.mp3", "The Boy", "Book", number = 1),
            track("Book/b.mp3", "The Sea", "Book", number = 2),
            track("Book/c.mp3", "The Storm", "Book", number = 3),
        )
        // Every part titled as the book, in one folder or in a folder per disc.
        assertApart(track("Book/a.mp3", "Book", "Book", 1), track("Book/b.mp3", "Book", "Book", 2))
        assertApart(track("Book/CD1/a.mp3", "Book", "Book", 1, 1), track("Book/CD2/a.mp3", "Book", "Book", 1, 2))
        assertApart(track("Book/CD1/a.mp3", "Book", "Book", 1), track("Book/CD2/b.mp3", "Book", "Book", 2))
    }

    @Test
    fun filesOfOnePlaceAreCopies() {
        assertCopies(track("Book/a.mp3", "The Boy", "Book", 1), track("Book/b.mp3", "The Boy", "Book", 1))
        // A disc one of them does not name tells nothing.
        assertCopies(track("Book/a.mp3", "The Boy", "Book", 1), track("Book/b.mp3", "The Boy", "Book", 1, 2))
    }

    @Test
    fun oneSongOnTwoAlbumsOrEditionsIsStillFound() {
        assertCopies(track("Album/a.mp3", "Song", "Album", 4), track("Hits/b.mp3", "Song", "Hits", 9))
        assertCopies(track("Loose/01 Song.mp3", "Song", "Album"), track("Loose/02 Song.mp3", "Song", "Hits"))
        // The whole original edition, and one song of the longer one, where it has another number.
        assertCopies(track("Music/Album/a.mp3", "Song", "Album", 4), track("Download/b.mp3", "Song", "Album", 6))
        assertCopies(track("Music/Album/a.mp3", "Song", "Album", 4), track("Download/b.mp3", "Song (Remastered)", "Album", 6))
    }

    @Test
    fun aBookKeptInTwoFormatsPairsEachPartWithItself() {
        // In the order of the ids part 2 of one format comes right after part 1 of the other.
        val tracks = arrayOf(
            track("A/FLAC/1.flac", "Part 1", "Book", 1),
            track("A/MP3/2.mp3", "Part 2", "Book", 2),
            track("B/FLAC/2.flac", "Part 2", "Book", 2),
            track("B/MP3/1.mp3", "Part 1", "Book", 1),
        )
        assertEquals(
            setOf(setOf("A/FLAC/1.flac", "B/MP3/1.mp3"), setOf("A/MP3/2.mp3", "B/FLAC/2.flac")),
            groups(*tracks),
        )
        assertApart(track("FLAC/a.flac", "The Boy", "Book", 1), track("MP3/b.mp3", "The Sea", "Book", 2))
    }

    @Test
    fun partsOfTwoVolumesOfOneSeriesAreNoCopiesOfEachOther() {
        assertApart(track("B1/3.mp3", "Chapter 3", "Book 1", 3), track("B2/3.mp3", "Chapter 3", "Book 2", 3))
        assertApart(track("B1/3.mp3", "Chapter 3", "Book 1", 3), track("B2/9.mp3", "Chapter 9", "Book 2", 9))
        assertApart(track("B1/3.mp3", "The Boy", "Book 1", 3), track("B2/3.mp3", "The Sea", "Book 2", 3))
        // Numbered from an introduction on, so that no title has the number of its track.
        assertApart(
            track("B1/2.mp3", "Chapter 1", "Book (1)", 2),
            track("B1/3.mp3", "Chapter 2", "Book (1)", 3),
            track("B2/2.mp3", "Chapter 1", "Book (2)", 2),
            track("B2/3.mp3", "Chapter 2", "Book (2)", 3),
        )
        // Every part titled as the series, and volumes of one file each.
        assertApart(
            track("B1/1.mp3", "Book", "Book 1", 1),
            track("B1/2.mp3", "Book", "Book 1", 2),
            track("B2/1.mp3", "Book", "Book 2", 1),
            track("B2/2.mp3", "Book", "Book 2", 2),
        )
        assertApart(track("Books/a.mp3", "Book", "Book 001"), track("Books/b.mp3", "Book", "Book 002"))
        assertApart(track("Books/a.mp3", "Book 001", "Book 001"), track("Books/b.mp3", "Book 002", "Book 002"))
    }

    @Test
    fun volumesNumberedByWordsOrRomanNumeralsAreVolumesToo() {
        assertApart(track("B1/3.mp3", "Chapter 3", "Book One", 3), track("B2/3.mp3", "Chapter 3", "Book Two", 3))
        assertApart(track("B1/3.mp3", "Chapter 3", "Book IV", 3), track("B2/3.mp3", "Chapter 3", "Book IX", 3))
        assertCopies(track("H1/3.mp3", "Song", "Hits I", 3), track("H2/9.mp3", "Song", "Hits II", 9))
    }

    @Test
    fun oneSongOnTwoNumberedCompilationsIsStillFound() {
        assertCopies(track("N1/3.mp3", "Song", "Now 45", 3), track("N2/9.mp3", "Song", "Now 46", 9))
        assertCopies(track("N1/3.mp3", "Song", "Now 45", 3), track("N2/3.mp3", "Song (Remastered)", "Now 46", 3))
        assertCopies(track("N1/3.mp3", "Song 2", "Now 45", 3), track("N2/9.mp3", "Song 2", "Now 46", 9))
        // The title song of an album whose anniversary editions are numbered.
        val other = track("T1/1.mp3", "Opener", "Thriller 25", 1).copy(durationMs = 100_000L)
        val another = track("T2/1.mp3", "Opener", "Thriller 40", 1).copy(durationMs = 200_000L)
        assertEquals(
            setOf(setOf("T1/4.mp3", "T2/4.mp3")),
            groups(track("T1/4.mp3", "Thriller", "Thriller 25", 4), other, track("T2/4.mp3", "Thriller", "Thriller 40", 4), another),
        )
    }

    @Test
    fun untaggedPartsAreToldByTheNumberInTheirNames() {
        assertApart(track("Book/Part 001.mp3"), track("Book/Part 002.mp3"), track("Book/Part 010.mp3"))
        assertApart(track("Book/01.mp3"), track("Book/02.mp3"))
        assertApart(track("Book/CD1 - 02.mp3"), track("Book/CD2 - 01.mp3"))
        assertApart(track("Book/Part 001 (1).mp3"), track("Book/Part 002.mp3"))
        // Names alone say nothing of files that lie apart.
        assertCopies(track("One/01.mp3"), track("Two/02.mp3"))
    }

    @Test
    fun aMarkOfACopyIsNoPartNumber() {
        assertCopies(track("Music/song.mp3"), track("Music/song (1).mp3"), track("Music/song (2).mp3"))
        assertCopies(track("Music/song (1).mp3"), track("Music/song (2).mp3"))
        assertCopies(track("Music/song.mp3"), track("Music/song copy.mp3"), track("Music/song copy 2.mp3"))
        assertCopies(track("Music/Song - Copy.mp3"), track("Music/Song - Copy (2).mp3"))
        assertCopies(track("Music/song.mp3"), track("Music/song 2.mp3"), track("Music/song 3.mp3"))
        assertCopies(track("Music/Part 1.mp3"), track("Music/Part 01.flac"))
    }

    @Test
    fun threeOrMoreCountedFilesWithoutAnOriginalAreParts() {
        fun files(vararg paths: String) = paths.map { track(it) }.toTypedArray()
        // What Windows makes of several files renamed at once.
        assertApart(*files(*Array(30) { "Book/Book (${it + 1}).mp3" }))
        assertApart(*files("Book/Book (7).mp3", "Book/Book (8).mp3", "Book/Book (9).mp3"))
        assertApart(*files("B/Book (127).mp3", "B/Book (128).mp3", "B/Book (160).mp3"))
        assertApart(*files("B/Book 1 (1).mp3", "B/Book 1 (2).mp3", "B/Book 1 (3).mp3"))
        // No copy is numbered with a leading zero.
        assertApart(*files("B/Book (01).mp3", "B/Book (02).mp3"))
        assertCopies(*files("B/Book (01).mp3", "B/Book (1).flac"))
        // A copy of a part is found beside the other parts.
        for (copy in listOf("B/Book (2) (1).mp3", "B/Book (2) - Copy.mp3", "B/Book (2) copy 3.mp3", "B/Book (2).flac")) {
            assertEquals(
                setOf(setOf("B/Book (2).mp3", copy)),
                groups(*files("B/Book (1).mp3", "B/Book (2).mp3", copy, "B/Book (3).mp3")),
            )
        }
    }

    @Test
    fun countedCopiesStayCopies() {
        fun copies(vararg paths: String) = assertCopies(*paths.map { track(it) }.toTypedArray())
        copies("M/song.flac", "M/song (1).mp3", "M/song (2).mp3", "M/song (3).mp3")
        copies("M/Song - Copy (2).mp3", "M/Song - Copy (3).mp3", "M/Song - Copy (4).mp3")
        copies("M/Song (128).mp3", "M/Song (192).mp3", "M/Song (320).mp3")
        copies("M/Rec (20240101).mp3", "M/Rec (20240102).mp3", "M/Rec (20240103).mp3")
        // Names alone say nothing of files that lie apart.
        copies("A/song (1).mp3", "B/song (2).mp3", "C/song (3).mp3")
    }

    @Test
    fun datesIdsAndBitratesAreNoPartNumbers() {
        assertCopies(track("Music/AUD-20240101-WA0001.mp3"), track("Music/AUD-20240305-WA0007.mp3"))
        assertCopies(track("Music/song 128kbps.mp3"), track("Music/song 320 kbps.mp3"))
    }

    @Test
    fun aBareBitrateOrAMessageCounterIsNoPartNumber() {
        assertCopies(track("Music/Artist - Song 128.mp3"), track("Music/Artist - Song 320.mp3"))
        assertCopies(track("Music/Song_128.mp3"), track("Music/Song_320.mp3"))
        assertCopies(track("Music/Song [128].mp3"), track("Music/Song [320].mp3"))
        assertCopies(track("Music/AUD-20240101-WA0001.mp3"), track("Music/AUD-20240101-WA0007.mp3"))
    }

    @Test
    fun aPartWhoseNumberIsAlsoABitrateStaysAPart() {
        // Another part of the book beside them says what the numbers count.
        val parts = arrayOf(track("Book/Part 127.mp3"), track("Book/Part 128.mp3"), track("Book/Part 160.mp3"))
        assertApart(*parts)
        assertApart(track("Book/CD1 128.mp3"), track("Book/CD2 160.mp3"))
    }

    @Test
    fun anEqualRecordingIdOutweighsThePlaces() = runTest {
        val tracks = listOf(track("Album/a.mp3", "Song", "Album", 1), track("Album/b.mp3", "Reprise", "Album", 9))
        suspend fun found(ids: (TrackId) -> TrackRecordingIds?) = findAudioDuplicates(
            vectors = tracks.associate { it.id to ArrayVectorRow(floatArrayOf(1f, 0f)) },
            durationsMs = tracks.associate { it.id to it.durationMs },
            dismissed = DuplicateExclusions(emptyList()),
            readIds = { ids(it) },
            measureSoundMs = { error("no decode can join two parts") },
            parts = ReleaseParts(tracks),
        )
        assertEquals(listOf(tracks.map { it.id }), found { TrackRecordingIds("recording") })
        assertTrue(found { TrackRecordingIds(it.value) }.isEmpty())
        assertTrue(found { TrackRecordingIds(null, setOf("QMTH31100021")) }.isEmpty())
        assertTrue(found { null }.isEmpty())
    }

    @Test
    fun aLongBookLeavesRoomForOtherUndecidedPairs() = runTest {
        // 100 parts are 4,950 pairs, more than a scan keeps. The padded copy comes after them all and is still found.
        val book = (1..100).map { track("Book/$it.mp3", "Part $it", "Book", it) }
        val song = track("Songs/a.mp3", "Song", "Album", 1)
        val padded = track("Songs/b.mp3", "Song", "Hits", 1).copy(durationMs = 304_000L)
        val tracks = book + song + padded
        val found = findAudioDuplicates(
            vectors = tracks.associate { track ->
                track.id to ArrayVectorRow(if (track in book) floatArrayOf(1f, 0f) else floatArrayOf(0f, 1f))
            },
            durationsMs = tracks.associate { it.id to it.durationMs },
            dismissed = DuplicateExclusions(emptyList()),
            readIds = { null },
            measureSoundMs = { 299_000L },
            parts = ReleaseParts(tracks),
        )
        assertEquals(listOf(listOf(song.id, padded.id)), found)
    }
}
