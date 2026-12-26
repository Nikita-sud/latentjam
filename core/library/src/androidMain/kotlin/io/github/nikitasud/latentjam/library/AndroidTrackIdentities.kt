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
 * A file's [ContentMark] is the second kind of evidence, for files that carry no MusicBrainz id. It is read once per
 * revision of the file, in the opening that reads its tags where both are wanted, and kept beside the registry (see
 * [readSidecar]). Uncompressed audio has none, and a mark is never proof (see [ContentMark]). Either
 * kind is enough for a match and each is held to the same rules: a duplicate by one kind does not veto a match by
 * the other, and two kinds that name two tracks name none.
 *
 * A file that was moved by copying it and deleting the original, with a scan in between, changes no id: the track
 * that went is superseded by its copy ([superseded]), and the app moves what it keeps per track. The registry only
 * says so, beside itself (see [readSidecar]): the entry of the track that went stays what release 0.9.6 would have
 * left, so a row that comes back is the track it was.
 *
 * When MediaStore's database is replaced, a number that names another file now says nothing of where its former file
 * is. Such a track loses its row but keeps its evidence for a while ([waits]): it is looked for among the new rows
 * like a track that is gone, in the same scan as far as the scan may read, and by superseding afterwards.
 */
internal class AndroidTrackIdentities(
    private val read: () -> Reader?,
    private val write: ((Writer) -> Unit) -> Unit,
    /** The text of the list of unchecked rows (see [unchecked]) as last written; null when there is none. */
    private val readUnchecked: () -> String? = { null },
    /** Replaces that list, atomically; an IOException when it cannot. */
    private val writeUnchecked: (String) -> Unit = {},
    /**
     * What is kept beside the registry, as last written; null when there is nothing: for each registered row its
     * content mark and when the registry first saw it, and the superseded pairs. It is a file of its own because
     * the registry must stay, byte for byte, one that release 0.9.6 writes: its reader refuses a line with an
     * eleventh field and a line it does not know, and a listener who went back to it would be served the library
     * under row numbers.
     *
     * Each mark is saved for a row and a revision, so a file older or newer than the registry gives no row a mark
     * that is not its own. One older than the registry after a scan that numbered songs anew still says where the tracks
     * without a row were ([Interrupted]). A missing or damaged file is no marks, no times and no pairs, and every
     * loss falls on the safe side: the marks are read again, a file at a time, by [remember]; a row with no time is never a
     * successor; and a track whose pair is lost is an ordinary registered file that is gone again, a known
     * duplicate that vetoes as in 0.9.6. What the app had not yet moved for it stays where it is.
     */
    private val readSidecar: () -> Reader? = { null },
    /**
     * Replaces that file, atomically: marks, times and pairs are on storage together or not at all. An IOException
     * when it cannot. Only an acknowledgement ([forgetSuperseded]) fails with it; elsewhere it costs what a lost
     * file costs.
     */
    private val writeSidecar: ((Writer) -> Unit) -> Unit = {},
    /** The time, in milliseconds since 1970: when a row is first seen, and how long ago that was. */
    private val now: () -> Long = System::currentTimeMillis,
    /**
     * Whether the set of all audio rows a scan is given ([resolve]) holds the rows in the system's trash and those
     * still being written. MediaStore lets an app ask for them from Android 11. Before, a row that is in neither
     * set may be a file the listener can still bring back, and a copy made on another day supersedes nothing on
     * such a device: superseding moves what was kept for a track, and must know that its file is gone. Only a
     * successor first seen in the very scan that first missed the track does ([sameScan]): that is what a
     * relocation goes by on every device, as it did in 0.9.6, and such a pair is a relocation the scan's cap on
     * reads put off.
     */
    private val allRowsIncludeTrash: Boolean = true,
    /**
     * One opening of [track]'s file: its content mark when [mark] asks and its identity tags when [tags] asks, and
     * nothing read for what is not asked. Null when the file cannot be opened, or is not as large as the track's
     * revision says ([isOtherSize]).
     */
    private val readFile: (track: TrackDescriptor, mark: Boolean, tags: Boolean) -> FileEvidence?,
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
         * while the file has not been read for it and 0 for a file that was read and has no mark (one with no
         * bytes, or uncompressed audio: [ContentMark.NONE]), and the halves of its digest. Never carried to another
         * revision or another row: a changed file is read again.
         */
        val markSize: Long = UNMARKED,
        val markHigh: Long = 0,
        val markLow: Long = 0,
        /**
         * When the registry first saw this track, in milliseconds since 1970 and unboxed like the mark:
         * [SEEN_BEFORE_RECORDS] for one registered before such times were kept, [SEEN_UNKNOWN] for one whose time
         * was not saved. It is the track's: the file that takes over its id within one scan takes the time too.
         * Kept beside the registry with the mark, under the row the track has.
         */
        val firstSeen: Long = SEEN_BEFORE_RECORDS,
        /**
         * When a scan first found the row [source] missing from its rows, in milliseconds since 1970; 0 while the
         * row is among them, and for a row no scan has missed yet. A file may be out of the library long before
         * it is gone (the system's trash holds it for thirty days), and a move is dated by this day, not by that
         * one ([mayFollow]). A row that is back has not left. Kept beside the registry.
         *
         * An entry with no row has one only while it [waits].
         */
        val left: Long = 0,
    ) {
        /**
         * Whether this is a track whose number a new database gave to another file, and whose own file is still
         * looked for: it has no row, and [left] says since when. Its evidence is kept until then plus
         * [SUPERSEDING_WINDOW_MS] and a scan that could look for it (see [resolve]).
         */
        val waits: Boolean get() = source.isEmpty() && left > 0

        val duration: Long? get() = durationValue.takeIf { it != NO_DURATION }

        /** Whether the file was read for its mark at [revision]. */
        val marked: Boolean get() = markSize != UNMARKED

        /** The mark as evidence: null for a file not read, and for one that was read and has none. */
        val mark: ContentMark? get() = if (markSize > 0) ContentMark(markSize, markHigh, markLow) else null

        fun marked(mark: ContentMark): Entry = copy(markSize = mark.size, markHigh = mark.high, markLow = mark.low)

        /** Whether [other] is written to the registry as this entry is: all of it but the mark. */
        fun sameLine(other: Entry): Boolean = id == other.id && source == other.source && volume == other.volume &&
            extension == other.extension && durationValue == other.durationValue && revision == other.revision &&
            checked == other.checked && tags == other.tags

        /** Whether [other] is kept beside the registry as this entry is: its mark and its two times. */
        fun sameSidecar(other: Entry): Boolean = markSize == other.markSize && markHigh == other.markHigh &&
            markLow == other.markLow && firstSeen == other.firstSeen && left == other.left
    }

    /**
     * The track that took the place of one that went, by its id; whether the app has acted on the pair; and whether
     * the pair has [ended], because the row of the track that went came back. An ended pair is no pair any more.
     * It stays on record for one thing: what was kept for the track that came back may lie under its former
     * successor by now, and if that one goes, it is this track that takes its place ([returnedFrom]).
     */
    private class Superseding(val successor: String, val told: Boolean, val ended: Boolean = false)

    /**
     * The superseded pairs, by the id of the track that went: kept beside the registry, replaced and never changed
     * in place. While a pair stands ([standing]), the track that went is no "known duplicate": it takes no part in
     * the counts that veto a relocation or a superseding of its successor (see [resolve]). Its entry is left as it
     * is, and the pair ends at the scan that finds its row number among the audio rows again.
     */
    private var supersedings: Map<String, Superseding> = emptyMap()

    /**
     * What one opening of a file added to its entry [old]: its tags, its mark, or both. A mark that was saved ahead
     * of the tags ([remember]) is part of [old] from then on, and no longer waits here.
     */
    private class Learned(var old: Entry, val tags: TrackIdentityTags?, var mark: ContentMark?) {
        fun entry(): Entry {
            val tagged = if (tags == null) old else old.copy(tags = tags, checked = old.revision)
            return mark?.let(tagged::marked) ?: tagged
        }
    }

    /** Whether something kept beside the registry (a mark, a time, a pair) is not on storage yet. */
    private var sidecarUnsaved = false

    /**
     * What a scan that numbered songs anew left when its registry was saved and the file beside it was not (the process
     * ended in between, or the storage was full): the registry has [lost] tracks without a row, and that file still
     * has their evidence under the numbers they had, which are the keys here. [undated] are the tracks the file does
     * not name under the rows they have, by id: the rows that scan registered, and the tracks it followed to another
     * row, each with the time the file gives the track under another number, or [SEEN_UNKNOWN].
     */
    private class Interrupted(val lost: Map<String, Entry>, val undated: Map<String, Long>)

    /** Found by [load] and taken up by the next scan, or dropped by it ([takeUpInterrupted]). */
    private var interrupted: Interrupted? = null

    /**
     * Whether all that is kept beside the registry is on storage. While it is not, the provider's version must not be
     * recorded: a restart finds what is missing only in a scan that is again one under a new database, or for the
     * numbers that are still on the list of unchecked rows ([recordUnchecked]).
     */
    @Synchronized
    fun evidenceSaved(): Boolean = !sidecarUnsaved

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
     * The published registry. Replaced by a new map on every scan. Between scans only [remember] changes it, in
     * place and under the registry's monitor, and only by giving an id that is in it another entry: what such an
     * entry adds to a line of the registry is on storage by then, and a mark it adds is saved right after, or with
     * the next thing saved (see [commitInPlace]). Nothing else writes to it: the superseded pairs, which an
     * acknowledgement changes, are not in it ([supersedings]).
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
     *
     * Under a database whose version is recorded nothing leaves the list while what is kept beside the registry is not
     * on storage: that a number is on it is what tells a restart that a track lost its row to a new database
     * ([takeUpInterrupted]). The next scan judges those rows again.
     */
    private fun recordUnchecked(registered: Map<String, Entry>, scanned: Set<String>, scan: RowIds) {
        val before = unchecked()
        val all = scan == RowIds.NEW_DATABASE || (scan == RowIds.SAME_DATABASE && before == null)
        if (!all && before.isNullOrEmpty()) return
        if (scan != RowIds.NEW_DATABASE && sidecarUnsaved) return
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
     *
     * A track that is superseded is not looked for again while its pair stands, and a successor is looked for only
     * where one can still qualify ([mayBeSuperseded]): a pair that never can must not make every scan from now on
     * ask for all the audio rows.
     *
     * True also while a pair waits for the app to act on it: the scan must then be told every audio row, so that a
     * track whose row is back as one that is not music, or in the trash, is found there before anything kept for
     * it is moved ([resolve]). Only while its successor is among [tracks], though: without it nobody acts on the
     * pair ([superseded]), and a successor that is gone for good must not make every scan from now on ask. Once
     * the app has acted, only the scan's own rows end a pair.
     *
     * A pair these rows are about to end (the track that went is among them again) counts as ended here already,
     * as it will in [resolve]: the same scan may have to follow that track's successor back to it.
     */
    @Synchronized
    fun needsRelocationProbe(tracks: List<TrackDescriptor>, rowIds: RowIds = RowIds.UNVERSIONED): Boolean {
        takeUpInterrupted(rowIds)
        val known = load()
        val records = supersedings
        // Evidence whose time is up is dropped by a scan that could still have used it: one that is told of all rows.
        val time = now()
        if (known.values.any { isOverdue(it, time, records) }) return true
        val whereabouts = Whereabouts(known, sourceAliases, tracks)
        val renumbered = renumbered(known, sourceAliases, tracks, rowIds, whereabouts)
        val ids = tracks.mapTo(HashSet()) { it.id.value }
        var standing = standing(records)
        var back = emptySet<String>()
        if (standing.isNotEmpty()) {
            back = standing.keys.filterTo(HashSet()) { id ->
                id !in renumbered && known[id]?.source.orEmpty().let { it.isNotEmpty() && it in ids }
            }
            if (back.isNotEmpty()) standing = standing - back
        }
        val pairs = standing
        if (pairs.values.any { pair ->
                !pair.told && lastSuccessor(pairs, pair)?.let(known::get)?.source.orEmpty().let { it.isNotEmpty() && it in ids }
            }
        ) return true
        if (renumbered.values.any { it.id !in standing && mayBeSought(it, time) }) return true
        val missing = known.values.filter {
            it.source !in ids && (it.tags?.releaseTrack != null || it.markSize > 0) && it.id !in standing
        }
        if (missing.isEmpty()) return false
        val tagged = missing.any { it.tags?.releaseTrack != null }
        val sizes = markSizes(missing)
        val unregistered = tracks.any { track ->
            entryForSource(known, sourceAliases, track.id.value)?.takeIf { sameFile(it, track, rowIds, whereabouts) } == null &&
                (tagged || sizes.mayBe(revision(track).bytes))
        }
        return unregistered || mayBeSuperseded(known, missing, ids, records, standing, back)
    }

    /**
     * Whether one of [missing] may have a successor among the rows [ids] (see [resolve]), by what the registry holds
     * and without opening a file: exactly one other registered entry that counts carries its evidence, and that one
     * is a row of the scan, on the same volume and in the same format, first seen after it and within
     * [SUPERSEDING_WINDOW_MS] of the day it left the library. Where a row that is gone cannot be told from one in
     * the trash, only a successor first seen in the scan that first missed it.
     *
     * Every answer is settled by what is on record once that day is: a pair that cannot qualify (a successor first
     * seen too early, too far from that day, or at no known time) asks for nothing, at this scan or at a later one.
     */
    private fun mayBeSuperseded(
        known: Map<String, Entry>,
        missing: List<Entry>,
        ids: Set<String>,
        records: Map<String, Superseding>,
        standing: Map<String, Superseding>,
        back: Set<String>,
    ): Boolean {
        val candidates = missing.filter { it.source.isNotEmpty() || it.waits }
        if (candidates.isEmpty()) return false
        val time = now()
        val tagKeys = candidates.mapNotNullTo(HashSet()) { lastReleaseTrack(it) }
        val sizes = markSizes(candidates)
        val byTag = HashMap<String, MutableList<Entry>>()
        val byMark = HashMap<ContentMark, MutableList<Entry>>()
        for (entry in known.values) {
            if (entry.id in standing) continue
            entry.tags?.releaseTrack?.let { if (it in tagKeys) byTag.getOrPut(it, ::ArrayList) += entry }
            if (entry.markSize > 0 && sizes.holds(entry.markSize)) byMark.getOrPut(entry.mark!!, ::ArrayList) += entry
        }
        fun successor(old: Entry, group: List<Entry>?): Boolean {
            if (group?.size != 2) return false
            val other = if (group[0] === old) group[1] else group[0]
            // What a scan asks of the two files and the registry already knows: their lengths, and their recording
            // ids. A pair it would refuse for these is refused at every scan, and must not make each one ask.
            val length = old.duration
            val otherLength = other.duration
            if (length == null || otherLength == null || length <= 0 || otherLength <= 0 ||
                kotlin.math.abs(length - otherLength) > SAME_TRACK_DURATION_MS) return false
            val recording = old.tags?.recording
            val otherRecording = other.tags?.recording
            if (recording != null && otherRecording != null && recording != otherRecording) return false
            return other.source in ids && old.volume.isNotEmpty() && old.volume == other.volume &&
                old.extension.isNotEmpty() && old.extension == other.extension &&
                (returnedFrom(records, old, other, back) ||
                    (allRowsIncludeTrash || sameScan(old, other)) && mayFollow(old, other, time))
        }
        // By the release-track id only while the two marks are not known to differ (see [resolve]).
        fun successorByTag(old: Entry, group: List<Entry>?): Boolean {
            if (!successor(old, group)) return false
            val other = if (group!![0] === old) group[1] else group[0]
            return !differentBytes(old.mark, other.mark)
        }
        return candidates.any { old ->
            successorByTag(old, lastReleaseTrack(old)?.let(byTag::get)) || successor(old, old.mark?.let(byMark::get))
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
     *   registered, or when the format is and either the size in bytes is the same or the length is within a second
     *   and nothing on record speaks against it ([Whereabouts]).
     *   A retag in place changes the revision and may move the length a little; a file re-encoded to another format
     *   is another file. The size is there for a provider update, which changes the version with its schema while
     *   every row keeps its number: it reads the files again, and a length it now measures more than a second
     *   off, with the new generation it stamps, would cost that song its id. A rebuilt database handing the number
     *   to another file of the same format and exactly the same number of bytes is not a realistic collision (two
     *   constant-bitrate files that long to the byte are also the same length, which passed already).
     *
     *   The length alone is weak: about one song in a hundred of a rebuilt library meets the number of another as
     *   long to a second, and would take over its playlists, favourites and history. It therefore says nothing
     *   where one of the two is known to be somewhere else, and a length that is not known (a row still being
     *   indexed) agrees with none. Nor is it believed of a row that comes under a number no scan has held since
     *   the rebuild, when a list says so: many of those numbers belonged to files deleted long ago, and the next
     *   new files get them. A retag of a file that was out of the library through the whole change of version is
     *   the price. With no list on record every row is judged, the ordinary ones too, and the length counts.
     * - [RowIds.UNVERSIONED] (before Android 10 the provider cannot say which database it is): the test runs at
     *   every scan, so it must spare a file trimmed in place, which keeps its row and changes its length. The
     *   length is therefore believed only when the size also changed by more than half: a trim seldom takes that
     *   much, and a cover that doubles a file leaves its length alone. Two songs of one format and a similar size
     *   pass; that much reuse is not detected there.
     */
    private fun sameFile(old: Entry, track: TrackDescriptor, scan: RowIds, whereabouts: Whereabouts): Boolean {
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
        if (rowIds == RowIds.UNVERSIONED) {
            return before == null || now == null || kotlin.math.abs(before - now) <= SAME_FILE_DURATION_MS
        }
        if (before == null || now == null || kotlin.math.abs(before - now) > SAME_FILE_DURATION_MS) return false
        if (scan != RowIds.NEW_DATABASE && unchecked() != null) return false
        return !whereabouts.isAnotherSong(revision, old.volume) && !whereabouts.liesElsewhere(old)
    }

    /**
     * What tells two files apart that are only about as long as each other, when a new database has numbered the
     * files anew: a file keeps its size and its modified time through that. By these two, on one volume, [known] and
     * the rows [tracks] of a scan say where a registered file is now, without opening any. Gathered when first asked
     * for: an ordinary scan never asks.
     */
    private class Whereabouts(
        private val known: Map<String, Entry>,
        private val aliases: Map<String, String>,
        private val tracks: List<TrackDescriptor>,
    ) {
        private val registered: Set<FileStamp> by lazy(LazyThreadSafetyMode.NONE) {
            known.values.mapNotNullTo(HashSet()) { it.revision.stamp(it.volume) }
        }

        /**
         * The rows that are not where the registry has a file of that stamp already: a copy the listener kept, with
         * its original's date, is at its own row and says nothing of the original.
         */
        private val moved: Set<FileStamp> by lazy(LazyThreadSafetyMode.NONE) {
            tracks.mapNotNullTo(HashSet()) { track ->
                val stamp = revision(track).stamp(track.storageVolume.orEmpty().lowercase()) ?: return@mapNotNullTo null
                val there = entryForSource(known, aliases, track.id.value)
                stamp.takeIf { there == null || there.revision.stamp(there.volume) != stamp }
            }
        }

        /** Whether a row at [revision], of another size than the song registered under its number, is a registered file. */
        fun isAnotherSong(revision: Revision, volume: String): Boolean = revision.stamp(volume)?.let { it in registered } == true

        /** Whether the file of [old] is a row of this scan under another number than its own. */
        fun liesElsewhere(old: Entry): Boolean = old.revision.stamp(old.volume)?.let { it in moved } == true
    }

    /**
     * The registered entries, by id, whose numbers rows of [tracks] have now and whose files those rows are not, as far
     * as the rows are judged under a new database ([rowIdsFor]). Their numbers mean nothing any more. Empty for a row
     * judged in any other way: there a number that names another file is what it always was.
     */
    private fun renumbered(
        known: Map<String, Entry>,
        aliases: Map<String, String>,
        tracks: List<TrackDescriptor>,
        scan: RowIds,
        whereabouts: Whereabouts,
    ): Map<String, Entry> {
        if (scan != RowIds.NEW_DATABASE) {
            // The ordinary scan judges no row anew, and is not gone through for it.
            val waiting = unchecked()
            val anew = if (waiting == null) scan == RowIds.SAME_DATABASE else waiting.isNotEmpty()
            if (!anew) return emptyMap()
        }
        val found = HashMap<String, Entry>()
        for (track in tracks) {
            val entry = entryForSource(known, aliases, track.id.value) ?: continue
            if (rowIdsFor(entry.source, scan) == RowIds.NEW_DATABASE && !sameFile(entry, track, scan, whereabouts)) {
                found[entry.id] = entry
            }
        }
        return found
    }

    /** Query and this call must be serialized by the library, so an older query cannot win. */
    @Synchronized
    fun resolve(
        tracks: List<TrackDescriptor>,
        allAudioIds: Set<String>?,
        storageAvailable: Boolean,
        rowIds: RowIds = RowIds.UNVERSIONED,
        cancellationCheck: () -> Unit = {},
    ): List<TrackDescriptor> = resolveLocked(tracks, allAudioIds, storageAvailable, rowIds, cancellationCheck)

    /**
     * [resolve], under its lock. Apart from it because a synchronized method with this many local variables ends the
     * desktop Java the tests run on: its compiler cannot address the lock beyond them (JDK 20, arm64).
     */
    private fun resolveLocked(
        tracks: List<TrackDescriptor>,
        allAudioIds: Set<String>?,
        storageAvailable: Boolean,
        rowIds: RowIds,
        cancellationCheck: () -> Unit,
    ): List<TrackDescriptor> {
        takeUpInterrupted(rowIds)
        val previous = load()
        val aliases = sourceAliases
        // A query longer than one cursor window is refilled by running it again: rows inserted meanwhile (the system
        // scanner indexing a large copy) can deliver one row twice. The first stands; refusing the whole scan for it
        // ended the app on Refresh.
        val seenIds = HashSet<String>(tracks.size * 2)
        @Suppress("NAME_SHADOWING")
        val tracks = tracks.filter { seenIds.add(it.id.value) }
        val currentIds: Set<String> = seenIds
        val whereabouts = Whereabouts(previous, aliases, tracks)
        fun bySource(source: String): Entry? = entryForSource(previous, aliases, source)
        fun retained(track: TrackDescriptor): Entry? = bySource(track.id.value)?.takeIf { sameFile(it, track, rowIds, whereabouts) }
        val unknown = tracks.filter { retained(it) == null }
        val time = now()
        val renumbered = renumbered(previous, aliases, tracks, rowIds, whereabouts)
        // The superseded pairs that stand after this scan. A pair ends when the row number of the track that went
        // names a row again, in this scan or among all the audio rows (which a scan is told while a pair waits
        // for the app, [needsRelocationProbe], or when it has something else to look for): with the file it was registered for
        // ([sameFile]) the track is itself again, under its id and with everything kept under it (in 0.9.6 a row
        // that left the audio table and came back did so too), and with any other file, or as a row that is not
        // music or lies in the trash, nothing says any more that it is gone. Either way its entry was never
        // changed, and from here on it is the known duplicate it was. What the app already moved stays moved.
        // Not when a new database gave its number to another file of the library: that says nothing of the track.
        // It is as gone as it was, its pair stands, and it must not veto its successor, renumbered too.
        val recorded = supersedings
        val standingBefore = standing(recorded)
        var standing = standingBefore
        // Every pair on record after this scan, the ended ones too.
        var records = recorded
        if (standingBefore.isNotEmpty()) {
            val back = standingBefore.keys.filterTo(HashSet()) { id ->
                val source = previous[id]?.source.orEmpty()
                id !in renumbered && source.isNotEmpty() && (source in currentIds || allAudioIds?.contains(source) == true)
            }
            if (back.isNotEmpty()) {
                standing = standingBefore - back
                records = HashMap(recorded).also { all ->
                    for (id in back) all[id] = standingBefore.getValue(id).let { Superseding(it.successor, it.told, ended = true) }
                }
            }
        }
        // While its pair stands a track that went is counted nowhere: it is not looked for, and it is no duplicate
        // of its successor. Its evidence stays on record for the day the pair ends, or is lost with the file beside
        // the registry: then it counts again, which is the direction that vetoes.
        fun counts(entry: Entry): Boolean = standing.isEmpty() || entry.id !in standing
        val missing = previous.values.filter { it.source !in currentIds && counts(it) }
        // Gone for certain: no audio row of any kind is left of them (a file in the system's trash still has one),
        // and no storage that may hold them is away.
        val allSeen = storageAvailable && allAudioIds != null
        val goneByNumber =
            if (storageAvailable && allAudioIds != null) missing.filter { it.source !in allAudioIds } else emptyList()
        // And, under a new database, a track whose number is another file of the library now. Its file may lie under
        // any number, so it is looked for like one that is gone. A number that is now a row outside the library is
        // not enough for that: after an update of the provider, which keeps the numbers, it is the track's own file
        // in the trash. That track keeps its row and its evidence.
        val sought = renumbered.filterValues { counts(it) && mayBeSought(it, time) }
        val soughtNow: Map<String, Entry> = if (allSeen) sought else emptyMap()
        val gone = if (soughtNow.isEmpty()) goneByNumber else goneByNumber + soughtNow.values
        // Not for a renumbered track alone: with a whole library numbered anew this would open every file for its
        // tags, under the scan's lock. Such a track is followed by its release-track id once the background pass has
        // read the new rows. Only a file opened for its mark is asked for its ids too, where such a track has any.
        val tagged = goneByNumber.any { it.tags?.releaseTrack != null }
        val soughtWithIds = soughtNow.values.any { hasIds(it.tags) }
        // What a file must weigh, to the byte, to hold the bytes of one that is gone.
        val goneSizes = markSizes(gone)
        val canRelocate = unknown.isNotEmpty() && (tagged || unknown.any { goneSizes.mayBe(revision(it).bytes) })
        val facts = HashMap<String, TrackIdentityTags?>()
        val marks = HashMap<String, ContentMark>()
        if (canRelocate) {
            // Read all stale rows, including hidden/excluded ones: an unread duplicate must not
            // make a seemingly unique match. Cached current revisions require no file I/O. For the content mark
            // only a row as large as a file that is gone can be its copy, and no other is opened for it.
            //
            // And of those no more than SCAN_MARK_READS, the new rows first: this runs under the registry's monitor
            // and the library's scan lock, and what it reads is lost when the scan is cancelled. A row left unread
            // by the cap is like any row that could not be read: it has no mark here, so it is matched to nothing,
            // and it stands among the unread files that may be a second copy (below) and vetoes every match by a
            // mark of its size. Such a row is registered as a new track, read by the background pass, and linked
            // to the track it replaced by a later scan (superseded, below). The tags are read as release 0.9.6
            // read them, uncapped: files with release-track ids keep their ids through a large move as they did.
            var markReads = SCAN_MARK_READS
            val newFirst = if (unknown.isEmpty() || unknown.size == tracks.size) tracks else unknown + tracks.filter { retained(it) != null }
            for (track in newFirst) {
                cancellationCheck()
                val old = retained(track)
                val current = revision(track)
                val tagsCached = old?.checked != null && !current.isEmpty() && old.checked == current
                val markCached = old != null && old.marked && !current.isEmpty() && old.revision == current
                val wantMark = !markCached && goneSizes.mayBe(current.bytes) && markReads > 0
                val wantTags = !tagsCached && (tagged || (wantMark && soughtWithIds))
                if (wantMark) markReads--
                val read = if (wantTags || wantMark) safelyRead(track, mark = wantMark, tags = wantTags) else null
                if (tagged) {
                    facts[track.id.value] = if (tagsCached) old!!.tags else read?.tags
                } else if (wantTags) {
                    read?.tags?.let { facts[track.id.value] = it }
                }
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
        /**
         * [track]'s mark as its file is now, [ContentMark.NONE] for a file that was read and has none (an empty
         * one, uncompressed audio); null when that is not known.
         */
        fun markOf(track: TrackDescriptor): ContentMark? {
            marks[track.id.value]?.let { return it }
            val old = retained(track) ?: return null
            val current = revision(track)
            if (!old.marked || current.isEmpty() || old.revision != current) return null
            return old.mark ?: ContentMark.NONE
        }
        // A registered file that is gone may also have its successor among the rows that were registered before
        // this scan: see below.
        // Not of a track renumbered in this very scan: its file is a row the registry does not know yet.
        fun mayHaveSuccessor(old: Entry): Boolean = if (old.source.isEmpty()) old.waits else old.id !in soughtNow
        val canSupersede = gone.any { mayHaveSuccessor(it) && (it.tags?.releaseTrack != null || it.markSize > 0) }
        val matching = canRelocate || canSupersede
        // By release-track id: the registered and the current files that carry each, and the current files whose
        // tags are not known (see [Unread]).
        val oldByTag: Map<String, List<Entry>> = if (matching && tagged) {
previous.values.filter { it.tags?.releaseTrack != null && counts(it) }.groupBy { it.tags!!.releaseTrack!! }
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
                if (entry.markSize > 0 && goneSizes.holds(entry.markSize) && counts(entry)) {
                    oldByMark.getOrPut(entry.mark!!, ::ArrayList) += entry
                }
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
         * What a match asks of the two files whatever the evidence: [old]'s row is gone from the device (or its number
         * is another file's under a new database), and [track] is on its volume, in its format and as long, both
         * lengths known, and their recording ids do not differ.
         */
        fun fits(old: Entry, track: TrackDescriptor, recording: String?): Boolean {
            val duration = track.durationMs
            val oldDuration = old.duration
            return !(allAudioIds == null || (old.source in allAudioIds && old.id !in soughtNow) ||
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
                    oldByMark[key]?.let(::onlyHolder)?.takeIf { old ->
                        newByMark[key]?.size == 1 && fits(old, track, tags?.recording) &&
                            // A track that waited its time out is no longer looked for among new files, and one
                            // renumbered in this scan is matched only when its ids, if it has any, are the file's.
                            !waitedTooLong(old, time) && (old.id !in soughtNow || !hasIds(old.tags) || old.tags == tags) &&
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
        // this ends in one track's playlists and listens being another's, which nothing takes back: the row is gone
        // from every audio row, the trash included, with no storage away; it was not relocated in this scan; exactly
        // two registered entries that count carry the evidence (the one that is gone and its successor: a third,
        // present or long deleted, vetoes); exactly one current file carries it, that file is the successor's row
        // and holds the evidence at its revision of now, same volume, same format, both lengths known and within
        // the tolerance, no differing recording id, and no current file of unknown evidence that may be a second
        // copy, on any volume (a relocation asks only its own, as in 0.9.6: a registered third copy vetoes here
        // wherever it lies, and an unread one must not do less). And it is a move ([mayFollow]): the successor was first seen after the track that went, and not
        // far from the day that track left the library. Or it is a move taken back ([returnedFrom]): the successor
        // is a track that was itself superseded by this one, and came back. Nothing is opened for it: a row not
        // read yet counts as unknown, and the background pass reads it before the next scan.
        //
        // The release-track id is held to more here than in a relocation. There the file went and came within one
        // scan, retagged on the way perhaps, and the id is what says so: the original use, kept as it was. Here two
        // files lay side by side, and a tag editor that copies one file's tags onto another gives two different
        // songs one release-track id and one recording id. So the id of the track that went counts only as read at
        // its last known revision ([lastReleaseTrack]), and it is not enough when both files have a content mark
        // and the marks differ: those are different bytes, and one's history is not the other's.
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
                return other.takeIf {
                    returnedFrom(records, old, it) || (allRowsIncludeTrash || sameScan(old, it)) && mayFollow(old, it, time)
                }
            }
            for (old in gone) {
                if (!mayHaveSuccessor(old) || old.id in relocated) continue
                val tagKey = lastReleaseTrack(old)
                val byTag = tagKey?.let { key ->
                    successor(old, oldByTag[key], newByTag[key]) { track ->
                        unreadTags.values.any { it.mayHoldACopyOf(old.duration!!, track.durationMs!!) }
                    }
                }
                val byMark = old.mark?.let { key ->
                    successor(old, oldByMark[key], newByMark[key]) { unreadMarks.values.any { it.mayHoldACopyOf(key.size) } }
                }
                // Two kinds of evidence naming two successors name none: also when the id's successor is one the
                // id alone could not make, below.
                if (byTag != null && byMark != null && byTag !== byMark) continue
                if (byMark != null) {
                    superseded[old.id] = byMark
                } else if (byTag != null) {
                    // The successor's mark as its file is now: the one current file that carries the id.
                    val current = newByTag.getValue(tagKey).single().let(::markOf)
                    if (!differentBytes(old.mark, current)) superseded[old.id] = byTag
                }
            }
        }

        val next = LinkedHashMap<String, Entry>(previous)
        // A row this scan misses for the first time left the library now: in the trash, on a card that is out,
        // or gone. An entry that gets a row below is made anew, and has not left.
        var timesChanged = false
        if (time > 0) for (entry in previous.values) {
            if (entry.left == 0L && entry.source.isNotEmpty() && entry.source !in currentIds) {
                next[entry.id] = entry.copy(left = time)
                timesChanged = true
            }
        }
        // The evidence of a renumbered track is not kept for ever: after its time the first scan that could have used
        // it, this one, drops it. Not while a row that may hold its bytes is unread, for then it was not tried.
        val overdue = if (allSeen) previous.values.filter { it.id !in superseded && isOverdue(it, time, records) } else emptyList()
        if (overdue.isNotEmpty()) {
            val unread = UnreadSizes()
            for (track in tracks) if (markOf(track) == null) unread.add(revision(track).bytes)
            for (entry in overdue) {
                if (counts(entry) && entry.markSize > 0 && unread.mayHoldACopyOf(entry.markSize)) continue
                next[entry.id] = entry.copy(markSize = UNMARKED, markHigh = 0, markLow = 0, left = 0)
                timesChanged = true
            }
        }
        // The tracks that get a new row in this scan. One of them may have had the number of another: its entry is
        // made anew at its own new row, before or after this number is come to, and must not be emptied here.
        val followed = matches.values.mapTo(HashSet()) { it.id }
        // IDs taken: every registered one, every current source, and those minted in this pass.
        val minted = HashSet<String>()
        val rows = arrayOfNulls<Entry>(tracks.size)
        var audio: Array<String?>? = null
        val resolved = tracks.mapIndexed { index, track ->
            cancellationCheck()
            val source = track.id.value
            val kept = retained(track)
            val old = kept ?: matches[source]
            // The scan's own strings where the values agree: the decoded ones are a private copy.
            val id = old?.id?.let { if (it == source) source else it }
                ?: freshId(source) { it in previous || it in currentIds || it in minted }
            if (id != source && id !in previous) minted += id
            // A source number reappearing on a different volume, or for another file, must not steal an old app ID.
            // The mark goes with the row: it is kept for a row at a revision, and an entry with no row has none
            // after a restart either. But a track that a new database left without its number keeps its mark, and the
            // day it was missed, until its file was looked for ([Entry.waits]); with no clock there is no such day.
            bySource(source)?.takeIf { it.id != id && it.id !in followed }?.let {
                next[it.id] = if (time > 0 && it.id in sought) {
                    it.copy(source = "", left = if (it.left > 0) it.left else time)
                } else {
                    it.copy(source = "", markSize = UNMARKED, markHigh = 0, markLow = 0, left = 0)
                }
            }
            val tags = if (facts.containsKey(source)) facts[source] else old?.tags
            val read = marks[source]
            // One instance for the entry, its check mark and the row: a compact descriptor forms a new string per read.
            val revision = revision(track)
            val checked = if (facts[source] != null) revision else old?.checked?.let {
                if (it == revision) revision else it
            }
            // The mark is the file's at this revision of this row, read now or before, or it is not known.
            val marked = kept?.takeIf { it.marked && !revision.isEmpty() && it.revision == revision }
            // A row the registry holds no track for is first seen now; a clock that names no time gives none. The
            // file of a track that moved within this scan is no new copy: the time goes with the track, or a track
            // that was there all along would pass for the copy of one deleted long ago.
            // And a row that is back among the scan's rows has not left: that is saved too.
            if (kept == null || kept.left != 0L) timesChanged = true
            val entry = Entry(
                id, source, volume(track), extension(track), track.durationMs ?: NO_DURATION, revision, checked, tags,
                read?.size ?: marked?.markSize ?: UNMARKED,
                read?.high ?: marked?.markHigh ?: 0,
                read?.low ?: marked?.markLow ?: 0,
                firstSeen = old?.firstSeen ?: if (time > 0) time else SEEN_UNKNOWN,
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
        // The entry of a track that is superseded is not touched: the registry stays what 0.9.6 writes, and the
        // track can come back as itself. The pair is kept beside the registry, and saved after it: a pair is never
        // on storage without the registry it was read from, and one that could not be saved is found again by the
        // next scan for as long as it qualifies.
        var pairs = records
        if (superseded.isNotEmpty()) {
            pairs = HashMap(records).also { all ->
                for ((id, successor) in superseded) all[id] = Superseding(successor.id, told = false)
            }
        }
        commit(next, pairs, unsaved = marks.isNotEmpty() || timesChanged || pairs !== recorded)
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
        val whereabouts = Whereabouts(known.orEmpty(), aliases, tracks)
        val seen = HashSet<String>(tracks.size * 2)
        return tracks.mapNotNull { track ->
            val source = track.id.value
            if (!seen.add(source)) return@mapNotNull null
            if (known == null) return@mapNotNull track
            val entry = entryForSource(known, aliases, source)?.takeIf { sameFile(it, track, rowIds, whereabouts) }
            when {
                entry != null -> if (entry.id == source) track else track.copy(id = TrackId(entry.id))
                source in known -> null
                else -> track
            }
        }
    }

    /** Cheap launch first; learn metadata in the existing background enrichment phase. */
    fun remember(cancellationCheck: () -> Unit = {}) {
        // No copy of the published map. Scans replace it with a new one and leave this one as it was. What changes
        // it in place is a background pass's commits and nothing else (an acknowledged pair is not in it): this
        // pass's own, on this thread, and those of a pass that was cancelled for this one and is still finishing.
        // Both hold the monitor and only give an id that is there another entry, so a read here, without the
        // monitor, finds an entry of before or of after. One that is no longer current is dropped at the commit,
        // which compares it under the monitor.
        val (rows, known, aliases) = synchronized(this) { Triple(currentRows, load(), sourceAliases) }
        val audio = synchronized(this) { currentAudio }
        var updates = ArrayList<Learned>()
        var updatedRows = ArrayList<Int>()
        var marksWaiting = 0
        val marksPerCommit = marksPerCommit(rows.size)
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
            marksWaiting = 0
        }
        // The marks alone, every REMEMBER_MARKS_PER_COMMIT of them (see marksPerCommit): they are what a pass pays for (a quarter of a
        // megabyte read a file), and they cost the registry nothing, since a mark is no part of any of its lines.
        // Only the file beside the registry is written. A pass that dies loses at most one such chunk, where it
        // lost everything. The tags learned in the same openings wait for the registry's own commit as before:
        // after a death they are read again, from files that are then opened for nothing else.
        fun commitMarks() {
            synchronized(this) {
                val current = load()
                val changes = HashMap<String, Entry>()
                for (learned in updates) {
                    val mark = learned.mark ?: continue
                    if (current[learned.old.id] == learned.old) changes[learned.old.id] = learned.old.marked(mark)
                }
                commitInPlace(changes)
                // What is left to commit is the tags, on top of the entries that now hold their marks.
                val waiting = ArrayList<Learned>()
                val waitingRows = ArrayList<Int>()
                for ((k, learned) in updates.withIndex()) {
                    val entry = changes[learned.old.id]
                    if (entry != null) {
                        learned.old = entry
                        learned.mark = null
                        if (rows === currentRows) rows[updatedRows[k]] = entry
                    }
                    if (learned.tags != null || learned.mark != null) {
                        waiting += learned
                        waitingRows += updatedRows[k]
                    }
                }
                updates = waiting
                updatedRows = waitingRows
            }
            marksWaiting = 0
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
                val evidence = safelyRead(probe, mark = !markKnown, tags = !tagsKnown, tooLarge = TrackIdentityTags()) ?: continue
                val tags = if (tagsKnown) null else evidence.tags
                val mark = if (markKnown) null else evidence.mark
                if (tags == null && mark == null) continue
                updates += Learned(old, tags, mark)
                updatedRows += index
                if (mark != null) marksWaiting++
                if (updates.size >= REMEMBER_CHUNK) commitUpdates() else if (marksWaiting >= marksPerCommit) commitMarks()
            }
        } finally {
            commitUpdates()
        }
    }

    /**
     * The tracks that are superseded and not yet acknowledged, each with the track that took its place: the last
     * one, where that track was superseded in its turn (whether or not that was acknowledged), and only while that
     * one is in the library, so that what moves never comes to rest on a track that is gone: a pair whose successor
     * the last scan missed (deleted too, on a card that is out) waits until a scan holds it again. Read from what
     * is kept beside the registry, so it is the same after the process died. A pair one of whose tracks the
     * registry does not hold is not reported.
     *
     * A pair is recorded by a scan, under all of [resolve]'s rules, and stands until a scan finds the row number of
     * the track that went among the audio rows again.
     */
    @Synchronized
    fun superseded(): List<SupersededTrack> {
        val known = load()
        val pairs = supersedings
        val reported = pairs.keys.mapNotNullTo(ArrayList()) { reportable(known, pairs, it) }
        reported.sortBy { it.gone.value }
        return reported
    }

    /** The pairs that stand and that the app was told of, each with the track that took the place of the one that went. */
    @Synchronized
    fun followed(): List<SupersededTrack> {
        load()
        return standing(supersedings).filterValues { it.told }.map { (gone, pair) -> SupersededTrack(TrackId(gone), TrackId(pair.successor)) }
    }

    /** Those of [tracks] that [superseded] would report as they are, without a look at all the other pairs. */
    @Synchronized
    fun stillSuperseded(tracks: Collection<SupersededTrack>): List<SupersededTrack> {
        val known = load()
        val pairs = supersedings
        return tracks.filter { reportable(known, pairs, it.gone.value) == it }
    }

    /** The pair of [gone] among [pairs], the ended ones too, as [superseded] reports it, or null when it does not. */
    private fun reportable(
        known: Map<String, Entry>,
        pairs: Map<String, Superseding>,
        gone: String,
    ): SupersededTrack? {
        val pair = standingPair(pairs, gone)?.takeIf { !it.told && gone in known } ?: return null
        val successor = lastSuccessor(pairs, pair) ?: return null
        val last = known[successor] ?: return null
        if (last.source.isEmpty() || last.left != 0L) return null
        return SupersededTrack(TrackId(gone), TrackId(successor), sameFile = isSameFile(known, pairs, gone))
    }

    /**
     * Whether the track that [gone] is followed to is its own file under another number, at every step of the way.
     * An entry says so while it [waits][Entry.waits]: it lost its number to a new database, and what follows it is
     * the one file with its bytes, on a row first seen since. A track copied and deleted keeps its number; when that
     * falls to another file later, its pair stands already and it does not wait. A track whose number was not dealt
     * again keeps it too, and is not told from a copied one.
     */
    private fun isSameFile(known: Map<String, Entry>, pairs: Map<String, Superseding>, gone: String): Boolean {
        var id = gone
        while (true) {
            val pair = standingPair(pairs, id) ?: return true
            if (known[id]?.waits != true) return false
            id = pair.successor
        }
    }

    /**
     * Whether the evidence of [entry] is to be dropped: it waited too long, and no pair of its among [pairs] waits for
     * the app, which must still be told whose file it is ([isSameFile]).
     */
    private fun isOverdue(entry: Entry, time: Long, pairs: Map<String, Superseding>): Boolean =
        waitedTooLong(entry, time) && standingPair(pairs, entry.id)?.told != false

    /**
     * [acted] were acted on: they are not reported again. An IOException when that cannot be saved, and then they
     * are. The pairs stay on record, so that the tracks that went keep out of their successors' way.
     *
     * Each is acknowledged as it was reported and not otherwise: a pair that has ended since, or whose track is
     * followed to another successor by now (a scan ran while the app was at work), is not the pair the app acted
     * on, and what it would be told of next is not settled by this.
     */
    @Synchronized
    fun forgetSuperseded(acted: Collection<SupersededTrack>) {
        val known = load()
        val pairs = supersedings
        var told: HashMap<String, Superseding>? = null
        for (one in acted) {
            val id = one.gone
            val pair = standingPair(pairs, id.value)?.takeIf { !it.told } ?: continue
            if (lastSuccessor(pairs, pair) != one.successor.value) continue
            val all = told ?: HashMap(pairs).also { told = it }
            all[id.value] = Superseding(pair.successor, told = true)
        }
        val next = told ?: return
        // On storage first: an acknowledgement that is only in memory would be taken back by a restart.
        writeSidecar { writer -> encodeSidecar(known.values, next, writer) }
        supersedings = next
        sidecarUnsaved = false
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

    /** The registered tracks on one of the named storage volumes, as [volumes] names them; those deleted there too. */
    @Synchronized
    fun tracksOn(names: Set<String>): Set<TrackId> {
        if (names.isEmpty()) return emptySet()
        val ids = HashSet<TrackId>()
        for (entry in load().values) if (entry.volume in names) ids += TrackId(entry.id)
        return ids
    }

    /**
     * What one opening of [track]'s file found, its mark when [mark] asks and its tags when [tags] asks: null when
     * the file could not be opened, and each of the two null when it alone could not be read or was not asked for.
     *
     * Null also when the file is not as large as [track]'s revision says: the number has been another file's since
     * the scan (a database rebuilt while the background pass ran), or the file has changed. What it holds is not
     * this track's at this revision, neither the mark nor the tags.
     *
     * [tooLarge] is the answer for tags that
     * break the reader with an Error (a tag larger than the heap is an OutOfMemoryError): one file another app
     * wrote must not end the scan or the process.
     */
    private fun safelyRead(
        track: TrackDescriptor,
        mark: Boolean,
        tags: Boolean,
        tooLarge: TrackIdentityTags? = null,
    ): FileEvidence? = try {
        val evidence = readFile(track, mark, tags)
        val mark = evidence?.mark
        if (mark != null && isOtherSize(track, mark.size)) null else when (val failure = evidence?.tagsFailure) {
            null -> evidence
            is CancellationException -> throw failure
            is Exception -> FileEvidence(mark, null)
            else -> FileEvidence(mark, tooLarge)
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
        val read = read()?.use { decode(it, ::shared) } ?: LinkedHashMap()
        // Before anything is published: a reading that fails with an Error (no memory for the file) must leave
        // nothing loaded. Entries published without what is kept beside them had the next save write that file
        // anew, empty of every time and pair.
        attachSidecar(read)
        publish(read)
        return read
    }

    /**
     * Gives the entries of [known] what is kept beside the registry for their rows, and reads the superseded pairs.
     *
     * A mark is given for the track, the row and the revision the entry holds now, and for no other. The time a
     * track was first seen is the one saved for it under its row; a track the file does not name there was
     * registered while the file could not be written, or by release 0.9.6 during a stay on it, and its time is
     * [SEEN_UNKNOWN], not "before any on record": such a track may be newer than every one that has a time.
     *
     * A file that is missing, cannot be read or is damaged anywhere gives nothing: no marks, no pairs, and every
     * row as one from before times were kept ([SEEN_BEFORE_RECORDS]), which is what the rows of a registry of 0.9.6
     * are. None of them is a successor then, so nothing is superseded among them.
     *
     * A file older than the registry may still name a track that has no row by the number it had: that is kept apart
     * for the next scan ([Interrupted]).
     */
    private fun attachSidecar(known: MutableMap<String, Entry>) {
        supersedings = emptyMap()
        interrupted = null
        val saved = savedSidecar() ?: return
        val changed = ArrayList<Entry>()
        val rowless = ArrayList<Entry>()
        val undated = ArrayList<String>()
        for (entry in known.values) {
            if (entry.source.isEmpty()) {
                // A track that waits for its file is kept under a name of its own; any other without a row has nothing.
                val row = saved.rows[waitingName(entry.id)]?.takeIf { it.id == entry.id && it.left > 0 }
                if (row == null) {
                    rowless += entry
                    continue
                }
                val mark = row.mark?.takeIf { row.revision == entry.revision }
                changed += (mark?.let(entry::marked) ?: entry).copy(firstSeen = row.firstSeen, left = row.left)
                continue
            }
            // What is saved for a row is saved for the track that had it: after a rebuilt database the number may be
            // another track's, and a file that could not be written since still speaks of the old one.
            val row = saved.rows[entry.source]?.takeIf { it.id == entry.id }
            if (row == null) undated += entry.id
            val seen = row?.firstSeen ?: SEEN_UNKNOWN
            val left = row?.left ?: 0
            val mark = row?.mark?.takeIf { row.revision == entry.revision }
            if (mark != null || seen != entry.firstSeen || left != entry.left) {
                changed += (mark?.let(entry::marked) ?: entry).copy(firstSeen = seen, left = left)
            }
        }
        for (entry in changed) known[entry.id] = entry
        // A pair names two registered tracks, or it is not this registry's.
        supersedings = saved.pairs.filter { (gone, pair) -> gone != pair.successor && gone in known && pair.successor in known }
        interrupted = interruption(saved, rowless, undated)
    }

    /**
     * The tracks among [rowless] that [saved] still names by a number, as they waited for their files; null when there
     * is none, the usual case: a file saved after the registry names no number for a track without a row. A mark is
     * the track's only at the revision the registry holds.
     */
    private fun interruption(saved: Sidecar, rowless: List<Entry>, undated: List<String>): Interrupted? {
        if (rowless.isEmpty()) return null
        val wanted = rowless.mapTo(HashSet()) { it.id }
        val named = HashMap<String, String>()
        for ((source, row) in saved.rows) if (row.id in wanted && source != waitingName(row.id)) named[row.id] = source
        val lost = HashMap<String, Entry>()
        for (entry in rowless) {
            // A track that is superseded was not waiting: its pair stands without its evidence.
            val source = named[entry.id]?.takeIf { supersedings[entry.id]?.ended != false } ?: continue
            val row = saved.rows.getValue(source)
            val mark = row.mark?.takeIf { row.revision == entry.revision }
            lost[source] = (mark?.let(entry::marked) ?: entry).copy(firstSeen = row.firstSeen, left = row.left)
        }
        if (lost.isEmpty()) return null
        val times = undated.associateWithTo(HashMap()) { SEEN_UNKNOWN }
        for (row in saved.rows.values) {
            // One the file names with no time was of unknown age before, and stays so.
            if (row.id in times) if (row.firstSeen == SEEN_UNKNOWN) times -= row.id else times[row.id] = row.firstSeen
        }
        return Interrupted(lost, times)
    }

    /**
     * Before a scan: the tracks that lost their rows in the interrupted scan because their numbers were judged under a
     * new database wait from now on, by that scan's own test ([mayBeSought]). Which those are, the number a track had
     * says, judged as that scan judged it ([rowIdsFor]): all of them in a scan that is again one under a new database
     * (the provider's version is recorded only when both files are saved), and otherwise those whose number is still on
     * the list of unchecked rows, which loses none before both files are saved ([recordUnchecked]). A track that lost
     * its row in any other way is without evidence, as it always was.
     *
     * And the rows the interrupted scan registered are first seen now, or none of them could be a file one of these
     * tracks is followed to; a track it followed is as old as it was.
     */
    private fun takeUpInterrupted(scan: RowIds) {
        val current = load()
        val found = interrupted ?: return
        interrupted = null
        val time = now()
        if (time <= 0) return
        val waiting = found.lost.filter { (source, entry) ->
            rowIdsFor(source, scan) == RowIds.NEW_DATABASE && mayBeSought(entry, time)
        }.values
        if (waiting.isEmpty()) return
        // In place, as [remember] does: each id is in the map already, and no line of the registry changes.
        for (entry in waiting) current[entry.id] = if (entry.left > 0) entry else entry.copy(left = time)
        for ((id, seen) in found.undated) {
            val entry = current[id]?.takeIf { it.firstSeen == SEEN_UNKNOWN } ?: continue
            current[id] = entry.copy(firstSeen = if (seen == SEEN_UNKNOWN) time else seen)
        }
        sidecarUnsaved = true
    }

    /**
     * The file beside the registry as [readSidecar] gives it; null when there is none or it is damaged. A reading
     * that fails is tried once more before the file counts as lost: the next save replaces it, and an error of the
     * storage that passes must not cost what an intact file holds.
     */
    private fun savedSidecar(): Sidecar? {
        repeat(2) {
            try {
                return readSidecar()?.use(::decodeSidecar)
            } catch (_: IOException) {
                // Once more.
            } catch (_: Exception) {
                return null
            }
        }
        return null
    }

    /**
     * Writes what is kept beside the registry when some of it is not on storage yet. Never an error: the registry
     * is saved already, and what is lost with this file is read or found again, or errs on the side that vetoes
     * (see [readSidecar]).
     */
    private fun saveSidecar() {
        if (!sidecarUnsaved) return
        val current = entries ?: return
        val pairs = supersedings
        try {
            writeSidecar { writer -> encodeSidecar(current.values, pairs, writer) }
            sidecarUnsaved = false
        } catch (_: IOException) {
            // Tried again with the next thing saved.
        }
    }

    /**
     * Stores [changes] (entries of ids already registered, with their ids and sources unchanged) and only then
     * replaces them in the published map, in place: a full copy of a 100,000-song registry per commit was as large
     * as the registry itself. "Stores" is the registry: an IOException when it cannot be written, and nothing is
     * replaced then. What the changes add beside it (marks) is written after, and a failure there is not an error:
     * the entries hold the marks in memory, and the file is tried again with the next thing saved. Callers hold the
     * monitor.
     */
    private fun commitInPlace(changes: Map<String, Entry>) {
        if (changes.isEmpty()) return
        val current = load()
        // A mark alone changes no line of the registry: the 10,000 marks a registry of 0.9.6 gains do not rewrite it.
        if (changes.any { (id, entry) -> current[id]?.sameLine(entry) != true }) {
            write { writer -> encode(current.values.map { changes[it.id] ?: it }, writer) }
        }
        if (changes.any { (id, entry) -> current[id]?.sameSidecar(entry) != true }) sidecarUnsaved = true
        for ((id, entry) in changes) current[id] = entry
        saveSidecar()
    }

    /**
     * [next] must be a map this registry owns; only [commitInPlace] changes it afterwards. [pairs] are the
     * superseded pairs that stand with it, and [unsaved] says whether it or they hold something that is kept beside
     * the registry and is not on storage yet.
     */
    private fun commit(next: MutableMap<String, Entry>, pairs: Map<String, Superseding>, unsaved: Boolean) {
        // Publication follows durable storage. A failed save must never expose aliases that
        // disappear after a restart, or rewrite any of the user's other stores.
        if (entries?.let { sameLines(it, next) } != true) write { writer -> encode(next.values, writer) }
        // Published even when unchanged: these entries share their strings with the scan's rows,
        // where the decoded ones held a private copy of every ID, volume and revision.
        publish(next)
        supersedings = pairs
        if (unsaved) sidecarUnsaved = true
        saveSidecar()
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
         * [Entry.firstSeen] of a row that was registered before such times were kept: every row of a registry of
         * 0.9.6, and every row when the file beside the registry is lost. Earlier than any time on record, so such
         * a track can be superseded by a copy made since, and is itself never a successor.
         */
        private const val SEEN_BEFORE_RECORDS = 0L

        /**
         * [Entry.firstSeen] of a row whose time was not saved (see [attachSidecar]), or was never told (a clock
         * that names none). The stricter reading both ways: it is not a successor, and it was not seen before
         * anything, so nothing supersedes it either.
         */
        private const val SEEN_UNKNOWN = Long.MAX_VALUE

        /**
         * The release-track id of an entry whose row is gone, as far as it is known to be what its file carried at
         * the end: read at the entry's last revision. An entry changed in place after its tags were read, and not
         * read since, has none, and neither has one whose row named no revision (nothing says it did not change).
         * For superseding only; it still counts among the files that carry the id, which is the side that vetoes.
         */
        fun lastReleaseTrack(entry: Entry): String? =
            entry.tags?.releaseTrack?.takeIf { !entry.revision.isEmpty() && entry.checked == entry.revision }

        /**
         * Whether the file of [entry], whose number a new database gave to another file, is worth looking for at [time]:
         * there is evidence to know it by, and it left the library just now or within [SUPERSEDING_WINDOW_MS] (the
         * scans before may have missed it while the provider was still indexing). A file that was gone long before is
         * not: nothing ties a new file to it, and its number was all it had. A clock behind that day does not say it
         * was long before.
         */
        fun mayBeSought(entry: Entry, time: Long): Boolean =
            (entry.markSize > 0 || lastReleaseTrack(entry) != null) &&
                (entry.left == 0L || (time > 0 && time - entry.left <= SUPERSEDING_WINDOW_MS))

        /**
         * Whether [entry] waits for its file ([Entry.waits]) for longer than a move takes, by a clock at [time]. A
         * clock behind the day it was missed (a phone that starts in 1970 until the network sets it) says nothing of
         * how long that is: the evidence dropped then would not come back with the right time.
         */
        fun waitedTooLong(entry: Entry, time: Long): Boolean =
            entry.waits && time > 0 && time - entry.left > SUPERSEDING_WINDOW_MS

        fun hasIds(tags: TrackIdentityTags?): Boolean = tags?.releaseTrack != null || tags?.recording != null

        /**
         * The one of [holders], the registered entries with one content mark, that a new file with this mark can be;
         * null when that is not certain. One that waits for its file is a second holder like any other, but not beside
         * a track that was in the library until this scan: that one's file went and came between two scans, and it is
         * followed as it would be had the other's mark not been kept.
         */
        fun onlyHolder(holders: List<Entry>): Entry? = holders.singleOrNull()
            ?: holders.filter { !it.waits }.takeIf { it.size < holders.size }?.singleOrNull()?.takeIf { it.left == 0L }

        /** The pair of [gone] in [all], if it stands: for one track, where [standing] goes through them all. */
        fun standingPair(all: Map<String, Superseding>, gone: String): Superseding? = all[gone]?.takeIf { !it.ended }

        /** The pairs of [all] that stand: all of them, but for the few that ended. */
        fun standing(all: Map<String, Superseding>): Map<String, Superseding> =
            if (all.values.none { it.ended }) all else all.filterValues { !it.ended }

        /**
         * The track that what was kept for a track comes to rest on, [pair] being its pair among those of [all] that
         * stand: its successor, or the last one where that track was superseded in its turn. A chain is no longer
         * than the pairs; a ring (a file changed by hand) has no end, and null says so.
         */
        fun lastSuccessor(all: Map<String, Superseding>, pair: Superseding): String? {
            var successor = pair.successor
            var steps = all.size
            while (steps-- > 0) successor = standingPair(all, successor)?.successor ?: return successor
            return successor.takeIf { standingPair(all, it) == null }
        }

        /**
         * Whether [successor] is a track that was once superseded by [gone], in a pair that ended when its row came
         * back. By then the app may have moved what was kept for it to [gone], and with [gone] going it must find
         * its way back: 0.9.6 never moved it, and the track that returned had everything. So for these two the
         * times are not asked ([mayFollow]), which would refuse it: the track that came back is the older one.
         * Every other rule of a superseding holds. Not for a [gone] that lost its number to a new database: its file
         * may only not be indexed yet. On every device: where a pair can be made (below Android 11
         * only for the rows of one scan), what it moved must be able to come back.
         */
        fun returnedFrom(
            records: Map<String, Superseding>,
            gone: Entry,
            successor: Entry,
            /** The tracks whose pairs the scan at hand ends, where [records] do not say so yet. */
            endingNow: Set<String> = emptySet(),
        ): Boolean = gone.source.isNotEmpty() &&
            records[successor.id]?.let { (it.ended || successor.id in endingNow) && it.successor == gone.id } == true

        /** Whether two files are known to hold different bytes: both have a mark, and the marks differ. */
        fun differentBytes(one: ContentMark?, other: ContentMark?): Boolean =
            one != null && other != null && one.size > 0 && other.size > 0 && one != other

        /**
         * Whether [successor] taking the place of [gone], at a scan at [time], is a move made by copying and
         * deleting, as far as the times on record say: the successor was first seen at a known time, after the
         * track that went (two tracks first seen in one scan are neither's copy), and no further than
         * [SUPERSEDING_WINDOW_MS] from the day the track that went left the library ([Entry.left]; this scan, when
         * it is the first to miss it). Before that day, the usual order, or after it, while the original still lay
         * in a trash. A clock that went back behind either time says nothing of how far apart they are, and
         * nothing is superseded then.
         *
         * The file of a track that lost its number to a new database ([Entry.waits]) comes back as a row that no scan
         * before knew: a track first seen earlier is a copy that was kept beside it, not its file.
         */
        fun mayFollow(gone: Entry, successor: Entry, time: Long): Boolean {
            val seen = successor.firstSeen
            if (seen <= SEEN_BEFORE_RECORDS || seen == SEEN_UNKNOWN) return false
            if (seen <= gone.firstSeen) return false
            if (gone.source.isEmpty() && seen < gone.left) return false
            val left = if (gone.left > 0) gone.left else time
            if (time < seen || time < left) return false
            return kotlin.math.abs(left - seen) <= SUPERSEDING_WINDOW_MS
        }

        /**
         * Whether [successor] was first seen in the very scan that first missed [gone]: one scan stamps both with
         * one reading of the clock. The file went and its copy came between two scans, a move as a relocation
         * knows it.
         */
        fun sameScan(gone: Entry, successor: Entry): Boolean = gone.left > 0 && gone.left == successor.firstSeen

        /** How far MediaStore's length for one file moves between two readings of it (a retag, another extractor). */
        private const val SAME_FILE_DURATION_MS = 1_000L

        /** Reads per registry commit in [remember]; the marks among them are saved sooner (REMEMBER_MARKS_PER_COMMIT). */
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

        /**
         * First line of the file kept beside the registry. Its number is also the number of the scheme the marks
         * were made by ([contentMarkOf]): a file of another number is not read at all, so marks of two schemes are
         * never compared. The times and the pairs go with it, which is the loss [readSidecar] describes.
         */
        const val SIDECAR_HEADER = "latentjam-track-evidence-v3"

        /**
         * A registered row as that file holds it: the track [id] that had it, when that track was first seen, when
         * the row [left] the library (0 for one that has not) and, for [revision], its [mark].
         */
        class SavedRow(val id: String, val firstSeen: Long, val left: Long, val revision: Revision?, val mark: ContentMark?)

        /** What that file holds: its rows by their sources, and the superseded pairs by the track that went. */
        class Sidecar(val rows: Map<String, SavedRow>, val pairs: Map<String, Superseding>)

        fun plain(value: String): Boolean = value.none { it == '|' || it == '\n' || it == '\r' }

        /**
         * `r|source|id|seen|left` for an entry with a row, and `|revision|size|high|low` after it when the row was
         * read for its mark at that revision (the digest's halves as signed decimals). `id` is empty for a track
         * that goes by its row's number, which nearly all do, and written as the registry writes its fields
         * otherwise. A track that waits for its file has the name [waitingName] gives it for `source`, which is no
         * row's: release 0.9.9 reads such a line, finds no row for it, and leaves it out of what it writes.
         * `seen` is the time in milliseconds, `0` for a track from before times were kept and `-` for a
         * time that is not known; `left` is the time the row left the library, empty for one that is in it. Null
         * for an entry with neither, or one this plain line cannot hold: such a track has no known time when it is
         * read back.
         */
        fun rowLine(entry: Entry): String? {
            val source = if (entry.waits) waitingName(entry.id) else entry.source
            if (source.isEmpty() || !plain(source)) return null
            val seen = if (entry.firstSeen == SEEN_UNKNOWN || entry.firstSeen < 0) "-" else entry.firstSeen.toString()
            val id = if (entry.id == entry.source) "" else PayloadHex.encode(entry.id)
            val row = "r|$source|$id|$seen|${if (entry.left > 0) entry.left.toString() else ""}"
            if (!entry.marked || entry.revision.isEmpty()) return row
            val revision = entry.revision.toString()
            if (!plain(revision)) return row
            return "$row|$revision|${entry.markSize}|${entry.markHigh}|${entry.markLow}"
        }

        /** What stands for the row of a track that waits for its file, by its [id]: MediaStore's numbers are digits. */
        fun waitingName(id: String): String = "gone:${PayloadHex.encode(id)}"

        /**
         * `p|gone|successor|state`, the two ids as the registry writes its fields; the state is 0 for a pair that
         * waits, 1 for one the app was told of, and 2 for one that ended.
         */
        fun pairLine(gone: String, pair: Superseding): String =
            "p|${PayloadHex.encode(gone)}|${PayloadHex.encode(pair.successor)}|${if (pair.ended) 2 else if (pair.told) 1 else 0}"

        /**
         * `SIDECAR_HEADER \n sha256(body) \n body`: one [rowLine] per entry with a row or waiting for one, sorted by ID, then one
         * [pairLine] per pair, sorted by the track that went. Two passes, as [encode].
         */
        fun encodeSidecar(values: Collection<Entry>, pairs: Map<String, Superseding>, writer: Writer) {
            val sorted = values.filter { it.source.isNotEmpty() || it.waits }.sortedBy { it.id }
            val gone = pairs.keys.sorted()
            fun lines(each: (String) -> Unit) {
                for (entry in sorted) rowLine(entry)?.let(each)
                for (id in gone) each(pairLine(id, pairs.getValue(id)))
            }
            val digest = MessageDigest.getInstance("SHA-256")
            var first = true
            lines { line ->
                if (!first) digest.update('\n'.code.toByte())
                digest.update(line.encodeToByteArray())
                first = false
            }
            writer.write(SIDECAR_HEADER)
            writer.write("\n")
            writer.write(hexDigest(digest))
            lines { line ->
                writer.write("\n")
                writer.write(line)
            }
            // An empty body still ends the digest's line, as the registry's does.
            if (first) writer.write("\n")
        }

        /** What a file [encodeSidecar] wrote holds; null for anything else, a file cut short or changed included. */
        fun decodeSidecar(reader: Reader): Sidecar? {
            val input = if (reader is BufferedReader) reader else BufferedReader(reader, 16 * 1024)
            if (input.readLine() != SIDECAR_HEADER) return null
            val expected = input.readLine() ?: return null
            val digest = MessageDigest.getInstance("SHA-256")
            val rows = HashMap<String, SavedRow>()
            val pairs = HashMap<String, Superseding>()
            var first = true
            while (true) {
                val line = input.readLine() ?: break
                if (!first) digest.update('\n'.code.toByte())
                first = false
                digest.update(line.encodeToByteArray())
                if (line.isEmpty()) continue
                val fields = line.split('|')
                when (fields[0]) {
                    "r" -> {
                        if ((fields.size != 5 && fields.size != 9) || fields[1].isEmpty()) return null
                        val id = if (fields[2].isEmpty()) fields[1] else {
                            PayloadHex.decode(fields[2])?.takeIf(String::isNotEmpty) ?: return null
                        }
                        val seen = if (fields[3] == "-") SEEN_UNKNOWN else fields[3].toLongOrNull()?.takeIf { it >= 0 } ?: return null
                        val left = if (fields[4].isEmpty()) 0 else fields[4].toLongOrNull()?.takeIf { it > 0 } ?: return null
                        val row = if (fields.size == 5) SavedRow(id, seen, left, null, null) else {
                            if (fields[5].isEmpty()) return null
                            val size = fields[6].toLongOrNull()?.takeIf { it >= 0 } ?: return null
                            val high = fields[7].toLongOrNull() ?: return null
                            val low = fields[8].toLongOrNull() ?: return null
                            SavedRow(id, seen, left, Revision.of(fields[5]), ContentMark(size, high, low))
                        }
                        if (rows.put(fields[1], row) != null) return null
                    }
                    "p" -> {
                        if (fields.size != 4 || (fields[3] != "0" && fields[3] != "1" && fields[3] != "2")) return null
                        val gone = PayloadHex.decode(fields[1])?.takeIf(String::isNotEmpty) ?: return null
                        val successor = PayloadHex.decode(fields[2])?.takeIf(String::isNotEmpty) ?: return null
                        val pair = Superseding(successor, told = fields[3] == "1", ended = fields[3] == "2")
                        if (pairs.put(gone, pair) != null) return null
                    }
                    else -> return null
                }
            }
            return Sidecar(rows, pairs).takeIf { hexDigest(digest) == expected }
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

/**
 * How many content marks the background pass ([AndroidTrackIdentities.remember]) learns before it saves them. A
 * process killed during a pass loses the reads of at most this many files, 64 MB of them, and the next pass goes
 * on from there. Each save writes the whole file beside the registry (a little over 100 bytes a song), so a first
 * pass over 10,000 songs writes about a megabyte 40 times, for 2.4 GB read.
 */
internal const val REMEMBER_MARKS_PER_COMMIT = 256

/**
 * The marks a pass over [rows] files learns between two saves: [REMEMBER_MARKS_PER_COMMIT], and more in a library
 * so large that this would be more than [REMEMBER_MARK_COMMITS] saves a pass. Every save writes the whole file, so
 * what a pass writes grows with the square of the library: 100,000 songs saved every 256 would write 4.5 GB.
 */
internal fun marksPerCommit(rows: Int): Int = maxOf(REMEMBER_MARKS_PER_COMMIT, rows / REMEMBER_MARK_COMMITS)

private const val REMEMBER_MARK_COMMITS = 64

/**
 * How many files one scan opens for their content marks, at most. A scan holds the registry's monitor and the
 * library's scan lock until it returns, and release 0.9.6 opened no file at all for a library without MusicBrainz
 * ids: with no bound, a library of 5,000 such files reorganised by copy and delete had one scan open all 5,000.
 * At a quarter of a megabyte a mark this is 8 MB of reads, enough for an album or two moved between two scans.
 * What is beyond it is not lost: see [AndroidTrackIdentities.resolve].
 */
internal const val SCAN_MARK_READS = 32

/**
 * How far apart the day a track left the library and the day its successor was first seen may lie. Superseding is
 * for a move made by copying a file and deleting the original, and a move is over soon: the copy is made, the app
 * may scan in between, and the original is deleted. A copy first seen longer before that is a second copy the
 * listener kept, not a move in progress, and what was kept for the one that is deleted then is not the other's.
 * The other way round, a copy can turn up while the original still lies in a trash, and the system's trash keeps a
 * file for 30 days. How long the original then stays there is no part of this: it left the library on the day it
 * was put there.
 */
internal const val SUPERSEDING_WINDOW_MS = 30L * 24 * 60 * 60 * 1000

/** Whether a file of [bytes] bytes is not as large as [track]'s revision says; false when either names no size. */
public fun isOtherSize(track: TrackDescriptor, bytes: Long): Boolean =
    bytes > 0 && Revision.of(track.sourceRevision.orEmpty()).bytes.let { it != null && it != bytes }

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

    /** Whether both name the same size in bytes, of a file that has any; false when either has none. */
    fun sameSizeAs(other: Revision): Boolean = text == null && other.text == null && size > 0 && size == other.size

    /** The file's size and modified time on [volume], which outlast MediaStore's database; null when either is not named. */
    fun stamp(volume: String): FileStamp? =
        if (text == null && size > 0 && modified > 0) FileStamp(volume, size, modified) else null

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

/** What a file keeps when MediaStore numbers it anew: see [Revision.stamp]. */
internal data class FileStamp(val volume: String, val size: Long, val modified: Long)
