/*
 * Copyright (c) 2026 LatentJam Project
 * SPDX-License-Identifier: Apache-2.0
 */
package io.github.nikitasud.latentjam.history

import io.github.nikitasud.latentjam.smart.TrackId

/**
 * One completed listening session for one track (emitted when playback moves
 * OFF the track, not while it plays).
 *
 * @property playedMs Furthest playhead position observed. Retained for completion and compatibility
 *   with v1/v2 history; where the listener left the track is [leavingPositionMs].
 * @property listenedMs Elapsed time actually heard, accumulated from playing position deltas and
 *   bounded by wall time. Null only for legacy events, where [playedMs] is the best approximation.
 * @property completed Reached ≥85 % of the track duration.
 * @property skipped Not completed and abandoned before 30 s.
 * @property shuffleMode Shuffle mode active when the track STARTED
 *   ("OFF"/"ON"/"SMART"), for future SMART-quality evaluation.
 * @property origin Who chose the track and from where. Null only for legacy events, recorded
 *   before origins were logged; see [ListenOrigin] for what each null field inside means.
 * @property leftAtMs Where the playhead stood when the listen ended, if the listener had gone back
 *   from [playedMs] by then; null when it ended there, and when unknown. Only for going on with the
 *   track: statistics and SMART do not read it.
 */
public data class ListenEvent(
    public val trackId: TrackId,
    public val startedAtMs: Long,
    public val playedMs: Long,
    public val trackDurationMs: Long?,
    public val completed: Boolean,
    public val skipped: Boolean,
    public val shuffleMode: String? = null,
    public val listenedMs: Long? = null,
    public val origin: ListenOrigin? = null,
    public val leftAtMs: Long? = null,
) {
    /** Honest elapsed duration when recorded by v3, with a legacy playhead approximation. */
    public val effectiveListenedMs: Long get() = listenedMs ?: playedMs

    /** Where the listener left the track, as far as the log knows: the place to go on from. */
    public val leavingPositionMs: Long get() = leftAtMs ?: playedMs

    /**
     * Versioned line format. Arbitrary identifiers are hex-escaped before delimiters are added.
     *
     * An event with an [origin] is written as v4, or as v5 when it knows the pick surface or whether
     * the personal term changed it; one without stays v3, so a legacy event rewritten by a restore or
     * merge keeps saying that its origin is unknown rather than acquiring an empty record that would
     * claim it was observed. A [leftAtMs] makes the line v6: all of v5's fields, then this one. Builds
     * from 0.9.3 on, which stop at v5, read such a line as its v5 prefix.
     */
    public fun serialize(): String = buildList {
        val v6 = origin != null && leftAtMs != null
        val v5 = v6 || (origin != null && (origin.pickSurface != null || origin.personalChanged != null))
        add(if (origin == null) FORMAT_V3 else if (v6) FORMAT_V6 else if (v5) FORMAT_V5 else FORMAT_V4)
        add(trackId.value.encodeHex())
        add(startedAtMs.toString())
        add(playedMs.toString())
        add(trackDurationMs?.toString() ?: "")
        add(if (completed) "1" else "0")
        add(if (skipped) "1" else "0")
        add(shuffleMode?.encodeHex() ?: "")
        add(listenedMs?.toString() ?: "")
        origin?.let { origin ->
            add(origin.start?.name ?: "")
            add(origin.smartPlanPosition?.toString() ?: "")
            add(origin.parentId?.encodeHex() ?: "")
            if (v5) {
                add(origin.pickSurface?.name ?: "")
                add(origin.personalChanged?.let { if (it) "1" else "0" } ?: "")
            }
            if (v6) add(leftAtMs.toString())
        }
    }.joinToString("|")

    public companion object {
        private const val FORMAT_V1 = "v1"
        private const val FORMAT_V2 = "v2"
        private const val FORMAT_V3 = "v3"
        private const val FORMAT_V4 = "v4"
        private const val FORMAT_V5 = "v5"
        private const val FORMAT_V6 = "v6"
        private const val V4_FIELDS = 12
        private const val V5_FIELDS = 14

        private fun isLaterVersion(version: String, than: Int): Boolean {
            if (!version.startsWith('v')) return false
            return if (version.length == 2) (version[1].digitToIntOrNull() ?: 0) > than
            else (version.drop(1).toIntOrNull() ?: 0) > than
        }

        /** Whether [line] is of a format later than v6: one [parse] reads may hold fields this build does not know. */
        internal fun isLaterFormat(line: String): Boolean =
            if (line.length >= 3 && line[0] == 'v' && line[2] == '|') (line[1].digitToIntOrNull() ?: 0) > 6
            else isLaterVersion(line.substringBefore('|'), than = 6)

        /**
         * [line], of any format from v2 on, given to the track [id]: its second field is the track in all of them,
         * and every other field, known here or not, belongs to the listen.
         */
        internal fun lineWithTrack(line: String, id: TrackId): String {
            val start = line.indexOf('|') + 1
            val end = line.indexOf('|', start)
            return line.substring(0, start) + id.value.encodeHex() + line.substring(end)
        }

        /**
         * Returns `null` for corrupt or unknown-version lines (they are skipped).
         *
         * A line from a version newer than v5 is read as its v5 prefix and v6's [leftAtMs], because later
         * versions only append fields. After a downgrade, a listen written by the newer build then still
         * counts here; the line itself is what a rewrite of the log puts back ([DefaultListeningHistory]).
         * A [leftAtMs] that is missing or makes no sense is unknown: it costs the place, not the listen.
         */
        public fun parse(line: String): ListenEvent? = parseShared(line, null)

        /** On restore, share IDs as each event is constructed, avoiding a second ListenEvent per repeated ID. */
        internal fun parseShared(line: String, ids: MutableMap<String, TrackId>?): ListenEvent? {
            // The last field of a newer record may be followed by any number of opaque fields.
            val parts = line.split('|', limit = V5_FIELDS + 2)
            val hasV5Prefix = isLaterVersion(parts[0], than = 5) && parts.size >= V5_FIELDS
            val version = if (hasV5Prefix) FORMAT_V5 else parts[0]
            val expectedFields = when (version) {
                FORMAT_V1, FORMAT_V2 -> 8
                FORMAT_V3 -> 9
                FORMAT_V4 -> V4_FIELDS
                FORMAT_V5 -> V5_FIELDS
                else -> return null
            }
            if (!hasV5Prefix && parts.size != expectedFields) return null
            val id = when (version) {
                FORMAT_V1 -> parts[1]
                else -> parts[1].decodeHex() ?: return null
            }
            val mode = parts[7].takeIf(String::isNotEmpty)?.let { value ->
                if (version == FORMAT_V1) value else when (value) {
                    // Avoid retaining an identical string for every listen in a long log.
                    "534d415254" -> "SMART"
                    "4f4646" -> "OFF"
                    "4f4e" -> "ON"
                    else -> value.decodeHex() ?: return null
                }
            }
            val startedAtMs = parts[2].toLongOrNull()?.takeIf { it >= 0 } ?: return null
            val playedMs = parts[3].toLongOrNull()?.takeIf { it >= 0 } ?: return null
            val durationMs = parts[4].takeIf { it.isNotEmpty() }?.let {
                it.toLongOrNull()?.takeIf { duration -> duration >= 0 } ?: return null
            }
            if ((parts[5] != "0" && parts[5] != "1") || (parts[6] != "0" && parts[6] != "1")) return null
            val listenedMs = parts.getOrNull(8)?.takeIf(String::isNotEmpty)?.let {
                it.toLongOrNull()?.takeIf { duration -> duration >= 0 } ?: return null
            }
            val origin = if (version != FORMAT_V4 && version != FORMAT_V5) null else ListenOrigin(
                // A start this build does not know was written by a newer one: unknown, not corrupt.
                start = parts[9].takeIf(String::isNotEmpty)?.let { name ->
                    ListenStart.entries.firstOrNull { it.name == name }
                },
                smartPlanPosition = parts[10].takeIf(String::isNotEmpty)?.let {
                    it.toIntOrNull()?.takeIf { position -> position >= 1 } ?: return null
                },
                parentId = parts[11].takeIf(String::isNotEmpty)?.let { it.decodeHex() ?: return null },
                pickSurface = parts.getOrNull(12)?.takeIf(String::isNotEmpty)?.let { name ->
                    PickSurface.entries.firstOrNull { it.name == name }
                },
                personalChanged = when (parts.getOrNull(13)) {
                    "1" -> true
                    "0" -> false
                    "", null -> null
                    else -> return null
                },
            )
            return ListenEvent(
                trackId = ids?.getOrPut(id) { TrackId(id) } ?: TrackId(id),
                startedAtMs = startedAtMs,
                playedMs = playedMs,
                trackDurationMs = durationMs,
                completed = parts[5] == "1",
                skipped = parts[6] == "1",
                shuffleMode = mode,
                listenedMs = listenedMs,
                origin = origin,
                leftAtMs = if (!hasV5Prefix) null else {
                    parts.getOrNull(V5_FIELDS)?.toLongOrNull()?.takeIf { it in 0 until playedMs }
                },
            )
        }

        private fun String.encodeHex(): String = encodeToByteArray().joinToString("") { byte ->
            (byte.toInt() and 0xff).toString(16).padStart(2, '0')
        }

        private fun String.decodeHex(): String? {
            if (length % 2 != 0) return null
            return runCatching {
                ByteArray(length / 2) { index ->
                    val hi = this[index * 2]
                    val lo = this[index * 2 + 1].digitToIntOrNull(16) ?: return null
                    // Match the old two-character toInt(16) parser even for a signed byte.
                    when (hi) {
                        '+' -> lo
                        '-' -> -lo
                        else -> ((hi.digitToIntOrNull(16) ?: return null) shl 4) or lo
                    }.toByte()
                }.decodeToString(throwOnInvalidSequence = true)
            }.getOrNull()
        }
    }
}

/**
 * How a listen came about, as observed when the track started. Without it, a track the listener
 * tapped and one SMART queued look identical, and SMART-quality evaluation cannot separate new
 * intents from continuations.
 *
 * @property start How playback reached the track; null when the player did not report it (for
 *   example a queue restored after a restart, or a change made by another app).
 * @property smartPlanPosition Where the track sat in the SMART plan it was served from — 1 is the
 *   first track after the plan's seed. Null when SMART did not recommend it: the listener's own
 *   pick, a source-queue row, or a labelled continuation played while SMART abstained.
 * @property parentId Stable id of the collection the queue was started from, such as
 *   `playlist:<id>` or `album:<key>`; null when that source has no stable id. In SMART mode it stays
 *   that collection while SMART draws later tracks from the whole library; [smartPlanPosition] tells
 *   those tracks apart.
 * @property pickSurface Where the listener picked the track, for a [ListenStart.USER_PICK]; null when
 *   unknown (every listen before 0.9.3, and starts the app did not tag).
 * @property personalChanged Whether SMART's personal term (“Learn from my habits”) changed this
 *   planned pick from what the similarity core chose; null when unknown or not a SMART pick.
 */
public data class ListenOrigin(
    public val start: ListenStart? = null,
    public val smartPlanPosition: Int? = null,
    public val parentId: String? = null,
    public val pickSurface: PickSurface? = null,
    public val personalChanged: Boolean? = null,
)

/** Where a listener's pick came from. Persisted by name; a name this build does not know reads as null. */
public enum class PickSurface {
    /** A search result. */
    SEARCH,

    /** The queue: a row the player had already lined up. */
    QUEUE,

    /** A collection: an album, playlist, artist, folder or the song list. */
    COLLECTION,

    /** A For You suggestion. */
    FOR_YOU,

    /** Outside the app's screens: the media notification, a headset, a car, a voice assistant. */
    EXTERNAL,
}

/** How playback reached a track. Persisted by name; a name this build does not know reads as null. */
public enum class ListenStart {
    /**
     * The listener started playback here: tapped this track in a list, search, For You, a menu or
     * the queue, or started a collection (Play, Shuffle) that opens with it.
     */
    USER_PICK,

    /** The previous track ended and playback moved on by itself. */
    AUTO_ADVANCE,

    /** The listener skipped forward and the queue supplied this track. */
    SKIP_NEXT,

    /** The listener went back to this track. */
    SKIP_PREVIOUS,

    /** Repeat-one played the same track again. */
    REPEAT,

    /**
     * The previous track ended and playback moved on to a track the listener queued by hand. Builds
     * before 0.9.3 read it as no start at all.
     */
    QUEUED,

}

/**
 * A listen another service recorded (a ListenBrainz import), told by the importer's fingerprint
 * (PERSONALISATION_RULES v5.3): no origin (or one with every field unknown), no listen time, not skipped, a start on a
 * whole second, played exactly the track's length (0 when unknown) and completed exactly when that length is known. The
 * importer writes nothing else to mark it, so every installed build, old or new, reads its listens the same way.
 */
public val ListenEvent.isImported: Boolean
    get() = (origin == null || (origin.start == null && origin.smartPlanPosition == null && origin.parentId == null &&
        origin.pickSurface == null && origin.personalChanged == null)) &&
        listenedMs == null && !skipped && startedAtMs % 1000L == 0L &&
        playedMs == (trackDurationMs ?: 0L) && completed == (trackDurationMs != null)

/** Adds non-negative listening durations without wrapping a corrupt/extreme total below zero. */
internal fun saturatingDurationAdd(left: Long, right: Long): Long =
    if (right >= Long.MAX_VALUE - left) Long.MAX_VALUE else left + right

/**
 * Aggregate per-track listening statistics.
 *
 * [plays] counts every start, skipped ones included: rates such as skips per start and "was it
 * ever started" need them. [listens] counts only starts that were not skipped, and is what the
 * listener sees as a play count (Most played, play counts, rankings): a track started and skipped
 * within 30 seconds was not played. [lastListenedAtMs] is the latest such start (0 when every start
 * was skipped): what "Recently played" lists, so a track switched past at once does not appear.
 */
public data class TrackStats(
    public val plays: Int,
    public val completions: Int,
    public val skips: Int,
    public val totalPlayedMs: Long,
    public val lastPlayedAtMs: Long,
    public val listens: Int = plays,
    public val lastListenedAtMs: Long = lastPlayedAtMs,
)
