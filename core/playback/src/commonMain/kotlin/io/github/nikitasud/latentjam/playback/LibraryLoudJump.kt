/*
 * Copyright (c) 2026 LatentJam Project
 * SPDX-License-Identifier: Apache-2.0
 */
package io.github.nikitasud.latentjam.playback

/*
 * The rule behind cueing a Music-library song paused on iOS. Apple's player takes no output level from this app: a
 * song it plays sounds at full level whatever the level saved for the output. Pure, so the host tests hold every
 * row; IosPlaybackController only gathers the facts and carries the answer out.
 */

/** The output level from which a song at full level is a jump the listener decides on: 6 dB down, or more. */
internal const val LIBRARY_LOUD_JUMP_MILLIBELS: Int = -600

/**
 * Whether a Music-library song about to start is cued paused instead, so the listener decides to hear it at full
 * level. [outputLevelMillibels] is the level saved for the output in use now, [outputKey] that output's key.
 *
 * It is no jump only for whoever already hears Apple's player on this very output: [libraryHeardLast] says the last
 * sound the listener heard from the app came from Apple's player, or that they pressed Play on a song of it (a
 * start the app made by itself counts once confirmed, not when only asked for); [heardOnOutputKey] names the output
 * that was on. After the app's own engine, after nothing at all, on
 * another output than the one Apple's player was heard on, or when either output is not known, it is one.
 */
internal fun libraryLoudJump(
    outputLevelMillibels: Int,
    outputKey: String?,
    libraryHeardLast: Boolean,
    heardOnOutputKey: String?,
): Boolean {
    if (outputLevelMillibels > LIBRARY_LOUD_JUMP_MILLIBELS) return false
    val alreadyHeardHere = libraryHeardLast && outputKey != null && outputKey == heardOnOutputKey
    return !alreadyHeardHere
}
