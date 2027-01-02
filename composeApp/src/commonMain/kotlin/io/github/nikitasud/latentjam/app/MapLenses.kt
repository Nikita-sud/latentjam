/*
 * Copyright (c) 2026 LatentJam Project
 * SPDX-License-Identifier: Apache-2.0
 */
package io.github.nikitasud.latentjam.app

import io.github.nikitasud.latentjam.history.LibraryListening
import io.github.nikitasud.latentjam.smart.TrackId
import kotlin.math.pow

/** Which fact the Map is currently painting. */
enum class MapLens { WORLDS, PLAYS, NEVER_PLAYED, SKIPS }

/** Whether the "Show on the Map" request numbered [request] is still to be acted on; [applied] is the last that was. */
internal fun mapFocusPending(request: Int, applied: Int): Boolean = request != applied

/** One track's position and listening signal, everything a dot needs and nothing more. */
data class MapDot(
    val trackId: TrackId,
    val x: Float,
    val y: Float,
    /** The region that claimed this track, or [NO_REGION] if none did. */
    val region: Int,
    val plays: Int,
    val skipRate: Float,
    /** The starts that were not skipped: what the Plays lens shades by, against the most of any track. */
    val listens: Int = plays,
) {
    val claimed: Boolean get() = region != NO_REGION

    companion object {
        /**
         * [region] for a track no region claimed.
         *
         * `LibraryWorlds` admits a track to a region only on evidence, and drops it at five separate
         * points otherwise: confidence trimming with no backfill, a cluster whose confident
         * remainder is under `MIN_CLUSTER_SIZE`, a thin music subgroup, a name whose claim the track
         * does not satisfy (`admitted = tracks.filter(label.accepts)`), and a thin special-content
         * route. Every one of those is right for *naming* a region — and on a real 877-track library
         * they together left 90 tracks, better than a tenth of it, in no region at all.
         *
         * Those 90 used to be dropped from the map entirely: no dot, and absent from its counts, on
         * a page whose whole claim is to be "the library as a place". They are drawn now, in the
         * neutral ink the legend already calls "the rest of your library", which is exactly what
         * they are. Deliberately negative so it can never collide with a real region index (region
         * ids are indices into `regions`), and so the `dot.region == selectedRegion` tests in [ink]
         * and [radius] keep an unclaimed dot neutral and small without needing a special case.
         */
        const val NO_REGION: Int = -1
    }
}

/**
 * A dot's ink, named by role rather than by colour so the palette lives in the theme and this file
 * stays testable without Compose.
 */
sealed interface MapInk {
    data object Neutral : MapInk
    data object Accent : MapInk
    /** Cool sequential ramp, 0 = nearest the surface. */
    data class Ramp(val step: Int) : MapInk
    /** Warm sequential ramp, used where the quantity is unwelcome. */
    data class WarmRamp(val step: Int) : MapInk
}

enum class MapLegend { REGION_SELECTION, PLAY_RAMP, NEVER_PLAYED_KEY, SKIP_RAMP }

/**
 * Every colour and size decision the Map makes.
 *
 * The governing rule, forced by accessibility rather than taste: a scatter plot supports only three
 * categorical hues at colourblind-safe separation across all pairs, and a library clusters into
 * eight or more regions. Colouring regions by hue is therefore not on the table, so **colour always
 * encodes a number** and identity is carried by the selection state and the labels.
 */
object MapLenses {

    /** Steps in each sequential ramp. */
    const val RAMP_STEPS: Int = 6

    /** Below this many plays the statistical lenses cannot say anything true. */
    const val MIN_EVENTS_FOR_STATS: Int = 50

    private const val BASE_RADIUS = 2.2f

    /**
     * An unclaimed track's dot, on every lens: the same size an unselected region's dot has on the
     * Worlds lens, so the library it is part of reads as quiet background rather than as a mark
     * competing with whatever the current lens is actually about.
     */
    private const val UNCLAIMED_RADIUS = 1.8f

    // A pan/zoom redraw can classify thousands of dots every frame. Reuse the finite ramp values
    // instead of allocating one data-class instance per coloured dot per frame.
    private val rampInks = List(RAMP_STEPS, MapInk::Ramp)
    private val warmRampInks = List(RAMP_STEPS, MapInk::WarmRamp)

    /** Back to front. Hollow ungrouped markers sit behind members, the active group above both. */
    internal fun layer(lens: MapLens, dot: MapDot, selected: Int): Int = when {
        !dot.claimed -> 0
        lens == MapLens.WORLDS && dot.region == selected -> 2
        else -> 1
    }

    fun ink(lens: MapLens, dot: MapDot, selectedRegion: Int, maxPlays: Int): MapInk =
        // An unclaimed track is drawn on every lens but counted by none of them: the listening
        // figures each headline quotes come from LibraryListeningStats.summarize, which is keyed by
        // region, so a track no region claimed is absent from all of them. Painting such a track into
        // a ramp would put colour on the plot that the sentence above it does not account for -- 91
        // tracks' worth on a real library, e.g. more accented "never played" dots than the "342"
        // beside them. Neutral says what is true of it here: present, and outside this statistic.
        // (RAMP_FLOOR_ALPHA keeps Neutral distinguishable from a ramp's own zero step, so this reads
        // as "not counted" rather than as "counted, lowest value".)
        if (!dot.claimed) MapInk.Neutral else inkOfClaimed(lens, dot, selectedRegion, maxPlays)

    private fun inkOfClaimed(
        lens: MapLens,
        dot: MapDot,
        selectedRegion: Int,
        maxPlays: Int,
    ): MapInk = when (lens) {
        MapLens.WORLDS -> if (dot.region == selectedRegion) MapInk.Accent else MapInk.Neutral
        MapLens.PLAYS -> if (dot.listens <= 0) {
            MapInk.Neutral
        } else {
            // Compressed so the long tail of once-played tracks still separates from the top.
            val fraction = (dot.listens.toFloat() / maxOf(maxPlays, 1)).coerceIn(0f, 1f)
            rampInks[step(fraction.pow(0.4f))]
        }
        MapLens.NEVER_PLAYED -> if (dot.plays <= 0) MapInk.Accent else MapInk.Neutral
        MapLens.SKIPS -> if (dot.plays <= 0) {
            MapInk.Neutral
        } else {
            warmRampInks[step(dot.skipRate.coerceIn(0f, 1f))]
        }
    }

    fun radius(lens: MapLens, dot: MapDot, selectedRegion: Int): Float = when {
        // Size follows colour for the same reason (see [ink]): on the never-played lens size is half
        // the encoding, so leaving an uncounted track at the large "never played" radius would make
        // it read as one of the tracks that figure counts.
        !dot.claimed -> UNCLAIMED_RADIUS
        lens == MapLens.NEVER_PLAYED -> if (dot.plays <= 0) 3.0f else 1.6f
        lens == MapLens.WORLDS -> if (dot.region == selectedRegion) 2.8f else 1.8f
        else -> BASE_RADIUS
    }

    fun legend(lens: MapLens): MapLegend = when (lens) {
        MapLens.WORLDS -> MapLegend.REGION_SELECTION
        MapLens.PLAYS -> MapLegend.PLAY_RAMP
        MapLens.NEVER_PLAYED -> MapLegend.NEVER_PLAYED_KEY
        MapLens.SKIPS -> MapLegend.SKIP_RAMP
    }

    /**
     * Unplayed is a useful filter as soon as listening separates heard and unheard tracks, even
     * when every region is too small for a comparative headline. Plays and Skips remain gated by
     * enough events, and Skips still needs a region with enough played tracks for its comparison.
     */
    fun availableLenses(
        listening: LibraryListening,
        minEvents: Int = MIN_EVENTS_FOR_STATS,
    ): List<MapLens> {
        val plays = listening.regions.sumOf { it.plays }
        return buildList {
            add(MapLens.WORLDS)
            // Enough starts, and at least one of them heard: starts that were all skipped leave nothing to shade by.
            if (plays >= minEvents && listening.maxPlays > 0) add(MapLens.PLAYS)
            if (plays > 0 && listening.neverPlayed > 0) add(MapLens.NEVER_PLAYED)
            if (plays >= minEvents && listening.skippiestRegion != null) add(MapLens.SKIPS)
        }
    }

    /** Buckets a fraction already clamped to 0f..1f into 0 until [RAMP_STEPS]. */
    private fun step(fraction: Float): Int =
        (fraction * RAMP_STEPS).toInt().coerceIn(0, RAMP_STEPS - 1)
}

/** A bit per dot in paint order. Only the Worlds lens changes layers on selection. */
internal class MapDotLayers(dots: List<MapDot>, lens: MapLens, selected: Int) {
    val masks = Array(3) { LongArray(wordCount(dots.size)) }

    init {
        dots.forEachIndexed { index, dot ->
            val layer = MapLenses.layer(lens, dot, selected)
            masks[layer].setBit(index)
        }
    }
}

private fun wordCount(size: Int) = (size + 63) / 64

private fun LongArray.setBit(index: Int) {
    val word = index / 64
    this[word] = this[word] or (1L shl (index % 64))
}

/**
 * Prefix masks for the 16 columns and rows cost about 42 KiB at the 10,000-track limit.
 * XOR of two prefixes gives the cells between them. Reading their intersection from low
 * bits to high preserves the original order within each layer without sorting on a pinch.
 * Queries and the single cached result belong to the UI thread.
 */
internal class MapDotIndex(dots: List<MapDot>) {
    private val columns = Array(GRID_SIDE + 1) { LongArray(wordCount(dots.size)) }
    private val rows = Array(GRID_SIDE + 1) { LongArray(wordCount(dots.size)) }
    private val visible = LongArray(wordCount(dots.size))
    private val originalOrder = arrayOf(columns.last())
    private var cachedLeft = -1
    private var cachedTop = -1
    private var cachedRight = -1
    private var cachedBottom = -1
    private var cachedLayers: MapDotLayers? = null
    private var cachedIndices = IntArray(0)

    init {
        dots.forEachIndexed { index, dot ->
            if (!dot.x.isFinite() || !dot.y.isFinite()) return@forEachIndexed
            columns[cell(dot.x) + 1].setBit(index)
            rows[cell(dot.y) + 1].setBit(index)
        }
        for (i in 1..GRID_SIDE) {
            for (word in visible.indices) {
                columns[i][word] = columns[i][word] or columns[i - 1][word]
                rows[i][word] = rows[i][word] or rows[i - 1][word]
            }
        }
    }

    /** Candidate indices; the renderer applies its exact circle-edge clipping afterwards. */
    fun visibleIndices(
        width: Float,
        height: Float,
        zoom: Float,
        panX: Float,
        panY: Float,
        paddingPx: Float,
        layers: MapDotLayers? = null,
    ): IntArray {
        if (width <= 0f || height <= 0f || zoom <= 0f) return EMPTY
        val left = cell((-panX - paddingPx) / (width * zoom))
        val top = cell((-panY - paddingPx) / (height * zoom))
        val right = cell((width - panX + paddingPx) / (width * zoom))
        val bottom = cell((height - panY + paddingPx) / (height * zoom))
        if (left == cachedLeft && top == cachedTop && right == cachedRight && bottom == cachedBottom &&
            layers === cachedLayers
        ) return cachedIndices

        var count = 0
        for (word in visible.indices) {
            val x = columns[right + 1][word] xor columns[left][word]
            val y = rows[bottom + 1][word] xor rows[top][word]
            visible[word] = x and y
            count += visible[word].countOneBits()
        }
        val indices = IntArray(count)
        var next = 0
        for (layer in layers?.masks ?: originalOrder) {
            for (word in visible.indices) {
                var bits = visible[word] and layer[word]
                while (bits != 0L) {
                    indices[next++] = word * 64 + bits.countTrailingZeroBits()
                    bits = bits and (bits - 1)
                }
            }
        }
        cachedLeft = left
        cachedTop = top
        cachedRight = right
        cachedBottom = bottom
        cachedLayers = layers
        cachedIndices = indices
        return indices
    }

    private fun cell(value: Float): Int = (value * GRID_SIDE).toInt().coerceIn(0, GRID_SIDE - 1)

    private companion object {
        const val GRID_SIDE = 16
        val EMPTY = IntArray(0)
    }
}
