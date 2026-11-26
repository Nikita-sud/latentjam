/*
 * Copyright (c) 2026 LatentJam Project
 * SPDX-License-Identifier: Apache-2.0
 */
package io.github.nikitasud.latentjam.app

import android.content.ContentResolver
import android.net.Uri
import androidx.activity.compose.rememberLauncherForActivityResult
import androidx.activity.result.contract.ActivityResultContracts
import androidx.compose.runtime.Composable
import androidx.compose.runtime.getValue
import androidx.compose.runtime.remember
import androidx.compose.runtime.rememberUpdatedState
import androidx.compose.ui.platform.LocalContext
import java.io.InputStream

@Composable
internal actual fun rememberListenBrainzExportPicker(
    onResult: (LocalBackupFileResult<PickedExport>) -> Unit,
): () -> Unit {
    val resolver = LocalContext.current.applicationContext.contentResolver
    val current by rememberUpdatedState(onResult)
    // One picker at a time: a double tap opened two, and the second import ran over the first.
    val open = remember { booleanArrayOf(false) }
    val launcher = rememberLauncherForActivityResult(ActivityResultContracts.OpenDocument()) { uri ->
        open[0] = false
        current(
            if (uri == null) {
                LocalBackupFileResult.Cancelled
            } else {
                LocalBackupFileResult.Success(PickedExport(opener = { openExport(resolver, uri) }))
            },
        )
    }
    return remember(launcher) {
        {
            if (!open[0]) try {
                open[0] = true
                launcher.launch(LISTENBRAINZ_EXPORT_MIME_TYPES)
            } catch (failure: Exception) {
                open[0] = false
                current(LocalBackupFileResult.Failure(failure.message ?: "Could not open document picker"))
            }
        }
    }
}

private fun openExport(resolver: ContentResolver, uri: Uri): ExportByteSource {
    val stream: InputStream = resolver.openInputStream(uri) ?: error("The selected document cannot be opened")
    return object : ExportByteSource {
        override fun read(buffer: ByteArray, offset: Int, length: Int): Int = stream.read(buffer, offset, length)
        override fun close() = stream.close()
    }
}
