/*
 * Copyright (c) 2026 LatentJam Project
 * SPDX-License-Identifier: Apache-2.0
 */
package io.github.nikitasud.latentjam.app

import androidx.compose.animation.core.animateDpAsState
import androidx.compose.animation.core.tween
import androidx.compose.foundation.clickable
import androidx.compose.foundation.gestures.awaitEachGesture
import androidx.compose.foundation.gestures.awaitFirstDown
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.height
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.widthIn
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.Surface
import androidx.compose.material3.Text
import androidx.compose.runtime.Composable
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.runtime.derivedStateOf
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableIntStateOf
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.rememberCoroutineScope
import androidx.compose.runtime.setValue
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.drawBehind
import androidx.compose.ui.geometry.CornerRadius
import androidx.compose.ui.geometry.Offset
import androidx.compose.ui.geometry.Size
import androidx.compose.ui.input.pointer.changedToUpIgnoreConsumed
import androidx.compose.ui.input.pointer.pointerInput
import androidx.compose.ui.layout.layout
import androidx.compose.ui.platform.LocalHapticFeedback
import androidx.compose.ui.semantics.ProgressBarRangeInfo
import androidx.compose.ui.semantics.Role
import androidx.compose.ui.semantics.contentDescription
import androidx.compose.ui.semantics.progressBarRangeInfo
import androidx.compose.ui.semantics.semantics
import androidx.compose.ui.semantics.setProgress
import androidx.compose.ui.text.style.TextAlign
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.unit.Constraints
import androidx.compose.ui.unit.Dp
import androidx.compose.ui.unit.dp
import io.github.nikitasud.latentjam.app.generated.resources.Res
import io.github.nikitasud.latentjam.app.generated.resources.cd_seek_position
import io.github.nikitasud.latentjam.app.generated.resources.cd_time_toggle
import io.github.nikitasud.latentjam.app.generated.resources.seek_fine_half
import io.github.nikitasud.latentjam.app.generated.resources.seek_fine_quarter
import io.github.nikitasud.latentjam.playback.PlaybackController
import kotlinx.coroutines.delay
import kotlinx.coroutines.flow.distinctUntilChanged
import kotlinx.coroutines.flow.map
import kotlinx.coroutines.launch
import org.jetbrains.compose.resources.stringResource
import kotlin.math.roundToLong

/**
 * A thin seek line with a bar for a handle, alive under the finger.
 *
 * Touching the band puts the handle there; dragging moves it, and sliding the finger below the
 * band slows the scrub to half and then a quarter speed for landing on a moment. A bubble above
 * the handle shows the time being scrubbed to together with the caption of that fine speed, and
 * the lyric line at that time when the song carries timed lyrics that are already loaded. The
 * right-hand time toggles between the total and the remaining time. Right-to-left languages do
 * not mirror it: it shows time.
 *
 * This is the only expanded-player subtree that observes the coarse position ticker.
 */
@Composable
internal fun PlayerSeekBar(
    playback: PlaybackController,
    durationMs: Long,
    timeline: LyricsTimeline?,
    modifier: Modifier = Modifier,
    active: Boolean = true,
) {
    val position by remember(playback) {
        playback.state.map { Triple(it.track?.id, it.queueIndex, it.positionMs) }.distinctUntilChanged()
    }.collectPlayerState(playback.state.value.let { Triple(it.track?.id, it.queueIndex, it.positionMs) }, active)
    val entry by remember(playback) { derivedStateOf { position.first to position.second } }
    val (trackId, queueIndex) = entry
    val scope = rememberCoroutineScope()
    val haptics = LocalHapticFeedback.current
    val reduceMotion = rememberReduceMotion()
    val duration = durationMs.coerceAtLeast(1L)
    // The finger's own position while scrubbing, kept a moment after release so the coarse
    // ticker cannot snap the handle back to where it was before the seek landed.
    var overrideMs by remember(playback, trackId, queueIndex) { mutableStateOf<Long?>(null) }
    var scrubbing by remember(playback, trackId, queueIndex) { mutableStateOf(false) }
    // Slowing the scrub below the band is invisible on its own: without the caption the handle
    // just reads as lagging behind the finger. Set from scrubFineFactor while dragging.
    var fine by remember(playback, trackId, queueIndex) { mutableIntStateOf(1) }
    var showRemaining by remember { mutableStateOf(false) }
    // Only drawing, bubble placement and range semantics need the exact position. Keep the
    // labels on whole seconds and start a settle timer only after the finger leaves the bar.
    val shownMs by remember(playback, entry, duration) {
        derivedStateOf { (overrideMs ?: position.third).coerceIn(0L, duration) }
    }
    val elapsedSeconds by remember(playback, entry, duration) {
        derivedStateOf { elapsedLabelMs(position.third, overrideMs, duration) / 1000L }
    }
    val remainingSeconds by remember(playback, entry, duration) {
        derivedStateOf { (duration - elapsedLabelMs(position.third, overrideMs, duration)).coerceAtLeast(0L) / 1000L }
    }
    if (!scrubbing) {
        LaunchedEffect(playback, entry, overrideMs) {
            val held = overrideMs ?: return@LaunchedEffect
            delay(SEEK_SETTLE_MS)
            if (overrideMs == held) overrideMs = null
        }
    }

    val lineHeight by animateDpAsState(
        targetValue = if (scrubbing) LINE_SCRUBBING else LINE_RESTING,
        animationSpec = tween(if (reduceMotion) Motion.REDUCED_MS else Motion.QUICK_MS),
        label = "seek-line",
    )
    val handleHeight by animateDpAsState(
        targetValue = if (scrubbing) HANDLE_SCRUBBING else HANDLE_RESTING,
        animationSpec = tween(if (reduceMotion) Motion.REDUCED_MS else Motion.QUICK_MS),
        label = "seek-handle",
    )
    val totalLabel = remember(durationMs) { formatDuration(durationMs) }
    val playedColor = MaterialTheme.colorScheme.onSurface
    val remainingColor = playedColor.copy(alpha = REMAINING_ALPHA)
    val seekDescription = stringResource(Res.string.cd_seek_position)
    val toggleDescription = stringResource(Res.string.cd_time_toggle)
    // Where a screen reader or a key puts the handle, in milliseconds; false when there is nothing to seek in.
    val seekWithoutTouch: (Float) -> Boolean = { target ->
        if (!target.isFinite() || trackId == null || durationMs <= 0L) {
            false
        } else {
            val clamped = target.roundToLong().coerceIn(0L, duration)
            overrideMs = clamped
            scope.launch {
                val current = playback.state.value
                if (current.track?.id == trackId && current.queueIndex == queueIndex) {
                    playback.seekTo(clamped)
                }
            }
            true
        }
    }

    // Time runs left to right in every language (Material's bidirectionality rule, see
    // TimeDirection): the line fills from the left, elapsed sits on the left, the total on the right.
    TimeDirection {
        val elapsedLabel = remember(elapsedSeconds) { formatDuration(elapsedSeconds * 1000L) }
        Column(modifier = modifier) {
            Box(
                modifier = Modifier
                    .fillMaxWidth()
                    .height(BAND_HEIGHT)
                    // The place in minutes and seconds, not "37 percent".
                    .stated(if (durationMs > 0) "$elapsedLabel / $totalLabel" else elapsedLabel)
                    .semantics {
                        contentDescription = seekDescription
                        progressBarRangeInfo = ProgressBarRangeInfo(
                            current = shownMs.toFloat(),
                            range = 0f..duration.toFloat(),
                        )
                        setProgress { target -> seekWithoutTouch(target) }
                    }
                    .movedByArrows(
                        vertical = false,
                        enabled = active && trackId != null && durationMs > 0L,
                        range = 0f..duration.toFloat(),
                        value = { shownMs.toFloat() },
                        onValue = { seekWithoutTouch(it) },
                        subject = entry,
                    )
                    .pointerInput(playback, trackId, queueIndex, durationMs, haptics, active) {
                        val halfAt = SCRUB_HALF_AT.toPx()
                        val quarterAt = SCRUB_QUARTER_AT.toPx()
                        awaitEachGesture {
                            val down = awaitFirstDown()
                            val width = size.width.toFloat()
                            if (!active || width <= 0f || trackId == null || durationMs <= 0L) return@awaitEachGesture
                            down.consume()
                            val bandCentre = LINE_FROM_TOP.toPx()
                            var target = ((down.position.x / width).coerceIn(0f, 1f) * duration)
                                .roundToLong()
                            haptics.play(PlayerHaptic.TAP)
                            scrubbing = true
                            fine = 1
                            overrideMs = target
                            var lastX = down.position.x
                            var dragged = false
                            val scrubHaptics = ScrubHapticState(duration, target, down.uptimeMillis)
                            var released = false
                            try {
                                while (true) {
                                    val event = awaitPointerEvent()
                                    val change = event.changes.firstOrNull { it.id == down.id } ?: break
                                    if (change.isConsumed) break
                                    change.consume()
                                    if (!dragged && (change.position - down.position).getDistance() > viewConfiguration.touchSlop) {
                                        dragged = true
                                    }
                                    val dx = change.position.x - lastX
                                    lastX = change.position.x
                                    val factor = scrubFineFactor(
                                        dyBelowBar = change.position.y - bandCentre,
                                        halfAt = halfAt,
                                        quarterAt = quarterAt,
                                    )
                                    fine = factor
                                    target = (target + scrubDeltaMs(dx, width, duration, factor))
                                        .coerceIn(0L, duration)
                                    if (!change.changedToUpIgnoreConsumed()) {
                                        scrubHaptics.moveTo(target, change.uptimeMillis)?.let(haptics::play)
                                    }
                                    overrideMs = target
                                    if (change.changedToUpIgnoreConsumed()) {
                                        released = true
                                        break
                                    }
                                }
                            } finally {
                                scrubbing = false
                                if (!released) overrideMs = null
                            }
                            if (!released) return@awaitEachGesture
                            // A tap already acknowledged the position on contact. Reserve the
                            // end tick for a scrub, so a single tap never fires two vibrations.
                            if (dragged) haptics.play(PlayerHaptic.RELEASE)
                            scope.launch {
                                val current = playback.state.value
                                if (current.track?.id == trackId && current.queueIndex == queueIndex) {
                                    playback.seekTo(target)
                                }
                            }
                        }
                    }
                    .drawBehind {
                        val line = lineHeight.toPx()
                        val handleW = HANDLE_WIDTH.toPx()
                        val handleH = handleHeight.toPx()
                        val gap = SEGMENT_GAP.toPx()
                        val centreY = LINE_FROM_TOP.toPx()
                        val handleX = (shownMs.toFloat() / duration) * (size.width - handleW)
                        val remainingStart = handleX + handleW + gap
                        if (remainingStart < size.width) {
                            drawRoundRect(
                                color = remainingColor,
                                topLeft = Offset(remainingStart, centreY - line / 2f),
                                size = Size(size.width - remainingStart, line),
                                cornerRadius = CornerRadius(line / 2f),
                            )
                        }
                        val playedWidth = handleX - gap
                        if (playedWidth > 0f) {
                            drawRoundRect(
                                color = playedColor,
                                topLeft = Offset(0f, centreY - line / 2f),
                                size = Size(playedWidth, line),
                                cornerRadius = CornerRadius(line / 2f),
                            )
                        }
                        drawRoundRect(
                            color = playedColor,
                            topLeft = Offset(handleX, centreY - handleH / 2f),
                            size = Size(handleW, handleH),
                            cornerRadius = CornerRadius(handleW / 2f),
                        )
                    },
            ) {
                if (scrubbing) {
                    val lyricAtHandle by remember(timeline, playback, entry, duration) {
                        derivedStateOf {
                            timeline?.lines?.getOrNull(timeline.activeIndexAt(shownMs))?.text?.takeIf { it.isNotBlank() }
                        }
                    }
                    ScrubBubble(
                        time = elapsedLabel,
                        fineLabel = when (fine) {
                            2 -> stringResource(Res.string.seek_fine_half)
                            4 -> stringResource(Res.string.seek_fine_quarter)
                            else -> null
                        },
                        lyric = lyricAtHandle,
                        fraction = { shownMs.toFloat() / duration },
                    )
                }
            }
            Row(
                modifier = Modifier.fillMaxWidth(),
                horizontalArrangement = Arrangement.SpaceBetween,
                verticalAlignment = Alignment.CenterVertically,
            ) {
                Text(
                    text = elapsedLabel,
                    style = MaterialTheme.typography.labelSmall,
                    color = MaterialTheme.colorScheme.onSurfaceVariant,
                )
                Text(
                    text = if (showRemaining) {
                        "−" + formatDuration(remainingSeconds * 1000L)
                    } else {
                        totalLabel
                    },
                    style = MaterialTheme.typography.labelSmall,
                    color = MaterialTheme.colorScheme.onSurfaceVariant,
                    modifier = Modifier
                        .clickable(role = Role.Button, onClickLabel = toggleDescription) {
                            haptics.play(PlayerHaptic.TAP)
                            showRemaining = !showRemaining
                        }
                        .padding(start = 12.dp, top = 2.dp, bottom = 2.dp),
                )
            }
        }
    }
}

/** Floats above the handle, clamped to the band's edges so it never leaves the screen. */
@Composable
private fun ScrubBubble(
    time: String,
    /** "½ speed" or "¼ speed" while the finger is below the band; null at full speed. */
    fineLabel: String?,
    lyric: String?,
    fraction: () -> Float,
) {
    Surface(
        shape = RoundedCornerShape(10.dp),
        color = MaterialTheme.colorScheme.inverseSurface,
        contentColor = MaterialTheme.colorScheme.inverseOnSurface,
        shadowElevation = 6.dp,
        modifier = Modifier.layout { measurable, constraints ->
            // The bubble floats outside the 40 dp touch band. Only its width is constrained
            // by that band; measuring its height there clips lyrics and enlarged text.
            val placeable = measurable.measure(
                constraints.copy(minWidth = 0, minHeight = 0, maxHeight = Constraints.Infinity),
            )
            val gap = BUBBLE_GAP.roundToPx()
            val handleW = HANDLE_WIDTH.toPx()
            layout(constraints.maxWidth, 0) {
                val handleCentreX = fraction() * (constraints.maxWidth - handleW) + handleW / 2f
                val x = (handleCentreX - placeable.width / 2f).roundToLong().toInt()
                    .coerceIn(0, (constraints.maxWidth - placeable.width).coerceAtLeast(0))
                placeable.placeRelative(x, -placeable.height - gap)
            }
        },
    ) {
        Column(
            modifier = Modifier.padding(horizontal = 10.dp, vertical = 6.dp),
            horizontalAlignment = Alignment.CenterHorizontally,
            verticalArrangement = Arrangement.spacedBy(2.dp),
        ) {
            Row(
                verticalAlignment = Alignment.Bottom,
                horizontalArrangement = Arrangement.spacedBy(6.dp),
            ) {
                Text(text = time, style = MaterialTheme.typography.titleSmall, maxLines = 1)
                if (fineLabel != null) {
                    // A translated UI string, so it keeps the layout's own direction.
                    Text(
                        text = fineLabel,
                        style = MaterialTheme.typography.labelSmall,
                        maxLines = 1,
                        modifier = Modifier.padding(bottom = 1.dp),
                    )
                }
            }
            if (lyric != null) {
                Text(
                    text = lyric,
                    style = MaterialTheme.typography.labelSmall.metadata(),
                    minLines = 2,
                    maxLines = 2,
                    textAlign = TextAlign.Center,
                    overflow = TextOverflow.Ellipsis,
                    modifier = Modifier.widthIn(max = LYRIC_MAX_WIDTH),
                )
            }
        }
    }
}

// The band is the touch target; the line sits below its middle so the labels can tuck in
// under the handle (17 dp half-height while scrubbing) without the transport drifting away.
// Line to play button and play button to next-up row then come out equal on the player.
private val BAND_HEIGHT: Dp = 40.dp
private val LINE_FROM_TOP: Dp = 22.dp
private val LINE_RESTING: Dp = 4.dp
private val LINE_SCRUBBING: Dp = 6.dp
private val HANDLE_RESTING: Dp = 26.dp
private val HANDLE_SCRUBBING: Dp = 34.dp
private val HANDLE_WIDTH: Dp = 4.dp
private val SEGMENT_GAP: Dp = 6.dp
private val SCRUB_HALF_AT: Dp = 40.dp
private val SCRUB_QUARTER_AT: Dp = 90.dp
private val BUBBLE_GAP: Dp = 8.dp
private val LYRIC_MAX_WIDTH: Dp = 230.dp
private const val REMAINING_ALPHA = 0.22f
private const val SEEK_SETTLE_MS = 700L


/**
 * The time the elapsed label shows. The handle cannot leave the bar, so its place is held within the length the
 * track claims; the label is a clock, and a clock held there stood at "0:00" for a whole track whose length nobody
 * knows, and froze at the claimed end of one that plays on past it. While the finger holds the handle ([heldMs])
 * the label says where it is.
 */
internal fun elapsedLabelMs(positionMs: Long, heldMs: Long?, durationMs: Long): Long =
    heldMs?.coerceIn(0L, durationMs.coerceAtLeast(1L)) ?: positionMs.coerceAtLeast(0L)
