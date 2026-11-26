/*
 * Copyright (c) 2026 LatentJam Project
 * SPDX-License-Identifier: Apache-2.0
 */
package io.github.nikitasud.latentjam.app

import androidx.compose.material3.SnackbarHostState
import androidx.compose.material3.SnackbarResult
import androidx.compose.runtime.snapshots.Snapshot
import kotlinx.coroutines.ExperimentalCoroutinesApi
import kotlinx.coroutines.async
import kotlinx.coroutines.test.TestScope
import kotlinx.coroutines.test.UnconfinedTestDispatcher
import kotlinx.coroutines.test.runCurrent
import kotlinx.coroutines.test.runTest
import kotlin.test.Test
import kotlin.test.assertEquals
import kotlin.test.assertTrue

@OptIn(ExperimentalCoroutinesApi::class)
internal class UndoSnackbarTest {
    /** Lets what watches the snackbar state see the last change, as a frame does in the app. */
    private fun TestScope.settle() = repeat(4) {
        Snapshot.sendApplyNotifications()
        runCurrent()
    }

    @Test
    fun theUndoOnScreenIsTheOneOfTheLastEdit() = runTest(UnconfinedTestDispatcher()) {
        // Two rows removed from a playlist, one after the other.
        val host = SnackbarHostState()
        val first = async { host.showUndo("Removed A", actionLabel = "Undo", withDismissAction = true) }
        settle()
        assertEquals("Removed A", host.currentSnackbarData?.visuals?.message)
        val second = async { host.showUndo("Removed B", actionLabel = "Undo", withDismissAction = true) }
        settle()
        assertTrue(first.isCompleted)
        assertEquals(SnackbarResult.Dismissed, first.await())
        assertEquals("Removed B", host.currentSnackbarData?.visuals?.message)
        host.currentSnackbarData!!.performAction()
        settle()
        assertEquals(SnackbarResult.ActionPerformed, second.await())
    }

    @Test
    fun ofThreeInARowOnlyTheLastStays() = runTest(UnconfinedTestDispatcher()) {
        val host = SnackbarHostState()
        val results = listOf("A", "B", "C").map { name -> async { host.showUndo("Removed $name", actionLabel = "Undo") } }
        settle()
        assertEquals(SnackbarResult.Dismissed, results[0].await())
        assertEquals(SnackbarResult.Dismissed, results[1].await())
        assertEquals("Removed C", host.currentSnackbarData?.visuals?.message)
        host.currentSnackbarData!!.dismiss()
        settle()
        assertEquals(SnackbarResult.Dismissed, results[2].await())
    }

    @Test
    fun aNoteWithNothingToUndoWaitsItsTurnAndReplacesNothing() = runTest(UnconfinedTestDispatcher()) {
        val host = SnackbarHostState()
        val undo = async { host.showUndo("Removed A", actionLabel = "Undo") }
        settle()
        val note = async { host.showUndo("Nothing changed", actionLabel = null) }
        settle()
        assertEquals("Removed A", host.currentSnackbarData?.visuals?.message)
        host.currentSnackbarData!!.performAction()
        settle()
        assertEquals(SnackbarResult.ActionPerformed, undo.await())
        assertEquals("Nothing changed", host.currentSnackbarData?.visuals?.message)
        host.currentSnackbarData!!.dismiss()
        settle()
        note.await()
    }
}
