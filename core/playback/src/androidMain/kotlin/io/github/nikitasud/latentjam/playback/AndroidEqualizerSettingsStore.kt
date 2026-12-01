/* Copyright (c) 2026 LatentJam Project. SPDX-License-Identifier: Apache-2.0 */
package io.github.nikitasud.latentjam.playback

import android.content.SharedPreferences

/**
 * Keeps an unsuccessful legacy curve migration retryable, without overwriting later user edits,
 * and stores independent pre-amp gains keyed by audio output route.
 */
internal class AndroidEqualizerSettingsStore(
    private val preferences: SharedPreferences,
    private val migrateNativeCurve: () -> List<Int>?,
) {
    var migrationPending: Boolean = false
        private set
    private var routes: LinkedHashMap<String, Int> = LinkedHashMap()

    fun restore(routeKey: String = EqualizerPreampRoutes.DEFAULT_KEY): SoftwareEqualizerSettings {
        val software = preferences.getInt("software_version", 0) == 1
        val hasLegacyCurve = preferences.contains("preset") || preferences.contains("band_0")
        val migrated = if (!software && hasLegacyCurve) migrateNativeCurve() else null
        migrationPending = !software && hasLegacyCurve && migrated == null
        routes = if (preferences.contains(KEY_PREAMP_ROUTES)) {
            EqualizerPreampRoutes.decode(preferences.getString(KEY_PREAMP_ROUTES, null))
        } else {
            LinkedHashMap()
        }
        val restored = SoftwareEqualizerSettings(
            enabled = preferences.getBoolean("enabled", false),
            levels = if (software) List(10) { preferences.getInt("software_band_$it", 0) }
                else migrated ?: List(10) { 0 },
            bass = preferences.getInt("bass_boost", 0),
            preset = if (software) preferences.getInt("software_preset", -1).takeIf { it >= 0 } else null,
            preamp = routes[routeKey] ?: 0,
        ).sanitized()
        // A failed probe must never publish a successful migration marker or a flat replacement.
        // Already migrated settings need no write on startup.
        if (!software && !migrationPending) persist(restored)
        return restored
    }

    fun preampForRoute(routeKey: String): Int = routes[routeKey] ?: 0

    fun persistPreamp(routeKey: String, millibels: Int): Int {
        val updated = EqualizerPreampRoutes.updated(routes, routeKey, millibels)
        routes = updated
        preferences.edit().apply {
            putString(KEY_PREAMP_ROUTES, EqualizerPreampRoutes.encode(updated))
        }.apply()
        return updated[routeKey] ?: 0
    }

    fun persist(value: SoftwareEqualizerSettings, replaceCurve: Boolean = false) {
        val commitCurve = !migrationPending || replaceCurve
        preferences.edit().apply {
            putBoolean("enabled", value.enabled)
            putInt("bass_boost", value.bass)
            if (commitCurve) {
                putInt("software_version", 1)
                putInt("software_preset", value.preset ?: -1)
                value.levels.forEachIndexed { index, level -> putInt("software_band_$index", level) }
            }
        }.apply()
        // Enable/bass changes retain the legacy bands for a later retry. An explicit band edit,
        // preset or reset intentionally replaces that curve and must win over future migration.
        if (commitCurve) migrationPending = false
    }

    private companion object {
        const val KEY_PREAMP_ROUTES = "preamp_routes"
    }
}
