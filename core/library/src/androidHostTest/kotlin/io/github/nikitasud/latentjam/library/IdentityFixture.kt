/*
 * Copyright (c) 2026 LatentJam Project
 * SPDX-License-Identifier: Apache-2.0
 */
package io.github.nikitasud.latentjam.library

import io.github.nikitasud.latentjam.library.tags.TrackIdentityTags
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

/** The identity registry over files in memory and a reader of files that are not there. */
internal open class IdentityFixture(val tags: TrackIdentityTags) {
    val disk = IdentityDisk()

    /** The content marks, which are kept beside the registry. */
    val marks = IdentityDisk()

    /** How many files were opened, and for how many of them the tags were asked. */
    var reads = 0
    var tagReads = 0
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
        readMarks = { marks.payload?.let(::StringReader) },
        writeMarks = { contents -> marks.save(StringWriter().also(contents).toString()) },
    ) { track, wantTags ->
        reads++
        if (wantTags) tagReads++
        fileEvidence(mark = { marker(track) }, tags = if (wantTags) ({ reader(track) }) else null)
    }
    var registry = fresh()
    var rowIds = RowIds.UNVERSIONED
    fun scan(vararg tracks: TrackDescriptor, present: Set<String>? = tracks.map { it.id.value }.toSet(), storage: Boolean = true) =
        registry.resolve(tracks.toList(), present, storage, rowIds)
    fun remember() = registry.remember()
    fun restart() { registry = fresh() }

    companion object {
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
