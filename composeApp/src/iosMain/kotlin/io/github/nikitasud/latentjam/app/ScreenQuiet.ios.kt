/*
 * Copyright (c) 2026 LatentJam Project
 * SPDX-License-Identifier: Apache-2.0
 */
package io.github.nikitasud.latentjam.app

import androidx.compose.runtime.Composable
import androidx.compose.runtime.remember
import platform.Foundation.NSProcessInfo

/** An iPhone sold with 3 GB reports a little less than that; those with 2 GB are left out. */
private const val ENOUGH_MEMORY_BYTES = 2_500_000_000uL

@Composable
internal actual fun rememberPreparesAhead(): Boolean =
    remember { NSProcessInfo.processInfo.physicalMemory >= ENOUGH_MEMORY_BYTES }
