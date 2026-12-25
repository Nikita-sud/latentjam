/*
 * Copyright (c) 2026 LatentJam Project
 * SPDX-License-Identifier: Apache-2.0
 */
package io.github.nikitasud.latentjam.app.sync

import io.github.nikitasud.latentjam.history.ListenEvent
import io.github.nikitasud.latentjam.history.ListenOrigin
import io.github.nikitasud.latentjam.history.ListenStart
import io.github.nikitasud.latentjam.history.PickSurface
import io.github.nikitasud.latentjam.library.Playlist
import io.github.nikitasud.latentjam.smart.TrackDescriptor
import io.github.nikitasud.latentjam.smart.TrackId
import kotlin.random.Random
import kotlin.test.Test
import kotlin.test.assertEquals
import kotlin.test.assertFailsWith
import kotlin.test.assertNotEquals
import kotlin.test.assertNull
import kotlin.test.assertTrue

class SyncPartsTest {
    @Test
    fun aPlaceAlwaysFitsBetweenTwoOthers() {
        val random = Random(1)
        val places = SyncPlaces.between(null, null, 3, "a1i").toMutableList()
        repeat(2_000) {
            val at = random.nextInt(places.size + 1)
            val count = random.nextInt(1, 4)
            val new = SyncPlaces.between(places.getOrNull(at - 1), places.getOrNull(at), count, "b2i")
            assertEquals(count, new.size)
            places.addAll(at, new)
        }
        assertEquals(places.sorted(), places)
        assertEquals(places.size, places.toSet().size)
        assertTrue(places.all(SyncPlaces::isPlace))
    }

    @Test
    fun aLongListKeepsShortPlaces() {
        val places = SyncPlaces.between(null, null, 30_000, "a1i")
        assertTrue(places.all { it.length == 9 })
        val joined = SyncPlaces.joined(places.first())
        assertTrue(joined > places.last())
        val after = SyncPlaces.between(joined, null, 1, "b2i").single()
        assertTrue(after > joined && after.length <= 10)
    }

    @Test
    fun aLongestRisingRunLeavesOutWhatWasDragged() {
        assertEquals(setOf(1, 2, 3), longestRising(listOf("d", "a", "b", "c")))
        assertEquals(setOf(0, 2), longestRising(listOf("a", null, "b")))
        assertEquals(1, longestRising(listOf("a", "a")).size)
        assertEquals(emptySet(), longestRising(emptyList()))
    }

    @Test
    fun monthsAreThoseOfTheCalendar() {
        assertEquals("1970-01", syncMonth(0))
        assertEquals("2024-02", syncMonth(1_709_251_199_999))
        assertEquals("2024-03", syncMonth(1_709_251_200_000))
        assertEquals("2026-12", syncMonth(1_798_761_599_999))
        assertEquals("2027-01", syncMonth(1_798_761_600_000))
    }

    @Test
    fun namesOfOtherFilesAreNotOurs() {
        val id = "0123456789abcdef"
        assertEquals(id, SyncNames.deviceOfState(SyncNames.state(id)))
        assertEquals(id to "2026-12", SyncNames.deviceAndMonth(SyncNames.history(id, "2026-12")))
        for (name in listOf(
            ".syncthing.latentjam-$id.ljsync.tmp", "latentjam-$id.sync-conflict-20261225-101010-ABCDEFG.ljsync",
            "latentjam-$id (1).ljsync", ".latentjam-$id.ljsync.icloud", "latentjam-$id.ljbackup",
        )) {
            assertNull(SyncNames.deviceOfState(name))
            assertNull(SyncNames.deviceAndMonth(name))
        }
    }

    private fun facts(title: String?, artist: String? = "Artist", album: String? = "Album", ms: Long? = 200_000) =
        SongFacts(title, artist, album, ms)

    private fun matcher(vararg songs: Pair<String, SongFacts>) = SongMatcher(SongIndex(songs.asSequence()))

    @Test
    fun aSongIsFoundByNamesAndLength() {
        val songs = matcher(
            "1" to facts("Song"), "2" to facts("Song", ms = 260_000), "3" to facts("Song", album = "Live"),
            "4" to facts("Track 01", artist = null, album = null),
        )
        assertEquals(listOf("1"), songs.matches(facts("  SONG ", ms = 201_900)))
        assertEquals(listOf("2"), songs.matches(facts("Song", ms = 259_000)))
        assertEquals(listOf("3"), songs.matches(facts("Song", album = "live")))
        assertEquals(emptyList(), songs.matches(facts("Song", album = "Remixes")))
        assertEquals(listOf("1", "3"), songs.matches(facts("Song", album = null)))
        assertEquals(emptyList(), songs.matches(facts("Song", artist = "Other")))
        assertEquals(emptyList(), songs.matches(facts("Track 01", artist = null, album = null, ms = 200_001)))
        assertEquals(listOf("4"), songs.matches(facts("Track 01", artist = null, album = null)))
        assertEquals(emptyList(), songs.matches(facts(null)))
    }

    @Test
    fun theFolderNameThatStandsForAnAlbumIsNotOne() {
        val track = TrackDescriptor(id = TrackId("1"), title = "Song", album = "Downloads", folderPath = "Music/Downloads")
        assertNull(songFacts(track).album)
        assertEquals("Real", songFacts(track.copy(album = "Real")).album)
    }

    @Test
    fun aListenComesBackAsItWas() {
        val full = ListenEvent(
            TrackId("r0"), 1_790_000_000_123, 150_000, 200_000, completed = false, skipped = true, shuffleMode = "SMART",
            listenedMs = 20_000, origin = ListenOrigin(ListenStart.SKIP_NEXT, 3, "folder:a\tb\\c", PickSurface.QUEUE, false), leftAtMs = 10_000,
        )
        val bare = ListenEvent(TrackId("r0"), 1_600_000_000_000, 0, null, completed = false, skipped = false)
        val month = listOf(full, bare)
        val read = ArrayList<ListenEvent>()
        val lines = SyncFormat.file(header(), monthLines(month) { facts("Song") })
        val reader = SyncFormat.Reader { f -> if (f[0] == "L") read += SyncFormat.listen(f) }
        lines.forEach(reader::accept)
        reader.end()
        assertEquals(month, read)
    }

    @Test
    fun oneListenHasOneKeyWhateverTheDeviceCallsItsSong() {
        val here = ListenEvent(TrackId("12"), 1_790_000_000_123, 150_000, 200_000, completed = false, skipped = false, listenedMs = 149_000)
        val there = here.copy(trackId = TrackId("song.mp3"), origin = ListenOrigin(ListenStart.USER_PICK), leftAtMs = 5)
        assertEquals(listenKey(here, facts("A")), listenKey(there, null))
        assertNotEquals(listenKey(here, null), listenKey(here.copy(startedAtMs = here.startedAtMs + 1), null))
        assertNotEquals(listenKey(here, null), listenKey(here.copy(listenedMs = 148_999), null))
    }

    @Test
    fun theOwnCopyOfTheStateComesBackWhole() {
        val state = SyncState("0123456789abcdef")
        state.first = false
        state.clock = 14
        state.comparedAtMs = 5
        state.songs["7"] = facts("Song \n", null, null, null)
        state.hearts["7"] = HeartMark(false, 12)
        state.aliases["pl-9"] = "pl-1"
        state.retired += "pl-9"
        state.lists["pl-1"] = ListMark(3, "Gym", 4, smart = true, smartStamp = 5, localId = "pl-7").apply {
            rows[RowKey("7", 2)] = RowMark(true, 13, "0000rsa1i", 14)
        }
        state.before = StoreView(listOf("7"), listOf(Playlist("pl-7", "Gym", listOf("7", "7")), Playlist("e", "Empty")))
        val lines = SyncFormat.file(header(), SyncFormat.kept(state)).toList()
        val read = SyncState("")
        val reader = SyncFormat.Reader(SyncFormat.keptReader(read))
        lines.forEach(reader::accept)
        reader.end()
        assertEquals(lines, SyncFormat.file(header(), SyncFormat.kept(read)).toList())
        assertEquals(14, read.clock)
        assertEquals(listOf(listOf("7", "7"), emptyList()), read.before!!.playlists.map { it.trackIds })
        assertEquals("pl-7", read.lists.getValue("pl-1").localId)
    }

    @Test
    fun whatIsOutOfRangeIsDamage() {
        fun read(vararg lines: String) {
            val reader = SyncFormat.Reader(SyncFormat.stateReader(SyncState("")))
            SyncFormat.file(header(), lines.asSequence()).forEach(reader::accept)
            reader.end()
        }
        read("S\tr0\tSong\t\t\t", "H\tr0\t1\t5", "X\ta later record")
        for (line in listOf("H\tr0\t1\t9223372036854775807", "H\tr0\t2\t5", "H\tr0\t1\t-1", "H\tr0", "A\ta\tb", "E\tnone\tr0\t1\t1\t1\ta\t1")) {
            assertFailsWith<SyncFormatException>(line) { read(line) }
        }
        assertFailsWith<SyncLaterFormatException> { SyncFormat.header("LATENTJAM-SYNC\t2\tanything") }
        assertFailsWith<SyncFormatException> { SyncFormat.header("PK\u0003\u0004") }
    }

    private fun header() = SyncHeader(SyncFileKind.STATE, "0123456789abcdef", "Pixel 9", 1, 2, "h")
}
