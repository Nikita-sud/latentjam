/*
 * Copyright (c) 2026 LatentJam Project
 * SPDX-License-Identifier: Apache-2.0
 */
package io.github.nikitasud.latentjam.app.sync

import io.github.nikitasud.latentjam.smart.TrackId
import kotlin.test.Test
import kotlin.test.assertEquals
import kotlin.test.assertNotEquals
import kotlin.test.assertTrue
import kotlinx.coroutines.sync.withLock
import kotlinx.coroutines.test.runTest

class FolderSyncTest {
    private val clock = TestClock()

    private fun device(name: String, seed: Int, vararg titles: String) =
        TestDevice(name, clock, seed).also { device -> titles.forEach { device.add(it) } }

    @Test
    fun twoDevicesEndWithTheSameHeartsListsAndListens() = runTest {
        val a = device("phone", 1, "X", "Y", "Z")
        val b = device("tablet", 2, "Z", "Y", "X")
        a.heart("X")
        a.newList("Gym", "X", "Y")
        a.listen("X", clock.next())
        clock.next()
        b.heart("Y")
        b.newList("Walk", "Z")
        b.listen("Z", clock.next())
        settle(a, b)
        for (device in listOf(a, b)) {
            assertEquals(setOf("X", "Y"), device.hearts().toSet())
            assertEquals(mapOf("Gym" to listOf("X", "Y"), "Walk" to listOf("Z")), device.lists())
            assertEquals(listOf("X", "Z"), device.listens().map { it.first })
        }
    }

    /** On iPhone a song's id is its path, and "?" is a letter of a file name like any other. */
    @Test
    fun aSongWhosePathBeginsWithAQuestionMarkIsNoAbsentSong() = runTest {
        val a = device("phone", 1, "B")
        val b = device("tablet", 2, "B")
        a.add("Q", id = "?/01 changes.mp3")
        b.add("Q")
        a.newList("Gym", "Q", "B")
        b.heart("Q")
        settle(a, b)
        clock.next()
        settle(a, b)
        for (device in listOf(a, b)) {
            assertEquals(listOf("Q", "B"), device.lists()["Gym"])
            assertEquals(listOf("Q"), device.hearts())
        }
    }

    @Test
    fun songsRenamedOneAfterAnotherKeepTheirHeartsAndRows() {
        fun mark(stamp: Long) = RowMark(present = true, stamp = stamp, place = "p$stamp", placeStamp = stamp)
        val state = SyncState("1")
        val list = ListMark(1, "Gym", 1)
        for ((n, id) in listOf("a", "b", "d").withIndex()) list.rows[RowKey(id, 1)] = mark(n + 1L)
        state.lists["l"] = list
        state.hearts["a"] = HeartMark(true, 5)
        state.rename(listOf("a" to "b", "b" to "c", "d" to "e", "e" to "f", "x" to "y", "f" to "f"))
        assertEquals(setOf(RowKey("c", 1), RowKey("f", 1)), list.rows.keys)
        assertEquals(3, list.rows.getValue(RowKey("f", 1)).stamp)
        assertEquals(mapOf("c" to HeartMark(true, 5)), state.hearts.toMap())
    }

    @Test
    fun aSecondPassWritesNothing() = runTest {
        val a = device("phone", 1, "X", "Y")
        val b = device("tablet", 2, "X", "Y")
        a.heart("X")
        a.newList("Gym", "Y", "X")
        a.listen("Y", clock.next())
        settle(a, b)
        val writes = a.folder.writes + b.folder.writes
        val listsBefore = b.playlists.revision.value
        repeat(3) {
            clock.next(60_000)
            a.sync.pass()
            b.sync.pass()
            carry(a, b)
        }
        assertEquals(writes, a.folder.writes + b.folder.writes)
        assertEquals(listsBefore, b.playlists.revision.value)
        assertEquals(1, b.listens().size)
    }

    @Test
    fun aHeartTakenBackStaysAwayEvenWhenAnOldDeviceComesLate() = runTest {
        val a = device("phone", 1, "X")
        val b = device("tablet", 2, "X")
        val c = device("old", 3, "X")
        a.heart("X")
        settle(a, b, c)
        clock.next()
        b.heart("X")
        settle(a, b)
        assertEquals(emptyList(), a.hearts())
        clock.next()
        settle(a, b, c)
        for (device in listOf(a, b, c)) assertEquals(emptyList(), device.hearts())
    }

    @Test
    fun songsAddedOnBothSidesOfOneListAreBothKept() = runTest {
        val a = device("phone", 1, "U", "V", "W", "X")
        val b = device("tablet", 2, "U", "V", "W", "X")
        a.newList("Gym", "U", "V")
        settle(a, b)
        a.addTo("Gym", "W")
        clock.next()
        b.addTo("Gym", "X")
        settle(a, b)
        assertEquals(setOf("U", "V", "W", "X"), a.lists().getValue("Gym").toSet())
        assertEquals(a.lists(), b.lists())
    }

    @Test
    fun aRowMovedHereAndRemovedThereIsRemoved() = runTest {
        val a = device("phone", 1, "U", "V", "W")
        val b = device("tablet", 2, "U", "V", "W")
        a.newList("Gym", "U", "V", "W")
        settle(a, b)
        b.removeFrom("Gym", "U")
        clock.next()
        a.reorder("Gym", "V", "W", "U")
        settle(a, b)
        assertEquals(listOf("V", "W"), a.lists()["Gym"])
        assertEquals(a.lists(), b.lists())
    }

    @Test
    fun oneDraggedRowChangesOnlyItsOwnPlace() = runTest {
        val a = device("phone", 1, "1", "2", "3", "4", "5")
        val b = device("tablet", 2, "1", "2", "3", "4", "5")
        a.newList("Gym", "1", "2", "3", "4", "5")
        settle(a, b)
        a.reorder("Gym", "5", "1", "2", "3", "4")
        clock.next()
        b.reorder("Gym", "1", "3", "2", "4", "5")
        settle(a, b)
        assertEquals(a.lists(), b.lists())
        val order = a.lists().getValue("Gym")
        assertEquals("5", order.first())
        assertTrue(order.indexOf("3") < order.indexOf("2"))
    }

    @Test
    fun aDeletedListKeepsTheSongItsDeleterHadNotSeen() = runTest {
        val a = device("phone", 1, "U", "V")
        val b = device("tablet", 2, "U", "V")
        a.newList("Gym", "U")
        settle(a, b)
        b.addTo("Gym", "V")
        clock.next()
        a.delete("Gym")
        settle(a, b)
        assertEquals(mapOf("Gym" to listOf("V")), a.lists())
        assertEquals(a.lists(), b.lists())
        clock.next()
        a.delete("Gym")
        settle(a, b)
        assertEquals(emptyMap(), a.lists())
        assertEquals(emptyMap(), b.lists())
    }

    @Test
    fun twoListsOfOneNameBecomeOneAndKeepBothOrders() = runTest {
        val a = device("phone", 1, "U", "V", "W", "X", "Y", "Z")
        val b = device("tablet", 2, "U", "V", "W", "X", "Y", "Z")
        val own = a.newList("Gym", "U", "V", "W")
        clock.next()
        b.newList("Gym", "X", "Y", "Z")
        // Both write before either has read the other.
        a.sync.pass()
        b.sync.pass()
        carry(a, b)
        settle(a, b)
        assertEquals(a.lists(), b.lists())
        val rows = a.lists().getValue("Gym")
        assertEquals(1, a.playlists.all().size)
        assertEquals(1, b.playlists.all().size)
        assertEquals(setOf(listOf("U", "V", "W"), listOf("X", "Y", "Z")), setOf(rows.take(3), rows.drop(3)))
        assertEquals(own.id, a.list("Gym").id)
    }

    @Test
    fun twoListsOfOneNameOnOneDeviceStayTwo() = runTest {
        val a = device("phone", 1, "U", "V")
        val b = device("tablet", 2, "U", "V")
        a.newList("Gym", "U")
        clock.next()
        a.newList("Gym", "V")
        settle(a, b)
        assertEquals(2, a.playlists.all().size)
        assertEquals(2, b.playlists.all().size)
    }

    @Test
    fun aDeathBeforeTheStateIsSavedDoesNotTurnOthersDecisionsIntoNewOnes() = runTest {
        for (write in 0..8) {
            val a = device("phone", 1, "X", "Y")
            val b = device("tablet", 2, "X", "Y")
            settle(a, b)
            clock.next()
            b.heart("X")
            b.newList("Gym", "X", "Y")
            b.sync.pass()
            carry(a, b)
            a.dieAtWrite = write
            a.sync.pass()
            a.dieAtWrite = null
            clock.next()
            // B changes its mind before A runs again.
            b.heart("X")
            b.removeFrom("Gym", "Y")
            clock.next()
            a.start()
            a.sync.noteEdits()
            settle(a, b)
            assertEquals(emptyList(), a.hearts(), "died at write $write")
            assertEquals(mapOf("Gym" to listOf("X")), a.lists(), "died at write $write")
            assertEquals(a.lists(), b.lists())
        }
    }

    @Test
    fun anEditMadeRightAfterADeathDoesNotRemoveWhatHadNotArrived() = runTest {
        val a = device("phone", 1, "X", "Y")
        val b = device("tablet", 2, "X", "Y")
        settle(a, b)
        b.heart("X")
        b.sync.pass()
        carry(a, b)
        // The state is saved with B's heart in it, the store is not written.
        a.dieAtWrite = 1
        a.sync.pass()
        a.dieAtWrite = null
        a.start()
        clock.next()
        a.heart("Y")
        settle(a, b)
        assertEquals(setOf("X", "Y"), a.hearts().toSet())
        assertEquals(setOf("X", "Y"), b.hearts().toSet())
    }

    @Test
    fun aFileDeletedHereTakesNothingFromTheOtherDevice() = runTest {
        val a = device("phone", 1, "X", "Y")
        val b = device("tablet", 2, "X", "Y")
        a.heart("X")
        a.newList("Gym", "X", "Y")
        settle(a, b)
        val gone = a.id("X")
        a.removeFile(gone)
        a.playlists.removeTrack(a.list("Gym").id, TrackId(gone))
        a.sync.noteEdits()
        settle(a, b)
        assertEquals(listOf("X"), b.hearts())
        assertEquals(listOf("X", "Y"), b.lists()["Gym"])
        // Back under another id: heart, row and listens are its own again.
        a.add("X")
        clock.next()
        settle(a, b)
        assertEquals(listOf("X"), a.hearts())
        assertEquals(listOf("X", "Y"), a.lists()["Gym"])
    }

    @Test
    fun aListenOfADeletedFileStillReachesTheOtherDevice() = runTest {
        val a = device("phone", 1, "X", "Y")
        val b = device("tablet", 2, "X", "Y")
        a.sync.pass()
        a.listen("X", clock.next())
        a.sync.pass()
        a.removeFile(a.id("X"))
        a.folder.files.clear()
        a.sync.pass()
        carry(a, b)
        b.sync.pass()
        assertEquals(listOf("X"), b.listens().map { it.first })
    }

    @Test
    fun aSongThatArrivesLaterGetsItsHeartRowAndListens() = runTest {
        val a = device("phone", 1, "X", "Y")
        val b = device("tablet", 2, "Y")
        a.heart("X")
        a.newList("Gym", "X", "Y")
        a.listen("X", clock.next())
        settle(a, b)
        assertEquals(emptyList(), b.hearts())
        assertEquals(listOf("Y"), b.lists()["Gym"])
        assertEquals(1, b.sync.status.value.devices.single().absent)
        b.add("X")
        settle(a, b)
        assertEquals(listOf("X"), b.hearts())
        assertEquals(listOf("X", "Y"), b.lists()["Gym"])
        assertEquals(1, b.listens().size)
        assertEquals(listOf("X"), a.hearts())
    }

    @Test
    fun theHeartOfASecondCopyIsNotTheOnlyOne() = runTest {
        val a = device("phone", 1, "X")
        val b = device("tablet", 2)
        val first = b.add("X", 200_000)
        val second = b.add("X", 201_000)
        b.favorites.toggle(TrackId(first))
        b.favorites.toggle(TrackId(second))
        settle(a, b)
        assertEquals(listOf("X"), a.hearts())
        clock.next()
        b.favorites.toggle(TrackId(second))
        b.sync.noteEdits()
        settle(a, b)
        assertEquals(listOf("X"), a.hearts())
        assertEquals(listOf(TrackId(first)), b.favorites.all())
    }

    @Test
    fun copiesOfOneLengthGetWhatTheOtherDeviceKnows() = runTest {
        val a = device("phone", 1, "X")
        val b = device("tablet", 2, "X", "X")
        a.heart("X")
        a.listen("X", clock.next())
        settle(a, b)
        assertEquals(listOf("X"), b.hearts())
        assertEquals(1, b.listens().size)
        assertEquals(1, a.listens().size)
    }

    @Test
    fun mergedCopiesKeepWhatWasDecidedElsewhere() = runTest {
        val a = device("phone", 1, "X", "Y")
        val b = device("tablet", 2, "Y")
        val kept = b.add("X", 200_000)
        val copy = b.add("X", 201_500)
        b.playlists.create("Gym", listOf(TrackId(copy), TrackId(b.id("Y"))))
        b.favorites.toggle(TrackId(copy))
        settle(a, b)
        a.removeFrom("Gym", "X")
        clock.next()
        b.merge(copy, kept)
        settle(a, b)
        assertEquals(listOf("Y"), a.lists()["Gym"])
        assertEquals(a.lists(), b.lists())
        assertEquals(listOf("X"), a.hearts())
        assertEquals(listOf("X"), b.hearts())
    }

    @Test
    fun aDamagedOrCutFileChangesNothingAndIsReadWhenItIsWhole() = runTest {
        val a = device("phone", 1, "X", "Y")
        val b = device("tablet", 2, "X", "Y")
        a.heart("X")
        a.newList("Gym", "X", "Y")
        a.listen("Y", clock.next())
        a.sync.pass()
        for ((name, file) in a.folder.files.toMap()) {
            for (cut in 0 until file.first.size) b.folder.put(name, file.first.take(cut)).also {
                b.sync.pass()
                assertEquals(emptyList(), b.hearts())
                assertEquals(emptyMap(), b.lists())
            }
            b.folder.put(name, file.first.dropLast(2) + file.first.last())
            b.sync.pass()
            assertEquals(1, b.sync.status.value.unreadable)
            assertEquals(emptyList(), b.hearts())
            assertEquals(emptyList(), b.listens())
            b.folder.files.remove(name)
        }
        carry(a, b)
        b.sync.pass()
        assertEquals(listOf("X"), b.hearts())
        assertEquals(1, b.listens().size)
        assertEquals(0, b.sync.status.value.unreadable)
    }

    @Test
    fun anOwnFileCutShortIsWrittenAgainUnderTheSameDevice() = runTest {
        val a = device("phone", 1, "X")
        a.sync.pass()
        a.heart("X")
        a.folder.cutNextWriteAfter = 2
        a.sync.pass()
        assertEquals(SyncProblem.FAILED, a.sync.status.value.problem)
        a.start()
        a.sync.pass()
        assertEquals(1, a.folder.files.keys.count { it.endsWith(".ljsync") })
        val b = device("tablet", 2, "X")
        carry(a, b)
        b.sync.pass()
        assertEquals(listOf("X"), b.hearts())
    }

    @Test
    fun anOwnMonthCutShortIsWrittenAgainAlsoAfterAnotherFile() = runTest {
        val a = device("phone", 1, "X")
        a.sync.pass()
        a.listen("X", clock.next())
        a.folder.cutNextWriteAfter = 2
        a.sync.publish(withHistory = true)
        assertEquals(SyncProblem.FAILED, a.sync.status.value.problem)
        a.start()
        clock.next()
        // The heart is written first.
        a.heart("X")
        a.sync.pass()
        val b = device("tablet", 2, "X")
        carry(a, b)
        b.sync.pass()
        assertEquals(listOf("X"), b.hearts())
        assertEquals(1, b.listens().size)
        assertEquals(0, b.sync.status.value.unreadable)
    }

    @Test
    fun aClonedPhoneBecomesADeviceOfItsOwn() = runTest {
        val a = device("phone", 1, "X", "Y")
        a.heart("X")
        a.sync.pass()
        val clone = device("clone", 4)
        clone.songs.putAll(a.songs)
        clone.privateFiles.putAll(a.privateFiles)
        clone.favorites.toggle(TrackId(a.id("X")))
        clone.start()
        a.heart("Y")
        a.sync.pass()
        a.folder.files.forEach { (name, file) -> clone.folder.put(name, file.first) }
        clone.sync.pass()
        clone.sync.pass()
        assertEquals(2, clone.folder.files.keys.count { it.endsWith(".ljsync") })
        assertEquals(setOf("X", "Y"), clone.hearts().toSet())
    }

    @Test
    fun aClearedHistoryIsNotFilledAgainAndNewListensAre() = runTest {
        val a = device("phone", 1, "X")
        val b = device("tablet", 2, "X")
        a.listen("X", clock.next())
        settle(a, b)
        clock.next()
        a.clockOff = 86_400_000L * 365
        a.sync.clearingHistory { a.history.clear() }
        a.clockOff = 0
        settle(a, b)
        assertEquals(0, a.listens().size)
        assertEquals(1, b.listens().size)
        clock.next()
        b.listen("X", clock.next())
        settle(a, b)
        assertEquals(1, a.listens().size)
    }

    @Test
    fun withHistoryNotSavedNoneIsWrittenAndNoneTaken() = runTest {
        val a = device("phone", 1, "X")
        val b = device("tablet", 2, "X")
        b.savesHistory = false
        a.listen("X", clock.next())
        b.listen("X", clock.next())
        settle(a, b)
        assertEquals(1, a.listens().size)
        assertEquals(1, b.listens().size)
        assertTrue(b.folder.files.keys.none { it.endsWith(".ljhist") && "tablet" in b.folder.files.getValue(it).first.first() })
    }

    @Test
    fun aListenFromAClockAheadWaitsForItsTime() = runTest {
        val a = device("phone", 1, "X")
        val b = device("tablet", 2, "X")
        a.listen("X", clock.now + 86_400_000L)
        settle(a, b)
        assertEquals(0, b.listens().size)
        clock.next(2 * 86_400_000L)
        b.sync.pass()
        assertEquals(1, b.listens().size)
    }

    @Test
    fun anImportedListenIsOneWhateverTheLengthOfTheFile() = runTest {
        val a = device("phone", 1)
        val b = device("tablet", 2)
        a.add("X", 200_000)
        b.add("X", 201_000)
        val start = 1_600_000_000_000L
        for (device in listOf(a, b)) {
            val song = device.songs.values.single()
            device.history.record(
                io.github.nikitasud.latentjam.history.ListenEvent(
                    song.id, start, song.durationMs!!, song.durationMs, completed = true, skipped = false,
                ),
            )
        }
        settle(a, b)
        assertEquals(1, a.listens().size)
        assertEquals(1, b.listens().size)
    }

    @Test
    fun aRestoreThatReplacesEverythingRemovesNothingElsewhere() = runTest {
        val a = device("phone", 1, "X", "Y")
        val b = device("tablet", 2, "X", "Y")
        a.heart("X")
        a.newList("Gym", "X")
        settle(a, b)
        a.favorites.replace(listOf(TrackId(a.id("Y"))))
        a.playlists.replaceAll(emptyList())
        a.sync.replacedLocked()
        settle(a, b)
        assertEquals(setOf("X", "Y"), b.hearts().toSet())
        assertEquals(listOf("X"), b.lists()["Gym"])
    }

    @Test
    fun aReplacingRestoreCutShortRemovesNothingElsewhere() = runTest {
        val a = device("phone", 1, "X", "Y")
        val b = device("tablet", 2, "X", "Y")
        a.heart("X")
        a.newList("Gym", "X", "Y")
        a.newList("Run", "X")
        b.listen("Y", clock.next())
        settle(a, b)
        a.lock.withLock { a.sync.replacingLocked() }
        a.favorites.replace(listOf(TrackId(a.id("Y"))))
        a.playlists.replaceAll(a.playlists.all().filter { it.name == "Gym" }.map { it.copy(trackIds = it.trackIds.take(1)) })
        a.history.replace(emptyList())
        // The process ends before the restore can say that it is done.
        a.start()
        settle(a, b)
        for (device in listOf(a, b)) {
            assertEquals(setOf("X", "Y"), device.hearts().toSet())
            assertEquals(mapOf("Gym" to listOf("X", "Y"), "Run" to listOf("X")), device.lists())
            assertEquals(1, device.listens().size)
        }
        // What is taken out afterwards is the listener's own doing again.
        clock.next()
        a.favorites.toggle(TrackId(a.id("X")))
        a.sync.noteEdits()
        settle(a, b)
        assertEquals(listOf("Y"), b.hearts())
    }

    private suspend fun TestDevice.imported(title: String, atMs: Long) {
        val song = songs.getValue(id(title))
        history.record(
            io.github.nikitasud.latentjam.history.ListenEvent(
                song.id, atMs, song.durationMs!!, song.durationMs, completed = true, skipped = false,
            ),
        )
    }

    @Test
    fun aListenHeardHereAndImportedThereIsOne() = runTest {
        for (importFirst in listOf(false, true)) {
            val a = device("phone", 1, "X", "Y")
            val b = device("tablet", 2, "X", "Y")
            val heard = 1_600_000_000_321L
            a.listen("X", heard)
            b.imported("X", 1_600_000_030_000L)
            // Another song at that time, and the same one later, are listens of their own.
            b.imported("Y", 1_600_000_031_000L)
            b.imported("X", 1_600_000_330_000L)
            if (importFirst) settle(b, a) else settle(a, b)
            val expected = setOf("X" to heard, "Y" to 1_600_000_031_000L, "X" to 1_600_000_330_000L)
            assertEquals(expected, a.listens().toSet())
            assertEquals(3, a.listens().size)
            assertEquals(a.listens(), b.listens())
        }
    }

    @Test
    fun aListenOfASecondCopyIsTheImportedOneToo() = runTest {
        val a = device("phone", 1, "X")
        val second = a.add("X")
        val b = device("tablet", 2, "X")
        val heard = 1_600_000_000_321L
        a.history.record(a.listen("X", heard - 86_400_000).copy(trackId = TrackId(second), startedAtMs = heard))
        b.imported("X", 1_600_000_030_000L)
        settle(b, a)
        settle(a, b)
        assertEquals(listOf(heard - 86_400_000, heard), a.listens().map { it.second })
        assertEquals(a.listens(), b.listens())
    }

    @Test
    fun oneHistoryImportedToTheMinuteHereAndToTheSecondThereIsOne() = runTest {
        val a = device("phone", 1, "X")
        val b = device("tablet", 2, "X")
        val minute = 1_600_000_020_000L
        assertEquals(0, minute % 60_000)
        // Heard three times in a row, 200 s each.
        val starts = listOf(15_000L, 215_000L, 415_000L).map { minute + it }
        starts.forEach { b.imported("X", it) }
        starts.forEach { a.imported("X", it / 60_000 * 60_000) }
        settle(a, b)
        assertEquals(starts, a.listens().map { it.second })
        assertEquals(starts, b.listens().map { it.second })
    }

    @Test
    fun devicesAgreeOnListensHeardAndImportedInAnyMixture() = runTest {
        for (seed in 1..60) {
            val random = kotlin.random.Random(seed)
            val devices = List(3) { device("d$it", it + 1, "X", "Y") }
            val start = 1_600_000_020_000L
            for (device in devices) for (title in listOf("X", "Y")) {
                // One device's own listens never lie as close as two forms of one: the importer sees to it.
                var at = start + random.nextLong(150_000)
                repeat(8) {
                    when (random.nextInt(3)) {
                        0 -> device.listen(title, at)
                        1 -> device.imported(title, at / 1_000 * 1_000)
                        else -> device.imported(title, at / 60_000 * 60_000)
                    }
                    at += 200_000 + random.nextLong(250_000)
                }
            }
            repeat(3) { settle(*devices.shuffled(random).toTypedArray()) }
            val listens = devices.map { it.listens().sortedWith(compareBy({ it.first }, { it.second })) }
            assertEquals(listens[0], listens[1], "seed $seed")
            assertEquals(listens[0], listens[2], "seed $seed")
        }
    }

    @Test
    fun listensThatStandTogetherOnOneDeviceAreAllTakenOver() = runTest {
        val a = device("phone", 1, "X")
        val b = device("tablet", 2, "X")
        val first = 1_600_000_020_000L
        a.imported("X", first)
        // A later export of the same history: a repeat cut to the minute.
        b.imported("X", first)
        b.imported("X", first + 120_000)
        settle(a, b)
        assertEquals(listOf(first, first + 120_000), a.listens().map { it.second })
        assertEquals(a.listens(), b.listens())
    }

    @Test
    fun editsMadeWhileSyncWasOffAreNotNewerThanTheOthers() = runTest {
        val a = device("phone", 1, "X")
        val b = device("tablet", 2, "X")
        a.heart("X")
        settle(a, b)
        a.on = false
        a.heart("X")
        clock.next(1_000_000)
        b.heart("X")
        clock.next()
        b.heart("X")
        clock.next(1_000_000)
        a.on = true
        a.sync.started()
        settle(a, b)
        assertEquals(listOf("X"), a.hearts())
        assertEquals(listOf("X"), b.hearts())
    }

    @Test
    fun anOldCopyOfAListOnANewDeviceDoesNotBringBackItsRemovedRows() = runTest {
        val a = device("phone", 1, "U", "V", "W")
        val b = device("tablet", 2, "U", "V", "W")
        val old = a.newList("Gym", "U", "V")
        settle(a, b)
        a.removeFrom("Gym", "U")
        settle(a, b)
        val c = device("new", 3, "U", "V", "W")
        c.playlists.replaceAll(listOf(old.copy(trackIds = listOf("U", "V", "W").map(c::id), addedTrackIds = listOf("U", "V", "W").map(c::id))))
        carry(a, b, c)
        clock.next()
        settle(a, b, c)
        assertEquals(listOf("V", "W"), a.lists()["Gym"])
        assertEquals(a.lists(), c.lists())
    }

    @Test
    fun aRenamedListAndItsSmartMarkTravel() = runTest {
        val a = device("phone", 1, "X")
        val b = device("tablet", 2, "X")
        val list = a.newList("Gym", "X")
        settle(a, b)
        a.playlists.rename(list.id, "Sport \t \\ \n day")
        a.playlists.toggleIncludeInSmart(list.id)
        a.sync.noteEdits()
        settle(a, b)
        val there = b.playlists.all().single()
        assertEquals(a.playlists.all().single().name, there.name)
        assertTrue(there.includeInSmart)
        assertNotEquals("Gym", there.name)
    }

    @Test
    fun removingTheOwnFilesLeavesTheOthersAlone() = runTest {
        val a = device("phone", 1, "X")
        val b = device("tablet", 2, "X")
        a.heart("X")
        a.listen("X", clock.next())
        settle(a, b)
        var forgotten = false
        assertTrue(a.sync.leave(removeFiles = true) { forgotten = true })
        assertTrue(forgotten)
        assertTrue(a.folder.files.values.none { "\tphone\t" in it.first.first() })
        assertTrue(a.folder.files.isNotEmpty())
        assertEquals(listOf("X"), a.hearts())
        // The carrier brings one back: it is not taken for a cloned phone's.
        carry(b, a)
        val old = b.folder.files.entries.first { "\tphone\t" in it.value.first.first() && it.key.endsWith(".ljsync") }
        a.folder.put(old.key, old.value.first)
        a.sync.pass()
        assertEquals(1, a.folder.files.values.count { "\tphone\t" in it.first.first() && "\tstate\t" in it.first.first() })
    }

    @Test
    fun whatIsNewIsInTheFileWrittenOnLeavingTheApp() = runTest {
        val a = device("phone", 1, "X", "Y", "Z")
        val b = device("tablet", 2, "X", "Y", "Z")
        settle(a, b)
        a.heart("X")
        a.newList("Gym", "Y")
        a.listen("Z", clock.next())
        a.sync.publish(withHistory = true)
        carry(a, b)
        b.sync.pass()
        assertEquals(listOf("X"), b.hearts())
        assertEquals(mapOf("Gym" to listOf("Y")), b.lists())
        assertEquals(1, b.listens().size)
    }

    @Test
    fun aDeviceThatJoinsBeforeTheOthersFilesCameBringsNothingBack() = runTest {
        val a = device("phone", 1, "U", "V")
        val old = a.newList("Old", "V")
        val gym = a.newList("Gym", "U", "V")
        a.sync.pass()
        a.removeFrom("Gym", "U")
        a.delete("Old")
        val c = device("new", 3, "U", "V")
        fun there(list: io.github.nikitasud.latentjam.library.Playlist): io.github.nikitasud.latentjam.library.Playlist {
            val ids = list.trackIds.map { c.id(a.titleOf(it)) }
            return list.copy(trackIds = ids, addedTrackIds = ids)
        }
        c.playlists.replaceAll(listOf(there(old), there(gym)))
        clock.next(1_000_000)
        c.sync.pass()
        settle(a, c)
        assertEquals(mapOf("Gym" to listOf("V")), a.lists())
        assertEquals(a.lists(), c.lists())
    }

    @Test
    fun aSongTakenOutOfOneOfTwoListsOfANameStaysInTheOther() = runTest {
        val a = device("phone", 1, "U", "V")
        val b = device("tablet", 2, "U", "V")
        b.newList("Gym", "U", "V")
        b.sync.pass()
        clock.next()
        a.newList("Gym", "U", "V")
        a.sync.pass()
        a.removeFrom("Gym", "U")
        settle(a, b)
        assertEquals(setOf("U", "V"), a.lists().getValue("Gym").toSet())
        assertEquals(a.lists(), b.lists())
    }

    @Test
    fun aListDeletedWhereSomeOfItsSongsAreMissingIsDeletedEverywhere() = runTest {
        val a = device("phone", 1, "U", "V")
        val b = device("tablet", 2, "U", "V", "W")
        b.newList("Gym", "U", "V", "W")
        settle(a, b)
        assertEquals(listOf("U", "V"), a.lists()["Gym"])
        clock.next()
        a.delete("Gym")
        settle(a, b)
        assertEquals(emptyMap(), b.lists())
        assertEquals(emptyMap(), a.lists())
    }

    @Test
    fun aRemovalOfASongThatIsNotHereYetIsRemembered() = runTest {
        val a = device("phone", 1, "X")
        val b = device("tablet", 2)
        val c = device("old", 3, "X")
        b.add("Y")
        a.heart("X")
        settle(a, b, c)
        clock.next()
        a.heart("X")
        settle(a, b)
        // The old device's file still says that it is a favourite.
        b.add("X")
        b.sync.pass()
        assertEquals(emptyList(), b.hearts())
    }

    @Test
    fun undoOfADeletionBringsBackTheSongsThatAreNotHereToo() = runTest {
        val a = device("phone", 1, "U", "V")
        val b = device("tablet", 2, "U", "V", "W")
        b.newList("Gym", "U", "W", "V")
        settle(a, b)
        clock.next()
        val stored = a.list("Gym")
        a.delete("Gym")
        clock.next()
        assertTrue(a.playlists.restore(stored, 0))
        a.sync.noteEdits()
        settle(a, b)
        assertEquals(listOf("U", "W", "V"), b.lists()["Gym"])
        assertEquals(listOf("U", "V"), a.lists()["Gym"])
    }

    @Test
    fun aPlayElsewhereOfACopyMergedHereCountsForTheSongThatWasKept() = runTest {
        val a = device("phone", 1, "X", "X (Remaster)", "Y")
        val b = device("tablet", 2, "X", "X (Remaster)", "Y")
        settle(a, b)
        a.aside += a.id("X (Remaster)")
        a.merged[a.id("X (Remaster)")] = a.id("X")
        b.listen("X (Remaster)", clock.next())
        b.listen("Y", clock.next())
        settle(a, b)
        settle(a, b)
        assertEquals(listOf("X", "Y"), a.listens().map { it.first }.sorted())
        assertEquals(listOf("X (Remaster)", "Y"), b.listens().map { it.first }.sorted())
        // Shown again, the copy is a song of its own.
        a.aside.clear()
        b.listen("X (Remaster)", clock.next())
        settle(a, b)
        assertEquals(listOf("X", "X (Remaster)", "Y"), a.listens().map { it.first }.sorted())
    }

    @Test
    fun aHeartTakenAwayFromTheShownCopyLeavesTheHiddenOneToo() = runTest {
        val a = device("phone", 1, "X", "X")
        val b = device("tablet", 2, "X")
        val (hidden, shown) = a.songs.keys.toList()
        a.favorites.toggle(TrackId(hidden))
        a.sync.pass()
        a.aside += hidden
        settle(a, b)
        assertEquals(listOf("X"), b.hearts())
        assertTrue(shown in a.favorites.all().map { it.value })
        clock.next()
        a.favorites.toggle(TrackId(shown))
        a.sync.noteEdits()
        settle(a, b)
        assertEquals(emptyList(), a.favorites.all())
        assertEquals(emptyList(), b.hearts())
    }

    @Test
    fun aCopyPutOutOfSightAfterTheOtherWasRemovedKeepsItsOwn() = runTest {
        val a = device("phone", 1, "X", "X")
        val b = device("tablet", 2, "X")
        val (first, second) = a.songs.keys.toList()
        a.favorites.replace(listOf(TrackId(first), TrackId(second)))
        a.playlists.replaceAll(listOf(io.github.nikitasud.latentjam.library.Playlist("g", "Gym", listOf(first, second))))
        settle(a, b)
        clock.next()
        a.favorites.toggle(TrackId(second))
        a.playlists.removeTrack("g", TrackId(second))
        a.sync.noteEdits()
        settle(a, b)
        clock.next()
        a.aside += first
        settle(a, b)
        a.aside.clear()
        settle(a, b)
        assertEquals(listOf(first), a.favorites.all().map { it.value })
        assertEquals(listOf(first), a.playlists.all().single().trackIds)
        assertEquals(listOf("X"), b.hearts())
        assertEquals(listOf("X"), b.lists()["Gym"])
    }

    @Test
    fun undoOfADeletionKeepsTheOrderOfAddition() = runTest {
        val a = device("phone", 1, "U", "V", "W")
        val b = device("tablet", 2, "U", "V", "W")
        a.newList("Gym", "U", "V", "W")
        settle(a, b)
        clock.next()
        a.reorder("Gym", "W", "U", "V")
        settle(a, b)
        val stored = a.list("Gym")
        a.delete("Gym")
        assertTrue(a.playlists.restore(stored, 0))
        a.sync.noteEdits()
        settle(a, b)
        assertEquals(stored.addedTrackIds, a.list("Gym").addedTrackIds)
        assertEquals(listOf("W", "U", "V"), b.lists()["Gym"])
        assertEquals(listOf("U", "V", "W"), b.list("Gym").addedTrackIds.map(b::titleOf))
    }

    @Test
    fun undoKeepsTheOrderOfAdditionWhileARemovalWaitsToBeWritten() = runTest {
        val a = device("phone", 1, "U", "V", "W", "X", "X")
        val b = device("tablet", 2, "U", "V", "W", "X")
        val (hidden, shown) = a.songs.values.filter { it.title == "X" }.map { it.id.value }
        a.newList("Gym", "U", "V", "W")
        a.favorites.replace(listOf(TrackId(hidden), TrackId(shown)))
        settle(a, b)
        a.aside += hidden
        settle(a, b)
        clock.next()
        a.reorder("Gym", "W", "U", "V")
        settle(a, b)
        clock.next()
        a.favorites.toggle(TrackId(shown))
        a.sync.noteEdits()
        val stored = a.list("Gym")
        clock.next()
        a.delete("Gym")
        a.sync.noteEdits()
        clock.next()
        assertTrue(a.playlists.restore(stored, 0))
        a.sync.noteEdits()
        settle(a, b)
        assertEquals(stored.addedTrackIds, a.list("Gym").addedTrackIds)
        assertEquals(listOf("W", "U", "V"), b.lists()["Gym"])
        assertEquals(listOf("U", "V", "W"), b.list("Gym").addedTrackIds.map(b::titleOf))
        assertEquals(emptyList(), b.hearts())
    }

    @Test
    fun aCopyPutOutOfSightWhileSyncWasOffKeepsItsOwn() = runTest {
        val a = device("phone", 1, "X", "X")
        val b = device("tablet", 2, "X")
        val (first, second) = a.songs.keys.toList()
        a.favorites.replace(listOf(TrackId(first), TrackId(second)))
        settle(a, b)
        clock.next()
        a.favorites.toggle(TrackId(second))
        clock.next()
        a.aside += first
        a.sync.started()
        settle(a, b)
        a.aside.clear()
        settle(a, b)
        assertEquals(listOf(first), a.favorites.all().map { it.value })
        assertEquals(listOf("X"), b.hearts())
    }

    @Test
    fun aSecondCopyThatAListNamesIsNotJoinedByTheFirst() = runTest {
        val a = device("iphone", 1, "X", "X")
        val b = device("tablet", 2, "X")
        val (second, first) = a.songs.keys.toList()
        a.seconds += second
        a.favorites.toggle(TrackId(second))
        a.playlists.replaceAll(listOf(io.github.nikitasud.latentjam.library.Playlist("g", "Gym", listOf(second))))
        settle(a, b)
        assertEquals(listOf(second), a.favorites.all().map { it.value })
        assertEquals(listOf(second), a.playlists.all().single().trackIds)
        assertEquals(listOf("X"), b.hearts())
        a.favorites.replace(emptyList())
        a.sync.noteEdits()
        settle(a, b)
        clock.next()
        b.heart("X")
        settle(a, b)
        assertEquals(listOf(first), a.favorites.all().map { it.value })
    }

    @Test
    fun aHiddenCopyIsNotTheOneThatIsMeant() = runTest {
        val a = device("phone", 1, "X", "X")
        val b = device("tablet", 2, "X")
        val (hidden, shown) = a.songs.keys.toList()
        a.aside += hidden
        b.heart("X")
        b.newList("Gym", "X")
        b.listen("X", clock.next())
        settle(a, b)
        assertEquals(listOf(shown), a.favorites.all().map { it.value })
        assertEquals(listOf(shown), a.playlists.all().single().trackIds)
        assertEquals(shown, a.history.allEvents().single().trackId.value)
        clock.next()
        a.favorites.replace(emptyList())
        a.sync.noteEdits()
        settle(a, b)
        assertEquals(emptyList(), b.hearts())
    }

    @Test
    fun aReplacingRestoreIsFollowedByTheOtherDevicesListens() = runTest {
        val a = device("phone", 1, "X")
        val b = device("tablet", 2, "X")
        b.listen("X", clock.next())
        settle(a, b)
        a.history.replace(emptyList())
        a.lock.withLock { a.sync.replacedLocked() }
        settle(a, b)
        assertEquals(1, a.listens().size)
        assertEquals(1, b.listens().size)
    }

    @Test
    fun anEarlierFolderGetsWhatWasHeardMeanwhile() = runTest {
        val a = device("phone", 1, "X")
        a.listen("X", clock.next())
        a.sync.pass()
        val old = a.folder.files.toMap()
        a.folder.files.clear()
        a.listen("X", clock.next())
        a.sync.started()
        a.sync.pass()
        a.folder.files.clear()
        old.forEach { (name, file) -> a.folder.put(name, file.first) }
        a.sync.started()
        a.sync.pass()
        val b = device("tablet", 2, "X")
        settle(a, b)
        assertEquals(2, b.listens().size)
    }

    @Test
    fun heartTimesFromBeforeAreNotWrittenWhileHistoryIsNotSaved() = runTest {
        val a = device("phone", 1, "X")
        a.favorites.toggle(TrackId(a.id("X")))
        a.times.put(mapOf(TrackId(a.id("X")) to clock.now))
        a.savesHistory = false
        a.sync.pass()
        val heart = a.folder.files.values.single().first.single { it.startsWith("H") }
        assertTrue(heart.split('\t').last().toLong() < 1_000)
    }

    @Test
    fun aRemovalClearsBothCopies() = runTest {
        val a = device("phone", 1, "X")
        val b = device("tablet", 2, "X", "X")
        b.playlists.replaceAll(listOf(io.github.nikitasud.latentjam.library.Playlist("g", "Gym", b.songs.keys.toList())))
        b.favorites.replace(b.songs.keys.map(::TrackId))
        settle(a, b)
        clock.next()
        a.heart("X")
        a.removeFrom("Gym", "X")
        settle(a, b)
        assertEquals(emptyList(), a.hearts())
        assertEquals(emptyList(), b.hearts())
        assertEquals(emptyList(), b.lists()["Gym"])
    }

    @Test
    fun allHeartsTakenAwayAtOnceStayAway() = runTest {
        val a = device("phone", 1, "X", "Y")
        val b = device("tablet", 2, "X", "Y")
        a.heart("X")
        a.heart("Y")
        settle(a, b)
        clock.next()
        a.favorites.replace(emptyList())
        a.sync.noteEdits()
        settle(a, b)
        assertEquals(emptyList(), a.hearts())
        assertEquals(emptyList(), b.hearts())
    }

    @Test
    fun aHeartGivenRightAfterADeathIsTheNewestWordAboutTheSong() = runTest {
        val a = device("phone", 1, "X")
        val b = device("tablet", 2, "X")
        settle(a, b)
        clock.next()
        b.heart("X")
        settle(b)
        carry(b, a)
        // The phone ends after noting what the tablet said and before writing it into its own favourites.
        a.dieAtWrite = 1
        a.sync.pass()
        a.dieAtWrite = null
        a.start()
        a.sync.noteEdits()
        assertEquals(emptyList(), a.hearts())
        clock.next()
        b.heart("X")
        clock.next()
        a.heart("X")
        settle(a, b)
        assertEquals(listOf("X"), a.hearts())
        assertEquals(listOf("X"), b.hearts())
    }

    @Test
    fun storesLostBetweenTwoStartsAreFilledAgain() = runTest {
        val a = device("phone", 1, "X", "Y")
        val b = device("tablet", 2, "X", "Y")
        a.heart("X")
        a.newList("Gym", "Y")
        settle(a, b)
        a.favorites.replace(emptyList())
        a.playlists.replaceAll(emptyList())
        a.start()
        settle(a, b)
        assertEquals(listOf("X"), a.hearts())
        assertEquals(mapOf("Gym" to listOf("Y")), a.lists())
        assertEquals(listOf("X"), b.hearts())
    }

    @Test
    fun aClockInThePastDoesNotBringAClearedHistoryBack() = runTest {
        val a = device("phone", 1, "X")
        val b = device("tablet", 2, "X")
        a.listen("X", clock.next())
        settle(a, b)
        clock.next()
        a.sync.clearingHistory { a.history.clear() }
        a.clockOff = -86_400_000L * 365
        a.sync.pass()
        a.clockOff = 0
        b.listen("X", clock.next())
        settle(a, b)
        assertEquals(1, a.listens().size)
    }

    @Test
    fun oneFileThatCannotBeOpenedDoesNotStopTheOthers() = runTest {
        val a = device("phone", 1, "X", "Y")
        val b = device("tablet", 2, "X", "Y")
        val c = device("third", 3, "X", "Y")
        a.sync.pass()
        a.heart("X")
        b.heart("Y")
        b.listen("Y", clock.next())
        settle(b)
        settle(c)
        carry(b, a)
        carry(c, a)
        a.folder.closed += c.folder.files.keys.filter { "\tthird\t" in c.folder.files.getValue(it).first.first() }
        a.sync.pass()
        assertEquals(setOf("X", "Y"), a.hearts().toSet())
        assertEquals(1, a.listens().size)
        assertEquals(1, a.sync.status.value.unreadable)
        assertEquals(null, a.sync.status.value.problem)
    }

    @Test
    fun withHistoryNotSavedNoTimesAreWritten() = runTest {
        val a = device("phone", 1, "X", "Y")
        val b = device("tablet", 2, "X", "Y")
        a.savesHistory = false
        a.heart("X")
        a.newList("Gym", "X")
        a.sync.pass()
        clock.next()
        a.heart("Y")
        a.sync.pass()
        val own = a.folder.files.values.single().first
        assertTrue(own.filter { it.startsWith("H") || it.startsWith("E") }.all { line -> line.split('\t').none { (it.toLongOrNull() ?: 0) > 1_000 } })
        carry(a, b)
        b.sync.pass()
        assertEquals(setOf("X", "Y"), b.hearts().toSet())
        assertTrue(b.times.all().isEmpty())
    }

    @Test
    fun aRestoredBackupOfTheOtherDeviceDoublesNoPlaylist() = runTest {
        val a = device("phone", 1, "X", "Y")
        val b = device("tablet", 2, "X", "Y")
        a.newList("Gym", "X")
        b.newList("Gym", "Y")
        a.sync.pass()
        b.sync.pass()
        carry(a, b)
        settle(a, b)
        val backups = listOf(a to b, b to a).map { (to, from) ->
            to to from.playlists.all().map { list -> list.copy(trackIds = list.trackIds.map { to.id(from.titleOf(it)) }, addedTrackIds = emptyList()) }
        }
        for ((device, lists) in backups) {
            clock.next()
            device.lock.withLock { device.sync.replacingLocked() }
            device.playlists.replaceAll(lists)
            device.sync.replacedLocked()
            settle(a, b)
            for (each in listOf(a, b)) {
                assertEquals(listOf("Gym"), each.playlists.all().map { it.name })
                assertEquals(setOf("X", "Y"), each.lists().getValue("Gym").toSet())
            }
        }
    }

    @Test
    fun whatWasTakenOutWhileSyncWasOffStaysOutAfterAReplacingRestore() = runTest {
        val a = device("phone", 1, "X", "Y")
        val b = device("tablet", 2, "X", "Y")
        a.heart("X")
        a.newList("Gym", "X")
        a.newList("Run", "Y")
        settle(a, b)
        a.on = false
        clock.next()
        a.heart("X")
        a.delete("Gym")
        a.lock.withLock { a.sync.replacingLocked() }
        a.favorites.replace(emptyList())
        a.playlists.replaceAll(emptyList())
        a.sync.replacedLocked()
        clock.next()
        a.on = true
        a.sync.started()
        settle(a, b)
        for (device in listOf(a, b)) {
            assertEquals(mapOf("Run" to listOf("Y")), device.lists())
            assertEquals(emptyList(), device.hearts())
        }
    }

    @Test
    fun aDeletedPlaylistDoesNotComeBackEmpty() = runTest {
        val a = device("phone", 1, "U")
        val b = device("tablet", 2, "U", "V")
        a.newList("Gym", "U")
        settle(a, b)
        b.addTo("Gym", "V")
        clock.next()
        a.delete("Gym")
        settle(a, b)
        assertEquals(emptyMap(), a.lists())
        assertEquals(mapOf("Gym" to listOf("V")), b.lists())
        // It is not taken for deleted once more, and is there as soon as it has something to show.
        clock.next()
        a.sync.noteEdits()
        a.start()
        settle(a, b)
        assertEquals(mapOf("Gym" to listOf("V")), b.lists())
        a.add("V")
        settle(a, b)
        assertEquals(mapOf("Gym" to listOf("V")), a.lists())
    }

    @Test
    fun aPlaylistThatOutlivedItsDeletionCanBeEmptied() = runTest {
        for (noted in listOf(true, false)) {
            val a = device("phone", 1, "U", "V")
            val b = device("tablet", 2, "U", "V")
            a.newList("Gym", "U")
            settle(a, b)
            b.addTo("Gym", "V")
            clock.next()
            a.delete("Gym")
            settle(a, b)
            clock.next()
            if (noted) {
                a.removeFrom("Gym", "V")
            } else {
                a.playlists.removeTrack(a.list("Gym").id, TrackId(a.id("V")))
            }
            settle(a, b)
            assertEquals(mapOf("Gym" to emptyList()), a.lists())
            assertEquals(mapOf("Gym" to emptyList()), b.lists())
        }
    }

    @Test
    fun aFolderThatCannotBeWrittenStillGivesTheOtherDevicesListens() = runTest {
        val a = device("phone", 1, "X")
        val b = device("tablet", 2, "X")
        b.listen("X", clock.next())
        settle(b)
        copyOwn(b, a)
        a.heart("X")
        a.folder.cutNextWriteAfter = 0
        a.sync.pass()
        assertEquals(1, a.listens().size)
        assertEquals(SyncProblem.FAILED, a.sync.status.value.problem)
        settle(a, b)
        assertEquals(listOf("X"), b.hearts())
        assertEquals(1, a.listens().size)
    }

    @Test
    fun aDeletedPlaylistOfTheSameNameTakesNoOwnOneWithIt() = runTest {
        for (joinsLate in listOf(true, false)) {
            val a = device("phone", 1, "U", "W")
            val b = device("tablet", 2, "U", "V", "W")
            val c = device("player", 3, "U", "W")
            if (!joinsLate) settle(c)
            a.newList("Gym", "U")
            settle(a, b)
            b.addTo("Gym", "V")
            clock.next()
            a.delete("Gym")
            settle(a, b)
            clock.next()
            c.playlists.update { listOf(io.github.nikitasud.latentjam.library.Playlist("own-gym", "Gym", emptyList(), createdAtMs = clock.now)) + it }
            if (!joinsLate) c.sync.noteEdits()
            carry(a, b, c)
            settle(a, b, c)
            assertEquals(listOf("own-gym"), c.playlists.all().map { it.id })
            assertEquals(emptyList(), c.lists().getValue("Gym"))
        }
    }

    @Test
    fun aSongGoneWithItsFileDoesNotReviveADeletedPlaylist() = runTest {
        for (noted in listOf(true, false)) {
            val a = device("phone", 1, "U", "V")
            val b = device("tablet", 2, "U")
            a.newList("Gym", "U")
            settle(a, b)
            a.addTo("Gym", "V")
            clock.next()
            b.delete("Gym")
            settle(a, b)
            assertEquals(mapOf("Gym" to listOf("V")), a.lists())
            assertEquals(emptyMap(), b.lists())
            clock.next()
            val song = a.id("V")
            a.removeFile(song)
            a.playlists.removeTrack(a.list("Gym").id, TrackId(song))
            if (noted) {
                a.sync.noteEdits()
                a.sync.noteEdits()
                a.start()
            }
            settle(a, b)
            assertEquals(emptyMap(), a.lists())
            assertEquals(emptyMap(), b.lists())
        }
    }

    @Test
    fun whatWasAddedWhileSyncWasOffIsGoneWithAReplacingRestore() = runTest {
        val a = device("phone", 1, "X", "Y")
        val b = device("tablet", 2, "X", "Y")
        a.newList("Gym", "X")
        settle(a, b)
        a.on = false
        clock.next()
        a.heart("Y")
        a.newList("Run", "Y")
        a.addTo("Gym", "Y")
        a.lock.withLock { a.sync.replacingLocked() }
        a.favorites.replace(emptyList())
        a.playlists.replaceAll(emptyList())
        a.sync.replacedLocked()
        clock.next()
        a.on = true
        a.sync.started()
        settle(a, b)
        for (device in listOf(a, b)) {
            assertEquals(mapOf("Gym" to listOf("X")), device.lists())
            assertEquals(emptyList(), device.hearts())
        }
    }

    @Test
    fun whatTheListenerWaitsForDoesNotWaitForAFolderThatDoesNotAnswer() = runTest {
        val a = device("phone", 1, "X")
        val silent = kotlinx.coroutines.CompletableDeferred<Unit>()
        var passes = 0
        val place = object : SyncPlace {
            override val chosen = kotlinx.coroutines.flow.MutableStateFlow<String?>("Music")
            override val deviceName = "phone"
            override fun folder() = a.folder
            override suspend fun forget() = Unit
            override suspend fun keepingAwake(work: suspend () -> Unit) {
                // The first pass holds the lock until the folder answers.
                if (passes++ == 0) a.lock.withLock { silent.await() } else work()
            }
        }
        val host = FolderSyncHost(backgroundScope, place, a.sync, a.favorites, a.playlists) { clock.now }
        host.pass()
        testScheduler.runCurrent()
        assertEquals(true, a.lock.isLocked)
        var done = false
        host.first { a.lock.withLock { done = true } }
        assertEquals(true, done)
        // The pass that gave way is made again.
        testScheduler.runCurrent()
        assertEquals(2, passes)
    }

    @Test
    fun aPassThatEndsHalfWayIsNoUndoOfADeletion() = runTest {
        for (writes in 0..6) {
            val a = device("phone", 1, "U", "V")
            val b = device("tablet", 2, "U", "V")
            val c = device("player", 3, "V")
            settle(c)
            a.newList("Gym", "U")
            settle(a, b)
            b.addTo("Gym", "V")
            clock.next()
            a.delete("Gym")
            settle(a, b)
            carry(a, b, c)
            clock.next()
            c.dieAtWrite = writes
            runCatching { c.sync.pass() }
            c.dieAtWrite = null
            c.start()
            clock.next()
            settle(a, b, c)
            for (device in listOf(a, b, c)) assertEquals(mapOf("Gym" to listOf("V")), device.lists(), "after $writes writes")
        }
    }

    @Test
    fun editsMadeWhileSyncWasOffStayOldAfterADeath() = runTest {
        for (writes in 0..4) {
            val a = device("phone", 1, "X")
            val b = device("tablet", 2, "X")
            a.heart("X")
            settle(a, b)
            a.on = false
            a.heart("X")
            clock.next(1_000_000)
            b.heart("X")
            clock.next()
            b.heart("X")
            clock.next(1_000_000)
            a.on = true
            a.sync.started()
            a.dieAtWrite = writes
            runCatching { a.sync.pass() }
            a.dieAtWrite = null
            a.start()
            settle(a, b)
            assertEquals(listOf("X"), a.hearts(), "after $writes writes")
            assertEquals(listOf("X"), b.hearts(), "after $writes writes")
        }
    }
}
