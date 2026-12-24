/*
 * Copyright (c) 2026 LatentJam Project
 * SPDX-License-Identifier: Apache-2.0
 */
package io.github.nikitasud.latentjam.app

import kotlinx.coroutines.CoroutineScope
import kotlinx.coroutines.Job
import kotlinx.coroutines.awaitCancellation
import kotlinx.coroutines.cancel
import kotlinx.coroutines.test.StandardTestDispatcher
import kotlinx.coroutines.test.runCurrent
import kotlinx.coroutines.test.runTest
import kotlin.test.Test
import kotlin.test.assertFalse
import kotlin.test.assertTrue

@OptIn(kotlinx.coroutines.ExperimentalCoroutinesApi::class)
internal class LaunchAtOnceTest {
    @Test
    fun aScreenThatGoesRightAfterTheTapDoesNotLeaveTheFlagUp() = runTest {
        val screen = CoroutineScope(StandardTestDispatcher(testScheduler) + Job())
        var running = true
        screen.launchAtOnce {
            try {
                awaitCancellation()
            } finally {
                running = false
            }
        }
        assertTrue(running)
        screen.cancel()
        runCurrent()
        assertFalse(running)
    }
}
