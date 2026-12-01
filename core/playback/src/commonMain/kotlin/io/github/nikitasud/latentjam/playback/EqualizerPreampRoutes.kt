/*
 * Copyright (c) 2026 LatentJam Project
 * SPDX-License-Identifier: Apache-2.0
 */
package io.github.nikitasud.latentjam.playback

/**
 * Maps an active output route to a stable persistence key and bounds per-route pre-amp storage.
 *
 * Keys distinguish unnamed wired headphones from unnamed USB DACs while grouping named dongles and
 * Bluetooth headsets by their normalized product name, so unplugging an amplified USB dongle
 * restores the speaker's 0 dB gain automatically and plugging it back in restores its attenuation.
 */
internal object EqualizerPreampRoutes {
    const val DEFAULT_KEY = "default"
    const val MAX_STORED_ROUTES = 32
    private const val VERSION = "v1"
    private val WHITESPACE = Regex("\\s+")

    fun keyFor(kind: EqualizerOutputKind?, name: String?): String {
        if (kind == null) return DEFAULT_KEY
        if (kind == EqualizerOutputKind.SPEAKER) return "speaker"
        val normalized = name?.trim()?.replace(WHITESPACE, " ")?.lowercase()?.takeIf { it.isNotEmpty() }
        if (normalized != null) return "${kind.name.lowercase()}:${normalized.take(96)}"
        return when (kind) {
            EqualizerOutputKind.SPEAKER -> "speaker"
            EqualizerOutputKind.WIRED -> "wired"
            EqualizerOutputKind.USB -> "usb"
            EqualizerOutputKind.BLUETOOTH -> "bluetooth"
            EqualizerOutputKind.OTHER -> DEFAULT_KEY
        }
    }

    fun sanitize(millibels: Int): Int = millibels.coerceIn(
        SoftwareEqualizerSettings.MIN_PREAMP_MILLIBELS,
        SoftwareEqualizerSettings.MAX_PREAMP_MILLIBELS,
    )

    fun updated(routes: Map<String, Int>, key: String, millibels: Int): LinkedHashMap<String, Int> {
        val clamped = sanitize(millibels)
        val result = LinkedHashMap<String, Int>(routes.size + 1)
        for ((existingKey, existingValue) in routes) {
            val clean = sanitize(existingValue)
            if (existingKey != key && clean != 0 && existingKey.isNotEmpty()) {
                result[existingKey] = clean
            }
        }
        if (clamped != 0 && key.isNotEmpty()) {
            result[key] = clamped
            while (result.size > MAX_STORED_ROUTES) {
                val oldest = result.keys.firstOrNull() ?: break
                result.remove(oldest)
            }
        }
        return result
    }

    fun encode(routes: Map<String, Int>): String = buildString {
        var written = 0
        val entries = routes.entries.filter { it.key.isNotEmpty() && sanitize(it.value) != 0 }
        val tail = if (entries.size > MAX_STORED_ROUTES) entries.drop(entries.size - MAX_STORED_ROUTES) else entries
        for ((key, rawValue) in tail) {
            val value = sanitize(rawValue)
            if (written > 0) append('\n')
            append(VERSION)
            append('|')
            append(key.encodeHex())
            append('|')
            append(value)
            written++
        }
    }

    fun decode(payload: String?): LinkedHashMap<String, Int> {
        val result = LinkedHashMap<String, Int>()
        if (payload.isNullOrEmpty()) return result
        for (line in payload.lineSequence()) {
            val parts = line.split('|')
            if (parts.size != 3 || parts[0] != VERSION) continue
            val key = parts[1].decodeHex()?.takeIf { it.isNotEmpty() } ?: continue
            val value = parts[2].toIntOrNull()?.let(::sanitize)?.takeIf { it != 0 } ?: continue
            result.remove(key)
            result[key] = value
            while (result.size > MAX_STORED_ROUTES) {
                val oldest = result.keys.firstOrNull() ?: break
                result.remove(oldest)
            }
        }
        return result
    }

    private fun String.encodeHex(): String {
        val bytes = encodeToByteArray()
        val chars = CharArray(bytes.size * 2)
        for (i in bytes.indices) {
            val v = bytes[i].toInt() and 0xff
            chars[i * 2] = HEX[v ushr 4]
            chars[i * 2 + 1] = HEX[v and 0x0f]
        }
        return chars.concatToString()
    }

    private fun String.decodeHex(): String? {
        if (isEmpty() || length % 2 != 0 || length > 512) return null
        val bytes = ByteArray(length / 2)
        for (i in bytes.indices) {
            val hi = hexDigit(this[i * 2])
            val lo = hexDigit(this[i * 2 + 1])
            if (hi < 0 || lo < 0) return null
            bytes[i] = ((hi shl 4) or lo).toByte()
        }
        return bytes.decodeToString()
    }

    private fun hexDigit(c: Char): Int = when (c) {
        in '0'..'9' -> c - '0'
        in 'a'..'f' -> c - 'a' + 10
        in 'A'..'F' -> c - 'A' + 10
        else -> -1
    }

    private const val HEX = "0123456789abcdef"
}
