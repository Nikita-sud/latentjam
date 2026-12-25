/*
 * Copyright (c) 2026 LatentJam Project
 * SPDX-License-Identifier: Apache-2.0
 */
package io.github.nikitasud.latentjam.app

import java.io.File
import kotlin.test.Test
import kotlin.test.assertEquals
import kotlin.test.assertTrue

/** A number and the words beside it agree in every language, whatever the number. */
internal class PluralFormsTest {
    private val folders = File("src/commonMain/composeResources").listFiles { file -> file.name.startsWith("values") }
        .orEmpty().associate { folder ->
            folder.name to folder.listFiles { file -> file.extension == "xml" }.orEmpty().joinToString("\n") { it.readText() }
        }

    /** The CLDR categories a language's whole numbers fall in, short of the millions that Romance languages single out. */
    private fun categoriesOf(folder: String): Set<String> = when (folder.removePrefix("values").removePrefix("-").substringBefore("-")) {
        "ar" -> setOf("zero", "one", "two", "few", "many", "other")
        "he", "iw" -> setOf("one", "two", "other")
        "pl", "ru", "uk" -> setOf("one", "few", "many", "other")
        "ro" -> setOf("one", "few", "other")
        "id", "in", "ja", "ko", "zh" -> setOf("other")
        else -> setOf("one", "other")
    }

    private fun formsOf(folder: String, key: String): Map<String, String> {
        val plural = Regex("<plurals name=\"$key\">(.*?)</plurals>", RegexOption.DOT_MATCHES_ALL).find(folders.getValue(folder))
        return Regex("<item quantity=\"(\\w+)\">(.*?)</item>").findAll(plural?.groupValues?.get(1).orEmpty())
            .associate { it.groupValues[1] to it.groupValues[2] }
    }

    @Test
    fun everyPluralHasEveryFormItsLanguageNeeds() {
        assertEquals(22, folders.size)
        val lacking = folders.flatMap { (folder, text) ->
            Regex("<plurals name=\"(\\w+)\">").findAll(text).map { it.groupValues[1] }.mapNotNull { key ->
                (categoriesOf(folder) - formsOf(folder, key).keys).takeIf { it.isNotEmpty() }?.let { "$folder/$key: $it" }
            }
        }
        assertEquals(emptyList(), lacking)
    }

    @Test
    fun theOtherCopyAndTheUnmatchedSongAreCountedInEveryLanguage() {
        for (key in listOf("duplicates_merge_confirm_body", "backup_import_success_unmatched")) {
            for (folder in folders.keys) assertEquals(categoriesOf(folder), formsOf(folder, key).keys, "$folder/$key")
            for (folder in listOf("", "-de", "-es", "-fr", "-he", "-hi", "-it", "-pl", "-pt", "-pt-rBR", "-ro")) {
                val forms = formsOf("values$folder", key)
                assertTrue(forms["one"] != forms["other"], "values$folder/$key says the same of one and of many")
            }
        }
        assertTrue("The other copy" in formsOf("values", "duplicates_merge_confirm_body").getValue("one"))
        for (folder in listOf("values-ru", "values-uk")) {
            val forms = formsOf(folder, "backup_import_success_unmatched")
            assertEquals(3, setOf(forms["one"], forms["few"], forms["many"]).size, folder)
        }
        for (key in listOf("duplicates_merge_confirm_body", "backup_import_success_unmatched")) {
            assertTrue("%1\$d de " in formsOf("values-ro", key).getValue("other"), key)
        }
    }

    /** A text with several numbers cannot follow them all, so where the words would change it lists the numbers after them. */
    @Test
    fun aTextWithSeveralNumbersPutsNoInflectedWordAfterOne() {
        fun text(folder: String, key: String) =
            Regex("<string name=\"$key\">(.*?)</string>").find(folders.getValue(folder))!!.groupValues[1]
        val inflected = Regex("(?<!: )%\\d\\\$d")
        for (language in listOf("es", "it", "pt", "pt-rBR", "hi", "ro", "ru", "uk", "pl", "he", "iw")) {
            assertEquals(emptyList(), inflected.findAll(text("values-$language", "library_import_partial")).map { it.value }.toList(), language)
        }
        for (language in listOf("ro", "ru", "uk", "fr", "hi", "ar")) {
            val saved = text("values-$language", "tags_saved_partly")
            assertTrue(Regex("(?<=: )%").containsMatchIn(saved) && Regex("%[12]\\\$d\$").containsMatchIn(saved), saved)
        }
        // Romanian says "20 de grupuri" and "30 de zile", but "7 zile": only a plural can say both.
        val counted = Regex("%\\d\\\$[ds] (zile|grupuri)")
        assertEquals(emptyList(), folders.getValue("values-ro").lines().filter { "<string " in it && counted.containsMatchIn(it) })
    }
}
