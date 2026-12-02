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
import android.media.MediaRouter2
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
internal data class LevelDropEvent(
    val fromMillibels: Int,
    val toMillibels: Int,
    /** True when the output device changed; false when lowered manually on the same output. */
    val routeChanged: Boolean,
)

internal class AndroidEqualizerController private constructor(private val appContext: Context) : EqualizerController {
    private val preferences = appContext.getSharedPreferences("equalizer", Context.MODE_PRIVATE)
    private val audioManager = appContext.getSystemService(Context.AUDIO_SERVICE) as? AudioManager
    private val mediaRouter = appContext.getSystemService(Context.MEDIA_ROUTER_SERVICE) as? MediaRouter
    private val store = AndroidEqualizerSettingsStore(preferences) { migrateNativeCurve(appContext) }
    private val lock = Any()
    /** The output device this process saw connect last: Android 11 and 12 route media to it first. */
    @Volatile private var lastAddedOutputId: Int? = null

    private var currentRoute: DetectedRoute = detectOutputRoute(audioManager, mediaRouter, lastAddedOutputId)
    @Volatile private var currentRouteKey: String = EqualizerPreampRoutes.keyFor(currentRoute.kind, currentRoute.name)
    internal val routeKey: String get() = currentRouteKey
    @Volatile internal var settings: SoftwareEqualizerSettings = store.restore(currentRoute.kind, currentRouteKey)
        private set
    private val mutableLevelDrops =
        MutableSharedFlow<LevelDropEvent>(extraBufferCapacity = 8, onBufferOverflow = BufferOverflow.DROP_OLDEST)

    /**
     * A new output or a manual drop while paused took a lower level than the newest processed audio carries.
     * Audio already handed to Android plays through at the old level; the service lowers the player volume by the
     * difference until that audio has played out.
     */
    internal val levelDrops: SharedFlow<LevelDropEvent> = mutableLevelDrops.asSharedFlow()
    private val mutableState = MutableStateFlow(settings.asState(currentRoute.kind, currentRoute.name, currentRouteKey))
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
            // A device callback can arrive milliseconds before AudioPolicyManager updates getAudioDevicesForAttributes:
            // re-check promptly (20 ms, 60 ms, ...) without piling up duplicate delayed checks.
            var initialListing = true
            val rechecks = ROUTE_RECHECK_MS.map { Runnable { refreshOutputRoute() } }
            val refresh = {
                refreshOutputRoute()
                rechecks.forEach(handler::removeCallbacks)
                ROUTE_RECHECK_MS.forEachIndexed { index, delayMs -> handler.postDelayed(rechecks[index], delayMs) }
            }
            audioManager?.registerAudioDeviceCallback(
                object : AudioDeviceCallback() {
                    override fun onAudioDevicesAdded(addedDevices: Array<out AudioDeviceInfo>?) {
                        // Only a wired output: a Bluetooth watch or a remote submix joining says nothing about them.
                        if (initialListing) {
                            initialListing = false
                        } else {
                            addedDevices?.lastOrNull { it.isSink && it.type in WIRED_MEDIA_ORDER }?.let { lastAddedOutputId = it.id }
                            guardNewlyAddedQuieterSink(addedDevices)
                        }
                        refresh()
                    }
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
            if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.R) {
                registerMediaRouter2Callbacks(handler, refresh)
            }
        }
    }

    @androidx.annotation.RequiresApi(Build.VERSION_CODES.R)
    private fun registerMediaRouter2Callbacks(handler: Handler, refresh: () -> Unit) {
        runCatching {
            // System UI's Media Output Switcher switches between already-connected Speaker / USB / Wired / BLE outputs
            // through MediaRouter2's system controller without firing AudioDeviceCallback or legacy MediaRouter.
            val router2 = MediaRouter2.getInstance(appContext)
            val executor = java.util.concurrent.Executor { command -> handler.post(command) }
            router2.registerControllerCallback(
                executor,
                object : MediaRouter2.ControllerCallback() {
                    override fun onControllerUpdated(controller: MediaRouter2.RoutingController) = refresh()
                },
            )
            router2.registerTransferCallback(
                executor,
                object : MediaRouter2.TransferCallback() {
                    override fun onTransfer(
                        oldController: MediaRouter2.RoutingController,
                        newController: MediaRouter2.RoutingController,
                    ) = refresh()
                },
            )
        }
    }

    /**
     * On Android 13+, [AudioDeviceCallback.onAudioDevicesAdded] often arrives a few milliseconds before
     * [AudioManager.getAudioDevicesForAttributes] switches away from Speaker. Duck the output buffer immediately when
     * a newly attached media sink carries a quieter stored or inherited level than the audio currently buffered.
     */
    private fun guardNewlyAddedQuieterSink(addedDevices: Array<out AudioDeviceInfo>?) {
        val sinks = addedDevices?.filter { it.isSink && (it.type in WIRED_MEDIA_ORDER || it.type in BLUETOOTH_TYPES) }
            ?.takeIf { it.isNotEmpty() } ?: return
        synchronized(lock) {
            val buffered = meter.bufferedPreamp()
            if (buffered == EqualizerMeter.NOTHING_PROCESSED) return
            val snapshot = store.preamps.snapshot
            val quietestCandidate = sinks.minOf { sink ->
                val route = describe(sink.asOutput(), Build.MODEL)
                val key = EqualizerPreampRoutes.keyFor(route.kind, route.name)
                EqualizerPreampRoutes.resolve(snapshot, route.kind, key).first
            }
            if (levelDrop(buffered, quietestCandidate)) {
                mutableLevelDrops.tryEmit(LevelDropEvent(buffered, quietestCandidate, routeChanged = true))
            }
        }
    }

    /**
     * Linear level before the listener's own unconsumed raise on [currentRouteKey], or 0.0 when none.
     * Cleared on any route change, downward edit, or once [EqualizerAudioProcessor] takes it into a core.
     */
    @Volatile private var pendingRaiseFromLevel: Double = 0.0
    @Volatile private var routeEpochCounter: Long = 0L

    internal val routeEpoch: Long get() = routeEpochCounter

    /** Whether the listener's last edit on the output in use is an unconsumed raise. */
    internal fun raisedOnCurrentRoute(): Boolean = pendingRaiseFromLevel > 0.0

    /** Takes the linear start level of an unconsumed raise on the current route (including when stopped), or null. */
    internal fun takePendingRaiseLevel(): Double? {
        // Called for every buffer on the playback thread: skip the lock while no raise waits (almost always).
        if (pendingRaiseFromLevel <= 0.0) return null
        return synchronized(lock) { pendingRaiseFromLevel.takeIf { it > 0.0 }?.also { pendingRaiseFromLevel = 0.0 } }
    }

    override fun refreshRoute() = refreshOutputRoute()
    internal fun refreshOutputRouteFromAudioThread() = refreshOutputRoute()

    internal fun refreshOutputRoute(detected: DetectedRoute = detectOutputRoute(audioManager, mediaRouter, lastAddedOutputId)) {
        synchronized(lock) {
            // What the buffered audio carries, read BEFORE the new level is published: the audio thread may pick the
            // new level up at once, and a later read would see it and skip the guard the buffer still needs.
            val buffered = meter.bufferedPreamp()
            val switch = switchRoute(currentRouteKey, detected, buffered, store.preamps::enter)
            if (switch == null) {
                // Same device; its name's spelling may still have changed.
                if (detected.kind != null && detected != currentRoute) {
                    currentRoute = detected
                    mutableState.value = settings.asState(currentRoute.kind, currentRoute.name, currentRouteKey)
                }
                return
            }
            currentRoute = detected
            currentRouteKey = switch.key
            pendingRaiseFromLevel = 0.0
            routeEpochCounter++
            val updated = settings.copy(preamp = switch.preamp).sanitized()
            settings = updated
            mutableState.value = updated.asState(currentRoute.kind, currentRoute.name, currentRouteKey)
            switch.drop?.let { (from, to) -> mutableLevelDrops.tryEmit(LevelDropEvent(from, to, routeChanged = true)) }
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
                    mutableState.value = updated.asState(currentRoute.kind, currentRoute.name, currentRouteKey)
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
    override suspend fun setPreamp(levelMillibels: Int, routeKey: String?) {
        withContext(Dispatchers.Main.immediate) {
            synchronized(lock) {
                if (routeKey != null && routeKey != currentRouteKey) return@withContext
                val buffered = meter.bufferedPreamp()
                val clamped = store.preamps.set(currentRouteKey, levelMillibels)
                val updated = settings.copy(preamp = clamped).sanitized()
                if (updated != settings || mutableState.value.preampMillibels != clamped) {
                    val lowered = clamped < settings.preamp
                    when {
                        clamped > settings.preamp && pendingRaiseFromLevel <= 0.0 -> {
                            pendingRaiseFromLevel = if (settings.preamp == 0) 1.0 else 10.0.pow(settings.preamp / 2000.0)
                        }
                        lowered && pendingRaiseFromLevel > 0.0 -> {
                            val newGain = if (clamped == 0) 1.0 else 10.0.pow(clamped / 2000.0)
                            if (newGain <= pendingRaiseFromLevel * 1.0000001) pendingRaiseFromLevel = 0.0
                        }
                    }
                    settings = updated
                    mutableState.value = updated.asState(currentRoute.kind, currentRoute.name, currentRouteKey)
                    if (lowered && levelDrop(buffered, clamped)) {
                        mutableLevelDrops.tryEmit(LevelDropEvent(buffered, clamped, routeChanged = false))
                    }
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

        /** One output as the system lists it: its type constant and product name. */
        internal data class OutputDevice(val type: Int, val productName: String?, val id: Int = 0)

        // Plain constants (a type a device's Android does not know never appears), so the choice is host-testable.
        private val BLUETOOTH_TYPES: Set<Int> = setOf(
            AudioDeviceInfo.TYPE_BLUETOOTH_A2DP, AudioDeviceInfo.TYPE_BLUETOOTH_SCO, AudioDeviceInfo.TYPE_HEARING_AID,
            AudioDeviceInfo.TYPE_BLE_HEADSET, AudioDeviceInfo.TYPE_BLE_SPEAKER, AudioDeviceInfo.TYPE_BLE_BROADCAST,
        )

        /** Bluetooth LE and hearing-aid sinks that legacy MediaRouter does not report as DEVICE_TYPE_BLUETOOTH. */
        private val LE_BLUETOOTH_TYPES: Set<Int> = setOf(
            AudioDeviceInfo.TYPE_HEARING_AID, AudioDeviceInfo.TYPE_BLE_HEADSET,
            AudioDeviceInfo.TYPE_BLE_SPEAKER, AudioDeviceInfo.TYPE_BLE_BROADCAST,
        )

        /** Headphone DACs. */
        private val USB_TYPES: Set<Int> = setOf(AudioDeviceInfo.TYPE_USB_DEVICE, AudioDeviceInfo.TYPE_USB_HEADSET)

        /** Headphones on a jack. */
        private val WIRED_TYPES: Set<Int> = setOf(AudioDeviceInfo.TYPE_WIRED_HEADPHONES, AudioDeviceInfo.TYPE_WIRED_HEADSET)

        /** Wired outputs in the order Android's audio policy routes media to them (AOSP engine, media strategy). */
        private val WIRED_MEDIA_ORDER: List<Int> = listOf(
            AudioDeviceInfo.TYPE_WIRED_HEADPHONES, AudioDeviceInfo.TYPE_LINE_ANALOG, AudioDeviceInfo.TYPE_LINE_DIGITAL,
            AudioDeviceInfo.TYPE_WIRED_HEADSET, AudioDeviceInfo.TYPE_USB_HEADSET, AudioDeviceInfo.TYPE_USB_ACCESSORY,
            AudioDeviceInfo.TYPE_USB_DEVICE, AudioDeviceInfo.TYPE_DOCK, AudioDeviceInfo.TYPE_HDMI,
        )

        /** What a built-in jack reports as its product name on many phones (the kernel switch's name): no device. */
        private val JACK_SWITCH_NAMES = setOf("h2w", "headset", "headphone", "headphones", "wired headset", "wired headphones")

        /** [model] is the phone's own model: a built-in jack reports it as its product name, which names no device. */
        internal fun describe(device: OutputDevice, model: String?): DetectedRoute {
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
            val name = if (kind == EqualizerOutputKind.SPEAKER) null else {
                device.productName?.trim()?.takeIf {
                    it.isNotEmpty() && it != model && !(kind == EqualizerOutputKind.WIRED && it.lowercase() in JACK_SWITCH_NAMES)
                }
            }
            return DetectedRoute(kind, name)
        }

        /**
         * The output media plays through, from what the system offers. [mediaDevice] is Android 13+'s own answer
         * (null before 13, or when it fails). Otherwise the device list decides, in the system's own media order:
         * Bluetooth when the media route is Bluetooth ([bluetoothRouteName], the router's name for it), then the
         * wired outputs in [WIRED_MEDIA_ORDER], then the speaker. Names come from the device list, as on 13+, so an
         * OS upgrade keeps the keys; never a translated route name. A null kind means nothing could be read.
         */
        internal fun chooseRoute(
            mediaDevice: OutputDevice?,
            bluetoothRouteName: String?,
            bluetoothRouteSelected: Boolean,
            outputs: List<OutputDevice>?,
            model: String?,
            /** Android 11–12: the removable output connected last wins, as the system routes media there first. */
            lastConnectedId: Int? = null,
            /** Pre-13: true when MediaRouter explicitly says built-in speaker is selected over connected peripherals. */
            speakerRouteSelected: Boolean = false,
            /** Pre-13: true when MediaRouter's default route is non-speaker (unknown/wired/BLE/hearing-aid). */
            nonSpeakerDefaultRoute: Boolean = false,
        ): DetectedRoute {
            mediaDevice?.let { device ->
                val route = describe(device, model)
                if (route.kind != EqualizerOutputKind.OTHER || route.name != null) return route
            }
            if (bluetoothRouteSelected) {
                val listed = outputs?.firstOrNull { it.type == AudioDeviceInfo.TYPE_BLUETOOTH_A2DP }
                    ?: outputs?.firstOrNull { it.type in BLUETOOTH_TYPES }
                listed?.let { device -> describe(device, model).takeIf { it.name != null }?.let { return it } }
                return DetectedRoute(EqualizerOutputKind.BLUETOOTH, bluetoothRouteName?.trim()?.takeIf { it.isNotEmpty() })
            }
            if (outputs == null) return DetectedRoute(null, null)
            if (speakerRouteSelected) return DetectedRoute(EqualizerOutputKind.SPEAKER, null)
            val external = outputs.firstOrNull { it.id == lastConnectedId && it.type in WIRED_MEDIA_ORDER }
                ?: WIRED_MEDIA_ORDER.firstNotNullOfOrNull { type -> outputs.firstOrNull { it.type == type } }
                ?: if (nonSpeakerDefaultRoute) outputs.firstOrNull { it.type in LE_BLUETOOTH_TYPES } else null
            return when {
                external != null -> describe(external, model)
                outputs.isEmpty() -> DetectedRoute(null, null)
                else -> DetectedRoute(EqualizerOutputKind.SPEAKER, null)
            }
        }

        /** A route change: the new key and level, and the volume guard it needs as (buffered level, new level). */
        internal data class RouteSwitch(val key: String, val preamp: Int, val drop: Pair<Int, Int>?)

        /**
         * Decides a route change. [buffered] is the level the newest processed audio carries (read before anything
         * new is published), [enter] the route table's lookup that records the use. Null: no change.
         */
        internal fun switchRoute(
            currentKey: String,
            detected: DetectedRoute,
            buffered: Int,
            enter: (EqualizerOutputKind?, String) -> Int,
        ): RouteSwitch? {
            val key = EqualizerPreampRoutes.switchTo(currentKey, detected.kind, detected.name) ?: return null
            val preamp = EqualizerPreampRoutes.sanitize(enter(detected.kind, key))
            // Measured from what the buffer carries, not the previous route's setting: audio processed for a device
            // unplugged earlier may already be at the new level, and nothing buffered needs nothing.
            return RouteSwitch(key, preamp, (buffered to preamp).takeIf { levelDrop(buffered, preamp) })
        }

        /** Whether a route change needs the volume guard: only buffered audio louder than the new level does. */
        internal fun levelDrop(bufferedMillibels: Int, newMillibels: Int): Boolean =
            bufferedMillibels != EqualizerMeter.NOTHING_PROCESSED && newMillibels < bufferedMillibels

        /** Linear gain from one level to another, both in millibels. */
        internal fun levelRatio(fromMillibels: Int, toMillibels: Int): Float =
            10.0.pow((toMillibels - fromMillibels) / 2000.0).toFloat()

        private val ROUTE_RECHECK_MS = longArrayOf(20L, 60L, 150L, 300L, 1000L)

        private fun AudioDeviceInfo.asOutput() = OutputDevice(type, productName?.toString(), id)

        /** Each system call fails on its own: one OEM exception must not stop the level following the output. */
        private fun detectOutputRoute(manager: AudioManager?, router: MediaRouter?, lastAddedId: Int? = null): DetectedRoute {
            val mediaDevice = if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.TIRAMISU) {
                runCatching { manager?.getAudioDevicesForAttributes(MEDIA_ATTRIBUTES)?.firstOrNull()?.asOutput() }.getOrNull()
            } else {
                null
            }
            val selected = runCatching { router?.getSelectedRoute(MediaRouter.ROUTE_TYPE_LIVE_AUDIO) }.getOrNull()
            val outputs = runCatching {
                manager?.getDevices(AudioManager.GET_DEVICES_OUTPUTS)?.map { it.asOutput() }
            }.getOrNull()
            val lastConnected = if (Build.VERSION.SDK_INT in Build.VERSION_CODES.R..Build.VERSION_CODES.S_V2) {
                // AudioPolicyManager assigns device port IDs monotonically on attachment: at cold start the highest ID wins.
                lastAddedId ?: outputs?.filter { it.type in WIRED_MEDIA_ORDER }?.maxByOrNull { it.id }?.id
            } else {
                null
            }
            return chooseRoute(
                mediaDevice = mediaDevice,
                bluetoothRouteName = runCatching { selected?.name?.toString() }.getOrNull(),
                bluetoothRouteSelected = selected?.deviceType == MediaRouter.RouteInfo.DEVICE_TYPE_BLUETOOTH,
                outputs = outputs,
                model = Build.MODEL,
                lastConnectedId = lastConnected,
                speakerRouteSelected = selected != null && selected.deviceType == MediaRouter.RouteInfo.DEVICE_TYPE_SPEAKER,
                nonSpeakerDefaultRoute = selected != null && selected.deviceType == MediaRouter.RouteInfo.DEVICE_TYPE_UNKNOWN,
            )
        }
    }
}

public actual fun equalizerModule(): Module = module {
    single<EqualizerController> { AndroidEqualizerController.get(get()) }
}
