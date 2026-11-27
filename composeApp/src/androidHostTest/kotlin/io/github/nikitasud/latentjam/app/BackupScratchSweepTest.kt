/*
 * Copyright (c) 2026 LatentJam Project
 * SPDX-License-Identifier: Apache-2.0
 */
package io.github.nikitasud.latentjam.app

import java.io.File
import kotlin.test.Test
import kotlin.test.assertEquals

class BackupScratchSweepTest {

    @Test
    fun aStagedBackupLeftByAProcessThatDiedIsDeletedAndNothingElseIs() {
        val dir = File.createTempFile("latentjam-scratch-test", "").apply { delete(); mkdirs() }
        try {
            val now = 1_800_000_000_000L
            fun file(name: String, ageMs: Long) = File(dir, name).apply { writeText("x"); setLastModified(now - ageMs) }
            val stale = file("latentjam-backup123.tmp", ageMs = 2 * 60 * 60 * 1000L)
            // One being written now, by an export still running.
            val fresh = file("latentjam-backup456.tmp", ageMs = 5_000L)
            val other = file("cover-cache.tmp", ageMs = 2 * 60 * 60 * 1000L)
            val named = file("latentjam-backup-notes.txt", ageMs = 2 * 60 * 60 * 1000L)

            sweepStaleBackupScratch(dir, now)

            assertEquals(
                listOf(false, true, true, true),
                listOf(stale.exists(), fresh.exists(), other.exists(), named.exists()),
            )
        } finally {
            dir.deleteRecursively()
        }
    }
}
