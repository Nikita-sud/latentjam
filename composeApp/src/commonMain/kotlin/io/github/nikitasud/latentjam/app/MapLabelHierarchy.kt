/*
 * Copyright (c) 2026 LatentJam Project
 * SPDX-License-Identifier: Apache-2.0
 */
package io.github.nikitasud.latentjam.app

import androidx.compose.ui.geometry.Offset
import androidx.compose.ui.unit.IntSize
import io.github.nikitasud.latentjam.smart.Genres
import io.github.nikitasud.latentjam.smart.cluster.LibraryWorld
import io.github.nikitasud.latentjam.smart.cluster.LibraryWorldNameSource
import io.github.nikitasud.latentjam.smart.cluster.TrackClustering
import kotlin.math.hypot

/**
 * A coarse geographic parent label summarizing two or more nearby sub-clusters in the same broad
 * musical family when zoomed out ([zoom < splitZoom]), swapping to its fine children as you zoom in.
 */
internal data class MapMacroLabel(
    val name: String,
    val primaryRegion: Int,
    val childRegions: Set<Int>,
    val center: Offset,
    val totalTracks: Int,
    val splitZoom: Float,
)

private const val MAX_MACRO_SPATIAL_DIAMETER = 0.40f
private const val MIN_OVERVIEW_STANDALONE_TRACKS = 25
private const val MID_OVERVIEW_STANDALONE_TRACKS = 15
private const val TINY_STANDALONE_MIN_ZOOM = 1.85f
private const val MID_STANDALONE_MIN_ZOOM = 1.45f

internal fun buildMapMacroLabels(
    regions: List<LibraryWorld>,
    centroids: List<Pair<Int, Offset>>,
): List<MapMacroLabel> {
    if (regions.size < 2 || centroids.isEmpty()) return emptyList()
    val centerOf = centroids.toMap()

    data class Leaf(val region: Int, val center: Offset, val tracks: Int, val familyKey: String, val display: String)

    val byFamily = LinkedHashMap<String, MutableList<Leaf>>()
    regions.forEachIndexed { region, world ->
        val center = centerOf[region] ?: return@forEachIndexed
        val family = macroFamilyTitle(world) ?: return@forEachIndexed
        val key = family.lowercase()
        byFamily.getOrPut(key) { mutableListOf() } += Leaf(region, center, world.tracks.size, key, family)
    }

    val macros = mutableListOf<MapMacroLabel>()
    for ((_, leaves) in byFamily) {
        if (leaves.size < 2) continue
        val sorted = leaves.sortedByDescending { it.tracks }
        val displayFamily = sorted.firstOrNull { it.display != it.familyKey }?.display ?: sorted.first().display
        val assigned = BooleanArray(sorted.size)
        for (seedIdx in sorted.indices) {
            if (assigned[seedIdx]) continue
            assigned[seedIdx] = true
            val group = mutableListOf(sorted[seedIdx])
            for (candIdx in sorted.indices) {
                if (assigned[candIdx]) continue
                val cand = sorted[candIdx]
                if (group.all { member -> distance(member.center, cand.center) <= MAX_MACRO_SPATIAL_DIAMETER }) {
                    assigned[candIdx] = true
                    group += cand
                }
            }
            if (group.size < 2) continue

            val totalTracks = group.sumOf { it.tracks }.coerceAtLeast(1)
            val weightedX = group.sumOf { it.center.x.toDouble() * it.tracks } / totalTracks
            val weightedY = group.sumOf { it.center.y.toDouble() * it.tracks } / totalTracks
            var maxSpan = 0f
            for (i in group.indices) {
                for (j in i + 1 until group.size) {
                    val d = distance(group[i].center, group[j].center)
                    if (d > maxSpan) maxSpan = d
                }
            }
            // Tighter clusters stay merged slightly deeper into zoom before splitting apart.
            val splitZoom = (0.44f / maxSpan.coerceAtLeast(0.14f)).coerceIn(1.65f, 2.65f)
            macros += MapMacroLabel(
                name = displayFamily,
                primaryRegion = group.first().region,
                childRegions = group.mapTo(LinkedHashSet()) { it.region },
                center = Offset(weightedX.toFloat(), weightedY.toFloat()),
                totalTracks = totalTracks,
                splitZoom = splitZoom,
            )
        }
    }
    val sortedMacros = macros.sortedByDescending { it.totalTracks }.toMutableList()
    val nameCounts = sortedMacros.groupingBy { it.name.lowercase() }.eachCount()
    if (nameCounts.values.any { it > 1 }) {
        val usedNames = sortedMacros.mapTo(HashSet()) { it.name.lowercase() }
        val seen = HashSet<String>()
        for (i in sortedMacros.indices) {
            val macro = sortedMacros[i]
            val key = macro.name.lowercase()
            if (nameCounts.getValue(key) <= 1 || seen.add(key)) continue
            val secondary = secondaryMacroLabel(macro, regions) ?: continue
            val candidate = "${macro.name} / $secondary"
            if (candidate.lowercase() !in usedNames) {
                usedNames += candidate.lowercase()
                sortedMacros[i] = macro.copy(name = candidate)
            }
        }
    }
    return sortedMacros
}

private fun secondaryMacroLabel(macro: MapMacroLabel, regions: List<LibraryWorld>): String? {
    val base = macro.name.lowercase()
    val familyVotes = LinkedHashMap<String, Int>()
    val familyDisplay = HashMap<String, String>()
    val rawVotes = LinkedHashMap<String, Pair<String, Int>>()
    for (region in macro.childRegions) {
        val world = regions.getOrNull(region) ?: continue
        for (track in world.tracks) {
            for (raw in Genres.rawList(track.genre)) {
                val lower = raw.lowercase()
                val family = Genres.normalize(raw)
                if (family != null && family != base) {
                    familyVotes[family] = (familyVotes[family] ?: 0) + 1
                    if (Genres.aliasFamily(raw) == null && family !in familyDisplay) {
                        familyDisplay[family] = raw
                    }
                }
                if (lower != base) {
                    val existing = rawVotes[lower]
                    rawVotes[lower] = (existing?.first ?: raw) to ((existing?.second ?: 0) + 1)
                }
            }
        }
    }
    val topFamily = familyVotes.maxByOrNull { it.value }
        ?.takeIf { it.value >= TrackClustering.MIN_CLUSTER_SIZE }
        ?.key
        ?.let { key ->
            familyDisplay[key] ?: key.replaceFirstChar { ch -> if (ch.isLowerCase()) ch.titlecase() else ch.toString() }
        }
    if (topFamily != null) return topFamily
    return rawVotes.values
        .filter { it.second >= TrackClustering.MIN_CLUSTER_SIZE }
        .maxByOrNull { it.second }
        ?.first
}

internal fun standaloneMinZoom(world: LibraryWorld?): Float = when {
    world == null -> 1f
    world.nameSource == LibraryWorldNameSource.GENERIC && world.semanticTitle == null -> TINY_STANDALONE_MIN_ZOOM
    world.tracks.size < MID_OVERVIEW_STANDALONE_TRACKS -> TINY_STANDALONE_MIN_ZOOM
    world.tracks.size < MIN_OVERVIEW_STANDALONE_TRACKS -> MID_STANDALONE_MIN_ZOOM
    else -> 1f
}

/**
 * Builds the zoom-aware [MapLabelAnchor] priority list.
 *
 * Unselected multi-pocket families show a single coarse [MapMacroLabel] at overview zoom (`zoom < splitZoom`),
 * while whichever exact child region is [selectedRegion] always shows its own fine label at `zoom = 1f`
 * (suppressing its parent macro pill while selected so the highlighted pill matches the accented dots and
 * the bottom region card, and tapping it never switches selection to `primaryRegion`).
 */
internal fun buildMapLabelAnchors(
    centroids: List<Pair<Int, Offset>>,
    centroidSizes: Map<Int, IntSize>,
    macroLabels: List<MapMacroLabel>,
    macroSizes: List<IntSize>,
    macroChildLookup: Map<Int, Pair<MapMacroLabel, Int>>,
    selectedRegion: Int,
    regions: List<LibraryWorld>,
    padW: Float,
    padH: Float,
): List<MapLabelAnchor> {
    val anchors = ArrayList<Pair<Int, MapLabelAnchor>>(centroids.size + macroLabels.size)
    macroLabels.forEachIndexed { index, macro ->
        if (selectedRegion in macro.childRegions) return@forEachIndexed
        val size = macroSizes.getOrNull(index) ?: return@forEachIndexed
        val priority = 1_000_000 - macro.totalTracks
        anchors += priority to MapLabelAnchor(
            region = macro.primaryRegion,
            centre = macro.center,
            width = size.width + padW,
            height = size.height + padH,
            labelId = -1 - index,
            minZoom = 1f,
            maxZoom = macro.splitZoom,
        )
    }
    centroids.forEach { (region, centre) ->
        val size = centroidSizes[region] ?: return@forEach
        val parent = macroChildLookup[region]?.first
        val world = regions.getOrNull(region)
        val minZoom = when {
            region == selectedRegion -> 1f
            parent != null -> parent.splitZoom
            else -> standaloneMinZoom(world)
        }
        val trackCount = world?.tracks?.size ?: 0
        val priority = (if (region == selectedRegion) 0 else 1_000_000) - trackCount
        anchors += priority to MapLabelAnchor(
            region = region,
            centre = centre,
            width = size.width + padW,
            height = size.height + padH,
            labelId = region,
            minZoom = minZoom,
            maxZoom = Float.POSITIVE_INFINITY,
        )
    }
    return anchors.sortedBy { it.first }.map { it.second }
}

private fun macroFamilyTitle(world: LibraryWorld): String? {
    if (world.nameSource == LibraryWorldNameSource.GENERIC || world.semanticTitle?.fromSound == false) return null
    val votes = LinkedHashMap<String, Int>()
    val displayFor = HashMap<String, String>()
    for (track in world.tracks) {
        for (raw in Genres.rawList(track.genre)) {
            val family = Genres.normalize(raw) ?: continue
            votes[family] = (votes[family] ?: 0) + 1
            if (Genres.aliasFamily(raw) == null && family !in displayFor) {
                displayFor[family] = raw
            }
        }
    }
    val top = votes.maxByOrNull { it.value } ?: return null
    val floor = maxOf(TrackClustering.MIN_CLUSTER_SIZE, (world.tracks.size * 35) / 100)
    if (top.value < floor) return null
    return displayFor[top.key]
        ?: top.key.replaceFirstChar { ch -> if (ch.isLowerCase()) ch.titlecase() else ch.toString() }
}

private fun distance(a: Offset, b: Offset): Float = hypot(a.x - b.x, a.y - b.y)
