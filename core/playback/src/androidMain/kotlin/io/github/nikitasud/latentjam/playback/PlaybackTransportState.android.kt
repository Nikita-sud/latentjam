/*
 * Copyright (c) 2026 LatentJam Project
 * SPDX-License-Identifier: Apache-2.0
 */
package io.github.nikitasud.latentjam.playback

import androidx.media3.common.Player
import io.github.nikitasud.latentjam.smart.TrackId

/** A seek can buffer without changing the listener's intent to keep playing. */
internal fun showPauseButton(
    playWhenReady: Boolean,
    playbackState: Int,
    pausePending: Boolean,
): Boolean = playWhenReady && !pausePending &&
    (playbackState == Player.STATE_READY || playbackState == Player.STATE_BUFFERING)

/**
 * Whether a play/pause toggle key (a headset's button, a Bluetooth remote, the notification's button before
 * Android 13) has to be acted on as Play here. Media3 decides a toggle from `playWhenReady` alone. A player whose
 * queue ended, or that a controller stopped, keeps that intent while nothing plays and the button shows Play
 * ([showPauseButton]): the toggle then paused it, so the first press did nothing and only the second played.
 * Only that case; everything else is Media3's, and so is a press on an empty queue: Play has nothing to start
 * there, and Media3's own handling asks the app for the queue it last had.
 */
internal fun toggleKeyMeansPlay(
    keyCode: Int,
    action: Int,
    repeatCount: Int,
    playWhenReady: Boolean,
    playbackState: Int,
    pausePending: Boolean,
    queueEmpty: Boolean = false,
): Boolean = (keyCode == android.view.KeyEvent.KEYCODE_MEDIA_PLAY_PAUSE || keyCode == android.view.KeyEvent.KEYCODE_HEADSETHOOK) &&
    action == android.view.KeyEvent.ACTION_DOWN && repeatCount == 0 && !queueEmpty &&
    playWhenReady && !showPauseButton(playWhenReady, playbackState, pausePending)

/**
 * The presses that follow a toggle acted on as Play ([toggleKeyMeansPlay]) within [windowMs], the time in which Media3
 * takes two presses for one double press. It never saw the first, took the second for a press of its own and paused
 * what the first had just started.
 */
internal class PressesAfterPlay(private val windowMs: Long) {
    private var lastMs: Long? = null

    fun played(nowMs: Long) {
        lastMs = nowMs
    }

    /** Whether this key event belongs to the press already acted on, and is to do nothing more. */
    fun swallow(keyCode: Int, action: Int, repeatCount: Int, nowMs: Long): Boolean {
        val last = lastMs ?: return false
        if (nowMs - last >= windowMs) {
            lastMs = null
            return false
        }
        if (action != android.view.KeyEvent.ACTION_DOWN || repeatCount != 0) return false
        if (keyCode != android.view.KeyEvent.KEYCODE_MEDIA_PLAY_PAUSE && keyCode != android.view.KeyEvent.KEYCODE_HEADSETHOOK) return false
        lastMs = nowMs
        return true
    }
}

/**
 * Goes on from the end of the queue to [row] with a transport that never stopped meaning to play: out of the ended
 * state the player then plays by itself. A play() of our own on top asks the system for the sound anew, and took it
 * from an alarm, an internet call or the assistant that had come meanwhile, though nobody had pressed Play.
 */
internal fun Player.moveOnStillMeaningToPlay(row: Int) {
    seekTo(row, 0L)
}

/**
 * Whether a phone call holds the sound back while the transport still means to play. Media3 asks for the audio focus
 * anew at every Play and takes the system's "later" for a yes: a Play a car repeats would start the music in the call.
 * The end of the call goes on with it by itself. Any other loss of focus may be taken back by a Play, as ever.
 */
internal fun phoneCallHoldsSound(suppressionReason: Int, audioMode: Int): Boolean =
    suppressionReason == Player.PLAYBACK_SUPPRESSION_REASON_TRANSIENT_AUDIO_FOCUS_LOSS &&
        (audioMode == android.media.AudioManager.MODE_IN_CALL || audioMode == android.media.AudioManager.MODE_RINGTONE)

/**
 * Tells the second press of a double press, which is Next on a headset with one button. Media3 makes a Next of it by
 * itself, after the session's callback has seen the two toggles, and drops that Next where no row follows. It takes two
 * presses within [windowMs] for one, and any other key between them ends the first.
 */
internal class DoublePress(private val windowMs: Long) {
    private var firstMs: Long? = null

    fun isSecond(keyCode: Int, action: Int, repeatCount: Int, nowMs: Long): Boolean {
        if (action != android.view.KeyEvent.ACTION_DOWN) return false
        val toggle = keyCode == android.view.KeyEvent.KEYCODE_MEDIA_PLAY_PAUSE || keyCode == android.view.KeyEvent.KEYCODE_HEADSETHOOK
        val second = toggle && repeatCount == 0 && firstMs?.let { nowMs - it < windowMs } == true
        firstMs = nowMs.takeIf { toggle && repeatCount == 0 && !second }
        return second
    }
}

/**
 * Whether a Next key (a headset, most Bluetooth devices) has to wait for the row SMART is about to plan, as the app's
 * own Next does. With no row after the playing one Media3 withdraws the command, and dropped the press. A song that
 * ended goes on by itself, so the press adds nothing there; outside SMART, and after a temporary track, no row comes.
 */
internal fun nextKeyWaitsForSmart(
    keyCode: Int,
    action: Int,
    repeatCount: Int,
    mode: ShuffleMode,
    currentId: String?,
    hasNext: Boolean,
    playbackState: Int,
): Boolean = (keyCode == android.view.KeyEvent.KEYCODE_MEDIA_NEXT || keyCode == android.view.KeyEvent.KEYCODE_MEDIA_SKIP_FORWARD) &&
    action == android.view.KeyEvent.ACTION_DOWN && repeatCount == 0 &&
    mode == ShuffleMode.SMART && !hasNext && playbackState != Player.STATE_ENDED &&
    currentId != null && smartMayPlanFrom(TrackId(currentId))

/**
 * Whether a change of the transport's intent is the player stopping by itself at the end of the row it played
 * (`pauseAtEndOfMediaItems`, set while the sleep timer waits for the end of the track): see
 * [NowPlaying.pausedAtItemEnd]. Any other pause, and any play, is not.
 */
internal fun pausedAtEndOfItem(playWhenReady: Boolean, reason: Int): Boolean =
    !playWhenReady && reason == Player.PLAY_WHEN_READY_CHANGE_REASON_END_OF_MEDIA_ITEM
