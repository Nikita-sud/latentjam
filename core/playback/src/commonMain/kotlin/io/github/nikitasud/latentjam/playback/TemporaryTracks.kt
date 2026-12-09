/*
 * Copyright (c) 2026 LatentJam Project
 * SPDX-License-Identifier: Apache-2.0
 */
package io.github.nikitasud.latentjam.playback

import io.github.nikitasud.latentjam.smart.TrackId

/**
 * The id prefix of a temporary track: a file another app opened in LatentJam ("Open with") that is not in the
 * library. It plays from the app's own copy of the file and is a guest of the player only: it writes no listening
 * history, feeds no SMART plan or personal signal, and nothing of the library (favourites, playlists, hiding, tags,
 * the map) can name it. Library ids are MediaStore numbers or identity keys and never take this form.
 */
public const val TEMPORARY_TRACK_ID_PREFIX: String = "ext:"

/** Whether [id] names a temporary track (see [TEMPORARY_TRACK_ID_PREFIX]). */
public fun isTemporaryTrackId(id: String): Boolean = id.startsWith(TEMPORARY_TRACK_ID_PREFIX)

/** Whether this id names a temporary track (see [TEMPORARY_TRACK_ID_PREFIX]). */
public val TrackId.isTemporary: Boolean get() = isTemporaryTrackId(value)

/** The id of the temporary track whose bytes hash to [contentHash], so the same file opened again keeps its id. */
public fun temporaryTrackId(contentHash: String): TrackId = TrackId(TEMPORARY_TRACK_ID_PREFIX + contentHash)
