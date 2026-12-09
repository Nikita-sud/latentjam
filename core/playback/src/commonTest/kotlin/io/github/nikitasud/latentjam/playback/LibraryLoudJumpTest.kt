/*
 * Copyright (c) 2026 LatentJam Project
 * SPDX-License-Identifier: Apache-2.0
 */
package io.github.nikitasud.latentjam.playback

import kotlin.test.Test
import kotlin.test.assertFalse
import kotlin.test.assertTrue

class LibraryLoudJumpTest {
    private val iems = EqualizerPreampRoutes.keyFor(EqualizerOutputKind.USB, "CX31993")
    private val speaker = EqualizerPreampRoutes.keyFor(EqualizerOutputKind.SPEAKER, null)

    @Test
    fun afterTheAppsOwnEngineALibrarySongOnAQuietOutputIsAJump() {
        assertTrue(libraryLoudJump(-1800, iems, libraryHeardLast = false, heardOnOutputKey = iems))
        // Nothing was heard yet: the first sound of the session is as loud a surprise.
        assertTrue(libraryLoudJump(-1800, iems, libraryHeardLast = false, heardOnOutputKey = null))
    }

    @Test
    fun afterALibrarySongHeardOnTheSameOutputTheNextOneIsNoJump() {
        assertFalse(libraryLoudJump(-1800, iems, libraryHeardLast = true, heardOnOutputKey = iems))
    }

    @Test
    fun aLibrarySongHeardOnAnotherOutputDoesNotExcuseThisOne() {
        // Apple's player sounded on the speaker; the sensitive pair was plugged in since.
        assertTrue(libraryLoudJump(-1800, iems, libraryHeardLast = true, heardOnOutputKey = speaker))
        // The same kind of device is not the same device.
        val other = EqualizerPreampRoutes.keyFor(EqualizerOutputKind.USB, "Big Amp")
        assertTrue(libraryLoudJump(-1800, iems, libraryHeardLast = true, heardOnOutputKey = other))
    }

    @Test
    fun aStartThatWasOnlyAskedForExcusesNothing() {
        // The caller says "heard" only once Apple's player confirmed the start: until then the engine was last.
        assertTrue(libraryLoudJump(-1800, iems, libraryHeardLast = false, heardOnOutputKey = iems))
    }

    @Test
    fun anOutputThatIsNotKnownIsNeverTheSameOutput() {
        assertTrue(libraryLoudJump(-1800, null, libraryHeardLast = true, heardOnOutputKey = null))
        assertTrue(libraryLoudJump(-1800, iems, libraryHeardLast = true, heardOnOutputKey = null))
        assertTrue(libraryLoudJump(-1800, null, libraryHeardLast = true, heardOnOutputKey = iems))
    }

    @Test
    fun anOutputLessThanSixDecibelsDownIsNeverGuarded() {
        for (heard in listOf(true, false)) {
            for (on in listOf(iems, speaker, null)) {
                assertFalse(libraryLoudJump(0, iems, heard, on))
                assertFalse(libraryLoudJump(-599, iems, heard, on))
            }
        }
        assertTrue(libraryLoudJump(-600, iems, libraryHeardLast = false, heardOnOutputKey = null))
        assertTrue(libraryLoudJump(-600, iems, libraryHeardLast = true, heardOnOutputKey = speaker))
        assertFalse(libraryLoudJump(-600, iems, libraryHeardLast = true, heardOnOutputKey = iems))
    }
}
