/*
 * Copyright (c) 2026 LatentJam Project
 * SPDX-License-Identifier: Apache-2.0
 */
package io.github.nikitasud.latentjam.smart.text

import java.io.File
import kotlinx.coroutines.test.runTest
import kotlin.test.Test
import kotlin.test.assertEquals
import kotlin.test.assertFalse
import kotlin.test.assertTrue

/** A Latin-language pack entity is not the artist of a Cyrillic-titled track (an English "Sabi" for "Sabi & MIA BOYKA"). */
class ForeignEntityTest {
    private val knowledge by lazy {
        val ml = File("../../androidApp/src/main/assets/ml")
        val index = File(ml, "music_entities_250k.bin").readBytes()
        val pack = File(ml, "artist_knowledge.bin").readBytes()
        ArtistKnowledge(MusicEntityResolver { AssetBytes.of(index) }) { AssetBytes.of(pack) }
    }

    @Test
    fun theRule() {
        assertTrue(ScriptLanguage.foreignEntity("en", "Базовый минимум"))
        assertFalse(ScriptLanguage.foreignEntity("en", "Choose Your Fighter"))
        assertFalse(ScriptLanguage.foreignEntity("ru", "Базовый минимум"))
        assertFalse(ScriptLanguage.foreignEntity(null, "Базовый минимум"))
        assertFalse(ScriptLanguage.foreignEntity("instrumental", "Колыбельная"))   // not a Latin-script language
        // a Latin title with a gloss in another script keeps its entity; a mostly-Cyrillic title with a Latin word does not
        assertFalse(ScriptLanguage.foreignEntity("en", "Hanami (花見)"))
        assertFalse(ScriptLanguage.foreignEntity("en", "『鯖江市日の出』Sabae Sunrise"))
        assertTrue(ScriptLanguage.foreignEntity("en", "Пьяный DJ"))
    }

    @Test
    fun theShippedPackStillGivesSabiAnEnglishEntity() = runTest {
        // The case the rule exists for: the pack resolves the first credit "Sabi" to an English entity,
        // so a Cyrillic title credited to "Sabi & MIA BOYKA" must not take its facts.
        val language = knowledge.facts("Sabi")?.language
        assertEquals("en", language)
        assertTrue(ScriptLanguage.foreignEntity(language, "Базовый минимум"))
        assertFalse(ScriptLanguage.foreignEntity(language, "Cali Love"))
    }
}
