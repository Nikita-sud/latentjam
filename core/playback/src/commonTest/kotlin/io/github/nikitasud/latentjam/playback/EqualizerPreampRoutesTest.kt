/*
 * Copyright (c) 2026 LatentJam Project
 * SPDX-License-Identifier: Apache-2.0
 */
package io.github.nikitasud.latentjam.playback

import kotlin.test.Test
import kotlin.test.assertEquals
import kotlin.test.assertFalse
import kotlin.test.assertTrue

internal class EqualizerPreampRoutesTest {
    @Test
    fun routeKeysSeparateUnnamedUsbWiredBluetoothAndNamedDevices() {
        assertEquals("default", EqualizerPreampRoutes.keyFor(null, null))
        assertEquals("speaker", EqualizerPreampRoutes.keyFor(EqualizerOutputKind.SPEAKER, "Poco X3 Pro"))
        assertEquals("wired", EqualizerPreampRoutes.keyFor(EqualizerOutputKind.WIRED, null))
        assertEquals("usb", EqualizerPreampRoutes.keyFor(EqualizerOutputKind.USB, "   "))
        assertEquals("bluetooth", EqualizerPreampRoutes.keyFor(EqualizerOutputKind.BLUETOOTH, null))
        assertEquals(
            "usb:headphone zone x ddhifi cx31993",
            EqualizerPreampRoutes.keyFor(EqualizerOutputKind.USB, "  Headphone Zone x   ddHiFi CX31993 "),
        )
        assertEquals(
            "bluetooth:wh-1000xm5",
            EqualizerPreampRoutes.keyFor(EqualizerOutputKind.BLUETOOTH, "WH-1000XM5"),
        )
    }

    @Test
    fun encodeAndDecodeRoundTripUnicodeKeysClampBoundsAndDropZeroEntries() {
        var routes = mapOf<String, Int>()
        routes = EqualizerPreampRoutes.updated(routes, "usb:ddhifi | cx31993\nhi-res", -1850)
        routes = EqualizerPreampRoutes.updated(routes, "bluetooth:наушники", -99999)
        routes = EqualizerPreampRoutes.updated(routes, "wired", 99999)
        routes = EqualizerPreampRoutes.updated(routes, "speaker", 0)

        val decoded = EqualizerPreampRoutes.decode(EqualizerPreampRoutes.encode(routes))
        assertEquals(-1850, decoded["usb:ddhifi | cx31993\nhi-res"])
        assertEquals(SoftwareEqualizerSettings.MIN_PREAMP_MILLIBELS, decoded["bluetooth:наушники"])
        assertEquals(SoftwareEqualizerSettings.MAX_PREAMP_MILLIBELS, decoded["wired"])
        assertFalse(decoded.containsKey("speaker"))

        // Returning an output to 0 dB removes its stored override.
        val cleared = EqualizerPreampRoutes.updated(decoded, "usb:ddhifi | cx31993\nhi-res", 0)
        assertFalse(cleared.containsKey("usb:ddhifi | cx31993\nhi-res"))
    }

    @Test
    fun lruEvictsOldestRouteBeyondCapAndRejectsCorruptLines() {
        var routes = mapOf<String, Int>()
        for (i in 0 until 40) {
            routes = EqualizerPreampRoutes.updated(routes, "usb:dongle-$i", -500 - i)
        }
        // Touch dongle-8 so it moves to MRU and survives another insertion.
        routes = EqualizerPreampRoutes.updated(routes, "usb:dongle-8", -1800)
        routes = EqualizerPreampRoutes.updated(routes, "usb:dongle-40", -1200)
        assertEquals(EqualizerPreampRoutes.MAX_STORED_ROUTES, routes.size)
        assertFalse(routes.containsKey("usb:dongle-9"))
        assertEquals(-1800, routes["usb:dongle-8"])
        assertEquals(-1200, routes["usb:dongle-40"])

        val malformed = "garbage\nv1|zz|-500\nv1|757362|-1200\nv1|7769726564|0\n"
        val parsed = EqualizerPreampRoutes.decode(malformed)
        assertTrue(parsed.size == 1 && parsed["usb"] == -1200)
    }
}
