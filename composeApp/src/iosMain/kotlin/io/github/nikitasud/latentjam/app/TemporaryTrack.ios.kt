/*
 * Copyright (c) 2026 LatentJam Project
 * SPDX-License-Identifier: Apache-2.0
 */
package io.github.nikitasud.latentjam.app

import io.github.nikitasud.latentjam.smart.TrackDescriptor

// No app opens a file in LatentJam on iOS, so there is never a temporary track to restore or to add.
internal actual suspend fun savedTemporaryTrack(id: String): TrackDescriptor? = null

internal actual suspend fun addTemporaryTrackToLibrary(track: TrackDescriptor): Boolean = false

internal actual suspend fun temporaryTrackStarted(track: TrackDescriptor) = Unit

internal actual suspend fun temporaryTracksLeftTheQueue() = Unit

internal actual fun temporaryOpenSuperseded(exceptUri: String?) = Unit

internal actual suspend fun temporaryTrackNotPlayed(track: TrackDescriptor) = Unit

internal actual suspend fun temporaryCopiesAtLaunch(named: Set<String>) = Unit
