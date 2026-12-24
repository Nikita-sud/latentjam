/*
 * Copyright (c) 2026 LatentJam Project
 * SPDX-License-Identifier: Apache-2.0
 */
package io.github.nikitasud.latentjam.library

import io.github.nikitasud.latentjam.smart.text.UnicodeForm
import io.github.nikitasud.latentjam.smart.text.normalizeUnicode

/**
 * A name as it is filed in an alphabetical list: a Latin letter that carries a mark counts as the letter under it
 * ("Élan" with the E's, "Ștefan" with the S's, "Łódź" with the L's), and the Russian "ё" as "е". Compared by code
 * unit, as the lists are, such names all came after "Z" and after "я", each under a letter of its own.
 *
 * This is not a language's collation. A letter that is a letter of its own in its alphabet is left alone where
 * folding would misfile it ("й" follows "и" already, and stays there), and the lists make no difference between
 * the alphabets that put "ö" after "o" and those that put it after "z". Names with the same folded form are told
 * apart by their own spelling ([SongSorting.sortKey]).
 */
internal object AlphabetFold {

    /**
     * [text] with each letter in one piece. A file name that came from a Mac or an iPhone has "й" as "и" and a mark,
     * "が" as "か" and a mark, and a Korean syllable as its separate letters. The same instance when no character of
     * it can belong to the one before, which is nearly every name.
     */
    fun compose(text: String): String =
        if (text.any { joinsPrevious(it) }) normalizeUnicode(text, UnicodeForm.NFC) else text

    /**
     * Whether [ch] can be a part of the letter before it: a mark of the Latin, Greek and Cyrillic alphabets, an Arabic
     * hamza or madda, a Korean vowel or final consonant, or a Japanese voicing mark.
     */
    fun joinsPrevious(ch: Char): Boolean {
        val code = ch.code
        return code >= FIRST_MARK &&
            (code in MARKS || code in 0x653..0x655 || code in 0x1161..0x11C2 || code == 0x3099 || code == 0x309A)
    }

    /** [text] folded; the same instance when nothing in it folds, which is nearly every name. */
    fun fold(text: String): String {
        var plain = 0
        while (plain < text.length && text[plain].code < MICRO) plain++
        if (plain == text.length) return text
        val out = StringBuilder(text.length + 2)
        var changed = false
        for (ch in text) {
            val folded = foldOf(ch, out)
            if (folded == null) {
                out.append(ch)
            } else {
                out.append(folded)
                changed = true
            }
        }
        return if (changed) out.toString() else text
    }

    /** What [ch] becomes after the letters already in [before]; null when it stays itself. */
    private fun foldOf(ch: Char, before: CharSequence): String? {
        val code = ch.code
        return when {
            // The micro sign of "µ-Ziq": below the letters of the table, and upper-cased it is the Greek capital mu,
            // which filed the name after Z under a header that only looks like M.
            code == MICRO -> "m"
            code < FIRST -> null
            code <= LATIN_END -> LATIN[code - FIRST].takeIf { it != KEEP }?.toString() ?: LETTERS[ch]
            code in MARKS -> {
                // A mark written as a character of its own, after the letter it belongs to.
                val base = before.lastOrNull() ?: return null
                when {
                    base in 'a'..'z' || base in 'A'..'Z' -> ""
                    code == DIAERESIS && (base == 'е' || base == 'Е') -> ""
                    else -> null
                }
            }
            ch == 'ё' -> "е"
            ch == 'Ё' -> "Е"
            code in ADDITIONAL_START..ADDITIONAL_END -> ADDITIONAL[code - ADDITIONAL_START].takeIf { it != KEEP }?.toString()
            else -> null
        }
    }

    private const val FIRST = 0xC0
    private const val MICRO = 0xB5
    private const val LATIN_END = 0x24F
    private const val ADDITIONAL_START = 0x1E00
    private const val ADDITIONAL_END = 0x1EFF
    private const val FIRST_MARK = 0x300
    private val MARKS = FIRST_MARK..0x36F
    private const val DIAERESIS = 0x308
    private const val KEEP = ' '

    /**
     * U+00C0..U+024F (Latin-1 letters, Latin Extended-A and -B): for each, the ASCII letter Unicode's canonical
     * decomposition begins with, a space where it has none. Generated from the Unicode data, not written by hand.
     */
    private const val LATIN: String =
        "AAAAAA CEEEEIIII NOOOOO  UUUUY  aaaaaa ceeeeiiii nooooo  uuuuy yAaAaAaCcCcCcCcDd  EeEeEeEeEeGgGgGgGg" +
        "Hh  IiIiIiIiI   JjKk LlLlLl    NnNnNn   OoOoOo  RrRrRrSsSsSsSsTtTt  UuUuUuUuUuUuWwYyYZzZzZz         " +
        "                        Oo             Uu                            AaIiOoUuUuUuUuUu AaAa    GgKkOo" +
        "Oo  j   Gg  NnAa    AaAaEeEeIiIiOoOoRrRrUuUuSsTt  Hh      AaEeOoOoOoOoYy                            "

    /** U+1E00..U+1EFF (Latin Extended Additional: Vietnamese, among others), the same. */
    private const val ADDITIONAL: String =
        "AaBbBbBbCcDdDdDdDdDdEeEeEeEeEeFfGgHhHhHhHhHhIiIiKkKkKkLlLlLlLlMmMmMmNnNnNnNnOoOoOoOoPpPpRrRrRrRrSsSs" +
        "SsSsSsTtTtTtTtUuUuUuUuUuVvVvWwWwWwWwWwXxXxYyZzZzZzhtwy      AaAaAaAaAaAaAaAaAaAaAaAaEeEeEeEeEeEeEeEe" +
        "IiIiOoOoOoOoOoOoOoOoOoOoOoOoUuUuUuUuUuUuUuYyYyYyYy      "

    /** Letters whose decomposition begins with no plain letter that are still filed under plain ones. */
    private val LETTERS: Map<Char, String> = mapOf(
        'Æ' to "AE", 'æ' to "ae", 'Œ' to "OE", 'œ' to "oe", 'Ø' to "O", 'ø' to "o", 'Ł' to "L", 'ł' to "l",
        'Đ' to "D", 'đ' to "d", 'Ð' to "D", 'ð' to "d", 'Þ' to "Th", 'þ' to "th", 'ß' to "ss", 'ı' to "i",
        'Ħ' to "H", 'ħ' to "h", 'Ŧ' to "T", 'ŧ' to "t", 'Ĳ' to "IJ", 'ĳ' to "ij", 'Ŋ' to "N", 'ŋ' to "n",
        'ſ' to "s", 'Ŀ' to "L", 'ŀ' to "l",
        'Ǽ' to "AE", 'ǽ' to "ae", 'Ǣ' to "AE", 'ǣ' to "ae", 'Ǿ' to "O", 'ǿ' to "o",
    )
}
