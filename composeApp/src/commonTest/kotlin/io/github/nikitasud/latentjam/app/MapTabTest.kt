/*
 * Copyright (c) 2026 LatentJam Project
 * SPDX-License-Identifier: Apache-2.0
 */
package io.github.nikitasud.latentjam.app

import androidx.compose.ui.geometry.Offset
import androidx.compose.ui.unit.Density
import io.github.nikitasud.latentjam.history.LibraryListening
import io.github.nikitasud.latentjam.history.RegionListening
import io.github.nikitasud.latentjam.smart.TrackDescriptor
import io.github.nikitasud.latentjam.smart.TrackId
import io.github.nikitasud.latentjam.smart.cluster.LibraryWorld
import io.github.nikitasud.latentjam.smart.cluster.LibraryWorldNameSource
import io.github.nikitasud.latentjam.smart.cluster.LibraryWorldSemanticTitle
import kotlin.test.Test
import kotlin.test.assertEquals
import kotlin.test.assertFalse
import kotlin.test.assertNull
import kotlin.test.assertSame
import kotlin.test.assertNotSame
import kotlin.test.assertTrue

/**
 * Covers the pure helpers [MapTab] draws with: [screenPosition] (the zoom/pan transform shared by
 * the `Canvas` draw loop and hit-testing), [nearest] (hit-testing), and [largestRegionCentroids]
 * (label placement). Everything else in `MapTab.kt` is a `@Composable` and is not exercised here.
 */
class MapTabTest {

    private fun dot(trackId: String = "t", x: Float = 0.5f, y: Float = 0.5f, region: Int = 0) =
        MapDot(TrackId(trackId), x, y, region, plays = 0, skipRate = 0f)

    @Test
    fun `an interrupted cold map build returns to indexing`() {
        assertEquals(
            MapPageState.Indexing,
            MapPageState.Building.afterInterruptedMapBuild(),
        )
    }

    @Test
    fun `an interrupted warm map build keeps its page and clears the spinner`() {
        val ready = MapPageState.Ready(page(emptyList()), rebuilding = true)

        assertEquals(
            ready.copy(rebuilding = false),
            ready.afterInterruptedMapBuild(),
        )
    }

    @Test
    fun `starting a build keeps a warm page but uses a placeholder when cold`() {
        val warm = MapPageState.Ready(page(emptyList()))

        assertEquals(warm.copy(rebuilding = true), warm.duringMapBuild())
        assertEquals(MapPageState.Building, MapPageState.Indexing.duringMapBuild())
    }

    @Test
    fun `small regions use a total-only unplayed headline instead of inventing a darkest region`() {
        val small = page(emptyList()).copy(
            regionNames = listOf("Quiet Orbit", "Amber Lane", "Glass Harbour", "Neon Field"),
            listening = LibraryListening(
                trackCount = 16, neverPlayed = 8, tracksForHalfOfPlays = 3,
                regions = List(4) { RegionListening(it, 4, 2, 100, 0.1f) },
                darkestRegion = null, skippiestRegion = null, maxPlays = 50,
            ),
        )

        assertTrue(MapLens.NEVER_PLAYED in MapLenses.availableLenses(small.listening))
        assertNull(unplayedHeadlineRegion(small))
    }

    @Test
    fun `missing names or missing region stats fall back to the total-only unplayed headline`() {
        val base = page(emptyList())
        val missingName = base.copy(listening = base.listening.copy(
            darkestRegion = 0, regions = listOf(RegionListening(0, 10, 5, 50, 0f)),
        ))
        val missingStats = base.copy(
            regionNames = listOf("Quiet Orbit"),
            listening = base.listening.copy(darkestRegion = 0),
        )

        val fullyPlayed = base.copy(
            regionNames = listOf("Quiet Orbit"),
            listening = base.listening.copy(
                darkestRegion = 0, regions = listOf(RegionListening(0, 10, 0, 50, 0f)),
            ),
        )

        assertNull(unplayedHeadlineRegion(missingName))
        assertNull(unplayedHeadlineRegion(missingStats))
        assertNull(unplayedHeadlineRegion(fullyPlayed))
    }

    @Test
    fun `a supported named unplayed comparison looks up region identity instead of list position`() {
        val base = page(emptyList())
        val target = RegionListening(2, 12, 9, 50, 0f)
        val supported = base.copy(
            regionNames = listOf("Amber Lane", "Neon Field", "Quiet Orbit"),
            listening = base.listening.copy(darkestRegion = 2, regions = listOf(target)),
        )

        assertEquals(target, unplayedHeadlineRegion(supported))
    }

    @Test
    fun `pinch keeps the point beneath the gesture centroid in place`() {
        val current = MapViewport(2f, -100f, -80f)
        val centroid = Offset(400f, 300f)
        val target = dot(x = 0.3125f, y = 0.31666666f)
        val before = screenPosition(target, 800f, 600f, current.zoom, current.panX, current.panY)

        val after = transformMapViewport(current, centroid, Offset.Zero, 1.5f, 800f, 600f)
        val transformed = screenPosition(target, 800f, 600f, after.zoom, after.panX, after.panY)

        assertEquals(before.x, transformed.x, absoluteTolerance = 0.001f)
        assertEquals(before.y, transformed.y, absoluteTolerance = 0.001f)
        assertEquals(3f, after.zoom)
    }

    @Test
    fun `pinch and pan use the clamped zoom factor at the zoom limit`() {
        val current = MapViewport(5f, -1000f, -800f)
        val result = transformMapViewport(current, Offset(400f, 300f), Offset(20f, -10f), 2f, 800f, 600f)

        assertEquals(6f, result.zoom)
        assertEquals(-1260f, result.panX, absoluteTolerance = 0.001f)
        assertEquals(-1030f, result.panY, absoluteTolerance = 0.001f)
    }

    @Test
    fun `zooming back to overview removes all pan and cannot strand the map`() {
        val result = transformMapViewport(
            MapViewport(2f, -600f, -400f), Offset(700f, 500f), Offset(-50f, 40f), 0.1f, 800f, 600f,
        )

        assertEquals(MapViewport(1f, 0f, 0f), result)
    }

    @Test
    fun `label collisions preserve the first priority region instead of overprinting names`() {
        val selected = MapLabelAnchor(2, Offset(0.5f, 0.5f), 180f, 30f)
        val other = MapLabelAnchor(0, Offset(0.52f, 0.5f), 180f, 30f)
        val labels = mapLabelPlacements(listOf(selected, other), 800f, 600f, 1f, 0f, 0f, 6f)

        assertEquals(listOf(2), labels.map { it.region })
        assertTrue(labels.single().bounds.contains(Offset(400f, 300f)))
    }

    @Test
    fun `zoom reveals nearby labels when their names can fit separately`() {
        val anchors = listOf(
            MapLabelAnchor(0, Offset(0.4f, 0.5f), 120f, 30f),
            MapLabelAnchor(1, Offset(0.5f, 0.5f), 120f, 30f),
        )
        val overview = mapLabelPlacements(anchors, 800f, 600f, 1f, 0f, 0f, 6f)
        val zoomed = mapLabelPlacements(anchors, 800f, 600f, 2f, -320f, -300f, 6f)

        assertEquals(1, overview.size)
        assertEquals(listOf(0, 1), zoomed.map { it.region })
        assertFalse(zoomed[0].bounds.overlaps(zoomed[1].bounds))
    }

    @Test
    fun `repainting a stationary map reuses label hit bounds and collision results`() {
        val layout = MapLabelLayout(listOf(
            MapLabelAnchor(0, Offset(0.4f, 0.5f), 120f, 30f),
            MapLabelAnchor(1, Offset(0.5f, 0.5f), 120f, 30f),
        ))
        val first = layout.placements(800f, 600f, 1f, 0f, 0f, 6f)

        repeat(60) {
            assertSame(first, layout.placements(800f, 600f, 1f, 0f, 0f, 6f))
        }
        assertEquals(listOf(0), first.map { it.region })
        assertTrue(first.single().bounds.contains(Offset(320f, 300f)))

        // Zoom separates these labels; tap bounds must update along with the painted labels.
        val zoomed = layout.placements(800f, 600f, 2f, -320f, -300f, 6f)
        assertEquals(listOf(0, 1), zoomed.map { it.region })
        assertTrue(zoomed[1].bounds.contains(Offset(480f, 300f)))
        assertSame(zoomed, layout.placements(800f, 600f, 2f, -320f, -300f, 6f))
    }

    @Test
    fun `label cache invalidates each geometry input and cannot retain an old tap target`() {
        val anchors = listOf(MapLabelAnchor(0, Offset(0.5f, 0.5f), 120f, 30f))
        val base = listOf(800f, 600f, 2f, -320f, -300f, 6f)
        for (changed in base.indices) {
            val layout = MapLabelLayout(anchors)
            fun place(values: List<Float>) = layout.placements(
                values[0], values[1], values[2], values[3], values[4], values[5],
            )
            val first = place(base)
            val altered = base.toMutableList().also { it[changed] += 1f }
            val second = place(altered)
            assertNotSame(first, second, "geometry input $changed")
            assertEquals(
                mapLabelPlacements(anchors, altered[0], altered[1], altered[2], altered[3], altered[4], altered[5]),
                second,
            )
            assertEquals(first, place(base))
        }
    }

    @Test
    fun `changing label selection or measurements creates a fresh collision layout`() {
        val first = MapLabelAnchor(0, Offset(0.5f, 0.5f), 120f, 30f)
        val second = MapLabelAnchor(1, Offset(0.55f, 0.5f), 120f, 30f)
        fun place(anchors: List<MapLabelAnchor>) =
            MapLabelLayout(anchors).placements(800f, 600f, 1f, 0f, 0f, 6f)

        assertEquals(listOf(0), place(listOf(first, second)).map { it.region })
        assertEquals(listOf(1), place(listOf(second, first)).map { it.region })
        assertEquals(listOf(0, 1), place(listOf(first.copy(width = 20f), second.copy(width = 20f))).map { it.region })
    }

    @Test
    fun `label visibility follows space instead of a fixed five region ceiling`() {
        val anchors = (0..8).map { region ->
            MapLabelAnchor(region, Offset((region % 3 + 1) / 4f, (region / 3 + 1) / 4f), 80f, 30f)
        }
        val labels = mapLabelPlacements(anchors, 800f, 600f, 1f, 0f, 0f, 6f)

        assertEquals(9, labels.size)
    }

    @Test
    fun `an offscreen label does not consume visible label space`() {
        val anchors = listOf(
            MapLabelAnchor(0, Offset(0.1f, 0.5f), 120f, 30f),
            MapLabelAnchor(1, Offset(0.5f, 0.5f), 120f, 30f),
        )
        val labels = mapLabelPlacements(anchors, 800f, 600f, 2f, -320f, -300f, 6f)

        assertEquals(listOf(1), labels.map { it.region })
    }

    // Pins the one formula both the Canvas draw loop and `nearest` share: a dot at (0.25, 0.75) on
    // an 800x600 canvas, zoomed 2x and panned by (50, -20), lands at exactly (450, 880). If a future
    // change edits this formula, every caller moves together or this test catches the drift.
    @Test
    fun `screenPosition places a dot using the zoom and pan transform`() {
        val target = dot(x = 0.25f, y = 0.75f)

        val position = screenPosition(target, width = 800f, height = 600f, zoom = 2f, panX = 50f, panY = -20f)

        assertEquals(Offset(450f, 880f), position)
    }

    // Derives the expected tap point through screenPosition itself rather than re-deriving the
    // transform by hand, so this test cannot keep passing against a formula that has drifted from
    // the one screenPosition actually implements.
    @Test
    fun `nearest finds a dot under a zoomed and panned tap`() {
        val target = dot(trackId = "target", x = 0.5f, y = 0.5f)
        val decoy = dot(trackId = "decoy", x = 0.0f, y = 0.0f)
        val width = 800
        val height = 600
        val zoom = 2f
        // Pan is constrained to [(1 - zoom) * width, 0]. A positive pan puts the tap beyond the canvas.
        val panX = -50f
        val panY = -20f

        val tap = screenPosition(target, width.toFloat(), height.toFloat(), zoom, panX, panY)

        assertEquals(Offset(750f, 580f), tap)
        val found = nearest(
            listOf(decoy, target),
            tap,
            width,
            height,
            zoom,
            panX,
            panY,
            hitRadiusPx = 24f,
        )
        assertEquals(target, found)
    }

    @Test
    fun `nearest returns the closer of two dots`() {
        val near = dot(trackId = "near", x = 0.1f, y = 0.1f)
        val far = dot(trackId = "far", x = 0.9f, y = 0.9f)

        val found = nearest(
            listOf(far, near),
            tap = Offset(100f, 100f),
            width = 1000,
            height = 1000,
            zoom = 1f,
            panX = 0f,
            panY = 0f,
            hitRadiusPx = 24f,
        )
        assertEquals(near, found)
    }

    // A generous hit target still has an edge. At zoom 1 with no pan, a dot sitting at the origin
    // has its screen centre at (0, 0); a tap 20px right and 10px down is 500 squared-px away
    // (inside a 24px radius, 576 squared-px), and a tap 20px right and 15px down is 625 squared-px
    // away (just outside it). The radius is a plain parameter here, independent of however the
    // caller (density-converted dp, in production) arrives at it.
    @Test
    fun `nearest respects the hit radius boundary`() {
        val target = dot(trackId = "origin", x = 0f, y = 0f)

        val inside = nearest(listOf(target), Offset(20f, 10f), 1, 1, 1f, 0f, 0f, hitRadiusPx = 24f)
        val outside = nearest(listOf(target), Offset(20f, 15f), 1, 1, 1f, 0f, 0f, hitRadiusPx = 24f)

        assertEquals(target, inside)
        assertNull(outside)
    }

    @Test
    fun `nearest returns null when every dot is out of reach`() {
        val target = dot(trackId = "far", x = 0.9f, y = 0.9f)
        val found = nearest(listOf(target), Offset(0f, 0f), 1000, 1000, 1f, 0f, 0f, hitRadiusPx = 24f)
        assertNull(found)
    }

    @Test
    fun `nearest returns null for an empty dot list`() {
        val found = nearest(emptyList(), Offset(100f, 100f), 1000, 1000, 1f, 0f, 0f, hitRadiusPx = 24f)
        assertNull(found)
    }

    // Closes the density finding directly: the same dp constant must resolve to more raw pixels on
    // a denser screen, or the hit target shrinks back to an unreachable sliver on high-density
    // phones exactly as it did when HIT_RADIUS was a raw px literal.
    @Test
    fun `HIT_RADIUS_DP converts to more raw pixels at higher density`() {
        val onePx = with(Density(density = 1f)) { HIT_RADIUS_DP.toPx() }
        val threePx = with(Density(density = 3f)) { HIT_RADIUS_DP.toPx() }

        assertEquals(24f, onePx)
        assertEquals(72f, threePx)
    }

    private fun page(dots: List<MapDot>) = MapPage(
        dots = dots,
        regionNames = List(dots.map { it.region }.distinct().size + 1) { "" },
        listening = LibraryListening(
            trackCount = dots.size,
            neverPlayed = 0,
            tracksForHalfOfPlays = 0,
            regions = emptyList(),
            darkestRegion = null,
            skippiestRegion = null,
            maxPlays = 0,
        ),
    )

    private fun region(index: Int) = RegionListening(
        region = index,
        trackCount = 1,
        neverPlayed = 1,
        plays = 0,
        skipRate = 0f,
    )

    @Test
    fun `region accessibility actions expose named real regions and update selection`() {
        val accessiblePage = MapPage(
            dots = listOf(dot("rock", region = 0), dot("ambient", region = 2)),
            regionNames = listOf("Rock", "", "Ambient", ""),
            listening = LibraryListening(
                trackCount = 2,
                neverPlayed = 2,
                tracksForHalfOfPlays = 0,
                // Duplicate, blank-named, and invalid entries model malformed/stale page data. None
                // should become an ambiguous TalkBack action.
                regions = listOf(region(0), region(2), region(2), region(3), region(-1)),
                darkestRegion = null,
                skippiestRegion = null,
                maxPlays = 0,
            ),
        )
        var selected = -1

        val actions = regionAccessibilityActions(accessiblePage) { selected = it }

        assertEquals(listOf("Rock", "Ambient"), actions.map { it.label })
        assertTrue(actions[1].action())
        assertEquals(2, selected)
    }

    @Test
    fun `region accessibility actions stay below the platform limit of 32`() {
        // Android's Compose bridge throws once a node has 32 custom actions, crashing the app for
        // any accessibility service; real 10,000-track libraries produce about 96 regions.
        val base = page(emptyList())
        val actions = regionAccessibilityActions(base.copy(
            regionNames = List(96) { "Region $it" },
            listening = base.listening.copy(regions = List(96) { region(it) }),
        )) {}

        assertEquals(MAX_REGION_ACCESSIBILITY_ACTIONS, actions.size)
        assertEquals(31, MAX_REGION_ACCESSIBILITY_ACTIONS)
        assertEquals("Region 0", actions.first().label)
    }

    @Test
    fun `largestRegionCentroids ignores a straggler that would drag a mean off the region`() {
        // Three members sit at the origin and one is far away: the mean lands at 0.25 and would
        // label empty space, while the median stays on the bulk of the region.
        val dots = listOf(
            dot("a1", x = 0f, y = 0f, region = 0),
            dot("a2", x = 0f, y = 0f, region = 0),
            dot("a3", x = 0f, y = 0f, region = 0),
            dot("a4", x = 1f, y = 1f, region = 0),
        )
        val centroid = largestRegionCentroids(page(dots), limit = 5).single().second
        assertEquals(Offset(0f, 0f), centroid)
    }

    @Test
    fun `an unclaimed dot selects the region it is nearest to on the map`() {
        val dot = MapDot(TrackId("loose"), x = 0.1f, y = 0.9f, region = MapDot.NO_REGION, plays = 0, skipRate = 0f)
        val centroids = listOf(0 to Offset(0f, 0f), 1 to Offset(0.2f, 0.95f), 2 to Offset(1f, 1f))

        assertEquals(1, nearestRegionTo(dot, centroids))
    }

    @Test
    fun `an unclaimed dot with no regions to point at selects nothing`() {
        val dot = MapDot(TrackId("loose"), x = 0.5f, y = 0.5f, region = MapDot.NO_REGION, plays = 0, skipRate = 0f)

        assertNull(nearestRegionTo(dot, emptyList()))
    }

    @Test
    fun `largestRegionCentroids orders by region size and truncates to the limit`() {
        val dots = listOf(
            dot("a1", region = 0), dot("a2", region = 0), dot("a3", region = 0),
            dot("b1", region = 1),
            dot("c1", region = 2), dot("c2", region = 2),
        )
        val top = largestRegionCentroids(page(dots), limit = 2)
        assertEquals(listOf(0, 2), top.map { it.first })
    }

    // Deliberately picks coordinates exact in binary floating point (0, 1, 0.25, 0.75) so the
    // median compares with assertEquals rather than needing a tolerance.
    @Test
    fun `largestRegionCentroids centres a region between its two middle members`() {
        val dots = listOf(
            dot("a1", x = 0f, y = 0.25f, region = 0),
            dot("a2", x = 1f, y = 0.75f, region = 0),
        )
        val centroids = largestRegionCentroids(page(dots), limit = 5)
        assertEquals(1, centroids.size)
        assertEquals(0, centroids.single().first)
        assertEquals(Offset(0.5f, 0.5f), centroids.single().second)
    }

    @Test
    fun `largestRegionCentroids returns every region when the limit is not reached`() {
        val dots = listOf(dot("a", region = 0), dot("b", region = 1), dot("c", region = 2))
        val centroids = largestRegionCentroids(page(dots), limit = 5)
        assertEquals(3, centroids.size)
    }

    @Test
    fun `largestRegionCentroids returns nothing for an empty page`() {
        assertTrue(largestRegionCentroids(page(emptyList()), limit = 5).isEmpty())
    }

    // The unclaimed set is not a region and has no name to draw. Before this, its dots grouped into a
    // MapDot.NO_REGION "region" that could outrank real ones, take a label slot, then find
    // regionNames.getOrNull(-1) == null and silently draw nothing -- one of five slots wasted.
    @Test
    fun `largestRegionCentroids ignores dots no region claimed`() {
        val dots = listOf(
            dot("u1", region = MapDot.NO_REGION),
            dot("u2", region = MapDot.NO_REGION),
            dot("u3", region = MapDot.NO_REGION),
            dot("a1", region = 0),
        )

        val labelled = largestRegionCentroids(page(dots), limit = 5)

        assertEquals(listOf(0), labelled.map { it.first })
    }

    @Test
    fun `a dot is claimed only when a region took it`() {
        assertTrue(dot("a", region = 0).claimed)
        assertFalse(dot("u", region = MapDot.NO_REGION).claimed)
    }

    private fun world(
        name: String,
        source: LibraryWorldNameSource,
        semanticTitle: LibraryWorldSemanticTitle? = null,
    ) = LibraryWorld(
        name = name,
        tracks = listOf(track("t-$name")),
        nameSource = source,
        semanticTitle = semanticTitle,
    )

    private val semanticLabels = mapOf(
        LibraryWorldSemanticTitle.MEME_VIRAL_AUDIO to "Мемы и вирусные аудиозаписи",
    )

    // The defect this exists for: a real library produced three regions all named "Discovery mix",
    // which on the map meant three identical labels that could not be told apart. Numbering follows
    // the list order, which for the map is its stable size order.
    @Test
    fun `regionDisplayNames numbers every generic region`() {
        val regions = listOf(
            world("Discovery mix", LibraryWorldNameSource.GENERIC),
            world("Rock", LibraryWorldNameSource.GENRE),
            world("Discovery mix", LibraryWorldNameSource.GENERIC),
            world("Discovery mix", LibraryWorldNameSource.GENERIC),
        )

        val names = regionDisplayNames(regions, "Микс открытий", semanticLabels)

        assertEquals(
            listOf("Микс открытий 1", "Rock", "Микс открытий 2", "Микс открытий 3"),
            names,
        )
    }

    @Test
    fun `repeated genre names ignore case and whitespace and keep distinct accessible actions`() {
        val names = regionDisplayNames(
            listOf(world(" Rock ", LibraryWorldNameSource.GENRE), world("rock", LibraryWorldNameSource.GENRE)),
            "Discovery mix", emptyMap(),
        )
        val base = page(emptyList())
        val selected = mutableListOf<Int>()
        val actions = regionAccessibilityActions(base.copy(
            regionNames = names,
            listening = base.listening.copy(regions = listOf(region(0), region(1))),
        )) { selected += it }

        assertEquals(listOf("Rock 1", "rock 2"), names)
        assertEquals(names, actions.map { it.label })
        actions.forEach { assertTrue(it.action()) }
        assertEquals(listOf(0, 1), selected)
    }

    @Test
    fun `repeated decade names are numbered without changing their evidence claim`() {
        val names = regionDisplayNames(
            listOf(world("2020s", LibraryWorldNameSource.DECADE), world("2020s", LibraryWorldNameSource.DECADE)),
            "Discovery mix", emptyMap(),
        )

        assertEquals(listOf("2020s 1", "2020s 2"), names)
    }

    @Test
    fun `generated region ordinals do not collide with literal numbered names`() {
        val names = regionDisplayNames(
            listOf(
                world("Rock", LibraryWorldNameSource.GENRE),
                world("Rock", LibraryWorldNameSource.GENRE),
                world("Rock 1", LibraryWorldNameSource.ARTIST),
            ),
            "Discovery mix", emptyMap(),
        )

        assertEquals(listOf("Rock 2", "Rock 3", "Rock 1"), names)
    }

    // One discovery region has nothing to be told apart from, so a bare "1" would be noise.
    @Test
    fun `regionDisplayNames leaves a lone generic region unnumbered`() {
        val regions = listOf(
            world("Rock", LibraryWorldNameSource.GENRE),
            world("Discovery mix", LibraryWorldNameSource.GENERIC),
        )

        val names = regionDisplayNames(regions, "Микс открытий", semanticLabels)

        assertEquals(listOf("Rock", "Микс открытий"), names)
    }

    // The map used to draw the generator's English "Meme & Viral Audio" while the For You tab beside
    // it showed the localized name for the very same region.
    @Test
    fun `regionDisplayNames localizes a semantic region`() {
        val regions = listOf(
            world(
                "Meme & Viral Audio",
                LibraryWorldNameSource.SEMANTIC,
                LibraryWorldSemanticTitle.MEME_VIRAL_AUDIO,
            ),
        )

        val names = regionDisplayNames(regions, "Микс открытий", semanticLabels)

        assertEquals(listOf("Мемы и вирусные аудиозаписи"), names)
    }

    // A semantic title with no label supplied must still name its region rather than blank it, and an
    // artist or genre name is a proper noun or tag text that no locale file translates.
    @Test
    fun `regionDisplayNames passes through names it cannot improve on`() {
        val regions = listOf(
            world("Ke\$ha • Mix", LibraryWorldNameSource.ARTIST),
            world(
                "Spoken Audio",
                LibraryWorldNameSource.SEMANTIC,
                LibraryWorldSemanticTitle.SPOKEN_AUDIO,
            ),
        )

        val names = regionDisplayNames(regions, "Микс открытий", semanticLabels)

        assertEquals(listOf("Ke\$ha • Mix", "Spoken Audio"), names)
    }

    // A region whose centroid sits near an edge used to have its name drawn centred on that
    // centroid regardless, which put half the text outside the canvas: on a real library the
    // right-hand region's label read "Discovery mi" with the rest cut off by the viewport. The
    // label is a region's only identity on the map (colour cannot carry it), so a half-drawn one
    // fails at the one job it has.
    @Test
    fun `labelTopLeft keeps a label at the right edge fully inside the canvas`() {
        val topLeft = labelTopLeft(
            centre = Offset(1f, 0.5f),
            labelWidth = 200f,
            labelHeight = 40f,
            width = 800f,
            height = 600f,
            zoom = 1f,
            panX = 0f,
            panY = 0f,
            marginPx = 0f,
        )

        assertEquals(Offset(600f, 280f), topLeft)
        assertTrue(topLeft.x + 200f <= 800f)
    }

    // The margin is only spent on labels the clamp actually moved, so it is measured here on the
    // same right-edge label: without it the name ends flush against the screen border and reads as
    // cut off even though it is whole.
    @Test
    fun `labelTopLeft holds a clamped label clear of the edge by the margin`() {
        val topLeft = labelTopLeft(
            centre = Offset(1f, 0.5f),
            labelWidth = 200f,
            labelHeight = 40f,
            width = 800f,
            height = 600f,
            zoom = 1f,
            panX = 0f,
            panY = 0f,
            marginPx = 18f,
        )

        assertEquals(Offset(582f, 280f), topLeft)
    }

    @Test
    fun `labelTopLeft clamps a label past the left and top edges to the corner`() {
        val topLeft = labelTopLeft(
            centre = Offset(0f, 0f),
            labelWidth = 200f,
            labelHeight = 40f,
            width = 800f,
            height = 600f,
            zoom = 1f,
            panX = 0f,
            panY = 0f,
            marginPx = 0f,
        )

        assertEquals(Offset.Zero, topLeft)
    }

    // Clamping must not become a general nudge inward: a label with room to spare stays centred on
    // its own centroid, or every interior label would drift away from the cluster it names.
    @Test
    fun `labelTopLeft leaves an interior label centred on its centroid`() {
        val topLeft = labelTopLeft(
            centre = Offset(0.5f, 0.5f),
            labelWidth = 200f,
            labelHeight = 40f,
            width = 800f,
            height = 600f,
            zoom = 1f,
            panX = 0f,
            panY = 0f,
            marginPx = 0f,
        )

        assertEquals(Offset(300f, 280f), topLeft)
    }

    // Zoom and pan move the centroid exactly as they move a dot, so this derives the expectation
    // from screenPosition rather than re-deriving the transform by hand -- the same guard the
    // `nearest` test above uses, for the same reason.
    @Test
    fun `labelTopLeft follows the zoom and pan transform`() {
        val centre = Offset(0.5f, 0.5f)
        val centreOnScreen = screenPosition(
            dot(x = centre.x, y = centre.y),
            width = 800f,
            height = 600f,
            zoom = 2f,
            panX = -400f,
            panY = -200f,
        )

        val topLeft = labelTopLeft(
            centre = centre,
            labelWidth = 100f,
            labelHeight = 20f,
            width = 800f,
            height = 600f,
            zoom = 2f,
            panX = -400f,
            panY = -200f,
            marginPx = 0f,
        )

        assertEquals(Offset(centreOnScreen.x - 50f, centreOnScreen.y - 10f), topLeft)
    }

    // A label longer than the canvas is wide has no position that fits, and the naive clamp
    // (coerceIn(margin, width - labelWidth - margin)) throws IllegalArgumentException on an upper
    // bound below its lower one rather than drawing anything. Pinning to the leading margin shows as
    // much of the name as there is room for, which is what a reader can use.
    @Test
    fun `labelTopLeft pins a label wider than the canvas to the leading edge`() {
        val topLeft = labelTopLeft(
            centre = Offset(0.5f, 0.5f),
            labelWidth = 200f,
            labelHeight = 40f,
            width = 100f,
            height = 600f,
            zoom = 1f,
            panX = 0f,
            panY = 0f,
            marginPx = 12f,
        )

        assertEquals(Offset(12f, 280f), topLeft)
    }

    // Once zoom/pan has moved a region itself out of view, clamping its name is no longer keeping a
    // visible label readable: it manufactures an edge label for something that is not there. Worse,
    // every offscreen centroid in the same quadrant lands at this exact corner and the names pile up.
    @Test
    fun `visibleLabelTopLeft omits offscreen centroids instead of piling them at an edge`() {
        val common = listOf(Offset(0.1f, 0.1f), Offset(0.2f, 0.2f))

        val legacyClamped = common.map { centre ->
            labelTopLeft(
                centre = centre,
                labelWidth = 100f,
                labelHeight = 20f,
                width = 800f,
                height = 600f,
                zoom = 2f,
                panX = -800f,
                panY = -600f,
                marginPx = 0f,
            )
        }
        val visible = common.map { centre ->
            visibleLabelTopLeft(
                centre = centre,
                labelWidth = 100f,
                labelHeight = 20f,
                width = 800f,
                height = 600f,
                zoom = 2f,
                panX = -800f,
                panY = -600f,
                marginPx = 0f,
            )
        }

        assertEquals(listOf(Offset.Zero, Offset.Zero), legacyClamped)
        visible.forEach(::assertNull)
    }

    @Test
    fun `visibleLabelTopLeft still clamps a visible edge centroid into the viewport`() {
        assertEquals(
            Offset(600f, 280f),
            visibleLabelTopLeft(
                centre = Offset(1f, 0.5f),
                labelWidth = 200f,
                labelHeight = 40f,
                width = 800f,
                height = 600f,
                zoom = 1f,
                panX = 0f,
                panY = 0f,
                marginPx = 0f,
            ),
        )
    }

    private fun track(id: String) = TrackDescriptor(id = TrackId(id))

    // Finding (Important 3) of the final review, spec section 8 row 3: a library too small for
    // TrackClustering to form even one region must fall back to a single unnamed region rather
    // than leave the Map with nothing to key dots against.
    @Test
    fun `mapFallbackRegions covers every laid out track in one region`() {
        val library = listOf(track("a"), track("b"), track("c"))
        val laidOutIds = listOf(TrackId("a"), TrackId("b"), TrackId("c"))

        val regions = mapFallbackRegions(library, laidOutIds)

        assertEquals(1, regions.size)
        assertEquals(laidOutIds, regions.single().tracks.map { it.id })
        assertEquals(LibraryWorldNameSource.GENERIC, regions.single().nameSource)
    }

    // A laid-out id with no matching library track (should not happen in practice, but the
    // function must not crash on it) is simply dropped rather than crashing on a missing lookup.
    @Test
    fun `mapFallbackRegions drops laid out ids with no matching track`() {
        val library = listOf(track("a"))
        val laidOutIds = listOf(TrackId("a"), TrackId("ghost"))

        val regions = mapFallbackRegions(library, laidOutIds)

        assertEquals(listOf(TrackId("a")), regions.single().tracks.map { it.id })
    }

    // An empty overlap between the library and the laid-out ids means there is genuinely nothing
    // to show yet -- the caller (App.kt) must be able to tell this apart from "clustering merely
    // has not run" and keep its existing state instead of treating this as ready.
    @Test
    fun `mapFallbackRegions returns nothing when there is no overlap at all`() {
        val library = listOf(track("a"))
        val laidOutIds = listOf(TrackId("ghost"))

        assertTrue(mapFallbackRegions(library, laidOutIds).isEmpty())
    }

    @Test
    fun `mapFallbackRegions returns nothing for an empty library`() {
        assertTrue(mapFallbackRegions(emptyList(), emptyList()).isEmpty())
    }

    // Final review, IMPORTANT finding: App.kt used to substitute mapFallbackRegions on bare
    // `worlds.isEmpty()`, which is also true in the first seconds after launch -- before
    // LibraryWorlds.discover has ever reported on this library -- not only when it reported and
    // found nothing. This is the exact timing window: `worlds` is empty and `worldLibraryIds` is
    // still whatever it was before this library loaded (its own initial `emptyList()`, or a stale
    // id set from *Rebuild analysis*/*Backup restored*), so it cannot possibly equal `loadedIds`
    // yet. A naive `worlds.isEmpty()` predicate returns true here -- wrongly claiming the fallback
    // applies -- which is precisely what this test proves the real predicate must not do.
    @Test
    fun `mapFallbackShouldApply is false before discovery has reported on this library`() {
        val loadedIds = listOf(TrackId("a"), TrackId("b"))

        val applies = mapFallbackShouldApply(
            worlds = emptyList(),
            worldLibraryIds = emptyList(),
            loadedIds = loadedIds,
        )

        assertFalse(applies, "the naive worlds.isEmpty() check this replaces would wrongly say true")
    }

    // The same "not yet" window reopens after *Rebuild analysis* or *Backup restored*, which reset
    // `worldLibraryIds` to `emptyList()` right alongside `worlds` -- so a library that was already
    // loaded before the reset must still wait for discovery to catch up rather than borrow the
    // fallback using its old (now stale) worldLibraryIds.
    @Test
    fun `mapFallbackShouldApply is false immediately after a rebuild resets worldLibraryIds`() {
        val loadedIds = listOf(TrackId("a"), TrackId("b"), TrackId("c"))

        val applies = mapFallbackShouldApply(
            worlds = emptyList(),
            worldLibraryIds = emptyList(),
            loadedIds = loadedIds,
        )

        assertFalse(applies)
    }

    // Discovery stale for a *different* library (an id set that does not match the currently
    // loaded one -- e.g. a track was added since the last discovery run) must also not borrow the
    // fallback: it is still "not yet", just for a subtler reason than a bare reset.
    @Test
    fun `mapFallbackShouldApply is false when worldLibraryIds names a different library`() {
        val applies = mapFallbackShouldApply(
            worlds = emptyList(),
            worldLibraryIds = listOf(TrackId("a"), TrackId("b")),
            loadedIds = listOf(TrackId("a"), TrackId("b"), TrackId("c")),
        )

        assertFalse(applies)
    }

    // The one case the fallback actually exists for: discovery reported back on exactly this
    // library's id set, and came back with nothing.
    @Test
    fun `mapFallbackShouldApply is true once discovery has genuinely found nothing for this library`() {
        val loadedIds = listOf(TrackId("a"), TrackId("b"))

        val applies = mapFallbackShouldApply(
            worlds = emptyList(),
            worldLibraryIds = loadedIds,
            loadedIds = loadedIds,
        )

        assertTrue(applies)
    }

    // A non-empty `worlds` never needs the fallback, regardless of whether worldLibraryIds happens
    // to match -- real regions always win.
    @Test
    fun `mapFallbackShouldApply is false when worlds are not empty`() {
        val loadedIds = listOf(TrackId("a"))
        val worlds = mapFallbackRegions(listOf(track("a")), loadedIds)

        val applies = mapFallbackShouldApply(worlds, worldLibraryIds = loadedIds, loadedIds = loadedIds)

        assertFalse(applies)
    }

    @Test
    fun `macro label tree groups nearby regions in the same family and keeps distant pockets separate`() {
        val rock1 = LibraryWorld(
            name = "Rock • Hard Rock",
            tracks = (1..20).map { TrackDescriptor(TrackId("h$it"), genre = "Hard Rock") },
            nameSource = LibraryWorldNameSource.GENRE,
        )
        val rock2 = LibraryWorld(
            name = "Rock • Pop Rock",
            tracks = (1..12).map { TrackDescriptor(TrackId("p$it"), genre = "Pop Rock") },
            nameSource = LibraryWorldNameSource.GENRE,
        )
        val farRock = LibraryWorld(
            name = "Rock • Russian Rock",
            tracks = (1..16).map { TrackDescriptor(TrackId("r$it"), genre = "Russian Rock") },
            nameSource = LibraryWorldNameSource.GENRE,
        )
        val centroids = listOf(
            0 to Offset(0.20f, 0.70f),
            1 to Offset(0.32f, 0.76f),
            2 to Offset(0.35f, 0.12f), // > 0.40 away from the lower rock group
        )

        val macros = buildMapMacroLabels(listOf(rock1, rock2, farRock), centroids)

        assertEquals(1, macros.size)
        val macro = macros.single()
        assertEquals("Rock", macro.name)
        assertEquals(setOf(0, 1), macro.childRegions)
        assertEquals(0, macro.primaryRegion)
        assertTrue(macro.splitZoom in 1.65f..2.65f)
    }

    @Test
    fun `zoom swaps general macro labels out as fine child labels become visible`() {
        val anchors = listOf(
            MapLabelAnchor(region = 0, centre = Offset(0.30f, 0.50f), width = 80f, height = 30f, labelId = -1, minZoom = 1f, maxZoom = 2.0f),
            MapLabelAnchor(region = 0, centre = Offset(0.25f, 0.50f), width = 120f, height = 30f, labelId = 0, minZoom = 2.0f),
            MapLabelAnchor(region = 1, centre = Offset(0.35f, 0.50f), width = 120f, height = 30f, labelId = 1, minZoom = 2.0f),
        )

        val overview = mapLabelPlacements(anchors, 800f, 600f, zoom = 1f, panX = 0f, panY = 0f, marginPx = 6f)
        val zoomed = mapLabelPlacements(anchors, 800f, 600f, zoom = 2.5f, panX = -400f, panY = -450f, marginPx = 6f)

        assertEquals(listOf(-1), overview.map { it.labelId })
        assertEquals(listOf(0, 1), zoomed.map { it.labelId })
    }

    @Test
    fun `standalone small and generic regions wait for closer zoom`() {
        val smallGeneric = LibraryWorld("Discovery mix", List(30) { track("g$it") }, LibraryWorldNameSource.GENERIC)
        val tinyGenre = LibraryWorld("Blues", List(10) { track("b$it") }, LibraryWorldNameSource.GENRE)
        val largeIsland = LibraryWorld("Vsauce", List(60) { track("v$it") }, LibraryWorldNameSource.PLAYLIST)

        assertTrue(standaloneMinZoom(smallGeneric) > 1.5f)
        assertTrue(standaloneMinZoom(tinyGenre) > 1.5f)
        assertEquals(1f, standaloneMinZoom(largeIsland))
    }

    @Test
    fun `distant macro groups of the same family keep distinct overview labels`() {
        val topPop1 = LibraryWorld("Pop • Russian Pop", (1..30).map { TrackDescriptor(TrackId("rp$it"), genre = "Russian Pop") }, LibraryWorldNameSource.GENRE)
        val topPop2 = LibraryWorld("Pop • Synth-pop", (1..20).map { TrackDescriptor(TrackId("sp$it"), genre = "Synth-pop; Pop") }, LibraryWorldNameSource.GENRE)
        val lowPop1 = LibraryWorld(
            "Pop / Disco",
            (1..16).map { TrackDescriptor(TrackId("dp$it"), genre = "Pop") } +
                (17..24).map { TrackDescriptor(TrackId("dp$it"), genre = "Pop; Disco") },
            LibraryWorldNameSource.GENRE_BLEND,
        )
        val lowPop2 = LibraryWorld("Pop • Dance-Pop", (1..16).map { TrackDescriptor(TrackId("dp2$it"), genre = "Dance-Pop; Pop") }, LibraryWorldNameSource.GENRE)
        val centroids = listOf(
            0 to Offset(0.24f, 0.20f),
            1 to Offset(0.16f, 0.18f),
            2 to Offset(0.10f, 0.76f),
            3 to Offset(0.18f, 0.72f),
        )

        val macros = buildMapMacroLabels(listOf(topPop1, topPop2, lowPop1, lowPop2), centroids)

        assertEquals(2, macros.size)
        assertEquals(2, macros.map { it.name }.toSet().size)
        assertEquals("Pop", macros.first().name)
    }

    @Test
    fun `selected child region displays its own fine label at overview zoom instead of parent macro pill`() {
        val rock1 = LibraryWorld("Rock • Hard Rock", (1..20).map { TrackDescriptor(TrackId("h$it"), genre = "Hard Rock") }, LibraryWorldNameSource.GENRE)
        val rock2 = LibraryWorld("Rock • Punk Rock", (1..12).map { TrackDescriptor(TrackId("p$it"), genre = "Punk Rock") }, LibraryWorldNameSource.GENRE)
        val pop1 = LibraryWorld("Pop • Synth-pop", (1..18).map { TrackDescriptor(TrackId("s$it"), genre = "Synth-pop; Pop") }, LibraryWorldNameSource.GENRE)
        val pop2 = LibraryWorld("Pop • Dance-Pop", (1..14).map { TrackDescriptor(TrackId("d$it"), genre = "Dance-Pop; Pop") }, LibraryWorldNameSource.GENRE)
        val regions = listOf(rock1, rock2, pop1, pop2)
        val centroids = listOf(
            0 to Offset(0.20f, 0.25f),
            1 to Offset(0.28f, 0.27f),
            2 to Offset(0.75f, 0.72f),
            3 to Offset(0.82f, 0.74f),
        )
        val macros = buildMapMacroLabels(regions, centroids)
        val lookup = buildMap {
            macros.forEachIndexed { idx, m -> for (child in m.childRegions) put(child, m to idx) }
        }
        val size = androidx.compose.ui.unit.IntSize(90, 24)
        val anchors = buildMapLabelAnchors(
            centroids = centroids,
            centroidSizes = regions.indices.associateWith { size },
            macroLabels = macros,
            macroSizes = macros.map { size },
            macroChildLookup = lookup,
            selectedRegion = 1, // non-primary child "Rock • Punk Rock"
            regions = regions,
            padW = 10f,
            padH = 4f,
        )
        val overview = mapLabelPlacements(anchors, 800f, 600f, zoom = 1f, panX = 0f, panY = 0f, marginPx = 6f)

        // Selected non-primary child 1 shows its own fine label (labelId = 1, region = 1), while unselected Pop shows its macro pill (labelId < 0).
        assertTrue(overview.any { it.labelId == 1 && it.region == 1 }, "expected selected child region 1 pill at overview zoom: $overview")
        assertTrue(overview.any { it.labelId < 0 && it.region == 2 }, "expected unselected Pop macro pill at overview zoom: $overview")
        assertFalse(overview.any { it.labelId < 0 && it.region == 0 }, "selected Rock macro pill must yield to child 1: $overview")
    }

    @Test
    fun `macro family labels preserve punctuation casing for non alias genres`() {
        val rnb1 = LibraryWorld("R&B • Neo Soul", (1..16).map { TrackDescriptor(TrackId("r1_$it"), genre = "R&B; Neo Soul") }, LibraryWorldNameSource.GENRE)
        val rnb2 = LibraryWorld("R&B • Contemporary", (1..12).map { TrackDescriptor(TrackId("r2_$it"), genre = "R&B") }, LibraryWorldNameSource.GENRE)
        val macros = buildMapMacroLabels(listOf(rnb1, rnb2), listOf(0 to Offset(0.3f, 0.3f), 1 to Offset(0.38f, 0.34f)))

        assertEquals(listOf("R&B"), macros.map { it.name })
    }
}
