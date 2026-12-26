/*
 * Copyright (c) 2026 LatentJam Project
 * SPDX-License-Identifier: Apache-2.0
 */
package io.github.nikitasud.latentjam.playback

import android.content.Context
import android.content.Intent
import android.net.Uri
import android.view.KeyEvent
import androidx.test.platform.app.InstrumentationRegistry
import org.junit.Test
import org.junit.Assert.assertFalse
import org.junit.Assert.assertTrue

class PlaybackMediaButtonReceiverTest {
    private val context: Context = InstrumentationRegistry.getInstrumentation().targetContext
    private fun button() = Intent(Intent.ACTION_MEDIA_BUTTON)

    @Test
    fun aPressIsReadable() {
        val press = button().putExtra(Intent.EXTRA_KEY_EVENT, KeyEvent(KeyEvent.ACTION_DOWN, KeyEvent.KEYCODE_MEDIA_PLAY))
        assertTrue(carriesReadableKey(press))
    }

    @Test
    fun whatIsNoKeyIsIgnoredInsteadOfEndingTheApp() {
        val others = listOf(
            button(),
            button().putExtra(Intent.EXTRA_KEY_EVENT, Uri.EMPTY),
            button().putExtra(Intent.EXTRA_KEY_EVENT, "play"),
        )
        for (sent in others) {
            assertFalse(carriesReadableKey(sent))
            PlaybackMediaButtonReceiver().onReceive(context, sent)
        }
    }
}
