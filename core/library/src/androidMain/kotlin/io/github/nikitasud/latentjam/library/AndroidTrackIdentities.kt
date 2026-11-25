/*
 * Copyright (c) 2026 LatentJam Project
 * SPDX-License-Identifier: Apache-2.0
 */
package io.github.nikitasud.latentjam.library

import io.github.nikitasud.latentjam.library.tags.TrackIdentityTags
import io.github.nikitasud.latentjam.smart.PayloadHex
import io.github.nikitasud.latentjam.smart.TrackDescriptor
import io.github.nikitasud.latentjam.smart.TrackId
import java.io.BufferedReader
import java.io.IOException
import java.io.Reader
import java.io.Writer
import java.security.MessageDigest
import kotlinx.coroutines.CancellationException

/**
 * Durable aliases at the MediaStore boundary. Existing app IDs remain unchanged, so playlists,
 * history, hidden tracks, favorites and backups need no multi-store migration. Audio/artwork URIs
 * and revisions always come from the CURRENT row; this does not reuse an audio-analysis cache.
 *
 * A release-track MBID is evidence only: one old and one current instance, same mounted volume,
 * same format and compatible duration. Every known duplicate (even an offline/deleted one) vetoes
 * relocation. A partial scan, absent baseline or recording-only tag never guesses, and neither does
 * a match beside a file that could not be read and may be a second copy of that track (see [Unread]).
 *
 * A file's [ContentMark] is the second kind of evidence, for files that carry no MusicBrainz id. It is read in the
 * same opening as the tags, once per revision of the file, and kept beside the registry (see [readMarks]). Either
 * kind is enough for a match and each is held to the same rules: a duplicate by one kind does not veto a match by
 * the other, and two kinds that name two tracks name none.
 *
 * A file that went while a registered copy of it stayed changes no id: the track that went is superseded by the
 * one that stays ([superseded]), and the app moves what it keeps per track. The registry only says so.
 */
internal class AndroidTrackIdentities(
    private val read: () -> Reader?,
    private val write: ((Writer) -> Unit) -> Unit,
    /** The text of the list of unchecked rows (see [unchecked]) as last written; null when there is none. */
    private val readUnchecked: () -> String? = { null },
    /** Replaces that list, atomically; an IOException when it cannot. */
    private val writeUnchecked: (String) -> Unit = {},
    /**
     * The content marks as last written; null when there are none. They are a file of their own because the registry
     * must stay one that release 0.9.6 reads, and its reader refuses a line with an eleventh field: a listener who
     * went back to it would be served the library under row numbers. Each mark is saved for a row and a revision,
     * so a list older or newer than the registry gives a file no mark that is not its own, and a missing or damaged
     * list is no marks: they are read again, a file at a time, by [remember].
     */
    private val readMarks: () -> Reader? = { null },
    /** Replaces the marks, atomically. A failure costs only that they are read again after a restart. */
    private val writeMarks: ((Writer) -> Unit) -> Unit = {},
    /**
     * One opening of [track]'s file: its content mark and, when [tags] asks, its identity tags. Null when the file
     * cannot be opened.
     */
    private val readFile: (track: TrackDescriptor, tags: Boolean) -> FileEvidence?,
) {
    private data class Entry(
        val id: String,
        val source: String,
        val volume: String,
        val extension: String,
        /** The duration, unboxed: [NO_DURATION] for none. */
        private val durationValue: Long,
        val revision: Revision,
        val checked: Revision?,
        val tags: TrackIdentityTags?,
        /**
         * The [ContentMark] of the file at [revision], unboxed (10,000 songs on a 48 MB heap): its size, [UNMARKED]
         * while the file has not been read for it and 0 for a file with no bytes, and the halves of its digest.
         * Never carried to another revision or another row: a changed file is read again.
         */
        val markSize: Long = UNMARKED,
        val markHigh: Long = 0,
        val markLow: Long = 0,
    ) {
        val duration: Long? get() = durationValue.takeIf { it != NO_DURATION }

        /** Whether the file was read for its mark at [revision]. */
        val marked: Boolean get() = markSize != UNMARKED

        /** The mark as evidence: null for a file not read, and for one with no bytes. */
        val mark: ContentMark? get() = if (markSize > 0) ContentMark(markSize, markHigh, markLow) else null

        fun marked(mark: ContentMark): Entry = copy(markSize = mark.size, markHigh = mark.high, markLow = mark.low)

        /** Whether [other] is written to the registry as this entry is: all of it but the mark. */
        fun sameLine(other: Entry): Boolean = id == other.id && source == other.source && volume == other.volume &&
            extension == other.extension && durationValue == other.durationValue && revision == other.revision &&
            checked == other.checked && tags == other.tags

        fun sameMark(other: Entry): Boolean =
            markSize == other.markSize && markHigh == other.markHigh && markLow == other.markLow

        /**
         * This entry once its file is gone and the track [successor] took its place (see [resolve]). The id stays
         * taken for good: ids are never handed out twice. The row and the evidence go, so that the entry is no
         * longer a "known duplicate" that would veto every later relocation of its successor, and a row that came
         * back under the old number would be a new track. The successor's id is kept as the text of the revision,
         * which for an entry with no row is the revision of nothing: release 0.9.6 reads such an entry, gives it
         * no part in anything and writes it back as it was, so the pair survives a stay on 0.9.6 too.
         */
        fun supersededBy(successor: String): Entry = copy(
            source = "", revision = Revision.of(SUCCESSOR_PENDING + successor), checked = null, tags = null,
            markSize = UNMARKED, markHigh = 0, markLow = 0,
        )

        /** The id of the track that took this one's place; null for an entry that was not superseded. */
        val successor: String?
            get() {
                if (source.isNotEmpty()) return null
                val text = revision.plain ?: return null
                return when {
                    text.startsWith(SUCCESSOR_PENDING) -> text.substring(SUCCESSOR_PENDING.length)
                    text.startsWith(SUCCESSOR_TOLD) -> text.substring(SUCCESSOR_TOLD.length)
                    else -> null
                }
            }

        /** Whether this entry was superseded and the app has not yet acknowledged it. */
        val awaitsSuccessor: Boolean
            get() = source.isEmpty() && revision.plain?.startsWith(SUCCESSOR_PENDING) == true
    }

    /** What one opening of a file added to its entry [old]: its tags, its mark, or both. */
    private class Learned(val old: Entry, val tags: TrackIdentityTags?, val mark: ContentMark?) {
        fun entry(): Entry {
            val tagged = if (tags == null) old else old.copy(tags = tags, checked = old.revision)
            return if (mark == null) tagged else tagged.marked(mark)
        }
    }

    /** Whether a mark was learned that the list on storage does not hold yet. */
    private var marksUnsaved = false

    /**
     * What [remember] needs of the last scanned rows: their locator and the revision they were
     * registered under, which is each row's (immutable) entry as the scan registered it. Not the rows
     * themselves: the app republishes richer copies of every descriptor, so a retained list here was a
     * second copy of a 10,000-song library.
     */
    private var currentRows = emptyArray<Entry>()

    /**
     * The scanned rows' audio URIs where one is not MediaStore's own for its source (then
     * [MEDIA_STORE_URI]); null when none is, the usual case.
     */
    private var currentAudio: Array<String?>? = null

    /**
     * The published registry. Replaced by a new map on every scan; [remember] updates entries in place, under the
     * registry's monitor and only after they are on storage (see [commitInPlace]).
     */
    private var entries: MutableMap<String, Entry>? = null
    /** Source → app ID, only where they differ (a relocated file); everything else maps to itself. */
    private var sourceAliases = emptyMap<String, String>()
    /** One instance per distinct volume/extension: 10,000 rows share a handful of these. */
    private val shared = HashMap<String, String>()

    /**
     * The sources of registered entries that no scan has held since MediaStore last changed its database, so that
     * nothing has yet said whether their numbers still name their files. A scan under a new database checks the rows
     * it holds and records the version, but the provider may still be indexing, or a card may be out: the rows that
     * arrive later come under a database that is by then "the same", and were believed unchecked. Each waits here
     * until a scan holds its source, is judged then by the test of a new database ([sameFile]), and leaves.
     *
     * Null when no list is on record. The list is written before the caller records the version, and an empty list is
     * written as one, so a recorded version with no list (or a damaged one) means it was lost, or that the version
     * was recorded by a build that kept none: nothing says which rows were checked, and so every row is, once. That
     * costs little: a file unchanged since its last scan passes by its revision, and only one that was edited in place
     * with another length in between can lose its id, as at any change of the provider's version. With no version to
     * record (before Android 10) there is never a list, and the test of an unversioned provider is all there is.
     */
    private var unchecked: Set<String>? = null
    private var uncheckedRead = false

    private fun unchecked(): Set<String>? {
        if (!uncheckedRead) {
            unchecked = try {
                readUnchecked()?.let(::decodeUnchecked)
            } catch (_: IOException) {
                null
            }
            uncheckedRead = true
        }
        return unchecked
    }

    /** What is known of the row at [source] in a scan that knows [scan] of the provider: see [unchecked]. */
    private fun rowIdsFor(source: String, scan: RowIds): RowIds {
        if (scan == RowIds.NEW_DATABASE) return scan
        val waiting = unchecked()
        return when {
            waiting == null -> if (scan == RowIds.SAME_DATABASE) RowIds.NEW_DATABASE else scan
            source in waiting -> RowIds.NEW_DATABASE
            else -> scan
        }
    }

    /**
     * After a scan of the rows [scanned] is registered ([registered]): the entries it judged leave the list, and
     * under a new database (or with no list on record) every entry it did not hold joins it. An IOException when
     * the list cannot be saved: the caller must not record the provider's version after such a scan.
     */
    private fun recordUnchecked(registered: Map<String, Entry>, scanned: Set<String>, scan: RowIds) {
        val before = unchecked()
        val all = scan == RowIds.NEW_DATABASE || (scan == RowIds.SAME_DATABASE && before == null)
        if (!all && before.isNullOrEmpty()) return
        val after = HashSet<String>()
        for (entry in registered.values) {
            val source = entry.source
            if (source.isNotEmpty() && source !in scanned && (all || source in before!!)) after += source
        }
        if (after == before) return
        writeUnchecked(encodeUnchecked(after))
        unchecked = after
    }

    /**
     * Whether [resolve] has a match to look for in these rows, and so needs to be told which audio rows exist at all
     * and whether storage is away. False for the ordinary scan: when no registered file with evidence is missing
     * from [tracks], and when no row of [tracks] is unregistered. A deleted file stays on record for good, so by its
     * content mark an unregistered row counts only when it is as large as a missing file, to the byte, or names no
     * size: any other new file is not opened during a scan.
     */
    @Synchronized
    fun needsRelocationProbe(tracks: List<TrackDescriptor>, rowIds: RowIds = RowIds.UNVERSIONED): Boolean {
        val known = load()
        val ids = tracks.mapTo(HashSet()) { it.id.value }
        val missing = known.values.filter { it.source !in ids && (it.tags?.releaseTrack != null || it.markSize > 0) }
        if (missing.isEmpty()) return false
        val tagged = missing.any { it.tags?.releaseTrack != null }
        val sizes = markSizes(missing)
        val unregistered = tracks.any { track ->
            (tagged || sizes.mayBe(revision(track).bytes)) &&
                entryForSource(known, sourceAliases, track.id.value)?.takeIf { sameFile(it, track, rowIds) } == null
        }
        return unregistered || mayBeSuperseded(known, missing, ids)
    }

    /**
     * Whether one of [missing] may have a successor among the rows [ids] (see [resolve]), by what the registry holds
     * and without opening a file: exactly one other registered entry carries its evidence, and that one is a row of
     * the scan, on the same volume and in the same format.
     */
    private fun mayBeSuperseded(known: Map<String, Entry>, missing: List<Entry>, ids: Set<String>): Boolean {
        val candidates = missing.filter { it.source.isNotEmpty() }
        if (candidates.isEmpty()) return false
        val tagKeys = candidates.mapNotNullTo(HashSet()) { it.tags?.releaseTrack }
        val sizes = markSizes(candidates)
        val byTag = HashMap<String, MutableList<Entry>>()
        val byMark = HashMap<ContentMark, MutableList<Entry>>()
        for (entry in known.values) {
            entry.tags?.releaseTrack?.let { if (it in tagKeys) byTag.getOrPut(it, ::ArrayList) += entry }
            if (entry.markSize > 0 && sizes.holds(entry.markSize)) byMark.getOrPut(entry.mark!!, ::ArrayList) += entry
        }
        fun successor(old: Entry, group: List<Entry>?): Boolean {
            if (group?.size != 2) return false
            val other = if (group[0] === old) group[1] else group[0]
            return other.source in ids && old.volume.isNotEmpty() && old.volume == other.volume &&
                old.extension.isNotEmpty() && old.extension == other.extension
        }
        return candidates.any { old ->
            successor(old, old.tags?.releaseTrack?.let(byTag::get)) || successor(old, old.mark?.let(byMark::get))
        }
    }

    /**
     * Whether [track], the row now at [old]'s source, is the file [old] was registered for. A row id names one file
     * only for as long as MediaStore keeps its database: ids are never handed out twice within one, but a rebuilt
     * one (its data cleared in the system settings, a recovery after damage, the app's data restored onto another
     * phone) numbers the files anew, and playlists, favourites and history keyed by the old id would attach to
     * whatever file the number now names.
     *
     * What the scan knows of the provider ([scan]) decides, except for a row still waiting to be checked under the
     * provider's present database ([unchecked]), which is judged as under a new one:
     *
     * - [RowIds.SAME_DATABASE]: the row is believed, as it always was. An edit in place may change anything.
     * - [RowIds.NEW_DATABASE]: it is the same file when its revision (size, modified, generation) is the one
     *   registered, or when the format is and either the size in bytes is the same or the length is within a second.
     *   A retag in place changes the revision and may move the length a little; a file re-encoded to another format
     *   is another file. The size is there for a provider update, which changes the version with its schema while
     *   every row keeps its number: it reads the files again, and a length it now measures more than a second
     *   off, with the new generation it stamps, would cost that song its id. A rebuilt database handing the number
     *   to another file of the same format and exactly the same number of bytes is not a realistic collision (two
     *   constant-bitrate files that long to the byte are also the same length, which passed already).
     * - [RowIds.UNVERSIONED] (before Android 10 the provider cannot say which database it is): the test runs at
     *   every scan, so it must spare a file trimmed in place, which keeps its row and changes its length. The
     *   length is therefore believed only when the size also changed by more than half: a trim seldom takes that
     *   much, and a cover that doubles a file leaves its length alone. Two songs of one format and a similar size
     *   pass; that much reuse is not detected there.
     */
    private fun sameFile(old: Entry, track: TrackDescriptor, scan: RowIds): Boolean {
        if (old.volume != volume(track)) return false
        val rowIds = rowIdsFor(old.source, scan)
        if (rowIds == RowIds.SAME_DATABASE) return true
        val revision = revision(track)
        if (!revision.isEmpty() && old.revision == revision) return true
        val extension = extension(track)
        if (old.extension.isNotEmpty() && extension.isNotEmpty() && old.extension != extension) return false
        if (rowIds == RowIds.NEW_DATABASE && old.revision.sameSizeAs(revision)) return true
        if (rowIds == RowIds.UNVERSIONED && !old.revision.sizeChangedByMoreThanHalf(revision)) return true
        val before = old.duration
        val now = track.durationMs
        return before == null || now == null || kotlin.math.abs(before - now) <= SAME_FILE_DURATION_MS
    }

    /** Query and this call must be serialized by the library, so an older query cannot win. */
    @Synchronized
    fun resolve(
        tracks: List<TrackDescriptor>,
        allAudioIds: Set<String>?,
        storageAvailable: Boolean,
        rowIds: RowIds = RowIds.UNVERSIONED,
        cancellationCheck: () -> Unit = {},
    ): List<TrackDescriptor> {
        val previous = load()
        val aliases = sourceAliases
        // A query longer than one cursor window is refilled by running it again: rows inserted meanwhile (the system
        // scanner indexing a large copy) can deliver one row twice. The first stands; refusing the whole scan for it
        // ended the app on Refresh.
        val seenIds = HashSet<String>(tracks.size * 2)
        @Suppress("NAME_SHADOWING")
        val tracks = tracks.filter { seenIds.add(it.id.value) }
        val currentIds: Set<String> = seenIds
        fun bySource(source: String): Entry? = entryForSource(previous, aliases, source)
        fun retained(track: TrackDescriptor): Entry? = bySource(track.id.value)?.takeIf { sameFile(it, track, rowIds) }
        val unknown = tracks.filter { retained(it) == null }
        val missing = previous.values.filter { it.source !in currentIds }
        // Gone for certain: no audio row of any kind is left of them (a file in the system's trash still has one),
        // and no storage that may hold them is away.
        val gone = if (storageAvailable && allAudioIds != null) missing.filter { it.source !in allAudioIds } else emptyList()
        val tagged = gone.any { it.tags?.releaseTrack != null }
        // What a file must weigh, to the byte, to hold the bytes of one that is gone.
        val goneSizes = markSizes(gone)
        val canRelocate = unknown.isNotEmpty() && (tagged || unknown.any { goneSizes.mayBe(revision(it).bytes) })
        val facts = HashMap<String, TrackIdentityTags?>()
        val marks = HashMap<String, ContentMark>()
        if (canRelocate) {
            // Read all stale rows, including hidden/excluded ones: an unread duplicate must not
            // make a seemingly unique match. Cached current revisions require no file I/O. For the content mark
            // only a row as large as a file that is gone can be its copy, and no other is opened for it.
            for (track in tracks) {
                cancellationCheck()
                val old = retained(track)
                val current = revision(track)
                val tagsCached = old?.checked != null && !current.isEmpty() && old.checked == current
                val markCached = old != null && old.marked && !current.isEmpty() && old.revision == current
                val wantTags = tagged && !tagsCached
                val wantMark = !markCached && goneSizes.mayBe(current.bytes)
                val read = if (wantTags || wantMark) safelyRead(track, tags = wantTags) else null
                if (tagged) facts[track.id.value] = if (tagsCached) old!!.tags else read?.tags
                read?.mark?.let { marks[track.id.value] = it }
            }
        }
        /** [track]'s tags as its file holds them now; null when that is not known. */
        fun tagsOf(track: TrackDescriptor): TrackIdentityTags? {
            val source = track.id.value
            if (facts.containsKey(source)) return facts[source]
            val old = retained(track) ?: return null
            val current = revision(track)
            return if (old.checked != null && !current.isEmpty() && old.checked == current) old.tags else null
        }
        /** [track]'s mark as its file is now, [ContentMark.NONE] for an empty file; null when that is not known. */
        fun markOf(track: TrackDescriptor): ContentMark? {
            marks[track.id.value]?.let { return it }
            val old = retained(track) ?: return null
            val current = revision(track)
            if (!old.marked || current.isEmpty() || old.revision != current) return null
            return old.mark ?: ContentMark.NONE
        }
        // A registered file that is gone may also have its successor among the rows that were registered before
        // this scan: see below.
        val canSupersede = gone.any { it.source.isNotEmpty() && (it.tags?.releaseTrack != null || it.markSize > 0) }
        val matching = canRelocate || canSupersede
        // By release-track id: the registered and the current files that carry each, and the current files whose
        // tags are not known (see [Unread]).
        val oldByTag: Map<String, List<Entry>> = if (matching && tagged) {
            previous.values.filter { it.tags?.releaseTrack != null }.groupBy { it.tags!!.releaseTrack!! }
        } else {
            emptyMap()
        }
        val newByTag = HashMap<String, MutableList<TrackDescriptor>>()
        val unreadTags = HashMap<String, Unread>()
        if (matching && tagged) for (track in tracks) {
            val tags = tagsOf(track)
            if (tags == null) unreadTags.getOrPut(volume(track), ::Unread).add(track.durationMs)
            else tags.releaseTrack?.let { newByTag.getOrPut(it, ::ArrayList) += track }
        }
        // By content mark, the same: only among files as large as one that is gone.
        val oldByMark = HashMap<ContentMark, MutableList<Entry>>()
        val newByMark = HashMap<ContentMark, MutableList<TrackDescriptor>>()
        val unreadMarks = HashMap<String, UnreadSizes>()
        if (matching && goneSizes.isNotEmpty()) {
            for (entry in previous.values) {
                if (entry.markSize > 0 && goneSizes.holds(entry.markSize)) oldByMark.getOrPut(entry.mark!!, ::ArrayList) += entry
            }
            for (track in tracks) {
                val mark = markOf(track)
                if (mark == null) {
                    val bytes = revision(track).bytes
                    if (goneSizes.mayBe(bytes)) unreadMarks.getOrPut(volume(track), ::UnreadSizes).add(bytes)
                } else if (mark.size > 0 && goneSizes.holds(mark.size)) {
                    newByMark.getOrPut(mark, ::ArrayList) += track
                }
            }
        }
        /**
         * What a match asks of the two files whatever the evidence: [old]'s row is gone from the device, and [track]
         * is on its volume, in its format and as long, both lengths known, and their recording ids do not differ.
         */
        fun fits(old: Entry, track: TrackDescriptor, recording: String?): Boolean {
            val duration = track.durationMs
            val oldDuration = old.duration
            return !(allAudioIds == null || old.source in allAudioIds ||
                old.volume.isEmpty() || old.volume != volume(track) ||
                old.extension.isEmpty() || old.extension != extension(track) ||
                oldDuration == null || duration == null || oldDuration <= 0 || duration <= 0 ||
                kotlin.math.abs(oldDuration - duration) > SAME_TRACK_DURATION_MS ||
                (old.tags?.recording != null && recording != null && old.tags.recording != recording))
        }
        val matches = HashMap<String, Entry>()
        if (canRelocate) {
            val claims = HashMap<String, Int>()
            for (track in unknown) {
                val tags = tagsOf(track)
                // Exactly one registered and exactly one current file carry the evidence, and no file that could
                // not be read may be a second copy: for the release-track id, and for the content mark.
                val byTag = tags?.releaseTrack?.let { key ->
                    oldByTag[key]?.singleOrNull()?.takeIf { old ->
                        newByTag[key]?.size == 1 && fits(old, track, tags.recording) &&
                            unreadTags[volume(track)]?.mayHoldACopyOf(old.duration!!, track.durationMs!!) != true
                    }
                }
                val byMark = markOf(track)?.takeIf { it.size > 0 }?.let { key ->
                    oldByMark[key]?.singleOrNull()?.takeIf { old ->
                        newByMark[key]?.size == 1 && fits(old, track, tags?.recording) &&
                            unreadMarks[volume(track)]?.mayHoldACopyOf(key.size) != true
                    }
                }
                // The stricter reading wherever one track's history could reach another file: a file whose id names
                // one registered track and whose bytes name another is neither.
                if (byTag != null && byMark != null && byTag !== byMark) continue
                val old = byTag ?: byMark ?: continue
                matches[track.id.value] = old
                claims[old.id] = (claims[old.id] ?: 0) + 1
            }
            // And a registered track that two new files name, one by its id and one by its bytes, is neither of them.
            matches.values.removeAll { claims.getValue(it.id) > 1 }
        }
        // The copy that was registered while the original was still there (issue #17): a file manager copied the
        // file, the app scanned and saw two files, and the original was deleted afterwards. No row changes hands
        // then, the copy has an id of its own already. The track that is gone is SUPERSEDED by the registered,
        // current track that carries its evidence, and the app moves what it keeps per track (see [superseded]).
        //
        // The rules are those of a relocation, and where they could be read two ways the stricter one holds, because
        // this ends in one track's playlists and listens being another's: the row is gone from every audio row with
        // no storage away, it was not relocated in this scan, exactly two registered entries carry the evidence (the
        // one that is gone and its successor: a third, present or long deleted, vetoes), exactly one current file
        // carries it, that file is the successor's row and holds the evidence at its revision of now, same volume,
        // same format, both lengths known and within the tolerance, no differing recording id, and no current file
        // of unknown evidence that may be a second copy. Nothing is opened for it: a row not read yet counts as
        // unknown, and the background pass reads it before the next scan.
        val superseded = HashMap<String, Entry>()
        if (canSupersede) {
            val relocated = matches.values.mapTo(HashSet()) { it.id }
            fun successor(
                old: Entry,
                group: List<Entry>?,
                current: List<TrackDescriptor>?,
                unreadCopy: (TrackDescriptor) -> Boolean,
            ): Entry? {
                if (group?.size != 2) return null
                val other = if (group[0] === old) group[1] else if (group[1] === old) group[0] else return null
                val track = current?.singleOrNull() ?: return null
                if (retained(track) !== other || !fits(old, track, tagsOf(track)?.recording) || unreadCopy(track)) return null
                return other
            }
            for (old in gone) {
                if (old.source.isEmpty() || old.id in relocated) continue
                val byTag = old.tags?.releaseTrack?.let { key ->
                    successor(old, oldByTag[key], newByTag[key]) {
                        unreadTags[volume(it)]?.mayHoldACopyOf(old.duration!!, it.durationMs!!) == true
                    }
                }
                val byMark = old.mark?.let { key ->
                    successor(old, oldByMark[key], newByMark[key]) { unreadMarks[volume(it)]?.mayHoldACopyOf(key.size) == true }
                }
                // Two kinds of evidence naming two successors name none.
                if (byTag != null && byMark != null && byTag !== byMark) continue
                superseded[old.id] = byTag ?: byMark ?: continue
            }
        }

        val next = LinkedHashMap<String, Entry>(previous)
        // IDs taken: every registered one, every current source, and those minted in this pass.
        val minted = HashSet<String>()
        val rows = arrayOfNulls<Entry>(tracks.size)
        var audio: Array<String?>? = null
        val resolved = tracks.mapIndexed { index, track ->
            cancellationCheck()
            val source = track.id.value
            val old = retained(track) ?: matches[source]
            // The scan's own strings where the values agree: the decoded ones are a private copy.
            val id = old?.id?.let { if (it == source) source else it }
                ?: freshId(source) { it in previous || it in currentIds || it in minted }
            if (id != source && id !in previous) minted += id
            // A source number reappearing on a different volume, or for another file, must not steal an old app ID.
            // The mark goes with the row: it is kept for a row at a revision, and an entry with no row has none
            // after a restart either.
            bySource(source)?.takeIf { it.id != id }?.let {
                next[it.id] = it.copy(source = "", markSize = UNMARKED, markHigh = 0, markLow = 0)
            }
            val tags = if (facts.containsKey(source)) facts[source] else old?.tags
            val read = marks[source]
            // One instance for the entry, its check mark and the row: a compact descriptor forms a new string per read.
            val revision = revision(track)
            val checked = if (facts[source] != null) revision else old?.checked?.let {
                if (it == revision) revision else it
            }
            // The mark is the file's at this revision of this row, read now or before, or it is not known.
            val marked = retained(track)?.takeIf { it.marked && !revision.isEmpty() && it.revision == revision }
            val entry = Entry(
                id, source, volume(track), extension(track), track.durationMs ?: NO_DURATION, revision, checked, tags,
                read?.size ?: marked?.markSize ?: UNMARKED,
                read?.high ?: marked?.markHigh ?: 0,
                read?.low ?: marked?.markLow ?: 0,
            )
            next[id] = entry
            rows[index] = entry
            val audioUri = track.audioUri
            if (audioUri != "$MEDIA_STORE_SONGS$source") {
                val own = audio ?: arrayOfNulls<String>(tracks.size).also { created ->
                    created.fill(MEDIA_STORE_URI)
                    audio = created
                }
                own[index] = audioUri
            }
            if (id == source) track else track.copy(id = TrackId(id))
        }
        // Saved with the scan, in the one write: a pair is never on storage without the registry it was read from.
        for ((id, successor) in superseded) next[id] = previous.getValue(id).supersededBy(successor.id)
        if (marks.isNotEmpty()) marksUnsaved = true
        commit(next)
        @Suppress("UNCHECKED_CAST")
        currentRows = rows as Array<Entry>
        currentAudio = audio
        recordUnchecked(next, currentIds, rowIds)
        return resolved
    }

    /**
     * [tracks] under the app ids that are on storage already, for a scan whose registry [resolve] could not save
     * (storage full) or read (a damaged file): the library stays on screen, and nothing is shown that a restart
     * would take back. A row keeps the id of its registered entry. An unregistered one goes by its own number, as
     * [resolve] would name it, unless that number is an app id the registry gave to another song: such a row waits
     * for a scan that can be saved. Nothing is relocated, registered or written, so the caller must not take the
     * result for a complete scan.
     *
     * With no readable registry every row goes by its own number, and the file is left exactly as it is: a song
     * that had been relocated is then without what is kept under its old id, which nothing here can name.
     */
    @Synchronized
    fun durable(tracks: List<TrackDescriptor>, rowIds: RowIds = RowIds.UNVERSIONED): List<TrackDescriptor> {
        val known = try {
            load()
        } catch (_: IOException) {
            null
        }
        val aliases = sourceAliases
        val seen = HashSet<String>(tracks.size * 2)
        return tracks.mapNotNull { track ->
            val source = track.id.value
            if (!seen.add(source)) return@mapNotNull null
            if (known == null) return@mapNotNull track
            val entry = entryForSource(known, aliases, source)?.takeIf { sameFile(it, track, rowIds) }
            when {
                entry != null -> if (entry.id == source) track else track.copy(id = TrackId(entry.id))
                source in known -> null
                else -> track
            }
        }
    }

    /** Cheap launch first; learn metadata in the existing background enrichment phase. */
    fun remember(cancellationCheck: () -> Unit = {}) {
        // No copy of the published map: scans replace it with a new one, and only this pass's own
        // commits (on this thread, under the monitor) change it in place.
        val (rows, known, aliases) = synchronized(this) { Triple(currentRows, load(), sourceAliases) }
        val audio = synchronized(this) { currentAudio }
        val updates = ArrayList<Learned>()
        val updatedRows = ArrayList<Int>()
        // Committed every REMEMBER_CHUNK reads and at the end, including completed reads before
        // cancellation. Do not hold the registry monitor across file reads or rewrite a large registry
        // per track; neither hold a first pass's reads for the whole library (~100 bytes a song).
        fun commitUpdates() {
            if (updates.isEmpty()) return
            synchronized(this) {
                val current = load()
                val changes = HashMap<String, Entry>()
                for (learned in updates) {
                    if (current[learned.old.id] == learned.old) changes[learned.old.id] = learned.entry()
                }
                commitInPlace(changes)
                // The scanned rows read the entries now registered, so the replaced ones can go.
                if (rows === currentRows) {
                    for ((k, index) in updatedRows.withIndex()) changes[updates[k].old.id]?.let { rows[index] = it }
                }
            }
            updates.clear()
            updatedRows.clear()
        }
        try {
            for ((index, row) in rows.withIndex()) {
                cancellationCheck()
                val old = entryForSource(known, aliases, row.source) ?: continue
                if (old.volume != row.volume || old.revision != row.revision) continue
                // A row with no revision says nothing of whether its file changed: it is read at every pass.
                val dated = !old.revision.isEmpty()
                val tagsKnown = dated && old.checked == old.revision
                val markKnown = dated && old.marked
                if (tagsKnown && markKnown) continue
                val probe = TrackDescriptor(
                    id = TrackId(row.source),
                    audioUri = (audio?.get(index) ?: MEDIA_STORE_URI).let {
                        if (it === MEDIA_STORE_URI) "$MEDIA_STORE_SONGS${row.source}" else it
                    },
                    sourceRevision = row.revision.toString(),
                    storageVolume = row.volume,
                )
                // A file whose tags do not fit in memory fails the same way at every launch: it is recorded as
                // read, with no tags, like a file that has none. Tags already on record are not read again for a
                // mark that is missing (a registry of 0.9.6, a lost list of marks).
                val evidence = safelyRead(probe, tags = !tagsKnown, tooLarge = TrackIdentityTags()) ?: continue
                val tags = if (tagsKnown) null else evidence.tags
                val mark = if (markKnown) null else evidence.mark
                if (tags == null && mark == null) continue
                updates += Learned(old, tags, mark)
                updatedRows += index
                if (updates.size >= REMEMBER_CHUNK) commitUpdates()
            }
        } finally {
            commitUpdates()
        }
    }

    /**
     * The tracks that are superseded and not yet acknowledged, each with the track that took its place: the last
     * one, where that track was superseded in its turn (whether or not that was acknowledged), so that what moves
     * never comes to rest on a track that is gone. Read from the registry itself, so it is the same after the process
     * died. A track whose successor the registry does not hold is not reported.
     */
    @Synchronized
    fun superseded(): List<SupersededTrack> {
        val known = load()
        val pairs = ArrayList<SupersededTrack>()
        for (entry in known.values) {
            if (!entry.awaitsSuccessor) continue
            var successor = known[entry.successor]
            // A chain is no longer than the registry: a ring (a file changed by hand) ends here, unreported.
            var steps = known.size
            while (successor?.successor != null && steps-- > 0) successor = known[successor.successor]
            if (successor == null || successor.successor != null) continue
            pairs += SupersededTrack(gone = TrackId(entry.id), successor = TrackId(successor.id))
        }
        return pairs
    }

    /** [gone] were acted on: they are not reported again. An IOException when that cannot be saved. */
    @Synchronized
    fun forgetSuperseded(gone: Collection<TrackId>) {
        val known = load()
        val changes = HashMap<String, Entry>()
        for (id in gone) {
            val entry = known[id.value]?.takeIf { it.awaitsSuccessor } ?: continue
            changes[entry.id] = entry.copy(revision = Revision.of(SUCCESSOR_TOLD + entry.successor))
        }
        commitInPlace(changes)
    }

    @Synchronized
    fun logicalId(source: String): TrackId {
        load()
        return TrackId(sourceAliases[source] ?: source)
    }

    @Synchronized
    fun sourceId(id: TrackId): String = load()[id.value]?.source ?: id.value

    /** The storage volumes the registered tracks are on, as a scan names them (lower case). */
    @Synchronized
    fun volumes(): Set<String> = load().values.mapNotNullTo(HashSet()) { it.volume.takeIf(String::isNotEmpty) }

    /**
     * What one opening of [track]'s file found, its tags too when [tags] asks: null when the file could not be
     * opened, and each of the two null when it alone could not be read. [tooLarge] is the answer for tags that
     * break the reader with an Error (a tag larger than the heap is an OutOfMemoryError): one file another app
     * wrote must not end the scan or the process.
     */
    private fun safelyRead(track: TrackDescriptor, tags: Boolean, tooLarge: TrackIdentityTags? = null): FileEvidence? = try {
        val evidence = readFile(track, tags)
        when (val failure = evidence?.tagsFailure) {
            null -> evidence
            is CancellationException -> throw failure
            is Exception -> FileEvidence(evidence.mark, null)
            else -> FileEvidence(evidence.mark, tooLarge)
        }
    } catch (cancelled: CancellationException) {
        throw cancelled
    } catch (_: Exception) {
        null
    } catch (_: Throwable) {
        tooLarge?.let { FileEvidence(null, it) }
    }

    private fun load(): MutableMap<String, Entry> {
        entries?.let { return it }
        return (read()?.use { decode(it, ::shared) } ?: LinkedHashMap()).also {
            publish(it)
            attachMarks(it)
        }
    }

    /**
     * Gives the entries of [known] the marks saved for them: for the row and the revision the entry holds now, and
     * for no other. A list that cannot be read, or is damaged anywhere, gives none.
     */
    private fun attachMarks(known: MutableMap<String, Entry>) {
        val saved = try {
            readMarks()?.use(::decodeMarks)
        } catch (_: Exception) {
            null
        } ?: return
        for (line in saved) {
            val entry = entryForSource(known, sourceAliases, line.source) ?: continue
            if (entry.revision == line.revision) known[entry.id] = entry.marked(line.mark)
        }
    }

    /**
     * Writes the marks when one was learned since they were last written. Never an error: the registry is saved
     * already, and a mark that is not on storage is read again after a restart.
     */
    private fun saveMarks() {
        if (!marksUnsaved) return
        val current = entries ?: return
        try {
            writeMarks { writer -> encodeMarks(current.values, writer) }
            marksUnsaved = false
        } catch (_: IOException) {
            // Tried again with the next thing saved.
        }
    }

    /**
     * Stores [changes] (entries of ids already registered, with their ids and sources unchanged) and only then
     * replaces them in the published map, in place: a full copy of a 100,000-song registry per commit was as large
     * as the registry itself. Callers hold the monitor.
     */
    private fun commitInPlace(changes: Map<String, Entry>) {
        if (changes.isEmpty()) return
        val current = load()
        // A mark alone changes no line of the registry: the 10,000 marks a registry of 0.9.6 gains do not rewrite it.
        if (changes.any { (id, entry) -> current[id]?.sameLine(entry) != true }) {
            write { writer -> encode(current.values.map { changes[it.id] ?: it }, writer) }
        }
        if (changes.any { (id, entry) -> current[id]?.sameMark(entry) != true }) marksUnsaved = true
        for ((id, entry) in changes) current[id] = entry
        saveMarks()
    }

    /** [next] must be a map this registry owns; only [commitInPlace] changes it afterwards. */
    private fun commit(next: MutableMap<String, Entry>) {
        // Publication follows durable storage. A failed save must never expose aliases that
        // disappear after a restart, or rewrite any of the user's other stores.
        if (entries?.let { sameLines(it, next) } != true) write { writer -> encode(next.values, writer) }
        // Published even when unchanged: these entries share their strings with the scan's rows,
        // where the decoded ones held a private copy of every ID, volume and revision.
        publish(next)
        saveMarks()
    }

    private fun publish(next: MutableMap<String, Entry>) {
        entries = next
        val aliases = HashMap<String, String>()
        for (entry in next.values) if (entry.source.isNotEmpty() && entry.source != entry.id) aliases[entry.source] = entry.id
        sourceAliases = aliases
    }

    private fun freshId(source: String, taken: (String) -> Boolean): String {
        if (source !in load()) return source
        var suffix = 0
        var candidate: String
        do { candidate = "relocated:$source:${suffix++}" } while (taken(candidate))
        return candidate
    }

    private fun shared(value: String): String = shared.getOrPut(value) { value }

    private fun volume(track: TrackDescriptor): String = shared(track.storageVolume.orEmpty().lowercase())

    private fun extension(track: TrackDescriptor): String = shared(
        track.fileName.orEmpty().takeIf { '.' in it }?.substringAfterLast('.')?.lowercase().orEmpty(),
    )

    /**
     * The files of one volume whose tags a scan could not read, by their lengths. Such a file may carry the
     * release-track id of a track that moved, and then that track has two files and no match is unique. It used to
     * stop every relocation on its volume, which in practice stopped them all: a library of some size nearly always
     * holds one file the reader gives up on (a fragmented download, a damaged file), at every scan (issue #17). Only
     * a file about as long as the moved track can be a copy of it, so only such a file stops that track's match: one
     * within [SAME_TRACK_DURATION_MS] of the old or the new length, in any format (a readable copy in another format
     * vetoes too), or one whose length MediaStore does not know.
     */
    private class Unread {
        private var unknownLength = false
        private val lengths = ArrayList<Long>()

        fun add(durationMs: Long?) {
            if (durationMs == null || durationMs <= 0) unknownLength = true else lengths += durationMs
        }

        fun mayHoldACopyOf(oldDuration: Long, newDuration: Long): Boolean = unknownLength || lengths.any {
            kotlin.math.abs(it - oldDuration) <= SAME_TRACK_DURATION_MS || kotlin.math.abs(it - newDuration) <= SAME_TRACK_DURATION_MS
        }
    }

    /**
     * [Unread] for the content mark: the files of one volume that could not be read for theirs, by their sizes. A
     * file holds the bytes of another only when it is as large to the byte, so only an unread file of that size, or
     * one whose size MediaStore does not say, may be a second copy of a file that moved.
     */
    private class UnreadSizes {
        private var unknownSize = false
        private val sizes = HashSet<Long>()

        fun add(bytes: Long?) {
            if (bytes == null) unknownSize = true else sizes += bytes
        }

        fun mayHoldACopyOf(size: Long): Boolean = unknownSize || size in sizes
    }

    private companion object {
        const val HEADER = "latentjam-track-identities-v1"

        /** The sizes of the content marks of [entries], sorted: what a file must weigh to hold the bytes of one. */
        fun markSizes(entries: Collection<Entry>): LongArray {
            var count = 0
            for (entry in entries) if (entry.markSize > 0) count++
            if (count == 0) return NO_SIZES
            val sizes = LongArray(count)
            var index = 0
            for (entry in entries) if (entry.markSize > 0) sizes[index++] = entry.markSize
            sizes.sort()
            return sizes
        }

        private val NO_SIZES = LongArray(0)

        fun LongArray.holds(size: Long): Boolean = binarySearch(size) >= 0

        /** Whether a row that names [bytes] (null when it names none) may be a file of one of these sizes. */
        fun LongArray.mayBe(bytes: Long?): Boolean = isNotEmpty() && (bytes == null || holds(bytes))

        /** How far apart the lengths of two files of one track may be: what a match asks of the moved file itself. */
        private const val SAME_TRACK_DURATION_MS = 1_000L
        private const val MEDIA_STORE_SONGS = "content://media/external/audio/media/"
        private const val NO_DURATION = Long.MIN_VALUE

        /** [Entry.markSize] of a file not read for its mark. */
        private const val UNMARKED = Long.MIN_VALUE

        /**
         * The revision of an entry with no row that was superseded ([Entry.supersededBy]): one of these and the
         * successor's id, until the app acknowledged the pair and after. Told ones keep the id, so that a chain of
         * successors can be followed through them.
         */
        private const val SUCCESSOR_PENDING = "superseded-by:"
        private const val SUCCESSOR_TOLD = "superseded-told:"

        /** How far MediaStore's length for one file moves between two readings of it (a retag, another extractor). */
        private const val SAME_FILE_DURATION_MS = 1_000L

        /** Tag reads per registry commit in [remember]. */
        private const val REMEMBER_CHUNK = 16_384

        /** Marks a scanned row whose audio URI is MediaStore's own for its source (formed when read, not held). */
        private val MEDIA_STORE_URI = String(charArrayOf('-'))

        fun revision(track: TrackDescriptor): Revision = Revision.of(track.sourceRevision.orEmpty())

        /** The registered entry whose source is [source]: sources are unique across entries. */
        fun entryForSource(known: Map<String, Entry>, aliases: Map<String, String>, source: String): Entry? =
            (aliases[source]?.let(known::get) ?: known[source])?.takeIf { it.source == source }

        fun line(it: Entry): String = buildString {
            val fields = arrayOf(it.id, it.source, it.volume, it.extension, it.duration?.toString().orEmpty(),
                it.revision.toString(), it.checked?.toString().orEmpty(), if (it.tags != null) "1" else "0",
                it.tags?.releaseTrack.orEmpty(), it.tags?.recording.orEmpty())
            for ((index, field) in fields.withIndex()) {
                if (index > 0) append('|')
                append(PayloadHex.encode(field))
            }
        }

        fun hexDigest(digest: MessageDigest): String {
            val bytes = digest.digest()
            val out = CharArray(bytes.size * 2)
            for (index in bytes.indices) {
                val byte = bytes[index].toInt() and 255
                out[index * 2] = HEX_DIGITS[byte ushr 4]
                out[index * 2 + 1] = HEX_DIGITS[byte and 15]
            }
            return out.concatToString()
        }

        const val HEX_DIGITS = "0123456789abcdef"

        /** First line of the list of unchecked rows; one source on each line after it. */
        const val UNCHECKED_HEADER = "latentjam-unchecked-rows-v1"

        fun encodeUnchecked(sources: Set<String>): String =
            (listOf(UNCHECKED_HEADER) + sources.sortedWith(compareBy<String> { it.length }.thenBy { it })).joinToString("\n")

        /** Null for anything this did not write (an empty or cut file included): then no list is on record. */
        fun decodeUnchecked(text: String): Set<String>? {
            val lines = text.split('\n')
            if (lines.first() != UNCHECKED_HEADER) return null
            return lines.drop(1).filterTo(HashSet(), String::isNotEmpty)
        }

        /** Whether the registry holds the same lines for [before] and [after]: marks are not part of it. */
        fun sameLines(before: Map<String, Entry>, after: Map<String, Entry>): Boolean {
            if (before.size != after.size) return false
            for ((id, entry) in before) if (after[id]?.sameLine(entry) != true) return false
            return true
        }

        /** First line of the list of content marks. */
        const val MARKS_HEADER = "latentjam-content-marks-v1"

        /** A mark as the list holds it: for the row [source] at [revision]. */
        class SavedMark(val source: String, val revision: Revision, val mark: ContentMark)

        /**
         * `source|revision|size|high|low`, the digest's halves as signed decimals; null for an entry with no mark
         * to keep (none read, a row or a revision that is gone, or one this plain line cannot hold).
         */
        fun markLine(entry: Entry): String? {
            if (!entry.marked || entry.source.isEmpty() || entry.revision.isEmpty()) return null
            val revision = entry.revision.toString()
            fun plain(value: String) = value.none { it == '|' || it == '\n' || it == '\r' }
            if (!plain(entry.source) || !plain(revision)) return null
            return "${entry.source}|$revision|${entry.markSize}|${entry.markHigh}|${entry.markLow}"
        }

        /** `MARKS_HEADER \n sha256(body) \n body`, one [markLine] per marked entry, sorted by ID; two passes, as [encode]. */
        fun encodeMarks(values: Collection<Entry>, writer: Writer) {
            val sorted = values.filter { it.marked }.sortedBy { it.id }
            val digest = MessageDigest.getInstance("SHA-256")
            var first = true
            for (entry in sorted) {
                val line = markLine(entry) ?: continue
                if (!first) digest.update('\n'.code.toByte())
                digest.update(line.encodeToByteArray())
                first = false
            }
            writer.write(MARKS_HEADER)
            writer.write("\n")
            writer.write(hexDigest(digest))
            first = true
            for (entry in sorted) {
                val line = markLine(entry) ?: continue
                writer.write("\n")
                writer.write(line)
                first = false
            }
            // An empty body still ends the digest's line, as the registry's does.
            if (first) writer.write("\n")
        }

        /** The marks of a list [encodeMarks] wrote; null for anything else, a list cut short or changed included. */
        fun decodeMarks(reader: Reader): List<SavedMark>? {
            val input = if (reader is BufferedReader) reader else BufferedReader(reader, 16 * 1024)
            if (input.readLine() != MARKS_HEADER) return null
            val expected = input.readLine() ?: return null
            val digest = MessageDigest.getInstance("SHA-256")
            val marks = ArrayList<SavedMark>()
            var first = true
            while (true) {
                val line = input.readLine() ?: break
                if (!first) digest.update('\n'.code.toByte())
                first = false
                digest.update(line.encodeToByteArray())
                if (line.isEmpty()) continue
                val fields = line.split('|')
                if (fields.size != 5 || fields[0].isEmpty() || fields[1].isEmpty()) return null
                val size = fields[2].toLongOrNull()?.takeIf { it >= 0 } ?: return null
                val high = fields[3].toLongOrNull() ?: return null
                val low = fields[4].toLongOrNull() ?: return null
                marks += SavedMark(fields[0], Revision.of(fields[1]), ContentMark(size, high, low))
            }
            return marks.takeIf { hexDigest(digest) == expected }
        }

        /**
         * `HEADER \n sha256(body) \n body`, body = one line per entry joined by `\n`, sorted by ID.
         * Two passes over the entries (digest, then text) instead of the whole text in memory.
         */
        fun encode(values: Collection<Entry>, writer: Writer) {
            val sorted = values.sortedBy { it.id }
            val digest = MessageDigest.getInstance("SHA-256")
            for ((index, entry) in sorted.withIndex()) {
                if (index > 0) digest.update('\n'.code.toByte())
                digest.update(line(entry).encodeToByteArray())
            }
            writer.write(HEADER)
            writer.write("\n")
            writer.write(hexDigest(digest))
            writer.write("\n")
            for ((index, entry) in sorted.withIndex()) {
                if (index > 0) writer.write("\n")
                writer.write(line(entry))
            }
        }

        /**
         * Streams the registry: lines split on `\n` only, the body digested as it is read, each
         * field decoded in place. Any damage, including a digest mismatch, is an IOException.
         */
        fun decode(reader: Reader, shared: (String) -> String): MutableMap<String, Entry> {
            val input = if (reader is BufferedReader) reader else BufferedReader(reader, 16 * 1024)
            val digest = MessageDigest.getInstance("SHA-256")
            val result = LinkedHashMap<String, Entry>()
            val sources = HashSet<String>()
            val line = StringBuilder()
            var header: String? = null
            var expected: String? = null
            fun field(start: Int, end: Int): String =
                PayloadHex.decode(line, start, end) ?: throw IOException("Invalid identity field")
            fun entry() {
                digest.update(line.toString().encodeToByteArray())
                if (line.isEmpty()) return
                val fields = ArrayList<String>(10)
                var start = 0
                for (index in 0..line.length) {
                    if (index == line.length || line[index] == '|') {
                        fields += field(start, index)
                        start = index + 1
                    }
                }
                if (fields.size != 10 || fields[0].isEmpty() || fields[0] in result ||
                    (fields[1].isNotEmpty() && !sources.add(fields[1]))) throw IOException("Invalid identity registry")
                val tags = if (fields[7] == "1") TrackIdentityTags(
                    fields[8].ifEmpty { null }, fields[9].ifEmpty { null },
                ) else null
                val revision = Revision.of(fields[5])
                val checked = if (tags == null) null else if (fields[6] == fields[5]) revision else Revision.of(fields[6])
                result[fields[0]] = Entry(fields[0], fields[1], shared(fields[2]), shared(fields[3]),
                    fields[4].toLongOrNull() ?: NO_DURATION, revision, checked, tags)
            }
            while (true) {
                val char = input.read()
                if (char < 0) break
                if (char != '\n'.code) {
                    line.append(char.toChar())
                    continue
                }
                when {
                    header == null -> header = line.toString()
                    expected == null -> expected = line.toString()
                    else -> {
                        entry()
                        digest.update('\n'.code.toByte())
                    }
                }
                line.setLength(0)
            }
            // The body is everything after the second newline (possibly nothing).
            if (expected == null) throw IOException("Unreadable track identity registry; preserving the original")
            entry()
            if (header != HEADER || hexDigest(digest) != expected) {
                throw IOException("Unreadable track identity registry; preserving the original")
            }
            return result
        }
    }
}

/** What a scan knows of whether MediaStore's row ids still name the files they named when the registry was saved. */
internal enum class RowIds {
    /** The provider's database is the one the registry was last saved under. */
    SAME_DATABASE,

    /** Another database than at the last save, or none on record: every row id may name another file now. */
    NEW_DATABASE,

    /** The provider does not say which database it is (before Android 10, or it could not be asked). */
    UNVERSIONED,
}

/** [RowIds] from MediaStore's version now ([current], null when it has none) and the one last scanned under. */
internal fun rowIds(current: String?, recorded: String?): RowIds = when {
    current == null -> RowIds.UNVERSIONED
    current == recorded -> RowIds.SAME_DATABASE
    else -> RowIds.NEW_DATABASE
}

/**
 * A song's source revision as the registry keeps it: MediaStore's `android-mediastore-v1:<size>:<modified>:<generation>`
 * as its three numbers, any other string as itself. Parsing is canonical (a number is kept only when it prints back
 * as written), so two revisions are equal exactly when their strings are, and [toString] is the string.
 */
internal class Revision private constructor(
    private val size: Long,
    private val modified: Long,
    private val generation: Long,
    private val text: String?,
) {
    fun isEmpty(): Boolean = text != null && text.isEmpty()

    /** The size in bytes this revision names; null when it names none, or is not MediaStore's three numbers. */
    val bytes: Long? get() = if (text == null && size > 0) size else null

    /** The revision as written when it is not MediaStore's three numbers; null for those. */
    val plain: String? get() = text

    /** Whether both name the same size in bytes, of a file that has any; false when either has none. */
    fun sameSizeAs(other: Revision): Boolean = text == null && other.text == null && size > 0 && size == other.size

    /** Whether both name a size and one is more than twice the other; false when either has none. */
    fun sizeChangedByMoreThanHalf(other: Revision): Boolean {
        if (text != null || other.text != null || size < 0 || other.size < 0) return false
        return minOf(size, other.size) < maxOf(size, other.size) / 2
    }

    override fun toString(): String = text ?: buildString {
        append(PREFIX)
        append(part(size)); append(':'); append(part(modified)); append(':'); append(part(generation))
    }

    override fun equals(other: Any?): Boolean = other is Revision &&
        other.size == size && other.modified == modified && other.generation == generation && other.text == text

    override fun hashCode(): Int =
        ((size.hashCode() * 31 + modified.hashCode()) * 31 + generation.hashCode()) * 31 + (text?.hashCode() ?: 0)

    companion object {
        private const val PREFIX = "android-mediastore-v1:"
        private const val ABSENT = Long.MIN_VALUE
        private val EMPTY = Revision(0, 0, 0, "")

        private fun part(value: Long): String = if (value == ABSENT) "-" else value.toString()

        /** The number [part] prints as itself, [ABSENT] for "-", null for anything else. */
        private fun number(part: String): Long? {
            if (part == "-") return ABSENT
            val value = part.toLongOrNull() ?: return null
            return value.takeIf { it != ABSENT && it.toString() == part }
        }

        fun of(text: String): Revision {
            if (text.isEmpty()) return EMPTY
            if (!text.startsWith(PREFIX)) return Revision(0, 0, 0, text)
            val parts = text.substring(PREFIX.length).split(':')
            if (parts.size != 3) return Revision(0, 0, 0, text)
            val size = number(parts[0])
            val modified = number(parts[1])
            val generation = number(parts[2])
            if (size == null || modified == null || generation == null) return Revision(0, 0, 0, text)
            return Revision(size, modified, generation, null)
        }
    }
}
