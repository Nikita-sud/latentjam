/*
 * Copyright (c) 2026 LatentJam Project
 * SPDX-License-Identifier: Apache-2.0
 */
package io.github.nikitasud.latentjam.app

import io.github.nikitasud.latentjam.app.generated.resources.Res
import io.github.nikitasud.latentjam.app.generated.resources.tab_for_you
import io.github.nikitasud.latentjam.app.generated.resources.tab_map
import io.github.nikitasud.latentjam.app.generated.resources.tab_tracks
import io.github.nikitasud.latentjam.library.AlbumGroup
import io.github.nikitasud.latentjam.library.ArtistGroup
import io.github.nikitasud.latentjam.library.AutoPlaylistKind
import io.github.nikitasud.latentjam.library.Playlist
import io.github.nikitasud.latentjam.library.FolderGroup
import io.github.nikitasud.latentjam.library.FolderNode
import io.github.nikitasud.latentjam.library.FolderTree
import io.github.nikitasud.latentjam.library.GenreGroup
import io.github.nikitasud.latentjam.library.LibraryCatalog
import io.github.nikitasud.latentjam.library.holdsFolder
import io.github.nikitasud.latentjam.library.holdsTracksIn
import io.github.nikitasud.latentjam.smart.TrackDescriptor
import kotlinx.coroutines.CancellationException
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.withContext
import org.jetbrains.compose.resources.StringResource

/**
 * The surface a queue was started from. Persisted by name, so a value saved by a build with
 * different kinds degrades to "no label" instead of crashing the restore.
 */
enum class QueueSourceKind { COLLECTION, TRACKS, SEARCH, MAP, FOR_YOU, LIBRARY_GROUP }

/**
 * What the current queue was started from; drives the player's "Playing from" line.
 *
 * [name] carries the display name when the source has one of its own — a collection title, a
 * search query. Kinds without a natural name fall back to their surface's label via
 * [fallbackLabelRes]. [reference] is a user playlist id for COLLECTION or a kind-qualified
 * collection route for LIBRARY_GROUP. Keeping those kinds distinct preserves playlist resume
 * compatibility and prevents same-named albums, artists, genres or folders from being confused.
 */
data class QueueSource(
    val kind: QueueSourceKind,
    val name: String? = null,
    val reference: String? = null,
)

/** Surface label for sources without a name of their own; null means "show nothing". */
internal fun QueueSourceKind.fallbackLabelRes(): StringResource? = when (this) {
    QueueSourceKind.TRACKS -> Res.string.tab_tracks
    QueueSourceKind.MAP -> Res.string.tab_map
    QueueSourceKind.FOR_YOU -> Res.string.tab_for_you
    // These always carry a name; a nameless one has nothing honest to show.
    QueueSourceKind.COLLECTION, QueueSourceKind.SEARCH, QueueSourceKind.LIBRARY_GROUP -> null
}

/**
 * The name kept with the saved session. A search query is the listener's own words: with "Remember searches" off
 * it is not written to storage, here no more than in the recent searches, and the restored player shows no source
 * line for that queue. Every other name is a title from the library.
 */
internal fun QueueSource.savedName(rememberSearches: Boolean): String? =
    name.takeUnless { kind == QueueSourceKind.SEARCH && !rememberSearches }

/**
 * What a saved session's queue was started from; a kind from another build reads as unknown. A search query stored
 * before [rememberSearches] was switched off, by a process that ended before it could write again, is left out.
 */
internal fun ResumePlayback.savedQueueSource(rememberSearches: Boolean): QueueSource? = sourceKind
    ?.let { kind -> QueueSourceKind.entries.firstOrNull { it.name == kind } }
    ?.let { QueueSource(it, sourceName, sourceReference) }
    ?.let { it.copy(name = it.savedName(rememberSearches)) }

/**
 * This source after the playlist [playlistId] was renamed to [name]: the queue started from that playlist takes the
 * new name, so the player does not go on saying "Playing from" a name the playlist no longer has (and the saved
 * session does not bring the old one back). Any other source is unchanged.
 */
internal fun QueueSource.afterPlaylistRename(playlistId: String, name: String): QueueSource =
    if (kind == QueueSourceKind.COLLECTION && reference == playlistId && this.name != name) copy(name = name) else this

/** This source as [playlists] name it now, whichever way its playlist was renamed: here or on another device. */
internal fun QueueSource.following(playlists: List<Playlist>): QueueSource =
    playlists.firstOrNull { it.id == reference }?.let { afterPlaylistRename(it.id, it.name) } ?: this

/** Persist the collection's identity at playback time, before the browsing surface disappears. */
internal fun CollectionSelection.queueSource(): QueueSource = when {
    playlistId != null -> QueueSource(QueueSourceKind.COLLECTION, title, playlistId)
    routeId.substringBefore(':') in LIBRARY_GROUP_PREFIXES ->
        QueueSource(QueueSourceKind.LIBRARY_GROUP, title, routeId)
    else -> QueueSource(QueueSourceKind.COLLECTION, title)
}

private val LIBRARY_GROUP_PREFIXES = setOf(
    "album", "artist", "genre", "genreartist", "genrealbum",
    "folder", "foldertree", "foldertracks", "auto",
)

/**
 * The listening log's id for the collection a queue was started from: `playlist:<id>` for a user
 * playlist, the kind-qualified route (`album:<key>`, `folder:<path>`, `foldertree:<volume>:<path>`,
 * `foldertracks:<volume>:<path>`, `auto:<KIND>`, …) for a library group. Titles are never used —
 * they are localized and collide — so a source with no durable identity (a journey, a map region,
 * search, the whole library) has no parent.
 */
internal fun QueueSource.parentCollectionId(): String? {
    // For You has no reference but one identity: SMART's personal evidence tells its suggestions by it (PERSONALISATION_RULES v5.4).
    if (kind == QueueSourceKind.FOR_YOU) return FOR_YOU_PARENT_ID
    val id = reference?.takeIf(String::isNotBlank) ?: return null
    return when (kind) {
        QueueSourceKind.COLLECTION -> "playlist:$id"
        QueueSourceKind.LIBRARY_GROUP -> id
        QueueSourceKind.TRACKS, QueueSourceKind.SEARCH, QueueSourceKind.MAP, QueueSourceKind.FOR_YOU -> null
    }
}

/** The listening log's parent id for a queue started from For You. */
internal const val FOR_YOU_PARENT_ID = io.github.nikitasud.latentjam.history.FOR_YOU_PARENT

/** An auto playlist is identified by its kind, never by its localized title. */
internal fun QueueSource.autoPlaylistKind(): AutoPlaylistKind? {
    if (kind != QueueSourceKind.LIBRARY_GROUP) return null
    val route = reference ?: return null
    if (route.substringBefore(':') != "auto") return null
    val name = route.substringAfter(':')
    return AutoPlaylistKind.entries.firstOrNull { it.name == name }
}

internal sealed interface QueueSourceGroup {
    data class Album(val group: AlbumGroup) : QueueSourceGroup
    data class Artist(val group: ArtistGroup) : QueueSourceGroup
    data class Genre(val group: GenreGroup) : QueueSourceGroup
    /** An artist within a genre, or an album of theirs there: only the songs of that genre. */
    data class WithinGenre(val place: GenrePlace) : QueueSourceGroup
    data class Folder(val group: FolderGroup) : QueueSourceGroup

    /** A folder with everything below it, as the folder tree plays it; [key] is its [FolderNode.key] ([folderNode]). */
    data class FolderBranch(val key: String) : QueueSourceGroup

    /** One folder of the tree, on its own volume, with only its own tracks: a tapped track's neighbours. */
    data class FolderTracks(val key: String) : QueueSourceGroup
}

/**
 * Whether a user playlist's page can be opened now. Its rows are found through the catalog, which is built after the
 * library is published ([catalogSource] is the track list it was built from): opened before that, or while the
 * catalog is still the one of an older library, the page would show no rows, and it stays as opened.
 */
internal fun playlistPageResolvable(
    tracks: List<TrackDescriptor>?,
    catalog: LibraryCatalog?,
    catalogSource: List<TrackDescriptor>?,
): Boolean = tracks != null && catalog != null && catalogSource === tracks

/** Missing and legacy identities fall back to the queue, never to a similarly named place. */
internal fun QueueSource.resolveGroup(catalog: LibraryCatalog?): QueueSourceGroup? {
    if (kind != QueueSourceKind.LIBRARY_GROUP || catalog == null) return null
    val route = reference ?: return null
    return when (route.substringBefore(':')) {
        // A key saved by an earlier build is read again by today's rule ([LibraryCatalog.albumByKey]).
        "album" -> catalog.albumByKey(route.removePrefix("album:"))
            ?.let(QueueSourceGroup::Album)
        "artist" -> catalog.artistByName(route.removePrefix("artist:"))
            ?.let(QueueSourceGroup::Artist)
        "genre" -> catalog.genreByName(route.removePrefix("genre:"))
            ?.let(QueueSourceGroup::Genre)
        // Whether its names are still in the library; the page itself is built off the main thread and finds the
        // nearest step that is left ([nearestGenrePage]).
        "genreartist", "genrealbum" -> GenrePlace.of(route)
            ?.takeIf { catalog.genreByName(it.genre) != null }
            ?.let(QueueSourceGroup::WithinGenre)
        // The folder list's folder, every volume's at that path; what a tapped track in the tree
        // left as its source before that source named its volume, so a saved queue may hold it.
        "folder" -> catalog.folders.firstOrNull { "folder:${it.path}" == route }
            ?.let(QueueSourceGroup::Folder)
        // Only whether the folder is there: this runs in a tap, and the tree itself (a sort of the whole library)
        // is built with the page, off the main thread ([folderNode]).
        "foldertree" -> route.removePrefix(FOLDER_TREE_ROUTE_PREFIX)
            .takeIf { FolderTree.holdsFolder(catalog.songs, it) }
            ?.let(QueueSourceGroup::FolderBranch)
        "foldertracks" -> route.removePrefix(FOLDER_TRACKS_ROUTE_PREFIX)
            .takeIf { FolderTree.holdsTracksIn(catalog.songs, it) }
            ?.let(QueueSourceGroup::FolderTracks)
        else -> null
    }
}

/**
 * The folder [resolveGroup] found under [key], from the tree of [catalog]'s songs built off the main thread. The
 * library can change between the tap and this: the open is then given up, as any open a newer state overtakes is.
 */
internal suspend fun folderNode(
    key: String,
    catalog: LibraryCatalog?,
    folderTrackOrder: Comparator<TrackDescriptor> = currentFolderTrackOrder(),
): FolderNode = withContext(Dispatchers.Default) {
    catalog?.let { FolderTree.build(it.songs, folderTrackOrder).node(key) }
} ?: throw CancellationException("The folder is no longer in the library")
