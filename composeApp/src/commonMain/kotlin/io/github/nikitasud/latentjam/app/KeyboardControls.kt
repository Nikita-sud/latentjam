/*
 * Copyright (c) 2026 LatentJam Project
 * SPDX-License-Identifier: Apache-2.0
 */
package io.github.nikitasud.latentjam.app

import androidx.compose.foundation.focusable
import androidx.compose.foundation.indication
import androidx.compose.foundation.interaction.MutableInteractionSource
import androidx.compose.foundation.interaction.PressInteraction
import androidx.compose.material3.ripple
import androidx.compose.runtime.Composable
import androidx.compose.runtime.DisposableEffect
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.rememberCoroutineScope
import androidx.compose.runtime.rememberUpdatedState
import androidx.compose.runtime.snapshotFlow
import androidx.compose.ui.Modifier
import androidx.compose.ui.focus.FocusDirection
import androidx.compose.ui.focus.FocusManager
import androidx.compose.ui.focus.focusProperties
import androidx.compose.ui.focus.onFocusChanged
import androidx.compose.ui.geometry.Offset
import androidx.compose.ui.input.InputMode
import androidx.compose.ui.input.key.Key
import androidx.compose.ui.input.key.KeyEvent
import androidx.compose.ui.input.key.KeyEventType
import androidx.compose.ui.input.key.isAltPressed
import androidx.compose.ui.input.key.isCtrlPressed
import androidx.compose.ui.input.key.isMetaPressed
import androidx.compose.ui.input.key.key
import androidx.compose.ui.input.key.onKeyEvent
import androidx.compose.ui.input.key.type
import androidx.compose.ui.platform.LocalFocusManager
import androidx.compose.ui.platform.LocalInputModeManager
import androidx.compose.ui.platform.LocalWindowInfo
import kotlinx.coroutines.CoroutineScope
import kotlinx.coroutines.Job
import kotlinx.coroutines.delay
import kotlinx.coroutines.launch

/*
 * A hardware keyboard or a D-pad on the controls that handle their own touches. `clickable` gives a control focus and
 * the keys; a control made of `pointerInput` has neither unless it asks, and its semantics serve screen readers only.
 */

/** Sent again by the system while the key is held down, not pressed anew. */
internal expect val KeyEvent.isRepeat: Boolean

/** The keys that press a button, as `clickable` has them. */
internal fun isPressKey(key: Key): Boolean =
    key == Key.Enter || key == Key.NumPadEnter || key == Key.Spacebar || key == Key.DirectionCenter

/**
 * A press by a key, told apart as a finger's is: let go before [holdMs] it is [onTap], kept longer it is [onHoldStart]
 * and then [onHoldEnd]. One press of a key is one press, however often the system repeats it, and a key that was
 * already down when the control got focus presses nothing. With no [holdMs] there is only the tap.
 */
internal class KeyPresses(
    private val scope: CoroutineScope,
    private val interactionSource: MutableInteractionSource,
    private val holdMs: Long?,
    private val onTap: () -> Unit,
    private val onHoldStart: () -> Unit,
    private val onHoldEnd: (released: Boolean) -> Unit,
) {
    private var heldKey: Key? = null
    private var press: PressInteraction.Press? = null
    private var holding = false
    private var holdJob: Job? = null

    /** True when the key is this control's and goes no further. */
    fun onKey(key: Key, type: KeyEventType, repeat: Boolean): Boolean {
        if (!isPressKey(key)) return false
        return when (type) {
            KeyEventType.KeyDown -> {
                if (heldKey == null && !repeat) begin(key)
                true
            }
            KeyEventType.KeyUp -> {
                val ours = heldKey != null
                if (key == heldKey) end(released = true)
                ours
            }
            else -> false
        }
    }

    /** The key will not be seen to come up: focus, the window or the control itself has gone. */
    fun cancel() = end(released = false)

    private fun begin(key: Key) {
        heldKey = key
        // A key has no place on the control. The buttons' ripples are unbounded and start in the middle anyway.
        press = PressInteraction.Press(Offset.Zero).also { interactionSource.tryEmit(it) }
        if (holdMs != null) holdJob = scope.launch {
            delay(holdMs)
            holding = true
            onHoldStart()
        }
    }

    private fun end(released: Boolean) {
        val ended = press ?: return
        val held = holding
        holdJob?.cancel()
        holdJob = null
        heldKey = null
        press = null
        holding = false
        interactionSource.tryEmit(
            if (released) PressInteraction.Release(ended) else PressInteraction.Cancel(ended),
        )
        if (held) onHoldEnd(released) else if (released) onTap()
    }
}

/**
 * Keyboard focus, and [KeyPresses], for a control that handles its own touches. [interactionSource] should be the one
 * its `indication` draws: that is also what shows the focus. Nothing at all while not [enabled].
 *
 * A hold that opens a menu or a sheet belongs in [onHoldEnd]: opened in [onHoldStart], the new window would get the
 * key that is still down and press its own first row with it.
 */
@Composable
internal fun Modifier.pressedByKeys(
    interactionSource: MutableInteractionSource,
    holdMs: Long?,
    onTap: () -> Unit,
    onHoldStart: () -> Unit,
    onHoldEnd: (released: Boolean) -> Unit,
    enabled: Boolean = true,
): Modifier {
    if (!enabled) return this
    val scope = rememberCoroutineScope()
    val currentOnTap by rememberUpdatedState(onTap)
    val currentOnHoldStart by rememberUpdatedState(onHoldStart)
    val currentOnHoldEnd by rememberUpdatedState(onHoldEnd)
    val presses = remember(scope, interactionSource, holdMs) {
        KeyPresses(
            scope = scope,
            interactionSource = interactionSource,
            holdMs = holdMs,
            onTap = { currentOnTap() },
            onHoldStart = { currentOnHoldStart() },
            onHoldEnd = { currentOnHoldEnd(it) },
        )
    }
    // Read only when a key arrives: a control inside this one may hold the focus, and its keys are its own.
    val focused = remember { mutableStateOf(false) }
    val window = LocalWindowInfo.current
    // Another window can take the keys while one is down, and then gets its release.
    LaunchedEffect(presses, window) {
        snapshotFlow { window.isWindowFocused }.collect { if (!it) presses.cancel() }
    }
    DisposableEffect(presses) { onDispose { presses.cancel() } }
    return onKeyEvent { focused.value && presses.onKey(it.key, it.type, it.isRepeat) }
        .keyboardFocusable(interactionSource) {
            focused.value = it
            if (!it) presses.cancel()
        }
}

/** Which way an arrow moves the value of a bar: 1 up, -1 down, 0 when the arrow is not the bar's. */
internal fun arrowStep(key: Key, vertical: Boolean): Int = when (key) {
    Key.DirectionUp -> if (vertical) 1 else 0
    Key.DirectionDown -> if (vertical) -1 else 0
    Key.DirectionRight -> if (vertical) 0 else 1
    Key.DirectionLeft -> if (vertical) 0 else -1
    else -> 0
}

/** [value] one [step] further: the twentieth of the range by which a screen reader moves a bar with no steps. */
internal fun steppedValue(value: Float, range: ClosedFloatingPointRange<Float>, step: Int): Float =
    (value + step * (range.endInclusive - range.start) / BAR_STEPS).coerceIn(range.start, range.endInclusive)

/**
 * The arrow that is moving a bar. Holding it goes on moving, but an arrow that was already down when the bar got
 * focus does not: with Down held to go through a page, the bar that is passed must not change.
 *
 * One press belongs to one thing the bar shows, and is spent at an end of it. A song that is run to its end goes on to
 * the next one, or starts again under repeat, and a key still held would run through that one too. A spent key stays
 * the bar's until it is let go: passed on, it would move the focus away.
 */
internal class HeldArrow {
    private var held: Key? = null
    private var pressedOn: Any? = null
    private var spent = false

    /** Whether the arrow that is held may still move the bar. */
    val moves: Boolean get() = held != null && !spent

    /** True when the event is the bar's own. [subject] is what the bar shows now. */
    fun takes(key: Key, type: KeyEventType, repeat: Boolean, subject: Any? = null): Boolean = when (type) {
        KeyEventType.KeyDown -> {
            if (!repeat) {
                held = key
                pressedOn = subject
                spent = false
            } else if (subject != pressedOn) {
                spent = true
            }
            held == key
        }
        KeyEventType.KeyUp -> (held == key).also { if (it) held = null }
        else -> false
    }

    /** The bar has come to an end of its range: a new press is needed to move it again. */
    fun spend() {
        spent = true
    }

    fun release() {
        held = null
    }
}

/**
 * Keyboard focus and arrow keys for a bar that handles its own touches: up and down for a [vertical] one, left and
 * right for one that lies, always towards the right for more. That is right for every bar here, because they show
 * time or frequency and are not mirrored ([TimeDirection]). The other two arrows leave the bar, so a D-pad, which has
 * no Tab, is never caught on it.
 *
 * [subject] is what the bar shows, where that changes by itself: an arrow held over a change moves nothing more.
 */
@Composable
internal fun Modifier.movedByArrows(
    vertical: Boolean,
    enabled: Boolean,
    range: ClosedFloatingPointRange<Float>,
    value: () -> Float,
    onValue: (Float) -> Unit,
    subject: Any? = null,
): Modifier {
    if (!enabled) return this
    val currentRange by rememberUpdatedState(range)
    val currentValue by rememberUpdatedState(value)
    val currentOnValue by rememberUpdatedState(onValue)
    val currentSubject by rememberUpdatedState(subject)
    val focusManager = LocalFocusManager.current
    val arrow = remember { HeldArrow() }
    val interactionSource = remember { MutableInteractionSource() }
    return onKeyEvent { event ->
        // With Alt, Ctrl or Meta an arrow is a shortcut of the system: Alt and Left is Back.
        if (event.isAltPressed || event.isCtrlPressed || event.isMetaPressed) return@onKeyEvent false
        val step = arrowStep(event.key, vertical)
        when {
            step != 0 -> {
                val taken = arrow.takes(event.key, event.type, event.isRepeat, currentSubject)
                if (taken && arrow.moves && event.type == KeyEventType.KeyDown) {
                    val from = currentValue()
                    val to = steppedValue(from, currentRange, step)
                    if (to != from) currentOnValue(to)
                    if (to == (if (step > 0) currentRange.endInclusive else currentRange.start)) arrow.spend()
                }
                taken
            }
            vertical && event.type == KeyEventType.KeyDown -> focusManager.moveSideways(event.key)
            else -> false
        }
    }
        .indication(interactionSource, ripple())
        .keyboardFocusable(interactionSource) { if (!it) arrow.release() }
}

/**
 * From one upright bar to its neighbour, and past the last one to whatever comes next. Up and down belong to the
 * bars, so without that a D-pad could leave the row only by the way it came.
 */
private fun FocusManager.moveSideways(key: Key): Boolean = when (key) {
    Key.DirectionLeft -> moveFocus(FocusDirection.Left) || moveFocus(FocusDirection.Previous)
    Key.DirectionRight -> moveFocus(FocusDirection.Right) || moveFocus(FocusDirection.Next)
    else -> false
}

/**
 * Focusable the way `clickable` is, that is, not in touch mode. Plain `focusable` takes focus there too, and a control
 * nobody chose would light up whenever the window looks for something to focus.
 */
@Composable
private fun Modifier.keyboardFocusable(
    interactionSource: MutableInteractionSource,
    onFocus: (Boolean) -> Unit,
): Modifier {
    val input = LocalInputModeManager.current
    return onFocusChanged { onFocus(it.isFocused) }
        .focusProperties { canFocus = input.inputMode != InputMode.Touch }
        .focusable(interactionSource = interactionSource)
}

/** What Compose uses for a screen reader's "increase" on a range without steps of its own. */
private const val BAR_STEPS = 20
