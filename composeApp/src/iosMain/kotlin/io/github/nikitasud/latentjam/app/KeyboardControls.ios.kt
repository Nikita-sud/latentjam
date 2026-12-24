/*
 * Copyright (c) 2026 LatentJam Project
 * SPDX-License-Identifier: Apache-2.0
 */
package io.github.nikitasud.latentjam.app

import androidx.compose.ui.input.key.KeyEvent

/** UIKit reports a held key as one press that begins and ends, and marks nothing as a repeat. */
internal actual val KeyEvent.isRepeat: Boolean
    get() = false
