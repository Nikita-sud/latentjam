/*
 * Copyright (c) 2026 LatentJam Project
 * SPDX-License-Identifier: Apache-2.0
 */
package io.github.nikitasud.latentjam.library

import io.github.nikitasud.latentjam.library.tags.TrackIdentityTags
import io.github.nikitasud.latentjam.smart.PayloadHex
import io.github.nikitasud.latentjam.smart.TrackDescriptor
import io.github.nikitasud.latentjam.smart.TrackId
import java.io.IOException
import java.io.StringReader
import java.io.StringWriter

/** A MediaStore row of a three-minute M4A on the device's own storage. */
internal fun identityTrack(id: String, revision: String = "v1") = TrackDescriptor(
    id = TrackId(id), title = "Song", artist = "Old artist", album = "Album", durationMs = 180_000,
    audioUri = "content://media/external/audio/media/$id", sourceRevision = revision,
    storageVolume = "external_primary", fileName = "song.m4a", folderPath = "Music/Old artist/",
)

/** One private file of the registry, in memory. */
internal class IdentityDisk {
    var payload: String? = null
    var fail = false
    var writes = 0
    fun save(value: String) { if (fail) throw IOException("full"); payload = value; writes++ }
}

/**
 * The identity registry over files in memory and a reader of files that are not there. [trashVisible] is what
 * Android 11 brought: the set of all audio rows a scan is given holds the rows in the trash too.
 */
internal open class IdentityFixture(val tags: TrackIdentityTags, val trashVisible: Boolean = true) {
    val disk = IdentityDisk()

    /**
     * What is kept beside the registry, in one file: the content marks, when each row was first seen, and the
     * superseded pairs.
     */
    val marks = IdentityDisk()

    /** What the next reading of that file fails with, once. */
    var marksReadFailure: Throwable? = null

    /** The clock, which stands still until a test moves it. */
    var now = 1_700_000_000_000L

    fun later(days: Int = 0, ms: Long = 0) { now += days * DAY_MS + ms }

    /** How many files were opened, and for how many of them the tags and the mark were asked. */
    var reads = 0
    var tagReads = 0
    var markReads = 0
    var reader: (TrackDescriptor) -> TrackIdentityTags? = { tags }

    /**
     * The mark of each row's file. Until a test says otherwise every row, at every revision, is a file of its own:
     * nothing is the copy of anything.
     */
    var marker: (TrackDescriptor) -> ContentMark? = { ownMark(it) }

    /** The list of rows not yet checked under the provider's database, as its file holds it: here none are left. */
    var unchecked: String? = UNCHECKED_NONE
    var uncheckedFails = false
    fun fresh() = AndroidTrackIdentities(
        { disk.payload?.let(::StringReader) },
        { contents -> disk.save(StringWriter().also(contents).toString()) },
        readUnchecked = { unchecked },
        writeUnchecked = { if (uncheckedFails) throw IOException("full"); unchecked = it },
        readSidecar = {
            marksReadFailure?.let { failure -> marksReadFailure = null; throw failure }
            marks.payload?.let(::StringReader)
        },
        writeSidecar = { contents -> marks.save(StringWriter().also(contents).toString()) },
        now = { now },
        allRowsIncludeTrash = trashVisible,
    ) { track, wantMark, wantTags ->
        reads++
        if (wantTags) tagReads++
        if (wantMark) markReads++
        fileEvidence(mark = if (wantMark) ({ marker(track) }) else null, tags = if (wantTags) ({ reader(track) }) else null)
    }
    var registry = fresh()
    var rowIds = RowIds.UNVERSIONED
    /**
     * A scan as the library runs one: the registry is first asked whether it has anything to look for, and only
     * then told which audio rows exist at all ([present], null when the provider could not be asked) and whether
     * all storage is there.
     */
    fun scan(vararg tracks: TrackDescriptor, present: Set<String>? = tracks.map { it.id.value }.toSet(), storage: Boolean = true): List<TrackDescriptor> {
        val rows = tracks.toList()
        val probe = registry.needsRelocationProbe(rows, rowIds)
        return registry.resolve(rows, if (probe) present else null, probe && storage, rowIds)
    }
    fun remember() = registry.remember()
    fun restart() { registry = fresh() }

    /** The lines of the file beside the registry, without its header and its digest. */
    private fun sidecarLines(): List<String> = marks.payload?.split('\n')?.drop(2).orEmpty().filter(String::isNotEmpty)

    /** The marks on storage, each as `source|revision|size|high|low`. */
    fun markLines(): List<String> = sidecarLines().filter { it.startsWith("r|") }.map { it.split('|') }
        .filter { it.size == 9 }.map { it.drop(5).joinToString("|", prefix = it[1] + "|") }

    /** When each row was first seen, as storage holds it: `0` for before any time was kept, `-` for not known. */
    fun firstSeen(): Map<String, String> = sidecarLines().filter { it.startsWith("r|") }.map { it.split('|') }
        .associate { it[1] to it[3] }

    /** When a scan first found each row missing, as storage holds it: empty for a row that is in the library. */
    fun left(): Map<String, String> = sidecarLines().filter { it.startsWith("r|") }.map { it.split('|') }
        .associate { it[1] to it[4] }

    /** The superseded pairs that stand, as storage holds them: each as gone to successor, and whether the app was told. */
    fun pairLines(): Map<Pair<String, String>, Boolean> = sidecarLines().filter { it.startsWith("p|") }.map { it.split('|') }
        .filter { it[3] != "2" }.associate { (PayloadHex.decode(it[1])!! to PayloadHex.decode(it[2])!!) to (it[3] == "1") }

    /** The pairs on storage that ended when the row of the track that went came back, each as gone to successor. */
    fun endedPairs(): Set<Pair<String, String>> = sidecarLines().filter { it.startsWith("p|") }.map { it.split('|') }
        .filter { it[3] == "2" }.mapTo(HashSet()) { PayloadHex.decode(it[1])!! to PayloadHex.decode(it[2])!! }

    /** The app acted on the pairs it was told of for [gone]. */
    fun forget(vararg gone: String) = registry.forgetSuperseded(registry.superseded().filter { it.gone.value in gone })

    companion object {
        const val DAY_MS = 24L * 60 * 60 * 1000

        /** The file of rows not yet checked, with none left: its header line alone. */
        const val UNCHECKED_NONE = "latentjam-unchecked-rows-v1"

        /** The mark of a file that is like no other: as large as its row says, when the row says. */
        fun ownMark(track: TrackDescriptor): ContentMark = ContentMark(
            size = Revision.of(track.sourceRevision.orEmpty()).bytes ?: 1_000L,
            high = track.id.value.hashCode().toLong(),
            low = track.sourceRevision.hashCode().toLong(),
        )
    }
}

/** A MediaStore row as the provider reports it: its file's format, length and size:modified:generation. */
internal fun identityRow(id: String, name: String, seconds: Int, size: Long, modified: Long = 1_700_000_000, generation: Long = 7) =
    identityTrack(id, androidMediaSourceRevision(size, modified, generation)).copy(fileName = name, durationMs = seconds * 1_000L)
