/*
 * Copyright (c) 2026 LatentJam Project
 * SPDX-License-Identifier: Apache-2.0
 */
package io.github.nikitasud.latentjam.app

import io.github.nikitasud.latentjam.smart.cluster.LibraryLayout
import io.github.nikitasud.latentjam.smart.cluster.LibraryVectorSource

/**
 * Whether the Map refreshes small library changes instead of rebuilding them.
 * On since 0.9.3 (device checks passed; the owner accepted the identity trade). The debug switches below stay
 * for builds that need it on without the default: Android `adb shell run-as <pkg>
 * touch files/map_refresh_enabled`; iOS the `map_refresh_enabled` user default (e.g. the launch
 * argument `-map_refresh_enabled YES`).
 */
internal object MapRefreshFlag {
    const val DEFAULT: Boolean = true

    val enabled: Boolean get() = DEFAULT || mapRefreshOverride()

    /** Region memberships keep their original hashes and snapshot keys across coordinate changes. */
    fun inputVersion(source: LibraryVectorSource, dim: Int): String =
        "${LibraryLayout.regionVersion}|$source|$dim|refresh-v2"

    /** PCA basis, reduced rows and neighbours must change with the rendered coordinates. */
    fun layoutInputVersion(source: LibraryVectorSource, dim: Int): String =
        "${LibraryLayout.cacheVersion}|$source|$dim|refresh-v2"
}

/**
 * Whether the Map's regions keep their identity across rebuilds (plan piece 4). It follows [MapRefreshFlag]: turning
 * the refresh on turns identity on, and identity alone can be switched off ([regionIdentityOffOverride]). The owner
 * accepted the frozen check's purity trade (26 October 2026).
 */
internal object RegionIdentityFlag {
    fun enabled(refreshEnabled: Boolean = MapRefreshFlag.enabled, switchedOff: Boolean = regionIdentityOffOverride()): Boolean =
        refreshEnabled && !switchedOff

    val enabled: Boolean get() = enabled()
}

/** Platform debug override for [MapRefreshFlag]; false in release builds. */
internal expect fun mapRefreshOverride(): Boolean

/** Platform debug switch that turns [RegionIdentityFlag] off alone; false in release builds. */
internal expect fun regionIdentityOffOverride(): Boolean
