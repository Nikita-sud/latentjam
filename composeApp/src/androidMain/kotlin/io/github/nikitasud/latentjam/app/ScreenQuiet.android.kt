/*
 * Copyright (c) 2026 LatentJam Project
 * SPDX-License-Identifier: Apache-2.0
 */
package io.github.nikitasud.latentjam.app

import android.app.ActivityManager
import androidx.compose.runtime.Composable
import androidx.compose.runtime.remember
import androidx.compose.ui.platform.LocalContext

@Composable
internal actual fun rememberPreparesAhead(): Boolean {
    val context = LocalContext.current
    return remember { context.getSystemService(ActivityManager::class.java)?.isLowRamDevice != true }
}
