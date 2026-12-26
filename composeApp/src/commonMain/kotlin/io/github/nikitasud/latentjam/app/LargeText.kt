/*
 * Copyright (c) 2026 LatentJam Project
 * SPDX-License-Identifier: Apache-2.0
 */
package io.github.nikitasud.latentjam.app

import androidx.compose.runtime.Composable
import androidx.compose.runtime.ReadOnlyComposable
import androidx.compose.ui.platform.LocalDensity

/**
 * Whether text is set large enough that a note at the end of a row goes under the name instead: a row measures the
 * note first, and beside it nothing was left for the name.
 */
@Composable
@ReadOnlyComposable
internal fun notesGoUnderNames(): Boolean = LocalDensity.current.fontScale >= 1.15f
