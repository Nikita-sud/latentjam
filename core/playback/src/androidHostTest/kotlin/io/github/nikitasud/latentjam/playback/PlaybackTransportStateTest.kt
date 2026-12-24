/*
 * Copyright (c) 2026 LatentJam Project
 * SPDX-License-Identifier: Apache-2.0
 */
package io.github.nikitasud.latentjam.playback

import androidx.media3.common.Player
import kotlin.test.Test
import kotlin.test.assertFalse
import kotlin.test.assertTrue

class PlaybackTransportStateTest {
    @Test
    fun seekBufferingKeepsThePauseActionUntilPlaybackResumes() {
        for (state in listOf(Player.STATE_READY, Player.STATE_BUFFERING, Player.STATE_READY)) {
            assertTrue(showPauseButton(true, state, pausePending = false))
        }
    }

    @Test
    fun seekingWhilePausedNeverShowsAPauseAction() {
        for (state in listOf(Player.STATE_READY, Player.STATE_BUFFERING, Player.STATE_READY)) {
            assertFalse(showPauseButton(false, state, pausePending = false))
        }
    }

    @Test
    fun explicitPauseTakesEffectEvenIfTheFadeIsStillFinishing() {
        assertFalse(showPauseButton(true, Player.STATE_READY, pausePending = true))
        assertFalse(showPauseButton(true, Player.STATE_BUFFERING, pausePending = true))
    }

    @Test
    fun stoppedFailedAndCompletedPlayersOfferPlayEvenWithStaleIntent() {
        assertFalse(showPauseButton(true, Player.STATE_IDLE, pausePending = false))
        assertFalse(showPauseButton(true, Player.STATE_ENDED, pausePending = false))
    }

    @Test
    fun aToggleOnAPlayerThatOffersPlayPlays() {
        // The queue ended, or a controller stopped the player: it still "means to play", and the button shows Play.
        // A toggle read from that stale intent paused instead, and the first press did nothing.
        val down = android.view.KeyEvent.ACTION_DOWN
        for (key in listOf(android.view.KeyEvent.KEYCODE_MEDIA_PLAY_PAUSE, android.view.KeyEvent.KEYCODE_HEADSETHOOK)) {
            assertTrue(toggleKeyMeansPlay(key, down, 0, playWhenReady = true, playbackState = Player.STATE_ENDED, pausePending = false))
            assertTrue(toggleKeyMeansPlay(key, down, 0, playWhenReady = true, playbackState = Player.STATE_IDLE, pausePending = false))
            // Playing: the toggle is a pause, and Media3's own handling (double press, long press) stays in charge.
            assertFalse(toggleKeyMeansPlay(key, down, 0, playWhenReady = true, playbackState = Player.STATE_READY, pausePending = false))
            assertFalse(toggleKeyMeansPlay(key, down, 0, playWhenReady = true, playbackState = Player.STATE_BUFFERING, pausePending = false))
            // Paused the ordinary way: Media3 plays by itself.
            assertFalse(toggleKeyMeansPlay(key, down, 0, playWhenReady = false, playbackState = Player.STATE_READY, pausePending = false))
            // The key's release and its repeats are not presses.
            assertFalse(toggleKeyMeansPlay(key, android.view.KeyEvent.ACTION_UP, 0, true, Player.STATE_ENDED, false))
            assertFalse(toggleKeyMeansPlay(key, down, 1, true, Player.STATE_ENDED, false))
        }
        assertFalse(toggleKeyMeansPlay(android.view.KeyEvent.KEYCODE_MEDIA_NEXT, down, 0, true, Player.STATE_ENDED, false))
        // With nothing in the queue there is nothing for Play to start: the press is Media3's, which asks the app
        // for the queue it last had.
        assertFalse(
            toggleKeyMeansPlay(android.view.KeyEvent.KEYCODE_HEADSETHOOK, down, 0, true, Player.STATE_ENDED, false, queueEmpty = true),
        )
        // The in-app button asks the same question the other way round.
        assertFalse(showPauseButton(true, Player.STATE_IDLE, pausePending = false))
    }

    @Test
    fun aDoublePressOnAnEndedQueuePlaysAndDoesNotPauseAgain() {
        val hook = android.view.KeyEvent.KEYCODE_HEADSETHOOK
        val down = android.view.KeyEvent.ACTION_DOWN
        val presses = PressesAfterPlay(windowMs = 300)
        assertFalse(presses.swallow(hook, down, 0, nowMs = 900), "nothing was played by a key yet")
        presses.played(nowMs = 1_000)
        assertFalse(presses.swallow(hook, android.view.KeyEvent.ACTION_UP, 0, nowMs = 1_050))
        assertFalse(presses.swallow(android.view.KeyEvent.KEYCODE_MEDIA_NEXT, down, 0, nowMs = 1_100))
        assertTrue(presses.swallow(hook, down, 0, nowMs = 1_150))
        assertTrue(presses.swallow(hook, down, 0, nowMs = 1_400), "the third of a triple press")
        assertFalse(presses.swallow(hook, down, 0, nowMs = 2_400), "a press of its own pauses")
        assertFalse(presses.swallow(hook, down, 0, nowMs = 2_500))
    }

    @Test
    fun onlyThePlayersOwnStopAtTheEndOfARowCountsAsPlayedOut() {
        assertTrue(pausedAtEndOfItem(playWhenReady = false, reason = Player.PLAY_WHEN_READY_CHANGE_REASON_END_OF_MEDIA_ITEM))
        // A pause by the listener, by a call or by unplugged headphones leaves the row unfinished.
        assertFalse(pausedAtEndOfItem(false, Player.PLAY_WHEN_READY_CHANGE_REASON_USER_REQUEST))
        assertFalse(pausedAtEndOfItem(false, Player.PLAY_WHEN_READY_CHANGE_REASON_AUDIO_FOCUS_LOSS))
        assertFalse(pausedAtEndOfItem(false, Player.PLAY_WHEN_READY_CHANGE_REASON_AUDIO_BECOMING_NOISY))
        assertFalse(pausedAtEndOfItem(true, Player.PLAY_WHEN_READY_CHANGE_REASON_USER_REQUEST))
    }
}
