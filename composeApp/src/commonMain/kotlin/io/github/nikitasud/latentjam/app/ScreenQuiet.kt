/*
 * Copyright (c) 2026 LatentJam Project
 * SPDX-License-Identifier: Apache-2.0
 */
package io.github.nikitasud.latentjam.app

import androidx.compose.runtime.Composable
import androidx.compose.runtime.withFrameNanos
import androidx.compose.ui.Modifier
import androidx.compose.ui.geometry.Offset
import androidx.compose.ui.input.nestedscroll.NestedScrollConnection
import androidx.compose.ui.input.nestedscroll.NestedScrollSource
import androidx.compose.ui.input.nestedscroll.nestedScroll
import androidx.compose.ui.input.pointer.PointerEventPass
import androidx.compose.ui.input.pointer.pointerInput
import kotlinx.coroutines.delay
import kotlinx.coroutines.sync.Mutex
import kotlinx.coroutines.sync.withLock
import kotlin.time.Duration
import kotlin.time.Duration.Companion.milliseconds
import kotlin.time.TimeSource

/**
 * Finds the moments when nothing on screen moves and no finger is down, and prepares there, one piece
 * at a time, what would otherwise be composed on the first frame of a movement: the player behind its
 * pill and the pages beside the current one. Each costs several frames' worth of work, which shows as
 * a stutter under a finger and as nothing at all on a still screen.
 */
internal class ScreenQuiet(
    private val preparesAhead: Boolean = true,
    time: TimeSource = TimeSource.Monotonic,
) : NestedScrollConnection {
    private val start = time.markNow()
    private var lastMotion: Duration = start.elapsedNow()
    private var lastStep: Duration = -BETWEEN
    private var pressed = false
    private val turn = Mutex()

    fun touched(pressed: Boolean) {
        this.pressed = pressed
        lastMotion = start.elapsedNow()
    }

    /** Every step of a drag or a fling passes here; nothing is ever consumed. */
    override fun onPreScroll(available: Offset, source: NestedScrollSource): Offset {
        lastMotion = start.elapsedNow()
        return Offset.Zero
    }

    /**
     * How much longer the screen must stay still: [QUIET] after the last motion and after [asked], since
     * what asks often does so as it appears, with a movement of its own; and [BETWEEN] after the last piece.
     */
    fun remaining(asked: Duration = Duration.ZERO): Duration {
        if (pressed) return QUIET
        val now = start.elapsedNow()
        return maxOf(QUIET - (now - maxOf(lastMotion, asked)), BETWEEN - (now - lastStep), Duration.ZERO)
    }

    /** Runs [step] on a still screen. Waits for a frame first, so nothing is prepared in the background. */
    suspend fun prepare(step: () -> Unit) {
        if (!preparesAhead) return
        val asked = start.elapsedNow()
        turn.withLock {
            do {
                while (remaining(asked) > Duration.ZERO) delay(remaining(asked).coerceAtLeast(16.milliseconds))
                withFrameNanos { }
            } while (remaining(asked) > Duration.ZERO)
            stepped()
            step()
        }
    }

    /**
     * The next piece gets frames of its own. Kept as a time, not waited for here: the step usually removes
     * the effect that asked for it, which would cancel the wait.
     */
    fun stepped() {
        lastStep = start.elapsedNow()
    }

    companion object {
        /** Longer than any page or player transition that a tap can start. */
        val QUIET = 800.milliseconds
        val BETWEEN = 150.milliseconds
    }
}

/**
 * False on a device short of memory: a player and pages the listener may never open stay unbuilt there
 * (about 65 MB on a phone with a large screen), and each is composed on its first visit instead.
 */
@Composable
internal expect fun rememberPreparesAhead(): Boolean

/** Reports touches and scrolling of everything inside to [quiet], without consuming any. */
internal fun Modifier.reportsMotionTo(quiet: ScreenQuiet): Modifier = this
    .pointerInput(quiet) {
        awaitPointerEventScope {
            while (true) {
                val event = awaitPointerEvent(PointerEventPass.Initial)
                quiet.touched(event.changes.any { it.pressed })
            }
        }
    }
    .nestedScroll(quiet)

/**
 * Pages whose first composition only lays out a list. For you records the cards it composes as shown,
 * and the Map and Statistics start real work, so those wait for the listener.
 */
internal val StartPage.preparedAhead: Boolean
    get() = when (this) {
        StartPage.FOR_YOU, StartPage.MAP, StartPage.STATISTICS -> false
        StartPage.PLAYLISTS, StartPage.TRACKS, StartPage.ALBUMS,
        StartPage.ARTISTS, StartPage.GENRES, StartPage.FOLDERS -> true
    }
