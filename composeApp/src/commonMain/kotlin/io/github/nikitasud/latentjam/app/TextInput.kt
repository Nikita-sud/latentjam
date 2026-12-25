/*
 * Copyright (c) 2026 LatentJam Project
 * SPDX-License-Identifier: Apache-2.0
 */
package io.github.nikitasud.latentjam.app

/**
 * What was typed or pasted into a field of one line, on one line: a line break or a tab becomes a space. The field
 * shows one line whatever it holds, so a pasted "Road\ntrip" looked like one name and was stored, and written into
 * a tag or a file name, with its line break.
 */
internal fun String.onOneLine(): String =
    // Character for character, so that the text is as long as what was typed or pasted and the cursor stays
    // where the field put it.
    if (none { it in LINE_BREAKS }) this else map { if (it in LINE_BREAKS) ' ' else it }.joinToString("")

private const val LINE_BREAKS = "\n\r\t\u000B\u000C\u0085\u2028\u2029"

/**
 * The most a field for a name takes. The text of an open dialog is kept in the page's saved state, which Android
 * limits: a book pasted by mistake ended the app when it was left. No name is near this long.
 */
internal const val MAX_NAME_INPUT = 1_000

/** What was typed or pasted into a field for a name, cut at [MAX_NAME_INPUT] and never between the halves of a pair. */
internal fun String.withinNameLimit(): String = when {
    length <= MAX_NAME_INPUT -> this
    this[MAX_NAME_INPUT - 1].isHighSurrogate() -> take(MAX_NAME_INPUT - 1)
    else -> take(MAX_NAME_INPUT)
}

/** Whether [text] has anything to see: a name made only of spaces and zero-width characters has not. */
internal fun hasVisibleText(text: String): Boolean = text.any { !it.isWhitespace() && it !in INVISIBLE }

private const val INVISIBLE = "\u200B\u200C\u200D\u200E\u200F\u2060\uFEFF\u00AD\u115F\u1160\u3164\u2800" +
    "\u202A\u202B\u202C\u202D\u202E\u2066\u2067\u2068\u2069"

/**
 * The digits of [text] as the plain ones, in whatever script they were typed: a number pad set to Arabic or Hindi
 * gives "\u0663" and "\u0969", a Japanese one may give full-width digits, and a field that kept only 0 to 9 stayed empty
 * under it without a word. [also] names the other characters the field takes as they are.
 */
internal fun plainDigits(text: String, also: String = ""): String = buildString {
    for (char in text) {
        val digit = char.digitToIntOrNull()
        if (digit != null) append('0' + digit) else if (char in also) append(char)
    }
}

/**
 * [stem] cut to fit a file name: at most [maxChars] characters and [maxBytes] bytes of UTF-8 (a name is limited to
 * 255 bytes on both platforms, and the extension and a "(1)" still have to fit), and never between the two halves
 * of one character. Path separators and control characters are no part of a name.
 */
internal fun fileNameStem(stem: String, maxChars: Int = 100, maxBytes: Int = 180): String {
    val out = StringBuilder()
    var bytes = 0
    var index = 0
    val text = stem.trim()
    while (index < text.length && out.length < maxChars) {
        val char = text[index]
        val pair = char.isHighSurrogate() && index + 1 < text.length && text[index + 1].isLowSurrogate()
        val size = when {
            pair -> 4
            char.code < 0x80 -> 1
            char.code < 0x800 -> 2
            else -> 3
        }
        if (bytes + size > maxBytes || (pair && out.length + 2 > maxChars)) break
        when {
            pair -> out.append(char).append(text[index + 1])
            // Half of a pair with no other half is no character.
            char.isSurrogate() -> Unit
            char == '/' || char == '\\' -> out.append('-')
            char.isISOControl() -> out.append(' ')
            else -> out.append(char)
        }
        if (pair || !char.isSurrogate()) bytes += size
        index += if (pair) 2 else 1
    }
    return out.toString().trim()
}

/**
 * [text] from about [from] to about [to], moved so that the cut falls between characters: not between the halves
 * of a pair, and not in front of a mark that belongs to the letter before it (in Hindi every other character is
 * such a mark). An excerpt cut by plain offsets could begin with half an emoji or a vowel sign with no consonant.
 */
internal fun excerptBetweenCharacters(text: String, from: Int, to: Int): String {
    var start = from.coerceIn(0, text.length)
    var end = to.coerceIn(start, text.length)
    while (start < end && (text[start].isLowSurrogate() || text[start].isMark())) start++
    if (end < text.length && end > start && text[end - 1].isHighSurrogate()) end++
    while (end < text.length && text[end].isMark()) end++
    return text.substring(start, end)
}

private fun Char.isMark(): Boolean = when (category) {
    CharCategory.NON_SPACING_MARK, CharCategory.COMBINING_SPACING_MARK, CharCategory.ENCLOSING_MARK -> true
    else -> false
}
