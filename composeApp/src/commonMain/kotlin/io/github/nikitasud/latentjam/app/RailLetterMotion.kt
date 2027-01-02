/*
 * Copyright (c) 2026 LatentJam Project
 * SPDX-License-Identifier: Apache-2.0
 */
package io.github.nikitasud.latentjam.app

import androidx.compose.animation.core.FastOutSlowInEasing
import androidx.compose.animation.core.LinearEasing
import androidx.compose.animation.core.animate
import androidx.compose.animation.core.tween
import androidx.compose.foundation.layout.Spacer
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.material3.MaterialTheme
import androidx.compose.runtime.Composable
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableFloatStateOf
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.setValue
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.drawWithCache
import androidx.compose.ui.geometry.Offset
import androidx.compose.ui.graphics.lerp
import androidx.compose.ui.platform.LocalDensity
import androidx.compose.ui.text.drawText
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.text.rememberTextMeasurer
import androidx.compose.ui.unit.Constraints
import androidx.compose.ui.unit.Dp
import androidx.compose.ui.unit.dp
import kotlin.math.abs
import kotlin.math.roundToInt

/** Label centres, bounded even for mixed-script libraries and very short landscape rails. */
internal fun railLetterPositions(
    buckets: List<String>,
    activeBucket: String?,
    height: Float,
    labelHeight: Float,
    padding: Float,
): Map<String, Float> {
    if (buckets.isEmpty() || height <= 0f || labelHeight <= 0f) return emptyMap()
    val inner = (height - padding * 2f).coerceAtLeast(0f)
    if (buckets.size * labelHeight <= inner) {
        return buckets.mapIndexed { index, label ->
            label to padding + (index + 0.5f) * inner / buckets.size
        }.toMap()
    }
    // Too many letters for the rail: show an even selection at an even rhythm, the way a printed
    // index does. Placing each chosen letter at its own alphabet position made the rounding of
    // the selection visible as clumps and holes ("E G · J L N · R T"), and clearing room around
    // the current letter punched a further hole beside it.
    val slots = (inner / labelHeight).toInt().coerceIn(2, 32).coerceAtMost(buckets.size)
    if (slots < 2 || inner < labelHeight * 2f) {
        // Room for one label at most: the current letter, centred.
        return mapOf((activeBucket?.takeIf { it in buckets } ?: buckets.first()) to height / 2f)
    }
    val last = buckets.lastIndex
    val chosen = IntArray(slots) { slot -> (slot.toFloat() / (slots - 1) * last).roundToInt() }
    // The current letter takes over the slot whose stretch of the alphabet it falls in, so the
    // rail names exactly where the list is without moving anything else.
    val active = buckets.indexOf(activeBucket)
    if (active >= 0) {
        val slot = chosen.indices.minByOrNull { abs(chosen[it] - active) } ?: 0
        chosen[slot] = active
    }
    val step = (inner - labelHeight) / (slots - 1)
    return buildMap {
        chosen.forEachIndexed { slot, index ->
            put(buckets[index], padding + labelHeight / 2f + slot * step)
        }
    }
}

/** Space above the first and below the last label inside the pill. */
internal val RailLetterPadding = 6.dp

/** A shown label's centre and the bucket it names. */
internal data class RailAnchor(val y: Float, val bucketIndex: Int)

/**
 * The rail as the finger reads it: every shown label at its drawn centre, plus the two ends of
 * the alphabet at the pill's edges when thinning left them out. Touching a label selects exactly
 * that label; the middle of the stretch between two labels walks through the letters hidden
 * there, so a thinned rail still reaches every bucket. Mapping y straight onto the bucket count instead
 * disagreed with what was drawn — on a thinned rail the top label selected the second letter.
 */
internal fun railTouchAnchors(
    buckets: List<String>,
    activeBucket: String?,
    height: Float,
    labelHeight: Float,
    padding: Float,
): List<RailAnchor> {
    val positions = railLetterPositions(buckets, activeBucket, height, labelHeight, padding)
    if (positions.isEmpty()) return emptyList()
    val indexOf = HashMap<String, Int>(buckets.size * 2)
    buckets.forEachIndexed { index, label -> indexOf.getOrPut(label) { index } }
    val shown = positions.mapNotNull { (label, y) -> indexOf[label]?.let { RailAnchor(y, it) } }
        .sortedBy { it.y }
    if (shown.isEmpty()) return emptyList()
    return buildList {
        if (shown.first().bucketIndex != 0) add(RailAnchor(minOf(padding, shown.first().y), 0))
        addAll(shown)
        if (shown.last().bucketIndex != buckets.lastIndex) {
            add(RailAnchor(maxOf(height - padding, shown.last().y), buckets.lastIndex))
        }
    }
}

/** The bucket under a finger at [y]; drags beyond either end clamp to that end. */
internal fun railBucketIndexAt(y: Float, anchors: List<RailAnchor>): Int? {
    if (anchors.isEmpty()) return null
    if (y.isNaN()) return anchors.first().bucketIndex
    if (y <= anchors.first().y) return anchors.first().bucketIndex
    if (y >= anchors.last().y) return anchors.last().bucketIndex
    val upper = anchors.indexOfFirst { it.y > y }
    val above = anchors[upper - 1]
    val below = anchors[upper]
    val span = below.y - above.y
    if (span <= 0f) return below.bucketIndex
    val fraction = (y - above.y) / span
    val hidden = below.bucketIndex - above.bucketIndex - 1
    if (hidden <= 0) return if (fraction < 0.5f) above.bucketIndex else below.bucketIndex
    // Each shown label keeps the quarter of the stretch next to it, however many letters hide
    // in between: a slightly-off tap still lands on the letter that is drawn there.
    if (fraction < LABEL_SHARE) return above.bucketIndex
    if (fraction > 1f - LABEL_SHARE) return below.bucketIndex
    val inHidden = (fraction - LABEL_SHARE) / (1f - 2f * LABEL_SHARE)
    return above.bucketIndex + 1 + (inHidden * hidden).toInt().coerceAtMost(hidden - 1)
}

private const val LABEL_SHARE = 0.25f

/** Inverse of [railBucketIndexAt]: where a bucket sits, drawn or hidden between two labels. */
internal fun railYOfBucket(bucketIndex: Int, anchors: List<RailAnchor>): Float? {
    if (anchors.isEmpty()) return null
    if (bucketIndex <= anchors.first().bucketIndex) return anchors.first().y
    if (bucketIndex >= anchors.last().bucketIndex) return anchors.last().y
    val upper = anchors.indexOfFirst { it.bucketIndex > bucketIndex }
    val above = anchors[upper - 1]
    val below = anchors[upper]
    if (bucketIndex == above.bucketIndex) return above.y
    val hidden = below.bucketIndex - above.bucketIndex - 1
    val inHidden = (bucketIndex - above.bucketIndex - 0.5f) / hidden
    val fraction = LABEL_SHARE + inHidden * (1f - 2f * LABEL_SHARE)
    return above.y + fraction * (below.y - above.y)
}

/** Common letters keep their identity and move; missing/new letters fade in the same pill. */
@Composable
internal fun MorphingRailLetters(
    buckets: List<String>,
    activeBucket: String?,
    railHeightPx: Int,
    labelHeight: Dp,
    /** A finger is on the rail: the current letter sits on a soft accent disc. */
    scrubbing: Boolean = false,
) {
    // The first layout is not an alphabet change. Starting a transition with an empty map
    // faded every letter in again whenever the player released and restored the browse shell.
    // Subsequent measured layouts still morph normally (page changes, rotation, font size).
    if (railHeightPx <= 0) return
    val density = LocalDensity.current
    val reduceMotion = rememberReduceMotion()
    val labelPx = with(density) { labelHeight.toPx() }
    val paddingPx = with(density) { RailLetterPadding.toPx() }
    val positions = remember(buckets, activeBucket, railHeightPx, labelPx, paddingPx) {
        railLetterPositions(buckets, activeBucket, railHeightPx.toFloat(), labelPx, paddingPx)
    }
    // The enclosing pill owns accessibility and hit testing. Render its decorative
    // letters in one pass, with a single animation clock for the whole alphabet.
    val target = remember(positions, activeBucket, scrubbing) {
        positions.mapValues { (letter, y) ->
            val active = letter == activeBucket
            RailGlyph(y, 1f, if (active) 1f else 0f, if (active && scrubbing) 1f else 0f)
        }
    }
    var motion by remember { mutableStateOf(RailMorph(target, target, reduceMotion)) }
    var elapsed by remember { mutableFloatStateOf(Motion.NAVIGATION_MS.toFloat()) }
    LaunchedEffect(target, reduceMotion) {
        if (motion.to == target && motion.reduced == reduceMotion) return@LaunchedEffect
        // Reverse from the actual drawn positions, even halfway through the last swipe.
        val from = motion.snapshot(elapsed)
        motion = RailMorph(from, target, reduceMotion)
        elapsed = 0f
        val duration = motion.duration
        animate(0f, duration.toFloat(), animationSpec = tween(duration, easing = LinearEasing)) { value, _ ->
            elapsed = value
        }
        motion = RailMorph(target, target, reduceMotion)
    }
    val measurer = rememberTextMeasurer(cacheSize = 96)
    val style = MaterialTheme.typography.labelSmall
    val activeColor = MaterialTheme.colorScheme.primary
    val normalColor = MaterialTheme.colorScheme.onSurfaceVariant
    Spacer(Modifier.fillMaxSize().drawWithCache {
        val segment = motion
        val constraints = Constraints(maxWidth = size.width.roundToInt(), maxHeight = labelPx.roundToInt())
        val layouts = segment.letters.map { letter ->
            val active = segment.to[letter]?.active == 1f
            measurer.measure(
                letter, style.copy(fontWeight = if (active) FontWeight.Bold else FontWeight.Normal),
                maxLines = 1, constraints = constraints,
            )
        }
        onDrawBehind {
            val time = elapsed
            segment.letters.forEachIndexed { i, letter ->
                val glyph = segment.at(letter, time)
                if (glyph.alpha <= 0f) return@forEachIndexed
                val layout = layouts[i]
                if (glyph.disc > 0f) {
                    drawCircle(
                        color = activeColor.copy(alpha = 0.18f * glyph.disc * glyph.alpha),
                        radius = minOf(size.width, labelPx + 2.dp.toPx()) / 2f,
                        center = Offset(center.x, glyph.y),
                    )
                }
                drawText(
                    textLayoutResult = layout,
                    color = lerp(normalColor, activeColor, glyph.active),
                    topLeft = Offset((size.width - layout.size.width) / 2f, glyph.y - layout.size.height / 2f),
                    alpha = glyph.alpha,
                )
            }
        }
    })
}

internal data class RailGlyph(val y: Float, val alpha: Float, val active: Float, val disc: Float)

internal class RailMorph(
    private val from: Map<String, RailGlyph>,
    val to: Map<String, RailGlyph>,
    val reduced: Boolean,
) {
    val letters = (from.keys + to.keys).toList()
    val duration = when {
        reduced -> Motion.REDUCED_MS
        from.keys != to.keys || from.any { (key, a) -> a.y != to[key]?.y || a.alpha != 1f } -> Motion.NAVIGATION_MS
        else -> Motion.QUICK_MS
    }

    fun at(key: String, ms: Float): RailGlyph {
        val previous = from[key]
        val next = to[key]
        val a = previous ?: next!!.copy(alpha = 0f)
        val b = next ?: a.copy(alpha = 0f, active = 0f, disc = 0f)
        if (a == b || ms >= duration) return b
        fun progress(length: Int) = (ms / (if (reduced) Motion.REDUCED_MS else length)).coerceIn(0f, 1f)
        val position = if (reduced) 1f else Motion.NavigationEasing.transform(progress(Motion.NAVIGATION_MS))
        val fade = FastOutSlowInEasing.transform(progress(Motion.APPEAR_MS))
        val highlight = FastOutSlowInEasing.transform(progress(Motion.QUICK_MS))
        return RailGlyph(
            a.y + (b.y - a.y) * position,
            a.alpha + (b.alpha - a.alpha) * fade,
            a.active + (b.active - a.active) * highlight,
            a.disc + (b.disc - a.disc) * highlight,
        )
    }

    fun snapshot(ms: Float): Map<String, RailGlyph> =
        letters.associateWith { at(it, ms) }.filterValues { it.alpha > 0f }
}
