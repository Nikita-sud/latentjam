/*
 * Copyright (c) 2026 LatentJam Project
 * SPDX-License-Identifier: Apache-2.0
 */
package io.github.nikitasud.latentjam.playback

import kotlin.test.Test
import kotlin.test.assertFalse
import kotlin.test.assertTrue

class InterruptionResumeTest {
    private val resume = InterruptionResume()

    private fun interruptedWhilePlaying() = resume.began(playing = true, pauseFading = false)

    @Test
    fun `music silenced by a call comes back when the call ends`() {
        interruptedWhilePlaying()
        assertTrue(resume.ended(shouldResume = true))
    }

    @Test
    fun `it stays paused when the system says not to resume or nothing was playing`() {
        interruptedWhilePlaying()
        assertFalse(resume.ended(shouldResume = false))
        assertFalse(resume.ended(shouldResume = true))

        resume.began(playing = false, pauseFading = false)
        assertFalse(resume.ended(shouldResume = true))
        // The listener's pause was still fading out when the call came.
        resume.began(playing = false, pauseFading = true)
        assertFalse(resume.ended(shouldResume = true))
    }

    @Test
    fun `a pause during the interruption calls the resume off`() {
        // The sleep timer running out, a pause from the lock screen or a headset, a queue that was cleared.
        interruptedWhilePlaying()
        resume.callOff()
        assertFalse(resume.ended(shouldResume = true))
    }

    @Test
    fun `a second interruption keeps what the listener last asked for`() {
        interruptedWhilePlaying()
        resume.began(playing = false, pauseFading = false)
        assertTrue(resume.ended(shouldResume = true))

        resume.over()
        interruptedWhilePlaying()
        resume.callOff()
        resume.began(playing = false, pauseFading = false)
        assertFalse(resume.ended(shouldResume = true))
    }

    @Test
    fun `a Play or a picked song the call refused is owed when it ends`() {
        interruptedWhilePlaying()
        resume.callOff()
        resume.playRefused()
        assertTrue(resume.ended(shouldResume = true))

        // Paused before the call, and a song picked during it.
        resume.over()
        resume.began(playing = false, pauseFading = false)
        resume.playRefused()
        assertTrue(resume.ended(shouldResume = true))
        // And a pause after that is again the last word.
        resume.over()
        resume.began(playing = false, pauseFading = false)
        resume.playRefused()
        resume.callOff()
        assertFalse(resume.ended(shouldResume = true))
    }

    @Test
    fun `a Play that worked during the interruption leaves nothing owed`() {
        interruptedWhilePlaying()
        resume.over()
        assertFalse(resume.pending)
        // Paused again by the listener, then the late end of the interruption.
        resume.callOff()
        assertFalse(resume.ended(shouldResume = true))
    }

    @Test
    fun `while the output is awaited after the call a pause or a new call decides`() {
        interruptedWhilePlaying()
        assertFalse(resume.due)
        resume.ended(shouldResume = true)
        assertTrue(resume.due)
        // Another call: not now, but at its end.
        resume.began(playing = false, pauseFading = false)
        assertFalse(resume.due)
        assertTrue(resume.ended(shouldResume = true))
        resume.callOff()
        assertFalse(resume.due)
    }

    @Test
    fun `a start refused with no interruption going on is owed nothing`() {
        resume.playRefused()
        assertFalse(resume.pending)
        interruptedWhilePlaying()
        assertTrue(resume.ended(shouldResume = true))
        resume.callOff()
        resume.playRefused()
        assertFalse(resume.pending)
    }
}
