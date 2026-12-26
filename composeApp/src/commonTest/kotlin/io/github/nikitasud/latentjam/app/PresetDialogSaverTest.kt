/*
 * Copyright (c) 2026 LatentJam Project
 * SPDX-License-Identifier: Apache-2.0
 */
package io.github.nikitasud.latentjam.app

import androidx.compose.runtime.saveable.SaverScope
import kotlin.test.Test
import kotlin.test.assertEquals

class PresetDialogSaverTest {
    @Test
    fun theOpenDialogComesBackWithARebuiltScreen() {
        val anything = SaverScope { true }
        for (shown in listOf(null, PresetDialog.Save, PresetDialog.Rename("Bass"), PresetDialog.Delete("Bass"))) {
            val saved = with(PresetDialogSaver) { anything.save(shown) }
            assertEquals(shown, PresetDialogSaver.restore(checkNotNull(saved)))
        }
    }
}
