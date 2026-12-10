/*
 * Copyright (c) 2026 LatentJam Project
 * SPDX-License-Identifier: Apache-2.0
 */
package io.github.nikitasud.latentjam.app

import io.github.nikitasud.latentjam.playback.EqualizerState
import io.github.nikitasud.latentjam.smart.PayloadHex

/**
 * An equalizer curve the listener saved under a name of their own (issue #46): one per pair of earphones, say.
 * It holds the tone only, the bands and the bass; the output level stays with the output it was set for.
 */
data class CustomEqualizerPreset(
    val name: String,
    val levels: List<Int>,
    val bass: Int,
)

/**
 * The saved presets ([AppSettings.customEqualizerPresets]) and the edits the Sound page makes to them. A list is
 * kept in the order the presets were saved, names are unique ignoring case, and it never holds more than
 * [MAX_PRESETS]: every edit here returns a list that keeps those rules, so the page cannot store a broken one.
 */
internal object CustomEqualizerPresets {
    const val MAX_PRESETS = 24
    const val MAX_NAME_CHARS = 32

    /** The band count of the app's equalizer; a stored curve of any other length is read as damaged. */
    private const val BANDS = 10
    private const val MIN_LEVEL = -1500
    private const val MAX_LEVEL = 1500
    private const val MAX_BASS = 1000

    /**
     * [name] as a preset can carry it: no control characters, blanks folded to one space, trimmed, and at most
     * [MAX_NAME_CHARS] characters without cutting a character in two. Empty when nothing visible is left.
     */
    fun cleanName(name: String): String {
        val folded = buildString {
            var blank = false
            for (char in name) {
                if (char.isWhitespace() || char.isISOControl()) {
                    blank = true
                    continue
                }
                if (blank && isNotEmpty()) append(' ')
                blank = false
                append(char)
            }
        }
        val kept =
            if (folded.length <= MAX_NAME_CHARS) {
                folded
            } else {
                val cut = if (folded[MAX_NAME_CHARS - 1].isHighSurrogate()) MAX_NAME_CHARS - 1 else MAX_NAME_CHARS
                folded.substring(0, cut).trimEnd()
            }
        // A name of zero-width or direction marks alone shows as an empty chip: no name. Asked of
        // what is kept, because the visible part of a long name may be the part that was cut off.
        return if (hasVisibleText(kept)) kept else ""
    }

    /** The index of the preset named [name], ignoring case, or -1. */
    fun indexOfName(presets: List<CustomEqualizerPreset>, name: String): Int {
        val wanted = cleanName(name)
        return presets.indexOfFirst { it.name.equals(wanted, ignoreCase = true) }
    }

    /**
     * [presets] with the curve saved as [name]: a preset of that name takes the new curve in its place, any other
     * name is added at the end. Null when the name is empty, or the list is full and the name is new.
     */
    fun saved(presets: List<CustomEqualizerPreset>, name: String, levels: List<Int>, bass: Int): List<CustomEqualizerPreset>? {
        val clean = cleanName(name)
        if (clean.isEmpty()) return null
        val preset = CustomEqualizerPreset(clean, normalLevels(levels), bass.coerceIn(0, MAX_BASS))
        val existing = indexOfName(presets, clean)
        return when {
            existing >= 0 -> presets.toMutableList().apply { this[existing] = preset }
            presets.size >= MAX_PRESETS -> null
            else -> presets + preset
        }
    }

    /** [presets] with the one at [index] renamed; null when the name is empty or another preset already has it. */
    fun renamed(presets: List<CustomEqualizerPreset>, index: Int, name: String): List<CustomEqualizerPreset>? {
        val clean = cleanName(name)
        if (clean.isEmpty() || index !in presets.indices) return null
        val other = indexOfName(presets, clean)
        if (other >= 0 && other != index) return null
        return presets.toMutableList().apply { this[index] = this[index].copy(name = clean) }
    }

    fun removed(presets: List<CustomEqualizerPreset>, index: Int): List<CustomEqualizerPreset> =
        if (index in presets.indices) presets.toMutableList().apply { removeAt(index) } else presets

    /**
     * The saved preset playing now: the equalizer is on, no built-in preset is selected, and the bands and the bass
     * are the preset's. When two hold the same curve, the one named [preferred] (the one the listener chose last),
     * else the first; -1 when none.
     */
    fun playing(presets: List<CustomEqualizerPreset>, state: EqualizerState, preferred: String? = null): Int {
        if (!state.enabled || state.activePreset != null || state.bands.size != BANDS) return -1
        val levels = state.bands.sortedBy { it.index }.map { it.levelMillibels }
        val matches = presets.indices.filter { presets[it].levels == levels && presets[it].bass == state.bassBoostStrength }
        return matches.firstOrNull { preferred != null && presets[it].name.equals(preferred, ignoreCase = true) }
            ?: matches.firstOrNull() ?: -1
    }

    /**
     * A restore's presets beside the device's: the device keeps its own, and of the file's each name it does not
     * have yet is added at the end, while there is room. A device preset with a file preset's name is not changed.
     */
    fun merged(device: List<CustomEqualizerPreset>, restored: List<CustomEqualizerPreset>): List<CustomEqualizerPreset> {
        val out = device.toMutableList()
        for (preset in restored) {
            if (out.size >= MAX_PRESETS) break
            if (indexOfName(out, preset.name) < 0) out += preset
        }
        return out
    }

    /**
     * [presets] as one text of hex digits, digits, colons, commas, dots and minus signs: what a preference keeps and
     * what a backup carries as one value of its key list. Each preset is `name:levels:bass`, the name in hex.
     */
    fun encode(presets: List<CustomEqualizerPreset>): String =
        normal(presets).joinToString(ENTRY_SEPARATOR.toString()) { preset ->
            PayloadHex.encode(preset.name) + FIELD_SEPARATOR + preset.levels.joinToString(LEVEL_SEPARATOR.toString()) +
                FIELD_SEPARATOR + preset.bass
        }

    /** The presets [value] holds, under the same rules as every edit; a damaged entry is left out alone. */
    fun decode(value: String?): List<CustomEqualizerPreset> {
        if (value.isNullOrEmpty()) return emptyList()
        val read = value.split(ENTRY_SEPARATOR).mapNotNull { entry ->
            val fields = entry.split(FIELD_SEPARATOR)
            if (fields.size != 3) return@mapNotNull null
            val name = PayloadHex.decode(fields[0])?.let(::cleanName)?.takeIf { it.isNotEmpty() } ?: return@mapNotNull null
            val levels = fields[1].split(LEVEL_SEPARATOR).map { it.toIntOrNull() ?: return@mapNotNull null }
            if (levels.size != BANDS || levels.any { it !in MIN_LEVEL..MAX_LEVEL }) return@mapNotNull null
            val bass = fields[2].toIntOrNull()?.takeIf { it in 0..MAX_BASS } ?: return@mapNotNull null
            CustomEqualizerPreset(name, levels, bass)
        }
        return normal(read)
    }

    /** Whether [text] is made only of the characters [encode] writes, and short enough for any list it could write. */
    fun isEncoded(text: String): Boolean =
        text.isNotEmpty() && text.length <= MAX_ENCODED_CHARS && text.all { it in ENCODED_CHARS }

    /** Unique names, clean values, at most [MAX_PRESETS]: what any list is made into before it is kept or shown. */
    private fun normal(presets: List<CustomEqualizerPreset>): List<CustomEqualizerPreset> {
        val out = ArrayList<CustomEqualizerPreset>()
        for (preset in presets) {
            if (out.size >= MAX_PRESETS) break
            val name = cleanName(preset.name)
            if (name.isEmpty() || indexOfName(out, name) >= 0) continue
            out += CustomEqualizerPreset(name, normalLevels(preset.levels), preset.bass.coerceIn(0, MAX_BASS))
        }
        return out
    }

    private fun normalLevels(levels: List<Int>): List<Int> = List(BANDS) { levels.getOrElse(it) { 0 }.coerceIn(MIN_LEVEL, MAX_LEVEL) }

    private const val ENTRY_SEPARATOR = ','
    private const val FIELD_SEPARATOR = ':'
    private const val LEVEL_SEPARATOR = '.'
    private const val ENCODED_CHARS = "0123456789abcdef:,.-"

    /** A full list of the longest names (four bytes a character, two hex digits a byte) and the widest values. */
    private const val MAX_ENCODED_CHARS = MAX_PRESETS * (MAX_NAME_CHARS * 8 + 2 + BANDS * 6 + 5)
}
