/*
 * Copyright (c) 2026 LatentJam Project
 * SPDX-License-Identifier: Apache-2.0
 */
package io.github.nikitasud.latentjam.app

import io.github.nikitasud.latentjam.smart.cluster.LibraryLayout
import io.github.nikitasud.latentjam.smart.cluster.LibraryVectorSource
import kotlin.test.Test
import kotlin.test.assertEquals
import kotlin.test.assertNotEquals
import kotlin.test.assertFalse
import kotlin.test.assertTrue

/** Region identity follows the refresh switch and can be turned off alone (owner decision, 26 October 2026). */
class RegionIdentityFlagTest {
    @Test fun `projection refresh changes its key without invalidating stored region identities`() {
        val source = LibraryVectorSource.AUDIO_AND_METADATA
        val regions = MapRefreshFlag.inputVersion(source, 768)
        val layout = MapRefreshFlag.layoutInputVersion(source, 768)
        assertNotEquals(regions, layout)
        if (!LibraryLayout.experimentalBackend) {
            assertEquals("tsne-p20-pca50-v2|AUDIO_AND_METADATA|768|refresh-v2", regions)
            assertEquals("tsne-p20-pca50-t55-v3|AUDIO_AND_METADATA|768|refresh-v2", layout)
        }
    }

    @Test fun `identity follows the refresh switch`() {
        assertTrue(RegionIdentityFlag.enabled(refreshEnabled = true, switchedOff = false))
        assertFalse(RegionIdentityFlag.enabled(refreshEnabled = false, switchedOff = false))
    }

    @Test fun `identity can be switched off alone`() {
        assertFalse(RegionIdentityFlag.enabled(refreshEnabled = true, switchedOff = true))
    }

    @Test fun `switching identity off never turns it on without the refresh`() {
        assertFalse(RegionIdentityFlag.enabled(refreshEnabled = false, switchedOff = true))
    }

    @Test fun `both are on by default since 0_9_3`() {
        assertTrue(MapRefreshFlag.DEFAULT)
    }
}
