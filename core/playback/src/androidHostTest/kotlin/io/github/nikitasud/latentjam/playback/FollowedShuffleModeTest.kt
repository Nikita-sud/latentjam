/*
 * Copyright (c) 2026 LatentJam Project
 * SPDX-License-Identifier: Apache-2.0
 */
package io.github.nikitasud.latentjam.playback

import kotlin.test.AfterTest
import kotlin.test.BeforeTest
import kotlin.test.Test
import kotlin.test.assertEquals
import kotlin.test.assertFalse
import kotlin.test.assertTrue

/** Shuffle switched by a car, by the app's buttons and by a restored session, as the app's controller hears of it. */
internal class FollowedShuffleModeTest {

    @BeforeTest
    @AfterTest
    fun reset() {
        AndroidShuffleModeRegistry.setSmartAvailable(true)
        AndroidShuffleModeRegistry.set(ShuffleMode.OFF)
    }

    /**
     * The player with the service's listener, and the app's controller with its copy of the player's flag. The two ways
     * a change reaches the controller, that copy and the registry's flow, are delivered by hand, in either order.
     */
    private class Session(start: ShuffleMode) {
        val followed = FollowedShuffleMode().apply { mode = start }
        var playerFlag = start == ShuffleMode.ON
        var controllerFlag = playerFlag
        var flagEvents = 0
        val transitions = mutableListOf<Pair<ShuffleMode, ShuffleMode>>()

        init {
            AndroidShuffleModeRegistry.set(start)
        }

        /** The player's flag is set, by whoever: PlaybackService's listener tells the registry. */
        fun setPlayer(enabled: Boolean) {
            if (playerFlag == enabled) return
            playerFlag = enabled
            flagEvents++
            if (!(AndroidShuffleModeRegistry.mode.value == ShuffleMode.SMART && !enabled)) {
                AndroidShuffleModeRegistry.set(if (enabled) ShuffleMode.ON else ShuffleMode.OFF)
            }
        }

        fun deliverFlag() {
            if (controllerFlag == playerFlag) return
            controllerFlag = playerFlag
            followed.onPlayerShuffle(controllerFlag)
        }

        /** The collector of the registry's flow: AndroidPlaybackController.applyShuffleMode. */
        fun deliverRegistry() {
            val next = AndroidShuffleModeRegistry.mode.value
            if (followed.isIn(next, controllerFlag)) return
            transitions += followed.mode to next
            followed.mode = next
            val flag = next == ShuffleMode.ON
            if (controllerFlag != flag) {
                controllerFlag = flag
                followed.onPlayerShuffle(flag)
            }
            setPlayer(flag)
        }

        fun deliverAll(flagFirst: Boolean) = repeat(3) {
            if (flagFirst) deliverFlag()
            deliverRegistry()
            deliverFlag()
        }
    }

    @Test
    fun shuffleSwitchedByACarGoesThroughTheAppsOwnChangeOfModeOnce() {
        val changes = listOf(
            ShuffleMode.SMART to ShuffleMode.ON,
            ShuffleMode.OFF to ShuffleMode.ON,
            ShuffleMode.ON to ShuffleMode.OFF,
        )
        for (change in changes) for (flagFirst in listOf(true, false)) {
            val session = Session(change.first)
            session.setPlayer(change.second == ShuffleMode.ON)
            session.deliverAll(flagFirst)
            assertEquals(listOf(change), session.transitions, "flag first: $flagFirst")
            assertEquals(1, session.flagEvents, "the player's flag is not switched back and forth")
            assertEquals(change.second, session.followed.mode)
            assertEquals(change.second, AndroidShuffleModeRegistry.mode.value)
        }
    }

    @Test
    fun aCarSwitchingShuffleOffInSmartChangesNothing() {
        val session = Session(ShuffleMode.SMART)
        session.setPlayer(false)
        session.deliverAll(flagFirst = true)
        assertEquals(emptyList(), session.transitions)
        assertEquals(ShuffleMode.SMART, AndroidShuffleModeRegistry.mode.value)
    }

    @Test
    fun eachPressOfTheAppsOwnButtonIsOneChange() {
        for (flagFirst in listOf(true, false)) {
            val session = Session(ShuffleMode.OFF)
            repeat(3) {
                AndroidShuffleModeRegistry.cycle()
                session.deliverAll(flagFirst)
            }
            assertEquals(
                listOf(
                    ShuffleMode.OFF to ShuffleMode.ON,
                    ShuffleMode.ON to ShuffleMode.SMART,
                    ShuffleMode.SMART to ShuffleMode.OFF,
                ),
                session.transitions,
            )
            assertEquals(2, session.flagEvents)
        }
    }

    @Test
    fun aSessionRestoredInShuffleIsNotOrderedAnew() {
        val session = Session(ShuffleMode.OFF)
        // The service puts the saved queue in and its mode in force; the controller takes the mode with the queue, before
        // it hears of the flag.
        AndroidShuffleModeRegistry.set(ShuffleMode.ON)
        session.setPlayer(true)
        session.followed.mode = ShuffleMode.ON
        session.deliverAll(flagFirst = true)
        assertEquals(emptyList(), session.transitions)
    }

    @Test
    fun aQueueNotYetInThePlayersModeIsNotPublished() {
        val followed = FollowedShuffleMode().apply { mode = ShuffleMode.SMART }
        assertTrue(followed.onPlayerShuffle(false))
        assertFalse(followed.onPlayerShuffle(true))
        followed.mode = ShuffleMode.ON
        assertTrue(followed.onPlayerShuffle(true))
        assertFalse(followed.onPlayerShuffle(false))
    }
}
