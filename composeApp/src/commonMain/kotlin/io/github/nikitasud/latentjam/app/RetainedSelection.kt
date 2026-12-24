/*
 * Copyright (c) 2026 LatentJam Project
 * SPDX-License-Identifier: Apache-2.0
 */
package io.github.nikitasud.latentjam.app

import androidx.compose.runtime.Composable
import androidx.compose.runtime.DisposableEffect
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.runtime.MutableState
import androidx.compose.runtime.SideEffect
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.rememberUpdatedState
import androidx.compose.runtime.saveable.rememberSaveable
import androidx.compose.runtime.setValue
import kotlin.random.Random

/**
 * Track selections a dialog holds while it is open. They can be the whole library (the queue offered to a new playlist,
 * "select all" handed to the tag editor), and saved instance state has room for about a megabyte for the whole
 * Activity: tens of thousands of ids in it end the process when the app leaves the screen. They are kept here, and
 * saved state holds only the key they are kept under and whether one was held; see [rememberRetainedSelection].
 *
 * The process can have several windows (a file manager opens a song in a second one), so each selection is one
 * window's own, under a key only that window's saved state knows. It goes when its window is gone for good. A window
 * the system destroyed may come back or may not, and nothing says which: of the selections without a window only the
 * newest [keptWithoutWindow] stay. Main thread only, like the compositions that use it.
 */
internal class RetainedSelectionStore(private val keptWithoutWindow: Int = 4) {
    private val held = HashMap<String, MutableState<*>>()

    /** The keys in [held] whose window is not there now, the one that left first in front. */
    private val withoutWindow = LinkedHashSet<String>()

    val size: Int get() = held.size

    operator fun get(key: String): MutableState<*>? = held[key]

    /** A window shows the selection [holder] under [key]. */
    fun enter(key: String, holder: MutableState<*>) {
        held[key] = holder
        withoutWindow -= key
    }

    /** The window of [key] is no longer there. With [keep] it may come back for its selection. */
    fun leave(key: String, keep: Boolean) {
        withoutWindow -= key
        if (!keep) {
            held -= key
            return
        }
        withoutWindow += key
        while (withoutWindow.size > keptWithoutWindow) {
            val oldest = withoutWindow.first()
            withoutWindow -= oldest
            held -= oldest
        }
    }
}

internal val retainedSelections = RetainedSelectionStore()

/**
 * Asked as a window's composition ends: whether the window is gone for good, and not merely about to be recreated (a
 * new language) or destroyed by the system while its task stays in Recents.
 */
@Composable
internal expect fun rememberWindowGoneForGood(): () -> Boolean

/** What a screen does at its start with a selection kept outside saved state; see [retainedSelectionAtStart]. */
internal enum class RetainedStart { KEEP, CLEAR, LOST }

/**
 * [heldWhenSaved] is what the screen's saved state says (false for a screen that restores nothing), [holdsNow] whether
 * the process still has a selection. A new screen starts with none, whatever an older one left behind: CLEAR. A
 * recreated screen in the same process takes its selection back: KEEP. After a restarted process the ids are gone, and
 * whatever was open for them must go too: LOST.
 */
internal fun retainedSelectionAtStart(heldWhenSaved: Boolean, holdsNow: Boolean): RetainedStart = when {
    !heldWhenSaved -> RetainedStart.CLEAR
    holdsNow -> RetainedStart.KEEP
    else -> RetainedStart.LOST
}

/**
 * A selection as this window's state, in place of a rememberSaveable of the whole selection; see
 * [RetainedSelectionStore]. [empty] is the value that holds nothing. [onLost] runs once when the selection did not
 * survive a restart of the process.
 */
@Composable
internal fun <T> rememberRetainedSelection(
    empty: T,
    store: RetainedSelectionStore = retainedSelections,
    goneForGood: () -> Boolean = rememberWindowGoneForGood(),
    onLost: () -> Unit = {},
): MutableState<T> {
    val key = rememberSaveable { Random.nextLong().toString() }
    var heldWhenSaved by rememberSaveable { mutableStateOf(false) }
    val holder = remember {
        // Only this call site ever stores under its key, so what is there is of its type.
        @Suppress("UNCHECKED_CAST")
        (store[key] as MutableState<T>?) ?: mutableStateOf(empty)
    }
    val start = remember {
        retainedSelectionAtStart(heldWhenSaved, holdsNow = holder.value != empty).also {
            if (it == RetainedStart.CLEAR) holder.value = empty
        }
    }
    val gone by rememberUpdatedState(goneForGood)
    DisposableEffect(Unit) {
        store.enter(key, holder)
        onDispose { store.leave(key, keep = holder.value != empty && !gone()) }
    }
    val holds = holder.value != empty
    SideEffect { heldWhenSaved = holds }
    if (start == RetainedStart.LOST) {
        val lost by rememberUpdatedState(onLost)
        LaunchedEffect(Unit) { lost() }
    }
    return holder
}
