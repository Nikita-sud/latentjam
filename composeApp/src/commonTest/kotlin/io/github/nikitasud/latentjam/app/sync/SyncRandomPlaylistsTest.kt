/*
 * Copyright (c) 2026 LatentJam Project
 * SPDX-License-Identifier: Apache-2.0
 */
package io.github.nikitasud.latentjam.app.sync

import io.github.nikitasud.latentjam.library.Playlist
import io.github.nikitasud.latentjam.smart.TrackId
import kotlin.random.Random
import kotlin.test.Test
import kotlin.test.assertEquals
import kotlin.time.Duration.Companion.minutes
import kotlinx.coroutines.sync.withLock
import kotlinx.coroutines.test.runTest

/**
 * Random lives of whole playlists: made, filled, emptied, deleted, brought back by Undo, deleted here while a song is
 * added there, with sync switched off and on, replacing restores, files that go for good and deaths at any write. In
 * each chapter a playlist is touched by one device (or by the two of a collision), so what it must be is known exactly.
 */
class SyncRandomPlaylistsTest {
    private val titles = listOf("A", "B", "C", "D", "E", "F")

    /** What a playlist has to be. [outlived]: deleted, and there only by songs its deleter had not seen. */
    private class Expected(val rows: MutableSet<String>, var outlived: Boolean = false)

    @Test
    fun everyPlaylistIsWhatWasLastDoneToIt() = runTest(timeout = 5.minutes) {
        for (seed in 0 until 1_000) life(seed)
    }

    private suspend fun life(seed: Int) {
        val random = Random(seed)
        val clock = TestClock()
        val devices = List(random.nextInt(2, 4)) { index ->
            TestDevice("d$index", clock, index + 1).also { device ->
                titles.forEach { if (index == 0 || random.nextInt(5) > 0) device.add(it) }
                if (device.songs.isEmpty()) device.add(titles.random(random))
            }
        }
        val all = devices.toTypedArray()
        val expected = LinkedHashMap<String, Expected>()
        val log = ArrayList<String>()
        var made = 0

        fun TestDevice.has(title: String) = songs.values.any { it.title == title }
        val lost = HashSet<Pair<TestDevice, String>>()
        fun TestDevice.shows(list: Expected) = !list.outlived || list.rows.any { has(it) }

        suspend fun check() {
            for (device in devices) {
                // An outlived playlist whose songs this device once had may stand there with the missing ones.
                val open = expected.filterValues { list -> !device.shows(list) && list.rows.any { device to it in lost } }.keys
                val want = expected.filterValues { device.shows(it) }.mapValues { (_, list) -> list.rows.filter { device.has(it) }.toSet() }
                val story = "${device.name}, seed $seed: $log"
                assertEquals(want.keys.sorted(), device.playlists.all().map { it.name }.filter { it !in open }.sorted(), story)
                assertEquals(want, device.lists().filterKeys { it !in open }.mapValues { it.value.toSet() }, story)
            }
        }

        suspend fun TestDevice.maybeDies() {
            if (random.nextInt(3) > 0) return
            dieAtWrite = random.nextInt(7)
            if (random.nextBoolean()) runCatching { sync.pass() } else runCatching { sync.noteEdits() }
            dieAtWrite = null
            start()
            log += "$name dies"
        }

        // Never without anything: hearts and playlists that are all gone after a start are taken for lost, and filled again.
        for (device in devices) device.titleOf(device.songs.keys.first()).let { if (it !in device.hearts()) device.heart(it) }
        settle(*all)
        repeat(random.nextInt(2, 6)) {
            log += "|"
            for (device in devices) if (random.nextInt(4) == 0) {
                device.on = false
                log += "${device.name} off"
            }
            val begun = expected.mapValues { (_, list) -> list.rows.toSet() to list.outlived }
            val backups = devices.associateWith { it.playlists.all() }
            val touching = HashMap<String, TestDevice>()
            repeat(random.nextInt(1, 7)) {
                clock.next()
                val device = devices.random(random)
                val name = expected.keys.randomOrNull(random)
                val list = name?.let(expected::getValue)
                val free = name != null && list != null && device.shows(list) && touching.getOrPut(name) { device } === device
                val title = titles.filter { device.has(it) }.randomOrNull(random)
                when (random.nextInt(9)) {
                    0, 1 -> {
                        val new = "L${made++}"
                        val songs = titles.filter { device.has(it) && random.nextBoolean() }
                        device.newList(new, *songs.toTypedArray())
                        expected[new] = Expected(songs.toMutableSet())
                        touching[new] = device
                        log += "${device.name} makes $new $songs"
                    }
                    2 -> if (free && title != null && title !in list.rows) {
                        device.addTo(name, title)
                        list.rows += title
                        list.outlived = false
                        log += "${device.name} adds $title to $name"
                    }
                    3 -> if (free && title != null && title in list.rows) {
                        device.playlists.removeTrack(device.list(name).id, TrackId(device.id(title)))
                        if (list.outlived || random.nextBoolean()) device.sync.noteEdits()
                        list.rows -= title
                        list.outlived = false
                        log += "${device.name} takes $title from $name"
                    }
                    4, 5 -> if (free) {
                        val was = device.list(name)
                        device.playlists.delete(was.id)
                        var noted = random.nextBoolean()
                        if (noted) device.sync.noteEdits()
                        expected -= name
                        log += "${device.name} deletes $name"
                        if (random.nextInt(3) == 0) {
                            clock.next()
                            // Undo is offered by the same process; a pass may come between.
                            if (random.nextBoolean()) {
                                device.sync.pass()
                                noted = true
                            }
                            check(device.playlists.all().none { it.id == was.id }) { "$name is back by itself, seed $seed: $log" }
                            device.playlists.update { listOf<Playlist>(was) + it }
                            device.sync.noteEdits()
                            // Once it was known to be deleted, Undo is the word that it is not.
                            if (noted && device.on) list.outlived = false
                            expected[name] = list
                            log += "and brings it back"
                        }
                    }
                    6 -> if (backups.getValue(device) == device.playlists.all() && touching.values.none { it === device }) {
                        device.lock.withLock { device.sync.replacingLocked() }
                        // What is there is what the backup holds.
                        device.playlists.replaceAll(backups.getValue(device))
                        if (!device.on || random.nextBoolean()) {
                            device.lock.withLock { device.sync.replacedLocked() }
                        } else {
                            // The process ended first; the app looks at the stores as soon as it runs again.
                            device.start()
                            device.sync.noteEdits()
                        }
                        log += "${device.name} restores"
                    }
                    // Not while sync is off: a song added and gone again meanwhile is one nobody has heard of. And not the
                    // last one: without a library nothing is synced.
                    7 -> if (title != null && device !== devices[0] && device.on && device.songs.size > 1 && random.nextInt(3) == 0) {
                        // What was taken out before is noted by then.
                        device.sync.noteEdits()
                        val id = device.id(title)
                        device.removeFile(id)
                        lost += device to title
                        device.playlists.update { lists -> lists.map { it.copy(trackIds = it.trackIds - id, addedTrackIds = it.addedTrackIds - id) } }
                        device.sync.noteEdits()
                        log += "${device.name} loses the file of $title"
                    }
                    else -> {
                        device.sync.pass()
                        val to = devices.random(random)
                        if (to !== device && device.on) copyOwn(device, to)
                        log += "${device.name} passes to ${to.name}"
                    }
                }
                device.maybeDies()
            }
            // Of what was done and undone while sync was off nobody hears.
            for ((name, device) in touching) if (!device.on) {
                val list = expected[name] ?: continue
                begun[name]?.let { (rows, outlived) -> if (rows == list.rows) list.outlived = outlived }
            }
            for (device in devices) if (!device.on) {
                device.on = true
                device.sync.started()
                device.maybeDies()
            }
            clock.next()
            settle(*all)
            check()
            // Deleted here while a song is added there, neither knowing of the other.
            val name = expected.keys.randomOrNull(random) ?: return@repeat
            val list = expected.getValue(name)
            val showing = devices.filter { it.shows(list) }.shuffled(random)
            if (showing.size >= 2 && random.nextBoolean()) {
                val (deleter, adder) = showing
                val title = titles.filter { adder.has(it) && it !in list.rows }.randomOrNull(random) ?: return@repeat
                clock.next()
                if (random.nextBoolean()) adder.addTo(name, title)
                clock.next()
                val added = title in adder.lists().getValue(name)
                deleter.delete(name)
                clock.next()
                if (!added) adder.addTo(name, title)
                // One that had outlived a deletion already, and is gone on with after this one, is no deleted playlist.
                expected[name] = Expected(mutableSetOf(title), outlived = added || !list.outlived)
                log += "${deleter.name} deletes $name while ${adder.name} adds $title"
                devices.forEach { it.maybeDies() }
                settle(*all)
                check()
            }
        }
    }
}
