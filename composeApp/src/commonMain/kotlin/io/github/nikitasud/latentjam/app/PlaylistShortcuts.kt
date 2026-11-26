/*
 * Copyright (c) 2026 LatentJam Project
 * SPDX-License-Identifier: Apache-2.0
 */
package io.github.nikitasud.latentjam.app

import androidx.compose.runtime.Composable
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.ui.platform.LocalLayoutDirection
import io.github.nikitasud.latentjam.app.generated.resources.Res
import io.github.nikitasud.latentjam.app.generated.resources.snack_playlist_deleted
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.flow.MutableStateFlow
import kotlinx.coroutines.withContext
import org.jetbrains.compose.resources.getString

/**
 * Home-screen shortcuts to a user playlist (issue #32). Android pins one through the launcher's own
 * "add to home screen" sheet; iOS has no such API for an app, so the menu item is not offered there.
 *
 * A tap on the shortcut opens the playlist's page; it never starts playback by itself.
 */
internal expect fun playlistShortcutsSupported(): Boolean

/**
 * Asks the launcher to pin a shortcut for the playlist. [coverUri] is the cover the playlist row
 * shows; without one (or when it cannot be read) the app icon is used. Returns false when the
 * launcher refused the request outright; the launcher's own sheet may still be declined later.
 */
internal expect suspend fun pinPlaylistShortcut(playlistId: String, name: String, coverUri: String?): Boolean

/** A renamed playlist's pinned shortcut carries the new name. No-op when none was pinned. */
internal expect fun renamePlaylistShortcut(playlistId: String, name: String)

/** A deleted playlist's pinned shortcut is greyed out by the launcher instead of opening nothing. */
internal expect fun disablePlaylistShortcut(playlistId: String, message: String)

/** The deletion was undone: the pinned shortcut opens its playlist again. No-op when none was pinned. */
internal expect fun enablePlaylistShortcut(playlistId: String)

/** A shortcut tap waiting for the UI: the id of the playlist to open, consumed once. */
internal object PlaylistShortcutRequests {
    val pending = MutableStateFlow<String?>(null)
}

/** The shortcut id for a playlist: stable across renames, so a later pin replaces the earlier one. */
internal fun playlistShortcutId(playlistId: String): String = "playlist-$playlistId"

/** A shortcut the launcher has pinned for a playlist: whose it is, what it is called, and whether it opens. */
internal data class PinnedPlaylistShortcut(val playlistId: String, val label: String, val enabled: Boolean)

/** The shortcuts pinned for playlists, as the launcher holds them now; none where there are no such shortcuts. */
internal expect fun pinnedPlaylistShortcuts(): List<PinnedPlaylistShortcut>

/** What brings pinned shortcuts in line with the playlists that exist: see [playlistShortcutChanges]. */
internal data class PlaylistShortcutChanges(
    val disable: List<PinnedPlaylistShortcut> = emptyList(),
    val enable: List<String> = emptyList(),
    val rename: Map<String, String> = emptyMap(),
)

/**
 * The changes [pinned] need so that each says what is true of [playlists] (ids to names): a shortcut whose
 * playlist is gone is greyed out, one whose playlist is back opens again, and one whose playlist has another name
 * carries it. Deleting, restoring and renaming a playlist in the app each tell the launcher themselves; a restored
 * backup changes the playlists wholesale and told it nothing, so an icon stayed greyed for a playlist that was
 * back, or live under the old name of one that was gone.
 */
internal fun playlistShortcutChanges(
    pinned: List<PinnedPlaylistShortcut>,
    playlists: Map<String, String>,
): PlaylistShortcutChanges {
    val disable = ArrayList<PinnedPlaylistShortcut>()
    val enable = ArrayList<String>()
    val rename = LinkedHashMap<String, String>()
    for (shortcut in pinned) {
        val name = playlists[shortcut.playlistId]
        when {
            name == null -> if (shortcut.enabled) disable += shortcut
            else -> {
                if (!shortcut.enabled) enable += shortcut.playlistId
                if (shortcut.label != name) rename[shortcut.playlistId] = name
            }
        }
    }
    return PlaylistShortcutChanges(disable, enable, rename)
}

/**
 * Keeps the pinned shortcuts true to the playlists, whatever changed them. Not before the playlists were read:
 * an empty list that is only "not loaded yet" would grey out every shortcut.
 */
@Composable
internal fun PlaylistShortcutsSync(playlistsState: PlaylistsState) {
    val layoutDirection = LocalLayoutDirection.current
    val playlists = playlistsState.playlists
    val read = playlistsState.playlistsAvailableForSourceRestore
    LaunchedEffect(playlists, read) {
        if (!read || !playlistShortcutsSupported()) return@LaunchedEffect
        val pinned = withContext(Dispatchers.Default) { pinnedPlaylistShortcuts() }
        if (pinned.isEmpty()) return@LaunchedEffect
        val changes = playlistShortcutChanges(pinned, playlists.associate { it.id to it.name })
        for (gone in changes.disable) {
            disablePlaylistShortcut(
                gone.playlistId,
                getString(Res.string.snack_playlist_deleted, bidiWrap(gone.label, layoutDirection)),
            )
        }
        changes.enable.forEach(::enablePlaylistShortcut)
        for ((id, name) in changes.rename) renamePlaylistShortcut(id, name)
    }
}
