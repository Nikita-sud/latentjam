/*
 * Copyright (c) 2026 LatentJam Project
 * SPDX-License-Identifier: Apache-2.0
 */
package io.github.nikitasud.latentjam.playback

import androidx.media3.common.Player
import kotlin.test.Test
import kotlin.test.assertEquals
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
    fun aRowThatComesAfterTheEndIsGoneToWithoutAPlayOfOurOwn() {
        val calls = mutableListOf<String>()
        val player = java.lang.reflect.Proxy.newProxyInstance(Player::class.java.classLoader, arrayOf(Player::class.java)) { _, method, args ->
            calls += method.name + args.orEmpty().toList()
            null
        } as Player
        player.moveOnStillMeaningToPlay(3)
        assertEquals(listOf("seekTo[3, 0]"), calls)
    }

    @Test
    fun onlyAPhoneCallHoldsTheSoundAgainstARepeatedPlay() {
        val lost = Player.PLAYBACK_SUPPRESSION_REASON_TRANSIENT_AUDIO_FOCUS_LOSS
        assertTrue(phoneCallHoldsSound(lost, android.media.AudioManager.MODE_IN_CALL))
        assertTrue(phoneCallHoldsSound(lost, android.media.AudioManager.MODE_RINGTONE))
        assertFalse(phoneCallHoldsSound(lost, android.media.AudioManager.MODE_NORMAL), "a spoken direction, a recording")
        assertFalse(phoneCallHoldsSound(lost, android.media.AudioManager.MODE_IN_COMMUNICATION), "the system lets a Play take the sound there")
        assertFalse(phoneCallHoldsSound(Player.PLAYBACK_SUPPRESSION_REASON_NONE, android.media.AudioManager.MODE_IN_CALL))
    }

    @Test
    fun theSecondOfTwoQuickPressesIsADoublePress() {
        val hook = android.view.KeyEvent.KEYCODE_HEADSETHOOK
        val toggle = android.view.KeyEvent.KEYCODE_MEDIA_PLAY_PAUSE
        val down = android.view.KeyEvent.ACTION_DOWN
        val up = android.view.KeyEvent.ACTION_UP
        for (key in listOf(hook, toggle)) {
            val presses = DoublePress(300)
            assertFalse(presses.isSecond(key, down, 0, 1_000))
            assertFalse(presses.isSecond(key, up, 0, 1_050))
            assertTrue(presses.isSecond(key, down, 0, 1_200))
            assertFalse(presses.isSecond(key, down, 0, 1_300), "a third press is the first of the next two")
            assertTrue(presses.isSecond(key, down, 0, 1_400))
        }
        val slow = DoublePress(300)
        assertFalse(slow.isSecond(hook, down, 0, 1_000))
        assertFalse(slow.isSecond(hook, down, 0, 1_300))
        val mixed = DoublePress(300)
        assertFalse(mixed.isSecond(hook, down, 0, 1_000))
        assertFalse(mixed.isSecond(android.view.KeyEvent.KEYCODE_MEDIA_PREVIOUS, down, 0, 1_050))
        assertFalse(mixed.isSecond(hook, down, 0, 1_100), "another key between")
        val held = DoublePress(300)
        assertFalse(held.isSecond(hook, down, 0, 1_000))
        assertFalse(held.isSecond(hook, down, 1, 1_100), "a long press")
        assertFalse(held.isSecond(hook, down, 0, 1_200))
    }

    @Test
    fun aNextKeyWaitsOnlyWhereSmartStillPlansTheRowAfterThisSong() {
        val next = android.view.KeyEvent.KEYCODE_MEDIA_NEXT
        val down = android.view.KeyEvent.ACTION_DOWN
        fun waits(
            key: Int = next,
            action: Int = down,
            repeat: Int = 0,
            mode: ShuffleMode = ShuffleMode.SMART,
            id: String? = "1",
            hasNext: Boolean = false,
            state: Int = Player.STATE_READY,
        ) = nextKeyWaitsForSmart(key, action, repeat, mode, id, hasNext, state)

        assertTrue(waits())
        assertTrue(waits(key = android.view.KeyEvent.KEYCODE_MEDIA_SKIP_FORWARD), "Media3 takes it for Next too")
        assertTrue(waits(state = Player.STATE_BUFFERING))
        // Media3 skips by itself where there is a row, and elsewhere nothing will come.
        assertFalse(waits(hasNext = true))
        assertFalse(waits(mode = ShuffleMode.OFF))
        assertFalse(waits(mode = ShuffleMode.ON))
        assertFalse(waits(id = null), "an empty queue")
        assertFalse(waits(id = temporaryTrackId("content://file").value), "SMART plans nothing after a temporary track")
        assertFalse(waits(state = Player.STATE_ENDED), "a song that ended goes on by itself")
        assertFalse(waits(action = android.view.KeyEvent.ACTION_UP))
        assertFalse(waits(repeat = 1))
        for (key in listOf(
            android.view.KeyEvent.KEYCODE_MEDIA_PREVIOUS,
            android.view.KeyEvent.KEYCODE_MEDIA_PLAY_PAUSE,
            android.view.KeyEvent.KEYCODE_HEADSETHOOK,
            android.view.KeyEvent.KEYCODE_MEDIA_FAST_FORWARD,
        )) {
            assertFalse(waits(key = key))
        }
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
