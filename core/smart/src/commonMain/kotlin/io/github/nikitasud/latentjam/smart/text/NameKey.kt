/*
 * Copyright (c) 2026 LatentJam Project
 * SPDX-License-Identifier: Apache-2.0
 */
package io.github.nikitasud.latentjam.smart.text

/**
 * What an artist's, a genre's or an album's name is compared by: its case, its spacing, invisible formatting and the
 * way its marks are written set aside ("é" as one character or as "e" and a mark, as names that came from macOS file
 * names have it). Null for a name with nothing to read. Never shown: a name is shown as it is tagged.
 *
 * The case is folded before the marks are composed, so that a key read again gives itself (a capital J with a caron
 * has no character of its own, a small one has).
 */
public fun nameKey(name: String?): String? {
    if (name == null) return null
    // Nearly every name needs its case folded and nothing else; this pass finds that out without allocating.
    if (isPlainName(name)) return name.lowercase()
    val folded = name
        .filterNot { it == '\u200B' || it == '\u200C' || it == '\u200D' || it == '\uFEFF' }
        .trim()
        .collapseSpaces()
        .lowercase()
    return normalizeUnicode(folded, UnicodeForm.NFC).takeIf { it.isNotEmpty() }
}

/** Whether two spellings name one artist, genre or album: by [nameKey], or by case alone as [String.equals] folds it. */
public fun isSameName(a: String, b: String): Boolean = a.equals(b, ignoreCase = true) || nameKey(a) == nameKey(b)

/** Whether [name] is already single-spaced, trimmed and composed, by characters that are each known to be. */
private fun isPlainName(name: String): Boolean {
    var afterSpace = true
    for (c in name) {
        if (c == ' ') {
            if (afterSpace) return false
            afterSpace = true
        } else {
            if (!isComposedLetter(c)) return false
            afterSpace = false
        }
    }
    return !afterSpace
}

/**
 * Characters that are no space, stand as they are in NFC whatever is beside them, and are never a mark on the one
 * before: printable ASCII, the Latin letters up to the combining marks, Cyrillic, kana, Chinese characters and Korean
 * syllables. Anything else takes the long way in [nameKey], which gives the same key.
 */
internal fun isComposedLetter(c: Char): Boolean = when (c.code) {
    in 0x21..0x7E, in 0xA1..0x2FF, in 0x400..0x482, in 0x48A..0x52F,
    in 0x3041..0x3096, in 0x30A0..0x30FF, in 0x4E00..0x9FFF, in 0xAC00..0xD7A3,
    -> true
    else -> false
}

/**
 * Every run of [isKeySpace] as one plain space. Until 0.9.8 this was `Regex("\\s+")`, whose `\s` differs by
 * platform: ASCII only on the JVM and iOS, ICU's `[\t\n\f\r\p{Z}]` on Android. An album tagged with a no-break
 * space was then two albums on iOS and one on Android. The set here holds both, so reading a key written
 * by either rule with this one gives the key this rule gives the title (LibraryCatalog.currentAlbumKey).
 */
private fun String.collapseSpaces(): String {
    if (none(::isKeySpace)) return this
    val out = StringBuilder(length)
    var inRun = false
    for (c in this) {
        if (isKeySpace(c)) {
            if (!inRun) out.append(' ')
            inRun = true
        } else {
            out.append(c)
            inRun = false
        }
    }
    return out.toString()
}

/** Tab, line feed, vertical tab, form feed, carriage return, and Unicode's separators (Zs, Zl, Zp). */
private fun isKeySpace(c: Char): Boolean = when (c) {
    '\t', '\n', '\u000B', '\u000C', '\r', ' ', '\u00A0', '\u1680', '\u2028', '\u2029', '\u202F', '\u205F', '\u3000' -> true
    else -> c in '\u2000'..'\u200A'
}
