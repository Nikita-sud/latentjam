/*
 * Copyright (c) 2026 LatentJam Project
 * SPDX-License-Identifier: Apache-2.0
 */
package io.github.nikitasud.latentjam.playback

import android.content.Context
import android.content.Intent
import android.view.KeyEvent
import androidx.annotation.OptIn
import androidx.media3.common.util.UnstableApi
import androidx.media3.session.MediaButtonReceiver

/**
 * Media3's receiver behind a check of what was sent. Any app may send to it, and Media3 reads the extras with no
 * handler of its own: a key that is no [KeyEvent], or a value of a class this app does not have, ended the process and
 * the music with it. Such a broadcast is no press of a button, and is ignored.
 */
@OptIn(UnstableApi::class)
public class PlaybackMediaButtonReceiver : MediaButtonReceiver() {
    override fun onReceive(context: Context, intent: Intent?) {
        if (intent != null && carriesReadableKey(intent)) super.onReceive(context, intent)
    }
}

/** Every value is read, not the key alone: Media3 hands the intent on to the service with all of them. */
@Suppress("DEPRECATION")
internal fun carriesReadableKey(intent: Intent): Boolean = try {
    val extras = intent.extras
    extras?.keySet()?.forEach { extras.get(it) }
    extras?.get(Intent.EXTRA_KEY_EVENT) as KeyEvent? != null
} catch (_: Throwable) {
    // An Error too: a parcel made to nest without end runs the stack out while it is read.
    false
}
