/*
 * Copyright (c) 2026 LatentJam Project
 * SPDX-License-Identifier: Apache-2.0
 */
package io.github.nikitasud.latentjam.app

import androidx.compose.runtime.Composable

/** "Import music" takes videos on iOS ([rememberAudioImporter]); there is no second row. */
internal actual val videoAudioImportAvailable: Boolean = false

@Composable
internal actual fun rememberVideoAudioImporter(): VideoAudioImporter =
    VideoAudioImporter(busy = false, pick = {}, cancel = {})

@Composable
internal actual fun VideoAudioImportOutcomes(onOutcome: (VideoAudioImportOutcome) -> Unit) {
}
