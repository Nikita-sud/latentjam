/*
 * Copyright (c) 2026 LatentJam Project
 * SPDX-License-Identifier: Apache-2.0
 */
package io.github.nikitasud.latentjam.smart.text

/**
 * Script-based language guards: detects non-Latin script runs on titles and guards against
 * false-positive Latin artist matches on non-Latin track titles.
 */
internal object ScriptLanguage {
    private val PACK_LANGS = listOf(
        "en", "ru", "ro", "uk", "ja", "ko", "zh", "es", "pt", "fr", "de", "it", "tr", "pl", "ar", "hi", "kk", "be", "sr", "hr",
        "bg", "el", "he", "fa", "nl", "sv", "fi", "no", "da", "cs", "hu", "id", "th", "vi", "tl", "ka", "hy", "az", "uz", "la",
        "instrumental",
    )
    private val GROUP = mapOf(
        "ru" to "cyr", "uk" to "cyr", "kk" to "cyr", "be" to "cyr", "sr" to "cyr", "bg" to "cyr", "ja" to "jpn", "ko" to "kor",
        "zh" to "han", "el" to "grk", "ar" to "ara", "fa" to "ara", "he" to "heb", "hi" to "dev", "th" to "tha", "ka" to "geo",
        "hy" to "arm",
    )

    /** Kana before Han, so Japanese wins over Chinese. */
    private val SCRIPTS: List<Pair<String, (Char) -> Boolean>> = listOf(
        "jpn" to { c -> c in '぀'..'ヿ' },
        "kor" to { c -> c in '가'..'힯' || c in 'ᄀ'..'ᇿ' },
        "han" to { c -> c in '一'..'鿿' },
        "cyr" to { c -> c in 'Ѐ'..'ӿ' },
        "grk" to { c -> c in 'Ͱ'..'Ͽ' },
        "ara" to { c -> c in '؀'..'ۿ' },
        "heb" to { c -> c in '֐'..'׿' },
        "dev" to { c -> c in 'ऀ'..'ॿ' },
        "tha" to { c -> c in '฀'..'๿' },
        "geo" to { c -> c in 'Ⴀ'..'ჿ' },
        "arm" to { c -> c in '԰'..'֏' },
    )

    private val LATIN_LANGS = setOf(
        "en", "ro", "es", "pt", "fr", "de", "it", "tr", "pl", "hr", "nl", "sv", "fi", "no", "da", "cs", "hu", "id", "vi", "tl",
        "az", "uz", "la",
    )

    private fun latinLetter(c: Char) = c in 'A'..'Z' || c in 'a'..'z' || c in '\u00c0'..'\u024f'

    fun foreignEntity(language: String?, title: String?): Boolean {
        if (language == null || title == null) return false
        if (group(language) != "lat") return false
        val other = title.count { c -> SCRIPTS.any { it.second(c) } }
        return other > 0 && other > title.count(::latinLetter)
    }

    private fun group(code: String): String? {
        if (code.startsWith("script:")) return code.removePrefix("script:")
        val pack = code.toIntOrNull()?.let { PACK_LANGS.getOrNull(it - 1) } ?: code
        return GROUP[pack] ?: if (pack in LATIN_LANGS) "lat" else null
    }
}
