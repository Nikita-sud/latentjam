/*
 * Copyright (c) 2026 LatentJam Project
 * SPDX-License-Identifier: Apache-2.0
 */
package io.github.nikitasud.latentjam.app

import io.github.nikitasud.latentjam.history.TrackStats

/**
 * What the privacy page says of the listening history: [listens] as Statistics counts them, without the skipped starts.
 * Those are kept in the history as well, so one of skips alone is not [isEmpty] and can be cleared.
 */
internal data class HistoryCount(val listens: Int, val isEmpty: Boolean) {
    constructor(stats: Collection<TrackStats>) : this(listens = stats.sumOf { it.listens }, isEmpty = stats.none { it.plays > 0 })

    companion object {
        val NONE = HistoryCount(listens = 0, isEmpty = true)
    }
}
