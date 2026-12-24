/*
 * Copyright (c) 2026 LatentJam Project
 * SPDX-License-Identifier: Apache-2.0
 */
package io.github.nikitasud.latentjam.smart.text

/**
 * Script-folding for lexical search. Applied identically to candidate names (index side) and to the
 * query (query side) so a Latin-keyboard query can reach non-Latin metadata that a substring matcher
 * would otherwise miss.
 *
 * Two folds, in order:
 * 1. NFD diacritic strip — Latin accents decompose to base + combining mark, the marks (Unicode
 *    `Mn`) are dropped (`Guță` → `guta`). ASCII punctuation is dropped too, spaces preserved.
 * 2. Cyrillic → Latin transliteration — canonical decomposition has no mapping for Cyrillic base
 *    letters, so a Latin query (`kino`, `gurtskaya`) never reached a Cyrillic name (`Кино`,
 *    `Гурцкая`). A fixed romanization table bridges it — the single biggest recall gain measured for
 *    this library, and one embeddings cannot cross at all.
 *
 * Non-Latin, non-Cyrillic scripts pass through untouched (their marks too, see [isAccent]): Japanese kana/kanji have no romanization
 * here, so a romaji query still won't reach `初音ミク` — a separate kana romanizer is out of scope.
 *
 * The NFD seam ([nfdNormalize]) decomposes `й` to `и` + combining breve exactly as the reference's
 * NFKD did, so the breve is stripped and `Цой` folds to `tsoi` (not `tsoy`).
 */
public object SearchFold {

    /**
     * Fold [text] to a lowercase, diacritic-free, Cyrillic-transliterated form for substring
     * comparison. Idempotent for already-ASCII lowercase input.
     */
    public fun fold(text: String): String {
        val lowered = text.lowercase()
        val decomposed = nfdNormalize(lowered)
        val stripped = StringBuilder(decomposed.length)
        for (ch in decomposed) {
            if (isAccent(ch.code)) continue
            if (isAsciiPunctuation(ch)) continue
            // Tatweel only stretches an Arabic word across a line; it is no letter of it.
            if (ch == '\u0640') continue
            // A sigma at the end of a word is written ς, and lowercasing capitals writes it too: a search typed up to a
            // sigma in the middle of the word ("ΜΟΥΣ" for "Μουσική") would not find it.
            if (ch == 'ς') {
                stripped.append('σ')
                continue
            }
            val plain = LATIN_FOLD[ch]
            if (plain != null) stripped.append(plain) else stripped.append(ch)
        }
        if (stripped.none { it in CYRILLIC_RANGE }) return collapsePh(stripped.toString())
        val out = StringBuilder(stripped.length)
        for (ch in stripped) {
            val mapped = CYRILLIC_TRANSLIT[ch]
            if (mapped != null) out.append(mapped) else out.append(ch)
        }
        return collapsePh(out.toString())
    }

    /**
     * "ph" and "f" are one sound, and the fold's Cyrillic side already commits to it: ф→f. A
     * Latin "Phonk" must land on the same form the query «фонк» lands on, or the genre the
     * listener literally named only ever fuzzy-matches — tied with Funk AND Folk, both one edit
     * away (the reported polka-in-the-phonk-results failure). Applied symmetrically to index
     * and query, so it can never create a one-sided mismatch.
     */
    private fun collapsePh(value: String): String =
        if (value.contains("ph")) value.replace("ph", "f") else value

    /**
     * Latin letters that are a letter and its mark in one, with no decomposition to strip the mark from. Without
     * this the dotless ı of Turkish stayed while its capital I folded to i, so "ışık" did not find "Işık"; and
     * "MØ", "Łódź" and "Straße" were reached only by typing those letters.
     */
    private val LATIN_FOLD = mapOf(
        'ı' to "i", 'ø' to "o", 'ł' to "l", 'đ' to "d", 'ð' to "d", 'þ' to "th", 'ß' to "ss", 'æ' to "ae", 'œ' to "oe",
    )

    /**
     * A combining mark that only decorates its letter: the accents of Latin, Greek and Cyrillic, Hebrew points,
     * Arabic vowel marks, and variation selectors. Marks elsewhere are letters of their script and stay: the kana
     * voicing marks NFD splits off (ガ is カ + U+3099; dropped, "glass" read "crow") and the vowel signs and viramas
     * of the Indic scripts and Thai, without which a word is its bare consonants.
     */
    private fun isAccent(codePoint: Int): Boolean =
        isNonSpacingMark(codePoint) && ACCENT_BLOCKS.any { codePoint in it }

    private val ACCENT_BLOCKS = listOf(
        0x0300..0x036F, // Combining Diacritical Marks
        0x0483..0x0489, // Cyrillic
        0x0591..0x05C7, // Hebrew
        0x0610..0x061A, 0x064B..0x065F, 0x0670..0x0670, 0x06D6..0x06ED, // Arabic
        0x1AB0..0x1AFF, 0x1DC0..0x1DFF, 0x20D0..0x20FF, // Combining Diacritical Marks Extended, Supplement, for Symbols
        0xFE00..0xFE0F, 0xFE20..0xFE2F, // Variation Selectors, Combining Half Marks
        // The nuktas of the Indic scripts: a dot that marks a borrowed sound and is left out as often as written
        // ("ज़िंदगी" and "जिंदगी"), so it folds away like an accent while the vowel signs beside it stay.
        0x093C..0x093C, 0x09BC..0x09BC, 0x0A3C..0x0A3C, 0x0ABC..0x0ABC, 0x0B3C..0x0B3C, 0x0CBC..0x0CBC,
    )

    /** ASCII punctuation, matching the reference's `\p{Punct}` (POSIX/ASCII) strip. */
    private fun isAsciiPunctuation(ch: Char): Boolean =
        (ch.code < 128 && !ch.isLetterOrDigit() && !ch.isWhitespace()) ||
            // The typographic apostrophe family strips exactly like the ASCII one. Left as
            // ordinary characters they became SPACES downstream, and "Can\u2019t" tokenized to
            // ["can", "t"] — the orphan "t" then fuzzy-matched every query starting with t.
            ch == '\u2018' || ch == '\u2019' || ch == '\u02BC' ||
            // The typographic hyphens a tagger writes ("Wu\u2010Tang", "a\u2011ha") are the ASCII one to whoever types.
            ch == '\u2010' || ch == '\u2011'

    private val CYRILLIC_RANGE = 'Ѐ'..'ӿ'

    /**
     * Lowercase Russian/Ukrainian romanization (BGN/PCGN-ish). Digraphs (`ц`→`ts`, `я`→`ya`) are
     * why the table maps to String, not Char. Hard/soft signs fold to nothing. Applied after
     * `lowercase()`, so only lowercase keys are needed.
     */
    private val CYRILLIC_TRANSLIT: Map<Char, String> =
        mapOf(
            'а' to "a",
            'б' to "b",
            'в' to "v",
            'г' to "g",
            'ґ' to "g",
            'д' to "d",
            'е' to "e",
            'ё' to "e",
            'є' to "ye",
            'ж' to "zh",
            'з' to "z",
            'и' to "i",
            'і' to "i",
            'ї' to "yi",
            'й' to "y",
            'к' to "k",
            'л' to "l",
            'м' to "m",
            'н' to "n",
            'о' to "o",
            'п' to "p",
            'р' to "r",
            'с' to "s",
            'т' to "t",
            'у' to "u",
            'ф' to "f",
            'х' to "kh",
            'ц' to "ts",
            'ч' to "ch",
            'ш' to "sh",
            'щ' to "shch",
            'ъ' to "",
            'ы' to "y",
            'ь' to "",
            'э' to "e",
            'ю' to "yu",
            'я' to "ya",
        )
}
