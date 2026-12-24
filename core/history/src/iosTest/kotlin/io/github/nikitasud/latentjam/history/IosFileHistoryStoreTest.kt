/*
 * Copyright (c) 2026 LatentJam Project
 * SPDX-License-Identifier: Apache-2.0
 */
package io.github.nikitasud.latentjam.history

import io.github.nikitasud.latentjam.smart.TrackId
import kotlinx.cinterop.ExperimentalForeignApi
import kotlinx.cinterop.addressOf
import kotlinx.cinterop.usePinned
import kotlinx.coroutines.test.runTest
import platform.Foundation.NSApplicationSupportDirectory
import platform.Foundation.NSData
import platform.Foundation.NSFileManager
import platform.Foundation.NSSearchPathForDirectoriesInDomains
import platform.Foundation.NSUserDomainMask
import platform.Foundation.dataWithBytes
import platform.posix.memcpy
import kotlin.test.Test
import kotlin.test.assertContentEquals
import kotlin.test.assertEquals
import kotlin.test.assertFalse
import kotlin.test.assertTrue

/**
 * Exercises the file-backed stores the way the app uses them: through the shared Foundation read
 * path, against the very files the stores own. Files are written as raw bytes because that is the
 * only way to reproduce the damage this covers — Foundation will not encode text that is not valid
 * UTF-8 in the first place.
 */
@OptIn(ExperimentalForeignApi::class)
class IosFileHistoryStoreTest {

    private val manager = NSFileManager.defaultManager

    private val directory = NSSearchPathForDirectoriesInDomains(
        NSApplicationSupportDirectory,
        NSUserDomainMask,
        true,
    ).firstOrNull() as? String ?: error("Application Support is unavailable")

    private fun path(name: String) = if (directory.endsWith("/")) directory + name else "$directory/$name"

    // Hand-encoded fixtures, as in ListeningHistoryTest: hex("42") = 3432,
    // hex("4343") = 34333433, hex("SMART") = 534d415254.
    private val firstLine = "v3|3432|1|2||1|0|534d415254|2"
    private val recordedLine = "v3|34333433|7|8||1|0|534d415254|9"

    /**
     * The event of [firstLine] without listenedMs — what a legacy event looks like. The optional
     * field is written empty (HistoryTypes appends the number or nothing), not as a zero.
     */
    private val firstLineWithoutListenedMs = "v3|3432|1|2||1|0|534d415254|"

    /** A line holding two bytes that can never appear in UTF-8: no app writer can produce it. */
    private val damagedLine = "v3|".encodeToByteArray() + byteArrayOf(0xFF.toByte(), 0xFE.toByte()) +
        "\n".encodeToByteArray()

    private val bareEvent = ListenEvent(
        trackId = TrackId("4343"),
        startedAtMs = 7,
        playedMs = 8,
        trackDurationMs = null,
        completed = true,
        skipped = false,
        shuffleMode = "SMART",
        listenedMs = 9,
    ) // serializes to recordedLine

    private fun seed(name: String, bytes: ByteArray) {
        manager.createDirectoryAtPath(directory, true, null, null)
        assertTrue(manager.createFileAtPath(path(name), bytes.toNSData(), null), name)
    }

    private fun seedText(name: String, text: String) = seed(name, text.encodeToByteArray())

    private fun bytesAt(name: String): ByteArray =
        checkNotNull(manager.contentsAtPath(path(name))) { "no file at ${path(name)}" }.toByteArray()

    private fun exists(name: String) = manager.fileExistsAtPath(path(name))

    @Test
    fun oneInvalidStretchOfBytesDoesNotHideTheIntactEventsOrBlockLaterWrites() = runTest {
        val intact = "$firstLine\n".encodeToByteArray()
        // Damage the middle of the log while both neighbours stay perfectly parseable.
        seed("listening_history.log", intact + damagedLine + intact)

        val history = DefaultListeningHistory(FileHistoryStore())
        // Both intact lines sit around the damage, so both are counted.
        assertEquals(2, history.stats()[TrackId("42")]?.plays)

        // Recording used to be impossible as well: ensureLoaded() threw before the append.
        history.record(bareEvent)
        assertEquals(1, history.stats()[TrackId("4343")]?.plays)

        val expected = intact + damagedLine + "$firstLine\n".encodeToByteArray() +
            "$recordedLine\n".encodeToByteArray()
        assertContentEquals(expected, bytesAt("listening_history.log"))
    }

    @Test
    fun aFileHoldingNothingButDamagedBytesStillLoadsAsEmpty() = runTest {
        seed("listening_history.log", damagedLine + byteArrayOf(0x80.toByte(), 0x81.toByte()))

        val history = DefaultListeningHistory(FileHistoryStore())
        assertTrue(history.allEvents().isEmpty())
    }

    @Test
    fun clearRemovesAFileItCannotDecodeAndKeepsWorkingAfterwards() = runTest {
        seed("listening_history.log", damagedLine)

        val history = DefaultListeningHistory(FileHistoryStore())
        history.clear()
        assertFalse(exists("listening_history.log"), "a damaged log must not survive a clear")

        // The next record starts a clean log.
        history.record(bareEvent)
        assertContentEquals("$recordedLine\n".encodeToByteArray(), bytesAt("listening_history.log"))
    }

    @Test
    fun aListenAfterATornTailStartsOnALineOfItsOwn() = runTest {
        // What a write cut short (a full disk, a power cut) leaves: a fragment with no line feed.
        val torn = "v3|3432|1|2"
        seedText("listening_history.log", "$firstLine\n$torn")

        val history = DefaultListeningHistory(FileHistoryStore())
        history.record(bareEvent)

        // The fragment is closed first: glued to it, the new listen would be refused with it.
        assertContentEquals(
            "$firstLine\n$torn\n$recordedLine\n".encodeToByteArray(),
            bytesAt("listening_history.log"),
        )
        assertEquals(1, DefaultListeningHistory(FileHistoryStore()).stats()[TrackId("4343")]?.plays)
    }

    @Test
    fun aLogLongerThanOnePieceIsReadWholeAndRewrittenByteForByte() = runTest {
        // Lines of many lengths, so that some lie across the 64 KB pieces the file is read and written in.
        val lines = List(6_000) { index -> "v3|" + "3".repeat(index % 97) + "|$index" }
        val store = FileHistoryStore()

        store.replaceAll(lines)

        assertContentEquals((lines.joinToString("\n") + "\n").encodeToByteArray(), bytesAt("listening_history.log"))
        assertEquals(lines, store.readAll())
        val each = ArrayList<String>()
        store.readEach { each += it }
        assertEquals(lines, each)

        // Windows line ends and a last line cut short, as storedLines reads them.
        seedText("listening_history.log", "one\r\n\ntwo\nthr")
        assertEquals(listOf("one", "", "two", "thr"), store.readAll())
        store.replaceAll(emptyList())
        assertTrue(store.readAll().isEmpty())
        assertEquals(0, bytesAt("listening_history.log").size)
    }

    @Test
    fun aRewriteThatFailsHalfWayLeavesTheOldLog() = runTest {
        seedText("listening_history.log", "$firstLine\n")
        val lines = object : AbstractList<String>() {
            override val size = 100_000
            override fun get(index: Int): String = if (index < 50_000) recordedLine else error("no memory")
        }

        assertTrue(runCatching { FileHistoryStore().replaceAll(lines) }.isFailure)

        assertContentEquals("$firstLine\n".encodeToByteArray(), bytesAt("listening_history.log"))
        assertFalse(exists("listening_history.log.tmp"))
    }

    @Test
    fun aLogThatCannotBeReadIsNotAnEmptyOne() = runTest {
        // A directory opens and then fails to read.
        val store = FileHistoryStore { directory }
        assertTrue(runCatching { store.readAll() }.isFailure)
        assertTrue(FileHistoryStore { path("not_there.log") }.readAll().isEmpty())
    }

    @Test
    fun forYouOffersAfterATornTailStartOnALineOfTheirOwn() = runTest {
        seedText("foryou_impressions.txt", "first\ntor")

        FileForYouImpressionStore().append(listOf("second", "third"))

        assertEquals(listOf("first", "tor", "second", "third"), FileForYouImpressionStore().read())
    }

    @Test
    fun replaceMakesALogItCannotDecodeReadableAndKeepsItsUnreadLine() = runTest {
        seed("listening_history.log", damagedLine)

        DefaultListeningHistory(FileHistoryStore()).replace(
            listOf(
                ListenEvent(
                    trackId = TrackId("42"),
                    startedAtMs = 1,
                    playedMs = 2,
                    trackDurationMs = null,
                    completed = true,
                    skipped = false,
                    shuffleMode = "SMART",
                ),
            ),
        )

        // The damaged line stays, before the listens, as it was read: its bad bytes are now U+FFFD.
        // The replacement carries no listenedMs, so its line ends with an empty last field.
        assertContentEquals(
            (damagedLine.decodeToString().trimEnd('\n') + "\n$firstLineWithoutListenedMs\n").encodeToByteArray(),
            bytesAt("listening_history.log"),
        )
    }

    @Test
    fun everyLineStoreReadsPastAnUndecodableLine() = runTest {
        // One damaged line and one intact line. Each byte that can never appear in UTF-8 becomes
        // its own U+FFFD, and the damaged line still arrives instead of failing the whole read,
        // which is what used to take favorites and exclusions down too.
        val bytes = byteArrayOf(0xFF.toByte(), 0xFE.toByte()) + "\nsmart\n".encodeToByteArray()
        val damaged = "\uFFFD\uFFFD"

        seed("smart_exclusions.txt", bytes)
        assertEquals(listOf(damaged, "smart"), FileSmartExclusionStore().read())

        seed("foryou_impressions.txt", bytes)
        assertEquals(listOf(damaged, "smart"), FileForYouImpressionStore().read())

        seed("favorites.txt", bytes)
        assertEquals(listOf(damaged, "smart"), FileFavoritesStore().read())
    }
}

@OptIn(ExperimentalForeignApi::class)
private fun ByteArray.toNSData(): NSData {
    if (isEmpty()) return NSData()
    return usePinned { pinned -> NSData.dataWithBytes(pinned.addressOf(0), size.toULong()) }
}

@OptIn(ExperimentalForeignApi::class)
private fun NSData.toByteArray(): ByteArray {
    val size = length.toInt()
    if (size == 0) return ByteArray(0)
    val output = ByteArray(size)
    output.usePinned { pinned -> memcpy(pinned.addressOf(0), bytes, length) }
    return output
}
