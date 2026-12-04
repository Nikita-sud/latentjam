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
 *
 * A level is either set by hand or inherited (a device met for the first time that started at another
 * device's level). Only levels set by hand are ever handed on to a new device.
 */
internal object EqualizerPreampRoutes {
    const val DEFAULT_KEY = "default"

    /**
     * Not an output: the level every output without one of its own starts at, kept after a stored table could not be
     * read in full. What the lost entries held is unknown, so nothing met again may start louder than this.
     */
    const val QUIET_FLOOR_KEY = "floor"
    const val MAX_STORED_ROUTES = 64
    /** Long enough for any real product name; bounded so a stored key always decodes again. */
    const val MAX_NAME_CODE_POINTS = 64
    private const val VERSION = "v1"
    private const val INHERITED_MARK = "i"
    /**
     * The blanks a name is cleaned of, written out: what "\\s" matches is up to each platform's pattern engine (ICU's
     * also takes the no-break space and other Unicode spaces), and a key must come out the same on each of them,
     * and as [isOutputKey] expects it.
     */
    private const val ASCII_BLANKS = " \t\n\u000B\u000C\r"
    private val WHITESPACE = Regex("[$ASCII_BLANKS]+")

    /**
     * The first part of every stored key. Written out, never derived from the constant's name: renaming a kind in
     * code must not orphan every level saved under it (an orphaned output starts over at 0 dB).
     */
    fun prefixOf(kind: EqualizerOutputKind): String = when (kind) {
        EqualizerOutputKind.SPEAKER -> "speaker"
        EqualizerOutputKind.WIRED -> "wired"
        EqualizerOutputKind.USB -> "usb"
        EqualizerOutputKind.BLUETOOTH -> "bluetooth"
        // Not [DEFAULT_KEY]: that is "nothing could be read", and an unnamed dock is a device of its own.
        EqualizerOutputKind.OTHER -> "other"
    }

    fun keyFor(kind: EqualizerOutputKind?, name: String?): String {
        if (kind == null) return DEFAULT_KEY
        val prefix = prefixOf(kind)
        if (kind == EqualizerOutputKind.SPEAKER) return prefix
        // Through bytes and back, as a stored key goes: half of a surrogate pair in a name must not make a key that
        // reads back as another one after a restart.
        val normalized = name?.trim()?.replace(WHITESPACE, " ")?.lowercase()?.encodeToByteArray()?.decodeToString()
            ?.takeIf { it.isNotEmpty() }
        return if (normalized != null) "$prefix:${normalized.takeCodePoints(MAX_NAME_CODE_POINTS)}" else prefix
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
     * The level for [key], and whether it is not the output's own. A USB DAC or wired headphones met for the
     * first time start at the lowest level set by hand for any USB DAC or wired headphones, when that is
     * an attenuation: the same sensitive IEMs on a second dongle, or moved to the phone's own jack,
     * must not start 18 dB louder, even if a louder amp was used in between. It can only start
     * quieter than 0 dB, never louder. Bluetooth and other outputs start at their own level or 0 dB.
     *
     * [inherited] names the stored levels that were themselves inherited: they are kept for their own output but
     * never handed on, so one hand-set level does not spread from device to device after it was raised again.
     * After a damaged table ([QUIET_FLOOR_KEY]) no output but the speaker starts above the floor.
     */
    fun resolve(
        routes: Map<String, Int>,
        kind: EqualizerOutputKind?,
        key: String,
        inherited: Set<String> = emptySet(),
    ): Pair<Int, Boolean> {
        if (key != QUIET_FLOOR_KEY) routes[key]?.let { return sanitize(it) to false }
        val floor = if (kind == EqualizerOutputKind.SPEAKER) 0 else routes[QUIET_FLOOR_KEY]?.let(::sanitize) ?: 0
        val handedOn = if (kind == EqualizerOutputKind.USB || kind == EqualizerOutputKind.WIRED) {
            routes.entries.filter { it.key !in inherited && kindPrefix(it.key) in HEADPHONE_PREFIXES }
                .minOfOrNull { sanitize(it.value) } ?: 0
        } else {
            0
        }
        val level = minOf(floor, handedOn, 0)
        return level to (level < 0)
    }

    private val HEADPHONE_PREFIXES = setOf("usb", "wired")

    /**
     * An attenuation set before the platform could name any route ([DEFAULT_KEY]), when [key] is the output it moves
     * to: the first real non-speaker output without a level of its own. Null otherwise.
     */
    fun pendingDefault(routes: Map<String, Int>, kind: EqualizerOutputKind?, key: String): Int? =
        if (key != DEFAULT_KEY && routes[key] == null && kind != EqualizerOutputKind.SPEAKER) {
            routes[DEFAULT_KEY]?.let(::sanitize)?.takeIf { it < 0 }
        } else {
            null
        }

    /** The level [key] plays at when it is used next: [resolve], and the pending [DEFAULT_KEY] level when lower. */
    fun startLevel(routes: Map<String, Int>, kind: EqualizerOutputKind?, key: String, inherited: Set<String>): Int {
        val resolved = resolve(routes, kind, key, inherited).first
        return pendingDefault(routes, kind, key)?.let { minOf(resolved, it) } ?: resolved
    }

    /** The part of a stored key that names its kind: "usb" of "usb:cx31993". */
    private fun kindPrefix(key: String): String = key.substringBefore(':')

    /** The kind a stored key was written for, or null when its first part names none ("default", "floor", anything else). */
    private fun kindOfKey(key: String): EqualizerOutputKind? {
        val prefix = kindPrefix(key)
        return EqualizerOutputKind.entries.firstOrNull { prefixOf(it) == prefix }
    }

    /**
     * [key] set to [millibels] (0 included) and made the most recently used; the oldest beyond the cap go, except
     * the entries [evict] keeps. [inherited] names the inherited levels of the result, [key] among them or not.
     */
    fun updated(
        routes: Map<String, Int>,
        key: String,
        millibels: Int,
        inherited: Set<String> = emptySet(),
    ): LinkedHashMap<String, Int> {
        val result = LinkedHashMap<String, Int>(routes.size + 1)
        for ((existingKey, existingValue) in routes) {
            if (existingKey != key && existingKey.isNotEmpty()) result[existingKey] = sanitize(existingValue)
        }
        if (key.isNotEmpty()) result[key] = sanitize(millibels)
        evict(result, inherited)
        return result
    }

    /**
     * Drops the least recently used entries beyond [MAX_STORED_ROUTES]. Never the floor, and never the lowest level
     * set by hand of each kind: that one is what a new device of the kind starts from, and losing it to sixty-four
     * louder outputs used since would start the next sensitive pair at 0 dB.
     */
    private fun evict(routes: LinkedHashMap<String, Int>, inherited: Set<String>) {
        if (routes.size <= MAX_STORED_ROUTES) return
        val kept = HashSet<String>()
        kept += QUIET_FLOOR_KEY
        val lowest = HashMap<String, String>()
        for ((key, value) in routes) {
            if (key in inherited || key == QUIET_FLOOR_KEY) continue
            val kind = kindPrefix(key)
            val held = lowest[kind]
            // On a tie the later, more recently used entry.
            if (held == null || value <= routes.getValue(held)) lowest[kind] = key
        }
        kept += lowest.values
        val oldestFirst = routes.keys.iterator()
        while (routes.size > MAX_STORED_ROUTES && oldestFirst.hasNext()) {
            if (oldestFirst.next() !in kept) oldestFirst.remove()
        }
    }

    /** [key] made the most recently used, when it is stored; otherwise [routes] unchanged. */
    fun touched(routes: Map<String, Int>, key: String, inherited: Set<String> = emptySet()): Map<String, Int> {
        val value = routes[key] ?: return routes
        if (routes.keys.lastOrNull() == key) return routes
        return updated(routes, key, value, inherited)
    }

    fun encode(routes: Map<String, Int>, inherited: Set<String> = emptySet()): String = buildString {
        val entries = LinkedHashMap<String, Int>().apply { routes.forEach { (key, value) -> if (key.isNotEmpty()) put(key, value) } }
        evict(entries, inherited)
        var first = true
        for ((key, rawValue) in entries) {
            val hex = key.encodeHex()
            // Never a line this build would then read as damage. No key made here is that long ([keyFor]).
            if (hex.length > MAX_KEY_HEX) continue
            if (!first) append('\n')
            first = false
            append(VERSION)
            append('|')
            append(hex)
            append('|')
            append(sanitize(rawValue))
            if (key in inherited) append('|').append(INHERITED_MARK)
        }
    }

    /**
     * A stored table as it could be read. [damaged]: at least one line was not understood (cut off, or written by a
     * later version), so levels may be missing; [lowestSeen] is then the lowest level any line held, understood or
     * not, or null when no line gave one.
     */
    class Decoded(
        val levels: LinkedHashMap<String, Int>,
        val inherited: Set<String>,
        val damaged: Boolean,
        val lowestSeen: Int?,
    )

    fun decode(payload: String?): LinkedHashMap<String, Int> = decodeChecked(payload).levels

    fun decodeChecked(payload: String?): Decoded {
        val result = LinkedHashMap<String, Int>()
        val inherited = HashSet<String>()
        if (payload.isNullOrEmpty()) return Decoded(result, inherited, damaged = false, lowestSeen = null)
        var damaged = false
        var lowest: Int? = null
        for (line in payload.lineSequence()) {
            if (line.isEmpty()) continue
            val parts = line.split('|')
            // Whatever else the line is, a level in its place still says how quiet something was.
            val value = parts.getOrNull(2)?.toIntOrNull()?.let(::sanitize)
            if (value != null) lowest = minOf(lowest ?: value, value)
            val key = parts.getOrNull(1)?.decodeHex()?.takeIf { it.isNotEmpty() }
            val mark = parts.getOrNull(3)
            if (parts[0] != VERSION || parts.size !in 3..4 || key == null || value == null || (mark != null && mark != INHERITED_MARK)) {
                damaged = true
                // A line that lost its level could have held any: the lines that kept theirs say nothing about it.
                if (value == null) lowest = SoftwareEqualizerSettings.MIN_PREAMP_MILLIBELS
                continue
            }
            result.remove(key)
            result[key] = value
            if (mark != null) inherited += key else inherited -= key
        }
        evict(result, inherited)
        inherited.retainAll(result.keys)
        return Decoded(result, inherited, damaged, lowest)
    }

    /**
     * The levels set by hand as one line of hex digits, colons, commas and minus signs, for a backup: no character
     * of it can end a field or a key list there. Inherited levels stay behind; the device they belong to starts
     * from the restored hand-set ones again. So does the floor of a damaged table ([QUIET_FLOOR_KEY]): it says what
     * this install lost, nothing about the outputs of the device a backup is restored on.
     */
    fun encodePortable(routes: Map<String, Int>, inherited: Set<String> = emptySet()): String =
        routes.entries.filter { it.key.isNotEmpty() && it.key !in inherited && it.key != QUIET_FLOOR_KEY }
            .joinToString(",") { (key, value) -> "${key.encodeHex()}:${sanitize(value)}" }

    /**
     * What [encodePortable] wrote; a pair that does not read is skipped, as a backup from a later build may hold one.
     * So is a key that names no output of a known kind: a backup is a file anyone can write, and neither the floor
     * nor a made-up kind is a level somebody set for an output. The level set before any output could be named
     * ([DEFAULT_KEY]) is one, and comes in. A key that visibly is not one [keyFor] makes is skipped too
     * ([isOutputKey]): no output would ever own it, so nobody could raise it again, and one that does not read back
     * the same would be taken for damage at the next start. (A made-up name that looks like a real one cannot be
     * told apart.) Of more pairs than the table holds, the last ones count.
     */
    fun decodePortable(encoded: String?): LinkedHashMap<String, Int> {
        val result = LinkedHashMap<String, Int>()
        if (encoded.isNullOrEmpty()) return result
        if (encoded.length > MAX_PORTABLE_CHARS) return result
        for (pair in encoded.split(',')) {
            val parts = pair.split(':')
            if (parts.size != 2) continue
            val key = parts[0].decodeHex()?.takeIf { it.isNotEmpty() } ?: continue
            if (key != DEFAULT_KEY && !isOutputKey(key, parts[0])) continue
            val value = parts[1].toIntOrNull()?.takeIf { it <= 0 }?.let(::sanitize) ?: continue
            val level = minOf(result[key] ?: value, value)
            // Named again: as recently used as its last mention.
            result.remove(key)
            result[key] = level
        }
        val tooMany = result.size - MAX_STORED_ROUTES
        if (tooMany > 0) {
            val oldestFirst = result.keys.iterator()
            repeat(tooMany) { oldestFirst.next(); oldestFirst.remove() }
        }
        return result
    }

    /**
     * Whether [key], read from [hex], has the shape of a key [keyFor] makes for an output: a known kind, alone or
     * with a name (the speaker has none) of at most [MAX_NAME_CODE_POINTS] code points, written as [keyFor] writes
     * one (no capital A to Z, no blank at the start, blanks only as single spaces, one at the end only where the
     * name was cut at full length), and text that goes to bytes and back unchanged.
     */
    private fun isOutputKey(key: String, hex: String): Boolean {
        val kind = kindOfKey(key) ?: return false
        if (!key.encodeHex().equals(hex, ignoreCase = true)) return false
        val prefix = prefixOf(kind)
        if (key == prefix) return true
        if (kind == EqualizerOutputKind.SPEAKER) return false
        val name = key.substring(prefix.length + 1)
        if (name.isEmpty() || name.takeCodePoints(MAX_NAME_CODE_POINTS).length != name.length) return false
        if (name.any { it in 'A'..'Z' || (it != ' ' && it in ASCII_BLANKS) } || "  " in name) return false
        if (name.first().isWhitespace()) return false
        return !name.last().isWhitespace() || name.countCodePoints() == MAX_NAME_CODE_POINTS
    }

    private fun String.countCodePoints(): Int {
        var index = 0
        var count = 0
        while (index < length) {
            index += if (this[index].isHighSurrogate() && index + 1 < length && this[index + 1].isLowSurrogate()) 2 else 1
            count++
        }
        return count
    }

    /**
     * [restored] folded into [routes]: per output the lower of the two levels, so a restore can lower a level but
     * never raise one. Outputs only the backup knows come in as the least recently used, no louder than they would
     * have started here without the backup (an inherited level, the floor of a damaged table, or the level waiting
     * under [DEFAULT_KEY] for the first output to come; that last one, set by hand, is the output's own as it would
     * have been, and is handed on as before), and only into the room that is left: a restore never pushes out a level of this phone. Returns the levels and which of them are
     * still inherited.
     */
    fun mergedLowest(
        routes: Map<String, Int>,
        inherited: Set<String>,
        restored: Map<String, Int>,
    ): Pair<LinkedHashMap<String, Int>, Set<String>> {
        val result = LinkedHashMap<String, Int>(routes.size + restored.size)
        val stillInherited = HashSet(inherited)
        val room = (MAX_STORED_ROUTES - routes.size).coerceAtLeast(0)
        // Of more than fit, the ones the backup used last.
        val incoming = restored.entries.filter { it.key.isNotEmpty() && it.key != QUIET_FLOOR_KEY && it.key !in routes }
            .takeLast(room)
        for ((key, value) in incoming) {
            val fromBackup = sanitize(value)
            val kind = kindOfKey(key)
            val startsHereAt = startLevel(routes, kind, key, inherited)
            result[key] = minOf(fromBackup, startsHereAt)
            // A lower level of this phone's that nobody set by hand (inherited, or a floor) is kept for the output
            // and never handed on. The level set by hand for the first output to come is set by hand here too: the
            // output would have taken it as its own, and a second dongle would have started from it. Where the
            // output starts lower still, from another output's level, it keeps that as not its own and the level
            // set by hand goes on waiting for the first output to come.
            val setByHand = minOf(fromBackup, pendingDefault(routes, kind, key)?.takeIf { DEFAULT_KEY !in inherited } ?: 0)
            if (startsHereAt < setByHand) stillInherited += key
        }
        for ((key, value) in routes) {
            val own = sanitize(value)
            val other = restored[key]?.let(::sanitize)
            if (other != null && other <= own) {
                // The backup's level was set by hand and is the one in force now.
                result[key] = other
                stillInherited -= key
            } else {
                result[key] = own
            }
        }
        evict(result, stillInherited)
        stillInherited.retainAll(result.keys)
        return result to stillInherited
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
        if (isEmpty() || length % 2 != 0 || length > MAX_KEY_HEX) return null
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

    /** The longest key, in hex digits, that is read back. Twice what the longest name [keyFor] makes needs. */
    private const val MAX_KEY_HEX = 1024

    /** Beyond any real table's line ([MAX_STORED_ROUTES] keys of [MAX_KEY_HEX] digits and their levels). */
    private const val MAX_PORTABLE_CHARS = MAX_STORED_ROUTES * (MAX_KEY_HEX + 8)
}

/**
 * The per-route levels of one platform, persisted through [load]/[save]. Not thread-safe: each
 * controller calls it under its own confinement (Android: its lock; iOS: the main thread).
 */
internal class PreampRouteTable(private val load: () -> String?, private val save: (String) -> Unit) {
    /** The levels, most recently used last, and which of them were inherited. Immutable once published. */
    private class Stored(val levels: Map<String, Int>, val inherited: Set<String>)

    // Written by the owner's thread only; read from any (iOS applies a quieter route from the system's own thread).
    @kotlin.concurrent.Volatile
    private var stored: Stored = Stored(emptyMap(), emptySet())

    /** Whether a table has been read or written in this process: only then is there a last good one to keep. */
    private var known = false

    init { reload() }

    /**
     * Reads the stored table again. One that cannot be read in full never becomes "no level saved" (0 dB for every
     * output): the table already in memory stays when there is one; at a cold start the lines that do read are
     * taken and every other output is held to the lowest level the payload shows ([EqualizerPreampRoutes.QUIET_FLOOR_KEY]),
     * or to the quietest setting when it shows none.
     */
    fun reload() {
        val decoded = EqualizerPreampRoutes.decodeChecked(load())
        if (!decoded.damaged) {
            stored = Stored(decoded.levels, decoded.inherited)
            known = true
            return
        }
        if (known) return
        val floor = minOf(
            decoded.lowestSeen ?: SoftwareEqualizerSettings.MIN_PREAMP_MILLIBELS,
            decoded.levels[EqualizerPreampRoutes.QUIET_FLOOR_KEY] ?: 0,
        )
        val levels = LinkedHashMap<String, Int>(decoded.levels.size + 1)
        // First, so it is never the most recently used entry; eviction passes over it by name.
        levels[EqualizerPreampRoutes.QUIET_FLOOR_KEY] = floor
        for ((key, value) in decoded.levels) if (key != EqualizerPreampRoutes.QUIET_FLOOR_KEY) levels[key] = value
        stored = Stored(levels, decoded.inherited)
        known = true
    }

    /** All stored levels, most recently used last. An immutable snapshot: safe to read from any thread. */
    val snapshot: Map<String, Int> get() = stored.levels

    /** The level [key] would play at: what [enter] would give it, without recording anything. Safe to read from any thread. */
    fun levelFor(kind: EqualizerOutputKind?, key: String): Int {
        val current = stored
        return EqualizerPreampRoutes.startLevel(current.levels, kind, key, current.inherited)
    }

    /** Whether [key]'s stored level was inherited rather than set by hand. */
    fun isInherited(key: String): Boolean = key in stored.inherited

    /** The level of the route now in use. Records the use, and an inherited level as inherited, so both are kept. */
    fun enter(kind: EqualizerOutputKind?, key: String): Int {
        val current = stored
        val routes = current.levels
        // An attenuation set before the platform could name any route ("default") moves to the first real non-speaker
        // output once, instead of snapping back to 0 dB when the audio session activates on Play.
        val pendingDefault = EqualizerPreampRoutes.pendingDefault(routes, kind, key)
        val (resolved, inherited) = EqualizerPreampRoutes.resolve(routes, kind, key, current.inherited)
        if (pendingDefault != null) {
            // The listener set this level by hand, for whatever output would come first: it is this output's own,
            // also where the output would have started lower still from another level set by hand, so that the
            // outputs after it start no louder than the listener asked for. A level nobody set moves on as not its
            // own: the floor recorded while no output could be named, and the floor of a damaged table where it is
            // what the output starts at, below the level the listener set.
            val level = minOf(resolved, pendingDefault)
            val withoutDefault = LinkedHashMap(routes).apply { remove(EqualizerPreampRoutes.DEFAULT_KEY) }
            val floor = routes[EqualizerPreampRoutes.QUIET_FLOOR_KEY]?.let(EqualizerPreampRoutes::sanitize) ?: 0
            val own = EqualizerPreampRoutes.DEFAULT_KEY !in current.inherited && (pendingDefault <= floor || level < floor)
            val marks = if (own) current.inherited - key else current.inherited + key
            write(EqualizerPreampRoutes.updated(withoutDefault, key, level, marks), marks)
            return level
        }
        if (inherited) {
            val marked = current.inherited + key
            write(EqualizerPreampRoutes.updated(routes, key, resolved, marked), marked)
        } else {
            val next = EqualizerPreampRoutes.touched(routes, key, current.inherited)
            if (next !== routes) write(next, current.inherited)
        }
        return resolved
    }

    /** Sets [key]'s level by hand; returns it clamped. Writes only when something changed. */
    fun set(key: String, millibels: Int): Int {
        val current = stored
        val level = EqualizerPreampRoutes.sanitize(millibels)
        if (current.levels[key] == level && current.levels.keys.lastOrNull() == key && key !in current.inherited) return level
        val handSet = current.inherited - key
        write(EqualizerPreampRoutes.updated(current.levels, key, level, handSet), handSet)
        return level
    }

    /** The levels set by hand, for a backup ([EqualizerPreampRoutes.encodePortable]); null when there is none. */
    fun exportHandSet(): String? {
        val current = stored
        return EqualizerPreampRoutes.encodePortable(current.levels, current.inherited).takeIf { it.isNotEmpty() }
    }

    /** Folds a backup's levels in, never raising one ([EqualizerPreampRoutes.mergedLowest]). */
    fun mergeLowest(encoded: String?) {
        val restored = EqualizerPreampRoutes.decodePortable(encoded)
        if (restored.isEmpty()) return
        val current = stored
        val (levels, inherited) = EqualizerPreampRoutes.mergedLowest(current.levels, current.inherited, restored)
        if (levels != current.levels || levels.keys.toList() != current.levels.keys.toList() || inherited != current.inherited) {
            write(levels, inherited)
        }
    }

    private fun write(next: Map<String, Int>, inherited: Set<String>) {
        val kept = inherited.filterTo(HashSet()) { it in next }
        stored = Stored(next, kept)
        known = true
        save(EqualizerPreampRoutes.encode(next, kept))
    }
}
