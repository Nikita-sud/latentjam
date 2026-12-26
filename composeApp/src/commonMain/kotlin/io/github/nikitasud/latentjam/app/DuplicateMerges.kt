/*
 * Copyright (c) 2026 LatentJam Project
 * SPDX-License-Identifier: Apache-2.0
 */
package io.github.nikitasud.latentjam.app

import io.github.nikitasud.latentjam.library.SupersededTrack
import io.github.nikitasud.latentjam.smart.TrackDescriptor
import io.github.nikitasud.latentjam.smart.TrackId
import kotlinx.coroutines.CancellationException
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.flow.Flow
import kotlinx.coroutines.flow.MutableStateFlow
import kotlinx.coroutines.flow.StateFlow
import kotlinx.coroutines.flow.asStateFlow
import kotlinx.coroutines.flow.flowOn
import kotlinx.coroutines.flow.map
import kotlinx.coroutines.flow.update
import kotlinx.coroutines.sync.Mutex
import kotlinx.coroutines.sync.withLock
import kotlinx.coroutines.withContext

/**
 * Where a track that is none of the library's any more leads: to [survivor], another song's track that a merge put it
 * into, or, where [sameSong] says so, the track the same song has now ([DuplicateMerges.supersededIn]).
 */
internal data class DuplicateLead(val survivor: TrackId, val sameSong: Boolean = false)

/** Which merged-away copy went into which track, as [DuplicateMerges] keeps it. */
internal class DuplicateMergeMap internal constructor(private val leads: Map<TrackId, DuplicateLead>) {
    val size: Int get() = leads.size

    fun isEmpty(): Boolean = leads.isEmpty()

    /**
     * The track that stands for [id] now: where its merges lead (a copy merged into a track that was
     * later merged itself follows both), or [id] when it was never merged away. A track [shown] says
     * is in the library again is itself, and a chain stops at it.
     */
    fun survivorOf(id: TrackId, shown: (TrackId) -> Boolean = { false }): TrackId {
        var current = id
        // A chain visits each merge at most once; more steps than there are merges is a circle,
        // which the store never writes. Nothing can be said then, and the track is itself.
        repeat(leads.size) {
            if (shown(current)) return current
            current = leads[current]?.survivor ?: return current
        }
        return if (leads.containsKey(current) && !shown(current)) id else current
    }

    /** Every track [id] went into, the first merge's first; none when it was never merged away, or in a circle. */
    fun takersOf(id: TrackId): List<TrackId> {
        val takers = ArrayList<TrackId>()
        var current = id
        repeat(leads.size) {
            current = leads[current]?.survivor ?: return takers
            takers += current
        }
        return if (leads.containsKey(current)) emptyList() else takers
    }

    /**
     * The tracks that show a full heart where [hearts] are the favourites: a merged copy shows the heart of the
     * track it went into, whatever is left under its own id. For a surface that can only look an id up in a set.
     */
    fun showingHeart(hearts: Collection<TrackId>): Set<TrackId> {
        val hearted = hearts.toHashSet()
        return (hearted + leads.keys).filterTo(LinkedHashSet()) { survivorOf(it) in hearted }
    }

    /**
     * Whether [track] stands for [id] because the listener merged one song into another, somewhere on the way there.
     * False where every step is one song under another id: what was decided about [id] is then meant for [track].
     */
    fun mergedInto(id: TrackId, track: TrackId): Boolean {
        if (id == track || survivorOf(id) != track) return false
        var current = id
        while (current != track) {
            val lead = leads[current] ?: return false
            if (!lead.sameSong) return true
            current = lead.survivor
        }
        return false
    }
}

/**
 * Remembers the merges of the duplicate finder: "this copy went into that track", for every copy
 * whose playlists, hearts and listens a merge moved to the one that was kept.
 *
 * Without it nothing knew where a copy went. A hidden copy that was playing, or still stood in the
 * queue, went on being recorded under its own id: listens that counted in the totals and showed on
 * no track. And a backup made before the merge, restored into what is there, brought the copy's
 * listens back under the copy beside the ones the merge had moved, so each counted twice.
 *
 * A merge holds while its copy is no track of the library: hidden, or deleted. Un-hidden, the copy
 * is a track of its own again, and its merge is dropped ([forgetShownIn]). Merges are kept as they
 * were made, never flattened: with a into b and b into c, a leads to c, and to b again once b is
 * shown again.
 *
 * A song whose file has another id now ([SupersededTracks]) is followed by the same record, under a mark of its own
 * ([supersededIn]): no two songs were merged there, and a restore must not take it for that. Release 0.9.9 skips
 * those lines. Releases 0.9.7 to 0.9.9 wrote such a song down as a merge: [tellApartIn] sorts those lines out once.
 *
 * Hex-encoded lines, bounded like [DuplicateDismissals]; both decoding and encoding enforce the
 * bounds. Device-local and not part of a backup: the ids are this device's, and a restore finds its
 * tracks by what they are.
 */
internal object DuplicateMerges {
    private const val PREFIX = "m1|"
    private const val SAME_SONG_PREFIX = "s1|"

    /** The first line of what [tellApartIn] has been over. A release that does not know it drops it when it writes. */
    private const val TOLD_APART = "k1|"

    /** The most lines kept; past it the oldest leave first, see [bounded]. */
    const val MAX_MERGES = 2_000
    private const val MAX_PAYLOAD_CHARS = 262_144

    /** A merge and a library reload both read the payload, change it and write it back; see [DuplicateDismissals]. */
    private val updateLock = Mutex()

    /** The merges whose copies the listener is being asked to delete; read and written under [updateLock]. */
    private var awaitingDeletion: List<Pair<TrackId, TrackId>> = emptyList()

    private val mutableChanges = MutableStateFlow(0L)

    /** Moves after the stored merges were written, so that what shows a copy's heart or mark can look again. */
    val changes: StateFlow<Long> = mutableChanges.asStateFlow()

    fun decode(payload: String?): DuplicateMergeMap = DuplicateMergeMap(readMerges(payload))

    /**
     * [payload] with each (copy, survivor) of [merged] added, newest last. A copy merged before moves
     * to its new survivor. Where the survivor's own earlier merges lead back to the copy, they are
     * the ones dropped: it is a track of the library now, or the finder could not have kept it.
     */
    fun remember(payload: String?, merged: List<Pair<TrackId, TrackId>>): String {
        val merges = readMerges(payload)
        for ((copy, survivor) in merged) {
            if (copy == survivor || copy.value.isEmpty() || survivor.value.isEmpty()) continue
            merges.remove(copy)
            if (DuplicateMergeMap(merges).survivorOf(survivor) == copy) merges.remove(survivor)
            merges[copy] = DuplicateLead(survivor)
        }
        return encode(merges, isToldApart(payload))
    }

    /**
     * [payload] with each (gone, successor) of [moved] added as one song under two ids. A track that leads to its
     * successor already stays as it is on record: a copy the listener merged into the track that then also took its
     * place is a merged copy.
     *
     * A merged copy that is [hidden] under its new id too is no track of its own there either: the merge goes on from
     * the successor, or what is recorded or restored under either id would rest on a track in no list. A successor
     * that is shown is one, and nothing leads on from it.
     */
    fun rememberSuperseded(
        payload: String?,
        moved: List<Pair<TrackId, TrackId>>,
        hidden: Set<TrackId> = emptySet(),
    ): String {
        val merges = readMerges(payload)
        for ((gone, successor) in moved) {
            if (gone == successor || gone.value.isEmpty() || successor.value.isEmpty()) continue
            if (successor in DuplicateMergeMap(merges).takersOf(gone)) continue
            val before = merges.remove(gone)
            if (DuplicateMergeMap(merges).survivorOf(successor) == gone) merges.remove(successor)
            if (before != null && !before.sameSong && successor in hidden && successor !in merges) merges[successor] = before
            merges[gone] = DuplicateLead(successor, sameSong = true)
        }
        return encode(merges, isToldApart(payload))
    }

    /** [payload] without the merges of the copies in [shown]; [payload] itself when it holds none of them. */
    fun forget(payload: String?, shown: Set<TrackId>): String {
        val merges = readMerges(payload)
        return if (merges.keys.removeAll(shown)) encode(merges, isToldApart(payload)) else payload.orEmpty()
    }

    /**
     * [payload] without the merges that lead to a track of [deleted]: the listener deleted the song, and its hidden
     * copies stay hidden ([SupersededTracks]). One song under another id keeps its line.
     */
    fun forgetInto(payload: String?, deleted: Set<TrackId>): String {
        val merges = readMerges(payload)
        val map = DuplicateMergeMap(LinkedHashMap(merges))
        return if (merges.keys.removeAll { copy -> map.survivorOf(copy).let { it in deleted && map.mergedInto(copy, it) } }) {
            encode(merges, isToldApart(payload))
        } else {
            payload.orEmpty()
        }
    }

    /** Whether every line of [payload] says which of the two it is; one with no line in it has none that does not. */
    private fun isToldApart(payload: String?): Boolean =
        payload.isNullOrEmpty() || payload == TOLD_APART || payload.startsWith(TOLD_APART + "\n")

    /**
     * [payload] with the merges that were none marked for what they are: [followed] names the tracks whose place
     * another track of the same song took, each with that one.
     */
    fun tellApart(payload: String?, followed: Map<TrackId, TrackId>): String {
        val merges = readMerges(payload)
        for ((copy, lead) in merges.entries.toList()) {
            // As far as the song was followed: it can have moved on since the line was written.
            val places = generateSequence(followed[copy]) { followed[it] }.take(followed.size)
            if (lead.survivor in places) merges[copy] = lead.copy(sameSong = true)
        }
        return encode(merges, toldApart = true)
    }

    /**
     * Sorts out, once, the lines releases 0.9.7 to 0.9.9 left: they wrote a song whose file has another id now as if it
     * had been merged, and a restore then took "not in SMART" off it as off a merged copy. [followed] asks the library
     * which songs it followed; null, when it cannot say, leaves this to the next time. A copy the library hides
     * ([hidden]) was merged by the listener whatever became of its file.
     */
    suspend fun tellApartIn(
        settings: AppSettings,
        followed: suspend () -> Collection<SupersededTrack>?,
        hidden: suspend () -> Set<TrackId>,
    ) {
        if (isToldApart(settings.readDuplicateMergesPayload())) return
        updateLock.withLock {
            val payload = settings.readDuplicateMergesPayload()
            if (isToldApart(payload)) return
            val songs = followed() ?: return
            val kept = if (songs.isEmpty()) emptySet() else hidden()
            store(settings, tellApart(payload, songs.filter { it.gone !in kept }.associate { it.gone to it.successor }))
        }
    }

    fun read(settings: AppSettings): DuplicateMergeMap = decode(settings.readDuplicateMergesPayload())

    /** The merges as they are now and after every change, read off the caller's thread. */
    fun current(settings: AppSettings): Flow<DuplicateMergeMap> =
        changes.map { read(settings) }.flowOn(Dispatchers.Default)

    /**
     * The track an action of the listener on [id] is meant for. A merged copy that plays on, or still stands in the
     * queue, is the kept track's song: a heart or a playlist row under its own id would be in no list.
     */
    suspend fun standingFor(settings: AppSettings, id: TrackId): TrackId =
        withContext(Dispatchers.Default) { read(settings).survivorOf(id) }

    /** [standingFor] for the tracks of a selection or a queue, the kept track once: see [withMergedCopies]. */
    suspend fun standingFor(settings: AppSettings, ids: List<TrackId>): List<TrackId> =
        withContext(Dispatchers.Default) {
            val merges = read(settings)
            ids.withMergedCopies { merges.survivorOf(it) }
        }

    /** Called under [updateLock]. */
    private fun store(settings: AppSettings, payload: String) {
        settings.writeDuplicateMergesPayload(payload)
        mutableChanges.update { it + 1 }
    }

    /**
     * Stores the merges a duplicate merge made; see [remember]. [deleting]: the files of the copies are to be
     * deleted next, which [deletionEndedIn] will tell of.
     */
    suspend fun rememberIn(
        settings: AppSettings,
        merged: List<Pair<TrackId, TrackId>>,
        deleting: Boolean = false,
    ): Unit = updateLock.withLock {
        if (merged.isEmpty()) return@withLock
        if (deleting) awaitingDeletion = awaitingDeletion + merged
        store(settings, remember(settings.readDuplicateMergesPayload(), merged))
    }

    /**
     * Stores that the songs of [moved] have other ids now, each as the track that went and its successor; see
     * [rememberSuperseded]. [hidden] are the tracks the library hides.
     */
    suspend fun supersededIn(
        settings: AppSettings,
        moved: List<Pair<TrackId, TrackId>>,
        hidden: suspend () -> Set<TrackId>,
    ): Unit = updateLock.withLock {
        if (moved.isEmpty()) return@withLock
        val payload = settings.readDuplicateMergesPayload()
        val merges = readMerges(payload)
        // Asked only where a merged copy is among them, which is rare.
        val hiddenNow = if (moved.none { (gone, _) -> merges[gone]?.sameSong == false }) emptySet() else {
            try {
                hidden()
            } catch (cancelled: CancellationException) {
                throw cancelled
            } catch (problem: Exception) {
                // The songs are followed all the same; only where a hidden copy was merged into is not known then.
                println("Library: could not ask which tracks are hidden: $problem")
                emptySet()
            }
        }
        store(settings, rememberSuperseded(payload, moved, hiddenNow))
    }

    /**
     * A request to delete files has ended, and the files of [deleted] are gone. While the system asked the listener
     * their copies were still tracks of the library, neither hidden nor gone, and any look at it meanwhile dropped
     * their merges ([forgetShownIn]): stored again here. The merge of a copy that was not deleted is dropped: it is
     * still a track of the library, and what the listener does to it is meant for it.
     * The merges into a deleted track are dropped ([forgetInto]).
     * [requested] are all the tracks this request was for: another one, of a second window, may still be under way.
     */
    suspend fun deletionEndedIn(
        settings: AppSettings,
        requested: Set<TrackId>,
        deleted: Set<TrackId>,
    ): Unit = updateLock.withLock {
        val gone = awaitingDeletion.filter { (copy, _) -> copy in deleted }
        val stayed = awaitingDeletion.mapNotNullTo(HashSet()) { (copy, _) -> copy.takeIf { it in requested && it !in deleted } }
        awaitingDeletion = awaitingDeletion.filterNot { (copy, _) -> copy in requested }
        val before = settings.readDuplicateMergesPayload().orEmpty()
        // The merges of the deleted copies first: a copy merged into one of them earlier follows it to the track kept now.
        val after = forgetInto(forget(if (gone.isEmpty()) before else remember(before, gone), stayed), deleted)
        if (after != before) store(settings, after)
    }

    /**
     * The files of [copies] are not going to be deleted after all, and nothing was asked: they stay tracks of the
     * library, and what the listener does to one is meant for it, not for the track its listens went to.
     */
    suspend fun stayedIn(settings: AppSettings, copies: Set<TrackId>): Unit = updateLock.withLock {
        awaitingDeletion = awaitingDeletion.filterNot { (copy, _) -> copy in copies }
        val before = settings.readDuplicateMergesPayload().orEmpty()
        val after = forget(before, copies)
        if (after != before) store(settings, after)
    }

    /**
     * Drops the merges of copies that are tracks of the library again: those [shown], a list the
     * library was read into, holds. The list may be older than a merge, so the library is asked as
     * it is now before anything is dropped: a copy it still hides ([hidden]), or whose file it can
     * prove gone ([gone]), stays merged. Only asked when [shown] holds a merged copy at all, which
     * is rare; most calls read the payload and return.
     */
    suspend fun forgetShownIn(
        settings: AppSettings,
        shown: List<TrackDescriptor>,
        hidden: suspend () -> Set<TrackId>,
        gone: suspend (List<TrackId>) -> Set<TrackId>,
    ) {
        if (settings.readDuplicateMergesPayload().isNullOrEmpty()) return
        updateLock.withLock {
            val payload = settings.readDuplicateMergesPayload()
            val merges = readMerges(payload)
            val listed = shown.mapNotNullTo(HashSet()) { track -> track.id.takeIf(merges::containsKey) }
            if (listed.isEmpty()) return
            listed -= hidden()
            if (listed.isEmpty()) return
            listed -= gone(listed.toList())
            if (listed.isEmpty()) return
            store(settings, forget(payload, listed))
        }
    }

    /** The stored merges, oldest first. A line that cannot be read costs that line only. */
    private fun readMerges(payload: String?): LinkedHashMap<TrackId, DuplicateLead> {
        val merges = LinkedHashMap<TrackId, DuplicateLead>()
        if (payload.isNullOrEmpty()) return merges
        // A clipped first line lacks its prefix and is ignored; the newest merges are the ones kept.
        for (line in payload.takeLast(MAX_PAYLOAD_CHARS).lineSequence()) {
            val sameSong = line.startsWith(SAME_SONG_PREFIX)
            if (!sameSong && !line.startsWith(PREFIX)) continue
            val fields = line.substring(PREFIX.length).split('|')
            if (fields.size != 2) continue
            val copy = fields[0].hexToId() ?: continue
            val survivor = fields[1].hexToId() ?: continue
            if (copy == survivor) continue
            // Put last again: a copy named twice counts once, as its newer line says.
            merges.remove(copy)
            merges[copy] = DuplicateLead(survivor, sameSong)
        }
        while (merges.size > MAX_MERGES) merges.remove(merges.keys.first())
        return merges
    }

    /**
     * [merges] within [MAX_MERGES]. Past it the songs that only have another id now leave first, the oldest first: a
     * big folder moved, or a media database made anew, brings thousands of them at once, and they pushed out what
     * the listener had merged. Those a merge leads through stay with it.
     */
    private fun bounded(merges: Map<TrackId, DuplicateLead>): Map<TrackId, DuplicateLead> {
        var over = merges.size - MAX_MERGES
        if (over <= 0) return merges
        val needed = HashSet<TrackId>()
        for ((copy, lead) in merges) {
            if (lead.sameSong) continue
            var current: TrackId? = copy
            while (current != null && needed.add(current)) current = merges[current]?.survivor
        }
        return merges.filterKeys { it in needed || over-- <= 0 }
    }

    private fun encode(all: Map<TrackId, DuplicateLead>, toldApart: Boolean): String {
        val merges = bounded(all)
        val kept = ArrayDeque<String>()
        var characters = if (toldApart) TOLD_APART.length + 1 else 0
        for ((copy, lead) in merges.entries.reversed()) {
            if (kept.size >= MAX_MERGES) break
            val line = (if (lead.sameSong) SAME_SONG_PREFIX else PREFIX) + copy.value.toHex() + "|" + lead.survivor.value.toHex()
            val needed = line.length + if (kept.isEmpty()) 0 else 1
            if (needed > MAX_PAYLOAD_CHARS - characters) break
            kept.addFirst(line)
            characters += needed
        }
        if (toldApart && kept.isNotEmpty()) kept.addFirst(TOLD_APART)
        return kept.joinToString("\n")
    }

    private fun String.toHex(): String = encodeToByteArray().joinToString("") { byte ->
        (byte.toInt() and 0xff).toString(16).padStart(2, '0')
    }

    private fun String.hexToId(): TrackId? {
        if (length % 2 != 0 || isEmpty()) return null
        val bytes = ByteArray(length / 2)
        for (index in bytes.indices) {
            val high = this[index * 2].digitToIntOrNull(16) ?: return null
            val low = this[index * 2 + 1].digitToIntOrNull(16) ?: return null
            bytes[index] = ((high shl 4) or low).toByte()
        }
        return runCatching { TrackId(bytes.decodeToString(throwOnInvalidSequence = true)) }.getOrNull()
    }
}

/**
 * A list of tracks (a playlist's rows, a selection about to be added) with every merged copy standing as the track it went
 * into ([survivorOf]): a copy takes its survivor's place only where the list does not hold that track
 * already, so a restored reference to a copy collapses with the survivor instead of repeating it.
 * Rows that name no copy stay as they are, repeats included; the list itself when it names none.
 */
internal fun List<TrackId>.withMergedCopies(survivorOf: (TrackId) -> TrackId): List<TrackId> {
    val held = HashSet<TrackId>()
    var copies = false
    for (id in this) if (survivorOf(id) == id) held += id else copies = true
    if (!copies) return this
    return mapNotNull { id ->
        val survivor = survivorOf(id)
        if (survivor == id || held.add(survivor)) survivor else null
    }
}
