// Copyright (c) 2026 LatentJam Project. SPDX-License-Identifier: Apache-2.0
package io.github.nikitasud.latentjam.smart

import android.app.ActivityManager
import android.content.Context
import android.media.AudioManager
import android.os.Build
import android.os.PowerManager
import android.os.Process

/** One optional worker inside the audio graph. No second model or competing track is started. */
internal object AudioHelperPolicy {
    // Leave CPU room for the existing decode workers. Below API 29 the thermal status is unavailable.
    fun capable(api: Int, arm64: Boolean, cores: Int, lowRam: Boolean): Boolean =
        api >= Build.VERSION_CODES.Q && arm64 && cores >= 6 && !lowRam

    fun allowed(thermal: Int, powerSave: Boolean, playing: Boolean, memoryLow: Boolean): Boolean =
        thermal in PowerManager.THERMAL_STATUS_NONE..PowerManager.THERMAL_STATUS_LIGHT &&
            !powerSave && !playing && !memoryLow

    fun supportedOn(context: Context): Boolean = try {
        capable(
            api = Build.VERSION.SDK_INT,
            arm64 = Process.is64Bit() && Build.SUPPORTED_64_BIT_ABIS.firstOrNull() == "arm64-v8a",
            cores = Runtime.getRuntime().availableProcessors(),
            lowRam = context.getSystemService(ActivityManager::class.java)?.isLowRamDevice != false,
        )
    } catch (_: RuntimeException) {
        false
    }

    /** Recheck while indexing, including media playback by another app. Missing signals keep the caller alone. */
    fun availableNow(context: Context): Boolean {
        if (Build.VERSION.SDK_INT < Build.VERSION_CODES.Q) return false
        return try {
            val power = context.getSystemService(PowerManager::class.java) ?: return false
            val audio = context.getSystemService(AudioManager::class.java) ?: return false
            val activity = context.getSystemService(ActivityManager::class.java) ?: return false
            val memory = ActivityManager.MemoryInfo()
            activity.getMemoryInfo(memory)
            allowed(power.currentThermalStatus, power.isPowerSaveMode, audio.isMusicActive, memory.lowMemory)
        } catch (_: RuntimeException) {
            false
        }
    }
}
