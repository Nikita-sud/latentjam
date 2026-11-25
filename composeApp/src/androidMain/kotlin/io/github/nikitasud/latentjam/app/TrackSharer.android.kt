/*
 * Copyright (c) 2026 LatentJam Project
 * SPDX-License-Identifier: Apache-2.0
 */
package io.github.nikitasud.latentjam.app

import android.content.ClipData
import android.content.Intent
import android.net.Uri
import android.widget.Toast
import androidx.compose.runtime.Composable
import androidx.compose.runtime.remember
import androidx.compose.ui.platform.LocalContext
import io.github.nikitasud.latentjam.app.generated.resources.Res
import io.github.nikitasud.latentjam.app.generated.resources.share_too_many
import io.github.nikitasud.latentjam.smart.TrackDescriptor
import org.jetbrains.compose.resources.stringResource

@Composable
internal actual fun rememberTrackSharer(): (List<TrackDescriptor>) -> Unit {
    val context = LocalContext.current
    val tooMany = stringResource(Res.string.share_too_many)
    return remember(context, tooMany) {
        { tracks ->
            val uris = tracks.mapNotNull { it.audioUri?.let(Uri::parse) }.distinct()
            if (uris.isNotEmpty()) {
                val send = Intent(
                    if (uris.size == 1) Intent.ACTION_SEND else Intent.ACTION_SEND_MULTIPLE,
                ).apply {
                    type = "audio/*"
                    addFlags(Intent.FLAG_GRANT_READ_URI_PERMISSION)
                    if (uris.size == 1) {
                        putExtra(Intent.EXTRA_STREAM, uris.single())
                    } else {
                        putParcelableArrayListExtra(Intent.EXTRA_STREAM, ArrayList(uris))
                    }
                    clipData = ClipData.newUri(context.contentResolver, "audio", uris.first())
                        .also { clip ->
                            uris.drop(1).forEach { clip.addItem(ClipData.Item(it)) }
                        }
                }
                // The whole selection travels in one binder transaction of about a megabyte. A few thousand
                // tracks do not fit, and startActivity then throws: the share does not happen, but the app stays.
                try {
                    context.startActivity(
                        Intent.createChooser(send, null).addFlags(Intent.FLAG_ACTIVITY_NEW_TASK),
                    )
                } catch (failure: RuntimeException) {
                    println("Share: could not hand ${uris.size} tracks to the system: $failure")
                    // Only the refusal for size is "too many": another failure to start the share is not.
                    val tooLarge = generateSequence<Throwable>(failure) { it.cause }
                        .any { it is android.os.TransactionTooLargeException }
                    if (tooLarge) Toast.makeText(context, tooMany, Toast.LENGTH_LONG).show()
                }
            }
        }
    }
}
