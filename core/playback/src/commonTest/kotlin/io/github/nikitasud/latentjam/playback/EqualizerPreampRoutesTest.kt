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
    fun encodeAndDecodeRoundTripUnicodeKeysClampBoundsAndKeepZeroEntries() {
        var routes = mapOf<String, Int>()
        routes = EqualizerPreampRoutes.updated(routes, "usb:ddhifi | cx31993\nhi-res", -1850)
        routes = EqualizerPreampRoutes.updated(routes, "bluetooth:наушники", -99999)
        routes = EqualizerPreampRoutes.updated(routes, "wired", 99999)
        routes = EqualizerPreampRoutes.updated(routes, "speaker", 0)

        val decoded = EqualizerPreampRoutes.decode(EqualizerPreampRoutes.encode(routes))
        assertEquals(-1850, decoded["usb:ddhifi | cx31993\nhi-res"])
        assertEquals(SoftwareEqualizerSettings.MIN_PREAMP_MILLIBELS, decoded["bluetooth:наушники"])
        assertEquals(0, decoded["wired"], "a boost is never stored: the level tops out at 0 dB")
        assertEquals(0, decoded["speaker"], "a route set to 0 dB stays known")
        assertEquals(listOf("usb:ddhifi | cx31993\nhi-res", "bluetooth:наушники", "wired", "speaker"), decoded.keys.toList())
    }

    @Test
    fun longNamesAreCutOnCodePointsAndSurviveARestart() {
        val name = "🎧".repeat(40) + "耳机".repeat(60)
        val key = EqualizerPreampRoutes.keyFor(EqualizerOutputKind.BLUETOOTH, name)
        assertEquals(
            EqualizerPreampRoutes.MAX_NAME_CODE_POINTS,
            key.removePrefix("bluetooth:").let { it.length - it.count { c -> c.isLowSurrogate() } },
        )
        assertFalse(key.last().isHighSurrogate(), "never half an emoji")
        val stored = EqualizerPreampRoutes.updated(emptyMap(), key, -1200)
        assertEquals(-1200, EqualizerPreampRoutes.decode(EqualizerPreampRoutes.encode(stored))[key])
    }

    @Test
    fun noOutputOrTheSameOutputKeepsTheLevelInUse() {
        assertEquals(null, EqualizerPreampRoutes.switchTo("usb:cx31993", null, null), "no output is no device")
        assertEquals(null, EqualizerPreampRoutes.switchTo("usb:cx31993", EqualizerOutputKind.USB, " CX31993 "))
        assertEquals("speaker", EqualizerPreampRoutes.switchTo("usb:cx31993", EqualizerOutputKind.SPEAKER, null))
        assertEquals("other", EqualizerPreampRoutes.switchTo("speaker", EqualizerOutputKind.OTHER, null), "an unnamed dock is not 'unknown'")
    }

    @Test
    fun aNewDongleStartsAtTheLowestDongleLevelButNeverLouder() {
        var routes: Map<String, Int> = EqualizerPreampRoutes.updated(emptyMap(), "usb:cx31993", -1800)
        routes = EqualizerPreampRoutes.updated(routes, "bluetooth:buds", -600)
        assertEquals(-1800 to true, EqualizerPreampRoutes.resolve(routes, EqualizerOutputKind.USB, "usb:other dac"))
        assertEquals(-1800 to false, EqualizerPreampRoutes.resolve(routes, EqualizerOutputKind.USB, "usb:cx31993"))
        assertEquals(-1800 to true, EqualizerPreampRoutes.resolve(routes, EqualizerOutputKind.WIRED, "wired"), "the same IEMs on the phone's jack")
        assertEquals(0 to false, EqualizerPreampRoutes.resolve(routes, EqualizerOutputKind.BLUETOOTH, "bluetooth:car"))
        routes = EqualizerPreampRoutes.updated(routes, "usb:big amp", 0)
        assertEquals(-1800 to true, EqualizerPreampRoutes.resolve(routes, EqualizerOutputKind.USB, "usb:third"), "an amp used in between does not make it loud")
        val onlyLoud = EqualizerPreampRoutes.updated(emptyMap(), "usb:big amp", 0)
        assertEquals(0 to false, EqualizerPreampRoutes.resolve(onlyLoud, EqualizerOutputKind.USB, "usb:third"))
    }

    @Test
    fun theTableRecordsUseAndInheritanceAndWritesOnlyChanges() {
        var stored: String? = null
        var writes = 0
        val table = PreampRouteTable(load = { stored }, save = { stored = it; writes++ })
        assertEquals(0, table.enter(EqualizerOutputKind.USB, "usb:a"))
        assertEquals(0, writes, "a device met at 0 dB is not written")
        assertEquals(-1800, table.set("usb:a", -1800))
        assertEquals(-1800, table.set("usb:a", -1800))
        assertEquals(1, writes, "an unchanged level is not written again")
        assertEquals(0, table.enter(EqualizerOutputKind.SPEAKER, "speaker"))
        assertEquals(-1800, table.enter(EqualizerOutputKind.USB, "usb:b"), "a second dongle starts as quiet")
        assertEquals(-1800, PreampRouteTable(load = { stored }, save = {}).snapshot["usb:b"], "and keeps it after a restart")
        table.set("speaker", 0)
        assertEquals(-1800, table.enter(EqualizerOutputKind.USB, "usb:a"))
        assertEquals("usb:a", table.snapshot.keys.last(), "use moves a route to the end")
    }

    @Test
    fun aPrePlayDefaultAttenuationMovesOnceToTheFirstNonSpeakerOutput() {
        var stored: String? = null
        val table = PreampRouteTable(load = { stored }, save = { stored = it })
        // Listener sets -24 dB in Settings -> Sound before the OS audio session has named any route ("default").
        assertEquals(-2400, table.set(EqualizerPreampRoutes.DEFAULT_KEY, -2400))
        // Speaker never inherits the headphone attenuation; "default" stays armed for the real external route.
        assertEquals(0, table.enter(EqualizerOutputKind.SPEAKER, "speaker"))
        assertEquals(-2400, table.snapshot[EqualizerPreampRoutes.DEFAULT_KEY])
        // Pressing Play on Bluetooth or USB migrates the -24 dB once instead of snapping to 0 dB.
        assertEquals(-2400, table.enter(EqualizerOutputKind.BLUETOOTH, "bluetooth:airpods"))
        assertFalse(table.snapshot.containsKey(EqualizerPreampRoutes.DEFAULT_KEY), "migrated once, then cleared")
        assertEquals(0, table.enter(EqualizerOutputKind.BLUETOOTH, "bluetooth:kitchen speaker"), "later Bluetooth devices start at 0 dB")
    }

    @Test
    fun evictionDropsTheLeastRecentlyUsedRouteAndRejectsCorruptLines() {
        var routes: Map<String, Int> = emptyMap()
        val cap = EqualizerPreampRoutes.MAX_STORED_ROUTES
        for (i in 0 until cap + 8) routes = EqualizerPreampRoutes.updated(routes, "usb:dongle-$i", -500 - i)
        routes = EqualizerPreampRoutes.touched(routes, "usb:dongle-8")
        routes = EqualizerPreampRoutes.updated(routes, "usb:newest", -1200)
        assertEquals(EqualizerPreampRoutes.MAX_STORED_ROUTES, routes.size)
        assertFalse(routes.containsKey("usb:dongle-9"))
        assertEquals(-508, routes["usb:dongle-8"], "used, so kept")
        assertEquals(-1200, routes["usb:newest"])

        val malformed = "garbage\nv1|zz|-500\nv1|757362|-1200\nv1|7769726564|0\n"
        val parsed = EqualizerPreampRoutes.decode(malformed)
        assertTrue(parsed.size == 2 && parsed["usb"] == -1200 && parsed["wired"] == 0)
    }
}
