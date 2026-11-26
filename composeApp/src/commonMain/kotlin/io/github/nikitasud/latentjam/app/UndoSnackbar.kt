/*
 * Copyright (c) 2026 LatentJam Project
 * SPDX-License-Identifier: Apache-2.0
 */
package io.github.nikitasud.latentjam.app

import androidx.compose.material3.SnackbarDuration
import androidx.compose.material3.SnackbarHostState
import androidx.compose.material3.SnackbarResult
import androidx.compose.material3.SnackbarVisuals
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableIntStateOf
import androidx.compose.runtime.setValue
import androidx.compose.runtime.snapshotFlow
import kotlinx.coroutines.coroutineScope
import kotlinx.coroutines.flow.first
import kotlinx.coroutines.launch

/**
 * A snackbar that offers Undo, which the next such snackbar replaces.
 *
 * A snackbar with an action stays until it is answered, and the ones shown after it wait their turn behind it.
 * After two removals in a row the Undo on screen was therefore the first one's, with the second's hidden behind
 * it: tapped, it tried to restore a list that the second removal had already changed, was refused, and gave way
 * to an identical-looking snackbar. With the newest always on screen, Undo undoes what was just done; the older
 * edit is past undoing, as everywhere a second action follows a first.
 *
 * With no [actionLabel] there is nothing to undo, and this is an ordinary snackbar that waits its turn.
 */
internal suspend fun SnackbarHostState.showUndo(
    message: String,
    actionLabel: String?,
    withDismissAction: Boolean = false,
): SnackbarResult {
    if (actionLabel == null) return showSnackbar(message = message, withDismissAction = withDismissAction)
    val mine = ++latestUndo
    val visuals = UndoVisuals(message, actionLabel, withDismissAction)
    return coroutineScope {
        // Leaves as soon as a newer one was asked for: at once when it is on screen then, and the moment it
        // would come up when it was still waiting behind another.
        val superseded = launch {
            snapshotFlow { latestUndo != mine && currentSnackbarData?.visuals === visuals }.first { it }
            currentSnackbarData?.dismiss()
        }
        try {
            showSnackbar(visuals)
        } finally {
            superseded.cancel()
        }
    }
}

/** Counts the Undo snackbars asked for, on whichever host: the latest is the one that may stay. */
private var latestUndo by mutableIntStateOf(0)

private class UndoVisuals(
    override val message: String,
    override val actionLabel: String,
    override val withDismissAction: Boolean,
) : SnackbarVisuals {
    override val duration: SnackbarDuration = SnackbarDuration.Indefinite
}
