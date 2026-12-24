/*
 * Copyright (c) 2026 LatentJam Project
 * SPDX-License-Identifier: Apache-2.0
 */
package io.github.nikitasud.latentjam.app

import androidx.compose.foundation.interaction.MutableInteractionSource
import androidx.compose.ui.input.key.Key
import androidx.compose.ui.input.key.KeyEventType
import kotlinx.coroutines.ExperimentalCoroutinesApi
import kotlinx.coroutines.test.TestScope
import kotlinx.coroutines.test.advanceTimeBy
import kotlinx.coroutines.test.runCurrent
import kotlinx.coroutines.test.runTest
import kotlin.test.Test
import kotlin.test.assertEquals
import kotlin.test.assertFalse
import kotlin.test.assertTrue

/** What the controls of the player and the equalizer make of a hardware keyboard or a D-pad. */
@OptIn(ExperimentalCoroutinesApi::class)
internal class KeyboardControlsTest {
    private val done = mutableListOf<String>()

    private fun TestScope.presses(holdMs: Long? = 400L) = KeyPresses(
        scope = backgroundScope,
        interactionSource = MutableInteractionSource(),
        holdMs = holdMs,
        onTap = { done += "tap" },
        onHoldStart = { done += "hold" },
        onHoldEnd = { released -> done += if (released) "released" else "cancelled" },
    )

    private fun KeyPresses.down(key: Key, repeat: Boolean = false) = onKey(key, KeyEventType.KeyDown, repeat)
    private fun KeyPresses.up(key: Key) = onKey(key, KeyEventType.KeyUp, repeat = false)

    @Test
    fun everyPressKeyTapsOnceAsItComesUp() = runTest {
        val presses = presses()
        for (key in listOf(Key.Enter, Key.NumPadEnter, Key.Spacebar, Key.DirectionCenter)) {
            done.clear()
            assertTrue(presses.down(key))
            assertEquals(emptyList<String>(), done)
            assertTrue(presses.up(key))
            assertEquals(listOf("tap"), done)
        }
    }

    @Test
    fun aRepeatedKeyIsOnePress() = runTest {
        val presses = presses()
        presses.down(Key.Enter)
        repeat(5) { assertTrue(presses.down(Key.Enter, repeat = true)) }
        presses.up(Key.Enter)
        assertEquals(listOf("tap"), done)
    }

    @Test
    fun aKeyHeldPastTheThresholdHoldsAndDoesNotTap() = runTest {
        val presses = presses()
        presses.down(Key.Enter)
        advanceTimeBy(401)
        runCurrent()
        assertEquals(listOf("hold"), done)
        presses.up(Key.Enter)
        assertEquals(listOf("hold", "released"), done)
        // The next press starts afresh.
        presses.down(Key.Enter)
        presses.up(Key.Enter)
        assertEquals(listOf("hold", "released", "tap"), done)
    }

    @Test
    fun withoutAHoldALongPressIsStillATap() = runTest {
        val presses = presses(holdMs = null)
        presses.down(Key.Spacebar)
        advanceTimeBy(10_000)
        runCurrent()
        presses.up(Key.Spacebar)
        assertEquals(listOf("tap"), done)
    }

    @Test
    fun losingTheKeyEndsAHoldAndNeverTaps() = runTest {
        val presses = presses()
        presses.down(Key.Enter)
        presses.cancel()
        assertFalse(presses.up(Key.Enter))
        advanceTimeBy(1_000)
        runCurrent()
        assertEquals(emptyList<String>(), done)
        presses.down(Key.Enter)
        advanceTimeBy(401)
        runCurrent()
        presses.cancel()
        presses.cancel()
        assertEquals(listOf("hold", "cancelled"), done)
    }

    @Test
    fun aKeyThatWasDownBeforeTheFocusCamePressesNothing() = runTest {
        val presses = presses()
        presses.down(Key.Enter, repeat = true)
        presses.up(Key.Enter)
        assertEquals(emptyList<String>(), done)
    }

    @Test
    fun aSecondKeyDuringAPressDoesNotPressAgain() = runTest {
        val presses = presses()
        presses.down(Key.Enter)
        assertTrue(presses.down(Key.Spacebar))
        assertTrue(presses.up(Key.Spacebar))
        assertEquals(emptyList<String>(), done)
        presses.up(Key.Enter)
        assertEquals(listOf("tap"), done)
    }

    @Test
    fun otherKeysPassThroughAButton() = runTest {
        val presses = presses()
        for (key in listOf(Key.Tab, Key.DirectionLeft, Key.DirectionDown, Key.MediaPlayPause, Key.MediaNext, Key.Escape)) {
            assertFalse(presses.down(key))
            assertFalse(presses.up(key))
        }
        assertEquals(emptyList<String>(), done)
    }

    @Test
    fun aLyingBarTakesLeftAndRightAndAnUprightOneUpAndDown() {
        fun steps(vertical: Boolean) =
            listOf(Key.DirectionLeft, Key.DirectionRight, Key.DirectionDown, Key.DirectionUp).map { arrowStep(it, vertical) }
        assertEquals(listOf(-1, 1, 0, 0), steps(vertical = false))
        assertEquals(listOf(0, 0, -1, 1), steps(vertical = true))
        assertEquals(0, arrowStep(Key.Tab, vertical = false))
        assertEquals(0, arrowStep(Key.Enter, vertical = true))
    }

    @Test
    fun aStepIsATwentiethOfTheRangeAndStopsAtItsEnds() {
        assertEquals(110_000f, steppedValue(100_000f, 0f..200_000f, 1))
        assertEquals(90_000f, steppedValue(100_000f, 0f..200_000f, -1))
        assertEquals(200_000f, steppedValue(195_000f, 0f..200_000f, 1))
        assertEquals(-1_200f, steppedValue(-1_200f, -1_200f..1_200f, -1))
        assertEquals(120f, steppedValue(0f, -1_200f..1_200f, 1))
    }

    @Test
    fun aHeldArrowGoesOnMovingABar() {
        val arrow = HeldArrow()
        assertTrue(arrow.takes(Key.DirectionUp, KeyEventType.KeyDown, repeat = false))
        assertTrue(arrow.takes(Key.DirectionUp, KeyEventType.KeyDown, repeat = true))
        assertTrue(arrow.takes(Key.DirectionUp, KeyEventType.KeyUp, repeat = false))
        assertFalse(arrow.takes(Key.DirectionUp, KeyEventType.KeyDown, repeat = true))
    }

    @Test
    fun anArrowHeldIntoTheNextSongMovesNothingMore() {
        val arrow = HeldArrow()
        fun down(repeat: Boolean, song: Any): Boolean {
            // Moving or spent, the key stays the bar's: passed on, it would move the focus.
            assertTrue(arrow.takes(Key.DirectionRight, KeyEventType.KeyDown, repeat, song))
            return arrow.moves
        }
        assertTrue(down(repeat = false, song = "a" to 0))
        assertTrue(down(repeat = true, song = "a" to 0))
        // The same song once more in the queue is another entry.
        assertFalse(down(repeat = true, song = "a" to 1))
        assertFalse(down(repeat = true, song = "a" to 1))
        // Back on the first entry the key is still the one that was spent.
        assertFalse(down(repeat = true, song = "a" to 0))
        assertTrue(arrow.takes(Key.DirectionRight, KeyEventType.KeyUp, repeat = false, subject = "a" to 0))
        assertTrue(down(repeat = false, song = "a" to 1))
    }

    @Test
    fun anArrowHeldToAnEndIsSpentUntilItIsPressedAgain() {
        // Under repeat-one the song starts again as the same entry of the queue.
        val arrow = HeldArrow()
        arrow.takes(Key.DirectionRight, KeyEventType.KeyDown, repeat = false)
        arrow.spend()
        assertTrue(arrow.takes(Key.DirectionRight, KeyEventType.KeyDown, repeat = true))
        assertFalse(arrow.moves)
        // The other arrow is a press of its own.
        assertTrue(arrow.takes(Key.DirectionLeft, KeyEventType.KeyDown, repeat = false))
        assertTrue(arrow.moves)
    }

    @Test
    fun anArrowHeldOnTheWayToABarPassesItBy() {
        val arrow = HeldArrow()
        assertFalse(arrow.takes(Key.DirectionDown, KeyEventType.KeyDown, repeat = true))
        assertFalse(arrow.takes(Key.DirectionDown, KeyEventType.KeyUp, repeat = false))
        assertTrue(arrow.takes(Key.DirectionDown, KeyEventType.KeyDown, repeat = false))
        arrow.release()
        assertFalse(arrow.takes(Key.DirectionDown, KeyEventType.KeyDown, repeat = true))
    }
}
