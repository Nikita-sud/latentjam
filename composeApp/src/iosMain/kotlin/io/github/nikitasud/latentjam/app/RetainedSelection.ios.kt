/*
 * Copyright (c) 2026 LatentJam Project
 * SPDX-License-Identifier: Apache-2.0
 */
package io.github.nikitasud.latentjam.app

import androidx.compose.runtime.Composable

/** iOS does not say whether a view that left its window returns, so a selection is kept as for one that may. */
@Composable
internal actual fun rememberWindowGoneForGood(): () -> Boolean = NEVER_KNOWN

private val NEVER_KNOWN: () -> Boolean = { false }
