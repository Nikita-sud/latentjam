/*
 * Copyright (c) 2026 LatentJam Project
 * SPDX-License-Identifier: Apache-2.0
 */
package io.github.nikitasud.latentjam.app

import io.github.nikitasud.latentjam.history.ListenOrigin
import io.github.nikitasud.latentjam.history.ListenStart
import io.github.nikitasud.latentjam.history.PickSurface
import java.io.File
import java.security.MessageDigest
import kotlin.test.Test
import kotlin.test.assertContains
import kotlin.test.assertEquals
import kotlin.test.assertFailsWith
import kotlin.test.assertFalse
import kotlin.test.assertNull
import kotlin.test.assertTrue
import kotlinx.coroutines.CoroutineStart
import kotlinx.coroutines.job
import kotlinx.coroutines.launch
import kotlinx.coroutines.runBlocking
import kotlinx.coroutines.test.runTest

/** Backups of the size a long-used phone makes. */
class LocalBackupScaleTest {

    @Test
    fun theBytesOfABackupAreThoseOfEveryEarlierVersionOfThisFormat() {
        val digest = MessageDigest.getInstance("SHA-256")
            .digest(LocalBackupCodec.encode(snapshot(tracks = 300, listens = 2_000, playlistRows = 700)).encodeToByteArray())
        // Taken from the encoder as it was before it wrote record by record.
        assertEquals("d1c66ce0f3c9f2c175bc27fb8c24ec796f8a5663a19cad65ebd598dad0d5a298", digest.joinToString("") { "%02x".format(it) })
    }

    @Test
    fun aLongHistoryWithLongIdsIsWrittenAndReadBackPieceByPiece() =
        assertSurvivesAFile(snapshot(tracks = 30_000, listens = 500_000, playlistRows = 0))

    @Test
    fun aPlaylistOfThirtyThousandSongsWithLongIdsIsWrittenAndReadBack() =
        assertSurvivesAFile(snapshot(tracks = 30_000, listens = 0, playlistRows = 30_000, folder = "Исполнитель/".repeat(10)))

    @Test
    fun manyLongPlaylistsAreWrittenAndReadBack() {
        val whole = snapshot(tracks = 400, listens = 0, playlistRows = 401)
        assertSurvivesAFile(
            whole.copy(playlists = List(500) { whole.playlists.single().copy(id = "list-$it", name = "Mix $it") }),
        )
    }

    /** The app stops an import of listens at 500,000 and records the next one heard all the same. */
    @Test
    fun oneListenMoreThanAnImportLeavesStillMakesABackup() =
        assertSurvivesAFile(snapshot(tracks = 300, listens = ListenBrainzImporter.MAX_HISTORY_EVENTS + 1, playlistRows = 0))

    @Test
    fun aFileSavedAgainAsUtf16StillReads() {
        val whole = snapshot(tracks = 30, listens = 200, playlistRows = 40)
        val text = LocalBackupCodec.encode(whole)
        for (bytes in listOf(
            byteArrayOf(0xff.toByte(), 0xfe.toByte()) + text.toByteArray(Charsets.UTF_16LE),
            byteArrayOf(0xfe.toByte(), 0xff.toByte()) + text.toByteArray(Charsets.UTF_16BE),
            text.replace("\n", "\r\n").toByteArray(),
        )) {
            // Whole reads, and reads that cut every character in two.
            for (most in listOf(Int.MAX_VALUE, 1, 3)) {
                val input = bytes.inputStream()
                assertEquals(whole, readLocalBackup { into, at, count -> input.read(into, at, minOf(count, most)) })
            }
        }
        assertNull(readLocalBackup(text.replace("Q\ts", "Q\té").byteInputStream()::read))
        assertNull(readLocalBackup(byteArrayOf().inputStream()::read))
    }

    @Test
    fun aFileThatNeverEndsOrHoldsTooMuchTextIsRefusedBeforeItFillsTheMemory() {
        val start = LocalBackupCodec.encode(snapshot(tracks = 0, listens = 0, playlistRows = 0).copy(
            hiddenTrackReferenceIds = emptySet(), smartExcludedTrackReferenceIds = emptySet(),
            favoriteTrackReferenceIds = emptyList(), duplicateVerdicts = emptyList(),
        ))
        fun endless(record: (Int) -> String): LocalBackupReader {
            var made = 0
            var text = start
            var offset = 0
            return LocalBackupReader { buffer ->
                if (offset == text.length) {
                    text = record(made++)
                    offset = 0
                }
                val count = minOf(buffer.size, text.length - offset)
                text.toCharArray(buffer, 0, offset, offset + count)
                offset += count
                count
            }
        }
        fun hex(number: Int) = number.toString().map { "3$it" }.joinToString("")
        val long = "61".repeat(500_000)
        fun refused(message: String, record: (Int) -> String) {
            val failure = assertFailsWith<LocalBackupFormatException> { LocalBackupCodec.decode(endless(record)) }
            assertContains(failure.message.orEmpty(), message)
        }
        refused("Backup exceeds the supported size") { "T\ts${hex(it)}\ts${hex(it)}$long\tn\tn\tn\n" }
        refused("Too many track references") { "H\ts${hex(it)}\t1\t1\tn\t0\t0\tn\tn\t0\tn\tn\tn\tn\tn\n" }
        refused("Backup field exceeds") { "61".repeat(5_000) }
        refused("Backup record exceeds") { if (it == 0) "N" else "\ts" + "61".repeat(5_000) }
    }

    @Test
    fun anExportThatFailsOrIsLeftLeavesNoStagedFile() = runTest {
        val backup = snapshot(tracks = 300, listens = 5_000, playlistRows = 0)
        inScratch { scratch ->
            assertFailsWith<IllegalStateException> {
                stageDocument({ out -> LocalBackupCodec.write(backup, out); error("Storage went away") }, scratch)
            }
            assertEquals(emptyList(), scratch.list().orEmpty().toList())

            var finished = false
            val job = launch(start = CoroutineStart.UNDISPATCHED) {
                val self = coroutineContext.job
                stageDocument({ out -> self.cancel(); LocalBackupCodec.write(backup, out); finished = true }, scratch)
            }
            job.join()
            assertFalse(finished, "the first piece written after the screen left stops the export")
            assertEquals(emptyList(), scratch.list().orEmpty().toList())
        }
    }

    /** Through a staged file and back as the app does it, with no piece near the size of the file. */
    private fun assertSurvivesAFile(whole: LocalBackupSnapshot) = runBlocking {
        inScratch { scratch ->
            var longest = 0
            val staged = stageDocument({ out ->
                LocalBackupCodec.write(whole, object : Appendable by out {
                    override fun append(text: CharSequence): Appendable = apply {
                        longest = maxOf(longest, text.length)
                        out.append(text)
                    }
                })
            }, scratch)
            assertTrue(longest < 4 * 1024, "a piece of $longest characters")
            assertEquals(whole, staged.inputStream().use { readLocalBackup(it::read) })
        }
    }

    private inline fun inScratch(block: (File) -> Unit) {
        val scratch = File.createTempFile("latentjam-scale-test", "").apply { delete(); mkdirs() }
        try {
            block(scratch)
        } finally {
            scratch.deleteRecursively()
        }
    }

    /** Ids as iOS gives imported files: the path in the app's folder. */
    private fun snapshot(tracks: Int, listens: Int, playlistRows: Int, folder: String = "Музыка/Artist name/Album/") =
        LocalBackupSnapshot(
            createdAtMs = 1_001,
            settings = LocalBackupSettings(
                ThemeMode.SYSTEM, StartPage.TRACKS, TrackColorMode.DYNAMIC, DEFAULT_SMART_QUEUE_LENGTH,
                saveListeningHistory = true, rememberSearches = true,
            ),
            tracks = List(tracks) {
                LocalBackupTrackReference(id(folder, it), "Song\t$it", "Группа ${it % 50}".takeIf { _ -> it % 7 != 0 }, "Album\n${it % 90}", it * 1_000L)
            }.sortedBy { it.originalId },
            playlists = List(if (playlistRows == 0) 0 else 1) { index ->
                val rows = List(playlistRows) { id(folder, it % tracks) }
                LocalBackupPlaylist("list-$index", "Mix 🎵", 5, rows, addedTrackReferenceIds = rows.asReversed().toList())
            },
            listeningHistory = List(listens) {
                LocalBackupListenEvent(
                    trackReferenceId = id(folder, it % tracks),
                    startedAtMs = 1_700_000_000_000 + it * 200_000L,
                    playedMs = 180_000,
                    trackDurationMs = 200_000L.takeIf { _ -> it % 5 != 0 },
                    completed = it % 3 == 0,
                    skipped = it % 11 == 0,
                    shuffleMode = "SMART",
                    listenedMs = 170_000,
                    origin = ListenOrigin(
                        ListenStart.entries[it % ListenStart.entries.size], it % 40 + 1, "playlist:${it % 20}",
                        PickSurface.entries[it % PickSurface.entries.size], it % 2 == 0,
                    ).takeIf { _ -> it % 13 != 0 },
                )
            },
            recentSearches = listOf("Виктор Цой"),
            hiddenTrackReferenceIds = setOf(id(folder, 1)),
            smartExcludedTrackReferenceIds = setOf(id(folder, 2)),
            smartExcludedArtists = setOf("Various Artists"),
            favoriteTrackReferenceIds = listOf(id(folder, 2), id(folder, 1)),
            duplicateVerdicts = listOf(listOf(id(folder, 1), id(folder, 2))),
        )

    private fun id(folder: String, index: Int) = "$folder${index.toString().padStart(6, '0')} Song title.m4a"
}
