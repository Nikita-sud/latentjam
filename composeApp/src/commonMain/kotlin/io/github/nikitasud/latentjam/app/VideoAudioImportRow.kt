/*
 * Copyright (c) 2026 LatentJam Project
 * SPDX-License-Identifier: Apache-2.0
 */
package io.github.nikitasud.latentjam.app

import androidx.compose.material3.SnackbarHostState
import androidx.compose.runtime.Composable
import androidx.compose.runtime.getValue
import androidx.compose.runtime.rememberCoroutineScope
import androidx.compose.runtime.rememberUpdatedState
import io.github.nikitasud.latentjam.app.generated.resources.Res
import io.github.nikitasud.latentjam.app.generated.resources.video_audio_import
import io.github.nikitasud.latentjam.app.generated.resources.video_audio_import_body
import io.github.nikitasud.latentjam.app.generated.resources.video_audio_import_done
import io.github.nikitasud.latentjam.app.generated.resources.video_audio_import_failed
import io.github.nikitasud.latentjam.app.generated.resources.video_audio_import_no_audio
import io.github.nikitasud.latentjam.app.generated.resources.video_audio_import_unsupported
import io.github.nikitasud.latentjam.app.generated.resources.video_audio_import_working
import kotlinx.coroutines.launch
import org.jetbrains.compose.resources.StringResource
import org.jetbrains.compose.resources.getString
import org.jetbrains.compose.resources.stringResource

/** What the listener is told when an import of a video's sound ends. */
internal fun videoAudioImportMessage(outcome: VideoAudioImportOutcome): StringResource = when (outcome) {
    VideoAudioImportOutcome.IMPORTED -> Res.string.video_audio_import_done
    VideoAudioImportOutcome.NO_AUDIO -> Res.string.video_audio_import_no_audio
    VideoAudioImportOutcome.UNSUPPORTED_AUDIO -> Res.string.video_audio_import_unsupported
    VideoAudioImportOutcome.FAILED -> Res.string.video_audio_import_failed
}

/**
 * "Import audio from a video" in Settings → Library, on the platforms that have it.
 *
 * A tap opens the system's picker for one video. While its sound is being copied the row says so, and a tap then
 * cancels the copy. [onImported] is told when a new track is in the library's folder, so the library is read again.
 */
@Composable
internal fun VideoAudioImportRow(
    enabled: Boolean,
    snackbarHostState: SnackbarHostState,
    onImported: () -> Unit,
) {
    if (!videoAudioImportAvailable) return
    val scope = rememberCoroutineScope()
    val currentOnImported by rememberUpdatedState(onImported)
    val importer = rememberVideoAudioImporter { outcome ->
        if (outcome == VideoAudioImportOutcome.IMPORTED) currentOnImported()
        scope.launch { snackbarHostState.showSnackbar(getString(videoAudioImportMessage(outcome))) }
    }
    SettingsActionRow(
        title = stringResource(Res.string.video_audio_import),
        subtitle = stringResource(
            if (importer.busy) Res.string.video_audio_import_working else Res.string.video_audio_import_body,
        ),
        // A copy that is running can always be cancelled, whatever the library is doing.
        enabled = enabled || importer.busy,
        onClick = { if (importer.busy) importer.cancel() else importer.pick() },
    )
}
