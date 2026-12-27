/*
 * Copyright (c) 2026 LatentJam Project
 * SPDX-License-Identifier: Apache-2.0
 */
package io.github.nikitasud.latentjam.app

import kotlin.test.Test
import kotlin.test.assertEquals
import kotlin.test.assertFalse
import kotlin.test.assertTrue

class ReinstallNoticeTest {
    @Test
    fun onlyAGitHubInstallWithSongsIsToldAndOnlyOnce() {
        assertTrue(showsReinstallNotice(signedWithGitHubKey = true, seen = false, promptPending = false, hasSongs = true))
        assertFalse(showsReinstallNotice(signedWithGitHubKey = false, seen = false, promptPending = false, hasSongs = true))
        assertFalse(showsReinstallNotice(signedWithGitHubKey = true, seen = true, promptPending = false, hasSongs = true))
        assertFalse(showsReinstallNotice(signedWithGitHubKey = true, seen = false, promptPending = true, hasSongs = true))
        assertFalse(showsReinstallNotice(signedWithGitHubKey = true, seen = false, promptPending = false, hasSongs = false))
    }

    @Test
    fun theCertificateIsAWholeLowerCaseDigest() {
        assertEquals(64, GITHUB_CERTIFICATE_SHA256.length)
        assertTrue(GITHUB_CERTIFICATE_SHA256.all { it in '0'..'9' || it in 'a'..'f' })
    }
}
