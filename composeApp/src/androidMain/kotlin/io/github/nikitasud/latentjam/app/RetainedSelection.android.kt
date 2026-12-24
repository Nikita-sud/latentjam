/*
 * Copyright (c) 2026 LatentJam Project
 * SPDX-License-Identifier: Apache-2.0
 */
package io.github.nikitasud.latentjam.app

import androidx.activity.compose.LocalActivity
import androidx.compose.runtime.Composable
import androidx.compose.runtime.remember

/** Android destroys an Activity to recreate it, or while its task waits in Recents; only a finishing one is over. */
@Composable
internal actual fun rememberWindowGoneForGood(): () -> Boolean {
    val activity = LocalActivity.current
    return remember(activity) { { activity?.isFinishing == true } }
}
