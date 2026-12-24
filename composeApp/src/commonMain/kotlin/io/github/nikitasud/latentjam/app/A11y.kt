/*
 * Copyright (c) 2026 LatentJam Project
 * SPDX-License-Identifier: Apache-2.0
 */
package io.github.nikitasud.latentjam.app

import androidx.compose.ui.Modifier
import androidx.compose.ui.semantics.LiveRegionMode
import androidx.compose.ui.semantics.contentDescription
import androidx.compose.ui.semantics.heading
import androidx.compose.ui.semantics.liveRegion
import androidx.compose.ui.semantics.semantics
import androidx.compose.ui.semantics.stateDescription
import androidx.compose.ui.semantics.toggleableState
import androidx.compose.ui.state.ToggleableState

/*
 * What a screen reader is told, for the places that only showed it. Each of these changes nothing a sighted
 * listener sees.
 */

/**
 * Spoken when it appears or changes. An error line under a field, or a count that follows what is typed, is
 * otherwise only seen: Save was pressed, or found disabled, and nothing was said.
 */
internal fun Modifier.announced(): Modifier = semantics { liveRegion = LiveRegionMode.Polite }

/** A section's title: what "next heading" stops at, so a long page is not read row by row to cross it. */
internal fun Modifier.asHeading(): Modifier = semantics { heading() }

/** A label and its value, read together instead of at two swipes each. */
internal fun Modifier.readAsOne(): Modifier = semantics(mergeDescendants = true) {}

/** A control's name and, where it has one, the value it stands at: a slider is else "slider, 42 percent". */
internal fun Modifier.named(name: String, state: String? = null): Modifier = semantics {
    contentDescription = name
    if (state != null) stateDescription = state
}

/** A menu row that switches something on and off, and shows which only by a tick at its end. */
internal fun Modifier.toggled(on: Boolean): Modifier = semantics { toggleableState = ToggleableState(on) }

/** The value a control stands at, or the state a row is in, in words. */
internal fun Modifier.stated(state: String?): Modifier = if (state == null) this else semantics { stateDescription = state }
