/*
 * Copyright (c) 2026 LatentJam Project
 * SPDX-License-Identifier: Apache-2.0
 */
package io.github.nikitasud.latentjam.app

import io.github.nikitasud.latentjam.playback.NowPlaying
import io.github.nikitasud.latentjam.smart.TrackDescriptor
import io.github.nikitasud.latentjam.smart.TrackId
import kotlin.test.Test
import kotlin.test.assertFalse
import kotlin.test.assertTrue

internal class ExternalPlaybackResumeTest {
    @Test
    fun externalColdResumeIsNotPausedOrReloadedWhenUiOpens() {
        val external = TrackDescriptor(
            id = TrackId("external-current"),
            audioUri = "content://external-current",
        )

        assertFalse(
            shouldApplySavedPlaybackAfterPlatformSync(
                NowPlaying(track = external, isPlaying = true),
            ),
        )
    }

    @Test
    fun emptyPlatformSessionStillUsesSavedPlayback() {
        assertTrue(shouldApplySavedPlaybackAfterPlatformSync(NowPlaying()))
    }

    @Test
    fun aQueueTheRestoreGaveWayToIsNotLabelledWithTheSavedSource() {
        val queue = listOf(TrackDescriptor(TrackId("a")), TrackDescriptor(TrackId("b")))
        val paused = NowPlaying(track = queue[0], queue = queue, queueIndex = 0)

        assertTrue(savedQueueTookThePlayer(paused, choicesBefore = 1, choicesNow = 1))
        // A tap before the restore: still being prepared, or playing by now. A restored queue is paused.
        assertFalse(savedQueueTookThePlayer(NowPlaying(), choicesBefore = 1, choicesNow = 1))
        assertFalse(savedQueueTookThePlayer(paused.copy(isPlaying = true, showPauseButton = true), 1, 1))
        // A tap during it.
        assertFalse(savedQueueTookThePlayer(paused, choicesBefore = 1, choicesNow = 2))
    }
}
