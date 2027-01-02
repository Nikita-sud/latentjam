/*
 * Copyright (c) 2026 LatentJam Project
 * SPDX-License-Identifier: Apache-2.0
 */
package io.github.nikitasud.latentjam.app

import androidx.compose.foundation.layout.navigationBarsPadding
import androidx.compose.material3.SnackbarHostState
import io.github.nikitasud.latentjam.smart.associateById
import kotlinx.coroutines.flow.first
import androidx.compose.runtime.snapshotFlow
import androidx.compose.runtime.setValue
import androidx.compose.ui.platform.testTag
import io.github.nikitasud.latentjam.app.generated.resources.indexing_notification_progress_eta
import kotlinx.coroutines.delay
import io.github.nikitasud.latentjam.app.generated.resources.intelligence_retry
import io.github.nikitasud.latentjam.app.generated.resources.intelligence_analysis_progress
import io.github.nikitasud.latentjam.smart.EngineState
import androidx.compose.ui.text.style.TextAlign
import androidx.compose.runtime.collectAsState
import androidx.compose.animation.core.tween
import androidx.compose.animation.fadeIn
import androidx.compose.animation.fadeOut
import androidx.compose.foundation.Canvas
import androidx.compose.foundation.background
import androidx.compose.foundation.rememberScrollState
import androidx.compose.foundation.verticalScroll
import androidx.compose.foundation.gestures.detectTapGestures
import androidx.compose.foundation.gestures.detectTransformGestures
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.BoxWithConstraints
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.FlowRow
import androidx.compose.foundation.layout.PaddingValues
import androidx.compose.foundation.layout.calculateEndPadding
import androidx.compose.foundation.layout.calculateStartPadding
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.height
import androidx.compose.foundation.layout.heightIn
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.WindowInsets
import androidx.compose.foundation.layout.WindowInsetsSides
import androidx.compose.foundation.layout.safeDrawing
import androidx.compose.foundation.layout.safeDrawingPadding
import androidx.compose.foundation.layout.only
import androidx.compose.foundation.layout.windowInsetsPadding
import androidx.compose.foundation.layout.width
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.material.icons.Icons
import androidx.compose.material.icons.rounded.PlayArrow
import androidx.compose.material.icons.rounded.ArrowDropDown
import androidx.compose.material.icons.rounded.RestartAlt
import androidx.compose.material.icons.rounded.Fullscreen
import androidx.compose.material.icons.rounded.Close
import androidx.compose.material3.Icon
import androidx.compose.material3.IconButton
import androidx.compose.material3.TextButton
import androidx.compose.material3.Button
import androidx.compose.material3.FilledTonalButton
import androidx.compose.material3.Surface
import androidx.compose.material3.ButtonDefaults
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.OutlinedButton
import androidx.compose.material3.Text
import androidx.compose.runtime.Composable
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableFloatStateOf
import androidx.compose.runtime.mutableIntStateOf
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.saveable.rememberSaveable
import androidx.compose.runtime.rememberUpdatedState
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.clip
import androidx.compose.ui.geometry.Offset
import androidx.compose.ui.geometry.CornerRadius
import androidx.compose.ui.geometry.Rect
import androidx.compose.ui.geometry.Size
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.graphics.Paint
import androidx.compose.ui.graphics.PaintingStyle
import androidx.compose.ui.graphics.luminance
import androidx.compose.ui.graphics.drawscope.Stroke
import androidx.compose.ui.input.pointer.pointerInput
import androidx.compose.ui.platform.LocalDensity
import androidx.compose.ui.platform.LocalLayoutDirection
import androidx.compose.ui.semantics.CustomAccessibilityAction
import androidx.compose.ui.semantics.contentDescription
import androidx.compose.ui.semantics.customActions
import androidx.compose.ui.semantics.semantics
import androidx.compose.ui.semantics.stateDescription
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.text.drawText
import androidx.compose.ui.text.TextMeasurer
import androidx.compose.ui.text.rememberTextMeasurer
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.layout.layout
import androidx.compose.ui.window.Dialog
import androidx.compose.ui.unit.Constraints
import androidx.compose.ui.unit.dp
import io.github.nikitasud.latentjam.app.generated.resources.Res
import io.github.nikitasud.latentjam.app.generated.resources.analysis_action_continue
import io.github.nikitasud.latentjam.app.generated.resources.analysis_paused_by_you
import io.github.nikitasud.latentjam.app.generated.resources.count_regions
import io.github.nikitasud.latentjam.app.generated.resources.count_tracks
import io.github.nikitasud.latentjam.app.generated.resources.foryou_world_open
import io.github.nikitasud.latentjam.app.generated.resources.map_action_play_region
import io.github.nikitasud.latentjam.app.generated.resources.map_action_play_unheard
import io.github.nikitasud.latentjam.app.generated.resources.map_select_region
import io.github.nikitasud.latentjam.app.generated.resources.map_gesture_hint
import io.github.nikitasud.latentjam.app.generated.resources.map_fullscreen
import io.github.nikitasud.latentjam.app.generated.resources.map_exit_fullscreen
import io.github.nikitasud.latentjam.app.generated.resources.map_reset_view
import io.github.nikitasud.latentjam.app.generated.resources.map_region_unplayed
import io.github.nikitasud.latentjam.app.generated.resources.map_action_smart_here
import io.github.nikitasud.latentjam.app.generated.resources.map_dot_outside_hint
import io.github.nikitasud.latentjam.app.generated.resources.map_empty_building
import io.github.nikitasud.latentjam.app.generated.resources.map_empty_indexing
import io.github.nikitasud.latentjam.app.generated.resources.map_memory_limited
import io.github.nikitasud.latentjam.app.generated.resources.map_unavailable
import io.github.nikitasud.latentjam.app.generated.resources.map_empty_too_large
import io.github.nikitasud.latentjam.app.generated.resources.map_headline_never_played
import io.github.nikitasud.latentjam.app.generated.resources.map_headline_unplayed_total
import io.github.nikitasud.latentjam.app.generated.resources.map_headline_plays
import io.github.nikitasud.latentjam.app.generated.resources.map_headline_skips
import io.github.nikitasud.latentjam.app.generated.resources.map_headline_worlds_partial
import io.github.nikitasud.latentjam.app.generated.resources.map_lens_never_played
import io.github.nikitasud.latentjam.app.generated.resources.map_lens_plays
import io.github.nikitasud.latentjam.app.generated.resources.map_lens_skips
import io.github.nikitasud.latentjam.app.generated.resources.map_lens_worlds
import io.github.nikitasud.latentjam.app.generated.resources.map_legend_always_skips
import io.github.nikitasud.latentjam.app.generated.resources.map_legend_never
import io.github.nikitasud.latentjam.app.generated.resources.map_legend_never_skips
import io.github.nikitasud.latentjam.app.generated.resources.map_legend_played
import io.github.nikitasud.latentjam.app.generated.resources.cd_more_options
import io.github.nikitasud.latentjam.app.generated.resources.map_legend_outside
import io.github.nikitasud.latentjam.app.generated.resources.map_legend_rest
import io.github.nikitasud.latentjam.app.generated.resources.map_legend_selected
import io.github.nikitasud.latentjam.app.generated.resources.tab_map
import io.github.nikitasud.latentjam.history.LibraryListening
import io.github.nikitasud.latentjam.history.RegionListening
import io.github.nikitasud.latentjam.smart.TrackDescriptor
import io.github.nikitasud.latentjam.smart.TrackId
import io.github.nikitasud.latentjam.smart.cluster.LibraryWorld
import io.github.nikitasud.latentjam.smart.cluster.LibraryWorldNameSource
import io.github.nikitasud.latentjam.smart.cluster.LibraryWorldSemanticTitle
import kotlin.math.max
import kotlin.math.roundToInt
import org.jetbrains.compose.resources.pluralStringResource
import org.jetbrains.compose.resources.stringResource

/**
 * Everything the Map draws, cached until geometry, region labels or listening facts change.
 *
 * @property regionNames One name per region, indexed exactly like [MapDot.region] and
 *   [LibraryListening.regions] — `regionNames[i]` names the region whose id is `i`. Built by
 *   [regionDisplayNames] from each region's
 *   [io.github.nikitasud.latentjam.smart.cluster.LibraryWorld]; these are dropped into the
 *   `%3$s` / `%1$s` of `map_headline_never_played` / `map_headline_skips`, so that string's
 *   contract is this property's contract too:
 *   - a short noun phrase naming the region — its dominant genre or artist — never a bare number
 *   - never containing the word "region" itself: eight locales already prefix their own head noun
 *     (`Область «%3$s»`) and four more inflect feminine agreement around it
 *   - supplied UNQUOTED: 17 of the 18 locale files wrap it in their own quotation marks
 *     (`«%3$s»`, `„%3$s”`, `「%3$s」`), so a name that arrives pre-quoted would be double-quoted
 *     everywhere except English
 */
internal class MapPageGeometry(
    val dotIndex: MapDotIndex,
    val labelDensity: MapLabelDensity,
    val centroids: List<Pair<Int, Offset>>,
    val macroLabels: List<MapMacroLabel>,
    val outsideRegionCount: Int,
)

data class MapPage(
    val dots: List<MapDot>,
    val regionNames: List<String>,
    val listening: LibraryListening,
    val regions: List<LibraryWorld> = emptyList(),
) {
    private var precomputed: MapPageGeometry? = null

    // The page cache retains these across tab returns and history updates so the UI thread
    // never recomputes spatial indices, centroids, or macro labels after each track playback.
    internal val dotIndex: MapDotIndex by lazy { precomputed?.dotIndex ?: MapDotIndex(dots) }
    internal val labelDensity: MapLabelDensity by lazy { precomputed?.labelDensity ?: MapLabelDensity(dots) }
    internal val centroids: List<Pair<Int, Offset>> by lazy { precomputed?.centroids ?: largestRegionCentroids(this, limit = Int.MAX_VALUE) }
    internal val macroLabels: List<MapMacroLabel> by lazy { precomputed?.macroLabels ?: buildMapMacroLabels(regions, centroids) }
    internal val outsideRegionCount: Int by lazy { precomputed?.outsideRegionCount ?: dots.count { !it.claimed } }

    // A single UI-thread entry survives disposal of the pager item. History changes create
    // a fresh MapPage even when its geometry is reused, so a new lens never sees old counts.
    private var lastVisuals: MapDotVisuals? = null

    internal fun dotVisuals(lens: MapLens, dotSelection: Int, density: Float): MapDotVisuals {
        lastVisuals?.let {
            if (it.lens == lens && it.selection == dotSelection && it.density == density) return it
        }
        val paletteIndices = IntArray(dots.size)
        val radiiPx = FloatArray(dots.size)
        // Small libraries get larger marks. The dense overview scale is applied at draw time.
        val sizeScale = if (dots.size < 80) 1.45f else 1f
        dots.forEachIndexed { index, dot ->
            val ink = MapLenses.ink(
                lens = lens,
                dot = dot,
                selectedRegion = dotSelection,
                maxPlays = listening.maxPlays,
            )
            paletteIndices[index] = when (ink) {
                MapInk.Neutral -> 0
                MapInk.Accent -> 1
                is MapInk.Ramp -> 2 + ink.step
                is MapInk.WarmRamp -> 2 + MapLenses.RAMP_STEPS + ink.step
            }
            radiiPx[index] = MapLenses.radius(lens, dot, dotSelection) * sizeScale * density
        }
        return MapDotVisuals(
            lens, dotSelection, density, MapDotLayers(dots, lens, dotSelection), paletteIndices, radiiPx,
        ).also { lastVisuals = it }
    }

    internal fun captureGeometry(): MapPageGeometry =
        precomputed ?: MapPageGeometry(dotIndex, labelDensity, centroids, macroLabels, outsideRegionCount).also { precomputed = it }

    internal fun warmGeometry(reuseFrom: MapPage? = null): MapPage {
        precomputed = reuseFrom?.captureGeometry() ?: captureGeometry()
        return this
    }
}

/** Per-dot facts that change with a lens/selection, but never while the map is panned or zoomed. */
internal class MapDotVisuals(
    val lens: MapLens,
    val selection: Int,
    val density: Float,
    val layers: MapDotLayers,
    val paletteIndices: IntArray,
    val radiiPx: FloatArray,
) {
    val maxRadiusPx: Float = radiiPx.maxOrNull() ?: 0f
}

/**
 * Everything the Map tab can be showing instead of a drawn [MapPage], named honestly rather than
 * folded into a single nullable `MapPage?` -- the final-review finding this fixes is exactly that
 * collapsing "indexing incomplete", "computing the layout right now", and "refusing to draw a
 * library this large" into one null all read the same *wrong* string ("Still reading your
 * library…") to someone whose indexing finished minutes ago.
 */
sealed interface MapPageState {
    /** Work was refused before allocating its large buffers; the persisted cache is intact. */
    data object MemoryLimited : MapPageState
    data object Unavailable : MapPageState
    /** No usable vector space yet: indexing has not produced one, or the tab has not been visited. */
    data object Indexing : MapPageState

    /**
     * Indexing is done and a vector space exists, but [io.github.nikitasud.latentjam.smart.cluster.LibraryLayout]
     * has not finished computing positions for it yet. The only state where real, possibly slow CPU
     * work (PCA + t-SNE, `O(n^2)` per t-SNE iteration) is actually running -- every other state is
     * effectively instant.
     */
    data object Building : MapPageState

    /**
     * The library has more laid-out tracks than
     * [io.github.nikitasud.latentjam.smart.cluster.LibraryLayout.MAX_TRACKS]. The map refuses to
     * draw a silently-truncated picture that would look complete but is not, rather than lie about
     * coverage -- see that constant's doc for why the ceiling exists and where it sits.
     */
    data class TooLarge(val trackCount: Int, val limit: Int) : MapPageState

    /**
     * A page is drawn. `App.kt`'s assembly effect never constructs this with an empty
     * [MapPage.dots] -- see the comment at its one call site -- so [page] is guaranteed non-empty
     * by construction, not merely by convention.
     *
     * @property rebuilding Final review finding (MINOR 1): a library change (e.g. one album added)
     *   used to blank a warm, already-drawn map to [Building]'s placeholder for the whole recompute,
     *   even though the *previous* page was still perfectly good to look at in the meantime. When
     *   true, [page] is that stale-but-still-correct page -- kept on screen while a fresh one
     *   computes underneath it -- rather than nothing. Only the very first build for a library,
     *   when there is no previous page to fall back to, ever shows [Building] instead.
     */
    data class Ready(val page: MapPage, val rebuilding: Boolean = false) : MapPageState
}

/**
 * Removes a transient build marker inherited from a cancelled/restarted assembly effect.
 *
 * The Map effect publishes [MapPageState.Building] or `Ready(rebuilding = true)` before it crosses
 * the suspending vector/layout boundary. Any key change can cancel it there. The replacement effect
 * must start from a stable state, otherwise an early precondition return (index not ready, no
 * regions, user left the tab) leaves a spinner latched forever.
 */
internal fun MapPageState.afterInterruptedMapBuild(): MapPageState = when (this) {
    MapPageState.Building -> MapPageState.Indexing
    is MapPageState.Ready -> if (rebuilding) copy(rebuilding = false) else this
    else -> this
}

/** The transient state shown while a new layout is being computed from [this] stable state. */
internal fun MapPageState.duringMapBuild(): MapPageState = when (this) {
    is MapPageState.Ready -> copy(rebuilding = true)
    else -> MapPageState.Building
}

/**
 * The library as a place.
 *
 * Positions come from [io.github.nikitasud.latentjam.smart.cluster.LibraryLayout] and colours from
 * [MapLenses]; this file only draws. The page is assembled once per visit and does not re-rank
 * underneath the reader — the whole value is a stable shape you learn.
 */
@Composable
fun MapTab(
    state: MapPageState,
    contentPadding: PaddingValues,
    currentAccent: Color? = null,
    /** A track to spotlight: its region gets selected and its dot wears a ring. */
    focusTrackId: TrackId? = null,
    focusPending: Boolean = false,
    onFocusApplied: () -> Unit = {},
    onPlayRegion: (Int) -> Unit,
    onPlayUnheardRegion: (Int) -> Unit,
    onOpenRegion: (Int) -> Unit,
    onSmartFromRegion: (Int) -> Unit,
    onOpenTrack: (TrackId) -> Unit,
    /** Restarts a library analysis that stopped, as Settings → SMART engine does. */
    onRetryIndexing: () -> Unit = {},
    /** The app's notices, which the full-screen Map has to show itself: it is a window above theirs. */
    snackbar: SnackbarHostState? = null,
    labelMeasurer: TextMeasurer? = null,
    /** Whether the library is what the screen shows; asked only by the full-screen Map, which closes when it is not. */
    libraryShown: () -> Boolean = { true },
) {
    val page = (state as? MapPageState.Ready)?.page
    if (page == null || page.dots.isEmpty()) {
        Box(Modifier.fillMaxSize().padding(24.dp), contentAlignment = Alignment.Center) {
            if (state == MapPageState.Indexing) {
                MapIndexingStatus(onRetryIndexing)
                return@Box
            }
            val message = when (state) {
                is MapPageState.Building -> stringResource(Res.string.map_empty_building)
                is MapPageState.TooLarge -> stringResource(
                    Res.string.map_empty_too_large,
                    pluralStringResource(Res.plurals.count_tracks, state.trackCount, state.trackCount),
                    pluralStringResource(Res.plurals.count_tracks, state.limit, state.limit),
                )
                MapPageState.Indexing -> stringResource(Res.string.map_empty_indexing)
                MapPageState.MemoryLimited -> stringResource(Res.string.map_memory_limited)
                MapPageState.Unavailable -> stringResource(Res.string.map_unavailable)
                // Final review finding (MINOR 3): unreachable in practice -- App.kt's assembly
                // effect never constructs a Ready state with an empty page (see
                // MapPageState.Ready's doc) -- but the `when` above must still stay exhaustive over
                // all four MapPageState cases. Reusing map_empty_indexing's "still reading your
                // library" copy here, as this branch used to, would be exactly the kind of lie this
                // review round exists to remove: a Ready state is proof indexing already finished.
                // Since this case cannot happen, it says nothing instead of saying something false.
                is MapPageState.Ready -> null
            }
            if (message != null) {
                Column(horizontalAlignment = Alignment.CenterHorizontally) {
                    Text(
                        text = message,
                        style = MaterialTheme.typography.bodyMedium,
                        color = MaterialTheme.colorScheme.onSurfaceVariant,
                        textAlign = TextAlign.Center,
                    )
                    // Seconds, tens of them on a large library, with no fraction to report:
                    // a running bar rather than a spinner says this one takes a while.
                    if (state is MapPageState.Building) {
                        AfterAMoment { held ->
                            AppLinearProgress(
                                modifier = Modifier.padding(top = 16.dp).width(MAP_PROGRESS_WIDTH),
                                progress = if (held) { { 0f } } else null,
                            )
                        }
                    }
                }
            }
        }
        return
    }
    // `page` is only non-null when `state` is Ready (see the assignment above), which the compiler
    // tracks well enough to smart-cast `state` here without an explicit cast.
    val rebuilding = state.rebuilding
    val reduceMotion = rememberReduceMotion()

    val lenses = remember(page.listening) { MapLenses.availableLenses(page.listening) }
    var savedLens by rememberSaveable { mutableStateOf(MapLens.WORLDS.name) }
    val lens = MapLens.entries.firstOrNull { it.name == savedLens && it in lenses } ?: MapLens.WORLDS
    var savedRegion by rememberSaveable { mutableIntStateOf(largestRegion(page)) }
    var selectionAnchor by rememberSaveable { mutableStateOf<String?>(null) }
    val focusedDot = remember(page, focusTrackId) {
        focusTrackId?.let { id -> page.dots.firstOrNull { it.trackId == id } }
    }
    val outsideFocus = focusedDot?.takeIf {
        !it.claimed && savedRegion == MapDot.NO_REGION && selectionAnchor == it.trackId.value
    }
    val selectedRegion = remember(page.dots, page.listening.regions, savedRegion, selectionAnchor, outsideFocus) {
        if (outsideFocus != null) MapDot.NO_REGION
        else selectionAnchor?.let { id -> page.dots.firstOrNull { it.trackId.value == id && it.claimed }?.region }
            ?: savedRegion.takeIf { id -> page.listening.regions.any { it.region == id } }
            ?: largestRegion(page)
    }
    val selectRegion: (Int) -> Unit = { region ->
        savedRegion = region
        selectionAnchor = page.dots.firstOrNull { it.region == region }?.trackId?.value
    }
    var fullscreen by rememberSaveable { mutableStateOf(false) }
    var zoom by rememberSaveable { mutableFloatStateOf(1f) }
    var panX by rememberSaveable { mutableFloatStateOf(0f) }
    var panY by rememberSaveable { mutableFloatStateOf(0f) }
    val pageScrollState = rememberScrollState()
    val sideScrollState = rememberScrollState()
    // Consume only new requests. A saved zoom or scroll must never strand the requested song
    // beyond the viewport. A track outside the groups must not activate a different playlist.
    LaunchedEffect(focusedDot?.trackId, focusPending) {
        val dot = focusedDot ?: return@LaunchedEffect
        if (!focusPending) return@LaunchedEffect
        val viewport = mapFocusViewport(dot, zoom)
        zoom = viewport.zoom
        panX = viewport.panX
        panY = viewport.panY
        savedRegion = dot.region
        selectionAnchor = dot.trackId.value
        pageScrollState.scrollTo(0)
        sideScrollState.scrollTo(0)
        onFocusApplied()
    }

    // Outline colours disappear as tiny points. Use readable secondary ink in either theme;
    // the selected region keeps the current song's accent and a larger mark.
    val neutral = MaterialTheme.colorScheme.onSurfaceVariant.copy(alpha = 0.76f)
    val accent = currentAccent ?: MaterialTheme.colorScheme.primary
    val coolRamp = remember(accent) { rampAlphas().map { accent.copy(alpha = it) } }
    val warmRamp = rememberWarmRamp()
    // A song-color transition changes only this small palette. Lens classification and point
    // sizing below stay cached for the whole library instead of rebuilding on every color frame.
    val dotPalette = remember(neutral, accent, coolRamp, warmRamp) {
        listOf(neutral, accent) + coolRamp + warmRamp
    }
    // Reuse paints across frames. A pan can issue thousands of circles, but only the
    // palette needs paint configuration, even during an animated accent change.
    val dotPaints = remember { Array(dotPalette.size) { Paint() } }
    val outsidePaint = remember { Paint().apply { style = PaintingStyle.Stroke } }
    val measurer = labelMeasurer ?: rememberTextMeasurer()
    // Theme colours affect drawing only. Keep them out of the text measurement keys.
    val labelColor = MaterialTheme.colorScheme.onSurface
    val labelStyle = MaterialTheme.typography.labelLarge.metadata()
    val density = LocalDensity.current
    val labelSurface = MaterialTheme.colorScheme.surfaceContainerHigh.copy(alpha = 0.96f)
    val selectedLabelSurface = accent.copy(
        alpha = if (MaterialTheme.colorScheme.surface.luminance() < 0.5f) 0.22f else 0.10f,
    )
    val dotIndex = page.dotIndex
    val centroids = page.centroids
    val macroLabels = page.macroLabels
    val macroLabelStyle = remember(labelStyle) { labelStyle.copy(fontWeight = FontWeight.SemiBold) }
    val macroChildLookup = remember(macroLabels) {
        buildMap {
            macroLabels.forEachIndexed { index, macro ->
                for (child in macro.childRegions) put(child, macro to index)
            }
        }
    }
    // Measure all fine and coarse names once. Zoom fades coarse parent labels out as their
    // fine subclusters spread far enough to claim space cleanly without overprinting.
    val measuredCentroidLabels = remember(page.regionNames, centroids, labelStyle, measurer, density) {
        centroids.mapNotNull { (region, centre) ->
            page.regionNames.getOrNull(region)?.let { name ->
                region to measurer.measure(
                    name, labelStyle,
                    maxLines = 1,
                    overflow = TextOverflow.Ellipsis,
                    constraints = Constraints(maxWidth = with(density) { 210.dp.roundToPx() }),
                )
            }
        }.toMap()
    }
    val measuredMacroLabels = remember(macroLabels, macroLabelStyle, measurer, density) {
        macroLabels.map { macro ->
            measurer.measure(
                macro.name, macroLabelStyle,
                maxLines = 1,
                overflow = TextOverflow.Ellipsis,
                constraints = Constraints(maxWidth = with(density) { 210.dp.roundToPx() }),
            )
        }
    }
    val labelAnchors = remember(centroids, measuredCentroidLabels, macroLabels, measuredMacroLabels, selectedRegion, page.regions, density) {
        buildMapLabelAnchors(
            centroids = centroids,
            centroidSizes = measuredCentroidLabels.mapValues { (_, layout) -> layout.size },
            macroLabels = macroLabels,
            macroSizes = measuredMacroLabels.map { it.size },
            macroChildLookup = macroChildLookup,
            selectedRegion = selectedRegion,
            regions = page.regions,
            padW = with(density) { 10.dp.toPx() },
            padH = with(density) { 4.dp.toPx() },
        )
    }
    val labelDensity = page.labelDensity
    val labelLayout = remember(labelAnchors, focusedDot, labelDensity) {
        MapLabelLayout(labelAnchors, focusedDot?.let { Offset(it.x, it.y) }, labelDensity)
    }
    val mapDescription = stringResource(Res.string.tab_map)
    val selectedRegionDescription = if (outsideFocus != null) stringResource(Res.string.map_legend_outside)
        else page.regionNames.getOrNull(selectedRegion).orEmpty()
    // A Canvas otherwise collapses to one opaque, gesture-only accessibility node: TalkBack can
    // announce it, but cannot synthesize a tap at a particular dot. Expose the same finite set of
    // region choices as named custom actions, without adding a second visible control strip to an
    // already height-constrained map. The selected region's name is the state description below,
    // so invoking an action gives immediate spoken confirmation as the panel and semantics update.
    val currentSelectRegion by rememberUpdatedState(selectRegion)
    val currentOpenTrack by rememberUpdatedState<(TrackId) -> Unit> { id ->
        fullscreen = false
        onOpenTrack(id)
    }
    val regionActions = remember(page.regionNames, page.listening.regions) {
        regionAccessibilityActions(page) { region ->
            currentSelectRegion(region)
        }
    }

    // Saved in the pager's state holder; returning from tracks/settings keeps the chosen lens
    // and viewport. Pan is a fraction of the plot, so rotation preserves the viewed coordinates.
    val headlines = lenses.associateWith { headline(it, page) }
    val headlineStyle = MaterialTheme.typography.bodyMedium
    // On the statistical lenses a selection changes labels and the panel only.
    val dotSelection = if (lens == MapLens.WORLDS) selectedRegion else MapDot.NO_REGION
    val dotVisuals = page.dotVisuals(lens, dotSelection, density.density)
    val header: @Composable () -> Unit = {
        BoxWithConstraints(
            Modifier.fillMaxWidth().padding(horizontal = 20.dp, vertical = 4.dp)
                .testTag(if ((state as? MapPageState.Ready)?.rebuilding == false) "latentjam_map_ready" else "latentjam_map_building"),
        ) {
            // Measured at the width the Text actually gets, with the indicator's slot subtracted
            // whether or not it is showing (see the Row below) -- a reservation measured at some
            // other width is not a reservation.
            val textWidthPx = with(density) {
                (maxWidth - MAP_HEADER_CONTROL_DP - 8.dp).coerceAtLeast(0.dp).roundToPx()
            }
            val reservedHeight = remember(headlines, textWidthPx, headlineStyle, measurer) {
                headlines.values.maxOfOrNull { text ->
                    measurer.measure(
                        text = text,
                        style = headlineStyle,
                        constraints = Constraints(maxWidth = textWidthPx),
                    ).size.height
                } ?: 0
            }
            Row(
                Modifier.fillMaxWidth(),
                horizontalArrangement = Arrangement.spacedBy(8.dp),
            ) {
                Text(
                    text = headlines[lens].orEmpty(),
                    style = headlineStyle,
                    color = MaterialTheme.colorScheme.onSurfaceVariant,
                    modifier = Modifier
                        .weight(1f)
                        .heightIn(min = with(density) { reservedHeight.toDp() }),
                )
                // Keep controls outside the plot: a reset button over its top-right corner hid
                // edge labels and stole the tap that should select their region.
                Box(Modifier.width(MAP_HEADER_CONTROL_DP).height(48.dp), contentAlignment = Alignment.Center) {
                    Row {
                        IconButton(onClick = { zoom = 1f; panX = 0f; panY = 0f }) {
                            Icon(Icons.Rounded.RestartAlt, stringResource(Res.string.map_reset_view))
                        }
                        IconButton(onClick = { fullscreen = !fullscreen }) {
                            Icon(
                                if (fullscreen) Icons.Rounded.Close else Icons.Rounded.Fullscreen,
                                stringResource(if (fullscreen) Res.string.map_exit_fullscreen
                                    else Res.string.map_fullscreen),
                            )
                        }
                    }
                    androidx.compose.animation.AnimatedVisibility(
                        visible = rebuilding,
                        modifier = Modifier.align(Alignment.TopEnd),
                        enter = fadeIn(tween(
                            if (reduceMotion) Motion.REDUCED_MS else Motion.APPEAR_MS,
                        )),
                        exit = fadeOut(tween(
                            if (reduceMotion) Motion.REDUCED_MS else Motion.REPLACE_MS,
                        )),
                    ) {
                        AppSpinner(modifier = Modifier.size(12.dp), strokeWidth = 2.dp)
                    }
                }

            }
        }

        FlowRow(
            Modifier.fillMaxWidth().padding(horizontal = 20.dp),
            horizontalArrangement = Arrangement.spacedBy(8.dp),
            verticalArrangement = Arrangement.spacedBy(4.dp),
        ) {
            for (candidate in lenses) {
                AppChoiceChip(
                    selected = lens == candidate,
                    onClick = { savedLens = candidate.name },
                    label = stringResource(lensLabel(candidate)),
                )
            }
        }

    }
    val plot: @Composable (Modifier, Boolean) -> Unit = { plotModifier, singleFingerPan ->
        Canvas(
            modifier = plotModifier
                .fillMaxWidth()
                .padding(horizontal = 8.dp)
                .clip(RoundedCornerShape(24.dp.corner()))
                .background(MaterialTheme.colorScheme.surfaceContainerLow)
                // Keep dots at normalized 0/1 inside the rounded plot. Drawing and hit testing
                // receive the same inset size, so their shared projection stays unchanged.
                .padding(12.dp)
                .semantics {
                    contentDescription = mapDescription
                    if (selectedRegionDescription.isNotBlank()) {
                        stateDescription = selectedRegionDescription
                    }
                    customActions = regionActions
                }
                .pointerInput(singleFingerPan) {
                    val transform: (Offset, Offset, Float) -> Unit = { centroid, pan, gestureZoom ->
                        val transformed = transformMapViewport(
                            MapViewport(zoom, panX * size.width, panY * size.height), centroid, pan, gestureZoom,
                            size.width.toFloat(), size.height.toFloat(),
                        )
                        zoom = transformed.zoom
                        panX = transformed.panX / size.width.coerceAtLeast(1)
                        panY = transformed.panY / size.height.coerceAtLeast(1)
                    }
                    if (singleFingerPan) {
                        detectTransformGestures { centroid, pan, gestureZoom, _ ->
                            transform(centroid, pan, gestureZoom)
                        }
                    } else {
                        detectMapTransformGestures(onTransform = transform)
                    }
                }

                // Only keyed on identity/lens, not on zoom or pan: those are read fresh from their
                // MutableState at tap time regardless, and re-keying on them meant this detector
                // was torn down and relaunched on every frame of an in-flight pinch or drag.
                .pointerInput(page, lens, labelLayout, selectedRegion, focusedDot?.trackId) {
                    fun labels() = labelLayout.placements(
                        size.width.toFloat(), size.height.toFloat(),
                        zoom, panX * size.width, panY * size.height, LABEL_EDGE_MARGIN_DP.toPx(),
                    )
                    fun hit(offset: Offset, placements: List<MapLabelPlacement>) = nearest(
                        page.dots, offset, size.width, size.height, zoom, panX * size.width, panY * size.height,
                        HIT_RADIUS_DP.toPx(), placements, lens, selectedRegion, focusedDot?.trackId,
                    )
                    detectTapGestures(
                        onTap = { offset ->
                            val placements = labels()
                            val label = placements.firstOrNull { it.bounds.contains(offset) }
                            if (label != null) currentSelectRegion(label.region)
                            else hit(offset, placements)?.let { dot ->
                                if (dot.claimed) currentSelectRegion(dot.region)
                                else currentOpenTrack(dot.trackId)
                            }
                        },
                        onLongPress = { offset ->
                            hit(offset, labels())?.let { currentOpenTrack(it.trackId) }
                        },
                    )
                },
        ) {
            // Snapshot reads register a draw dependency. Read the viewport once per frame,
            // rather than repeating those reads for every visible dot and label.
            val frameZoom = zoom
            val framePanX = panX * size.width
            val framePanY = panY * size.height
            val width = size.width
            val height = size.height
            val drawScale = mapOverviewScale(page.dots.size, frameZoom)
            val visible = dotIndex.visibleIndices(
                width, height, frameZoom, framePanX, framePanY, dotVisuals.maxRadiusPx * drawScale, dotVisuals.layers,
            )
            val outsideWidth = 0.9.dp.toPx() * drawScale
            outsidePaint.color = neutral
            outsidePaint.strokeWidth = outsideWidth
            for (i in dotPalette.indices) dotPaints[i].color = dotPalette[i]
            val canvas = drawContext.canvas
            for (index in visible) {
                val dot = page.dots[index]
                val radius = dotVisuals.radiiPx[index] * drawScale
                val centre = screenPosition(dot, width, height, frameZoom, framePanX, framePanY)
                // At 6x zoom most of the map is outside the viewport. Canvas clips those circles
                // eventually, but issuing thousands of invisible draw calls still costs a frame.
                if (
                    centre.x + radius < 0f || centre.x - radius > width ||
                    centre.y + radius < 0f || centre.y - radius > height
                ) {
                    continue
                }
                if (dot.claimed) {
                    canvas.drawCircle(centre, radius, dotPaints[dotVisuals.paletteIndices[index]])
                } else {
                    canvas.drawCircle(centre, radius - outsideWidth / 2f, outsidePaint)
                }
            }
            // The spotlighted track wears a ring: a filled dot would just join the crowd.
            focusedDot?.let { dot ->
                drawCircle(
                    color = accent,
                    radius = (MapLenses.radius(lens, dot, selectedRegion) + 5f).dp.toPx(),
                    center = screenPosition(dot, size.width, size.height, frameZoom, framePanX, framePanY),
                    style = Stroke(width = 2.dp.toPx()),
                )
            }
            for (label in labelLayout.placements(
                size.width, size.height, frameZoom, framePanX, framePanY,
                LABEL_EDGE_MARGIN_DP.toPx(),
            )) {
                val bounds = label.bounds
                val isMacro = label.labelId < 0
                val selected = if (isMacro) {
                    selectedRegion in macroLabels[-1 - label.labelId].childRegions
                } else {
                    label.region == selectedRegion
                }
                val textLayout = if (isMacro) {
                    measuredMacroLabels[-1 - label.labelId]
                } else {
                    measuredCentroidLabels.getValue(label.labelId)
                }
                label.leader?.let { anchor ->
                    drawLine(
                        color = (if (selected) accent else neutral).copy(alpha = 0.65f),
                        start = anchor, end = bounds.center, strokeWidth = 1.dp.toPx(),
                    )
                }
                drawRoundRect(
                    color = labelSurface,
                    topLeft = bounds.topLeft,
                    size = bounds.size,
                    cornerRadius = CornerRadius(8.dp.toPx()),
                )
                if (selected) drawRoundRect(
                    color = selectedLabelSurface,
                    topLeft = bounds.topLeft,
                    size = bounds.size,
                    cornerRadius = CornerRadius(8.dp.toPx()),
                )
                if (selected) drawRoundRect(
                    color = accent.copy(alpha = 0.72f),
                    topLeft = bounds.topLeft,
                    size = bounds.size,
                    cornerRadius = CornerRadius(8.dp.toPx()),
                    style = Stroke(1.25.dp.toPx()),
                )
                drawText(
                    textLayoutResult = textLayout,
                    color = if (selected) accent else labelColor,
                    topLeft = bounds.topLeft + Offset(5.dp.toPx(), 2.dp.toPx()),
                )
            }
        }

        // The selected label and the region panel identify Worlds directly. Quantitative lenses
        // retain their key, because colour there represents listening data rather than selection.
    }
    val details: @Composable () -> Unit = {
        Text(
            stringResource(Res.string.map_gesture_hint),
            style = MaterialTheme.typography.bodySmall,
            color = MaterialTheme.colorScheme.onSurfaceVariant,
            modifier = Modifier.padding(horizontal = 20.dp, vertical = 8.dp),
        )
        StableMapLegend(
            legend = MapLenses.legend(lens),
            neutral = neutral,
            accent = accent,
            coolRamp = coolRamp,
            warmRamp = warmRamp,
            outsideRegions = page.outsideRegionCount,
        )

        val region = page.listening.regions.firstOrNull { it.region == selectedRegion }
        var regionMenuOpen by remember { mutableStateOf(false) }
        Surface(
            modifier = Modifier.fillMaxWidth().padding(horizontal = 8.dp, vertical = 8.dp),
            color = MaterialTheme.colorScheme.surfaceContainerHigh,
            shape = RoundedCornerShape(24.dp.corner()),
        ) {
        Column(Modifier.fillMaxWidth().padding(horizontal = 20.dp, vertical = 16.dp)) {
            Row(Modifier.fillMaxWidth(), verticalAlignment = Alignment.CenterVertically) {
                Box(Modifier.weight(1f)) {
                    val selectDescription = stringResource(Res.string.map_select_region)
                    TextButton(
                        onClick = { regionMenuOpen = true },
                        contentPadding = PaddingValues(0.dp),
                        modifier = Modifier.semantics {
                            contentDescription = selectDescription
                            stateDescription = selectedRegionDescription
                        },
                    ) {
                        Text(
                            text = selectedRegionDescription,
                            style = MaterialTheme.typography.titleMedium.metadata(),
                            maxLines = 1,
                            overflow = TextOverflow.Ellipsis,
                            modifier = Modifier.weight(1f, fill = false),
                        )
                        Icon(Icons.Rounded.ArrowDropDown, contentDescription = null)
                    }
                    AppDropdownMenu(
                        expanded = regionMenuOpen,
                        onDismissRequest = { regionMenuOpen = false },
                        modifier = Modifier.heightIn(max = 360.dp),
                    ) {
                        for (candidate in page.listening.regions) {
                            AppMenuItem(
                                text = page.regionNames.getOrElse(candidate.region) { "" },
                                metadata = true,
                                supporting = pluralStringResource(Res.plurals.count_tracks,
                                    candidate.trackCount, candidate.trackCount),
                                selected = candidate.region == selectedRegion,
                                onClick = {
                                    selectRegion(candidate.region)
                                    regionMenuOpen = false
                                },
                            )
                        }
                    }
                }
            }
            if (outsideFocus != null) {
                nearestRegionTo(outsideFocus, centroids)?.let { nearby ->
                    Text(
                        stringResource(Res.string.map_dot_outside_hint, bidiWrap(page.regionNames.getOrElse(nearby) { "" })),
                        style = MaterialTheme.typography.bodySmall,
                        color = MaterialTheme.colorScheme.onSurfaceVariant,
                    )
                }
                TextButton(onClick = { currentOpenTrack(outsideFocus.trackId) }) {
                    Text(stringResource(Res.string.cd_more_options))
                }
                return@Column
            }
            if (region != null) {
                Text(
                    text = buildList {
                        add(pluralStringResource(Res.plurals.count_tracks,
                            region.trackCount, region.trackCount))
                        if (region.neverPlayed > 0) {
                            add(stringResource(Res.string.map_region_unplayed, region.neverPlayed))
                        }
                    }.joinToString(" · "),
                    style = MaterialTheme.typography.bodyMedium,
                    color = MaterialTheme.colorScheme.onSurfaceVariant,
                )
            }

            FlowRow(
                Modifier.fillMaxWidth().padding(top = 12.dp),
                horizontalArrangement = Arrangement.spacedBy(8.dp),
                verticalArrangement = Arrangement.spacedBy(8.dp),
                maxItemsInEachRow = 2,
            ) {
                Button(
                    onClick = {
                        if (lens == MapLens.NEVER_PLAYED) onPlayUnheardRegion(selectedRegion)
                        else onPlayRegion(selectedRegion)
                    },
                    enabled = region != null &&
                        (lens != MapLens.NEVER_PLAYED || region.neverPlayed > 0),
                    modifier = Modifier.weight(1f).heightIn(min = 48.dp),
                    shape = RoundedCornerShape(24.dp.corner()),
                    contentPadding = PaddingValues(horizontal = 12.dp, vertical = 10.dp),
                ) {
                    Icon(Icons.Rounded.PlayArrow, contentDescription = null,
                        modifier = Modifier.size(20.dp))
                    Text(
                        stringResource(if (lens == MapLens.NEVER_PLAYED)
                            Res.string.map_action_play_unheard else Res.string.map_action_play_region),
                        style = MaterialTheme.typography.labelLarge,
                        modifier = Modifier.padding(start = 6.dp),
                    )
                }
                FilledTonalButton(
                    onClick = { fullscreen = false; onOpenRegion(selectedRegion) },
                    enabled = region != null,
                    modifier = Modifier.weight(1f).heightIn(min = 48.dp),
                    shape = RoundedCornerShape(24.dp.corner()),
                    contentPadding = PaddingValues(horizontal = 12.dp, vertical = 10.dp),
                    colors = ButtonDefaults.filledTonalButtonColors(
                        containerColor = MaterialTheme.colorScheme.surfaceContainerHighest,
                        contentColor = MaterialTheme.colorScheme.onSurface,
                    ),
                ) {
                    Text(stringResource(Res.string.foryou_world_open),
                        style = MaterialTheme.typography.labelLarge)
                }
                OutlinedButton(
                    onClick = { onSmartFromRegion(selectedRegion) },
                    enabled = region != null,
                    modifier = Modifier.weight(1f).heightIn(min = 48.dp),
                    shape = RoundedCornerShape(24.dp.corner()),
                    contentPadding = PaddingValues(horizontal = 12.dp, vertical = 10.dp),
                    colors = ButtonDefaults.outlinedButtonColors(contentColor = MaterialTheme.colorScheme.tertiary),
                ) {
                    Text(stringResource(Res.string.map_action_smart_here),
                        style = MaterialTheme.typography.labelLarge)
                }
            }
        }
        }
    }
    val content: @Composable (Boolean) -> Unit = { expanded ->
    val layoutDirection = LocalLayoutDirection.current
    val bottomContentPadding = if (expanded) 0.dp else contentPadding.calculateBottomPadding()
    BoxWithConstraints(
        Modifier.fillMaxSize()
            .padding(if (expanded) PaddingValues(0.dp) else PaddingValues(
                start = contentPadding.calculateStartPadding(layoutDirection),
                top = contentPadding.calculateTopPadding(),
                end = contentPadding.calculateEndPadding(layoutDirection),
            ))
            .then(if (expanded) Modifier.safeDrawingPadding() else Modifier
                .windowInsetsPadding(WindowInsets.safeDrawing.only(WindowInsetsSides.Horizontal))),
    ) {
        val windowWidth = maxWidth.value
        // Keep the same usable-height breakpoint while scrolling content continues under the
        // floating player's existing fade. Outer bottom padding made a hard cut above that fade.
        val usableHeight = (maxHeight - bottomContentPadding).coerceAtLeast(0.dp)
        if (mapUsesSidePanel(windowWidth, usableHeight.value)) {
            Row(Modifier.fillMaxSize()) {
                plot(Modifier.weight(1f).fillMaxSize().padding(bottom = bottomContentPadding), expanded)
                Column(Modifier.width(mapSidePanelWidth(windowWidth, density.fontScale).dp)) {
                    if (expanded) header()
                    Column(
                        Modifier.weight(1f)
                            .fadingListTop { sideScrollState.canScrollBackward }
                            .verticalScroll(sideScrollState)
                            .padding(bottom = bottomContentPadding),
                    ) {
                        if (!expanded) header()
                        details()
                    }
                }
            }
        } else if (expanded && density.fontScale < 1.5f && maxHeight >= 440.dp) {
            Column(Modifier.fillMaxSize()) {
                header()
                plot(Modifier.weight(1f).fillMaxWidth(), true)
                StableMapLegend(
            legend = MapLenses.legend(lens),
            neutral = neutral,
            accent = accent,
            coolRamp = coolRamp,
            warmRamp = warmRamp,
            outsideRegions = page.outsideRegionCount,
        )
                Row(
                    Modifier.fillMaxWidth().padding(horizontal = 20.dp, vertical = 8.dp),
                    verticalAlignment = Alignment.CenterVertically,
                    horizontalArrangement = Arrangement.spacedBy(12.dp),
                ) {
                    Text(
                        selectedRegionDescription,
                        style = MaterialTheme.typography.titleMedium.metadata(),
                        maxLines = 1,
                        overflow = TextOverflow.Ellipsis,
                        modifier = Modifier.weight(1f),
                    )
                    if (outsideFocus != null) {
                        TextButton(onClick = { currentOpenTrack(outsideFocus.trackId) }) {
                            Text(stringResource(Res.string.cd_more_options))
                        }
                    } else {
                        TextButton(onClick = { fullscreen = false; onOpenRegion(selectedRegion) }) {
                            Text(stringResource(Res.string.foryou_world_open))
                        }
                    }
                }
            }
        } else {
            // Short/narrow windows and enlarged text retain an accessible scrolling layout.
            Column(Modifier.fillMaxSize()) {
                if (expanded) header()
                Column(
                    Modifier.weight(1f)
                        .fadingListTop { pageScrollState.canScrollBackward }
                        .verticalScroll(pageScrollState)
                        // End padding scrolls with the controls: at the end every action clears
                        // the player, while earlier content dissolves into its dock fade.
                        .padding(bottom = bottomContentPadding),
                ) {
                    if (!expanded) header()
                    plot(Modifier.height(mapPortraitPlotHeight(windowWidth).dp), false)
                    details()
                }
            }
        }
    }
    }
    if (fullscreen) {
        // A playlist shortcut or an opened file comes from outside while the Map fills the screen: the page or the
        // player it opens lies under this window.
        val shown by rememberUpdatedState(libraryShown)
        LaunchedEffect(Unit) {
            snapshotFlow { shown() }.first { !it }
            fullscreen = false
        }
        Dialog(
            onDismissRequest = { fullscreen = false },
            properties = fullscreenDialogProperties(),
        ) {
            val themeMode by AppGraph.settings.themeMode.collectAsState()
            PlatformThemeEffect(
                darkTheme = MaterialTheme.colorScheme.surface.luminance() < 0.5f,
                followsSystem = themeMode == ThemeMode.SYSTEM,
            )
            Surface(Modifier.fillMaxSize(), color = MaterialTheme.colorScheme.surface) {
                Box {
                    content(true)
                    snackbar?.let {
                        AppSnackbarHost(it, Modifier.align(Alignment.BottomCenter).navigationBarsPadding())
                    }
                }
            }
        }
    } else {
        content(false)
    }
}

/** Measure all small keys but place only the active one: even a translated, wrapping legend
 * cannot resize the full-screen plot. Unplaced children draw nothing and expose no semantics.
 */
@Composable
private fun StableMapLegend(
    legend: MapLegend,
    neutral: Color,
    accent: Color,
    coolRamp: List<Color>,
    warmRamp: List<Color>,
    outsideRegions: Int,
) {
    Box(Modifier.fillMaxWidth()) {
        for (candidate in MapLegend.entries) {
            Box(Modifier.layout { measurable, constraints ->
                val placeable = measurable.measure(constraints)
                layout(placeable.width, placeable.height) {
                    if (candidate == legend) placeable.placeRelative(0, 0)
                }
            }) {
                MapLegendRow(candidate, neutral, accent, coolRamp, warmRamp, outsideRegions)
            }
        }
    }
}

/**
 * The legend for the active lens.
 *
 * Quantitative lenses need a key: a sequential ramp with no scale is decoration, and never-played
 * needs its key stated because size and colour together carry a meaning neither states alone.
 * Sequential legends are discrete swatches rather than a gradient — six steps, matching the six the
 * map draws.
 */
@Composable
private fun MapLegendRow(
    legend: MapLegend,
    neutral: Color,
    accent: Color,
    coolRamp: List<Color>,
    warmRamp: List<Color>,
    outsideRegions: Int,
) {
    FlowRow(
        Modifier.fillMaxWidth().padding(horizontal = 20.dp, vertical = 8.dp),
        horizontalArrangement = Arrangement.spacedBy(6.dp),
        verticalArrangement = Arrangement.spacedBy(4.dp),
    ) {
        when (legend) {
            MapLegend.REGION_SELECTION -> {
                LegendKey(accent, stringResource(Res.string.map_legend_selected))
                LegendKey(neutral, stringResource(Res.string.map_legend_rest))
            }
            MapLegend.NEVER_PLAYED_KEY -> {
                LegendKey(accent, stringResource(Res.string.map_legend_never))
                LegendKey(neutral, stringResource(Res.string.map_legend_played))
            }
            MapLegend.PLAY_RAMP -> {
                LegendLabel(stringResource(Res.string.map_legend_never))
                Row(horizontalArrangement = Arrangement.spacedBy(3.dp),
                    modifier = Modifier.align(Alignment.CenterVertically)) {
                    for (step in coolRamp) Swatch(step)
                }
                LegendLabel(stringResource(Res.string.map_legend_played))
            }
            MapLegend.SKIP_RAMP -> {
                LegendLabel(stringResource(Res.string.map_legend_never_skips))
                Row(horizontalArrangement = Arrangement.spacedBy(3.dp),
                    modifier = Modifier.align(Alignment.CenterVertically)) {
                    for (step in warmRamp) Swatch(step)
                }
                LegendLabel(stringResource(Res.string.map_legend_always_skips))
            }
        }
        if (outsideRegions > 0) {
            Row(horizontalArrangement = Arrangement.spacedBy(5.dp), verticalAlignment = Alignment.CenterVertically) {
                Canvas(Modifier.size(10.dp)) {
                    drawCircle(neutral, 4.dp.toPx(), style = Stroke(1.5.dp.toPx()))
                }
                LegendLabel(stringResource(Res.string.map_legend_outside) + " · " + outsideRegions)
            }
        }
    }
}

@Composable
private fun LegendKey(color: Color, label: String) {
    Row(horizontalArrangement = Arrangement.spacedBy(6.dp),
        verticalAlignment = Alignment.CenterVertically) {
        Swatch(color)
        LegendLabel(label)
    }
}

@Composable
private fun Swatch(color: Color) {
    Box(Modifier.size(width = 13.dp, height = 9.dp).background(color, RoundedCornerShape(2.dp)))
}

@Composable
private fun LegendLabel(text: String) {
    Text(
        text = text,
        style = MaterialTheme.typography.labelSmall,
        color = MaterialTheme.colorScheme.onSurfaceVariant,
    )
}

/** Nearest label centre in normalized map space. A hint only, never a change to membership or play actions. */
internal fun nearestRegionTo(dot: MapDot, centroids: List<Pair<Int, Offset>>): Int? =
    centroids.minByOrNull { (_, offset) ->
        val dx = dot.x - offset.x
        val dy = dot.y - offset.y
        dx * dx + dy * dy
    }?.first

/**
 * Centre of each of the [limit] largest regions, for the on-map labels.
 *
 * Unclaimed dots ([MapDot.NO_REGION]) are not a region and have no name: left in, they would group
 * into a pseudo-region that can outrank real ones, take one of the [limit] label slots, and then draw
 * nothing at all when `regionNames` has no entry for it.
 *
 * Pure and Compose-free by construction (it only touches [MapPage] and [Offset] arithmetic), so it
 * is exercised directly in `MapTabTest` rather than through a screenshot.
 */
internal fun largestRegionCentroids(page: MapPage, limit: Int): List<Pair<Int, Offset>> =
    page.dots.filter(MapDot::claimed)
        .groupBy { it.region }
        .entries
        .sortedByDescending { it.value.size }
        .take(limit)
        .map { (region, members) -> region to mapRegionAnchor(members) }

/**
 * Place the label over a populated part of its own region. A coordinate median can land in
 * another island between two lobes. Score members by local support, softly preferring the
 * middle to a remote tight pocket. Both radii are in normalized map coordinates.
 *
 * Limit the number of reference points per member on a large library. The page cache keeps
 * this pass out of draws and listening updates. Stable order makes a rescan reproducible.
 */
internal fun mapRegionAnchor(members: List<MapDot>): Offset {
    require(members.isNotEmpty())
    val middle = Offset(median(members.map { it.x }), median(members.map { it.y }))
    if (members.size < 3) return middle
    val sorted = members.sortedBy { it.trackId.value }
    val sample = if (sorted.size <= 192) sorted else List(192) { sorted[it * sorted.size / 192] }
    val point = sorted.maxBy { candidate ->
        var support = 0.0
        for (neighbour in sample) {
            val x = (candidate.x - neighbour.x).toDouble()
            val y = (candidate.y - neighbour.y).toDouble()
            support += 1.0 / (1.0 + (x * x + y * y) / (0.04 * 0.04))
        }
        val dx = (candidate.x - middle.x).toDouble()
        val dy = (candidate.y - middle.y).toDouble()
        support / (1.0 + (dx * dx + dy * dy) / (0.15 * 0.15))
    }
    return Offset(point.x, point.y)
}

/** Middle coordinate of one axis, averaging the two middle values of an even count. */
private fun median(values: List<Float>): Float {
    if (values.isEmpty()) return 0f
    val sorted = values.sorted()
    val middle = sorted.size / 2
    return if (sorted.size % 2 == 1) sorted[middle] else (sorted[middle - 1] + sorted[middle]) / 2f
}

/**
 * TalkBack actions for the regions the page can actually select.
 *
 * A Compose [Canvas] has no child semantics for the dots it draws, so coordinate gestures alone
 * make region selection impossible without sight. These named actions expose the same choices on
 * the Canvas node. They follow [io.github.nikitasud.latentjam.history.LibraryListening.regions]
 * rather than every `regionNames` slot: only a region with listening/card data is an honest target
 * for the panel and its Play/SMART buttons. Malformed duplicate or blank entries are ignored rather
 * than creating indistinguishable accessibility actions.
 *
 * Kept outside the composable so the action callbacks themselves can be regression-tested; invoking
 * one must update the same selected-region state a pointer tap updates.
 */
/**
 * Compose on Android throws while building the accessibility tree once one node has 32 custom
 * actions (`size >= 32`, despite its "more than 32" message), and that crashes the app for TalkBack
 * and any other accessibility service. A 1,107-track library already has 35 regions and 10,000
 * tracks give about 96, so only the first regions in listening order get actions; every region
 * stays reachable from the region selector.
 */
internal const val MAX_REGION_ACCESSIBILITY_ACTIONS: Int = 31

internal fun regionAccessibilityActions(
    page: MapPage,
    onSelect: (Int) -> Unit,
): List<CustomAccessibilityAction> {
    val seen = mutableSetOf<Int>()
    return page.listening.regions.asSequence().mapNotNull { regionListening ->
        val region = regionListening.region
        val name = page.regionNames.getOrNull(region)?.takeIf(String::isNotBlank)
        if (name == null || !seen.add(region)) {
            null
        } else {
            CustomAccessibilityAction(label = name) {
                onSelect(region)
                true
            }
        }
    }.take(MAX_REGION_ACCESSIBILITY_ACTIONS).toList()
}

/**
 * The floor of both sequential ramps' alpha range.
 *
 * Not the naive 0 (fully transparent, i.e. background): [MapInk.Ramp] step 0 and [MapInk.Neutral]
 * (`outlineVariant`) both read as "a quiet grey near the surface" by design, and at a 0-anchored
 * ramp they become the *same* grey. Measured against this app's actual [NeutralLightColors] /
 * [NeutralDarkColors] (`primary` = 0x1F1F1F light / 0xE6E6E6 dark, `outlineVariant` = 0xCFCFCF
 * light / 0x3A3A3A dark, blended over a 0xFFFFFF / 0x000000 surface): the step-0 alpha this file
 * shipped with first, 0.18, blends to within 8 of 255 per channel of `outlineVariant` on the light
 * scheme (215 vs 207) and within 17 on the dark one (41 vs 58) — close enough that "barely played"
 * and "never played" are indistinguishable greys on the one lens whose entire job is to separate
 * them. Raising the floor to 0.40 widens that gap to roughly 40 and 34 respectively, which is
 * plainly visible on both schemes; 1.0 (full ink) is unaffected. (The light scheme has since moved
 * to a 0xF1F1F4 floor with a 0xDCDCE2 `outlineVariant`, which only widens the light gap.)
 */
private const val RAMP_FLOOR_ALPHA = 0.40f

@Composable
private fun rememberCoolRamp(): List<Color> {
    val scheme = MaterialTheme.colorScheme
    return remember(scheme) { rampAlphas().map { scheme.primary.copy(alpha = it) } }
}

@Composable
private fun rememberWarmRamp(): List<Color> {
    val scheme = MaterialTheme.colorScheme
    return remember(scheme) { rampAlphas().map { scheme.error.copy(alpha = it) } }
}

/** Reset control and rebuild indicator share a constant slot to keep the plot height stable. */
private val MAP_HEADER_CONTROL_DP = 96.dp

/** [MapLenses.RAMP_STEPS] alphas, evenly spaced from [RAMP_FLOOR_ALPHA] to fully opaque. */
private fun rampAlphas(): List<Float> {
    val steps = MapLenses.RAMP_STEPS
    return List(steps) { i -> RAMP_FLOOR_ALPHA + (1f - RAMP_FLOOR_ALPHA) * i / (steps - 1) }
}

private fun lensLabel(lens: MapLens) = when (lens) {
    MapLens.WORLDS -> Res.string.map_lens_worlds
    MapLens.PLAYS -> Res.string.map_lens_plays
    MapLens.NEVER_PLAYED -> Res.string.map_lens_never_played
    MapLens.SKIPS -> Res.string.map_lens_skips
}

@Composable
private fun headline(lens: MapLens, page: MapPage): String {
    val listening = page.listening
    return when (lens) {
        // Compact, localized count fragments keep the overview clear of instructions. Partial
        // coverage still uses its explanatory sentence so no unclaimed tracks disappear from it.
        MapLens.WORLDS -> {
            // `listening.trackCount` counts the tracks a region claimed (it is `regionOf.size`),
            // which is NOT the number of tracks on screen: unclaimed ones are drawn too (see
            // MapDot.NO_REGION), 90 of 877 on a real library. Reporting only the claimed count next
            // to a map that plainly shows more dots than that invites the obvious reading -- that
            // 787 is the size of the library -- and gets it wrong by a tenth. When the two differ,
            // say both; when every drawn track has a region, the shorter sentence is still exactly
            // true, so nothing changes for a library whose regions cover it. The `>` also means a
            // page with more claimed tracks than dots (region members that never got a position)
            // keeps the old sentence rather than printing "787 of 780".
            val drawn = page.dots.size
            val claimed = listening.trackCount
            val regions = pluralStringResource(
                Res.plurals.count_regions,
                listening.regions.size,
                listening.regions.size,
            )
            if (drawn > claimed) {
                stringResource(
                    Res.string.map_headline_worlds_partial,
                    claimed,
                    pluralStringResource(Res.plurals.count_tracks, drawn, drawn),
                    regions,
                )
            } else {
                pluralStringResource(Res.plurals.count_tracks, claimed, claimed) + " · " + regions
            }
        }
        // %1$s is the same count_tracks contract: "half your plays come from 12 tracks", not "12".
        MapLens.PLAYS -> stringResource(
            Res.string.map_headline_plays,
            pluralStringResource(
                Res.plurals.count_tracks,
                listening.tracksForHalfOfPlays,
                listening.tracksForHalfOfPlays,
            ),
            percent(listening.tracksForHalfOfPlays, listening.trackCount),
        )
        MapLens.NEVER_PLAYED -> {
            val region = unplayedHeadlineRegion(page)
            val total = pluralStringResource(
                Res.plurals.count_tracks, listening.trackCount, listening.trackCount,
            )
            if (region == null) {
                stringResource(
                    Res.string.map_headline_unplayed_total, listening.neverPlayed, total,
                )
            } else {
                stringResource(
                    Res.string.map_headline_never_played,
                    listening.neverPlayed,
                    total,
                    bidiWrap(page.regionNames[region.region]),
                    percent(region.neverPlayed, region.trackCount),
                )
            }
        }
        MapLens.SKIPS -> {
            val skippiest = listening.skippiestRegion
            val region = listening.regions.firstOrNull { it.region == skippiest }
            stringResource(
                Res.string.map_headline_skips,
                bidiWrap(page.regionNames.getOrElse(skippiest ?: -1) { "" }),
                ((region?.skipRate ?: 0f) * 100f).roundToInt(),
            )
        }
    }
}

/** A regional comparison is optional; filtering unplayed tracks never needs to invent one. */
internal fun unplayedHeadlineRegion(page: MapPage): RegionListening? {
    val region = page.listening.darkestRegion ?: return null
    if (page.regionNames.getOrNull(region).isNullOrBlank()) return null
    // The darkest eligible region can be fully played while a smaller one still holds every
    // unplayed track; "X is 0% untouched" would then point at the wrong place.
    return page.listening.regions.firstOrNull { it.region == region }?.takeIf { it.neverPlayed > 0 }
}

private fun percent(part: Int, whole: Int): Int =
    if (whole <= 0) 0 else (part * 100f / whole).roundToInt()

private fun largestRegion(page: MapPage): Int =
    page.listening.regions.maxByOrNull { it.trackCount }?.region ?: 0

/**
 * Localize generated semantic names, then distinguish every repeated label in stable region order.
 * An ordinal distinguishes equal genre/decade claims without inventing finer musical evidence.
 * Generic regions keep the same numbering convention; unique proper names remain unchanged.
 */
internal fun regionDisplayNames(
    regions: List<LibraryWorld>,
    discoveryMixLabel: String,
    semanticLabels: Map<LibraryWorldSemanticTitle, String>,
): List<String> {
    val baseNames = regions.map { world ->
        val semanticTitle = world.semanticTitle
        when {
            semanticTitle != null -> semanticLabels[semanticTitle] ?: world.name
            world.nameSource == LibraryWorldNameSource.GENERIC -> discoveryMixLabel
            else -> world.name
        }.trim()
    }
    val counts = baseNames.groupingBy { it.lowercase() }.eachCount()
    val ordinals = mutableMapOf<String, Int>()
    val used = mutableSetOf<String>()
    return baseNames.map { name ->
        val key = name.lowercase()
        if (counts.getValue(key) == 1) {
            used += key
            name
        } else {
            var ordinal = ordinals[key] ?: 0
            var candidate: String
            do {
                ordinal++
                candidate = "$name $ordinal"
                // A real label ending in a number must not collide with a generated suffix.
            } while (candidate.lowercase() in counts || candidate.lowercase() in used)
            ordinals[key] = ordinal
            used += candidate.lowercase()
            candidate
        }
    }
}

/**
 * Whether [mapFallbackRegions] may stand in for an empty `worlds`.
 *
 * Final review finding (IMPORTANT): `worlds` reads empty for two entirely different reasons, and
 * only one of them is "clustering found nothing for this library":
 * - genuinely below `TrackClustering`'s minimum population, or a small library whose k-means `k`
 *   splits it thin enough that no cluster reaches `MIN_CLUSTER_SIZE` -- [mapFallbackRegions]'
 *   actual target.
 * - `worlds` simply has not been discovered *for this library* yet: it starts as `emptyList()` on
 *   first composition, and both `onRebuildAnalysis` and `onBackupRestored` in `App.kt` reset it
 *   (together with `worldLibraryIds`) to `emptyList()` so a stale discovery is never shown as
 *   current. In every one of those cases the discovery effect simply has not reported back yet.
 *
 * Collapsing these into one `worlds.isEmpty()` check let a user who swipes to the Map in the first
 * seconds after launch -- `libraryMixFeatures` already succeeded, but `LibraryWorlds.discover`
 * has not -- see the fallback's "Discovery mix" claim the whole library is one region, even though
 * real regions were seconds away. Once discovery *did* land, `worlds` changing re-keyed the Map's
 * assembly effect and threw away whatever it had just computed.
 *
 * Mirrors the same guard `App.kt`'s For You effect already uses for its own `requestedWorlds`
 * (`worldLibraryIds == loadedIds`): `worlds` may only be trusted -- empty or not -- once discovery
 * has reported on exactly this library's id set.
 */
internal fun mapFallbackShouldApply(
    worlds: List<LibraryWorld>,
    worldLibraryIds: List<TrackId>,
    loadedIds: List<TrackId>,
): Boolean = worlds.isEmpty() && worldLibraryIds == loadedIds

/**
 * Spec section 8, row 3: "fewer tracks than MIN_CLUSTER_SIZE regions can support → fall back to a
 * single unnamed region." `TrackClustering.cluster` returns an empty list below its own minimum
 * population, and in practice also whenever the requested k splits a small library thin enough
 * that no resulting cluster reaches `MIN_CLUSTER_SIZE` -- both leave `LibraryWorlds.discover` with
 * nothing to offer even though indexing finished and a real vector space exists. Without this, the
 * Map's assembly effect had no regions to key dots against and stayed on the indexing state
 * forever, for a user whose indexing had long since completed.
 *
 * Only called once the caller already has a *successful* vector-space fetch and `LibraryWorlds`
 * came back empty from it -- an empty result here (only possible when [laidOutIds] shares nothing
 * with [library]) means there is genuinely nothing to show yet, not that clustering merely has not
 * run, so the caller keeps its existing state in that case rather than treating this as "ready".
 *
 * The synthetic region's name matches `LibraryWorlds`' own generic label for a cluster with no
 * strong shared claim ([LibraryWorldNameSource.GENERIC], text "Discovery mix") — this fallback
 * makes exactly that claim about the whole library, so the same honest, unnamed-in-spirit name
 * applies. Region names are not localized anywhere in this system today (every `LibraryWorld.name`
 * — genre, artist, or this generic label — is generated in `:core:smart` as plain, unlocalized
 * text), so no new locale strings are needed for it.
 *
 * Pure and Compose-free, so it is exercised directly in `MapTabTest` rather than through the full
 * assembly effect.
 */
internal fun mapFallbackRegions(
    library: List<TrackDescriptor>,
    laidOutIds: List<TrackId>,
): List<LibraryWorld> {
    // See mapFallbackShouldApply's doc for why callers must check that predicate before calling
    // this -- an empty `worlds` list means either "clustering found nothing" (this function's job)
    // or "clustering has not reported on this library yet" (not this function's job), and this
    // function has no way to tell those apart on its own.
    val byId = library.associateById()
    val tracks = laidOutIds.mapNotNull(byId::get)
    if (tracks.isEmpty()) return emptyList()
    return listOf(
        LibraryWorld(
            name = "Discovery mix",
            tracks = tracks,
            nameSource = LibraryWorldNameSource.GENERIC,
        ),
    )
}

/**
 * Where [dot] lands on screen, in the same zoomed/panned space for every reader of the map: the
 * `Canvas` draw loop (which centres each dot here) and [nearest] (which hit-tests against the same
 * point) both call this rather than each keeping its own copy of the arithmetic, so the two cannot
 * drift apart the way two independently-written copies could.
 */
internal fun screenPosition(
    dot: MapDot,
    width: Float,
    height: Float,
    zoom: Float,
    panX: Float,
    panY: Float,
): Offset = screenPoint(dot.x, dot.y, width, height, zoom, panX, panY)

/**
 * [screenPosition] for a point that is not a dot — a region centroid, for [labelTopLeft].
 *
 * The transform itself lives here so that dots and the labels naming their regions cannot drift out
 * of alignment: a label placed by one copy of this arithmetic and dots drawn by another would
 * disagree about where a region *is* the moment either copy was edited.
 */
internal fun screenPoint(
    x: Float,
    y: Float,
    width: Float,
    height: Float,
    zoom: Float,
    panX: Float,
    panY: Float,
): Offset = Offset(
    x = x * width * zoom + panX,
    y = y * height * zoom + panY,
)

/** A viewport shared by gesture handling and drawing. Pan is in screen pixels. */
internal data class MapViewport(val zoom: Float, val panX: Float, val panY: Float)

/** Keep the point under the fingers fixed while pinching, then constrain the map to its viewport. */
internal fun transformMapViewport(
    current: MapViewport,
    centroid: Offset,
    pan: Offset,
    gestureZoom: Float,
    width: Float,
    height: Float,
): MapViewport {
    val newZoom = (current.zoom * gestureZoom).coerceIn(1f, 6f)
    val ratio = newZoom / current.zoom
    return MapViewport(
        zoom = newZoom,
        panX = (centroid.x - (centroid.x - current.panX) * ratio + pan.x)
            .coerceIn(width * (1f - newZoom), 0f),
        panY = (centroid.y - (centroid.y - current.panY) * ratio + pan.y)
            .coerceIn(height * (1f - newZoom), 0f),
    )
}

internal data class MapLabelAnchor(
    val region: Int,
    val centre: Offset,
    val width: Float,
    val height: Float,
    val labelId: Int = region,
    val minZoom: Float = 1f,
    val maxZoom: Float = Float.POSITIVE_INFINITY,
)

internal data class MapLabelPlacement(
    val region: Int,
    val bounds: Rect,
    val labelId: Int = region,
    val leader: Offset? = null,
    val target: Offset = bounds.center,
)

/**
 * One layout shared by painting and tapping. Song-accent and theme animations redraw the Canvas
 * without moving the viewport: keep collision detection and its temporary Rects out of those
 * frames. Anchors include label size and selection order; changing either creates a new cache.
 * This is a UI-thread cache, like [MapDotIndex], not Compose state that could invalidate drawing.
 */
internal class MapLabelLayout(
    private val anchors: List<MapLabelAnchor>,
    private val spotlight: Offset? = null,
    private val density: MapLabelDensity? = null,
) {
    private var cachedWidth = Float.NaN
    private var cachedHeight = Float.NaN
    private var cachedZoom = Float.NaN
    private var cachedPanX = Float.NaN
    private var cachedPanY = Float.NaN
    private var cachedMargin = Float.NaN
    private var cachedPlacements: List<MapLabelPlacement> = emptyList()

    fun placements(
        width: Float,
        height: Float,
        zoom: Float,
        panX: Float,
        panY: Float,
        marginPx: Float,
    ): List<MapLabelPlacement> {
        if (width == cachedWidth && height == cachedHeight && zoom == cachedZoom &&
            panX == cachedPanX && panY == cachedPanY && marginPx == cachedMargin
        ) return cachedPlacements
        val original = mapLabelPlacements(anchors, width, height, zoom, panX, panY, marginPx, spotlight)
        val result = density?.sideStep(
            original, width, height, zoom, panX, panY, marginPx,
            spotlight?.let { screenPoint(it.x, it.y, width, height, zoom, panX, panY) },
        ) ?: original
        cachedWidth = width
        cachedHeight = height
        cachedZoom = zoom
        cachedPanX = panX
        cachedPanY = panY
        cachedMargin = marginPx
        cachedPlacements = result
        return result
    }
}

/**
 * Place labels in priority order (selected region first, then population), omitting collisions.
 * Every region remains available in the selector; zooming reveals labels that could not fit at
 * the overview scale. Hit-testing uses these same bounds, including the label's padded background.
 */
internal fun mapLabelPlacements(
    anchors: List<MapLabelAnchor>,
    width: Float,
    height: Float,
    zoom: Float,
    panX: Float,
    panY: Float,
    marginPx: Float,
    spotlight: Offset? = null,
): List<MapLabelPlacement> {
    val focus = spotlight?.let { screenPoint(it.x, it.y, width, height, zoom, panX, panY) }
    val placements = ArrayList<MapLabelPlacement>(anchors.size)
    // Inflate each accepted rectangle once. Every later candidate checks the same margin.
    val occupied = ArrayList<Rect>()
    for (anchor in anchors) {
        if (zoom < anchor.minZoom || zoom >= anchor.maxZoom) continue
        val topLeft = visibleLabelTopLeft(
            anchor.centre, anchor.width, anchor.height, width, height,
            zoom, panX, panY, marginPx,
        ) ?: continue
        var bounds = Rect(topLeft, Size(anchor.width, anchor.height))
        // Keep the spotlight ring clear even at the centre of the selected region.
        if (focus != null && bounds.inflate(marginPx * 2f).contains(focus)) {
            val above = focus.y - marginPx * 2f - anchor.height
            val below = focus.y + marginPx * 2f
            val y = when {
                above >= marginPx -> above
                below + anchor.height <= height - marginPx -> below
                else -> continue
            }
            bounds = Rect(Offset(topLeft.x, y), Size(anchor.width, anchor.height))
        }
        if (occupied.none { it.overlaps(bounds) }) {
            val target = screenPoint(anchor.centre.x, anchor.centre.y, width, height, zoom, panX, panY)
            placements += MapLabelPlacement(anchor.region, bounds, anchor.labelId, target = target)
            occupied += bounds.inflate(marginPx)
        }
    }
    return placements
}

/**
 * Where a region's name is drawn: centred on the region's centroid, then clamped so the whole label
 * stays inside the canvas.
 *
 * A label is a region's only identity on the map — [MapLenses]' colours carry selection and
 * listening, never which region this is — so half a name is a label that has failed. Centring alone
 * cuts one off whenever a centroid lands within half a label of an edge, which is common: t-SNE
 * pushes distinct regions to the rim of the layout by design, so the outermost regions are exactly
 * the ones whose names get cropped.
 *
 * Clamping moves such a label by at most half its own width, which keeps it touching the cluster it
 * names; nudging every label inward instead — or dropping the ones that do not fit — would either
 * detach interior labels from their regions or leave the map's biggest outer regions anonymous.
 *
 * Pure, like [screenPosition] and [nearest] beside it, so `MapTabTest` pins the geometry directly.
 */
internal fun labelTopLeft(
    centre: Offset,
    labelWidth: Float,
    labelHeight: Float,
    width: Float,
    height: Float,
    zoom: Float,
    panX: Float,
    panY: Float,
    marginPx: Float,
): Offset {
    val centreOnScreen = screenPoint(centre.x, centre.y, width, height, zoom, panX, panY)
    return Offset(
        // max(margin, …) is not defensive dressing: a label wider than the canvas makes the upper
        // bound fall below the lower one, and coerceIn throws on a range whose end precedes its
        // start. Such a label has no fitting position at all, so it pins to the leading edge and
        // shows what there is room for.
        x = (centreOnScreen.x - labelWidth / 2f)
            .coerceIn(marginPx, max(marginPx, width - labelWidth - marginPx)),
        y = (centreOnScreen.y - labelHeight / 2f)
            .coerceIn(marginPx, max(marginPx, height - labelHeight - marginPx)),
    )
}

/**
 * [labelTopLeft] for a centroid that is still in the viewport.
 *
 * At rest every normalized centroid is visible and edge clamping keeps its full name readable.
 * After zooming and panning, however, several centroids can be far outside the viewport. Clamping
 * those names anyway drags all of them onto the same nearest edge or corner, where unrelated labels
 * pile on top of one another even though none of their regions is on screen. An offscreen region has
 * no honest label position; its name returns when its centroid is panned back into view.
 */
internal fun visibleLabelTopLeft(
    centre: Offset,
    labelWidth: Float,
    labelHeight: Float,
    width: Float,
    height: Float,
    zoom: Float,
    panX: Float,
    panY: Float,
    marginPx: Float,
): Offset? {
    val centreOnScreen = screenPoint(centre.x, centre.y, width, height, zoom, panX, panY)
    if (centreOnScreen.x !in 0f..width || centreOnScreen.y !in 0f..height) return null
    return labelTopLeft(
        centre = centre,
        labelWidth = labelWidth,
        labelHeight = labelHeight,
        width = width,
        height = height,
        zoom = zoom,
        panX = panX,
        panY = panY,
        marginPx = marginPx,
    )
}

/**
 * How far a clamped label stays clear of the canvas edge.
 *
 * A clamp to exactly the edge is correct and still reads as broken: measured on the device, the
 * right-hand region's name ended 4 px from a 1080 px screen's border, close enough to the bezel that
 * it looks cut off even though every glyph is drawn. This is only ever spent on labels the clamp
 * actually moved — an interior label is untouched — so it costs nothing in the common case.
 */
internal val LABEL_EDGE_MARGIN_DP = 6.dp

/**
 * Screen-space hit radius for a tap, sized to Material's ~48dp minimum touch target so a finger —
 * not the 2 px dot — sets the tap tolerance, consistently across every screen density.
 *
 * Expressed in dp rather than raw px: a raw-px radius is a different physical size on every device
 * (24 raw px, this file's previous value, is a generous target at 1x density but only ~8dp — well
 * under any touch-target guidance — at 3x). Converted to px at the call site via the pointerInput
 * block's own [androidx.compose.ui.unit.Density] so [nearest] itself stays a pure function over
 * plain numbers.
 */
internal val HIT_RADIUS_DP = 24.dp

/**
 * The dot nearest a tap, within [hitRadiusPx], in the same zoomed/panned space [MapTab] draws in
 * (via [screenPosition]).
 *
 * Pure: takes the transform and the hit radius as plain numbers rather than reading
 * [androidx.compose.ui.input.pointer] state or [androidx.compose.ui.unit.Density] directly, so
 * `MapTabTest` can pin down that this formula — the same one the `Canvas` draw loop uses — resolves
 * a tap correctly, without going through Compose UI at all.
 */
internal fun nearest(
    dots: List<MapDot>,
    tap: Offset,
    width: Int,
    height: Int,
    zoom: Float,
    panX: Float,
    panY: Float,
    hitRadiusPx: Float,
    labels: List<MapLabelPlacement> = emptyList(),
    lens: MapLens = MapLens.WORLDS,
    selected: Int = MapDot.NO_REGION,
    focus: TrackId? = null,
): MapDot? {
    if (labels.any { it.bounds.contains(tap) }) return null
    var best: MapDot? = null
    var bestLayer = -1
    var bestDistance = Float.MAX_VALUE
    for (dot in dots) {
        val position = screenPosition(dot, width.toFloat(), height.toFloat(), zoom, panX, panY)
        val dx = position.x - tap.x
        val dy = position.y - tap.y
        val distance = dx * dx + dy * dy
        if (distance > bestDistance || distance >= hitRadiusPx * hitRadiusPx ||
            position.x !in 0f..width.toFloat() || position.y !in 0f..height.toFloat() ||
            labels.any { it.bounds.contains(position) }
        ) continue
        val layer = if (dot.trackId == focus) 3 else MapLenses.layer(lens, dot, selected)
        if (distance < bestDistance || (distance == bestDistance && layer >= bestLayer)) {
            bestDistance = distance
            best = dot
            bestLayer = layer
        }
    }
    return best.takeIf { bestDistance < hitRadiusPx * hitRadiusPx }
}

/**
 * What the Map can truthfully say while it waits for the library's analysis. "Still reading" was
 * shown whatever the analysis was doing, so a pass that had stopped, or an engine that never
 * started, left the Map promising a map that would never come.
 */
internal sealed interface MapIndexingHelp {
    /** The analysis is running: how far it has got. */
    data class Progress(
        val done: Int,
        val total: Int,
        val etaMinutes: Int? = null,
        /** A waiting or pausing pass shows why instead of its count. */
        val phase: AnalysisPhase? = null,
    ) : MapIndexingHelp

    /** The user paused the analysis: nothing moves until Continue. */
    /** [done] is null until the pass has counted (never "0 of N" right after a cold start). */
    data class Paused(val done: Int?, val total: Int) : MapIndexingHelp

    /** Nothing will happen by itself: the engine failed, or the pass stopped before finishing. */
    data class Stopped(val engine: EngineState) : MapIndexingHelp

    /** Starting up, or between phases: the plain "still reading" message. */
    data object Waiting : MapIndexingHelp
}

internal fun mapIndexingHelp(indexing: AutomaticIndexingState, engine: EngineState): MapIndexingHelp = when {
    engine is EngineState.Failed -> MapIndexingHelp.Stopped(engine)
    indexing.running && indexing.progressKnown && indexing.trackIds.isNotEmpty() ->
        MapIndexingHelp.Progress(
            indexing.done.coerceAtMost(indexing.trackIds.size),
            indexing.trackIds.size,
            indexing.etaMinutes,
            indexing.phase,
        )
    !indexing.running && !indexing.complete && indexing.trackIds.isNotEmpty() &&
        indexing.stopReason == AnalysisStopReason.USER ->
        MapIndexingHelp.Paused(
            indexing.done.coerceAtMost(indexing.trackIds.size).takeIf { indexing.progressKnown },
            indexing.trackIds.size,
        )
    // A pass for this library ran and ended without even the metadata phase: it was interrupted.
    !indexing.running && indexing.trackIds.isNotEmpty() && !indexing.metadataReady ->
        MapIndexingHelp.Stopped(engine)
    else -> MapIndexingHelp.Waiting
}

@Composable
private fun MapIndexingStatus(onRetry: () -> Unit) {
    val indexing by AppGraph.automaticIndexing.collectAsState()
    val engineState by AppGraph.engine.state.collectAsState()
    val help = mapIndexingHelp(indexing, engineState)
    Column(horizontalAlignment = Alignment.CenterHorizontally) {
        Text(
            text = when (help) {
                is MapIndexingHelp.Stopped -> if (help.engine is EngineState.Failed) {
                    describeEngineState(help.engine)
                } else {
                    stringResource(Res.string.map_unavailable)
                }
                else -> stringResource(Res.string.map_empty_indexing)
            },
            style = MaterialTheme.typography.bodyMedium,
            color = MaterialTheme.colorScheme.onSurfaceVariant,
            textAlign = TextAlign.Center,
        )
        when (help) {
            // Minutes to hours: a bar that fills, with the count and, once known, the time left.
            is MapIndexingHelp.Progress -> {
                AppLinearProgress(
                    progress = { if (help.total == 0) 0f else help.done.toFloat() / help.total },
                    modifier = Modifier.padding(top = 16.dp).width(MAP_PROGRESS_WIDTH),
                )
                Text(
                    text = if (help.phase != null) {
                        analysisPhaseText(help.phase)
                    } else if (help.etaMinutes == null) {
                        stringResource(Res.string.intelligence_analysis_progress, help.done, help.total)
                    } else {
                        stringResource(Res.string.indexing_notification_progress_eta, help.done, help.total, help.etaMinutes)
                    },
                    style = MaterialTheme.typography.bodySmall,
                    color = MaterialTheme.colorScheme.onSurfaceVariant,
                    modifier = Modifier.padding(top = 8.dp),
                )
            }
            is MapIndexingHelp.Stopped -> OutlinedButton(onClick = onRetry, modifier = Modifier.padding(top = 16.dp)) {
                Text(stringResource(Res.string.intelligence_retry))
            }
            is MapIndexingHelp.Paused -> {
                if (help.done != null) {
                    Text(
                        text = stringResource(Res.string.analysis_paused_by_you, help.done, help.total),
                        style = MaterialTheme.typography.bodySmall,
                        color = MaterialTheme.colorScheme.onSurfaceVariant,
                        modifier = Modifier.padding(top = 8.dp),
                    )
                }
                OutlinedButton(onClick = AppGraph::continueAutomaticIndexing, modifier = Modifier.padding(top = 16.dp)) {
                    Text(stringResource(Res.string.analysis_action_continue))
                }
            }
            // Usually seconds with no measure to show: a spinner, and only once the wait is
            // long enough to notice, so a quick start does not flash one.
            MapIndexingHelp.Waiting -> AfterAMoment { held ->
                val place = Modifier.padding(top = 16.dp).size(24.dp)
                if (held) Box(place) else AppSpinner(modifier = place, strokeWidth = 2.5.dp)
            }
        }
    }
}

/**
 * Shows [content] only once it has been wanted for [SHOW_PROGRESS_AFTER_MS]. Told that it is held, it keeps its place
 * without moving: the page outlives a swipe to another tab, and a spinner there would ask for frames nobody sees.
 */
@Composable
private fun AfterAMoment(content: @Composable (held: Boolean) -> Unit) {
    var shown by remember { mutableStateOf(false) }
    LaunchedEffect(Unit) {
        delay(SHOW_PROGRESS_AFTER_MS)
        shown = true
    }
    if (shown) content(LocalEndlessMotionHeld.current.value)
}

/** Below about a second a progress indicator only flickers; past it, it says work is going on. */
private const val SHOW_PROGRESS_AFTER_MS = 1_000L

private val MAP_PROGRESS_WIDTH = 240.dp
