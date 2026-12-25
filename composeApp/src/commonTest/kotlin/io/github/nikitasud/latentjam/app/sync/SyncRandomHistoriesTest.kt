/*
 * Copyright (c) 2026 LatentJam Project
 * SPDX-License-Identifier: Apache-2.0
 */
package io.github.nikitasud.latentjam.app.sync

import io.github.nikitasud.latentjam.smart.TrackId
import kotlin.random.Random
import kotlin.test.Test
import kotlin.test.assertEquals
import kotlin.test.assertTrue
import kotlinx.coroutines.test.runTest

/**
 * Random lives of two to four devices: edits, late and partial deliveries, deaths at any write, files that leave and
 * come back under another id. Afterwards all agree, and not on a wrong answer: what nobody removed is still there, and
 * what was removed last is gone. The last edit of each heart and row is noted as it is made; edits one device makes
 * without having seen another's are judged by their time, as the app does.
 */
class SyncRandomHistoriesTest {
    private val titles = listOf("A", "B", "C", "D", "E", "F")

    @Test
    fun everyLifeEndsInAgreementOnTheLastDecisions() = runTest {
        for (seed in 0 until 2_000) life(seed)
    }

    private suspend fun life(seed: Int) {
        val random = Random(seed)
        val clock = TestClock()
        val devices = Array(random.nextInt(2, 5)) { index ->
            TestDevice("d$index", clock, index + 1).also { device -> titles.forEach { device.add(it) } }
        }
        val hearts = HashMap<String, Boolean>()
        val rows = HashMap<String, Boolean>()
        val listens = HashSet<Long>()
        devices[0].newList("Gym", "A", "B")
        rows["A"] = true
        rows["B"] = true
        settle(*devices)
        val log = ArrayList<String>()
        repeat(random.nextInt(4, 25)) {
            clock.next()
            val device = devices.random(random)
            val title = titles.random(random)
            when (val act = random.nextInt(10)) {
                0, 1 -> {
                    device.heart(title)
                    hearts[title] = title in device.hearts()
                    log += "${device.name} heart $title ${hearts[title]}"
                }
                2 -> if (title !in device.lists().getValue("Gym")) {
                    device.addTo("Gym", title)
                    rows[title] = true
                    log += "${device.name} add $title"
                }
                3 -> if (title in device.lists().getValue("Gym")) {
                    device.removeFrom("Gym", title)
                    rows[title] = false
                    log += "${device.name} remove $title"
                }
                4 -> {
                    val now = device.lists().getValue("Gym")
                    if (now.size > 1 && device.list("Gym").trackIds.all { id -> id in device.songs }) {
                        device.reorder("Gym", *now.shuffled(random).toTypedArray())
                        log += "${device.name} shuffle"
                    }
                }
                5 -> {
                    listens += device.listen(title).startedAtMs
                    // As the app's recorder has it done within a minute.
                    device.sync.noteEdits()
                    log += "${device.name} listen $title"
                }
                6 -> {
                    // The file goes and comes back; what the device knew of it stays.
                    device.removeFile(device.id(title))
                    if (random.nextBoolean()) device.sync.pass()
                    device.add(title)
                    log += "${device.name} file of $title anew"
                    // Until a pass the app itself does not know that this is the same song.
                    device.sync.pass()
                }
                7 -> {
                    device.dieAtWrite = random.nextInt(6)
                    device.sync.pass()
                    device.dieAtWrite = null
                    device.start()
                    device.sync.noteEdits()
                    log += "${device.name} dies"
                }
                else -> {
                    device.sync.pass()
                    val to = devices.random(random)
                    if (to !== device) copyOwn(device, to)
                    log += "${device.name} passes${if (act == 8) ", reaches ${to.name}" else ""}"
                }
            }
        }
        clock.next()
        settle(*devices)
        val story = "seed $seed: $log"
        for (device in devices) {
            assertEquals(hearts.filterValues { it }.keys, device.hearts().toSet(), "hearts of ${device.name}, $story")
            assertEquals(rows.filterValues { it }.keys, device.lists().getValue("Gym").toSet(), "rows of ${device.name}, $story")
            assertEquals(devices[0].lists(), device.lists(), story)
            assertEquals(listens.size, device.listens().size, "listens of ${device.name}, $story")
            assertEquals(listens, device.listens().mapTo(HashSet()) { it.second }, story)
            assertTrue(device.favorites.all().map(TrackId::value).all { it in device.songs }, story)
        }
    }
}
