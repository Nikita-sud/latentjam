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
 * unit, as the lists are, such names all came after "Z" and after "я", each under a letter of its own. So do the
 * accented letters of Greek and the dotted ones of Hindi ("ज़" with the "ज"'s).
 *
 * This is not a language's collation. A letter that is a letter of its own in its alphabet is not folded: it keeps
 * its own header, and where its code unit misfiles it, [placed] moves it. "й" follows "и" already and stays there;
 * "ї" stood after "я". A letter that two alphabets put in different places ("ә", "қ", the Arabic "آ") is left where
 * its code unit puts it. The lists make no difference between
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

    /**
     * [text], lower-cased and folded, with each letter that its code unit misfiles written as the letter it follows in
     * its alphabet and [AFTER]: behind every name that goes on from that letter, before the next letter. For comparing
     * only: a header is read from the name before this. The same instance when it holds no such letter.
     */
    fun placed(text: String): String {
        if (text.none { placeOf(it) != null }) return text
        val out = StringBuilder(text.length + 8)
        for (ch in text) {
            val place = placeOf(ch)
            if (place == null) out.append(ch) else out.append(place)
        }
        return out.toString()
    }

    /**
     * Where [ch] is filed when not by its code unit. Letters of different alphabets that follow one letter are told
     * apart by a last character, so that each keeps a run of its own under its own header.
     */
    private fun placeOf(ch: Char): String? = when (ch) {
        // Ukrainian and Belarusian. "й" is above every key that begins with "и", so "і" and "ї" come before it.
        'ґ' -> "г$AFTER"
        'є' -> "е$AFTER"
        'і' -> "и$AFTER\u0001"
        'ї' -> "и$AFTER\u0002"
        'ў' -> "у$AFTER\u0001"
        // Serbian and Macedonian.
        'ђ' -> "д$AFTER\u0001"
        'ѓ' -> "д$AFTER\u0002"
        'ѕ' -> "з$AFTER"
        'ј' -> "и$AFTER\u0003"
        'љ' -> "л$AFTER"
        'њ' -> "н$AFTER\u0001"
        'ћ' -> "т$AFTER\u0001"
        'ќ' -> "т$AFTER\u0002"
        'џ' -> "ч$AFTER"
        // Kazakh, Kyrgyz, Tatar, Bashkir and Mongolian, where they agree.
        'ң' -> "н$AFTER\u0002"
        'ө' -> "о$AFTER"
        'ұ' -> "у$AFTER\u0002"
        'ү' -> "у$AFTER\u0003"
        // Persian, Urdu and Kurdish letters among the Arabic ones.
        'پ' -> "ب$AFTER"
        'ٹ' -> "ت$AFTER"
        'چ' -> "ج$AFTER"
        'ڈ' -> "د$AFTER"
        'ڑ' -> "ر$AFTER"
        'ژ' -> "ز$AFTER"
        'ڤ' -> "ف$AFTER"
        'ک' -> "ك$AFTER\u0001"
        'گ' -> "ك$AFTER\u0002"
        'ں' -> "ن$AFTER"
        else -> null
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
            ch == 'ѐ' -> "е"
            ch == 'ѝ' -> "и"
            code in GREEK_START..GREEK_END -> greekOf(ch)
            code in DEVANAGARI_START..DEVANAGARI_END -> devanagariOf(ch, before)
            code in ADDITIONAL_START..ADDITIONAL_END -> ADDITIONAL[code - ADDITIONAL_START].takeIf { it != KEEP }?.toString()
            code in GREEK_EXTENDED_START..GREEK_EXTENDED_END ->
                GREEK_EXTENDED[code - GREEK_EXTENDED_START].takeIf { it != KEEP }?.toString()
            else -> null
        }
    }

    /** The small Greek letters with a tonos or a dialytika; [fold] is given lower-cased names. */
    private fun greekOf(ch: Char): String? = when (ch) {
        'ά' -> "α"
        'έ' -> "ε"
        'ή' -> "η"
        'ί', 'ϊ', 'ΐ' -> "ι"
        'ό' -> "ο"
        'ύ', 'ϋ', 'ΰ' -> "υ"
        'ώ' -> "ω"
        else -> null
    }

    /**
     * A Devanagari letter with a nukta, the dot under it, is the letter: in one character (written here by number,
     * because Unicode's composed form of most of them is the two characters) or with the dot after it.
     */
    private fun devanagariOf(ch: Char, before: CharSequence): String? = when (ch) {
        '\u0929' -> "न"
        '\u0931' -> "र"
        '\u0934' -> "ळ"
        '\u0958' -> "क"
        '\u0959' -> "ख"
        '\u095A' -> "ग"
        '\u095B' -> "ज"
        '\u095C' -> "ड"
        '\u095D' -> "ढ"
        '\u095E' -> "फ"
        '\u095F' -> "य"
        '\u093C' -> if (before.lastOrNull() in 'क'..'ह') "" else null
        else -> null
    }

    /** Above every character a name can go on with (it is no character itself), and not a whole key as U+FFFF is. */
    private const val AFTER = '\uFFFE'
    private const val FIRST = 0xC0
    private const val MICRO = 0xB5
    private const val LATIN_END = 0x24F
    private const val ADDITIONAL_START = 0x1E00
    private const val ADDITIONAL_END = 0x1EFF
    private const val GREEK_START = 0x370
    private const val GREEK_END = 0x3FF
    private const val GREEK_EXTENDED_START = 0x1F00
    private const val GREEK_EXTENDED_END = 0x1FFF
    private const val DEVANAGARI_START = 0x900
    private const val DEVANAGARI_END = 0x97F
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

    /** U+1F00..U+1FFF (Greek Extended: Greek written with all its old accents), the same with the Greek letters. */
    private const val GREEK_EXTENDED: String =
        "ααααααααΑΑΑΑΑΑΑΑεεεεεε  ΕΕΕΕΕΕ  ηηηηηηηηΗΗΗΗΗΗΗΗιιιιιιιιΙΙΙΙΙΙΙΙοοοοοο  ΟΟΟΟΟΟ  υυυυυυυυ Υ Υ Υ Υωωωω" +
        "ωωωωΩΩΩΩΩΩΩΩααεεηηιιοουυωω  ααααααααΑΑΑΑΑΑΑΑηηηηηηηηΗΗΗΗΗΗΗΗωωωωωωωωΩΩΩΩΩΩΩΩααααα ααΑΑΑΑΑ ι   ηηη ηη" +
        "ΕΕΗΗΗ   ιιιι  ιιΙΙΙΙ    υυυυρρυυΥΥΥΥΡ     ωωω ωωΟΟΩΩΩ   "

    /** Letters whose decomposition begins with no plain letter that are still filed under plain ones. */
    private val LETTERS: Map<Char, String> = mapOf(
        'Æ' to "AE", 'æ' to "ae", 'Œ' to "OE", 'œ' to "oe", 'Ø' to "O", 'ø' to "o", 'Ł' to "L", 'ł' to "l",
        'Đ' to "D", 'đ' to "d", 'Ð' to "D", 'ð' to "d", 'Þ' to "Th", 'þ' to "th", 'ß' to "ss", 'ı' to "i",
        'Ħ' to "H", 'ħ' to "h", 'Ŧ' to "T", 'ŧ' to "t", 'Ĳ' to "IJ", 'ĳ' to "ij", 'Ŋ' to "N", 'ŋ' to "n",
        'ſ' to "s", 'Ŀ' to "L", 'ŀ' to "l",
        'Ǽ' to "AE", 'ǽ' to "ae", 'Ǣ' to "AE", 'ǣ' to "ae", 'Ǿ' to "O", 'ǿ' to "o",
    )
}
