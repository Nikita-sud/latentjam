/*
 * Copyright (c) 2026 LatentJam Project
 * SPDX-License-Identifier: Apache-2.0
 */
package io.github.nikitasud.latentjam.app

import android.content.Context
import android.media.AudioAttributes
import android.media.AudioDeviceCallback
import android.media.AudioDeviceInfo
import android.media.AudioManager
import android.media.MediaRouter
import android.os.Build
import android.os.Handler
import android.os.Looper
import androidx.compose.runtime.Composable
import androidx.compose.runtime.DisposableEffect
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.setValue
import androidx.compose.ui.platform.LocalContext

@Composable
internal actual fun rememberAudioOutputRoute(): AudioOutputRoute? {
    val context = LocalContext.current
    val manager = remember(context) {
        context.getSystemService(Context.AUDIO_SERVICE) as? AudioManager
    }
    val router = remember(context) {
        context.getSystemService(Context.MEDIA_ROUTER_SERVICE) as? MediaRouter
    }
    var route by remember(manager, router) { mutableStateOf(currentOutputRoute(manager, router)) }
    PlatformForegroundEffect(onReturn = {
        AppGraph.equalizerOrNull?.refreshRoute()
        route = currentOutputRoute(manager, router)
    })
    DisposableEffect(manager, router) {
        fun refresh() { route = currentOutputRoute(manager, router) }
        val callback = object : AudioDeviceCallback() {
            override fun onAudioDevicesAdded(addedDevices: Array<out AudioDeviceInfo>?) {
                refresh()
            }

            override fun onAudioDevicesRemoved(removedDevices: Array<out AudioDeviceInfo>?) {
                refresh()
            }
        }
        // Changing the selected output does not necessarily connect or disconnect a device.
        val routingCallback = object : MediaRouter.SimpleCallback() {
            override fun onRouteSelected(router: MediaRouter, type: Int, info: MediaRouter.RouteInfo) {
                refresh()
            }

            override fun onRouteChanged(router: MediaRouter, info: MediaRouter.RouteInfo) {
                refresh()
            }
        }
        manager?.registerAudioDeviceCallback(callback, Handler(Looper.getMainLooper()))
        router?.addCallback(MediaRouter.ROUTE_TYPE_LIVE_AUDIO, routingCallback)
        refresh()
        onDispose {
            manager?.unregisterAudioDeviceCallback(callback)
            router?.removeCallback(routingCallback)
        }
    }
    return route
}

/**
 * Ask for the selected media route. Connected outputs are merely candidates: a Bluetooth
 * headset can stay connected while the listener selects the phone speaker or plugs in a wire.
 * Older Android versions expose the system's selected route name through MediaRouter.
 */
private fun currentOutputRoute(manager: AudioManager?, router: MediaRouter?): AudioOutputRoute? {
    if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.TIRAMISU) {
        manager?.getAudioDevicesForAttributes(MEDIA_ATTRIBUTES)?.firstOrNull()?.let { device ->
            val route = device.toOutputRoute()
            if (route.kind != AudioOutputKind.OTHER || route.name != null) return route
        }
    }
    val selected = router?.getSelectedRoute(MediaRouter.ROUTE_TYPE_LIVE_AUDIO) ?: return null
    val outputs = runCatching { manager?.getDevices(AudioManager.GET_DEVICES_OUTPUTS)?.toList() }.getOrNull()
    if (selected.deviceType == MediaRouter.RouteInfo.DEVICE_TYPE_BLUETOOTH) {
        val listed = outputs?.firstOrNull { it.type == AudioDeviceInfo.TYPE_BLUETOOTH_A2DP }
            ?: outputs?.firstOrNull { it.type in BLUETOOTH_TYPES }
        listed?.toOutputRoute()?.takeIf { it.name != null }?.let { return it }
        return AudioOutputRoute(AudioOutputKind.BLUETOOTH, selected.name?.toString()?.trim()?.takeIf(String::isNotEmpty))
    }
    if (selected.deviceType == MediaRouter.RouteInfo.DEVICE_TYPE_SPEAKER) {
        return AudioOutputRoute(AudioOutputKind.SPEAKER, null)
    }
    if (outputs != null) {
        val external = WIRED_MEDIA_ORDER.firstNotNullOfOrNull { type -> outputs.firstOrNull { it.type == type } }
            ?: outputs.firstOrNull { it.type in BLUETOOTH_TYPES && it.type != AudioDeviceInfo.TYPE_BLUETOOTH_A2DP && it.type != AudioDeviceInfo.TYPE_BLUETOOTH_SCO }
        if (external != null) return external.toOutputRoute()
    }
    // The default route's localized name also changes to Headphones / USB / HDMI as appropriate.
    val name = selected.name?.toString()?.trim()?.takeIf(String::isNotEmpty) ?: return null
    return AudioOutputRoute(AudioOutputKind.OTHER, name)
}

private fun AudioDeviceInfo.toOutputRoute(): AudioOutputRoute {
    val kind = when (type) {
        in BLUETOOTH_TYPES -> AudioOutputKind.BLUETOOTH
        in USB_TYPES -> AudioOutputKind.USB
        in WIRED_TYPES -> AudioOutputKind.WIRED
        AudioDeviceInfo.TYPE_BUILTIN_SPEAKER,
        AudioDeviceInfo.TYPE_BUILTIN_EARPIECE,
        -> AudioOutputKind.SPEAKER
        else -> AudioOutputKind.OTHER
    }
    val name = if (kind == AudioOutputKind.SPEAKER) null else displayName(kind)
    return AudioOutputRoute(kind, name)
}

private val MEDIA_ATTRIBUTES = AudioAttributes.Builder()
    .setUsage(AudioAttributes.USAGE_MEDIA)
    .build()

/** The product name, unless it is only the phone's own model echoed back, or a jack's kernel switch name ("h2w"). */
private fun AudioDeviceInfo.displayName(kind: AudioOutputKind): String? =
    productName?.toString()?.trim()?.takeIf {
        it.isNotEmpty() && it != Build.MODEL && !(kind == AudioOutputKind.WIRED && it.lowercase() in JACK_SWITCH_NAMES)
    }

private val JACK_SWITCH_NAMES = setOf("h2w", "headset", "headphone", "headphones", "wired headset", "wired headphones")

private val WIRED_MEDIA_ORDER: List<Int> = listOf(
    AudioDeviceInfo.TYPE_WIRED_HEADPHONES, AudioDeviceInfo.TYPE_LINE_ANALOG, AudioDeviceInfo.TYPE_LINE_DIGITAL,
    AudioDeviceInfo.TYPE_WIRED_HEADSET, AudioDeviceInfo.TYPE_USB_HEADSET, AudioDeviceInfo.TYPE_USB_ACCESSORY,
    AudioDeviceInfo.TYPE_USB_DEVICE, AudioDeviceInfo.TYPE_DOCK, AudioDeviceInfo.TYPE_HDMI,
)

private val BLUETOOTH_TYPES: Set<Int> = buildSet {
    add(AudioDeviceInfo.TYPE_BLUETOOTH_A2DP)
    add(AudioDeviceInfo.TYPE_BLUETOOTH_SCO)
    if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.P) add(AudioDeviceInfo.TYPE_HEARING_AID)
    if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.S) {
        add(AudioDeviceInfo.TYPE_BLE_HEADSET)
        add(AudioDeviceInfo.TYPE_BLE_SPEAKER)
    }
    if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.TIRAMISU) add(AudioDeviceInfo.TYPE_BLE_BROADCAST)
}

// The same kinds as the output level's own detection: a USB accessory (a car head unit) and a line output are no
// headphones, so they show as "other" with their own name, as their level is kept apart.
private val USB_TYPES: Set<Int> = buildSet {
    add(AudioDeviceInfo.TYPE_USB_DEVICE)
    if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.O) add(AudioDeviceInfo.TYPE_USB_HEADSET)
}

private val WIRED_TYPES: Set<Int> = setOf(
    AudioDeviceInfo.TYPE_WIRED_HEADPHONES,
    AudioDeviceInfo.TYPE_WIRED_HEADSET,
)
