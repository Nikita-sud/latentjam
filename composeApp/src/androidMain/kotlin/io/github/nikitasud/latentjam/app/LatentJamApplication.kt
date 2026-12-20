/*
 * Copyright (c) 2026 LatentJam Project
 * SPDX-License-Identifier: Apache-2.0
 */
package io.github.nikitasud.latentjam.app

import android.app.Application
import android.content.Context
import android.content.res.Configuration
import android.os.Build
import coil3.ImageLoader
import coil3.PlatformContext
import coil3.SingletonImageLoader
import coil3.memory.MemoryCache
import io.github.nikitasud.latentjam.playback.AppAnalysisDecoders
import io.github.nikitasud.latentjam.smart.AppPcmDecoders
import io.github.nikitasud.latentjam.history.epochMillis
import kotlinx.coroutines.launch
import org.koin.dsl.module

/** Process entry point shared by the UI, playback service, widgets, and Android Auto. */
public class LatentJamApplication : Application(), SingletonImageLoader.Factory {
    private var widgetFontScale = 1f
    private var widgetDensityDpi = 0
    private var widgetOrientation = Configuration.ORIENTATION_UNDEFINED

    override fun onCreate() {
        super.onCreate()
        AndroidAppContext.value = applicationContext
        // Before any analysis can start: Apple Lossless is analysed through the app's own decoder (Android has none).
        AppPcmDecoders.factory = AppAnalysisDecoders
        AppGraph.start(
            platformModule = module {
                single<Context> { applicationContext }
            },
        )
        installMediaBrowseCatalog(this)
        installNotificationFavorites()
        installLockScreenPlayer(this)
        widgetFontScale = resources.configuration.fontScale
        widgetDensityDpi = resources.configuration.densityDpi
        widgetOrientation = resources.configuration.orientation
        // Covers configuration changes made while this process was stopped. With no installed
        // widgets the coordinator returns before scheduling work or decoding artwork.
        refreshPlaybackWidgets(this)
        scheduleMapRebuildIfRequested(this)
        // A reboot drops queued work; the stored state says whether a Map rebuild is still owed.
        AppGraph.appScope.launch { MapRebuild.resumePending(epochMillis()) }
    }

    /**
     * Coil's defaults, plus a song's own cover falling back to its album's ([TrackCoverFetcher]), and a smaller
     * cache of decoded covers where they share a small heap with everything else ([coversShareASmallHeap]).
     */
    override fun newImageLoader(context: PlatformContext): ImageLoader =
        ImageLoader.Builder(context)
            .components { add(TrackCoverFetcher.Factory()) }
            .apply {
                if (coversShareASmallHeap(Build.VERSION.SDK_INT, Runtime.getRuntime().maxMemory())) {
                    memoryCache { MemoryCache.Builder().maxSizePercent(context, SMALL_HEAP_COVER_CACHE_SHARE).build() }
                }
            }
            .build()

    override fun onConfigurationChanged(newConfig: Configuration) {
        super.onConfigurationChanged(newConfig)
        if (newConfig.fontScale != widgetFontScale || newConfig.densityDpi != widgetDensityDpi ||
            newConfig.orientation != widgetOrientation
        ) {
            widgetFontScale = newConfig.fontScale
            widgetDensityDpi = newConfig.densityDpi
            widgetOrientation = newConfig.orientation
            refreshPlaybackWidgets(this)
        }
    }
}

/**
 * Whether decoded covers count against a small Java heap: before Android 8 a bitmap's pixels are on that heap, and
 * [maxHeapBytes] is no more than [SMALL_HEAP_BYTES].
 *
 * Measured on an Android 7 emulator with a 48 MB heap: with a track playing the app stands at about 36 MB, and
 * Coil's own cache, a quarter of the heap, then fills with list covers (70 KB each) until a long playlist ends in
 * out of memory. A tenth lowered the peak of one browsing run from 41 to 37 MB. It does not make such a heap
 * roomy: covers on screen and in the player still take 8 MB beside the cache. From Android 8 the pixels are
 * native memory, and a larger heap has the room.
 */
internal fun coversShareASmallHeap(sdkInt: Int, maxHeapBytes: Long): Boolean =
    sdkInt < Build.VERSION_CODES.O && maxHeapBytes <= SMALL_HEAP_BYTES

/** Heaps of 48, 64 and 96 MB; a phone with 128 MB or more keeps Coil's cache. */
internal const val SMALL_HEAP_BYTES = 96L * 1024 * 1024

/** 4.8 MB of a 48 MB heap. */
internal const val SMALL_HEAP_COVER_CACHE_SHARE = 0.10
