/*
 * Copyright (c) 2026 LatentJam Project
 * SPDX-License-Identifier: Apache-2.0
 */
package io.github.nikitasud.latentjam.app

import io.github.nikitasud.latentjam.history.ListenEvent
import io.github.nikitasud.latentjam.smart.TrackId

/** The one durable record of the listen in progress: read at a process start, written over in place, removed by null. */
interface ListenCheckpointStore {
    fun read(): String?
    fun write(payload: String?)
}

/** [ListenCheckpointStore] in the app's settings, which keep it where each platform keeps small, often written state. */
internal class SettingsListenCheckpoints(private val settings: AppSettings) : ListenCheckpointStore {
    override fun read(): String? = settings.readListenCheckpointPayload()
    override fun write(payload: String?) = settings.writeListenCheckpointPayload(payload)
}

/**
 * The listen in progress, noted as it plays, so that a process that ends mid-track does not take the listen with it.
 *
 * A listen reaches the log when playback leaves its track, or at a pause with the app away. A process that ends while
 * the track plays wrote nothing: on iOS swiping the app away mid-track is routine, and on Android nothing survives a
 * kill. What is kept here is one record, the listen as it stood ([PlaybackHistoryGate.inProgress]), written over in
 * place: at most every [INTERVAL_MS] while the listen goes on, and at once when the app leaves the foreground. It is
 * removed as soon as the listen is written, forgotten (the history cleared, recording switched off) or over, so a
 * record that is still there at a process start is a listen that was never written ([left]).
 *
 * It follows the recorder's privacy boundary: the gate describes no listen while recording is off, so none is noted,
 * and what was noted goes the moment the gate stops describing one.
 *
 * Owned by the recorder's one collector, which is also the only caller: no locking. The store keeps the disk write off
 * the caller's thread.
 *
 * @param describe Adds to a listen what the recorder adds before it writes one; applied only to what is written.
 */
internal class ListenCheckpoint(
    private val store: ListenCheckpointStore,
    private val describe: (ListenEvent) -> ListenEvent = { it },
) {
    /** What the store holds, as far as this process knows; null for nothing. */
    private var noted: String? = null

    /** The listen the note is of, and when it was last written (for a listen not noted yet: when it was first seen). */
    private var track: TrackId? = null
    private var startedAtMs = 0L
    private var notedAtMs = 0L

    /**
     * The listen the last process left unwritten, or null: read once, before anything is noted. The record stays
     * until [clear], so a process that ends while the listen is being written to the log still has it. A record
     * that cannot be read is no listen.
     */
    fun left(): ListenEvent? {
        noted = try {
            store.read()
        } catch (_: Exception) {
            null
        }
        return noted?.let(ListenEvent::parse)
    }

    /** Removes the record: its listen is in the log, or is not to be. */
    fun clear() {
        track = null
        if (noted != null) write(null)
    }

    /**
     * [standing] is the listen in progress at [atMs] (null: there is none). [leaving]: the app is leaving the
     * foreground, after which this process may end without another word.
     */
    fun note(standing: ListenEvent?, atMs: Long, leaving: Boolean) {
        if (standing == null) return clear()
        if (standing.trackId != track || standing.startedAtMs != startedAtMs) {
            // Another listen than the one noted, which was written or dropped. This one is noted once it has gone
            // on for an interval, not at its first moment, when there is nothing of it to keep.
            if (noted != null) write(null)
            track = standing.trackId
            startedAtMs = standing.startedAtMs
            notedAtMs = atMs
            if (!leaving) return
        }
        // A clock set back must not hold the note for the length of the jump.
        if (!leaving && atMs - notedAtMs in 0 until INTERVAL_MS) return
        notedAtMs = atMs
        val payload = describe(standing).serialize()
        // A paused listen stands still: the same record is not written again.
        if (payload != noted) write(payload)
    }

    private fun write(payload: String?) {
        try {
            store.write(payload)
            noted = payload
        } catch (_: Exception) {
            // The note is a safeguard; without it the listen is written when its track ends, as before.
        }
    }

    internal companion object {
        /** A listen cut off by the end of its process loses at most this much of its end. */
        const val INTERVAL_MS = 30_000L
    }
}
