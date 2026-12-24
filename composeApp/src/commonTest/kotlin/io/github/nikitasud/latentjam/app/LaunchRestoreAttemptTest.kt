/*
 * Copyright (c) 2026 LatentJam Project
 * SPDX-License-Identifier: Apache-2.0
 */
package io.github.nikitasud.latentjam.app

import kotlin.test.Test
import kotlin.test.assertEquals
import kotlin.test.assertFalse
import kotlin.test.assertTrue

class LaunchRestoreAttemptTest {

    @Test
    fun aFileThatCouldNotBeOpenedGivesTheRestoreBack() {
        // A cold start from a file manager: the file takes the restore's place before it is looked up.
        val attempt = LaunchRestoreAttempt()
        attempt.spendOnExternalOpen()
        assertTrue(attempt.spent)
        // It is not in the library. Nothing replaced the saved session, so the restore is owed again.
        attempt.externalOpenFoundNothing()
        assertFalse(attempt.spent)
        assertEquals(1, attempt.givenBack)
    }

    @Test
    fun aFileThatPlaysKeepsTheRestoreSpent() {
        val attempt = LaunchRestoreAttempt()
        attempt.spendOnExternalOpen()
        assertTrue(attempt.spent)
        assertEquals(0, attempt.givenBack)
    }

    @Test
    fun aFileOpenedAfterTheRestoreRanChangesNothing() {
        val attempt = LaunchRestoreAttempt()
        attempt.spendOnRestore()
        // Later in the run another app sends a file that cannot be opened: the launch restore is long done.
        attempt.spendOnExternalOpen()
        attempt.externalOpenFoundNothing()
        assertTrue(attempt.spent)
        assertEquals(0, attempt.givenBack)
    }

    @Test
    fun anAttemptIsGivenBackOnlyOnce() {
        val attempt = LaunchRestoreAttempt()
        attempt.spendOnExternalOpen()
        attempt.externalOpenFoundNothing()
        attempt.externalOpenFoundNothing()
        assertEquals(1, attempt.givenBack)
        // The restore that then runs is the launch's own.
        attempt.spendOnRestore()
        attempt.externalOpenFoundNothing()
        assertTrue(attempt.spent)
    }

    @Test
    fun aRestoreCutShortBeforeThePlayerHadItsQueueIsOwedAgain() {
        // The library was published again while the restore connected to the platform session.
        val attempt = LaunchRestoreAttempt()
        attempt.spendOnRestore()
        attempt.restoreCutShort()
        assertFalse(attempt.spent)
        assertEquals(1, attempt.givenBack)
        // The run that replaced it restores, and nothing gives that one back.
        attempt.spendOnRestore()
        attempt.externalOpenFoundNothing()
        assertTrue(attempt.spent)
        assertEquals(1, attempt.givenBack)
    }

    @Test
    fun aRestoreWhoseSongIsOnACardThatIsOutIsOwedAgainWhenTheCardIsBack() {
        val attempt = LaunchRestoreAttempt()
        attempt.spendOnRestore()
        attempt.waitForSong("card")
        // Another scan without the card.
        attempt.songsShown { it == "phone" }
        assertTrue(attempt.spent)
        attempt.songsShown { it == "card" }
        assertFalse(attempt.spent)
        // Once: the next library changes nothing.
        attempt.spendOnRestore()
        attempt.songsShown { true }
        assertTrue(attempt.spent)
    }

    @Test
    fun onlyARestoreCanBeCutShort() {
        val attempt = LaunchRestoreAttempt()
        attempt.restoreCutShort()
        assertEquals(0, attempt.givenBack)
        // A file from another app holds the attempt: its own outcome decides, not a cancelled effect.
        attempt.spendOnExternalOpen()
        attempt.restoreCutShort()
        assertTrue(attempt.spent)
        assertEquals(0, attempt.givenBack)
    }
}
