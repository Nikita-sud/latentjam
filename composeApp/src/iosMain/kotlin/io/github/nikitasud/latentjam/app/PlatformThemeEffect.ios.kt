/*
 * Copyright (c) 2026 LatentJam Project
 * SPDX-License-Identifier: Apache-2.0
 */
package io.github.nikitasud.latentjam.app

import androidx.compose.runtime.Composable
import androidx.compose.runtime.SideEffect
import kotlinx.cinterop.ExperimentalForeignApi
import platform.UIKit.UIApplication
import platform.UIKit.UIUserInterfaceStyle

/**
 * The look to give the window. "As the system" is left unspecified: a window given a look of its own reports that
 * look to everything inside it, Compose's own question about the system included, so the app kept the look it
 * started with whatever the phone did.
 */
internal fun windowInterfaceStyle(darkTheme: Boolean, followsSystem: Boolean): UIUserInterfaceStyle = when {
    followsSystem -> UIUserInterfaceStyle.UIUserInterfaceStyleUnspecified
    darkTheme -> UIUserInterfaceStyle.UIUserInterfaceStyleDark
    else -> UIUserInterfaceStyle.UIUserInterfaceStyleLight
}

@OptIn(ExperimentalForeignApi::class)
@Composable
internal actual fun PlatformThemeEffect(darkTheme: Boolean, followsSystem: Boolean) {
    SideEffect {
        UIApplication.sharedApplication.keyWindow?.apply {
            overrideUserInterfaceStyle = windowInterfaceStyle(darkTheme, followsSystem)
            rootViewController?.setNeedsStatusBarAppearanceUpdate()
        }
    }
}

internal actual fun fullscreenDialogProperties(): androidx.compose.ui.window.DialogProperties =
    androidx.compose.ui.window.DialogProperties(usePlatformDefaultWidth = false)
