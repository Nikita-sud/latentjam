/*
 * Copyright (c) 2026 LatentJam Project
 * SPDX-License-Identifier: Apache-2.0
 */
package io.github.nikitasud.latentjam.app

import io.github.nikitasud.latentjam.playback.EqualizerOutputKind
import io.github.nikitasud.latentjam.playback.EqualizerState
import kotlin.test.Test
import kotlin.test.assertEquals

class SoundPageNumbersTest {
    @Test
    fun theSoundPageWritesItsNumbersAsTheLanguageDoes() {
        // A band's gain, in hundredths of a decibel: a comma where the language has one, and a minus sign, as the
        // curve's own scale beside it has ("−12"), not a hyphen.
        assertEquals("+1,5", formatEqualizerDb(150f, ','))
        assertEquals("−3", formatEqualizerDb(-300f, ','))
        assertEquals("−0.5", formatEqualizerDb(-50f, '.'))
        assertEquals("−18,5", formatEqualizerDb(-1850f, ','))
        assertEquals("−30", formatEqualizerDb(-3000f, '.'))
        assertEquals("+6", formatEqualizerDb(600f, '.'))
        assertEquals("0", formatEqualizerDb(0f, ','))
        assertEquals("−18", bidiSignedNumber("−18", rtl = false))
        assertEquals("\u2066−18\u2069", bidiSignedNumber("−18", rtl = true))
        assertEquals("\u2066+0.5\u2069", bidiSignedNumber("+0.5", rtl = true))
        assertEquals("0", bidiSignedNumber("0", rtl = true))
        assertEquals("2,3", formatReductionDb(2.34f, ','))
        assertEquals("2.3", formatReductionDb(2.34f, '.'))
        assertEquals("44,1", kilohertzLabel(44_100f, ','))
        assertEquals("48", kilohertzLabel(48_000f, ','))
        assertEquals("44.1", kilohertzLabel(44_100f, '.'))
    }

    @Test
    fun outputRouteReconciliationPrefersEqualizerRouteEvenWhenSystemQueryIsNullOrGeneric() {
        val eqUsb = EqualizerState(outputRouteKind = EqualizerOutputKind.USB, outputRouteName = "CX31993")
        assertEquals(
            AudioOutputRoute(AudioOutputKind.USB, "CX31993"),
            reconcileOutputRoute(systemRoute = null, equalizerState = eqUsb),
        )
        assertEquals(
            AudioOutputRoute(AudioOutputKind.USB, "CX31993"),
            reconcileOutputRoute(systemRoute = AudioOutputRoute(AudioOutputKind.OTHER, "Headphones"), equalizerState = eqUsb),
        )
        // Unnamed OTHER falls back to the platform's localized name when present.
        val eqUnnamedOther = EqualizerState(outputRouteKind = EqualizerOutputKind.OTHER, outputRouteName = null)
        assertEquals(
            AudioOutputRoute(AudioOutputKind.OTHER, "HDMI"),
            reconcileOutputRoute(systemRoute = AudioOutputRoute(AudioOutputKind.OTHER, "HDMI"), equalizerState = eqUnnamedOther),
        )
    }
}
