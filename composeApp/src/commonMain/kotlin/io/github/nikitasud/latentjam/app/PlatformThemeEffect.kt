/*
 * Copyright (c) 2026 LatentJam Project
 * SPDX-License-Identifier: Apache-2.0
 */
package io.github.nikitasud.latentjam.app

import androidx.compose.runtime.Composable

/**
 * Keeps platform-owned chrome in sync with the palette selected inside Compose. [followsSystem] says that
 * [darkTheme] is the system's own look and not the listener's choice.
 */
@Composable
internal expect fun PlatformThemeEffect(darkTheme: Boolean, followsSystem: Boolean = false)

/** Full-window overlays paint behind system bars and apply their own safe content insets. */
internal expect fun fullscreenDialogProperties(): androidx.compose.ui.window.DialogProperties
