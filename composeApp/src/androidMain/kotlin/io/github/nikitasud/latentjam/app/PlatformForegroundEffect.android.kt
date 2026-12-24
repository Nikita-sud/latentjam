/*
 * Copyright (c) 2026 LatentJam Project
 * SPDX-License-Identifier: Apache-2.0
 */
package io.github.nikitasud.latentjam.app

import androidx.compose.runtime.Composable
import androidx.compose.runtime.DisposableEffect
import androidx.compose.runtime.getValue
import androidx.compose.runtime.remember
import androidx.compose.runtime.rememberUpdatedState
import androidx.lifecycle.Lifecycle
import androidx.lifecycle.LifecycleEventObserver
import androidx.lifecycle.LifecycleOwner
import androidx.lifecycle.compose.LocalLifecycleOwner

@Composable
actual fun PlatformForegroundEffect(onLeave: () -> Unit, onReturn: () -> Unit) {
    val lifecycleOwner = LocalLifecycleOwner.current
    // The latest lambdas without re-registering the observer on every recomposition.
    val currentOnReturn by rememberUpdatedState(onReturn)
    val currentOnLeave by rememberUpdatedState(onLeave)
    val gate = remember { ForegroundReturns() }
    DisposableEffect(lifecycleOwner) {
        val observer = foregroundObserver(gate, onLeave = { currentOnLeave() }, onReturn = { currentOnReturn() })
        lifecycleOwner.lifecycle.addObserver(observer)
        onDispose {
            lifecycleOwner.lifecycle.removeObserver(observer)
            startedWindows -= gate
        }
    }
}

/**
 * The windows of the app that are on screen now, by the effect that watches each. There can be several: a file
 * manager that opens a playlist here starts a second MainActivity in its own task (`singleTop` reuses one only at the
 * top of the same task). Main thread only.
 */
private val startedWindows = HashMap<ForegroundReturns, LifecycleOwner>()

/**
 * What [PlatformForegroundEffect] makes of the lifecycle of the window it is in. The app has left only when its last
 * window has: Android stops the window that goes away after the one that comes up was started and resumed, so the
 * stop of the one, taken for the app's, came last and left an app on screen marked as gone.
 */
internal fun foregroundObserver(
    gate: ForegroundReturns,
    onLeave: () -> Unit,
    onReturn: () -> Unit,
) = LifecycleEventObserver { window, event ->
    if (event == Lifecycle.Event.ON_START) startedWindows[gate] = window
    // ON_RESUME also fires on first launch; the gate keeps this returns-only.
    if (event == Lifecycle.Event.ON_RESUME && gate.onActivated()) onReturn()
    // ON_STOP cannot precede the first ON_RESUME, so it needs no gate.
    if (event == Lifecycle.Event.ON_STOP) {
        startedWindows -= gate
        if (startedWindows.values.all { it === window }) onLeave()
    }
}
