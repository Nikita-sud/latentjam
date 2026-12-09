/*
 * Copyright (c) 2026 LatentJam Project
 * SPDX-License-Identifier: Apache-2.0
 */
package io.github.nikitasud.latentjam.playback

import android.media.AudioDeviceInfo
import io.github.nikitasud.latentjam.playback.AndroidEqualizerController.Companion.OutputDevice
import io.github.nikitasud.latentjam.playback.AndroidEqualizerController.Companion.chooseRoute
import io.github.nikitasud.latentjam.playback.AndroidEqualizerController.Companion.routeOf
import io.github.nikitasud.latentjam.playback.AndroidEqualizerController.Companion.switchRoute
import io.github.nikitasud.latentjam.playback.AndroidEqualizerController.DetectedRoute
import kotlin.test.Test
import kotlin.test.assertEquals

internal class AndroidOutputRouteTest {
    private val speaker = OutputDevice(AudioDeviceInfo.TYPE_BUILTIN_SPEAKER, "Poco X3 Pro")
    private val dac = OutputDevice(AudioDeviceInfo.TYPE_USB_HEADSET, "CX31993 384K HiFi Audio")
    private val jack = OutputDevice(AudioDeviceInfo.TYPE_WIRED_HEADPHONES, "Poco X3 Pro")
    private val buds = OutputDevice(AudioDeviceInfo.TYPE_BLUETOOTH_A2DP, "WH-1000XM5")
    private val dock = OutputDevice(AudioDeviceInfo.TYPE_USB_ACCESSORY, "Car")

    private fun before13(outputs: List<OutputDevice>?, bluetooth: String? = null) =
        chooseRoute(null, bluetooth, bluetooth != null, outputs, "Poco X3 Pro")

    @Test
    fun beforeAndroid13TheDeviceListGivesTheSameKeysAs13() {
        val usb = DetectedRoute(EqualizerOutputKind.USB, "CX31993 384K HiFi Audio")
        assertEquals(usb, before13(listOf(speaker, dac)))
        assertEquals(usb, chooseRoute(dac, null, false, null, "Poco X3 Pro"), "13+: the system's own answer")
        val bluetooth = DetectedRoute(EqualizerOutputKind.BLUETOOTH, "WH-1000XM5")
        assertEquals(bluetooth, before13(listOf(speaker, buds), bluetooth = "My renamed buds"), "the device's name, as on 13+")
        assertEquals(bluetooth, chooseRoute(buds, null, false, null, null))
    }

    @Test
    fun anOutputTheMusicMayMoveToIsKeyedAsItIsOnceTheMusicIsThere() {
        fun key(route: DetectedRoute) = EqualizerPreampRoutes.keyFor(route.kind, route.name)
        // Before Android 13 a headset without a product name goes by the media router's name for it. The hold for
        // an output that just connected must look its level up under that same key, not under a bare "bluetooth".
        for (nameless in listOf(null, "", "  ")) {
            val headset = OutputDevice(AudioDeviceInfo.TYPE_BLUETOOTH_A2DP, nameless)
            val inUse = before13(listOf(speaker, headset), bluetooth = " Car kit ")
            assertEquals("bluetooth:car kit", key(inUse))
            assertEquals(inUse, routeOf(headset, "Poco X3 Pro", " Car kit "), "the candidate is the route detection finds")
        }
        // A product name of its own wins in both, and no other kind ever takes the router's name.
        assertEquals(before13(listOf(speaker, buds), bluetooth = "Renamed"), routeOf(buds, "Poco X3 Pro", "Renamed"))
        assertEquals(DetectedRoute(EqualizerOutputKind.WIRED, null), routeOf(jack, "Poco X3 Pro", "Car kit"))
        assertEquals(before13(listOf(speaker, dac)), routeOf(dac, "Poco X3 Pro", "Car kit"))
        // Android 13+: the system's own answer names a nameless headset "bluetooth", and so does the candidate.
        val bare = OutputDevice(AudioDeviceInfo.TYPE_BLUETOOTH_A2DP, null)
        assertEquals(chooseRoute(bare, null, false, null, "Poco X3 Pro"), routeOf(bare, "Poco X3 Pro", null))
        assertEquals("bluetooth", key(routeOf(bare, "Poco X3 Pro", null)))
    }

    @Test
    fun theSystemMediaOrderPicksTheOutput() {
        assertEquals(EqualizerOutputKind.WIRED, before13(listOf(speaker, dac, jack)).kind, "wired before USB")
        assertEquals(DetectedRoute(EqualizerOutputKind.WIRED, null), before13(listOf(speaker, jack)), "the jack's model name is no name")
        val h2w = OutputDevice(AudioDeviceInfo.TYPE_WIRED_HEADSET, "h2w")
        assertEquals(DetectedRoute(EqualizerOutputKind.WIRED, null), before13(listOf(speaker, h2w)), "nor is the kernel switch's name")
        assertEquals(DetectedRoute(EqualizerOutputKind.SPEAKER, null), before13(listOf(speaker)))
        assertEquals(EqualizerOutputKind.BLUETOOTH, before13(listOf(speaker, buds, dac), bluetooth = "x").kind)
        assertEquals(EqualizerOutputKind.USB, before13(listOf(speaker, buds, dac)).kind, "Bluetooth only when media is routed there")
        assertEquals(DetectedRoute(EqualizerOutputKind.OTHER, "Car"), before13(listOf(speaker, dock)), "a dock is no headphone DAC")
        val plainUsb = OutputDevice(AudioDeviceInfo.TYPE_USB_DEVICE, "Apple USB-C to 3.5mm")
        assertEquals("Car", before13(listOf(speaker, plainUsb, dock)).name, "an accessory before a plain USB device, as Android routes")
        val line = OutputDevice(AudioDeviceInfo.TYPE_LINE_ANALOG, null)
        assertEquals(EqualizerOutputKind.OTHER, before13(listOf(speaker, dac, line)).kind, "line out before USB, kept apart from headphones")
        val hdmi = OutputDevice(AudioDeviceInfo.TYPE_HDMI, "TV")
        assertEquals(DetectedRoute(EqualizerOutputKind.OTHER, "TV"), before13(listOf(speaker, hdmi)), "HDMI is not the speaker")
    }

    @Test
    fun onAndroid11And12TheOutputConnectedLastWins() {
        val jackHeadphones = OutputDevice(AudioDeviceInfo.TYPE_WIRED_HEADPHONES, "Poco X3 Pro", id = 7)
        val usbDac = OutputDevice(AudioDeviceInfo.TYPE_USB_HEADSET, "CX31993 384K HiFi Audio", id = 9)
        val both = listOf(speaker, jackHeadphones, usbDac)
        assertEquals(EqualizerOutputKind.USB, chooseRoute(null, null, false, both, "Poco X3 Pro", lastConnectedId = 9).kind)
        assertEquals(EqualizerOutputKind.WIRED, chooseRoute(null, null, false, both, "Poco X3 Pro", lastConnectedId = 7).kind)
        assertEquals(EqualizerOutputKind.WIRED, chooseRoute(null, null, false, both, "Poco X3 Pro", lastConnectedId = null).kind)
        assertEquals(EqualizerOutputKind.WIRED, chooseRoute(null, null, false, both, "Poco X3 Pro", lastConnectedId = 42).kind, "gone")
        // Explicit Speaker choice in System UI overrides connected wired/USB peripherals; BLE/Hearing Aid routes win when active.
        assertEquals(
            EqualizerOutputKind.SPEAKER,
            chooseRoute(null, null, false, both, "Poco X3 Pro", lastConnectedId = 9, speakerRouteSelected = true).kind,
        )
        val hearingAid = OutputDevice(AudioDeviceInfo.TYPE_HEARING_AID, "Oticon More", id = 11)
        assertEquals(
            DetectedRoute(EqualizerOutputKind.BLUETOOTH, "Oticon More"),
            chooseRoute(null, null, false, listOf(speaker, hearingAid), "Poco X3 Pro", nonSpeakerDefaultRoute = true),
        )
    }

    @Test
    fun nothingReadableIsNoRoute() {
        assertEquals(DetectedRoute(null, null), before13(null))
        assertEquals(DetectedRoute(null, null), before13(emptyList()))
        assertEquals(DetectedRoute(EqualizerOutputKind.BLUETOOTH, "Car kit"), before13(null, bluetooth = " Car kit "))
    }

    @Test
    fun aRouteChangeAsksForTheGuardFromWhatIsBuffered() {
        val stored = mapOf("usb:cx31993 384k hifi audio" to -1800)
        val enter = { _: EqualizerOutputKind?, key: String -> stored[key] ?: 0 }
        val dac = DetectedRoute(EqualizerOutputKind.USB, "CX31993 384K HiFi Audio")
        val plugIn = switchRoute("speaker", dac, 0, enter)!!
        assertEquals(-1800, plugIn.preamp)
        assertEquals(0 to -1800, plugIn.drop, "speaker audio still buffered: guard it")
        assertEquals(null, switchRoute("speaker", dac, -1800, enter)!!.drop, "replugged while paused: nothing louder buffered")
        assertEquals(null, switchRoute("speaker", dac, EqualizerMeter.NOTHING_PROCESSED, enter)!!.drop, "nothing played yet")
        assertEquals(null, switchRoute("usb:cx31993 384k hifi audio", dac, 0, enter), "same device: nothing to do")
        assertEquals(null, switchRoute("usb:cx31993 384k hifi audio", DetectedRoute(null, null), 0, enter), "no output: keep")
        assertEquals(null, switchRoute("usb:cx31993 384k hifi audio", DetectedRoute(EqualizerOutputKind.SPEAKER, null), -1800, enter)!!.drop)
    }
}
