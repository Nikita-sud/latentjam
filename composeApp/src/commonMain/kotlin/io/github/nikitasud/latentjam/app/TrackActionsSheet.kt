/*
 * Copyright (c) 2026 LatentJam Project
 * SPDX-License-Identifier: Apache-2.0
 */
package io.github.nikitasud.latentjam.app

import androidx.compose.foundation.clickable
import androidx.compose.foundation.rememberScrollState
import androidx.compose.foundation.verticalScroll
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.PaddingValues
import androidx.compose.foundation.layout.WindowInsets
import androidx.compose.foundation.layout.WindowInsetsSides
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.heightIn
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.layout.navigationBarsPadding
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.only
import androidx.compose.foundation.layout.safeDrawing
import androidx.compose.foundation.layout.windowInsetsPadding
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.material.icons.Icons
import androidx.compose.material.icons.automirrored.outlined.PlaylistAdd
import androidx.compose.material.icons.outlined.Album
import androidx.compose.material.icons.outlined.Bedtime
import androidx.compose.material.icons.outlined.Block
import androidx.compose.material.icons.outlined.DeleteOutline
import androidx.compose.material.icons.outlined.Info
import androidx.compose.material.icons.outlined.LibraryAdd
import androidx.compose.material.icons.outlined.Map
import androidx.compose.material.icons.outlined.PersonOff
import androidx.compose.material.icons.outlined.PersonOutline
import androidx.compose.material.icons.outlined.PlaylistRemove
import androidx.compose.material.icons.outlined.Share
import androidx.compose.material.icons.outlined.VisibilityOff
import androidx.compose.material.icons.rounded.Favorite
import androidx.compose.material.icons.rounded.FavoriteBorder
import androidx.compose.material.icons.rounded.PlayArrow
import androidx.compose.material3.ExperimentalMaterial3Api
import androidx.compose.material3.Icon
import androidx.compose.material3.IconButton
import androidx.compose.material3.FilledIconButton
import androidx.compose.material3.OutlinedButton
import androidx.compose.material3.ButtonDefaults
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.Text
import androidx.compose.material3.TextButton
import androidx.compose.material3.rememberModalBottomSheetState
import androidx.compose.runtime.Composable
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.rememberCoroutineScope
import androidx.compose.runtime.setValue
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.graphics.vector.ImageVector
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.unit.dp
import io.github.nikitasud.latentjam.app.generated.resources.Res
import io.github.nikitasud.latentjam.app.generated.resources.action_add_favorite
import io.github.nikitasud.latentjam.app.generated.resources.action_add_to_library
import io.github.nikitasud.latentjam.app.generated.resources.action_add_to_playlist
import io.github.nikitasud.latentjam.app.generated.resources.temporary_track_note
import io.github.nikitasud.latentjam.app.generated.resources.action_remove_favorite
import io.github.nikitasud.latentjam.app.generated.resources.action_show_on_map
import io.github.nikitasud.latentjam.app.generated.resources.action_add_to_queue
import io.github.nikitasud.latentjam.app.generated.resources.action_cancel
import io.github.nikitasud.latentjam.app.generated.resources.action_delete
import io.github.nikitasud.latentjam.app.generated.resources.action_delete_from_device
import io.github.nikitasud.latentjam.app.generated.resources.action_go_to_album
import io.github.nikitasud.latentjam.app.generated.resources.action_go_to_artist
import io.github.nikitasud.latentjam.app.generated.resources.action_information
import io.github.nikitasud.latentjam.app.generated.resources.sleep_timer
import io.github.nikitasud.latentjam.app.generated.resources.sleep_timer_active_end_of_track
import io.github.nikitasud.latentjam.app.generated.resources.sleep_timer_active_minutes
import io.github.nikitasud.latentjam.app.generated.resources.action_exclude_artist_from_smart
import io.github.nikitasud.latentjam.app.generated.resources.action_exclude_track_from_smart
import io.github.nikitasud.latentjam.app.generated.resources.action_include_artist_in_smart
import io.github.nikitasud.latentjam.app.generated.resources.action_include_track_in_smart
import io.github.nikitasud.latentjam.app.generated.resources.action_play
import io.github.nikitasud.latentjam.app.generated.resources.action_play_next
import io.github.nikitasud.latentjam.app.generated.resources.action_share
import io.github.nikitasud.latentjam.app.generated.resources.action_remove_from_playlist
import io.github.nikitasud.latentjam.app.generated.resources.action_remove_from_latentjam
import io.github.nikitasud.latentjam.app.generated.resources.dialog_delete_track_message
import io.github.nikitasud.latentjam.app.generated.resources.dialog_delete_track_message_generic
import io.github.nikitasud.latentjam.app.generated.resources.dialog_delete_track_title
import io.github.nikitasud.latentjam.app.generated.resources.dialog_delete_tracks_message
import io.github.nikitasud.latentjam.app.generated.resources.dialog_delete_tracks_title
import io.github.nikitasud.latentjam.app.generated.resources.count_tracks
import io.github.nikitasud.latentjam.app.generated.resources.track_unknown_artist
import io.github.nikitasud.latentjam.app.generated.resources.track_untitled
import io.github.nikitasud.latentjam.playback.SleepTimerState
import io.github.nikitasud.latentjam.smart.TrackDescriptor
import kotlinx.coroutines.CoroutineScope
import org.jetbrains.compose.resources.stringResource
import org.jetbrains.compose.resources.pluralStringResource

/**
 * Closes a sheet whose dismissal carries a choice, then reports the outcome to the sheet's owner:
 * [onDismiss] always runs, [action] only when the hide ran to its end.
 *
 * Back or a scrim tap during the closing animation makes Material3 start a hide of its own, which
 * cancels this one. The owner has to hear about that anyway — a hidden sheet left composed swallows
 * every touch until the process dies — but the same gesture is the listener withdrawing the choice,
 * so the action it was carrying is dropped. ArtistChooserSheet reads Back the same way, and the
 * sheets that close themselves after a tap (the track menu, a world, add-to-playlist, a multi-
 * selection) all close through here.
 *
 * Actions that are the tap's own effect rather than a handoff — transport, favourites, local state
 * — close through `dismissWhile` instead: they are confirmed by the tap alone.
 */
internal fun CoroutineScope.hideSheetThenConfirmed(
    hide: suspend () -> Unit,
    onDismiss: () -> Unit,
    action: () -> Unit,
) {
    hideSheetThen(hide) { completed ->
        onDismiss()
        if (completed) action()
    }
}

/**
 * Track actions, raised from the bottom rather than dropped from the row —
 * the sheet has room for a header (artwork, title, artist) that confirms
 * which track the actions apply to, and its targets sit in the thumb zone.
 */
@OptIn(ExperimentalMaterial3Api::class)
@Composable
internal fun TrackActionsSheet(
    track: TrackDescriptor,
    onPlay: () -> Unit,
    onPlayNext: () -> Unit,
    onAddToQueue: () -> Unit,
    onAddToPlaylist: () -> Unit,
    isFavorite: Boolean,
    onToggleFavorite: () -> Unit,
    /** Non-null only when the sheet was raised from inside a user playlist's own track list. */
    onRemoveFromPlaylist: (() -> Unit)?,
    onGoToAlbum: (() -> Unit)?,
    onGoToArtist: (() -> Unit)?,
    /** Non-null only when the Map has actually drawn this track's dot. */
    onShowOnMap: (() -> Unit)? = null,
    onInfo: () -> Unit,
    /** Present only from the full player, which is where a listener reaches for it. */
    onSleepTimer: (() -> Unit)? = null,
    sleepTimerState: SleepTimerState? = null,
    isTrackExcludedFromSmart: Boolean,
    isArtistExcludedFromSmart: Boolean,
    onToggleTrackSmartExclusion: () -> Unit,
    onToggleArtistSmartExclusion: (() -> Unit)?,
    onHide: () -> Unit,
    canDelete: Boolean,
    onDelete: () -> Unit,
    onDismiss: () -> Unit,
    /** Null only when this track cannot be shared by the platform. */
    onShare: (() -> Unit)? = null,
    /** A sheet raised from here is up over this one: slide away beneath it. */
    release: Boolean = false,
    /**
     * The track is a temporary one, a file opened from another app that is not in the library ([isTemporaryTrack]):
     * nothing that names a library track is offered (favourite, playlists, SMART, hiding, deleting).
     */
    temporary: Boolean = false,
    /** Copies a temporary track's file into the library; null where that is not offered (or done already). */
    onAddToLibrary: (() -> Unit)? = null,
) {
    val sheetState = rememberModalBottomSheetState()
    val scope = rememberCoroutineScope()
    val reduceMotion = rememberReduceMotion()
    var dismissalInFlight by remember { mutableStateOf(false) }
    LaunchedEffect(release) {
        if (!release) return@LaunchedEffect
        dismissalInFlight = true
        if (reduceMotion) onDismiss() else scope.hideSheetThen(sheetState::hide) { onDismiss() }
    }

    fun dismissThen(action: () -> Unit) {
        if (dismissalInFlight) return
        dismissalInFlight = true
        if (reduceMotion) {
            // Nothing animates, so there is no window in which the choice could be withdrawn.
            onDismiss()
            action()
        } else {
            // Back or a scrim tap during the animation cancels this hide and takes the choice with
            // it: the sheet leaves either way, only an uninterrupted hide means "yes".
            scope.hideSheetThenConfirmed(sheetState::hide, onDismiss = onDismiss, action = action)
        }
    }

    fun dismissWhile(action: () -> Unit) {
        if (dismissalInFlight) return
        dismissalInFlight = true
        // Transport and local-state actions should acknowledge the tap immediately; the sheet can
        // leave in parallel. Navigation/modal handoffs continue to use dismissThen above.
        action()
        if (reduceMotion) {
            onDismiss()
        } else {
            scope.hideSheetThen(sheetState::hide) { onDismiss() }
        }
    }

    AppModalSheet(
        onDismissRequest = { dismissThen {} },
        // Keep top clearance outside the measured sheet: position-dependent content insets
        // can resize a tall menu and continuously move its expanded anchor while it settles.
        modifier = Modifier.windowInsetsPadding(WindowInsets.safeDrawing.only(WindowInsetsSides.Top)),
        contentWindowInsets = {
            WindowInsets.safeDrawing.only(WindowInsetsSides.Horizontal + WindowInsetsSides.Bottom)
        },
        sheetState = sheetState,
        sheetGesturesEnabled = !dismissalInFlight,
    ) {
        // The complete action set is taller than compact phones (and grows further with large
        // accessibility text). Let the sheet and this content negotiate nested scrolling so the
        // non-destructive visibility action and delete confirmation can never be stranded below
        // the viewport.
        Column(
            modifier = Modifier.verticalScroll(rememberScrollState()),
        ) {
            Row(
                modifier = Modifier.fillMaxWidth().padding(horizontal = 20.dp, vertical = 8.dp),
                verticalAlignment = Alignment.CenterVertically,
                horizontalArrangement = Arrangement.spacedBy(8.dp),
            ) {
                Artwork(uri = track.artworkUri, size = 56.dp, cornerRadius = 12.dp)
                Column(modifier = Modifier.weight(1f).padding(start = 4.dp)) {
                    Text(
                        text = track.title ?: stringResource(Res.string.track_untitled),
                        style = MaterialTheme.typography.titleMedium.metadata(),
                        maxLines = 1,
                        overflow = TextOverflow.Ellipsis,
                    )
                    Text(
                        text = joinBidiWrapped(
                            listOfNotNull(
                                track.artist ?: stringResource(Res.string.track_unknown_artist),
                                track.album?.takeIf { it.isNotBlank() },
                            ),
                        ),
                        style = MaterialTheme.typography.bodySmall,
                        color = MaterialTheme.colorScheme.onSurfaceVariant,
                        maxLines = 1,
                        overflow = TextOverflow.Ellipsis,
                    )
                }
                if (!temporary) IconButton(onClick = { dismissWhile(onToggleFavorite) }, modifier = Modifier.size(48.dp)) {
                    Icon(
                        imageVector = if (isFavorite) Icons.Rounded.Favorite else Icons.Rounded.FavoriteBorder,
                        contentDescription = stringResource(
                            if (isFavorite) Res.string.action_remove_favorite else Res.string.action_add_favorite,
                        ),
                        tint = MaterialTheme.colorScheme.onSurfaceVariant,
                    )
                }
                FilledIconButton(
                    onClick = { dismissWhile(onPlay) },
                    modifier = Modifier.size(48.dp),
                    colors = playButtonColors(),
                ) {
                    Icon(Icons.Rounded.PlayArrow, contentDescription = stringResource(Res.string.action_play))
                }
            }
            Row(
                modifier = Modifier.fillMaxWidth().padding(horizontal = 20.dp, vertical = 8.dp),
                horizontalArrangement = Arrangement.spacedBy(10.dp),
            ) {
                SheetPrimaryAction(stringResource(Res.string.action_play_next), Modifier.weight(1f)) {
                    dismissWhile(onPlayNext)
                }
                SheetPrimaryAction(stringResource(Res.string.action_add_to_queue), Modifier.weight(1f)) {
                    dismissWhile(onAddToQueue)
                }
            }
            AppDivider(Modifier.padding(horizontal = 20.dp, vertical = 6.dp))
            if (temporary && onAddToLibrary != null) {
                // Said where the listener looks for what to do with the song: it plays, and that is all, until it is
                // added.
                SheetAction(
                    icon = Icons.Outlined.LibraryAdd,
                    label = stringResource(Res.string.action_add_to_library),
                    supporting = stringResource(Res.string.temporary_track_note),
                ) { dismissWhile(onAddToLibrary) }
            }
            onShare?.let { share ->
                SheetAction(
                    Icons.Outlined.Share,
                    stringResource(Res.string.action_share),
                ) { dismissThen(share) }
            }
            if (!temporary) SheetAction(
                Icons.AutoMirrored.Outlined.PlaylistAdd,
                stringResource(Res.string.action_add_to_playlist),
                // This sheet stays until the chooser and its dim are up, then slides away beneath it ([release]): hidden
                // first, the dim lifted and the bare queue showed before the chooser came — "the queue collapses" (0.9.3).
            ) {
                if (!dismissalInFlight) {
                    // Handed off: no other action of this menu while the chooser comes up over it.
                    dismissalInFlight = true
                    onAddToPlaylist()
                }
            }
            onRemoveFromPlaylist?.let { removeFromPlaylist ->
                SheetAction(
                    Icons.Outlined.PlaylistRemove,
                    stringResource(Res.string.action_remove_from_playlist),
                ) { dismissWhile(removeFromPlaylist) }
            }
            onGoToAlbum?.let { goToAlbum ->
                SheetAction(
                    Icons.Outlined.Album,
                    stringResource(Res.string.action_go_to_album),
                ) { dismissThen(goToAlbum) }
            }
            onGoToArtist?.let { goToArtist ->
                SheetAction(
                    Icons.Outlined.PersonOutline,
                    stringResource(Res.string.action_go_to_artist),
                ) { dismissThen(goToArtist) }
            }
            onShowOnMap?.let { showOnMap ->
                SheetAction(
                    Icons.Outlined.Map,
                    stringResource(Res.string.action_show_on_map),
                ) { dismissThen(showOnMap) }
            }
            // A temporary track has no library entry to show; the player's cover still turns to what it has.
            if (!temporary) SheetAction(
                Icons.Outlined.Info,
                stringResource(Res.string.action_information),
            ) { dismissThen(onInfo) }
            onSleepTimer?.let { sleepTimer ->
                SheetAction(
                    icon = Icons.Outlined.Bedtime,
                    label = stringResource(Res.string.sleep_timer),
                    supporting = when (val timer = sleepTimerState) {
                        is SleepTimerState.Countdown -> stringResource(
                            Res.string.sleep_timer_active_minutes,
                            timer.remainingMinutes,
                        )
                        SleepTimerState.EndOfTrack ->
                            stringResource(Res.string.sleep_timer_active_end_of_track)
                        else -> null
                    },
                ) { dismissThen(sleepTimer) }
            }
            // A temporary track is in no part of the library these act on.
            if (temporary) return@Column
            AppDivider(Modifier.padding(horizontal = 20.dp, vertical = 6.dp))
            // An artist-level exclusion already covers every one of their tracks. Surface its
            // restore action first; a dormant track-specific rule appears after the artist returns.
            if (!isArtistExcludedFromSmart) {
                SheetAction(
                    Icons.Outlined.Block,
                    stringResource(
                        if (isTrackExcludedFromSmart) {
                            Res.string.action_include_track_in_smart
                        } else {
                            Res.string.action_exclude_track_from_smart
                        },
                    ),
                ) { dismissWhile(onToggleTrackSmartExclusion) }
            }
            onToggleArtistSmartExclusion?.let { toggleArtist ->
                SheetAction(
                    Icons.Outlined.PersonOff,
                    stringResource(
                        if (isArtistExcludedFromSmart) {
                            Res.string.action_include_artist_in_smart
                        } else {
                            Res.string.action_exclude_artist_from_smart
                        },
                    ),
                ) { dismissWhile(toggleArtist) }
            }
            AppDivider(Modifier.padding(horizontal = 20.dp, vertical = 6.dp))
            SheetAction(
                Icons.Outlined.VisibilityOff,
                stringResource(Res.string.action_remove_from_latentjam),
            ) { dismissWhile(onHide) }
            if (canDelete) {
                SheetAction(
                    icon = Icons.Outlined.DeleteOutline,
                    label = stringResource(Res.string.action_delete_from_device),
                    tint = MaterialTheme.colorScheme.error,
                ) { dismissThen(onDelete) }
            }
        }
    }
}

/** Confirmation for the one action here that cannot be undone. */
@Composable
internal fun DeleteTrackDialog(
    track: TrackDescriptor,
    onConfirm: () -> Unit,
    onDismiss: () -> Unit,
) {
    AppAlertDialog(
        onDismissRequest = onDismiss,
        title = { Text(stringResource(Res.string.dialog_delete_track_title)) },
        text = {
            val title = track.title
            DialogText(
                if (title != null) {
                    stringResource(Res.string.dialog_delete_track_message, bidiWrap(title))
                } else {
                    stringResource(Res.string.dialog_delete_track_message_generic)
                },
            )
        },
        confirmButton = {
            TextButton(onClick = onConfirm) {
                Text(
                    text = stringResource(Res.string.action_delete),
                    color = MaterialTheme.colorScheme.error,
                )
            }
        },
        dismissButton = {
            TextButton(onClick = onDismiss) { Text(stringResource(Res.string.action_cancel)) }
        },
    )
}

/**
 * A trash tap in multi-selection mode first distinguishes the reversible app-only action from
 * physical file deletion. This preserves the choice the single-track sheet already exposes.
 */
@OptIn(ExperimentalMaterial3Api::class)
@Composable
internal fun SelectionRemovalSheet(
    count: Int,
    canDeleteFromDevice: Boolean,
    onHide: () -> Unit,
    onDeleteFromDevice: () -> Unit,
    onDismiss: () -> Unit,
) {
    val sheetState = rememberModalBottomSheetState()
    val scope = rememberCoroutineScope()
    val reduceMotion = rememberReduceMotion()
    var dismissalInFlight by remember { mutableStateOf(false) }
    // The choice empties the selection while the sheet slides away: it leaves as it was, not as "0 tracks".
    val latest = remember { arrayOf(count to canDeleteFromDevice) }
    if (!dismissalInFlight) latest[0] = count to canDeleteFromDevice
    val (shownCount, offersDelete) = latest[0]

    fun dismissThen(action: () -> Unit) {
        if (dismissalInFlight) return
        dismissalInFlight = true
        if (reduceMotion) {
            // Nothing animates, so there is no window in which the choice could be withdrawn.
            onDismiss()
            action()
        } else {
            // Back or a scrim tap during the animation cancels this hide and takes the choice with
            // it: the sheet leaves either way, only an uninterrupted hide means "yes".
            scope.hideSheetThenConfirmed(sheetState::hide, onDismiss = onDismiss, action = action)
        }
    }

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
        onDismissRequest = { dismissThen {} },
        sheetState = sheetState,
        sheetGesturesEnabled = !dismissalInFlight,
    ) {
        Column(modifier = Modifier.verticalScroll(rememberScrollState()).navigationBarsPadding()) {
            Text(
                text = pluralStringResource(Res.plurals.count_tracks, shownCount, shownCount),
                style = MaterialTheme.typography.titleMedium,
                modifier = Modifier.padding(horizontal = 24.dp, vertical = 12.dp),
            )
            SheetAction(
                icon = Icons.Outlined.VisibilityOff,
                label = stringResource(Res.string.action_remove_from_latentjam),
            ) { dismissWhile(onHide) }
            if (offersDelete) {
                AppDivider(Modifier.padding(horizontal = 20.dp, vertical = 8.dp))
                SheetAction(
                    icon = Icons.Outlined.DeleteOutline,
                    label = stringResource(Res.string.action_delete_from_device),
                    tint = MaterialTheme.colorScheme.error,
                ) { dismissThen(onDeleteFromDevice) }
            }
        }
    }
}

/** Confirmation for deleting multiple physical files in one platform-owned operation. */
@Composable
internal fun DeleteTracksDialog(
    count: Int,
    onConfirm: () -> Unit,
    onDismiss: () -> Unit,
) {
    AppAlertDialog(
        onDismissRequest = onDismiss,
        title = { Text(pluralStringResource(Res.plurals.dialog_delete_tracks_title, count, count)) },
        text = {
            DialogText(stringResource(Res.string.dialog_delete_tracks_message, count))
        },
        confirmButton = {
            TextButton(onClick = onConfirm) {
                Text(
                    text = stringResource(Res.string.action_delete),
                    color = MaterialTheme.colorScheme.error,
                )
            }
        },
        dismissButton = {
            TextButton(onClick = onDismiss) { Text(stringResource(Res.string.action_cancel)) }
        },
    )
}

@Composable
private fun SheetPrimaryAction(label: String, modifier: Modifier = Modifier, onClick: () -> Unit) {
    OutlinedButton(
        onClick = onClick,
        modifier = modifier.heightIn(min = 48.dp),
        shape = RoundedCornerShape(24.dp.corner()),
        colors = ButtonDefaults.outlinedButtonColors(contentColor = MaterialTheme.colorScheme.onSurface),
        contentPadding = PaddingValues(horizontal = 12.dp, vertical = 8.dp),
    ) {
        Text(
            text = label,
            style = MaterialTheme.typography.labelLarge,
        )
    }
}

@Composable
private fun SheetAction(
    icon: ImageVector,
    label: String,
    tint: Color = Color.Unspecified,
    /** A second, quieter line under the label: a state the action currently has. */
    supporting: String? = null,
    onClick: () -> Unit,
) {
    Row(
        modifier = Modifier
            .fillMaxWidth()
            .heightIn(min = 48.dp)
            .clickable(onClick = onClick)
            .padding(horizontal = 20.dp, vertical = 12.dp),
        verticalAlignment = Alignment.CenterVertically,
        horizontalArrangement = Arrangement.spacedBy(20.dp),
    ) {
        Icon(
            imageVector = icon,
            contentDescription = null,
            tint = MaterialTheme.colorScheme.onSurfaceVariant,
            modifier = Modifier.size(22.dp),
        )
        Column {
            Text(
                text = label,
                style = MaterialTheme.typography.bodyLarge,
                color = if (tint == Color.Unspecified) Color.Unspecified else tint,
            )
            if (supporting != null) {
                Text(
                    text = supporting,
                    style = MaterialTheme.typography.bodySmall,
                    color = MaterialTheme.colorScheme.onSurfaceVariant,
                )
            }
        }
    }
}
