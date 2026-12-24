/*
 * Copyright (c) 2026 LatentJam Project
 * SPDX-License-Identifier: Apache-2.0
 */
package io.github.nikitasud.latentjam.app

import platform.Foundation.NSCachesDirectory
import platform.Foundation.NSData
import platform.Foundation.timeIntervalSince1970
import platform.Foundation.NSFileManager
import platform.Foundation.NSSearchPathForDirectoriesInDomains
import platform.Foundation.NSTemporaryDirectory
import platform.Foundation.NSURL
import platform.Foundation.NSUUID
import platform.Foundation.NSUserDomainMask
import kotlin.test.Test
import kotlin.test.assertEquals
import kotlin.test.assertFailsWith
import kotlin.test.assertFalse
import kotlin.test.assertIs
import kotlin.test.assertNull
import kotlin.test.assertTrue

@OptIn(kotlinx.cinterop.ExperimentalForeignApi::class)
class PickedDocumentCopyTest {
    private val manager = NSFileManager.defaultManager

    @Test
    fun thePickersCopyInTheTemporaryDirectoryIsRemovedAfterItIsRead() {
        val folder = NSTemporaryDirectory() + "latentjam-picked-${NSUUID().UUIDString}"
        assertTrue(manager.createDirectoryAtPath(folder, true, null, null))
        val path = "$folder/backup.latentjam"
        try {
            assertTrue(manager.createFileAtPath(path, NSData(), null))

            discardPickersCopy(NSURL.fileURLWithPath(path))

            assertFalse(manager.fileExistsAtPath(path))
        } finally {
            manager.removeItemAtPath(folder, null)
        }
    }

    @Test
    fun aFileThatIsNotThePickersCopyStays() {
        val caches = NSSearchPathForDirectoriesInDomains(NSCachesDirectory, NSUserDomainMask, true).first() as String
        val path = "$caches/latentjam-picked-${NSUUID().UUIDString}.m3u"
        try {
            assertTrue(manager.createFileAtPath(path, NSData(), null))

            discardPickersCopy(NSURL.fileURLWithPath(path))

            assertTrue(manager.fileExistsAtPath(path))
        } finally {
            manager.removeItemAtPath(path, null)
        }
    }

    @Test
    fun aStagedBackupLeftByAnAppThatWasKilledIsSweptAndAFreshOneStays() {
        val folder = NSTemporaryDirectory() + "latentjam-sweep-${NSUUID().UUIDString}"
        assertTrue(manager.createDirectoryAtPath(folder, true, null, null))
        try {
            val staged = "$folder/latentjam-backup-1700000000000.ljbackup"
            val other = "$folder/Road trip.m3u8"
            assertTrue(manager.createFileAtPath(staged, NSData(), null))
            assertTrue(manager.createFileAtPath(other, NSData(), null))
            val now = platform.Foundation.NSDate().timeIntervalSince1970

            // Written a moment ago: a sheet may still be open on it.
            sweepStaleBackupScratch(folder, nowSeconds = now)
            assertTrue(manager.fileExistsAtPath(staged))

            // Two hours on, nothing can be waiting for it; a file of another name is not this sweep's.
            sweepStaleBackupScratch(folder, nowSeconds = now + 7200.0)
            assertFalse(manager.fileExistsAtPath(staged))
            assertTrue(manager.fileExistsAtPath(other))
        } finally {
            manager.removeItemAtPath(folder, null)
        }
    }

    @Test
    fun anInterruptedImportPartialLeftByAnAppThatWasKilledIsSweptAndAFreshOneStays() {
        val folder = NSTemporaryDirectory() + "latentjam-import-sweep-${NSUUID().UUIDString}"
        assertTrue(manager.createDirectoryAtPath(folder, true, null, null))
        try {
            val partial = "$folder/.${NSUUID().UUIDString}.partial"
            val song = "$folder/Song.m4a"
            val nonHiddenPartial = "$folder/Song.partial"
            assertTrue(manager.createFileAtPath(partial, NSData(), null))
            assertTrue(manager.createFileAtPath(song, NSData(), null))
            assertTrue(manager.createFileAtPath(nonHiddenPartial, NSData(), null))
            val now = platform.Foundation.NSDate().timeIntervalSince1970

            // Fresh staging file from an in-flight import stays untouched.
            sweepStaleImportPartials(folder, nowSeconds = now)
            assertTrue(manager.fileExistsAtPath(partial))

            // Stale staging file (> 1 hour old) is removed; imported tracks and other files stay.
            sweepStaleImportPartials(folder, nowSeconds = now + 7200.0)
            assertFalse(manager.fileExistsAtPath(partial))
            assertTrue(manager.fileExistsAtPath(song))
            assertTrue(manager.fileExistsAtPath(nonHiddenPartial))
        } finally {
            manager.removeItemAtPath(folder, null)
        }
    }

    @Test
    fun aBackupIsStagedAndReadPieceByPieceAndAFailedOneIsReported() {
        val path = NSTemporaryDirectory() + "latentjam-stage-${NSUUID().UUIDString}"
        val url = NSURL.fileURLWithPath(path)
        val backup = LocalBackupSnapshot(
            createdAtMs = 1,
            settings = LocalBackupSettings(
                ThemeMode.SYSTEM, StartPage.TRACKS, TrackColorMode.DYNAMIC, DEFAULT_SMART_QUEUE_LENGTH,
                saveListeningHistory = true, rememberSearches = true,
            ),
            tracks = List(2_000) {
                LocalBackupTrackReference("Музыка/${it.toString().padStart(5, '0')}.m4a", "Песня $it", null, "Album", 1_000L * it)
            },
            playlists = emptyList(),
            listeningHistory = emptyList(),
            recentSearches = emptyList(),
            hiddenTrackReferenceIds = emptySet(),
            smartExcludedTrackReferenceIds = emptySet(),
            smartExcludedArtists = emptySet(),
        )
        try {
            stageDocument(path, { out -> LocalBackupCodec.write(backup, out) })
            assertEquals(LocalBackupCodec.encode(backup), manager.contentsAtPath(path)?.toByteArray()?.decodeToString())
            assertEquals(backup, assertIs<LocalBackupFileResult.Success<ImportedLocalDocument>>(readBackup(url)).value.backup)

            // Text that is not ASCII, longer than a piece, comes out whole.
            val playlist = "Ночь 🎵\n".repeat(5_000)
            stageDocument(path, { out -> out.append(playlist) })
            assertEquals(playlist, manager.contentsAtPath(path)?.toByteArray()?.decodeToString())
            assertNull(assertIs<LocalBackupFileResult.Success<ImportedLocalDocument>>(readBackup(url)).value.backup)

            var pieces = 0
            assertFailsWith<IllegalStateException> {
                stageDocument(path, { out -> LocalBackupCodec.write(backup, out) }) { check(++pieces < 3) }
            }
            assertEquals(3, pieces)
            assertFailsWith<IllegalStateException> { stageDocument("$path/none/file", { out -> out.append("x") }) }
        } finally {
            manager.removeItemAtPath(path, null)
        }
        assertIs<LocalBackupFileResult.Failure>(readBackup(url))
    }
}
