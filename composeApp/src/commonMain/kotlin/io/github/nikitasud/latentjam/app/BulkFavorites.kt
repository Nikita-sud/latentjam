/*
 * Copyright (c) 2026 LatentJam Project
 * SPDX-License-Identifier: Apache-2.0
 */
package io.github.nikitasud.latentjam.app

import androidx.compose.foundation.clickable
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.heightIn
import androidx.compose.foundation.layout.navigationBarsPadding
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.rememberScrollState
import androidx.compose.foundation.verticalScroll
import androidx.compose.material.icons.Icons
import androidx.compose.material.icons.automirrored.outlined.PlaylistAdd
import androidx.compose.material.icons.outlined.FavoriteBorder
import androidx.compose.material3.ExperimentalMaterial3Api
import androidx.compose.material3.Icon
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.SnackbarHostState
import androidx.compose.material3.SnackbarResult
import androidx.compose.material3.Text
import androidx.compose.material3.rememberModalBottomSheetState
import androidx.compose.runtime.Composable
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.rememberCoroutineScope
import androidx.compose.runtime.setValue
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.graphics.vector.ImageVector
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.unit.dp
import io.github.nikitasud.latentjam.app.generated.resources.Res
import io.github.nikitasud.latentjam.app.generated.resources.action_add_favorite
import io.github.nikitasud.latentjam.app.generated.resources.action_undo
import io.github.nikitasud.latentjam.app.generated.resources.m3u_import_found
import io.github.nikitasud.latentjam.app.generated.resources.m3u_import_playlists
import io.github.nikitasud.latentjam.app.generated.resources.m3u_import_skipped_files
import io.github.nikitasud.latentjam.app.generated.resources.playlist_imported_name
import io.github.nikitasud.latentjam.app.generated.resources.playlist_new
import io.github.nikitasud.latentjam.app.generated.resources.playlist_new_count
import io.github.nikitasud.latentjam.app.generated.resources.settings_library_manage_failed
import io.github.nikitasud.latentjam.app.generated.resources.snack_favorites_added
import io.github.nikitasud.latentjam.app.generated.resources.snack_favorites_already
import io.github.nikitasud.latentjam.app.generated.resources.snack_favorites_removed
import io.github.nikitasud.latentjam.history.Favorites
import io.github.nikitasud.latentjam.history.FavoritesChange
import io.github.nikitasud.latentjam.library.AutoPlaylist
import io.github.nikitasud.latentjam.library.AutoPlaylistKind
import io.github.nikitasud.latentjam.smart.TrackDescriptor
import io.github.nikitasud.latentjam.smart.TrackId
import io.github.nikitasud.latentjam.smart.associateById
import kotlinx.coroutines.CancellationException
import org.jetbrains.compose.resources.getPluralString
import org.jetbrains.compose.resources.getString
import org.jetbrains.compose.resources.pluralStringResource
import org.jetbrains.compose.resources.stringResource

/** What the selection bar's heart does: hearts the rest of a selection, or un-hearts all of it. */
internal enum class SelectionFavoriteAction { ADD, REMOVE }

/** Whether any of [tracks] is not a favourite yet: whether "add to favourites" would change anything. */
internal fun anyNotFavorite(tracks: List<TrackDescriptor>, favorites: List<TrackId>): Boolean {
    if (tracks.isEmpty()) return false
    val hearted = favorites.toHashSet()
    return tracks.any { it.id !in hearted }
}

/**
 * Remove only when every selected track already is a favourite, the one selection adding would
 * leave unchanged. A mixed selection hearts the ones still missing, like the playlist menu's
 * "Add all to favorites": a heart on a selection never takes a heart away by surprise.
 */
internal fun selectionFavoriteAction(
    selected: List<TrackDescriptor>,
    favorites: List<TrackId>,
): SelectionFavoriteAction =
    if (selected.isNotEmpty() && !anyNotFavorite(selected, favorites)) {
        SelectionFavoriteAction.REMOVE
    } else {
        SelectionFavoriteAction.ADD
    }

/** One bulk heart edit, one durable write; [ids] in the order the listener saw them. */
internal suspend fun Favorites.applyBulk(
    action: SelectionFavoriteAction,
    ids: List<TrackId>,
): FavoritesChange = when (action) {
    SelectionFavoriteAction.ADD -> addAll(ids)
    SelectionFavoriteAction.REMOVE -> removeAll(ids)
}

/**
 * Puts the list from before [change] back exactly. Refused (false) once anything newer changed the
 * hearts: restoring then would silently undo that newer heart as well. [before] is that list as it
 * reads now, with a copy merged away since as the track it went into ([withMergedCopies]).
 */
internal suspend fun Favorites.undoBulk(
    change: FavoritesChange,
    before: List<TrackId> = change.before,
): Boolean = change.changed && replaceIfUnchanged(expected = change.after, replacement = before)

/** How many of the distinct [ids] were already among the favorites ([before]) when hearted again. */
internal fun alreadyFavoriteCount(ids: List<TrackId>, before: List<TrackId>): Int {
    val hearted = before.toSet()
    return ids.distinct().count { it in hearted }
}

/**
 * A bulk heart edit with its feedback: the write, a snackbar saying how many tracks it changed,
 * and Undo for an edit that changed anything. [onPublished] gets every list the store settles on —
 * the edit's, then the restored one — so hearts, Favorites and the auto lists follow at once, the
 * same way a single heart's reload makes them.
 *
 * @return false when the write failed; the hearts are then exactly as they were.
 */
internal suspend fun runBulkFavoriteEdit(
    favorites: Favorites,
    action: SelectionFavoriteAction,
    ids: List<TrackId>,
    snackbar: SnackbarHostState,
    /** Told of a failed write before its snackbar is shown, which stays for seconds. */
    onFailed: () -> Unit = {},
    onPublished: (List<TrackId>) -> Unit,
): Boolean {
    val change = try {
        favorites.applyBulk(action, ids)
    } catch (cancelled: CancellationException) {
        throw cancelled
    } catch (failure: Throwable) {
        println("Favorites: could not edit in bulk: $failure")
        onFailed()
        snackbar.showSnackbar(getString(Res.string.settings_library_manage_failed))
        return false
    }
    onPublished(change.after)
    val message = when (action) {
        SelectionFavoriteAction.ADD -> {
            val added = getPluralString(Res.plurals.snack_favorites_added, change.addedCount, change.addedCount)
            // Re-importing a list that is partly hearted already would otherwise read as lost tracks.
            val already = alreadyFavoriteCount(ids, change.before)
            if (already == 0) {
                added
            } else {
                added + " · " + getPluralString(Res.plurals.snack_favorites_already, already, already)
            }
        }
        SelectionFavoriteAction.REMOVE ->
            getPluralString(Res.plurals.snack_favorites_removed, change.removedCount, change.removedCount)
    }
    val result = snackbar.showUndo(
        message = message,
        actionLabel = if (change.changed) getString(Res.string.action_undo) else null,
        withDismissAction = change.changed,
    )
    if (result != SnackbarResult.ActionPerformed) return true
    val merges = DuplicateMerges.read(AppGraph.settings)
    val before = change.before.withMergedCopies { merges.survivorOf(it) }
    val restored = try {
        favorites.undoBulk(change, before)
    } catch (cancelled: CancellationException) {
        throw cancelled
    } catch (failure: Throwable) {
        println("Favorites: could not undo a bulk edit: $failure")
        false
    }
    if (restored) {
        onPublished(before)
    } else {
        snackbar.showSnackbar(getString(Res.string.settings_library_manage_failed))
    }
    return true
}

/**
 * The open Favorites page once the hearts changed, or null when it needs nothing: another page is
 * open, or it already shows [hearted]. The page lists the hearts, so a track un-hearted while it is
 * open leaves it and a newly hearted one joins at the top — as a playlist's page follows an edit —
 * instead of showing a list the hearts no longer match until it is opened again.
 *
 * The page shows the hearts in its chosen order ([inOrder]), so that is what is compared: a page
 * sorted by title must not be rebuilt each time a play count or the clock changes the auto lists.
 * A page sorted by plays ([byPlays]) keeps its order while the hearts stay the same, as a playlist's
 * page does: re-sorting on every listen would move the song just heard and part the page from its queue.
 */
internal fun CollectionSelection.followingFavorites(
    hearted: List<TrackDescriptor>,
    byPlays: Boolean = false,
    inOrder: (CollectionSelection) -> CollectionSelection = { it },
): CollectionSelection? {
    if (routeId != FAVORITES_ROUTE_ID) return null
    if (byPlays && hearted.size == tracks.size && hearted.mapTo(HashSet()) { it.id } == tracks.mapTo(HashSet()) { it.id }) {
        return withFreshTracks(hearted.associateById()).takeIf { it.tracks != tracks }
    }
    val followed = inOrder(
        copy(
            tracks = hearted,
            artworkUri = hearted.firstNotNullOfOrNull { it.artworkUri },
        ),
    )
    return followed.takeIf { it.tracks != tracks }
}

/**
 * Keeps an open user playlist page synchronized when its durable membership or resolved library
 * descriptors change underneath it (e.g. duplicate merge superseding a track ID or background reload).
 */
internal fun CollectionSelection.followingPlaylist(
    playlist: io.github.nikitasud.latentjam.library.Playlist,
    resolved: List<TrackDescriptor>,
    customArtworkUri: String?,
    byPlays: Boolean = false,
    inOrder: (CollectionSelection) -> CollectionSelection = { it },
): CollectionSelection? {
    if (playlistId != playlist.id) return null
    val nextArtwork = customArtworkUri ?: resolved.firstNotNullOfOrNull { it.artworkUri }
    if (byPlays &&
        playlist.name == title &&
        nextArtwork == artworkUri &&
        resolved.size == tracks.size &&
        resolved.groupingBy { it.id }.eachCount() == tracks.groupingBy { it.id }.eachCount() &&
        resolved.toSet() == tracks.toSet()
    ) {
        return null
    }
    val followed = inOrder(
        copy(
            title = playlist.name,
            tracks = resolved,
            artworkUri = nextArtwork,
        ),
    )
    return followed.takeIf { it.tracks != tracks || it.title != title || it.artworkUri != artworkUri }
}

/**
 * The hearts as the Favorites list keeps them, newest first and each a track on this device: what
 * "Export as M3U" writes. Read from the auto playlist rather than the open page, so the file keeps
 * that order whatever order the page happens to show.
 */
internal fun List<AutoPlaylist>.favoriteTracks(): List<TrackDescriptor> =
    firstOrNull { it.kind == AutoPlaylistKind.FAVORITES }?.tracks.orEmpty()

/**
 * One or more playlist files, read and matched against the library, waiting for the listener to
 * say where they go: a new playlist per file, or Favorites. [matched] keeps the files' order, each
 * track once.
 */
internal class M3uImportOffer(
    /** The files read and matched against the library (see [importM3u]), in the order picked. */
    val imports: List<M3uImport>,
    /** Picked files left out: unreadable, not text, past the selection's size bound, or without rows. */
    val skippedFiles: Int = 0,
) {
    constructor(import: M3uImport) : this(listOf(import))

    init {
        require(imports.isNotEmpty()) { "An import offer needs a file" }
    }

    /** Whether the listener picked one file, which keeps the single-playlist wording. */
    val isSingleFile: Boolean get() = imports.size == 1

    /** One file's own name (see [M3uImport.name]); null for several files or a file without one. */
    val name: String? get() = imports.singleOrNull()?.name

    /** The files that become playlists: a file none of whose rows was found makes none. */
    val playlists: List<M3uImport> get() = imports.filter { it.tracks.isNotEmpty() }

    /** Track rows in the files, matched or not. */
    val entryCount: Int get() = imports.sumOf { it.entryCount }

    /** The rows that found their track. */
    val matchedEntryCount: Int get() = imports.sumOf { it.matchedEntryCount }

    /** The found tracks in the files' order, each once, even when two files share it. */
    val matched: List<TrackDescriptor> get() = imports.flatMap { it.tracks }.distinctBy { it.id }

    /** What Favorites receives: the matched tracks in the file's order, which heads the list. */
    val favoriteIds: List<TrackId> get() = matched.map { it.id }
}

/**
 * Where an imported playlist file goes. Raised after the file is read, so it can say how much of it
 * was found on this device before anything is written.
 */
@OptIn(ExperimentalMaterial3Api::class)
@Composable
internal fun M3uImportTargetSheet(
    offer: M3uImportOffer,
    onNewPlaylist: () -> Unit,
    onFavorites: () -> Unit,
    onDismiss: () -> Unit,
) {
    val sheetState = rememberModalBottomSheetState()
    val scope = rememberCoroutineScope()
    val reduceMotion = rememberReduceMotion()
    var dismissalInFlight by remember { mutableStateOf(false) }

    // The choice runs at once and the sheet leaves after it: an interrupted hide must not lose it.
    fun dismissWhile(action: () -> Unit) {
        if (dismissalInFlight) return
        dismissalInFlight = true
        action()
        if (reduceMotion) {
            onDismiss()
        } else {
            scope.hideSheetThen(sheetState::hide) { onDismiss() }
        }
    }

    AppModalSheet(
        onDismissRequest = { if (!dismissalInFlight) onDismiss() },
        sheetState = sheetState,
        sheetGesturesEnabled = !dismissalInFlight,
    ) {
        Column(modifier = Modifier.verticalScroll(rememberScrollState()).navigationBarsPadding().padding(bottom = 8.dp)) {
            Text(
                text = if (offer.isSingleFile) {
                    offer.name ?: stringResource(Res.string.playlist_imported_name)
                } else {
                    pluralStringResource(Res.plurals.m3u_import_playlists, offer.imports.size, offer.imports.size)
                },
                style = MaterialTheme.typography.titleMedium,
                maxLines = 2,
                overflow = TextOverflow.Ellipsis,
                modifier = Modifier.padding(horizontal = 24.dp),
            )
            val found = pluralStringResource(
                Res.plurals.m3u_import_found,
                offer.entryCount,
                offer.matchedEntryCount,
                offer.entryCount,
            )
            Text(
                // Files left out of a multi-select are said here, before anything is written.
                text = if (offer.skippedFiles > 0) {
                    found + " · " +
                        pluralStringResource(Res.plurals.m3u_import_skipped_files, offer.skippedFiles, offer.skippedFiles)
                } else {
                    found
                },
                style = MaterialTheme.typography.bodyMedium,
                color = MaterialTheme.colorScheme.onSurfaceVariant,
                modifier = Modifier.padding(start = 24.dp, end = 24.dp, top = 4.dp, bottom = 12.dp),
            )
            ImportTargetRow(
                icon = Icons.AutoMirrored.Outlined.PlaylistAdd,
                label = if (offer.isSingleFile) {
                    stringResource(Res.string.playlist_new)
                } else {
                    pluralStringResource(Res.plurals.playlist_new_count, offer.playlists.size, offer.playlists.size)
                },
            ) { dismissWhile(onNewPlaylist) }
            ImportTargetRow(
                icon = Icons.Outlined.FavoriteBorder,
                label = stringResource(Res.string.action_add_favorite),
            ) { dismissWhile(onFavorites) }
        }
    }
}

@Composable
private fun ImportTargetRow(icon: ImageVector, label: String, onClick: () -> Unit) {
    Row(
        modifier = Modifier
            .fillMaxWidth()
            .heightIn(min = 48.dp)
            .clickable(onClick = onClick)
            .padding(horizontal = 24.dp, vertical = 14.dp),
        verticalAlignment = Alignment.CenterVertically,
        horizontalArrangement = Arrangement.spacedBy(20.dp),
    ) {
        Icon(
            imageVector = icon,
            contentDescription = null,
            tint = MaterialTheme.colorScheme.onSurfaceVariant,
            modifier = Modifier.size(22.dp),
        )
        Text(text = label, style = MaterialTheme.typography.bodyLarge)
    }
}
