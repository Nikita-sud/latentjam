/*
 * Copyright (c) 2026 LatentJam Project
 * SPDX-License-Identifier: Apache-2.0
 */
package io.github.nikitasud.latentjam.app

import java.io.File
import kotlin.test.Test
import kotlin.test.assertEquals
import kotlin.test.assertTrue

/**
 * On a phone in a language the app is not translated to, the texts are the English ones but the plural form is
 * chosen by the phone's own rule: "one" is then also 21 (Serbian) or 10 (Filipino). An English "one" that
 * leaves the number out would say one where there are many.
 */
internal class EnglishPluralsTest {
    @Test
    fun anEnglishOneNamesTheNumberItsOtherNames() {
        val english = File("src/commonMain/composeResources/values/strings.xml").readText()
        val plurals = Regex("<plurals name=\"(\\w+)\">(.*?)</plurals>", RegexOption.DOT_MATCHES_ALL).findAll(english).toList()
        assertTrue(plurals.size > 20, "found ${plurals.size}")
        val silent = plurals.filter { plural ->
            val forms = Regex("<item quantity=\"(\\w+)\">(.*?)</item>").findAll(plural.groupValues[2])
                .associate { it.groupValues[1] to it.groupValues[2] }
            "%1\$d" in forms.getValue("other") && "%1\$d" !in forms.getValue("one")
        }
        assertEquals(emptyList(), silent.map { it.groupValues[1] })
    }
}
