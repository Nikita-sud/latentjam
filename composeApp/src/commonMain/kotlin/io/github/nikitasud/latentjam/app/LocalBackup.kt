/*
 * Copyright (c) 2026 LatentJam Project
 * SPDX-License-Identifier: Apache-2.0
 */
package io.github.nikitasud.latentjam.app

import io.github.nikitasud.latentjam.smart.associateByIdValue
import io.github.nikitasud.latentjam.app.sync.ListenTwins
import io.github.nikitasud.latentjam.app.sync.SongFacts
import io.github.nikitasud.latentjam.app.sync.listenKey
import io.github.nikitasud.latentjam.app.sync.songFacts
import io.github.nikitasud.latentjam.history.Favorites
import io.github.nikitasud.latentjam.history.ListenEvent
import io.github.nikitasud.latentjam.history.ListenOrigin
import io.github.nikitasud.latentjam.history.ListenStart
import io.github.nikitasud.latentjam.history.ListeningHistory
import io.github.nikitasud.latentjam.history.PickSurface
import io.github.nikitasud.latentjam.history.RecentSearches
import io.github.nikitasud.latentjam.history.SmartExclusionState
import io.github.nikitasud.latentjam.history.SmartExclusions
import io.github.nikitasud.latentjam.history.epochMillis
import io.github.nikitasud.latentjam.history.isImported
import io.github.nikitasud.latentjam.library.AlbumSort
import io.github.nikitasud.latentjam.library.FolderSort
import io.github.nikitasud.latentjam.library.MusicLibrary
import io.github.nikitasud.latentjam.library.Playlist
import io.github.nikitasud.latentjam.library.Playlists
import io.github.nikitasud.latentjam.library.reconcilePlaylistAddedOrder
import io.github.nikitasud.latentjam.library.SongSort
import io.github.nikitasud.latentjam.library.SongSortDirection
import io.github.nikitasud.latentjam.playback.MAX_CROSSFADE_SECONDS
import io.github.nikitasud.latentjam.smart.PayloadHex
import io.github.nikitasud.latentjam.smart.TrackDescriptor
import io.github.nikitasud.latentjam.smart.TrackId
import io.github.nikitasud.latentjam.smart.text.UnicodeForm
import io.github.nikitasud.latentjam.smart.text.normalizeUnicode
import kotlinx.coroutines.CancellationException
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.sync.Mutex
import kotlinx.coroutines.sync.withLock
import kotlinx.coroutines.withContext

/** File extension offered by the future platform document picker. The payload is always local. */
internal const val LOCAL_BACKUP_FILE_EXTENSION: String = "ljbackup"

/** Import behavior exposed separately so Settings can offer an honest merge/replace confirmation. */
internal enum class LocalBackupRestoreMode { MERGE, REPLACE }

/** Sections can be selected independently by a future import confirmation sheet. */
internal data class LocalBackupSections(
    val settings: Boolean = true,
    val playlists: Boolean = true,
    val listeningHistory: Boolean = true,
    val recentSearches: Boolean = true,
    val hiddenTracks: Boolean = true,
    val smartExclusions: Boolean = true,
    /** Added with backup v9; an older file carries no favourites, and the current ones stay. */
    val favorites: Boolean = true,
    /** The duplicate finder's "Not duplicates" verdicts; like [favorites], from v9 on. */
    val duplicateDecisions: Boolean = true,
)

internal data class LocalBackupSettings(
    val themeMode: ThemeMode,
    val startPage: StartPage,
    val trackColorMode: TrackColorMode,
    val smartQueueLength: Int,
    val saveListeningHistory: Boolean,
    val rememberSearches: Boolean,
    /** Added in backup v3; legacy snapshots restore the safe disabled default. */
    val includeNoveltyMixes: Boolean = false,
    /** Added in backup v3; legacy snapshots restore the safe disabled default. */
    val normalizeVolume: Boolean = false,
    /** Added in backup v3; legacy snapshots restore the safe disabled default. */
    val crossfadeSeconds: Int = 0,
    /** Added in backup v4; older snapshots keep Map disabled by default. */
    val pageLayout: PageLayout = PageLayout(),
    /** Added in backup v6; older snapshots restore the default. */
    val artistVariety: Int = DEFAULT_ARTIST_VARIETY,
    /**
     * The Tracks tab's order, added in backup v7. Travels as its own record, so a v6 file written
     * before that record existed — like every older format — restores the default; the interim v6
     * files that already carry it keep their orders.
     */
    val songSort: SortChoice<SongSort> = DEFAULT_SONG_SORT,
    /** The Albums tab's order; see [songSort]. */
    val albumSort: SortChoice<AlbumSort> = DEFAULT_ALBUM_SORT,
    /** An artist's page order; see [songSort]. */
    val artistAlbumSort: SortChoice<AlbumSort> = DEFAULT_ARTIST_ALBUM_SORT,
    val groupSortOrders: GroupSortOrders = GroupSortOrders(),
    /** Added in backup v11 with the "K" record; older snapshots restore the default look. */
    val appearance: Appearance = Appearance(),
    /** The browse header's style; see [appearance]. */
    val pageHeaderStyle: PageHeaderStyle = PageHeaderStyle.DOTS,
    /**
     * The SMART master switch. From 0.9.6 it travels as one more key of the "K" record's list, which 0.9.5 reads
     * key by key and so ignores; null when the file does not say, and a restore then leaves the switch as it is.
     */
    val smartEnabled: Boolean? = null,
    /** "Learn from my habits"; travels and restores as [smartEnabled] does. */
    val learnFromHabits: Boolean? = null,
    /** The smart crossfade switch; travels and restores as [smartEnabled] does. */
    val adaptiveCrossfade: Boolean? = null,
    /**
     * The folders marked as albums ([AlbumFolders]), from 0.9.7: one more key of the "K" record's list, as
     * [smartEnabled] is, which 0.9.5 and 0.9.6 ignore. Null when the file does not say, and a restore then leaves
     * the marks as they are; an empty set says none was marked.
     */
    val albumFolders: Set<String>? = null,
    /**
     * The output levels set by hand, per output, as the player gives them
     * ([io.github.nikitasud.latentjam.playback.EqualizerController.exportOutputLevels]): one more key of the "K"
     * record's list, as [albumFolders] is, which older versions ignore. Null when the file does not say or none
     * was set. A restore, merging or replacing, only ever lowers a level with them: a file made on another phone,
     * or before a DAC was turned down, must not make an output louder than it is set here.
     */
    val outputLevels: String? = null,
    /**
     * The equalizer curves saved under the listener's own names ([CustomEqualizerPresets]), from 0.9.8: one more key
     * of the "K" record's list, as [albumFolders] is, which older versions ignore. Null when the file does not say,
     * and a restore then leaves the device's presets as they are; an empty list says none was saved.
     */
    val customEqualizerPresets: List<CustomEqualizerPreset>? = null,
    /**
     * How the page of each playlist (by the backup's id of it) and Favorites are ordered: one more key of the "K"
     * record's list, as [albumFolders] is, which older versions ignore. Null when the file does not say or cannot
     * be read there, and a restore then leaves the device's orders as they are.
     */
    val playlistSortOrders: PlaylistSortOrders? = null,
)

/**
 * A portable identity hint, never an audio locator.
 *
 * The original id makes same-device restores exact. A reference captured without a single field (the
 * library was unavailable at export time) is that id alone, so it is matched only while the id space
 * is confirmed: every described reference in the same snapshot still fits the track that holds its
 * id. One described reference that lost its track, or found a different one under the same id, means
 * the ids were reassigned, and the bare ids of that snapshot stay unresolved. A snapshot with no
 * described reference at all carries no evidence against its ids, so those bare ids are matched.
 * Metadata permits a conservative unique match after MediaStore or imported-file ids change. Audio
 * paths, artwork paths, and model embeddings are deliberately absent from backups.
 */
internal data class LocalBackupTrackReference(
    val originalId: String,
    val title: String?,
    val artist: String?,
    val album: String?,
    val durationMs: Long?,
)

internal data class LocalBackupPlaylist(
    val id: String,
    val name: String,
    val createdAtMs: Long,
    val trackReferenceIds: List<String>,
    val includeInSmart: Boolean = false,
    val addedTrackReferenceIds: List<String> = trackReferenceIds,
)

internal data class LocalBackupListenEvent(
    val trackReferenceId: String,
    val startedAtMs: Long,
    val playedMs: Long,
    val trackDurationMs: Long?,
    val completed: Boolean,
    val skipped: Boolean,
    val shuffleMode: String?,
    /** Added in backup v3; null means the legacy playhead approximation must be used. */
    val listenedMs: Long? = null,
    /** Added in backup v5; null for listens recorded before origins were logged. */
    val origin: ListenOrigin? = null,
)

/** Versioned, platform-neutral state. It contains no music files and implies no cloud storage. */
internal data class LocalBackupSnapshot(
    val formatVersion: Int = LocalBackupCodec.FORMAT_VERSION,
    val createdAtMs: Long,
    val settings: LocalBackupSettings,
    val tracks: List<LocalBackupTrackReference>,
    val playlists: List<LocalBackupPlaylist>,
    /** Oldest first, matching [ListeningHistory.replace]. */
    val listeningHistory: List<LocalBackupListenEvent>,
    /** Newest first, matching [RecentSearches.replace]. */
    val recentSearches: List<String>,
    val hiddenTrackReferenceIds: Set<String>,
    val smartExcludedTrackReferenceIds: Set<String>,
    val smartExcludedArtists: Set<String>,
    /**
     * The hearts, newest first, matching [Favorites.all]. Added in backup v9: an older snapshot
     * says nothing about favourites, so restoring it leaves the current ones exactly as they are.
     */
    val favoriteTrackReferenceIds: List<String> = emptyList(),
    /**
     * The duplicate finder's "Not duplicates" verdicts, oldest first as the finder keeps them. Each
     * is a group of at least two references the listener said are different recordings, so the
     * finder never offers them as copies of one another again. Added in backup v9, like
     * [favoriteTrackReferenceIds].
     */
    val duplicateVerdicts: List<List<String>> = emptyList(),
    /**
     * Whether the file is known to hold everything its writer put into it: one just captured, or one whose record
     * counts it matches. False for a file without counts (every phone up to 0.9.9), which reads as a whole and
     * shorter backup when it was cut at the end of a line.
     */
    val complete: Boolean = true,
    /** The kind of the last record of a file that is not [complete]: the only kind a cut can have left shortened. */
    val lastRecord: String? = null,
) {
    /** Whether this snapshot speaks for favourites and duplicate decisions at all (v9 on). */
    val carriesFavoritesAndDuplicateDecisions: Boolean
        get() = formatVersion >= FIRST_VERSION_WITH_FAVORITES

    /** v11 on: the look (appearance and page-header style); older files leave it as it is. */
    val carriesAppearance: Boolean
        get() = formatVersion >= FIRST_VERSION_WITH_APPEARANCE
}

/** The format version that brought the favourites ("F") and duplicate decision ("N") records. */
private const val FIRST_VERSION_WITH_FAVORITES = 9

/** The format version that brought the look ("K") record and the custom track colour mode. */
private const val FIRST_VERSION_WITH_APPEARANCE = 11

/** The format version that brought a listen's pick surface and personal-term flag (two more "H" fields). */
private const val FIRST_VERSION_WITH_PICK_SURFACE = 12

internal enum class LocalBackupSection {
    PLAYLISTS,
    LISTENING_HISTORY,
    RECENT_SEARCHES,
    HIDDEN_TRACKS,
    SMART_EXCLUSIONS,
    FAVORITES,
    DUPLICATE_DECISIONS,
    SETTINGS,
}

/** The track references the records of [sections] name, each once. */
private fun LocalBackupSnapshot.referencesUsedBy(sections: Set<LocalBackupSection>): Set<String> {
    val used = HashSet<String>()
    for (section in sections) {
        when (section) {
            LocalBackupSection.PLAYLISTS -> playlists.forEach {
                used += it.trackReferenceIds
                used += it.addedTrackReferenceIds
            }
            LocalBackupSection.LISTENING_HISTORY -> listeningHistory.forEach { used += it.trackReferenceId }
            LocalBackupSection.HIDDEN_TRACKS -> used += hiddenTrackReferenceIds
            LocalBackupSection.SMART_EXCLUSIONS -> used += smartExcludedTrackReferenceIds
            LocalBackupSection.FAVORITES -> used += favoriteTrackReferenceIds
            LocalBackupSection.DUPLICATE_DECISIONS -> duplicateVerdicts.forEach { used += it }
            LocalBackupSection.RECENT_SEARCHES, LocalBackupSection.SETTINGS -> Unit
        }
    }
    return used
}

internal data class LocalBackupRestoreReport(
    val completedSections: Set<LocalBackupSection>,
    /** Of the references [completedSections] use, those that matched a track; [unresolvedTrackReferences] the rest. */
    val resolvedTrackReferences: Int,
    val unresolvedTrackReferences: Int,
    val playlistsApplied: Int,
    val listeningEventsApplied: Int,
    val recentSearchesApplied: Int,
    val hiddenTracksApplied: Int,
    val smartTrackExclusionsApplied: Int,
    val smartArtistExclusionsApplied: Int,
    /** Restored hearts that matched a track on this device; 0 for a file older than v9. */
    val favoritesApplied: Int = 0,
    /** Restored verdicts the store keeps, each with at least two matched tracks; 0 before v9. */
    val duplicateDecisionsApplied: Int = 0,
    /**
     * Restored verdicts with at least two matched tracks that the store could not keep: under this
     * device's ids the record outgrew the store's bound, or a merge found the store full.
     */
    val duplicateDecisionsNotKept: Int = 0,
    /**
     * The sections a replace left with this device's data beside the file's, as a merge does: the file does not
     * count its records ([LocalBackupSnapshot.complete]), and for all it shows it may have been cut short there.
     * The ones it has nothing at all for are not among [completedSections].
     */
    val sectionsMergedInstead: Set<LocalBackupSection> = emptySet(),
)

/** A restore stopped after [completedSections] had already been durably requested. */
internal class LocalBackupRestoreException(
    val completedSections: Set<LocalBackupSection>,
    cause: Throwable,
) : IllegalStateException("Local backup restore stopped after ${completedSections.size} sections", cause)

/** What the listener is told once a restore attempt ends. */
internal enum class LocalBackupRestoreMessage { RESTORED, RESTORED_UNMATCHED, PARTIAL, FAILED, NO_MUSIC, INVALID }

/**
 * How Settings closes a restore attempt. [reloadApp] says whether the app has to re-read what the
 * restore wrote. It does after a complete restore, and just as much after one that stopped part-way:
 * the sections applied before the failure are already in their stores, and favourites, playlists,
 * history and the rest would otherwise keep showing their old state until the next restart. Only an
 * attempt that wrote nothing leaves the app as it was.
 */
internal data class LocalBackupRestoreOutcome(
    val reloadApp: Boolean,
    val message: LocalBackupRestoreMessage,
    val unmatchedTrackReferences: Int = 0,
    /** Restored duplicate finder decisions this device could not keep; said beside [message]. */
    val duplicateDecisionsNotKept: Int = 0,
    /** Sections a replace merged instead ([LocalBackupRestoreReport.sectionsMergedInstead]); said beside [message]. */
    val sectionsMergedInstead: Set<LocalBackupSection> = emptySet(),
)

internal fun localBackupRestoreOutcome(result: Result<LocalBackupRestoreReport>): LocalBackupRestoreOutcome {
    val report = result.getOrElse { failure ->
        return when {
            failure is LocalBackupFormatException ->
                LocalBackupRestoreOutcome(reloadApp = false, message = LocalBackupRestoreMessage.INVALID)
            failure is LocalBackupRestoreException && failure.completedSections.isNotEmpty() ->
                LocalBackupRestoreOutcome(reloadApp = true, message = LocalBackupRestoreMessage.PARTIAL)
            (failure.cause as? LocalBackupLibraryUnavailableException)?.libraryEmpty == true ->
                LocalBackupRestoreOutcome(reloadApp = false, message = LocalBackupRestoreMessage.NO_MUSIC)
            else -> LocalBackupRestoreOutcome(reloadApp = false, message = LocalBackupRestoreMessage.FAILED)
        }
    }
    return LocalBackupRestoreOutcome(
        reloadApp = true,
        message = if (report.unresolvedTrackReferences == 0) {
            LocalBackupRestoreMessage.RESTORED
        } else {
            LocalBackupRestoreMessage.RESTORED_UNMATCHED
        },
        unmatchedTrackReferences = report.unresolvedTrackReferences,
        duplicateDecisionsNotKept = report.duplicateDecisionsNotKept,
        sectionsMergedInstead = report.sectionsMergedInstead,
    )
}

/**
 * The device library matched none of the snapshot track references while the snapshot carries some.
 * A scan without matches is not proof that the tracks are gone, so a replace restore that would drop
 * those references is refused. With no track in the library at all ([libraryEmpty]) a merge is refused as well.
 */
internal class LocalBackupLibraryUnavailableException(message: String, val libraryEmpty: Boolean = false) :
    IllegalStateException(message)

internal class LocalBackupFormatException(message: String) : IllegalArgumentException(message)

/** Gives a backup file piece by piece: fills the buffer from its start and says with how many characters, or -1 at the end. */
internal fun interface LocalBackupReader {
    fun read(buffer: CharArray): Int
}

/**
 * Reads a picked file as a backup without holding it whole; null when it is not one this version can read. [read] fills
 * the array from the offset with at most that many bytes and says with how many, or -1 at the end.
 */
internal fun readLocalBackup(read: (bytes: ByteArray, offset: Int, count: Int) -> Int): LocalBackupSnapshot? = try {
    LocalBackupCodec.decode(LocalBackupBytes(read))
} catch (_: LocalBackupFormatException) {
    null
}

/**
 * The characters of a file from its bytes, as [readImportedText] tells them. A backup is ASCII, or UTF-16 with its byte
 * order mark when an editor saved it again; a byte above ASCII is in no backup, and reads as a character that is not.
 */
private class LocalBackupBytes(
    private val readBytes: (bytes: ByteArray, offset: Int, count: Int) -> Int,
) : LocalBackupReader {
    private val bytes = ByteArray(8 * 1024)

    /** The bytes at the start of [bytes] that are not characters yet: the file's first, or half of a UTF-16 unit. */
    private var held = 0
    private var started = false

    /** Which byte of a UTF-16 unit is the high one; null for one byte a character. */
    private var highByte: Int? = null

    override fun read(buffer: CharArray): Int {
        while (true) {
            val count = readBytes(bytes, held, minOf(bytes.size, buffer.size) - held)
            if (count <= 0) return -1
            held += count
            if (held < 2 && !started) continue
            var start = 0
            if (!started) {
                started = true
                val first = bytes[0].toInt() and 0xff
                val second = bytes[1].toInt() and 0xff
                if (first == 0xff && second == 0xfe) highByte = 1
                if (first == 0xfe && second == 0xff) highByte = 0
                if (highByte != null) start = 2
            }
            val high = highByte
            val width = if (high == null) 1 else 2
            val chars = (held - start) / width
            for (index in 0 until chars) {
                val at = start + index * width
                buffer[index] = if (high == null) {
                    if (bytes[at] >= 0) bytes[at].toInt().toChar() else '\uFFFD'
                } else {
                    (((bytes[at + high].toInt() and 0xff) shl 8) or (bytes[at + 1 - high].toInt() and 0xff)).toChar()
                }
            }
            val used = start + chars * width
            if (used < held) bytes[0] = bytes[used]
            held -= used
            if (chars > 0) return chars
        }
    }
}

/**
 * Compact line codec designed for local document export.
 *
 * Every user string is UTF-8 hex, so tabs, newlines, Unicode, and control characters round-trip
 * without depending on a JSON library. The strict version/header, record limits, and reference
 * validation make an arbitrary document-picker input safe to reject before any app state changes.
 */
internal object LocalBackupCodec {
    /**
     * The version every export writes. A record arrives together with the version number that
     * carries it — "L" with v4, "V" with v6, "O" with v7, "G" with v8, the favourites ("F") and
     * the duplicate finder's verdicts ("N") with v9, the look ("K") with v11, a listen's pick surface and personal flag
     * (two more "H" fields) with v12 — so a build that knows only an older
     * version refuses such a file with "Unsupported backup version" instead of tripping over a
     * record it does not know ("Unknown backup record at line N").
     */
    const val FORMAT_VERSION: Int = 12
    private const val LEGACY_FORMAT_VERSION: Int = 1
    private const val HEADER = "LATENTJAM-LOCAL-BACKUP"

    /**
     * The longest file, in characters; all of them are ASCII, so also in bytes. A listen takes about 185 and two more
     * for each byte of its track id: 205 with a MediaStore id, 695 where the id is a path of 255 bytes, as imported
     * files have on iOS. 500,000 listens are then 102 or 348 million, 30,000 described songs at most some 40 million
     * more, and a playlist row, named in two orders, takes 44 or 1,024. The file is written and read piece by piece:
     * this bounds the time and the storage it can take, and [MAX_KEPT_TEXT_CHARS] and the counts bound the memory.
     */
    private const val MAX_TEXT_CHARS = 1024L * 1024 * 1024

    /**
     * The most text a snapshot holds, each distinct one counted once ([KeptTexts]): 200,000 songs with ids of 255
     * characters and 80 more of tags. In memory at most 128 MiB, no more than one String of the 64 Mi characters a
     * file could have up to 0.9.9; and such a file held at most half of this, so each of them still reads.
     */
    private const val MAX_KEPT_TEXT_CHARS = 64L * 1024 * 1024
    private const val MAX_TRACKS = 200_000
    private const val MAX_PLAYLISTS = 10_000

    /**
     * The rows of all playlists together, which nothing in the app limits: every song of a library of 30,000 in 66
     * playlists. Each row is two references to an id already kept, so at most 32 MB in memory.
     */
    private const val MAX_PLAYLIST_TRACKS = 2_000_000

    /**
     * Nothing stops the log from growing either. An import of listens fills it to 500,000 at most
     * ([ListenBrainzImporter.MAX_HISTORY_EVENTS]) and playback goes on from there: another 500,000 are 13 years of 100
     * songs a day.
     */
    const val MAX_HISTORY_EVENTS = 1_000_000
    private const val MAX_SEARCHES = 100
    private const val MAX_ARTIST_EXCLUSIONS = 100_000

    /** The finder keeps no more verdicts than this, so a file with more was not written by it. */
    private const val MAX_DUPLICATE_VERDICTS = DuplicateDismissals.MAX_VERDICTS
    private const val MAX_DUPLICATE_VERDICT_MEMBERS = 200_000
    private const val MAX_ENCODED_FIELD_CHARS = 2 * 1024 * 1024 + 1

    /**
     * The longest record: a playlist, which names each of its songs twice. 131,000 rows with the longest ids above, or
     * three million with MediaStore ones. A record is written and read field by field, so none is held whole.
     */
    private const val MAX_RECORD_CHARS = 128 * 1024 * 1024
    private const val READ_BUFFER_CHARS = 16 * 1024

    /**
     * The per-query bounds the recent-search store enforces when it writes its own file
     * (`RecentSearchFileCodec.MAX_QUERY_BYTES` applies to the character count and to the UTF-8 byte
     * count alike). A snapshot past either bound would decode cleanly here and then fail that write,
     * after the sections before it had already been applied.
     */
    private const val MAX_RECENT_SEARCH_QUERY_CHARS = 16 * 1024
    private const val MAX_RECENT_SEARCH_QUERY_BYTES = 16 * 1024

    /** The whole file as one text; an export writes it piece by piece instead ([write]). */
    fun encode(snapshot: LocalBackupSnapshot): String = buildString { write(snapshot, this) }

    /** Writes the file to [out] as its records are made. A failure leaves [out] with a part of it, for the caller to discard. */
    fun write(snapshot: LocalBackupSnapshot, out: Appendable) {
        validate(snapshot)
        with(RecordWriter(out)) {
            appendRecord(HEADER, snapshot.formatVersion.toString())
            appendRecord("C", snapshot.createdAtMs.toString())
            with(snapshot.settings) {
                appendRecord(
                    "S",
                    themeMode.name,
                    startPage.persistedValue,
                    trackColorMode.persistedValue,
                    smartQueueLength.toString(),
                    saveListeningHistory.toBit(),
                    rememberSearches.toBit(),
                    *if (snapshot.formatVersion >= 3) {
                        arrayOf(
                            includeNoveltyMixes.toBit(),
                            normalizeVolume.toBit(),
                            crossfadeSeconds.toString(),
                        )
                    } else {
                        emptyArray()
                    },
                )
                if (snapshot.formatVersion >= 8) appendRecord("G", encodeGroupSortOrders(groupSortOrders))
                if (snapshot.formatVersion >= 4) appendRecord("L", encodePageLayout(pageLayout))
                if (snapshot.formatVersion >= 6) appendRecord("V", artistVariety.toString())
                if (snapshot.formatVersion >= 6) {
                    // The list orders, introduced by v7. Written for a v6 snapshot as well: builds
                    // between the v6 and v7 bumps wrote this record into v6 files, decode() reads
                    // that shape, and validate() accepts it in v6 — so a writer that skipped it for
                    // v6 would drop a choice this codec accepts. Every export the app makes is v8.
                    appendRecord(
                        "O",
                        encodeSortChoice(songSort),
                        encodeSortChoice(albumSort),
                        encodeSortChoice(artistAlbumSort),
                    )
                }
                if (snapshot.formatVersion >= FIRST_VERSION_WITH_APPEARANCE) {
                    appendRecord(
                        "K",
                        (
                            encodeAppearance(appearance) +
                                encodeBackupSwitches(smartEnabled, learnFromHabits, adaptiveCrossfade) +
                                encodeAlbumFolders(albumFolders) +
                                encodeOutputLevels(outputLevels) +
                                encodeCustomEqualizerPresets(customEqualizerPresets) +
                                encodePlaylistOrders(playlistSortOrders) +
                                encodeRecordCounts(snapshot)
                            ).encodeField(),
                        pageHeaderStyle.persistedValue,
                    )
                }
            }
            snapshot.tracks.sortedBy(LocalBackupTrackReference::originalId).forEach { track ->
                appendRecord(
                    "T",
                    track.originalId.encodeField(),
                    track.title.encodeNullableField(),
                    track.artist.encodeNullableField(),
                    track.album.encodeNullableField(),
                    track.durationMs.encodeNullableLong(),
                )
            }
            snapshot.playlists.forEach { playlist ->
                val fixedFields = buildList {
                    add("P")
                    add(playlist.id.encodeField())
                    add(playlist.name.encodeField())
                    add(playlist.createdAtMs.toString())
                    if (snapshot.formatVersion >= 2) add(playlist.includeInSmart.toBit())
                    if (snapshot.formatVersion >= 10) add(playlist.trackReferenceIds.size.toString())
                }
                val added = if (snapshot.formatVersion >= 10) playlist.addedTrackReferenceIds else emptyList()
                appendRecord(
                    fixedFields.asSequence() +
                        (playlist.trackReferenceIds.asSequence() + added.asSequence()).map { it.encodeField() },
                )
            }
            snapshot.listeningHistory.forEach { event ->
                appendRecord(
                    buildList {
                        add("H")
                        add(event.trackReferenceId.encodeField())
                        add(event.startedAtMs.toString())
                        add(event.playedMs.toString())
                        add(event.trackDurationMs.encodeNullableLong())
                        add(event.completed.toBit())
                        add(event.skipped.toBit())
                        add(event.shuffleMode.encodeNullableField())
                        if (snapshot.formatVersion >= 3) add(event.listenedMs.encodeNullableLong())
                        if (snapshot.formatVersion >= 5) {
                            // A presence bit first: a legacy listen (no origin) must stay distinct
                            // from one observed with every origin field unknown.
                            val origin = event.origin
                            add((origin != null).toBit())
                            add(origin?.start?.name.encodeNullableField())
                            add(origin?.smartPlanPosition?.toLong().encodeNullableLong())
                            add(origin?.parentId.encodeNullableField())
                            if (snapshot.formatVersion >= FIRST_VERSION_WITH_PICK_SURFACE) {
                                add(origin?.pickSurface?.name.encodeNullableField())
                                add(origin?.personalChanged?.toBit().encodeNullableField())
                            }
                        }
                    }.asSequence(),
                )
            }
            snapshot.recentSearches.forEach { appendRecord("Q", it.encodeField()) }
            snapshot.hiddenTrackReferenceIds.sorted().forEach { appendRecord("D", it.encodeField()) }
            snapshot.smartExcludedTrackReferenceIds.sorted().forEach { appendRecord("X", it.encodeField()) }
            snapshot.smartExcludedArtists.sortedBy(String::lowercase).forEach {
                appendRecord("A", it.encodeField())
            }
            // Order is meaning for both: the hearts newest first, the verdicts oldest first.
            snapshot.favoriteTrackReferenceIds.forEach { appendRecord("F", it.encodeField()) }
            snapshot.duplicateVerdicts.forEach { verdict ->
                appendRecord(sequenceOf("N") + verdict.asSequence().map { it.encodeField() })
            }
        }
    }

    fun decode(encoded: String): LocalBackupSnapshot {
        var offset = 0
        return decode(
            LocalBackupReader { buffer ->
                val count = minOf(buffer.size, encoded.length - offset)
                for (index in 0 until count) buffer[index] = encoded[offset + index]
                offset += count
                if (count == 0) -1 else count
            },
        )
    }

    fun decode(source: LocalBackupReader): LocalBackupSnapshot {
        val record = RecordReader(source)
        if ((record.nextRecord() ?: formatError("Backup is empty")) != HEADER) formatError("Not a LatentJam local backup")
        val version = record.nextField().parseInt("format version")
        record.endRecord()
        if (version !in LEGACY_FORMAT_VERSION..FORMAT_VERSION) {
            formatError("Unsupported backup version: $version")
        }

        val texts = KeptTexts()
        var createdAtMs: Long? = null
        var settings: LocalBackupSettings? = null
        var pageLayout: PageLayout? = null
        var artistVariety: Int? = null
        var sortOrders: SortOrders? = null
        var groupSortOrders: GroupSortOrders? = null
        var look: Pair<Appearance, PageHeaderStyle>? = null
        var smartEnabled: Boolean? = null
        var learnFromHabits: Boolean? = null
        var adaptiveCrossfade: Boolean? = null
        var albumFolders: Set<String>? = null
        var outputLevels: String? = null
        var customEqualizerPresets: List<CustomEqualizerPreset>? = null
        var playlistSortOrders: PlaylistSortOrders? = null
        var recordCounts: String? = null
        var lastRecord: String? = null
        val tracks = mutableListOf<LocalBackupTrackReference>()
        val playlists = mutableListOf<LocalBackupPlaylist>()
        val history = mutableListOf<LocalBackupListenEvent>()
        val searches = mutableListOf<String>()
        val hidden = linkedSetOf<String>()
        val excludedTracks = linkedSetOf<String>()
        val excludedArtists = linkedSetOf<String>()
        val favorites = mutableListOf<String>()
        val verdicts = mutableListOf<List<String>>()
        var verdictMemberCount = 0
        var playlistTrackCount = 0
        var hiddenRecordCount = 0
        var excludedTrackRecordCount = 0
        var excludedArtistRecordCount = 0

        while (true) {
            val tag = record.nextRecord() ?: break
            lastRecord = tag
            when (tag) {
                "C" -> {
                    if (createdAtMs != null) formatError("Duplicate creation record")
                    createdAtMs = record.nextField().parseLong("creation time")
                }
                "S" -> {
                    if (settings != null) formatError("Duplicate settings record")
                    settings = LocalBackupSettings(
                        themeMode = enumValue<ThemeMode>(record.nextField(), "theme"),
                        startPage = record.nextField().let { persisted ->
                            startPageFromPersisted(persisted).also {
                                if (it.persistedValue != persisted) formatError("Unknown start page")
                            }
                        },
                        trackColorMode = record.nextField().let { persisted ->
                            trackColorModeFromPersisted(persisted).also {
                                if (it.persistedValue != persisted) formatError("Unknown track colour mode")
                            }
                        },
                        smartQueueLength = record.nextField().parseInt("SMART queue length"),
                        saveListeningHistory = record.nextField().parseBit("save listening history"),
                        rememberSearches = record.nextField().parseBit("remember searches"),
                        includeNoveltyMixes = if (version >= 3) {
                            record.nextField().parseBit("include novelty mixes")
                        } else {
                            false
                        },
                        normalizeVolume = if (version >= 3) {
                            record.nextField().parseBit("normalize volume")
                        } else {
                            false
                        },
                        crossfadeSeconds = if (version >= 3) {
                            record.nextField().parseInt("crossfade seconds")
                        } else {
                            0
                        },
                    )
                }
                "L" -> {
                    if (version < 4) formatError("Legacy backups cannot encode page layouts")
                    if (pageLayout != null) formatError("Duplicate page layout record")
                    pageLayout = decodePageLayout(record.nextField())
                        ?: formatError("Invalid page layout")
                }
                "V" -> {
                    if (version < 6) formatError("Older backups cannot encode artist variety")
                    if (artistVariety != null) formatError("Duplicate artist variety record")
                    artistVariety = record.nextField().parseInt("artist variety")
                }
                "G" -> {
                    if (version < 8) formatError("Older backups cannot encode group sort orders")
                    if (groupSortOrders != null) formatError("Duplicate group sort orders")
                    val encoded = record.nextField()
                    groupSortOrders = groupSortOrdersFromPersisted(encoded)
                    if (encodeGroupSortOrders(groupSortOrders) != encoded) formatError("Unknown group sort orders")
                }
                "O" -> {
                    // v6 as well as v7: the record arrived with the v7 bump, but a v6 file written
                    // by a build between the two bumps already carries it and keeps its orders.
                    if (version < 6) formatError("Older backups cannot encode sort orders")
                    if (sortOrders != null) formatError("Duplicate sort order record")
                    sortOrders = SortOrders(
                        song = record.nextField().decodeSortChoice(
                            "song sort",
                            ::songSortFromPersisted,
                        ),
                        album = record.nextField().decodeSortChoice(
                            "album sort",
                            ::albumSortFromPersisted,
                        ),
                        artistAlbum = record.nextField().decodeSortChoice(
                            "artist album sort",
                            ::artistAlbumSortFromPersisted,
                        ),
                    )
                }
                "K" -> {
                    if (version < FIRST_VERSION_WITH_APPEARANCE) formatError("Older backups cannot encode appearance")
                    if (look != null) formatError("Duplicate appearance record")
                    // The look is a tolerant record of its own: a key from a later build, or one a
                    // later build dropped, falls back field by field the way the app's own settings
                    // do. Demanding an exact round trip would make every new appearance option
                    // break the restore of every v11 backup made before it.
                    val encodedAppearance = record.nextField().decodeField("appearance")
                    if (!encodedAppearance.startsWith(APPEARANCE_PREFIX)) formatError("Unknown appearance")
                    val appearance = decodeAppearance(encodedAppearance)
                    smartEnabled = encodedAppearance.backupSwitch(SMART_SWITCH_KEY)
                    learnFromHabits = encodedAppearance.backupSwitch(HABITS_SWITCH_KEY)
                    adaptiveCrossfade = encodedAppearance.backupSwitch(ADAPTIVE_CROSSFADE_SWITCH_KEY)
                    albumFolders = encodedAppearance.backupValue(ALBUM_FOLDERS_KEY)?.let(AlbumFolders::decode)
                    outputLevels = encodedAppearance.backupValue(OUTPUT_LEVELS_KEY)?.takeIf(::isOutputLevels)
                    customEqualizerPresets = encodedAppearance.backupValue(EQUALIZER_PRESETS_KEY)?.let { value ->
                        // An empty value says none was saved; any other must be the presets' own characters.
                        when {
                            value.isEmpty() -> emptyList()
                            CustomEqualizerPresets.isEncoded(value) -> CustomEqualizerPresets.decode(value)
                            else -> null
                        }
                    }
                    playlistSortOrders = encodedAppearance.backupValue(PLAYLIST_ORDERS_KEY)
                        ?.let(PayloadHex::decode)
                        ?.let(::readPlaylistSortOrders)
                    recordCounts = encodedAppearance.backupValue(RECORD_COUNTS_KEY)
                    // Tolerant like the appearance: a header style from a later build falls back to
                    // the default instead of refusing the whole restore.
                    val style = pageHeaderStyleFromPersisted(record.nextField())
                    look = appearance to style
                }
                "T" -> {
                    if (tracks.size >= MAX_TRACKS) formatError("Too many track references")
                    tracks += LocalBackupTrackReference(
                        originalId = texts.trackId(record.nextField().decodeField("track id")),
                        title = record.nextField().decodeNullableField("track title")?.let(texts::other),
                        artist = record.nextField().decodeNullableField("track artist")?.let(texts::other),
                        album = record.nextField().decodeNullableField("track album")?.let(texts::other),
                        durationMs = record.nextField().decodeNullableLong("track duration"),
                    )
                }
                "P" -> {
                    if (playlists.size >= MAX_PLAYLISTS) formatError("Too many playlists")
                    val id = texts.other(record.nextField().decodeField("playlist id"))
                    val name = texts.other(record.nextField().decodeField("playlist name"))
                    val createdAtMs = record.nextField().parseLong("playlist creation time")
                    val includeInSmart = version >= 2 && record.nextField().parseBit("playlist SMART flag")
                    val manual: List<String>
                    val added: List<String>
                    if (version >= 10) {
                        val trackCount = record.nextField().parseInt("playlist size")
                        if (trackCount < 0) record.invalid()
                        if (trackCount > MAX_PLAYLIST_TRACKS - playlistTrackCount) formatError("Too many playlist entries")
                        manual = List(trackCount) { texts.trackId(record.nextField().decodeField("playlist track id")) }
                        added = List(trackCount) { texts.trackId(record.nextField().decodeField("playlist addition id")) }
                    } else {
                        manual = buildList {
                            while (record.hasNextField) {
                                if (size >= MAX_PLAYLIST_TRACKS - playlistTrackCount) formatError("Too many playlist entries")
                                add(texts.trackId(record.nextField().decodeField("playlist track id")))
                            }
                        }
                        added = manual
                    }
                    playlistTrackCount += manual.size
                    playlists += LocalBackupPlaylist(id, name, createdAtMs, manual, includeInSmart, added)
                }
                "H" -> {
                    if (history.size >= MAX_HISTORY_EVENTS) formatError("Too many history events")
                    history += LocalBackupListenEvent(
                        trackReferenceId = texts.trackId(record.nextField().decodeField("history track id")),
                        startedAtMs = record.nextField().parseLong("history start time"),
                        playedMs = record.nextField().parseLong("history played time"),
                        trackDurationMs = record.nextField().decodeNullableLong("history duration"),
                        completed = record.nextField().parseBit("history completed flag"),
                        skipped = record.nextField().parseBit("history skipped flag"),
                        shuffleMode = record.nextField().decodeNullableField("history shuffle mode")?.let(texts::other),
                        listenedMs = if (version >= 3) {
                            record.nextField().decodeNullableLong("history listened time")
                        } else {
                            null
                        },
                        origin = if (version >= 5) record.decodeListenOrigin(version, texts) else null,
                    )
                }
                "Q" -> {
                    if (searches.size >= MAX_SEARCHES) formatError("Too many recent searches")
                    searches += texts.other(record.nextField().decodeField("recent search"))
                }
                "D" -> {
                    if (hiddenRecordCount >= MAX_TRACKS) formatError("Too many hidden track records")
                    hiddenRecordCount++
                    hidden += texts.trackId(record.nextField().decodeField("hidden track id"))
                }
                "X" -> {
                    if (excludedTrackRecordCount >= MAX_TRACKS) {
                        formatError("Too many excluded track records")
                    }
                    excludedTrackRecordCount++
                    excludedTracks += texts.trackId(record.nextField().decodeField("excluded track id"))
                }
                "A" -> {
                    if (excludedArtistRecordCount >= MAX_ARTIST_EXCLUSIONS) {
                        formatError("Too many artist exclusion records")
                    }
                    excludedArtistRecordCount++
                    excludedArtists += texts.other(record.nextField().decodeField("excluded artist"))
                }
                "F" -> {
                    if (version < FIRST_VERSION_WITH_FAVORITES) {
                        formatError("Older backups cannot encode favourites")
                    }
                    if (favorites.size >= MAX_TRACKS) formatError("Too many favourites")
                    favorites += texts.trackId(record.nextField().decodeField("favourite track id"))
                }
                "N" -> {
                    if (version < FIRST_VERSION_WITH_FAVORITES) {
                        formatError("Older backups cannot encode duplicate decisions")
                    }
                    if (verdicts.size >= MAX_DUPLICATE_VERDICTS) formatError("Too many duplicate decisions")
                    val verdict = buildList {
                        while (record.hasNextField) {
                            if (size >= MAX_DUPLICATE_VERDICT_MEMBERS - verdictMemberCount) {
                                formatError("Too many duplicate decision entries")
                            }
                            add(texts.trackId(record.nextField().decodeField("duplicate decision track id")))
                        }
                    }
                    // A verdict keeps at least two recordings apart; one alone says nothing.
                    if (verdict.size < 2) record.invalid()
                    verdictMemberCount += verdict.size
                    verdicts += verdict
                }
                else -> formatError("Unknown backup record at line ${record.lineNumber}")
            }
            record.endRecord()
        }

        val created = createdAtMs ?: formatError("Missing creation record")
        val storedSettings = settings ?: formatError("Missing settings record")
        // Every writer of these versions writes the look before the lists: a file without it lost every line from
        // there on.
        if (version >= FIRST_VERSION_WITH_APPEARANCE && look == null) formatError("Backup is cut short: it has no look record")
        val complete = matchesRecordCounts(
            endsWithLineBreak = record.endsWithLineBreak,
            value = recordCounts,
            createdAtMs = created,
            read = listOf(
                tracks.size, playlists.size, history.size, searches.size, hiddenRecordCount,
                excludedTrackRecordCount, excludedArtistRecordCount, favorites.size, verdicts.size,
            ),
        )
        val snapshot = LocalBackupSnapshot(
            formatVersion = version,
            createdAtMs = created,
            settings = storedSettings
                .copy(
                    pageLayout = pageLayout ?: PageLayout(),
                    artistVariety = artistVariety ?: DEFAULT_ARTIST_VARIETY,
                    songSort = sortOrders?.song ?: DEFAULT_SONG_SORT,
                    albumSort = sortOrders?.album ?: DEFAULT_ALBUM_SORT,
                    artistAlbumSort = sortOrders?.artistAlbum ?: DEFAULT_ARTIST_ALBUM_SORT,
                    groupSortOrders = groupSortOrders ?: GroupSortOrders(),
                    appearance = look?.first ?: Appearance(),
                    pageHeaderStyle = look?.second ?: PageHeaderStyle.DOTS,
                    smartEnabled = smartEnabled,
                    learnFromHabits = learnFromHabits,
                    adaptiveCrossfade = adaptiveCrossfade,
                    albumFolders = albumFolders,
                    outputLevels = outputLevels,
                    customEqualizerPresets = customEqualizerPresets,
                    playlistSortOrders = playlistSortOrders,
                ),
            tracks = tracks,
            playlists = playlists,
            listeningHistory = history,
            recentSearches = searches,
            hiddenTrackReferenceIds = hidden,
            smartExcludedTrackReferenceIds = excludedTracks,
            smartExcludedArtists = excludedArtists,
            favoriteTrackReferenceIds = favorites,
            duplicateVerdicts = verdicts,
            complete = complete,
            lastRecord = lastRecord.takeUnless { complete },
        )
        validate(snapshot)
        return snapshot
    }

    fun validate(snapshot: LocalBackupSnapshot) {
        if (snapshot.formatVersion !in LEGACY_FORMAT_VERSION..FORMAT_VERSION) {
            formatError("Unsupported backup version")
        }
        if (snapshot.createdAtMs < 0) formatError("Invalid backup creation time")
        if (snapshot.settings.smartQueueLength !in SMART_QUEUE_LENGTH_OPTIONS) {
            formatError("Unsupported SMART queue length")
        }
        if (snapshot.settings.crossfadeSeconds !in 0..MAX_CROSSFADE_SECONDS) {
            formatError("Unsupported crossfade duration")
        }
        if (snapshot.settings.artistVariety !in ARTIST_VARIETY_PENALTIES.indices) {
            formatError("Unsupported artist variety")
        }
        if (snapshot.formatVersion < 6 && snapshot.settings.artistVariety != DEFAULT_ARTIST_VARIETY) {
            formatError("Older backups cannot encode artist variety")
        }
        // An artist's page only offers these fields; anything else would be dropped by the setter.
        if (snapshot.formatVersion < 8 && snapshot.settings.groupSortOrders != GroupSortOrders()) {
            formatError("Older backups cannot encode group sort orders")
        }
        if (snapshot.settings.artistAlbumSort.sort !in ARTIST_ALBUM_SORTS) {
            formatError("Unsupported artist album sort")
        }
        // v6, not v7, is the floor although the record arrived with v7: decode() accepts a v6 file
        // that already carries it, so validate() must accept what decode() produces, and the encoder
        // writes the record for v6 too rather than dropping a choice validate() has allowed.
        if (snapshot.formatVersion < 6 &&
            (snapshot.settings.songSort != DEFAULT_SONG_SORT ||
                snapshot.settings.albumSort != DEFAULT_ALBUM_SORT ||
                snapshot.settings.artistAlbumSort != DEFAULT_ARTIST_ALBUM_SORT)
        ) {
            formatError("Older backups cannot encode sort orders")
        }
        // An older build refuses "custom" as an unknown colour mode, so only v11 may carry it.
        if (snapshot.formatVersion < FIRST_VERSION_WITH_APPEARANCE &&
            (snapshot.settings.trackColorMode == TrackColorMode.CUSTOM ||
                snapshot.settings.appearance != Appearance() ||
                snapshot.settings.pageHeaderStyle != PageHeaderStyle.DOTS)
        ) {
            formatError("Older backups cannot encode appearance")
        }
        // Only what the app's own reader gives back unchanged (palette accents, offered columns).
        if (decodeAppearance(encodeAppearance(snapshot.settings.appearance)) != snapshot.settings.appearance) {
            formatError("Unsupported appearance")
        }
        if (snapshot.settings.pageLayout != snapshot.settings.pageLayout.normalized()) {
            formatError("Invalid page layout")
        }
        if (snapshot.formatVersion < 4 && snapshot.settings.pageLayout != PageLayout()) {
            formatError("Legacy backups cannot encode page layouts")
        }
        if (
            snapshot.formatVersion < 3 &&
            (snapshot.settings.includeNoveltyMixes || snapshot.settings.normalizeVolume ||
                snapshot.settings.crossfadeSeconds != 0)
        ) {
            formatError("Legacy backups cannot encode playback processing settings")
        }
        if (snapshot.tracks.size > MAX_TRACKS) formatError("Too many track references")
        if (snapshot.playlists.size > MAX_PLAYLISTS) formatError("Too many playlists")
        if (
            snapshot.formatVersion == LEGACY_FORMAT_VERSION &&
            snapshot.playlists.any(LocalBackupPlaylist::includeInSmart)
        ) {
            formatError("Legacy backups cannot encode playlist SMART flags")
        }
        if (snapshot.playlists.sumOf { it.trackReferenceIds.size.toLong() } > MAX_PLAYLIST_TRACKS) {
            formatError("Too many playlist entries")
        }
        if (snapshot.listeningHistory.size > MAX_HISTORY_EVENTS) formatError("Too many history events")
        if (snapshot.recentSearches.size > MAX_SEARCHES) formatError("Too many recent searches")
        if (snapshot.smartExcludedArtists.size > MAX_ARTIST_EXCLUSIONS) {
            formatError("Too many artist exclusions")
        }

        val trackIds = snapshot.tracks.map(LocalBackupTrackReference::originalId)
        if (trackIds.any(String::isBlank) || trackIds.toSet().size != trackIds.size) {
            formatError("Track reference ids must be non-blank and unique")
        }
        snapshot.tracks.forEach { track ->
            if (track.durationMs != null && track.durationMs < 0) formatError("Invalid track duration")
        }
        val knownTracks = trackIds.toSet()
        val playlistIds = snapshot.playlists.map(LocalBackupPlaylist::id)
        if (playlistIds.any(String::isBlank) || playlistIds.toSet().size != playlistIds.size) {
            formatError("Playlist ids must be non-blank and unique")
        }
        snapshot.playlists.forEach { playlist ->
            if (playlist.createdAtMs < 0 || playlist.trackReferenceIds.any { it !in knownTracks }) {
                formatError("Invalid playlist record")
            }
            if (playlist.addedTrackReferenceIds.size != playlist.trackReferenceIds.size ||
                playlist.addedTrackReferenceIds.groupingBy { it }.eachCount() != playlist.trackReferenceIds.groupingBy { it }.eachCount()
            ) formatError("Playlist orders must contain the same occurrences")
            if (snapshot.formatVersion < 10 && playlist.addedTrackReferenceIds != playlist.trackReferenceIds) {
                formatError("Older backups cannot encode independent playlist orders")
            }
        }
        snapshot.listeningHistory.forEach { event ->
            if (event.trackReferenceId !in knownTracks || event.startedAtMs < 0 || event.playedMs < 0 ||
                (event.trackDurationMs != null && event.trackDurationMs < 0) ||
                (event.listenedMs != null && event.listenedMs < 0) ||
                // The same bounds the listening log enforces, so a restored event always reloads.
                (event.origin?.smartPlanPosition?.let { it < 1 } == true) ||
                event.origin?.parentId?.isEmpty() == true
            ) {
                formatError("Invalid listening event")
            }
        }
        if (snapshot.formatVersion < 5 && snapshot.listeningHistory.any { it.origin != null }) {
            formatError("Legacy backups cannot encode listening origins")
        }
        if (snapshot.formatVersion < FIRST_VERSION_WITH_PICK_SURFACE &&
            snapshot.listeningHistory.any { it.origin?.pickSurface != null || it.origin?.personalChanged != null }
        ) {
            formatError("Older backups cannot encode pick surfaces")
        }
        snapshot.recentSearches.forEach { search ->
            // The store refuses a query past these bounds, so a foreign document must be refused
            // here, before any section is applied, rather than mid-restore.
            if (search.isBlank() ||
                search.length > MAX_RECENT_SEARCH_QUERY_CHARS ||
                search.encodeToByteArray().size > MAX_RECENT_SEARCH_QUERY_BYTES
            ) {
                formatError("Invalid recent search")
            }
        }
        if (snapshot.hiddenTrackReferenceIds.any { it !in knownTracks } ||
            snapshot.smartExcludedTrackReferenceIds.any { it !in knownTracks }
        ) {
            formatError("Unknown track reference")
        }
        if (snapshot.smartExcludedArtists.any(String::isBlank)) formatError("Excluded artists cannot be blank")
        validateFavoritesAndDuplicateDecisions(snapshot, knownTracks)
        validateKeptTexts(snapshot)
    }

    /** An export is held to the bound an import has, so that every file written can be read. */
    private fun validateKeptTexts(snapshot: LocalBackupSnapshot) {
        val texts = KeptTexts()
        snapshot.tracks.forEach { track ->
            texts.trackId(track.originalId)
            track.title?.let(texts::other)
            track.artist?.let(texts::other)
            track.album?.let(texts::other)
        }
        snapshot.playlists.forEach { playlist ->
            texts.other(playlist.id)
            texts.other(playlist.name)
        }
        snapshot.listeningHistory.forEach { event ->
            event.shuffleMode?.let(texts::other)
            event.origin?.parentId?.let(texts::other)
        }
        snapshot.recentSearches.forEach(texts::other)
        snapshot.smartExcludedArtists.forEach(texts::other)
    }

    /**
     * The texts of a snapshot, each distinct one kept once: a file names a song again in every listen and playlist row,
     * and one String for each did not fit a phone's memory. Refuses more than [MAX_KEPT_TEXT_CHARS] of them, and more
     * track ids than a file may describe tracks, for every id named has to be described.
     */
    private class KeptTexts {
        private val trackIds = HashMap<String, String>()
        private val others = HashMap<String, String>()
        private var chars = 0L

        fun trackId(text: String): String = trackIds[text] ?: run {
            if (trackIds.size >= MAX_TRACKS) formatError("Too many track references")
            keep(text, trackIds)
        }

        fun other(text: String): String = others[text] ?: keep(text, others)

        private fun keep(text: String, texts: HashMap<String, String>): String {
            chars += text.length
            if (chars > MAX_KEPT_TEXT_CHARS) formatError("Backup exceeds the supported size")
            texts[text] = text
            return text
        }
    }

    private fun validateFavoritesAndDuplicateDecisions(snapshot: LocalBackupSnapshot, knownTracks: Set<String>) {
        val favorites = snapshot.favoriteTrackReferenceIds
        val verdicts = snapshot.duplicateVerdicts
        if (!snapshot.carriesFavoritesAndDuplicateDecisions && (favorites.isNotEmpty() || verdicts.isNotEmpty())) {
            formatError("Older backups cannot encode favourites or duplicate decisions")
        }
        if (favorites.size > MAX_TRACKS) formatError("Too many favourites")
        // The store keeps each heart once; a repeat would mean the order no longer says which is newer.
        if (favorites.any { it !in knownTracks } || favorites.toSet().size != favorites.size) {
            formatError("Invalid favourite record")
        }
        if (verdicts.size > MAX_DUPLICATE_VERDICTS) formatError("Too many duplicate decisions")
        if (verdicts.sumOf { it.size.toLong() } > MAX_DUPLICATE_VERDICT_MEMBERS) {
            formatError("Too many duplicate decision entries")
        }
        verdicts.forEach { verdict ->
            if (verdict.size < 2 || verdict.toSet().size != verdict.size || verdict.any { it !in knownTracks }) {
                formatError("Invalid duplicate decision record")
            }
        }
    }

    /**
     * The three list orders of one "O" record, introduced by v7. A file without that record — every
     * v6 file written before it existed — restores the defaults; an interim v6 file that carries it
     * keeps its orders.
     */
    private data class SortOrders(
        val song: SortChoice<SongSort>,
        val album: SortChoice<AlbumSort>,
        val artistAlbum: SortChoice<AlbumSort>,
    )

    /**
     * Reads one `field:direction` sort order, the form [encodeSortChoice] writes. The app decoder
     * repairs an unknown field or a missing direction instead of failing, so anything it had to
     * repair is not a value this format wrote and the record is rejected.
     */
    private fun <S : Enum<S>> String.decodeSortChoice(
        label: String,
        fromPersisted: (String?) -> SortChoice<S>,
    ): SortChoice<S> = fromPersisted(this).also {
        if (encodeSortChoice(it) != this) formatError("Unknown $label")
    }

    /** Hands each field to [out] as it is made, so no more than one is held. */
    private class RecordWriter(private val out: Appendable) {
        private var fileLength = 0L

        fun appendRecord(vararg fields: String) = appendRecord(fields.asSequence())

        fun appendRecord(fields: Sequence<String>) {
            var recordLength = 0L
            fields.forEachIndexed { index, field ->
                if (field.length > MAX_ENCODED_FIELD_CHARS) formatError("Backup field exceeds the supported size")
                recordLength += field.length + if (index > 0) 1 else 0
                if (recordLength > MAX_RECORD_CHARS) formatError("Backup record exceeds the supported size")
                if (index > 0) out.append('\t')
                out.append(field)
            }
            out.append('\n')
            fileLength += recordLength + 1
            if (fileLength > MAX_TEXT_CHARS) formatError("Backup exceeds the supported size")
        }
    }

    private inline fun <reified T : Enum<T>> enumValue(value: String, label: String): T =
        enumValues<T>().firstOrNull { it.name == value } ?: formatError("Unknown $label")

    private fun Boolean.toBit(): String = if (this) "1" else "0"

    private fun String.parseBit(label: String): Boolean = when (this) {
        "1" -> true
        "0" -> false
        else -> formatError("Invalid $label")
    }

    private fun String.parseLong(label: String): Long = toLongOrNull() ?: formatError("Invalid $label")
    private fun String.parseInt(label: String): Int = toIntOrNull() ?: formatError("Invalid $label")
    private fun Long?.encodeNullableLong(): String = this?.toString() ?: "n"
    private fun String.decodeNullableLong(label: String): Long? = if (this == "n") null else parseLong(label)

    private fun String?.encodeNullableField(): String = this?.encodeField() ?: "n"

    private fun String.encodeField(): String {
        if (length > MAX_ENCODED_FIELD_CHARS / 2) formatError("Backup field exceeds the supported size")
        val bytes = encodeToByteArray()
        if (bytes.size > (MAX_ENCODED_FIELD_CHARS - 1) / 2) {
            formatError("Backup field exceeds the supported size")
        }
        return buildString(1 + bytes.size * 2) {
            append('s')
            bytes.forEach { byte ->
                append(HEX[(byte.toInt() ushr 4) and 0x0f])
                append(HEX[byte.toInt() and 0x0f])
            }
        }
    }

    private fun String.decodeNullableField(label: String): String? =
        if (this == "n") null else decodeField(label)

    /** The origin fields of a history record (four from v5, six from v12); see [encode]. */
    private fun RecordReader.decodeListenOrigin(version: Int, texts: KeptTexts): ListenOrigin? {
        val present = nextField().parseBit("history origin flag")
        val start = nextField().decodeNullableField("history start")
        val planPosition = nextField().decodeNullableLong("history plan position")
        val parentId = nextField().decodeNullableField("history parent")?.let(texts::other)
        val surface = if (version >= FIRST_VERSION_WITH_PICK_SURFACE) nextField().decodeNullableField("history pick surface") else null
        val personalChanged = if (version >= FIRST_VERSION_WITH_PICK_SURFACE) {
            nextField().decodeNullableField("history personal flag")?.parseBit("history personal flag")
        } else {
            null
        }
        if (!present) {
            if (start != null || planPosition != null || parentId != null || surface != null || personalChanged != null) invalid()
            return null
        }
        return ListenOrigin(
            // A start named by a newer build is unknown here, as in the listening log itself.
            start = start?.let { name -> ListenStart.entries.firstOrNull { it.name == name } },
            smartPlanPosition = planPosition?.let {
                if (it !in 1..Int.MAX_VALUE) invalid()
                it.toInt()
            },
            parentId = parentId,
            // Like the start: a surface named by a newer build is unknown here.
            pickSurface = surface?.let { name -> PickSurface.entries.firstOrNull { it.name == name } },
            personalChanged = personalChanged,
        )
    }

    private fun String.decodeField(label: String): String {
        if (!startsWith('s')) formatError("Invalid $label")
        if (length > MAX_ENCODED_FIELD_CHARS) formatError("$label exceeds the supported size")
        val hex = drop(1)
        if (hex.length % 2 != 0) formatError("Invalid $label")
        return try {
            ByteArray(hex.length / 2) { index ->
                val high = hex[index * 2].digitToIntOrNull(16) ?: formatError("Invalid $label")
                val low = hex[index * 2 + 1].digitToIntOrNull(16) ?: formatError("Invalid $label")
                ((high shl 4) or low).toByte()
            }.decodeToString(throwOnInvalidSequence = true)
        } catch (failure: LocalBackupFormatException) {
            throw failure
        } catch (_: Throwable) {
            formatError("Invalid UTF-8 in $label")
        }
    }

    /** Reads the records of a file field by field: neither the file nor a line of it is held whole. */
    private class RecordReader(private val source: LocalBackupReader) {
        private val buffer = CharArray(READ_BUFFER_CHARS)
        private var position = 0
        private var limit = 0
        private var fileLength = 0L
        private var recordLength = 0
        private val field = StringBuilder()
        var lineNumber = 0
            private set

        /** Whether the current record has a field that was not read yet. */
        var hasNextField = false
            private set

        /** Whether a line break ended the record read last. */
        var endsWithLineBreak = false
            private set

        /** Goes to the next record and returns its first field, its tag; null at the end of the file. */
        fun nextRecord(): String? {
            if (position == limit && !fill()) return null
            lineNumber++
            recordLength = 0
            hasNextField = true
            endsWithLineBreak = false
            val tag = nextField()
            if (tag.isEmpty() && !hasNextField) formatError("Blank record at line $lineNumber")
            return tag
        }

        fun nextField(): String {
            if (!hasNextField) invalid()
            field.clear()
            var ended = false
            while (!ended) {
                if (position == limit && !fill()) {
                    hasNextField = false
                    break
                }
                var end = position
                while (end < limit && buffer[end] != '\t' && buffer[end] != '\n') end++
                recordLength += end - position
                if (recordLength > MAX_RECORD_CHARS) {
                    formatError("Backup record exceeds the supported size at line $lineNumber")
                }
                // One more than a field may have: the line may end in CR LF.
                if (field.length + (end - position) > MAX_ENCODED_FIELD_CHARS + 1) fieldTooLong()
                field.appendRange(buffer, position, end)
                position = end
                if (end < limit) {
                    ended = true
                    position++
                    recordLength++
                    if (buffer[end] == '\n') {
                        hasNextField = false
                        endsWithLineBreak = true
                    }
                }
            }
            if (!hasNextField && field.endsWith('\r')) field.setLength(field.length - 1)
            if (field.length > MAX_ENCODED_FIELD_CHARS) fieldTooLong()
            return field.toString()
        }

        /** Refuses a record with more fields than were read of it. */
        fun endRecord() {
            if (hasNextField) invalid()
        }

        fun invalid(): Nothing = formatError("Invalid record at line $lineNumber")

        private fun fieldTooLong(): Nothing = formatError("Backup field exceeds the supported size at line $lineNumber")

        private fun fill(): Boolean {
            position = 0
            limit = source.read(buffer).coerceAtLeast(0)
            fileLength += limit
            if (fileLength > MAX_TEXT_CHARS) formatError("Backup exceeds the supported size")
            return limit > 0
        }
    }

    private const val HEX = "0123456789abcdef"
    private const val SMART_SWITCH_KEY = "smart"
    private const val HABITS_SWITCH_KEY = "habits"
    private const val ADAPTIVE_CROSSFADE_SWITCH_KEY = "adaptive_crossfade"

    /** The switches a snapshot knows, as more `;key=value` pairs after the look's own ([encodeAppearance]). */
    private fun encodeBackupSwitches(
        smartEnabled: Boolean?,
        learnFromHabits: Boolean?,
        adaptiveCrossfade: Boolean?,
    ): String = buildString {
        smartEnabled?.let { append(';').append(SMART_SWITCH_KEY).append('=').append(it) }
        learnFromHabits?.let { append(';').append(HABITS_SWITCH_KEY).append('=').append(it) }
        adaptiveCrossfade?.let { append(';').append(ADAPTIVE_CROSSFADE_SWITCH_KEY).append('=').append(it) }
    }

    /** The value of the switch [key] in a "K" record's key list; null when it is absent or not a boolean. */
    private fun String.backupSwitch(key: String): Boolean? = split(';').firstNotNullOfOrNull { pair ->
        pair.takeIf { it.startsWith("$key=") }?.substring(key.length + 1)?.toBooleanStrictOrNull()
    }

    private const val ALBUM_FOLDERS_KEY = "album_folders"

    /**
     * The folders marked as albums as one more `;key=value` pair of the "K" record's list. The value is hex digits
     * and commas ([AlbumFolders.encode]), so no folder's name can end the pair or the list; it is bounded, so no
     * number of marks can push the field past its size and fail the backup.
     */
    private fun encodeAlbumFolders(folders: Set<String>?): String =
        if (folders == null) "" else ";$ALBUM_FOLDERS_KEY=" + AlbumFolders.encode(folders)

    private const val OUTPUT_LEVELS_KEY = "output_levels"
    private const val EQUALIZER_PRESETS_KEY = "eq_presets"

    /**
     * The saved equalizer presets as one more `;key=value` pair of the "K" record's list. Their text is hex digits,
     * digits, colons, commas, dots and minus signs ([CustomEqualizerPresets.encode]), so no name can end the pair or
     * the list, and it is bounded by the preset count, so it cannot push the field past its size.
     */
    private fun encodeCustomEqualizerPresets(presets: List<CustomEqualizerPreset>?): String =
        if (presets == null) "" else ";$EQUALIZER_PRESETS_KEY=" + CustomEqualizerPresets.encode(presets)
    private const val OUTPUT_LEVELS_CHARS = "0123456789abcdef:,-"
    private const val MAX_OUTPUT_LEVELS_CHARS = 64 * 1024

    /**
     * The hand-set output levels as one more `;key=value` pair of the "K" record's list. The player's line is hex
     * digits, colons, commas and minus signs; anything else, or a line beyond any real table's length, is left out
     * instead of being trusted not to end the pair, the list or the field.
     */
    private fun encodeOutputLevels(levels: String?): String =
        if (levels != null && isOutputLevels(levels)) ";$OUTPUT_LEVELS_KEY=$levels" else ""

    private fun isOutputLevels(text: String): Boolean =
        text.isNotEmpty() && text.length <= MAX_OUTPUT_LEVELS_CHARS && text.all { it in OUTPUT_LEVELS_CHARS }

    private const val PLAYLIST_ORDERS_KEY = "playlist_orders"

    /** As the desktop bounds it: some 2,000 playlists with an order of their own; twice in hex, that is half of what the field may hold. */
    private const val MAX_PLAYLIST_ORDERS_BYTES = 128 * 1024

    /**
     * The orders of the playlist pages as one more `;key=value` pair of the "K" record's list: the hex of the line
     * the app stores ([encodePlaylistSortOrders]), whose own signs would end the pair.
     */
    private fun encodePlaylistOrders(orders: PlaylistSortOrders?): String =
        if (orders == null) "" else {
            ";$PLAYLIST_ORDERS_KEY=" + PayloadHex.encode(encodePlaylistSortOrders(orders, MAX_PLAYLIST_ORDERS_BYTES))
        }

    private const val RECORD_COUNTS_KEY = "record_counts"

    /** The records [RECORD_COUNTS_KEY] counts, in the order it lists them. */
    private val COUNTED_RECORDS = listOf("T", "P", "H", "Q", "D", "X", "A", "F", "N")

    /**
     * How many records of each kind follow the "K" record, as one more `;key=value` pair of its list:
     * `<creation time>:T<n>,P<n>,H<n>,Q<n>,D<n>,X<n>,A<n>,F<n>,N<n>`. Every record a cut at the end of a line can
     * take away follows the "K" record, so the counts are the file's end marker too. The desktop writes and checks
     * the same pair, and refuses a file it does not match; older phones skip it.
     */
    private fun encodeRecordCounts(snapshot: LocalBackupSnapshot): String {
        val written = with(snapshot) {
            listOf(
                tracks.size, playlists.size, listeningHistory.size, recentSearches.size, hiddenTrackReferenceIds.size,
                smartExcludedTrackReferenceIds.size, smartExcludedArtists.size, favoriteTrackReferenceIds.size,
                duplicateVerdicts.size,
            )
        }
        val counts = COUNTED_RECORDS.zip(written).joinToString(",") { (tag, count) -> "$tag$count" }
        return ";$RECORD_COUNTS_KEY=${snapshot.createdAtMs}:$counts"
    }

    /**
     * Whether a file is whole by its own record counts ([value], as [encodeRecordCounts] writes them)
     * against the records [read] of each kind. False when it gives none, or another file's: an older desktop
     * carried a pair it did not know into its next backup, which has a creation time of its own. A file that its
     * own counts show cut short, or a value no version wrote, is refused.
     */
    private fun matchesRecordCounts(endsWithLineBreak: Boolean, value: String?, createdAtMs: Long, read: List<Int>): Boolean {
        if (value == null) return false
        fun String.count(): Long? = takeIf { it.isNotEmpty() && it.all { char -> char in '0'..'9' } }?.toLongOrNull()
        val made = value.substringBefore(':').count()
        val counts = value.substringAfter(':', "").split(',').mapIndexed { index, pair ->
            COUNTED_RECORDS.getOrNull(index)?.takeIf(pair::startsWith)?.let { pair.substring(it.length).count() }
        }
        if (made == null || counts.size != COUNTED_RECORDS.size || null in counts) formatError("Invalid record counts")
        if (made != createdAtMs) return false
        // The writer ends every record with a line break: without it the last line lost its end.
        if (!endsWithLineBreak) formatError("Backup is cut short: its last record is not whole")
        COUNTED_RECORDS.forEachIndexed { index, tag ->
            if (counts[index] != read[index].toLong()) {
                formatError("Backup is cut short: it says it holds ${counts[index]} \"$tag\" records and holds ${read[index]}")
            }
        }
        return true
    }

    /** The text after [key] in a "K" record's key list; null when the key is absent. */
    private fun String.backupValue(key: String): String? = split(';').firstNotNullOfOrNull { pair ->
        pair.takeIf { it.startsWith("$key=") }?.substring(key.length + 1)
    }
}

/**
 * Captures and restores user-owned local state. It does not read or write a cloud account and does
 * not include audio, artwork, embeddings, or the SMART model index.
 */
internal class LocalBackupService(
    private val settings: AppSettings,
    private val playlists: Playlists,
    private val history: ListeningHistory,
    private val recentSearches: RecentSearches,
    private val library: MusicLibrary,
    private val smartExclusions: SmartExclusions,
    private val favorites: Favorites,
    /**
     * Applies a restored SMART master switch. The app passes the call that also stops or resumes the analysis and
     * tells the player ([AppGraph.setSmartEnabled]); the default only stores it.
     */
    private val applySmartEnabled: suspend (Boolean) -> Unit = { settings.setSmartEnabled(it) },
    /** The output levels set by hand, as the player keeps them; the default knows none. */
    private val captureOutputLevels: () -> String? = { null },
    /** Folds restored output levels into the player's own, which only ever lowers one; the default drops them. */
    private val restoreOutputLevels: suspend (String) -> Unit = {},
) {
    /**
     * What a backup made now holds. Folding the library and the listening log into it is CPU work, and so is applying
     * one ([restore]): a caller on the main thread moves both to the default dispatcher. Every store read inside moves
     * to the store's own IO dispatcher. Not while a restore or a duplicate merge is at work, which may outlive its
     * page: the stores are read one after another, and the backup would hold some from before it and some from after.
     */
    suspend fun capture(): LocalBackupSnapshot = ListenMoves.gate.withLock { captureLocked() }

    private suspend fun captureLocked(): LocalBackupSnapshot {
        val storedPlaylists = playlists.all()
        val recentEvents = history.recentEvents(LocalBackupCodec.MAX_HISTORY_EVENTS + 1)
        require(recentEvents.size <= LocalBackupCodec.MAX_HISTORY_EVENTS) { "Listening history is too large to export" }
        val chronologicalEvents = recentEvents.asReversed()
        val searches = recentSearches.recent(Int.MAX_VALUE)
        val hiddenIds = library.hiddenTrackIds()
        val exclusions = smartExclusions.load()
        val hearts = favorites.all()
        val verdicts = DuplicateDismissals.verdicts(settings.readDuplicateDismissalsPayload())
        // With the songs an import stands in for: a playlist that names one has to describe it, or another phone
        // could not find it.
        val descriptors = (library.allKnownTracks() + library.shadowedTracks()).associateByIdValue()
        val merges = DuplicateMerges.read(settings)
        val referencedIds = linkedSetOf<String>().apply {
            storedPlaylists.forEach { addAll(it.trackIds) }
            chronologicalEvents.forEach { add(it.trackId.value) }
            hiddenIds.forEach { add(it.value) }
            exclusions.trackIds.forEach { add(it.value) }
            hearts.forEach { add(it.value) }
            verdicts.forEach { verdict -> verdict.forEach { add(it.value) } }
            // Beside a merged copy the track it went into, though no list names it: a restore that finds only one of
            // the two files has to know that the copy alone was hidden (see [namedTracks]).
            hiddenIds.forEach { id -> merges.survivorOf(id).value.takeIf(descriptors::containsKey)?.let(::add) }
        }
        val references = referencedIds.map { id ->
            descriptors[id]?.toBackupReference() ?: LocalBackupTrackReference(
                originalId = id,
                title = null,
                artist = null,
                album = null,
                durationMs = null,
            )
        }
        return LocalBackupSnapshot(
            createdAtMs = epochMillis(),
            settings = LocalBackupSettings(
                themeMode = settings.themeMode.value,
                startPage = settings.startPage.value,
                trackColorMode = settings.trackColorMode.value,
                smartQueueLength = settings.smartQueueLength.value,
                saveListeningHistory = settings.saveListeningHistory.value,
                rememberSearches = settings.rememberSearches.value,
                includeNoveltyMixes = settings.includeNoveltyMixes.value,
                normalizeVolume = settings.normalizeVolume.value,
                crossfadeSeconds = settings.crossfadeSeconds.value,
                pageLayout = settings.pageLayout.value,
                artistVariety = settings.artistVariety.value,
                songSort = settings.songSort.value.inBackupForm(),
                albumSort = settings.albumSort.value,
                artistAlbumSort = settings.artistAlbumSort.value,
                groupSortOrders = settings.groupSortOrders.value,
                appearance = settings.appearance.value,
                pageHeaderStyle = settings.pageHeaderStyle.value,
                smartEnabled = settings.smartEnabled.value,
                learnFromHabits = settings.learnFromHabits.value,
                adaptiveCrossfade = settings.adaptiveCrossfade.value,
                albumFolders = settings.albumFolders.value,
                outputLevels = captureOutputLevels(),
                customEqualizerPresets = settings.customEqualizerPresets.value,
                playlistSortOrders = settings.playlistSortOrders.value,
            ),
            tracks = references,
            playlists = storedPlaylists.map { playlist ->
                LocalBackupPlaylist(
                    id = playlist.id,
                    name = playlist.name,
                    createdAtMs = playlist.createdAtMs,
                    trackReferenceIds = playlist.trackIds,
                    includeInSmart = playlist.includeInSmart,
                    addedTrackReferenceIds = playlist.addedTrackIds,
                )
            },
            listeningHistory = chronologicalEvents.map { it.toBackupEvent() },
            recentSearches = searches,
            hiddenTrackReferenceIds = hiddenIds.mapTo(linkedSetOf()) { it.value },
            smartExcludedTrackReferenceIds = exclusions.trackIds.mapTo(linkedSetOf()) { it.value },
            smartExcludedArtists = exclusions.artists,
            favoriteTrackReferenceIds = hearts.map { it.value },
            duplicateVerdicts = verdicts.map { verdict -> verdict.map { it.value } },
        ).also(LocalBackupCodec::validate)
    }

    suspend fun restore(
        snapshot: LocalBackupSnapshot,
        mode: LocalBackupRestoreMode,
        sections: LocalBackupSections = LocalBackupSections(),
    ): LocalBackupRestoreReport = restoreMutex.withLock {
        ListenMoves.gate.withLock { restoreLocked(snapshot, mode, sections) }
    }

    private suspend fun restoreLocked(
        snapshot: LocalBackupSnapshot,
        mode: LocalBackupRestoreMode,
        chosenSections: LocalBackupSections,
    ): LocalBackupRestoreReport {
        LocalBackupCodec.validate(snapshot)
        val mark = ListenMoves.mark
        val unproven = if (mode == LocalBackupRestoreMode.REPLACE && !snapshot.complete) {
            unprovenSections(snapshot, chosenSections)
        } else {
            UnprovenSections()
        }
        val sections = chosenSections.without(unproven.missing)
        fun modeOf(section: LocalBackupSection) = if (section == unproven.last) LocalBackupRestoreMode.MERGE else mode
        val currentTracks = library.allKnownTracks().distinctBy { it.id }
        val resolver = TrackReferenceResolver(
            currentTracks, snapshot.tracks, library.shadowedTracks(),
            oggLengthsGuessed = !snapshot.complete, listenedHere = oggListensOfThisDevice(snapshot),
        )
        val confirmed = resolver.resolveAll(snapshot.tracks)
        // Matching none of the references is not evidence that the tracks are gone: Android returns
        // no tracks without the media permission or after a failed provider query, and iOS skips the
        // device scan. Replacing stored sets with what such a scan can match would drop playlists,
        // history, hidden tracks, and SMART exclusions for good, so REPLACE is refused before any
        // section is applied. An empty library is the special case in which nothing can match.
        // MERGE still imports whatever the library can confirm, but not from an empty library: on a phone where the app
        // was just installed and may not read the music yet, it left empty playlists, dropped the history and said that
        // the backup was restored. Favourites and duplicate decisions
        // count from v9 on; an older file leaves both alone, so it cannot empty them either.
        val newSections = snapshot.carriesFavoritesAndDuplicateDecisions
        val replacesTrackReferences = sections.playlists || sections.listeningHistory ||
            sections.hiddenTracks || sections.smartExclusions ||
            (newSections && (sections.favorites || sections.duplicateDecisions))
        if ((mode == LocalBackupRestoreMode.REPLACE || currentTracks.isEmpty()) && replacesTrackReferences &&
            snapshot.tracks.isNotEmpty() && confirmed.values.none { it != null }
        ) {
            throw LocalBackupRestoreException(
                completedSections = emptySet(),
                cause = LocalBackupLibraryUnavailableException(
                    "The device library matched none of the snapshot track references, " +
                        "so the restore was refused",
                    libraryEmpty = currentTracks.isEmpty(),
                ),
            )
        }
        // A replace writes each list as the backup has it, so a reference the library cannot confirm
        // right now would leave that list for good. MERGE keeps what the lists hold already.
        val resolved: Map<String, TrackId?>
        // The same for the lists that keep songs out. There a copy on a card that is out stays itself although the
        // library shows another copy of its song: found by its tags, it was taken for that one and lost its mark.
        val keptOutHere: Map<String, TrackId?>
        if (mode == LocalBackupRestoreMode.REPLACE && replacesTrackReferences && resolver.idsTrusted) {
            // Only an id the library holds no track under: one that names a track now was just judged, and refused.
            val shown = currentTracks.mapTo(HashSet(currentTracks.size * 2)) { it.id.value }
            val keptOut = snapshot.hiddenTrackReferenceIds + snapshot.smartExcludedTrackReferenceIds
            val held = heldOnThisDevice(
                confirmed.filterTo(HashMap()) { (id, track) -> id !in shown && (track == null || id in keptOut) }.keys,
            )
            resolved = confirmed + held.filterKeys { confirmed[it] == null }
            keptOutHere = resolved + held
        } else {
            resolved = confirmed
            keptOutHere = confirmed
        }
        tellMergesApart(library, settings)
        val merges = DuplicateMerges.read(settings)
        val hiddenHere = namedTracks(snapshot.hiddenTrackReferenceIds, keptOutHere, merges)
        val survivorAtStart = mergedCopySurvivors(
            merges, modeOf(LocalBackupSection.HIDDEN_TRACKS), sections, currentTracks, hiddenHere,
        )
        val survivorOf = { id: TrackId -> ListenMoves.since(mark, survivorAtStart(id)) }
        // The id each playlist of the backup has here once the playlists are restored.
        val placed = HashMap<String, String>()
        val completed = linkedSetOf<LocalBackupSection>()
        var playlistsApplied = 0
        var historyApplied = 0
        var searchesApplied = 0
        var hiddenApplied = 0
        var smartTracksApplied = 0
        var smartArtistsApplied = 0
        var favoritesApplied = 0
        var duplicateDecisionsApplied = 0
        var duplicateDecisionsNotKept = 0

        try {
            if (sections.playlists) {
                val imported = snapshot.playlists.map { backup ->
                    Playlist(
                        id = backup.id,
                        name = backup.name,
                        createdAtMs = backup.createdAtMs,
                        trackIds = backup.trackReferenceIds.rowsHere(resolved)
                            .withMergedCopies(survivorOf).map { it.value },
                        includeInSmart = backup.includeInSmart,
                        addedTrackIds = backup.addedTrackReferenceIds.rowsHere(resolved)
                            .withMergedCopies(survivorOf).map { it.value },
                    )
                }
                // One locked step: the restore outlives its page, and a playlist edited while it runs is part of
                // what it merges into, not written over by a list read a moment earlier.
                playlists.update { stored ->
                    when (modeOf(LocalBackupSection.PLAYLISTS)) {
                        // A backup carries no cover: a playlist that is on this device keeps the one it has.
                        LocalBackupRestoreMode.REPLACE -> stored.associate { it.id to it.customArtworkRef }.let { covers ->
                            imported.map { it.copy(customArtworkRef = covers[it.id]) }
                        }
                        LocalBackupRestoreMode.MERGE -> mergePlaylists(stored, imported, placed)
                    }
                }
                settings.setPlaylistSortOrders(settings.playlistSortOrders.value.normalized())
                playlistsApplied = imported.size
                completed += LocalBackupSection.PLAYLISTS
            }

            if (sections.favorites && newSections) {
                // Two references can resolve to one track; the first, newer one keeps its place.
                val imported = snapshot.favoriteTrackReferenceIds.mapNotNull { resolved[it]?.let(survivorOf) }.distinct()
                when (modeOf(LocalBackupSection.FAVORITES)) {
                    LocalBackupRestoreMode.REPLACE -> favorites.replace(imported)
                    LocalBackupRestoreMode.MERGE -> mergeFavorites(imported)
                }
                favoritesApplied = imported.size
                completed += LocalBackupSection.FAVORITES
            }

            if (sections.listeningHistory) {
                val imported = snapshot.listeningHistory.mapNotNull { event ->
                    resolved[event.trackReferenceId]?.let { trackId -> event.toListenEvent(survivorOf(trackId)) }
                }
                historyApplied = when (modeOf(LocalBackupSection.LISTENING_HISTORY)) {
                    LocalBackupRestoreMode.REPLACE -> history.merge(
                        imported = imported,
                        maxEvents = Int.MAX_VALUE,
                    ) { _, restored -> restored.movedSince(mark) }
                    // One locked read-fold-write: music keeps playing behind the settings screen, and
                    // a listen recorded while this restore runs is part of the log the merge writes.
                    // Like recentSearchesApplied below, the count describes the log that was written.
                    LocalBackupRestoreMode.MERGE -> history.merge(
                        imported = imported,
                        maxEvents = LocalBackupCodec.MAX_HISTORY_EVENTS,
                    ) { existing, restored ->
                        // Both, or a listen whose move is noted and not made yet would stand here twice.
                        mergeHistoryLog(existing.movedSince(mark), restored.movedSince(mark), currentTracks)
                    }
                }
                completed += LocalBackupSection.LISTENING_HISTORY
            }

            if (sections.recentSearches) {
                when (modeOf(LocalBackupSection.RECENT_SEARCHES)) {
                    LocalBackupRestoreMode.REPLACE -> recentSearches.replace(snapshot.recentSearches)
                    LocalBackupRestoreMode.MERGE -> recentSearches.merge(snapshot.recentSearches)
                }
                searchesApplied = recentSearches.recent(Int.MAX_VALUE).size
                completed += LocalBackupSection.RECENT_SEARCHES
            }

            if (sections.hiddenTracks) {
                val imported = hiddenHere
                when (modeOf(LocalBackupSection.HIDDEN_TRACKS)) {
                    LocalBackupRestoreMode.REPLACE -> library.replaceHidden(imported)
                    // Added to what is hidden, by the library's own locked step.
                    LocalBackupRestoreMode.MERGE -> library.hide(imported)
                }
                hiddenApplied = imported.size
                completed += LocalBackupSection.HIDDEN_TRACKS
            }

            if (sections.smartExclusions) {
                val importedTracks = namedTracks(
                    snapshot.smartExcludedTrackReferenceIds, keptOutHere, merges, keptOut = snapshot.hiddenTrackReferenceIds,
                )
                val importedArtists = snapshot.smartExcludedArtists
                    .mapNotNullTo(linkedSetOf()) { it.trim().takeIf(String::isNotEmpty) }
                val imported = SmartExclusionState(importedTracks, importedArtists)
                when (modeOf(LocalBackupSection.SMART_EXCLUSIONS)) {
                    LocalBackupRestoreMode.REPLACE -> smartExclusions.replace(imported)
                    LocalBackupRestoreMode.MERGE -> smartExclusions.merge(imported)
                }
                smartTracksApplied = importedTracks.size
                smartArtistsApplied = importedArtists.size
                completed += LocalBackupSection.SMART_EXCLUSIONS
            }

            if (sections.duplicateDecisions && newSections) {
                // A verdict keeps apart the tracks it names that are on this device; one left with a
                // single track says nothing, and its unmatched references are already counted.
                val imported = snapshot.duplicateVerdicts.mapNotNull { verdict ->
                    verdict.mapNotNull { resolved[it] }.distinct().takeIf { it.size >= 2 }
                }
                duplicateDecisionsApplied = DuplicateDismissals.restore(
                    settings = settings,
                    imported = imported,
                    replace = modeOf(LocalBackupSection.DUPLICATE_DECISIONS) == LocalBackupRestoreMode.REPLACE,
                )
                duplicateDecisionsNotKept = imported.size - duplicateDecisionsApplied
                completed += LocalBackupSection.DUPLICATE_DECISIONS
            }

            if (sections.settings) {
                settings.setSaveListeningHistory(snapshot.settings.saveListeningHistory).getOrThrow()
                settings.setRememberSearches(snapshot.settings.rememberSearches).getOrThrow()
                settings.setThemeMode(snapshot.settings.themeMode)
                settings.setPageLayout(snapshot.settings.pageLayout)
                settings.setStartPage(snapshot.settings.pageLayout.resolveStartPage(snapshot.settings.startPage))
                settings.setTrackColorMode(snapshot.settings.trackColorMode)
                settings.setSmartQueueLength(snapshot.settings.smartQueueLength)
                settings.setIncludeNoveltyMixes(snapshot.settings.includeNoveltyMixes)
                settings.setNormalizeVolume(snapshot.settings.normalizeVolume)
                settings.setCrossfadeSeconds(snapshot.settings.crossfadeSeconds)
                settings.setArtistVariety(snapshot.settings.artistVariety)
                settings.setSongSort(snapshot.settings.songSort)
                settings.setAlbumSort(snapshot.settings.albumSort)
                settings.setArtistAlbumSort(snapshot.settings.artistAlbumSort)
                settings.setGroupSortOrders(snapshot.settings.groupSortOrders)
                // A date order on the Folders tab keeps folders A–Z; a restored Z–A folder order is Name's, so the tab
                // shows Name again rather than a date while the folders run Z–A.
                if (snapshot.settings.groupSortOrders.folders == SongSortDirection.DESCENDING &&
                    settings.folderSort.value.sort != FolderSort.NAME
                ) {
                    settings.setFolderSort(SortChoice(FolderSort.NAME, SongSortDirection.DESCENDING))
                }
                // A backup from before v11 has no look at all: restoring it must not reset the
                // look chosen since to the defaults.
                if (snapshot.carriesAppearance) {
                    settings.setAppearance(snapshot.settings.appearance)
                    settings.setPageHeaderStyle(snapshot.settings.pageHeaderStyle)
                }
                // Switched off before the backup, they stay off after it: a file from 0.9.5 or older says nothing.
                snapshot.settings.learnFromHabits?.let(settings::setLearnFromHabits)
                snapshot.settings.adaptiveCrossfade?.let(settings::setAdaptiveCrossfade)
                // The marked folders are a list the listener built: a merge keeps the device's marks beside the
                // file's, a replace takes the file's. A file from 0.9.6 or older says nothing of them.
                snapshot.settings.albumFolders?.let { restored ->
                    settings.setAlbumFolders(
                        if (mode == LocalBackupRestoreMode.MERGE) settings.albumFolders.value + restored else restored,
                    )
                }
                // In both modes the lower level wins per output: a restore never makes an output louder. A file
                // from 0.9.7 or older says nothing of them.
                snapshot.settings.outputLevels?.let { restoreOutputLevels(it) }
                // Saved presets are a list the listener built, as the marked folders: a merge keeps the device's
                // and adds the file's other names, a replace takes the file's. A file from 0.9.7 or older says nothing.
                snapshot.settings.customEqualizerPresets?.let { restored ->
                    settings.setCustomEqualizerPresets(
                        if (mode == LocalBackupRestoreMode.MERGE) {
                            CustomEqualizerPresets.merged(settings.customEqualizerPresets.value, restored)
                        } else {
                            restored
                        },
                    )
                }
                // After the playlists they belong to. They replace the device's only together with the playlists; in
                // any other case an order chosen here stays. A file from 0.9.9 or older says nothing.
                snapshot.settings.playlistSortOrders?.let { file ->
                    val restored = file.copy(playlists = file.playlists.mapKeys { (id, _) -> placed[id] ?: id })
                    val playlistsReplaced = sections.playlists &&
                        modeOf(LocalBackupSection.PLAYLISTS) == LocalBackupRestoreMode.REPLACE
                    settings.setPlaylistSortOrders(
                        if (playlistsReplaced) restored else settings.playlistSortOrders.value.mergedWith(restored),
                    )
                }
                snapshot.settings.smartEnabled?.let { applySmartEnabled(it) }
                settings.setPlaylistSortOrders(settings.playlistSortOrders.value.normalized())
                completed += LocalBackupSection.SETTINGS
            }
        } catch (failure: Throwable) {
            if (failure is CancellationException) throw failure
            throw LocalBackupRestoreException(completed.toSet(), failure)
        }

        // Only what the restored sections name: the settings alone need no track, and nothing of them is lost.
        val used = snapshot.referencesUsedBy(completed)
        val resolvedCount = used.count { resolved[it] != null }
        return LocalBackupRestoreReport(
            completedSections = completed,
            resolvedTrackReferences = resolvedCount,
            unresolvedTrackReferences = used.size - resolvedCount,
            playlistsApplied = playlistsApplied,
            listeningEventsApplied = historyApplied,
            recentSearchesApplied = searchesApplied,
            hiddenTracksApplied = hiddenApplied,
            smartTrackExclusionsApplied = smartTracksApplied,
            smartArtistExclusionsApplied = smartArtistsApplied,
            favoritesApplied = favoritesApplied,
            duplicateDecisionsApplied = duplicateDecisionsApplied,
            duplicateDecisionsNotKept = duplicateDecisionsNotKept,
            sectionsMergedInstead = unproven.missing + setOfNotNull(unproven.last),
        )
    }

    /** What a replace may not take from a file that does not show it is whole; see [unprovenSections]. */
    private class UnprovenSections(
        /** The file has no record of these: left as they are. */
        val missing: Set<LocalBackupSection> = emptySet(),
        /** The one the file ends in: merged. */
        val last: LocalBackupSection? = null,
    )

    /**
     * The sections of [sections] in which a replace from [snapshot], a file that does not count its records, could
     * take away what the file held before it was cut short: cut at the end of a line, it reads as a whole backup
     * without the records after the cut. Those it has no record of stay as they are on this device, and the one its
     * last record is in, which the cut may have shortened, is merged. Every section before that one is whole. Only
     * where this device holds something: there is nothing to lose elsewhere. The desktop judges the same way.
     */
    private suspend fun unprovenSections(snapshot: LocalBackupSnapshot, sections: LocalBackupSections): UnprovenSections {
        val last = when (snapshot.lastRecord) {
            "P" -> LocalBackupSection.PLAYLISTS
            "H" -> LocalBackupSection.LISTENING_HISTORY
            "Q" -> LocalBackupSection.RECENT_SEARCHES
            "D" -> LocalBackupSection.HIDDEN_TRACKS
            "X", "A" -> LocalBackupSection.SMART_EXCLUSIONS
            "F" -> LocalBackupSection.FAVORITES
            "N" -> LocalBackupSection.DUPLICATE_DECISIONS
            else -> null
        }
        val missing = linkedSetOf<LocalBackupSection>()
        var merged: LocalBackupSection? = null
        suspend fun judge(section: LocalBackupSection, chosen: Boolean, inFile: Boolean, held: suspend () -> Boolean) {
            if (!chosen || (inFile && section != last) || !held()) return
            if (inFile) merged = section else missing += section
        }
        val newSections = snapshot.carriesFavoritesAndDuplicateDecisions
        judge(LocalBackupSection.PLAYLISTS, sections.playlists, snapshot.playlists.isNotEmpty()) {
            playlists.all().isNotEmpty()
        }
        judge(
            LocalBackupSection.FAVORITES, sections.favorites && newSections, snapshot.favoriteTrackReferenceIds.isNotEmpty(),
        ) { favorites.all().isNotEmpty() }
        judge(LocalBackupSection.LISTENING_HISTORY, sections.listeningHistory, snapshot.listeningHistory.isNotEmpty()) {
            history.recentEvents(1).isNotEmpty()
        }
        judge(LocalBackupSection.RECENT_SEARCHES, sections.recentSearches, snapshot.recentSearches.isNotEmpty()) {
            recentSearches.recent(1).isNotEmpty()
        }
        judge(LocalBackupSection.HIDDEN_TRACKS, sections.hiddenTracks, snapshot.hiddenTrackReferenceIds.isNotEmpty()) {
            library.hiddenTrackIds().isNotEmpty()
        }
        judge(
            LocalBackupSection.SMART_EXCLUSIONS, sections.smartExclusions,
            snapshot.smartExcludedTrackReferenceIds.isNotEmpty() || snapshot.smartExcludedArtists.isNotEmpty(),
        ) { smartExclusions.load() != SmartExclusionState() }
        judge(
            LocalBackupSection.DUPLICATE_DECISIONS, sections.duplicateDecisions && newSections,
            snapshot.duplicateVerdicts.isNotEmpty(),
        ) { DuplicateDismissals.verdicts(settings.readDuplicateDismissalsPayload()).isNotEmpty() }
        return UnprovenSections(missing, merged)
    }

    private fun LocalBackupSections.without(missing: Set<LocalBackupSection>): LocalBackupSections = copy(
        playlists = playlists && LocalBackupSection.PLAYLISTS !in missing,
        listeningHistory = listeningHistory && LocalBackupSection.LISTENING_HISTORY !in missing,
        recentSearches = recentSearches && LocalBackupSection.RECENT_SEARCHES !in missing,
        hiddenTracks = hiddenTracks && LocalBackupSection.HIDDEN_TRACKS !in missing,
        smartExclusions = smartExclusions && LocalBackupSection.SMART_EXCLUSIONS !in missing,
        favorites = favorites && LocalBackupSection.FAVORITES !in missing,
        duplicateDecisions = duplicateDecisions && LocalBackupSection.DUPLICATE_DECISIONS !in missing,
    )

    /**
     * The tracks a list that keeps songs out ([references] of the backup) names on this device. A playlist row, a
     * heart or a listen of a copy whose file is gone belongs to the copy that is left, and [resolved] says so. "Not
     * this file" does not: a hidden copy found only by its tags hid the very track its duplicates were merged into.
     * So a reference under another id than its own does not count where the backup names that track by a reference
     * outside this list too, or where this device merged the copy into it. A song that only has another id here now is
     * no such copy, and keeps its mark. A reference that is [keptOut] by another
     * list says nothing here: the hidden copy of a song is no sign that the song itself is wanted.
     */
    private fun namedTracks(
        references: Set<String>,
        resolved: Map<String, TrackId?>,
        merges: DuplicateMergeMap,
        keptOut: Set<String> = emptySet(),
    ): Set<TrackId> {
        val namedOutside = HashSet<TrackId>()
        for ((id, track) in resolved) {
            if (track != null && id !in references && id !in keptOut) namedOutside += track
        }
        return references.mapNotNullTo(linkedSetOf()) { id ->
            resolved[id]?.takeIf { track ->
                track.value == id || (track !in namedOutside && !merges.mergedInto(TrackId(id), track))
            }
        }
    }

    /**
     * Where a restored playlist row, heart or listen lands: on its own track, or, for a copy a duplicate merge
     * put into another one ([DuplicateMerges]), on that track. A backup made before the merge names the copy,
     * which the library still knows while it is hidden: restored as written, its listens stood beside the ones
     * the merge had moved, and counted twice.
     *
     * A copy the library shows is a track of its own and keeps what the backup gives it. Shown is read as it
     * will be once this restore is done: a replace that brings its own hidden list un-hides every copy that
     * list does not name.
     */
    private suspend fun mergedCopySurvivors(
        merges: DuplicateMergeMap,
        mode: LocalBackupRestoreMode,
        sections: LocalBackupSections,
        currentTracks: List<TrackDescriptor>,
        hiddenHere: Set<TrackId>,
    ): (TrackId) -> TrackId {
        if (merges.isEmpty()) return { it }
        val hidden = if (sections.hiddenTracks && mode == LocalBackupRestoreMode.REPLACE) {
            hiddenHere
        } else {
            library.hiddenTrackIds()
        }
        val shown = currentTracks.mapNotNullTo(HashSet()) { track -> track.id.takeIf { it !in hidden } }
        return { id -> merges.survivorOf(id, shown::contains) }
    }

    /**
     * The references among [unconfirmed] that keep their original id in a replace restore: ids this
     * device's own lists hold today, for a track the library cannot show right now (a card that is
     * out, a source that did not answer) rather than one it can prove gone. Such a track comes back
     * under the same id, and the restored playlist, history and hearts have it in place again. Asked
     * only while the ids of this backup are this device's ([TrackReferenceResolver.idsTrusted]).
     */
    private suspend fun heldOnThisDevice(unconfirmed: Set<String>): Map<String, TrackId> {
        if (unconfirmed.isEmpty()) return emptyMap()
        val held = HashSet<String>()
        playlists.all().forEach { playlist ->
            held += playlist.trackIds
            held += playlist.addedTrackIds
        }
        favorites.all().mapTo(held) { it.value }
        library.hiddenTrackIds().mapTo(held) { it.value }
        smartExclusions.load().trackIds.mapTo(held) { it.value }
        history.allEvents().mapTo(held) { it.trackId.value }
        val candidates = unconfirmed.filter { it in held }.map(::TrackId)
        if (candidates.isEmpty()) return emptyMap()
        val gone = library.missingTrackIds(candidates)
        return candidates.filter { it !in gone }.associateBy { it.value }
    }

    /**
     * The Ogg references of [snapshot], a backup of 0.9.9 or older, with a listen that this device's own log holds
     * as well, begun in the same millisecond: the id named that song here. A listen imported from another service
     * says nothing, for every phone it was imported on has it.
     */
    private suspend fun oggListensOfThisDevice(snapshot: LocalBackupSnapshot): Set<String> {
        if (snapshot.complete) return emptySet()
        val saved = snapshot.listeningHistory
            .filter { it.trackReferenceId.isOggPath() }
            .mapTo(HashSet()) { it.trackReferenceId to it.startedAtMs }
        if (saved.isEmpty()) return emptySet()
        return history.allEvents()
            .filter { !it.isImported && (it.trackId.value to it.startedAtMs) in saved }
            .mapTo(HashSet()) { it.trackId.value }
    }

    /**
     * Merges restored hearts into the current ones as one compare-and-set ([mergedFavorites] says
     * how): a heart toggled while the restore runs is never overwritten, the merge simply starts
     * again from the list that heart produced.
     */
    private suspend fun mergeFavorites(imported: List<TrackId>) {
        repeat(MAX_FAVORITE_MERGE_ATTEMPTS) {
            val current = favorites.all()
            val merged = mergedFavorites(current, imported)
            if (merged == current || favorites.replaceIfUnchanged(current, merged)) return
        }
        error("Favourites kept changing while a backup was restored")
    }

    /**
     * One restore can contain hundreds of thousands of references. Normalize and index the device
     * library once so an id lookup is O(1), metadata-only uniqueness is O(1), and a duration match
     * only binary-searches the relevant normalized metadata group.
     */
    private class TrackReferenceResolver(
        tracks: List<TrackDescriptor>,
        references: List<LocalBackupTrackReference>,
        /**
         * Songs [tracks] holds another copy of. One is found by its own id, on the phone that made the backup; by
         * its tags the listed copy is, which the two together would leave ambiguous.
         */
        shadowed: List<TrackDescriptor>,
        /**
         * True for a backup of 0.9.9 or older. On an iPhone it holds guessed lengths of the Ogg songs, minutes off
         * for some, where the library has the true ones now.
         */
        private val oggLengthsGuessed: Boolean,
        /** The Ogg references a listen shows to be this device's own ([oggListensOfThisDevice]). */
        private val listenedHere: Set<String>,
    ) {
        private val normalizedById = references.associate { it.originalId to NormalizedReference(it) }
        private val requestedMetadataKeys = hashSetOf<MetadataKey>().apply {
            normalizedById.values.forEach { reference ->
                val title = reference.title ?: return@forEach
                add(MetadataKey(title, reference.artist, reference.album))
                add(MetadataKey(title, reference.artist, null))
            }
        }
        /** The title, artist and album that several references share: two songs of one name, or two copies of one. */
        private val sharedMetadataKeys = hashSetOf<MetadataKey>().apply {
            val seen = hashSetOf<MetadataKey>()
            normalizedById.values.forEach { reference ->
                val title = reference.title ?: return@forEach
                val key = MetadataKey(title, reference.artist, reference.album)
                if (!seen.add(key)) add(key)
            }
        }
        private val indexedTracks = tracks.map { IndexedTrack(it) }
        private val exactById = (shadowed.map { IndexedTrack(it) } + indexedTracks)
            .filter { it.track.id.value in normalizedById }
            .associateBy { it.track.id.value }

        private val metadataByKey: Map<MetadataKey, MetadataCandidates> = buildMap {
            val builders = mutableMapOf<MetadataKey, MutableList<IndexedTrack>>()
            indexedTracks.forEach { indexed ->
                val title = indexed.title ?: return@forEach
                fun add(artist: String?, album: String?) {
                    val key = MetadataKey(title, artist, album)
                    if (key in requestedMetadataKeys) {
                        builders.getOrPut(key) { mutableListOf() }.add(indexed)
                    }
                }
                add(null, null)
                if (indexed.artist != null) add(indexed.artist, null)
                if (indexed.album != null) add(null, indexed.album)
                if (indexed.artist != null && indexed.album != null) {
                    add(indexed.artist, indexed.album)
                }
            }
            builders.forEach { (key, candidates) -> put(key, MetadataCandidates(candidates)) }
        }

        /**
         * True while the backup's ids are this device's: of the described references whose id the
         * library still holds, at least half still describe that very track. Another device's backup
         * meets its ids here only by chance, and then hardly one of them fits. Weaker than
         * [idsPreserved] on purpose: tags edited since the backup, or a card that is out, leave some
         * references unconfirmed without making the rest of the ids anyone else's.
         */
        val idsTrusted: Boolean = run {
            var held = 0
            var fitting = 0
            normalizedById.forEach { (id, reference) ->
                if (!reference.hasIdentity) return@forEach
                val candidate = exactById[id] ?: return@forEach
                held++
                // A reference that gives a length alone fits any track of that length: no evidence for the ids.
                if (reference.title != null && fits(id, reference, candidate)) fitting++
            }
            fitting > 0 && fitting * 2 >= held
        }

        /**
         * True while the id space is confirmed: every described reference still fits the track that
         * holds its id. One described reference whose track is gone, or whose id now names a
         * different track, means the media database was rebuilt or an id was reused, and a reference
         * captured without any field then has nothing left to confirm it. A snapshot that describes
         * no reference at all has no evidence against its ids, so its bare ids are accepted.
         */
        private val idsPreserved: Boolean = normalizedById.all { (id, reference) ->
            if (!reference.hasIdentity) return@all true
            val candidate = exactById[id] ?: return@all false
            stillNames(id, reference, candidate)
        }

        /** Whether [reference] describes [candidate], the track that holds its [id], on its own evidence. */
        private fun fits(id: String, reference: NormalizedReference, candidate: IndexedTrack): Boolean =
            reference.isCompatibleWith(candidate) || isOggOfGuessedLength(id, reference, candidate) &&
                (id in listenedHere || isTheOnlySongOfItsTags(reference))

        /** [fits], or an Ogg song that differs in its length alone, where the ids are this device's. */
        private fun stillNames(id: String, reference: NormalizedReference, candidate: IndexedTrack): Boolean =
            fits(id, reference, candidate) || idsTrusted && isOggOfGuessedLength(id, reference, candidate)

        /**
         * Whether [reference] and [candidate] are one imported Ogg file by path, title, artist and album, so that the
         * saved length, a guess, may be passed over. That alone is no proof: an untagged file is titled by its name,
         * and another phone has its own "Track 01.ogg". Android's ids are numbers, so none of its songs is one.
         */
        private fun isOggOfGuessedLength(id: String, reference: NormalizedReference, candidate: IndexedTrack): Boolean =
            oggLengthsGuessed && id.isOggPath() && reference.title != null &&
                reference.title == candidate.title && reference.artist == candidate.artist &&
                reference.album == candidate.album

        /** Whether title, artist and album are all known, and name one song in the backup and one in the library. */
        private fun isTheOnlySongOfItsTags(reference: NormalizedReference): Boolean {
            val title = reference.title ?: return false
            if (reference.artist == null || reference.album == null) return false
            val key = MetadataKey(title, reference.artist, reference.album)
            return key !in sharedMetadataKeys && metadataByKey[key]?.isSingle == true
        }

        /**
         * Every reference with the track it names here, or null. Those [resolve] finds nothing for are tried once
         * more without their album ([withoutAlbum]); such a match that is only near in length is dropped where
         * another reference leads to the same track, for then nothing says which of the two songs it is.
         */
        fun resolveAll(references: List<LocalBackupTrackReference>): Map<String, TrackId?> {
            val found = references.associateTo(LinkedHashMap()) { it.originalId to resolve(it) }
            if (idsTrusted) return found
            val loose = found.filterValues { it == null }.keys
                .mapNotNull { id -> withoutAlbum(normalizedById.getValue(id))?.let { id to it } }
            if (loose.isEmpty()) return found
            val claims = HashMap<TrackId, Int>()
            fun claim(track: TrackId) { claims[track] = (claims[track] ?: 0) + 1 }
            found.values.forEach { it?.let(::claim) }
            loose.forEach { (_, track) -> claim(track.id) }
            loose.forEach { (id, track) ->
                if (track.durationMs == normalizedById.getValue(id).durationMs || claims[track.id] == 1) found[id] = track.id
            }
            return found
        }

        /**
         * The track [reference] names if its album is left aside. Android files a song whose file names no album
         * under its folder's name, so the same file in another folder of another phone has another "album", and an
         * iPhone gives it none. Asked only of another device's backup: on its own the ids tell more.
         *
         * Title and artist must agree and exactly one track be near in length, any album counted, and that track
         * must have no album, or its folder's name for one. A real album can have its folder's name as well, and a
         * title without an artist says little: there the length must be the same to the millisecond, as it is for
         * a copied file. Two real albums are two songs.
         */
        private fun withoutAlbum(reference: NormalizedReference): TrackDescriptor? {
            val title = reference.title ?: return null
            val length = reference.durationMs ?: return null
            if (reference.album == null) return null
            val match = metadataByKey[MetadataKey(title, reference.artist, null)]?.uniqueTrackNear(length) ?: return null
            if (match.artist != reference.artist) return null
            val track = match.track
            return track.takeIf {
                if (track.durationMs == length) {
                    match.album == null || albumIsFolderName(track.album, track.folderPath, track.storageVolume)
                } else {
                    match.album == null && match.artist != null
                }
            }
        }

        private fun resolve(reference: LocalBackupTrackReference): TrackId? {
            val normalized = normalizedById.getValue(reference.originalId)
            exactById[reference.originalId]?.let { exact ->
                // A described reference must fit the track that holds its id. A reference captured
                // without a single field is that id alone, and the backup promises the original id
                // for same-device restores, so it is accepted only while every described reference
                // confirms that the device still holds the ids the export saw.
                val matches = if (normalized.hasIdentity) {
                    stillNames(reference.originalId, normalized, exact)
                } else {
                    idsPreserved
                }
                if (matches) return exact.track.id
            }
            normalized.title?.let { title ->
                metadataByKey[MetadataKey(title, normalized.artist, normalized.album)]
                    ?.uniqueNear(normalized.durationMs)
                    ?.let { return it }
            }
            // The id still names a track of the same length, and the old description singles out no
            // other track: the tags were edited after the backup. Without this every retagged song
            // left its playlists and its history in a replace, and was not added by a merge. Only on
            // the device that made the backup.
            val exact = exactById[reference.originalId] ?: return null
            val saved = normalized.durationMs ?: return null
            val current = exact.track.durationMs ?: return null
            return exact.track.id.takeIf { idsTrusted && backupDurationsNear(saved, current) }
        }
    }

    private data class IndexedTrack(
        val track: TrackDescriptor,
        val title: String? = track.title.normalizedBackupIdentity(),
        val artist: String? = track.artist.normalizedBackupIdentity(),
        val album: String? = track.album.normalizedBackupIdentity(),
    )

    private data class NormalizedReference(
        val title: String?,
        val artist: String?,
        val album: String?,
        val durationMs: Long?,
    ) {
        constructor(reference: LocalBackupTrackReference) : this(
            title = reference.title.normalizedBackupIdentity(),
            artist = reference.artist.normalizedBackupIdentity(),
            album = reference.album.normalizedBackupIdentity(),
            durationMs = reference.durationMs,
        )

        /**
         * True when at least one field can be compared with a track. A track whose tags MediaStore
         * could not read still has a duration, so only a reference captured without any field at all
         * is the bare id that [TrackReferenceResolver.resolve] has to judge on its own.
         */
        val hasIdentity: Boolean = title != null || artist != null || album != null || durationMs != null

        fun isCompatibleWith(track: IndexedTrack): Boolean =
            (title == null || title == track.title) &&
                (artist == null || artist == track.artist) &&
                (album == null || album == track.album) &&
                (durationMs == null ||
                    track.track.durationMs?.let { backupDurationsNear(durationMs, it) } == true)
    }

    private data class MetadataKey(
        val title: String,
        val artist: String?,
        val album: String?,
    )

    private class MetadataCandidates(private val tracks: List<IndexedTrack>) {
        private var durationSorted: List<IndexedTrack>? = null

        val isSingle: Boolean get() = tracks.size == 1

        fun uniqueNear(durationMs: Long?): TrackId? = uniqueTrackNear(durationMs)?.track?.id

        fun uniqueTrackNear(durationMs: Long?): IndexedTrack? {
            if (durationMs == null) return tracks.singleOrNull()
            val sorted = durationSorted ?: tracks
                .filter { it.track.durationMs != null }
                .sortedBy { it.track.durationMs }
                .also { durationSorted = it }
            val minimum = (durationMs - LOCAL_BACKUP_DURATION_TOLERANCE_MS).coerceAtLeast(0L)
            val maximum = if (durationMs > Long.MAX_VALUE - LOCAL_BACKUP_DURATION_TOLERANCE_MS) {
                Long.MAX_VALUE
            } else {
                durationMs + LOCAL_BACKUP_DURATION_TOLERANCE_MS
            }
            val first = sorted.lowerBound(minimum)
            val afterLast = sorted.upperBound(maximum)
            if (afterLast - first == 1) return sorted[first]
            // Several tracks of one title within the tolerance: a song held twice (FLAC beside MP3, a copy the
            // duplicate finder hid). Unresolved, it left its playlists, its heart and its listens on every restore to
            // another phone. The one copy of exactly the saved length is the file the reference was made from; two
            // of that length stay unresolved. (Playlist import breaks the same tie the same way.)
            val exactFirst = sorted.lowerBound(durationMs)
            val exactAfterLast = sorted.upperBound(durationMs)
            return if (exactAfterLast - exactFirst == 1) sorted[exactFirst] else null
        }

        private fun List<IndexedTrack>.lowerBound(target: Long): Int {
            var low = 0
            var high = size
            while (low < high) {
                val middle = (low + high) ushr 1
                if (this[middle].track.durationMs!! < target) low = middle + 1 else high = middle
            }
            return low
        }

        private fun List<IndexedTrack>.upperBound(target: Long): Int {
            var low = 0
            var high = size
            while (low < high) {
                val middle = (low + high) ushr 1
                if (this[middle].track.durationMs!! <= target) low = middle + 1 else high = middle
            }
            return low
        }
    }

    /**
     * The union of the stored log and the imported one, oldest first.
     *
     * A backup carries no sequence numbers, so a listen is identified by its own record
     * ([ListenEvent] equality) and re-importing a snapshot this device exported collapses every
     * duplicate instead of doubling that part of the history. [ListeningHistory.merge] hands over
     * the current log under its lock and enforces the size bound before anything is written, so
     * this function only has to keep the log ordered: a stable sort leaves listens recorded in the
     * same millisecond in local-before-imported order. A v11 backup carries no pick surface or personal flag, and
     * no backup carries [ListenEvent.leftAtMs], so these are left out of a listen's identity and the copy already on
     * the device wins. A listen imported from another service is written with the length its song had then
     * ([ListenEvent.isImported]), and that of an iPhone's Ogg song was a guess up to 0.9.9: such a listen is one
     * whatever its length.
     */
    private fun mergeHistoryLog(
        existing: List<ListenEvent>,
        imported: List<ListenEvent>,
        tracks: List<TrackDescriptor>,
    ): List<ListenEvent> = withUnknownListens(existing, imported, tracks)
        .distinctBy { event ->
            val origin = event.origin
            if (event.isImported && event.trackId.value.isOggPath()) {
                event.copy(playedMs = 0L, trackDurationMs = null, completed = false, origin = null, leftAtMs = null)
            } else if (origin?.pickSurface == null && origin?.personalChanged == null) {
                if (event.leftAtMs == null) event else event.copy(leftAtMs = null)
            } else {
                event.copy(origin = origin.copy(pickSurface = null, personalChanged = null), leftAtMs = null)
            }
        }
        .sortedBy(ListenEvent::startedAtMs)

    /**
     * [existing] with those of [imported] that are not in the log as another copy's listens. Sync brings another device's
     * listens before its backup is restored here, and either may count one for another copy of the song. Either may also
     * have as an imported listen what the other knows as heard in the app: see [ListenTwins].
     */
    private fun withUnknownListens(existing: List<ListenEvent>, imported: List<ListenEvent>, tracks: List<TrackDescriptor>): List<ListenEvent> {
        val byId = tracks.associateBy { it.id }
        val facts = HashMap<TrackId, SongFacts>()
        fun key(event: ListenEvent) = listenKey(
            event,
            facts.getOrPut(event.trackId) { byId[event.trackId]?.let(::songFacts) ?: SongFacts(event.trackId.value, null, null, null) },
        )
        val known = existing.mapTo(HashSet(existing.size * 2), ::key)
        val shared = HashSet<Long>()
        val new = imported.filter { listen -> key(listen).let { if (it in known) false.also { _ -> shared += it } else true } }
        val twins = ListenTwins(existing, { id -> byId[TrackId(id)]?.let(::songFacts) }) { byId[it]?.durationMs }
        val added = twins.among(new, shared)
        val replaced = twins.takeDropped()
        return existing.filterNot(replaced::contains) + added
    }

    /**
     * A restored playlist joins the stored one that has its id. One without such a twin joins the first stored
     * playlist of its name that no other restored playlist has taken, and is added as a new one otherwise. A stored
     * playlist takes at most one restored one, so two playlists of one name stay two, here and on a new device.
     * [placed] gets the id each restored playlist has in the result.
     */
    private fun mergePlaylists(
        existing: List<Playlist>,
        imported: List<Playlist>,
        placed: MutableMap<String, String>,
    ): List<Playlist> {
        val result = existing.toMutableList()
        val storedIndexById = HashMap<String, Int>(existing.size * 2)
        existing.forEachIndexed { index, playlist -> storedIndexById[playlist.id] = index }
        // Every id is matched before any name: a name must not take a playlist another one owns by id.
        val taken = imported.mapNotNullTo(HashSet()) { storedIndexById[it.id] }
        imported.forEachIndexed { index, playlist ->
            val stored = storedIndexById[playlist.id] ?: result.indices.firstOrNull {
                it !in taken && result[it].name.equals(playlist.name, ignoreCase = true)
            } ?: -1
            if (stored >= 0) {
                taken += stored
                val current = result[stored]
                placed[playlist.id] = current.id
                val membership = mergePlaylistOccurrences(current.trackIds, playlist.trackIds)
                result[stored] = current.copy(
                    trackIds = membership,
                    addedTrackIds = reconcilePlaylistAddedOrder(
                        mergePlaylistOccurrences(current.addedTrackIds, playlist.addedTrackIds), membership,
                    ),
                    includeInSmart = current.includeInSmart || playlist.includeInSmart,
                )
            } else {
                val usedIds = result.mapTo(hashSetOf(), Playlist::id)
                val uniqueId = if (playlist.id !in usedIds) playlist.id else {
                    generateSequence("${playlist.id}-imported-${index + 1}") { previous -> "$previous-1" }
                        .first { it !in usedIds }
                }
                placed[playlist.id] = uniqueId
                result += playlist.copy(id = uniqueId)
                taken += result.lastIndex
            }
        }
        return result
    }

    private fun TrackDescriptor.toBackupReference(): LocalBackupTrackReference = LocalBackupTrackReference(
        originalId = id.value,
        title = title,
        artist = artist,
        album = album,
        durationMs = durationMs,
    )

    private fun ListenEvent.toBackupEvent(): LocalBackupListenEvent = LocalBackupListenEvent(
        trackReferenceId = trackId.value,
        startedAtMs = startedAtMs,
        playedMs = playedMs,
        trackDurationMs = trackDurationMs,
        completed = completed,
        skipped = skipped,
        shuffleMode = shuffleMode,
        listenedMs = listenedMs,
        origin = origin,
    )

    private fun LocalBackupListenEvent.toListenEvent(trackId: TrackId): ListenEvent = ListenEvent(
        trackId = trackId,
        startedAtMs = startedAtMs,
        playedMs = playedMs,
        trackDurationMs = trackDurationMs,
        completed = completed,
        skipped = skipped,
        shuffleMode = shuffleMode,
        listenedMs = listenedMs,
        origin = origin,
    )

    private companion object {
        /** Each attempt loses only to a heart edited in between, so a few always settle. */
        const val MAX_FAVORITE_MERGE_ATTEMPTS = 8

        /**
         * One restore at a time across the process. A restore now survives the screen that started
         * it, so the next screen can begin another while the first still applies sections; two
         * merges interleaving their read-modify-write passes would drop each other's sections. The
         * lock is per process, not per instance: every screen builds its own [LocalBackupService].
         */
        val restoreMutex = Mutex()
    }
}

/**
 * The rows of a backed-up playlist (its reference ids) on this device. Two references that lead to one track are two
 * copies of a song of which one is left: they are one row, where the first of them stood. A song the listener put in
 * twice is one reference twice, and stays twice: a track gets as many rows as the reference that names it most often.
 */
internal fun List<String>.rowsHere(resolved: Map<String, TrackId?>): List<TrackId> {
    val named = HashMap<String, Int>()
    val rows = HashMap<TrackId, Int>()
    return mapNotNull { reference ->
        val track = resolved[reference] ?: return@mapNotNull null
        val times = (named[reference] ?: 0) + 1
        named[reference] = times
        track.takeIf { times > (rows[track] ?: 0) }?.also { rows[track] = times }
    }
}

/**
 * The favourites a MERGE restore leaves: the union of [current] and [restored], where every current
 * heart keeps its exact place and the restored hearts this device did not have follow them, in
 * the backup's newest-first order. The device's own hearts lead because they are at least as recent
 * as the file: a backup is a picture of the past, and the store keeps no heart times to interleave
 * by. A restored heart already on the device stays where the device has it.
 */
internal fun mergedFavorites(current: List<TrackId>, restored: List<TrackId>): List<TrackId> {
    val present = current.toHashSet()
    val added = restored.filter { present.add(it) }
    return if (added.isEmpty()) current else current + added
}

private const val LOCAL_BACKUP_DURATION_TOLERANCE_MS = 2_000L
private val LOCAL_BACKUP_IDENTITY_WHITESPACE = Regex("\\s+")

/**
 * A tag as two phones compare it. An untagged song is titled by its file name, which an iPhone's file system gives back
 * with its marks written apart ("й" as two characters), so the marks are composed as well.
 */
private fun String?.normalizedBackupIdentity(): String? = this
    ?.trim()
    ?.lowercase()
    ?.split(LOCAL_BACKUP_IDENTITY_WHITESPACE)
    ?.joinToString(" ")
    ?.let { normalizeUnicode(it, UnicodeForm.NFC) }
    ?.takeIf(String::isNotEmpty)

/** Whether this track id is the path of an imported Ogg file, as an iPhone's ids are. */
private fun String.isOggPath(): Boolean = substringAfterLast('.', "").lowercase() in OGG_PATH_EXTENSIONS

private val OGG_PATH_EXTENSIONS = setOf("ogg", "oga", "opus")

private fun backupDurationsNear(first: Long, second: Long): Boolean =
    if (first >= second) second >= first - LOCAL_BACKUP_DURATION_TOLERANCE_MS
    else first >= second - LOCAL_BACKUP_DURATION_TOLERANCE_MS

private fun formatError(message: String): Nothing = throw LocalBackupFormatException(message)

/**
 * The Tracks order as a backup carries it. "Date modified" is new in 0.9.4, and 0.9.3 refuses a backup holding an order
 * it does not know, so it is written as "Date added" in the same direction: the nearest order every version reads.
 */
internal fun SortChoice<SongSort>.inBackupForm(): SortChoice<SongSort> =
    if (sort == SongSort.MODIFIED) SortChoice(SongSort.RECENT, direction) else this

/** Each listen under the track that has it now: asked under the log's lock, as a merge can come before it. */
private fun List<ListenEvent>.movedSince(mark: Int): List<ListenEvent> = map { event ->
    val now = ListenMoves.since(mark, event.trackId)
    if (now == event.trackId) event else event.copy(trackId = now)
}
