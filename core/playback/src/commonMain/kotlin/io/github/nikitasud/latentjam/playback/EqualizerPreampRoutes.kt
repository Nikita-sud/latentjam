/*
 * Copyright (c) 2026 LatentJam Project
 * SPDX-License-Identifier: Apache-2.0
 */
package io.github.nikitasud.latentjam.playback

/**
 * Maps an active output route to a stable persistence key and keeps the per-route levels.
 *
 * Keys distinguish unnamed wired headphones from unnamed USB DACs while grouping named dongles and
 * Bluetooth headsets by their normalized product name, so unplugging an amplified USB dongle
 * restores the speaker's level and plugging it back in restores its attenuation. Entries are kept
 * in order of last use; a route set back to 0 dB stays recorded, so it is not mistaken for a
 * device never met.
 */
internal object EqualizerPreampRoutes {
    const val DEFAULT_KEY = "default"
    const val MAX_STORED_ROUTES = 64
    /** Long enough for any real product name; bounded so a stored key always decodes again. */
    const val MAX_NAME_CODE_POINTS = 64
    private const val VERSION = "v1"
    private val WHITESPACE = Regex("\\s+")

    fun keyFor(kind: EqualizerOutputKind?, name: String?): String {
        if (kind == null) return DEFAULT_KEY
        if (kind == EqualizerOutputKind.SPEAKER) return "speaker"
        val normalized = name?.trim()?.replace(WHITESPACE, " ")?.lowercase()?.takeIf { it.isNotEmpty() }
        if (normalized != null) return "${kind.name.lowercase()}:${normalized.takeCodePoints(MAX_NAME_CODE_POINTS)}"
        return when (kind) {
            EqualizerOutputKind.SPEAKER -> "speaker"
            EqualizerOutputKind.WIRED -> "wired"
            EqualizerOutputKind.USB -> "usb"
            EqualizerOutputKind.BLUETOOTH -> "bluetooth"
            // Not [DEFAULT_KEY]: that is "nothing could be read", and an unnamed dock is a device of its own.
            EqualizerOutputKind.OTHER -> "other"
        }
    }

    /**
     * The key to switch to when the output is now [kind]/[name], or null to stay: unchanged, or no output at all (a
     * moment between two devices, or nothing could be read) — that keeps the level in use rather than guessing.
     */
    fun switchTo(currentKey: String, kind: EqualizerOutputKind?, name: String?): String? {
        if (kind == null) return null
        return keyFor(kind, name).takeIf { it != currentKey }
    }

    fun sanitize(millibels: Int): Int = millibels.coerceIn(
        SoftwareEqualizerSettings.MIN_PREAMP_MILLIBELS,
        SoftwareEqualizerSettings.MAX_PREAMP_MILLIBELS,
    )

    /**
     * The level for [key], and whether it was inherited. A USB DAC or wired headphones met for the
     * first time start at the lowest level saved for any USB DAC or wired headphones, when that is
     * an attenuation: the same sensitive IEMs on a second dongle, or moved to the phone's own jack,
     * must not start 18 dB louder, even if a louder amp was used in between. It can only start
     * quieter than 0 dB, never louder. Bluetooth and other outputs start at their own level or 0 dB.
     */
    fun resolve(routes: Map<String, Int>, kind: EqualizerOutputKind?, key: String): Pair<Int, Boolean> {
        routes[key]?.let { return sanitize(it) to false }
        if (kind != EqualizerOutputKind.USB && kind != EqualizerOutputKind.WIRED) return 0 to false
        val headphones = listOf("usb", "wired")
        val inherited = routes.entries.filter { entry -> headphones.any { entry.key == it || entry.key.startsWith("$it:") } }
            .minOfOrNull { sanitize(it.value) }?.takeIf { it < 0 }
        return (inherited ?: 0) to (inherited != null)
    }

    /** [key] set to [millibels] (0 included) and made the most recently used; the oldest beyond the cap go. */
    fun updated(routes: Map<String, Int>, key: String, millibels: Int): LinkedHashMap<String, Int> {
        val result = LinkedHashMap<String, Int>(routes.size + 1)
        for ((existingKey, existingValue) in routes) {
            if (existingKey != key && existingKey.isNotEmpty()) result[existingKey] = sanitize(existingValue)
        }
        if (key.isNotEmpty()) result[key] = sanitize(millibels)
        while (result.size > MAX_STORED_ROUTES) {
            val oldest = result.keys.firstOrNull() ?: break
            result.remove(oldest)
        }
        return result
    }

    /** [key] made the most recently used, when it is stored; otherwise [routes] unchanged. */
    fun touched(routes: Map<String, Int>, key: String): Map<String, Int> {
        val value = routes[key] ?: return routes
        if (routes.keys.lastOrNull() == key) return routes
        return updated(routes, key, value)
    }

    fun encode(routes: Map<String, Int>): String = buildString {
        val entries = routes.entries.filter { it.key.isNotEmpty() }
        val tail = if (entries.size > MAX_STORED_ROUTES) entries.drop(entries.size - MAX_STORED_ROUTES) else entries
        tail.forEachIndexed { index, (key, rawValue) ->
            if (index > 0) append('\n')
            append(VERSION)
            append('|')
            append(key.encodeHex())
            append('|')
            append(sanitize(rawValue))
        }
    }

    fun decode(payload: String?): LinkedHashMap<String, Int> {
        val result = LinkedHashMap<String, Int>()
        if (payload.isNullOrEmpty()) return result
        for (line in payload.lineSequence()) {
            val parts = line.split('|')
            if (parts.size != 3 || parts[0] != VERSION) continue
            val key = parts[1].decodeHex()?.takeIf { it.isNotEmpty() } ?: continue
            val value = parts[2].toIntOrNull()?.let(::sanitize) ?: continue
            result.remove(key)
            result[key] = value
            while (result.size > MAX_STORED_ROUTES) {
                val oldest = result.keys.firstOrNull() ?: break
                result.remove(oldest)
            }
        }
        return result
    }

    /** At most [count] code points, never splitting a surrogate pair. */
    private fun String.takeCodePoints(count: Int): String {
        var index = 0
        var taken = 0
        while (index < length && taken < count) {
            index += if (this[index].isHighSurrogate() && index + 1 < length && this[index + 1].isLowSurrogate()) 2 else 1
            taken++
        }
        return substring(0, index)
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
        if (isEmpty() || length % 2 != 0 || length > 1024) return null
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

/**
 * The per-route levels of one platform, persisted through [load]/[save]. Not thread-safe: each
 * controller calls it under its own confinement (Android: its lock; iOS: the main thread).
 */
internal class PreampRouteTable(private val load: () -> String?, private val save: (String) -> Unit) {
    // Written by the owner's thread only; read from any (iOS applies a quieter route from the system's own thread).
    @kotlin.concurrent.Volatile
    private var routes: Map<String, Int> = EqualizerPreampRoutes.decode(load())

    fun reload() { routes = EqualizerPreampRoutes.decode(load()) }

    /** All stored levels, most recently used last. An immutable snapshot: safe to read from any thread. */
    val snapshot: Map<String, Int> get() = routes

    /** The level of the route now in use. Records the use, and an inherited level, so both are kept. */
    fun enter(kind: EqualizerOutputKind?, key: String): Int {
        // An attenuation set before the platform could name any route ("default") moves to the first real non-speaker
        // output once, instead of snapping back to 0 dB when the audio session activates on Play.
        val pendingDefault = if (key != EqualizerPreampRoutes.DEFAULT_KEY && routes[key] == null && kind != EqualizerOutputKind.SPEAKER) {
            routes[EqualizerPreampRoutes.DEFAULT_KEY]?.let(EqualizerPreampRoutes::sanitize)?.takeIf { it < 0 }
        } else {
            null
        }
        val (resolved, inherited) = EqualizerPreampRoutes.resolve(routes, kind, key)
        if (pendingDefault != null) {
            val level = minOf(resolved, pendingDefault)
            val withoutDefault = LinkedHashMap(routes).apply { remove(EqualizerPreampRoutes.DEFAULT_KEY) }
            write(EqualizerPreampRoutes.updated(withoutDefault, key, level))
            return level
        }
        val next = if (inherited) EqualizerPreampRoutes.updated(routes, key, resolved) else EqualizerPreampRoutes.touched(routes, key)
        if (next !== routes) write(next)
        return resolved
    }

    /** Sets [key]'s level; returns it clamped. Writes only when something changed. */
    fun set(key: String, millibels: Int): Int {
        val level = EqualizerPreampRoutes.sanitize(millibels)
        if (routes[key] == level && routes.keys.lastOrNull() == key) return level
        write(EqualizerPreampRoutes.updated(routes, key, level))
        return level
    }

    private fun write(next: Map<String, Int>) {
        routes = next
        save(EqualizerPreampRoutes.encode(next))
    }
}
