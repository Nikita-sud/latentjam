/*
 * Copyright (c) 2026 LatentJam Project
 * SPDX-License-Identifier: Apache-2.0
 */
package io.github.nikitasud.latentjam.playback

import android.os.Bundle
import androidx.media3.common.Player
import androidx.media3.session.MediaController

/**
 * Queue edits must run AFTER earlier player commands, including asynchronous setMediaItems.
 * Session custom commands bypass that queue. Playlist metadata is an ordered player command;
 * a service-side ForwardingPlayer consumes its private marker before metadata equality checks.
 * Payloads contain only small indices or one media item, never an entire playlist.
 */
internal object AndroidQueueCommand {
    const val KEY = "io.github.nikitasud.latentjam.QUEUE_EDIT"
    const val REQUEST = "request"
    const val OPERATION = "operation"
    const val MEDIA_ID = "media_id"
    const val INDEX = "index"
    const val SIZE = "size"
    const val ITEM = "item"
    const val FROM = "from"
    const val TO = "to"
    const val START = "start"
    const val RESTORE = "restore"
    const val PLAY_NEXT = "play_next"
    const val APPEND = "append"
    const val MOVE = "move"
    const val POSITION = "position"

    /** A change of rows in place, kept in [AndroidQueueChanges] under [CHANGE_ID]. */
    const val CHANGE = "change"
    const val CHANGE_ID = "change_id"

    // The app's transport changes that wait for a fade, in order with its other player commands; see
    // SessionTransportFades.
    const val T_PAUSE = "t_pause"
    const val T_NEXT = "t_next"
    const val T_PREVIOUS = "t_previous"
    const val T_SEEK = "t_seek"
    const val T_PICK = "t_pick"
}

/**
 * Changes of queue rows in place (fresh tags, a moved file, a generated cover) on their way from the app's controller to
 * the service, which makes them on its own player ([MediaController.enqueueQueueChange]).
 *
 * Made through the controller they went wrong in two ways. It names rows by number, and a Play next still on its way
 * shifts the numbers: the change then landed on the neighbour, which was lost, and its own row was there twice. And it
 * shows a replaced row as removed until the session answers: with the playing one under repeat one that is the first
 * row of the queue, which the app showed, and the history logged, as playing.
 *
 * The marker carries only a number: controller and service share the process, and the change of a whole library is
 * too large for a command. Main thread only.
 */
internal object AndroidQueueChanges {
    private val waiting = ArrayDeque<Pair<Long, (Player) -> Unit>>()
    private var lastId = 0L

    fun add(change: (Player) -> Unit): Long {
        waiting.addLast(++lastId to change)
        return lastId
    }

    /** The change of this number, once. Commands arrive in order: an older one still here lost its command. */
    fun take(id: Long): ((Player) -> Unit)? {
        while (waiting.isNotEmpty() && waiting.first().first < id) waiting.removeFirst()
        return if (waiting.firstOrNull()?.first == id) waiting.removeFirst().second else null
    }
}

/** Has the service make [change] on its own player, in order with this controller's other commands. */
internal fun MediaController.enqueueQueueChange(change: (Player) -> Unit) {
    val id = AndroidQueueChanges.add(change)
    enqueueQueueEdit(AndroidQueueCommand.CHANGE, Bundle().apply { putLong(AndroidQueueCommand.CHANGE_ID, id) })
}

internal fun MediaController.enqueueQueueEdit(operation: String, args: Bundle = Bundle()) {
    val command = Bundle(args).apply {
        putLong(AndroidQueueCommand.REQUEST, System.nanoTime())
        putString(AndroidQueueCommand.OPERATION, operation)
    }
    val extras = Bundle(playlistMetadata.extras ?: Bundle.EMPTY).apply {
        putBundle(AndroidQueueCommand.KEY, command)
    }
    playlistMetadata = playlistMetadata.buildUpon().setExtras(extras).build()
}

/**
 * Whether the controller would drop a plain seek without a word: a track still loading is not known to be seekable.
 * "Resume" in For You started long recordings at 0:00 that way. The service's own player takes the seek at any time.
 */
internal fun droppedWhileLoading(player: Player): Boolean = player.playbackState == Player.STATE_BUFFERING &&
    !player.isCommandAvailable(Player.COMMAND_SEEK_IN_CURRENT_MEDIA_ITEM)
