/*
 * Copyright (c) 2026 LatentJam Project
 * SPDX-License-Identifier: Apache-2.0
 */
package io.github.nikitasud.latentjam.playback

import android.content.Context
import android.media.AudioAttributes
import android.media.AudioDeviceCallback
import android.media.AudioDeviceInfo
import android.media.AudioManager
import android.media.MediaRouter
import android.media.audiofx.Equalizer
import android.os.Build
import android.os.Handler
import android.os.Looper
import android.util.Log
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.currentCoroutineContext
import kotlinx.coroutines.delay
import kotlinx.coroutines.channels.BufferOverflow
import kotlinx.coroutines.flow.Flow
import kotlinx.coroutines.flow.MutableSharedFlow
import kotlinx.coroutines.flow.SharedFlow
import kotlinx.coroutines.flow.asSharedFlow
import kotlinx.coroutines.flow.MutableStateFlow
import kotlinx.coroutines.flow.StateFlow
import kotlinx.coroutines.flow.asStateFlow
import kotlinx.coroutines.flow.distinctUntilChanged
import kotlinx.coroutines.flow.flow
import kotlinx.coroutines.isActive
import kotlinx.coroutines.withContext
import org.koin.core.module.Module
import org.koin.dsl.module
import kotlin.math.ln
import kotlin.math.pow
import kotlin.math.roundToInt

/**
 * The service and UI share one app-owned curve and route-keyed pre-amp table, including when
 * playback starts without an Activity or while the screen is off. Playback consumes immutable
 * snapshots on its audio thread. Native effects are only queried once to migrate old
 * device-specific curves; they are never attached to the player's audio session.
 */
internal class AndroidEqualizerController private constructor(context: Context) : EqualizerController {
    private val preferences = context.getSharedPreferences("equalizer", Context.MODE_PRIVATE)
    private val audioManager = context.getSystemService(Context.AUDIO_SERVICE) as? AudioManager
    private val mediaRouter = context.getSystemService(Context.MEDIA_ROUTER_SERVICE) as? MediaRouter
    private val store = AndroidEqualizerSettingsStore(preferences) { migrateNativeCurve(context) }
    private val lock = Any()
    private var currentRoute: DetectedRoute = detectOutputRoute(audioManager, mediaRouter)
    private var currentRouteKey: String = EqualizerPreampRoutes.keyFor(currentRoute.kind, currentRoute.name)
    @Volatile internal var settings: SoftwareEqualizerSettings = store.restore(currentRoute.kind, currentRouteKey)
        private set
    private val mutableLevelDrops = MutableSharedFlow<Float>(extraBufferCapacity = 4, onBufferOverflow = BufferOverflow.DROP_OLDEST)

    /**
     * A new output took a lower level than the one before it (gain ratio below 1). Audio already
     * handed to Android was processed at the old level and now plays through the new device; the
     * service lowers the player volume by this ratio until that audio has played out.
     */
    internal val levelDrops: SharedFlow<Float> = mutableLevelDrops.asSharedFlow()
    private val mutableState = MutableStateFlow(settings.asState(currentRoute.kind, currentRoute.name))
    override val state: StateFlow<EqualizerState> = mutableState.asStateFlow()
    internal val meter = EqualizerMeter()
    override val processing: Flow<EqualizerProcessingState> = flow {
        while (currentCoroutineContext().isActive) {
            emit(meter.snapshot())
            delay(100)
        }
    }.distinctUntilChanged()

    init {
        registerRouteCallbacks()
    }

    private fun registerRouteCallbacks() {
        val looper = Looper.getMainLooper() ?: return
        val handler = Handler(looper)
        runCatching {
            // A device callback can arrive before media is routed to the device: look again shortly after.
            val refresh = {
                refreshOutputRoute()
                for (delayMs in ROUTE_RECHECK_MS) handler.postDelayed({ refreshOutputRoute() }, delayMs)
            }
            audioManager?.registerAudioDeviceCallback(
                object : AudioDeviceCallback() {
                    override fun onAudioDevicesAdded(addedDevices: Array<out AudioDeviceInfo>?) = refresh()
                    override fun onAudioDevicesRemoved(removedDevices: Array<out AudioDeviceInfo>?) = refresh()
                },
                handler,
            )
            mediaRouter?.addCallback(
                MediaRouter.ROUTE_TYPE_LIVE_AUDIO,
                object : MediaRouter.SimpleCallback() {
                    override fun onRouteSelected(router: MediaRouter, type: Int, info: MediaRouter.RouteInfo) = refresh()
                    override fun onRouteChanged(router: MediaRouter, info: MediaRouter.RouteInfo) = refresh()
                },
            )
        }
    }

    internal fun refreshOutputRoute(detected: DetectedRoute = detectOutputRoute(audioManager, mediaRouter)) {
        // An unknown route is a moment between two devices, not a device: keep the level in use.
        if (detected.kind == null) return
        synchronized(lock) {
            val nextKey = EqualizerPreampRoutes.keyFor(detected.kind, detected.name)
            if (detected == currentRoute && nextKey == currentRouteKey) return
            currentRoute = detected
            currentRouteKey = nextKey
            val updated = settings.copy(preamp = store.preamps.enter(detected.kind, nextKey)).sanitized()
            settings = updated
            mutableState.value = updated.asState(currentRoute.kind, currentRoute.name)
            // Guard against what the buffered audio carries, not the previous route's setting: audio processed
            // for a device unplugged earlier may already be at the new level, and nothing buffered needs nothing.
            levelDrop(meter.processedPreamp, updated.preamp)?.let(mutableLevelDrops::tryEmit)
        }
    }

    private fun migrateNativeCurve(context: Context): List<Int>? {
        var effect: Equalizer? = null
        return try {
            val session = (context.getSystemService(Context.AUDIO_SERVICE) as AudioManager).generateAudioSessionId()
            if (session <= 0) return null
            val native = Equalizer(0, session).also { effect = it }
            val preset = preferences.getInt("preset", -1)
            if (preset in 0 until native.numberOfPresets) native.usePreset(preset.toShort())
            val bands = (0 until native.numberOfBands).map { band ->
                val level = if (preset in 0 until native.numberOfPresets) native.getBandLevel(band.toShort()).toInt()
                    else preferences.getInt("band_$band", 0)
                native.getCenterFreq(band.toShort()) / 1000.0 to level
            }.filter { it.first > 0 }.sortedBy { it.first }
            if (bands.isEmpty()) return null
            SoftwareEqualizerSettings.FREQUENCIES.map { frequency ->
                val upper = bands.indexOfFirst { it.first >= frequency }
                when {
                    upper == 0 -> bands.first().second
                    upper < 0 -> bands.last().second
                    else -> {
                        val (lowHz, low) = bands[upper - 1]
                        val (highHz, high) = bands[upper]
                        val fraction = ln(frequency / lowHz) / ln(highHz / lowHz)
                        (low + fraction * (high - low)).roundToInt()
                    }
                }
            }
        } catch (failure: Exception) {
            Log.w("LatentJamEQ", "Could not migrate the device-specific curve; using flat bands", failure)
            null
        } finally {
            runCatching { effect?.release() }
        }
    }

    private suspend fun edit(
        replaceCurve: Boolean = false,
        change: (SoftwareEqualizerSettings) -> SoftwareEqualizerSettings,
    ) =
        withContext(Dispatchers.Main.immediate) {
            synchronized(lock) {
                val updated = change(settings).sanitized()
                if (updated != settings || (replaceCurve && store.migrationPending)) {
                    store.persist(updated, replaceCurve)
                    settings = updated
                    mutableState.value = updated.asState(currentRoute.kind, currentRoute.name)
                }
            }
        }

    override suspend fun setEnabled(enabled: Boolean) { edit { it.copy(enabled = enabled) } }
    override suspend fun setBandLevel(bandIndex: Int, levelMillibels: Int) {
        if (bandIndex !in SoftwareEqualizerSettings.FREQUENCIES.indices) return
        edit(replaceCurve = true) { old -> old.copy(levels = old.levels.mapIndexed { index, level ->
            if (index == bandIndex) levelMillibels else level
        }, preset = null) }
    }
    override suspend fun applyPreset(presetIndex: Int) {
        if (presetIndex in SoftwareEqualizerSettings.PRESETS.indices) edit(replaceCurve = true) { it.withPreset(presetIndex) }
    }
    override suspend fun setBassBoost(strength: Int) { edit { it.copy(bass = strength, preset = null) } }
    override suspend fun setPreamp(levelMillibels: Int) {
        withContext(Dispatchers.Main.immediate) {
            synchronized(lock) {
                val clamped = store.preamps.set(currentRouteKey, levelMillibels)
                val updated = settings.copy(preamp = clamped).sanitized()
                if (updated != settings || mutableState.value.preampMillibels != clamped) {
                    settings = updated
                    mutableState.value = updated.asState(currentRoute.kind, currentRoute.name)
                }
            }
        }
    }
    override suspend fun reset() {
        edit(replaceCurve = true) { SoftwareEqualizerSettings(enabled = it.enabled, preset = 0, preamp = it.preamp) }
    }

    internal data class DetectedRoute(val kind: EqualizerOutputKind?, val name: String?)

    companion object {
        @Volatile private var instance: AndroidEqualizerController? = null
        fun get(context: Context): AndroidEqualizerController = instance ?: synchronized(this) {
            instance ?: AndroidEqualizerController(context.applicationContext).also { instance = it }
        }

        private val MEDIA_ATTRIBUTES: AudioAttributes by lazy {
            AudioAttributes.Builder().setUsage(AudioAttributes.USAGE_MEDIA).build()
        }

        private val BLUETOOTH_TYPES: Set<Int> by lazy {
            buildSet {
                add(AudioDeviceInfo.TYPE_BLUETOOTH_A2DP)
                add(AudioDeviceInfo.TYPE_BLUETOOTH_SCO)
                if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.P) add(AudioDeviceInfo.TYPE_HEARING_AID)
                if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.S) {
                    add(AudioDeviceInfo.TYPE_BLE_HEADSET)
                    add(AudioDeviceInfo.TYPE_BLE_SPEAKER)
                }
                if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.TIRAMISU) add(AudioDeviceInfo.TYPE_BLE_BROADCAST)
            }
        }

        /** Headphone DACs. */
        private val USB_TYPES: Set<Int> by lazy {
            buildSet {
                add(AudioDeviceInfo.TYPE_USB_DEVICE)
                if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.O) add(AudioDeviceInfo.TYPE_USB_HEADSET)
            }
        }

        /** Headphones on a jack. */
        private val WIRED_TYPES: Set<Int> by lazy {
            setOf(AudioDeviceInfo.TYPE_WIRED_HEADPHONES, AudioDeviceInfo.TYPE_WIRED_HEADSET)
        }

        /** External outputs that are no headphones: their own levels, never inherited from headphones. */
        private val OTHER_EXTERNAL_TYPES: Set<Int> by lazy {
            setOf(AudioDeviceInfo.TYPE_LINE_ANALOG, AudioDeviceInfo.TYPE_LINE_DIGITAL, AudioDeviceInfo.TYPE_USB_ACCESSORY)
        }

        private fun describe(device: AudioDeviceInfo): DetectedRoute {
            val kind = when (device.type) {
                in BLUETOOTH_TYPES -> EqualizerOutputKind.BLUETOOTH
                in USB_TYPES -> EqualizerOutputKind.USB
                in WIRED_TYPES -> EqualizerOutputKind.WIRED
                AudioDeviceInfo.TYPE_BUILTIN_SPEAKER,
                AudioDeviceInfo.TYPE_BUILTIN_EARPIECE,
                -> EqualizerOutputKind.SPEAKER
                // Line outputs, docks and USB accessories (a car head unit) are no headphones: kept apart, so a
                // first one never inherits a headphone DAC's attenuation.
                else -> EqualizerOutputKind.OTHER
            }
            // A built-in jack reports the phone's own model as its product name: that is no device name.
            val name = if (kind == EqualizerOutputKind.SPEAKER) null else {
                device.productName?.toString()?.trim()?.takeIf { it.isNotEmpty() && it != Build.MODEL }
            }
            return DetectedRoute(kind, name)
        }

        /** The player-volume ratio a route change needs, or null: only buffered audio louder than the new level. */
        internal fun levelDrop(bufferedMillibels: Int, newMillibels: Int): Float? =
            if (bufferedMillibels == EqualizerMeter.NOTHING_PROCESSED || newMillibels >= bufferedMillibels) null
            else levelRatio(bufferedMillibels, newMillibels)

        /** Linear gain from one level to another, both in millibels. */
        internal fun levelRatio(fromMillibels: Int, toMillibels: Int): Float =
            10.0.pow((toMillibels - fromMillibels) / 2000.0).toFloat()

        private val ROUTE_RECHECK_MS = longArrayOf(300L, 1000L)

        /**
         * The output media plays through now. From Android 13 the system says so directly. Before
         * that, the device list and the selected media route decide, in the system's own media
         * order (Bluetooth when it carries media, then wired, then USB, then the speaker): the
         * same device kinds and product names as on 13+, never a translated route name.
         */
        private fun detectOutputRoute(manager: AudioManager?, router: MediaRouter?): DetectedRoute = runCatching {
            if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.TIRAMISU) {
                manager?.getAudioDevicesForAttributes(MEDIA_ATTRIBUTES)?.firstOrNull()?.let { device ->
                    val route = describe(device)
                    if (route.kind != EqualizerOutputKind.OTHER || route.name != null) return route
                }
            }
            val selected = router?.getSelectedRoute(MediaRouter.ROUTE_TYPE_LIVE_AUDIO)
            if (selected?.deviceType == MediaRouter.RouteInfo.DEVICE_TYPE_BLUETOOTH) {
                return DetectedRoute(EqualizerOutputKind.BLUETOOTH, selected.name?.toString()?.trim()?.takeIf { it.isNotEmpty() })
            }
            val outputs = manager?.getDevices(AudioManager.GET_DEVICES_OUTPUTS).orEmpty()
            val external = outputs.firstOrNull { it.type in WIRED_TYPES } ?: outputs.firstOrNull { it.type in USB_TYPES }
                ?: outputs.firstOrNull { it.type in OTHER_EXTERNAL_TYPES }
            when {
                external != null -> describe(external)
                outputs.isEmpty() -> DetectedRoute(null, null)
                else -> DetectedRoute(EqualizerOutputKind.SPEAKER, null)
            }
        }.getOrElse { DetectedRoute(null, null) }
    }
}

public actual fun equalizerModule(): Module = module {
    single<EqualizerController> { AndroidEqualizerController.get(get()) }
}
