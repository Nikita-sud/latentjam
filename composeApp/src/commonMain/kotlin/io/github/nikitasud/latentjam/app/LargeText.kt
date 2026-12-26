/*
 * Copyright (c) 2026 LatentJam Project
 * SPDX-License-Identifier: Apache-2.0
 */
package io.github.nikitasud.latentjam.app

import androidx.compose.runtime.Composable
import androidx.compose.runtime.ReadOnlyComposable
import androidx.compose.ui.platform.LocalDensity
import androidx.compose.ui.platform.LocalWindowInfo

/**
 * Whether a note at the end of a row goes under the name instead: a row measures the note first, and on a narrow
 * window or with large text nothing was left for the name beside it.
 */
@Composable
@ReadOnlyComposable
internal fun notesGoUnderNames(): Boolean {
    val density = LocalDensity.current
    return notesGoUnderNames(LocalWindowInfo.current.containerSize.width / density.density, density.fontScale)
}

/** Beside the name on a 360 dp phone at the default text size, below it on a 320 dp one or from about 106 %. */
internal fun notesGoUnderNames(windowWidthDp: Float, fontScale: Float): Boolean = windowWidthDp / fontScale < 340f
