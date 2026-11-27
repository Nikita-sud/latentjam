/*
 * Copyright (c) 2026 LatentJam Project
 * SPDX-License-Identifier: Apache-2.0
 */
package io.github.nikitasud.latentjam.app

import kotlinx.coroutines.CompletableDeferred
import kotlinx.coroutines.awaitCancellation
import kotlinx.coroutines.cancelAndJoin
import kotlinx.coroutines.currentCoroutineContext
import kotlinx.coroutines.isActive
import kotlinx.coroutines.launch
import kotlinx.coroutines.test.runTest
import kotlinx.coroutines.yield
import kotlin.test.Test
import kotlin.test.assertEquals
import kotlin.test.assertFailsWith
import kotlin.test.assertFalse
import kotlin.test.assertTrue

class AutomaticIndexingRunTest {

    @Test
    fun `failed work preserves its checkpoint and leaves analysis available for retry`() = runTest {
        var state = AutomaticIndexingState(running = true)
        var staged = 0
        var persisted = 0
        var notificationsFinished = 0
        var promptsCancelled = 0

        runAutomaticIndexingSafely(
            checkpoint = { persisted = staged },
            finishNotification = { notificationsFinished++ },
            cancelNotificationPrompt = { promptsCancelled++ },
            onStopped = { state = state.copy(running = false) },
        ) {
            staged = 8
            // A failed preference write or rejected foreground-service update must not escape
            // the app-lifetime launch and take playback down with it.
            throw IllegalStateException("Storage is temporarily unavailable")
        }

        assertEquals(8, persisted)
        assertEquals(1, notificationsFinished)
        assertEquals(1, promptsCancelled)
        assertFalse(state.running)
        assertFalse(state.complete)

        state = state.copy(running = true)
        runAutomaticIndexingSafely(
            checkpoint = { persisted = staged },
            finishNotification = { notificationsFinished++ },
            cancelNotificationPrompt = { promptsCancelled++ },
            onStopped = { state = state.copy(running = false) },
        ) {
            staged += 8
            state = state.copy(complete = true)
        }
        assertEquals(16, persisted)
        assertEquals(2, notificationsFinished)
        assertEquals(2, promptsCancelled)
        assertFalse(state.running)
        assertTrue(state.complete)
    }

    @Test
    fun `work that runs out of memory stops the pass instead of ending the process`() = runTest {
        var state = AutomaticIndexingState(running = true)
        var interrupted: Exception? = null
        var checkpoints = 0

        runAutomaticIndexingSafely(
            checkpoint = { checkpoints++ },
            finishNotification = {},
            cancelNotificationPrompt = {},
            onStopped = { state = state.copy(running = false) },
            onInterrupted = { interrupted = it },
        ) {
            throw OutOfMemoryError()
        }

        assertTrue(interrupted is AnalysisOutOfMemory)
        assertEquals(1, checkpoints)
        assertFalse(state.running)
        assertFalse(state.complete)
    }

    @Test
    fun `a checkpoint that runs out of memory still releases everything`() = runTest {
        val released = mutableListOf<String>()

        runAutomaticIndexingSafely(
            checkpoint = { throw OutOfMemoryError() },
            finishNotification = { released += "notification" },
            cancelNotificationPrompt = { released += "prompt" },
            onStopped = { released += "stopped" },
        ) {
            throw OutOfMemoryError()
        }

        assertEquals(listOf("notification", "prompt", "stopped"), released)
    }

    @Test
    fun `an error that is not memory still reaches the caller`() = runTest {
        var stopped = false
        assertFailsWith<Glitch> {
            runAutomaticIndexingSafely(
                checkpoint = {},
                finishNotification = {},
                cancelNotificationPrompt = {},
                onStopped = { stopped = true },
            ) {
                throw Glitch()
            }
        }
        assertTrue(stopped)
    }

    /** What the platform's OutOfMemoryError is to common code, which cannot name it: an [Error] of that name. */
    private class OutOfMemoryError : Error("out of memory")

    private class Glitch : Error("a bug, not memory")

    @Test
    fun `every cleanup is attempted even when storage and notification cleanup both fail`() = runTest {
        val released = mutableListOf<String>()
        var state = AutomaticIndexingState(running = true)

        runAutomaticIndexingSafely(
            checkpoint = {
                released += "checkpoint"
                throw IllegalStateException("Disk full")
            },
            finishNotification = {
                released += "notification"
                throw IllegalStateException("Service unavailable")
            },
            cancelNotificationPrompt = {
                released += "prompt"
                throw IllegalStateException("Prompt unavailable")
            },
            onStopped = {
                released += "stopped"
                state = state.copy(running = false)
            },
        ) {
            throw IllegalStateException("Checkpoint failed during indexing")
        }

        assertEquals(listOf("checkpoint", "notification", "prompt", "stopped"), released)
        assertFalse(state.running)
        assertFalse(state.complete)
    }

    @Test
    fun `cancellation remains cancellation and finishes a suspending checkpoint before replacement`() =
        runTest {
            val started = CompletableDeferred<Unit>()
            val released = mutableListOf<String>()
            var checkpointWasActive = false
            var returnedNormally = false
            val worker = launch {
                runAutomaticIndexingSafely(
                    checkpoint = {
                        yield()
                        checkpointWasActive = currentCoroutineContext().isActive
                        released += "checkpoint"
                    },
                    finishNotification = { released += "notification" },
                    cancelNotificationPrompt = { released += "prompt" },
                    onStopped = { released += "stopped" },
                ) {
                    started.complete(Unit)
                    awaitCancellation()
                }
                returnedNormally = true
            }
            started.await()

            worker.cancelAndJoin()
            released += "replacement"

            assertTrue(worker.isCancelled)
            assertFalse(returnedNormally)
            assertTrue(checkpointWasActive)
            assertEquals(
                listOf("checkpoint", "notification", "prompt", "stopped", "replacement"),
                released,
            )
        }

    @Test
    fun aPassIsEnteredAgainOnlyOnceTheIndexHasBeenRead() = runTest {
        val state = kotlinx.coroutines.flow.MutableStateFlow(0)
        var unreadable = true
        val waiting = launch { awaitAudioIndexRead(state) { unreadable } }
        yield()
        assertTrue(waiting.isActive)

        // The engine's state moved, but the index is still not read.
        state.value = 1
        yield()
        assertTrue(waiting.isActive)

        // A press read it: the flag is cleared before the state that reports it.
        unreadable = false
        state.value = 2
        waiting.join()
    }

    @Test
    fun anIndexAlreadyReadIsNotWaitedFor() = runTest {
        awaitAudioIndexRead(kotlinx.coroutines.flow.MutableStateFlow(0)) { false }
    }
}
