/*
 * Copyright (c) 2026 LatentJam Project
 * SPDX-License-Identifier: Apache-2.0
 */
package io.github.nikitasud.latentjam.app

import androidx.compose.ui.input.key.KeyEvent

internal actual val KeyEvent.isRepeat: Boolean
    get() = nativeKeyEvent.repeatCount > 0
