/*
 * Copyright (c) 2026 LatentJam Project
 * SPDX-License-Identifier: Apache-2.0
 */
package io.github.nikitasud.latentjam.app

import io.github.nikitasud.latentjam.history.PickSurface
import androidx.compose.runtime.getValue
import androidx.compose.runtime.setValue
import androidx.compose.ui.platform.testTag
import androidx.compose.animation.core.FastOutSlowInEasing
import androidx.compose.animation.AnimatedContent
import androidx.compose.animation.animateColorAsState
import androidx.compose.animation.core.Animatable
import androidx.compose.animation.core.Spring
import androidx.compose.animation.core.animateDpAsState
import androidx.compose.animation.core.animateFloatAsState
import androidx.compose.animation.core.spring
import androidx.compose.animation.core.RepeatMode as AnimationRepeatMode
import androidx.compose.animation.core.StartOffset
import androidx.compose.animation.core.animateFloat
import androidx.compose.animation.core.infiniteRepeatable
import androidx.compose.animation.core.rememberInfiniteTransition
import androidx.compose.animation.core.tween
import androidx.compose.animation.AnimatedVisibility
import androidx.compose.animation.fadeIn
import androidx.compose.animation.fadeOut
import androidx.compose.foundation.background
import androidx.compose.foundation.clickable
import androidx.compose.foundation.interaction.MutableInteractionSource
import androidx.compose.foundation.gestures.awaitEachGesture
import androidx.compose.foundation.gestures.awaitFirstDown
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.BoxWithConstraints
import androidx.compose.foundation.layout.Column
import androidx.compose.ui.graphics.Brush
import androidx.compose.ui.draw.drawBehind
import androidx.compose.ui.layout.layoutId
import androidx.compose.ui.layout.onSizeChanged
import androidx.compose.runtime.mutableFloatStateOf
import androidx.compose.foundation.layout.asPaddingValues
import androidx.compose.ui.unit.Dp
import androidx.compose.foundation.layout.ColumnScope
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.Spacer
import androidx.compose.foundation.layout.WindowInsets
import androidx.compose.foundation.layout.WindowInsetsSides
import androidx.compose.foundation.layout.fillMaxHeight
import androidx.compose.foundation.layout.PaddingValues
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.height
import androidx.compose.foundation.layout.heightIn
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.layout.width
import androidx.compose.foundation.layout.navigationBars
import androidx.compose.foundation.layout.widthIn
import androidx.compose.foundation.layout.navigationBarsPadding
import androidx.compose.foundation.layout.only
import androidx.compose.foundation.layout.safeDrawing
import androidx.compose.foundation.layout.windowInsetsBottomHeight
import androidx.compose.foundation.layout.windowInsetsPadding
import androidx.compose.foundation.lazy.LazyColumn
import androidx.compose.foundation.lazy.itemsIndexed
import androidx.compose.foundation.lazy.rememberLazyListState
import androidx.compose.foundation.rememberScrollState
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.foundation.text.BasicText
import androidx.compose.foundation.text.selection.SelectionContainer
import androidx.compose.foundation.verticalScroll
import androidx.compose.material.icons.Icons
import androidx.compose.material.icons.automirrored.rounded.KeyboardArrowRight
import androidx.compose.material.icons.automirrored.rounded.QueueMusic
import androidx.compose.material.icons.rounded.Close
import androidx.compose.material.icons.rounded.Favorite
import androidx.compose.material.icons.rounded.FavoriteBorder
import androidx.compose.material.icons.rounded.KeyboardArrowDown
import androidx.compose.material.icons.rounded.LibraryAdd
import androidx.compose.material.icons.rounded.Lyrics
import androidx.compose.material.icons.rounded.MoreVert
import androidx.compose.material.icons.rounded.Pause
import androidx.compose.material.icons.rounded.PlayArrow
import androidx.compose.material.icons.rounded.Repeat
import androidx.compose.material.icons.rounded.RepeatOne
import androidx.compose.material3.BottomSheetScaffold
import androidx.compose.material3.BottomSheetDefaults
import androidx.compose.material3.ExperimentalMaterial3Api
import androidx.compose.material3.FilledIconButton
import androidx.compose.material3.Icon
import androidx.compose.material3.IconButton
import androidx.compose.material3.IconButtonDefaults
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.LocalContentColor
import androidx.compose.material3.Surface
import androidx.compose.material3.SwipeToDismissBox
import androidx.compose.material3.SwipeToDismissBoxValue
import androidx.compose.material3.SwipeToDismissBoxState
import androidx.compose.material3.SwipeToDismissBoxDefaults
import androidx.compose.material3.Text
import androidx.compose.material3.TextButton
import androidx.compose.material3.rememberBottomSheetScaffoldState
import androidx.compose.material3.rememberModalBottomSheetState
import androidx.compose.runtime.Composable
import androidx.compose.runtime.collectAsState
import androidx.compose.runtime.CompositionLocalProvider
import androidx.compose.runtime.LaunchedEffect
import androidx.lifecycle.Lifecycle
import androidx.lifecycle.compose.LocalLifecycleOwner
import androidx.lifecycle.repeatOnLifecycle
import androidx.compose.runtime.derivedStateOf
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.mutableLongStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.SideEffect
import androidx.compose.runtime.rememberCoroutineScope
import androidx.compose.runtime.rememberUpdatedState
import androidx.compose.runtime.snapshotFlow
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.alpha
import androidx.compose.ui.draw.clip
import androidx.compose.ui.draw.clipToBounds
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.graphics.compositeOver
import androidx.compose.ui.graphics.TransformOrigin
import androidx.compose.ui.graphics.graphicsLayer
import androidx.compose.ui.input.nestedscroll.nestedScroll
import androidx.compose.ui.input.pointer.pointerInput
import androidx.compose.ui.input.pointer.PointerEventPass
import androidx.compose.ui.platform.LocalHapticFeedback
import androidx.compose.ui.platform.LocalDensity
import androidx.compose.ui.platform.LocalLayoutDirection
import androidx.compose.ui.semantics.Role
import androidx.compose.ui.semantics.CustomAccessibilityAction
import androidx.compose.ui.semantics.customActions
import androidx.compose.ui.semantics.contentDescription
import androidx.compose.ui.semantics.semantics
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.text.style.TextAlign
import androidx.compose.ui.text.style.TextDecoration
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.unit.LayoutDirection
import androidx.compose.ui.unit.dp
import coil3.compose.AsyncImage
import io.github.nikitasud.latentjam.app.generated.resources.Res
import io.github.nikitasud.latentjam.app.generated.resources.info_cover_remove
import io.github.nikitasud.latentjam.app.generated.resources.cd_track_options_for
import io.github.nikitasud.latentjam.app.generated.resources.cd_now_playing
import io.github.nikitasud.latentjam.app.generated.resources.action_cancel
import io.github.nikitasud.latentjam.app.generated.resources.action_close
import io.github.nikitasud.latentjam.app.generated.resources.action_next
import io.github.nikitasud.latentjam.app.generated.resources.action_pause
import io.github.nikitasud.latentjam.app.generated.resources.action_add_favorite
import io.github.nikitasud.latentjam.app.generated.resources.action_add_to_playlist
import io.github.nikitasud.latentjam.app.generated.resources.action_remove_favorite
import io.github.nikitasud.latentjam.app.generated.resources.action_play
import io.github.nikitasud.latentjam.app.generated.resources.action_previous
import io.github.nikitasud.latentjam.app.generated.resources.action_track_options
import io.github.nikitasud.latentjam.app.generated.resources.cd_repeat_all
import io.github.nikitasud.latentjam.app.generated.resources.cd_repeat_off
import io.github.nikitasud.latentjam.app.generated.resources.cd_repeat_one
import io.github.nikitasud.latentjam.app.generated.resources.cd_shuffle_off
import io.github.nikitasud.latentjam.app.generated.resources.cd_shuffle_on
import io.github.nikitasud.latentjam.app.generated.resources.cd_shuffle_smart
import io.github.nikitasud.latentjam.app.generated.resources.info_lyrics
import io.github.nikitasud.latentjam.app.generated.resources.lyrics_not_found
import io.github.nikitasud.latentjam.app.generated.resources.now_playing_next
import io.github.nikitasud.latentjam.app.generated.resources.now_playing_nothing
import io.github.nikitasud.latentjam.app.generated.resources.now_playing_source
import io.github.nikitasud.latentjam.app.generated.resources.queue_row_continuation
import io.github.nikitasud.latentjam.app.generated.resources.queue_title
import io.github.nikitasud.latentjam.app.generated.resources.queue_title_count
import io.github.nikitasud.latentjam.app.generated.resources.settings_page_move_up
import io.github.nikitasud.latentjam.app.generated.resources.settings_page_move_down
import io.github.nikitasud.latentjam.app.generated.resources.sleep_timer
import io.github.nikitasud.latentjam.app.generated.resources.sleep_timer_active_end_of_track
import io.github.nikitasud.latentjam.app.generated.resources.sleep_timer_active_minutes
import io.github.nikitasud.latentjam.app.generated.resources.sleep_timer_end_of_track
import io.github.nikitasud.latentjam.app.generated.resources.sleep_timer_minutes
import io.github.nikitasud.latentjam.app.generated.resources.sleep_timer_off
import io.github.nikitasud.latentjam.app.generated.resources.track_unknown_artist
import io.github.nikitasud.latentjam.app.generated.resources.track_untitled
import io.github.nikitasud.latentjam.playback.NowPlaying
import io.github.nikitasud.latentjam.playback.EqualizerController
import io.github.nikitasud.latentjam.playback.EqualizerState
import io.github.nikitasud.latentjam.playback.PlaybackController
import io.github.nikitasud.latentjam.playback.PREVIOUS_RESTART_THRESHOLD_MS
import io.github.nikitasud.latentjam.playback.RepeatMode
import io.github.nikitasud.latentjam.playback.SleepTimerState
import io.github.nikitasud.latentjam.playback.ShuffleMode
import io.github.nikitasud.latentjam.history.TrackStats
import io.github.nikitasud.latentjam.smart.TrackDescriptor
import io.github.nikitasud.latentjam.library.tags.Lyrics
import io.github.nikitasud.latentjam.smart.TrackId
import kotlin.math.roundToInt
import kotlinx.coroutines.flow.distinctUntilChanged
import kotlinx.coroutines.flow.map
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.withContext
import kotlinx.coroutines.launch
import kotlinx.coroutines.delay
import kotlin.time.TimeMark
import kotlin.time.TimeSource
import org.jetbrains.compose.resources.pluralStringResource
import org.jetbrains.compose.resources.stringResource

/** How much of the queue sheet stays visible under the player. */
private val QueueTitleRowHeight = 48.dp
private val QueueHandleHeight = 18.dp

// Exactly the handle and the title row. Anything more shows a sliver of the first queue
// row under the title, which reads as a stray strip above the navigation bar.
private val QueuePeekHeight = QueueHandleHeight + QueueTitleRowHeight
private val PLAY_SIZE = 72.dp

/**
 * The play button in a window with little height. Still larger than the 48 dp buttons beside it, and 16 dp less
 * of the height a phone on its side has least of.
 */
private val PLAY_SIZE_COMPACT = 56.dp
private val NEXT_UP_HEIGHT = 36.dp
/** Long enough that skipping through the queue reads no tag on the way; short enough to feel instant. */
private const val LYRICS_PROBE_DELAY_MS = 400L
private val SLEEP_TIMER_MINUTES = listOf(15, 30, 45, 60)
private data class TrackMetadataPresentation(
    val track: TrackDescriptor?,
    val sourceLabel: String?,
)
private enum class PlayerLyricsContentState { LOADING, MISSING, AVAILABLE }

/**
 * One cheap identity token for a queue snapshot.
 *
 * The instance deliberately keeps reference equality: queue rows can use it as a Compose key to
 * reset gesture state after a structural change without hashing/comparing the whole queue once per
 * visible row. Duplicate detection is folded into the same single pass that creates the token.
 */
internal class QueueIdentitySnapshot internal constructor(
    internal val hasDuplicateTrackIds: Boolean,
)

internal fun queueIdentitySnapshot(queue: List<TrackDescriptor>): QueueIdentitySnapshot {
    val seen = HashSet<TrackId>()
    for (track in queue) {
        if (!seen.add(track.id)) return QueueIdentitySnapshot(hasDuplicateTrackIds = true)
    }
    return QueueIdentitySnapshot(hasDuplicateTrackIds = false)
}

/**
 * Lyrics as read for one song ([source]) under one revision of the granted lyrics folders. The
 * player keeps only the last read; it stays valid for its song even while other songs go by.
 */
internal class LyricsReading(val source: Any?, val revision: Any?, val lyrics: Lyrics?)

/** The lyrics to show for [source]: the last read if it was for this song, otherwise none yet. */
internal fun LyricsReading?.lyricsFor(source: Any?): Lyrics? =
    this?.takeIf { source != null && it.source == source }?.lyrics

/** A read for [source] has finished (with or without lyrics). */
internal fun LyricsReading?.readFor(source: Any?): Boolean = source != null && this?.source == source

/** Read only while shown, and only when there is no completed read for this song and revision. */
internal fun LyricsReading?.needsReading(source: Any?, revision: Any?, active: Boolean): Boolean =
    active && source != null && (this == null || this.source != source || this.revision != revision)

/** Stable IDs animate safely; duplicate queues use guaranteed-unique positional keys instead. */
internal fun queueLazyItemKey(
    snapshot: QueueIdentitySnapshot,
    index: Int,
    track: TrackDescriptor,
): Any = if (snapshot.hasDuplicateTrackIds) index else track.id.value

/**
 * Full-screen now-playing view. The background carries the track's accent —
 * sampled from the cover, or derived from its position in latent space when
 * there is no cover — so the screen belongs to the music that is playing.
 *
 * The queue is not hidden behind a button: it sits at the bottom as a sheet
 * that always peeks, so its presence (and the fact that it can be dragged up)
 * is visible without discovery. The transport keeps repeat and shuffle at the
 * outer edges with play/pause largest and centred (Fitts's law).
 */
@OptIn(ExperimentalMaterial3Api::class)
@Composable
fun NowPlayingScreen(
    playback: PlaybackController,
    /**
     * Read where it paints (the cloud, the current queue row), never by this screen itself: the
     * accent cross-fades over several frames on every track change.
     */
    accent: () -> TrackAccent,
    /** Resolved "Playing from" name — collection title, search query, or a surface label. */
    queueSourceLabel: String? = null,
    sleepTimerState: SleepTimerState,
    onStartSleepTimer: (minutes: Int) -> Unit,
    onSleepAtEndOfTrack: () -> Unit,
    onCancelSleepTimer: () -> Unit,
    /** Null on the lock screen, where no menu may lead into the library: the overflow is absent. */
    onTrackMenu: ((TrackDescriptor) -> Unit)?,
    /** Queue rows keep their own information target rather than turning the current cover. */
    onQueueTrackMenu: ((TrackDescriptor) -> Unit)? = onTrackMenu,
    /** Raised by the queue sheet's save affordance with the CURRENT queue as the selection. */
    onAddQueueToPlaylist: (() -> Unit)?,
    isFavorite: Boolean = false,
    onToggleFavorite: () -> Unit = {},
    /** Bumped by the app when "Information" is chosen from the player's own actions sheet. */
    detailsRequest: Int = 0,
    /** Bumped by the app when "Sleep timer" is chosen from the player's own actions sheet. */
    sleepTimerRequest: Int = 0,
    onGoToAlbum: ((TrackDescriptor) -> Unit)? = null,
    onGoToArtist: ((TrackDescriptor) -> Unit)? = null,
    /** Whether the library has the song's album, artist and dot on the Map to lead to ([libraryRow]). */
    leadsToLibrary: (TrackDescriptor) -> Boolean = { true },
    /** Opens the place the queue came from; false when it cannot be found again. */
    onOpenSource: (() -> Boolean)? = null,
    smartQueueLength: Int = DEFAULT_SMART_QUEUE_LENGTH,
    onSmartQueueLength: (Int) -> Unit = {},
    onEditTags: ((TrackDescriptor) -> Unit)? = {},
    onShowOnMap: ((TrackDescriptor) -> Unit)? = null,
    /** Opens Settings at the equalizer, from the back of the cover. */
    onOpenEqualizer: (() -> Unit)? = null,
    active: Boolean = true,
    /** Back closes the player only while it is the open surface, not while merely shown. */
    ownsBack: Boolean = active,
    /**
     * The player has closed all the way and waits hidden below the pill. It stays composed, so this
     * is where it forgets what a fresh player would not show: an expanded queue, a turned cover, a
     * scrolled list.
     */
    parked: Boolean = false,
    /**
     * A downward drag on the cover or the top bar, in screen px per move. The player sheet turns it
     * into its one expansion progress, so the whole player follows the finger without this screen
     * recomposing; [onCollapseRelease] settles it and answers whether the player closes.
     */
    onCollapseDrag: (deltaPx: Float) -> Unit = {},
    onCollapseRelease: (velocity: Float) -> Boolean = { false },
    /** The pull vanished without an up (cancelled, or the cover was replaced mid-gesture). */
    onCollapseAbandon: () -> Unit = {},
    /** Lets the sheet find the cover's place and hide it while a copy flies to the mini player. */
    artworkModifier: Modifier = Modifier,
    /** The lock screen leaves out every entry point that would need an unlock ([PlayerEntry]). */
    surface: PlayerSurface = PlayerSurface.APP,
    /** Shown as a small LatentJam button at the top end; the lock screen's way into the app. */
    onBrand: (() -> Unit)? = null,
    equalizer: EqualizerController? = AppGraph.equalizerOrNull,
    onClose: () -> Unit,
) {
    // Position is intentionally projected out. It changes twice per second, while artwork, queue,
    // sheet and transport controls normally do not; rebuilding this whole screen for each tick was
    // the largest steady-state source of Compose work during playback. Without ticks this follows
    // playback even while the player waits hidden below the pill, so a drag up never reveals the
    // previous song, and nothing that runs off [active] can be left running on a stale "playing".
    val now by remember(playback) {
        playback.state.map { it.copy(positionMs = 0L) }.distinctUntilChanged()
    }.collectPlayerState(playback.state.value.copy(positionMs = 0L), active = true)
    // Only the threshold crossing matters for the backward gesture, never each position tick.
    val previousRestarts by remember(playback) {
        playback.state.map { it.positionMs > PREVIOUS_RESTART_THRESHOLD_MS }.distinctUntilChanged()
    }.collectPlayerState(playback.state.value.positionMs > PREVIOUS_RESTART_THRESHOLD_MS, active = true)
    val scope = rememberCoroutineScope()
    val sheetState = rememberBottomSheetScaffoldState()
    var showSleepTimer by remember { mutableStateOf(false) }
    val currentTrack = now.track
    val lyricsSource = currentTrack?.lyricsSourceIdentity()
    // A folder granted for .lrc files while the player stays open can give this song lyrics.
    val lyricsSources = rememberLyricsSourcesRevision()
    val readLyrics = rememberLyricsReader()
    // The last read, kept with the song and folder revision it was read for: a hidden player can
    // see several songs go by without reading anything, and a song that comes back keeps the
    // answer it already had.
    var lyricsReading by remember { mutableStateOf<LyricsReading?>(null) }
    val lyrics = lyricsReading.lyricsFor(lyricsSource)
    val lyricsReadComplete = lyricsReading.readFor(lyricsSource)
    var showLyrics by remember(lyricsSource) { mutableStateOf(false) }
    val reduceMotion = rememberReduceMotion()
    val haptics = LocalHapticFeedback.current
    // The cover's back face. Its play count is read once per turn, not observed: the history
    // changes on every listen, and the player must not rebuild for that.
    val currentTrackId = currentTrack?.id
    var flipped by remember(currentTrackId) { mutableStateOf(false) }
    var trackStats by remember(currentTrackId) { mutableStateOf<TrackStats?>(null) }
    // Counters belong to App and outlive this screen. Only new requests should open a surface;
    // returning to the player must not replay the last Information or Sleep timer action.
    val initialDetailsRequest = remember { detailsRequest }
    val initialSleepTimerRequest = remember { sleepTimerRequest }
    LaunchedEffect(detailsRequest) {
        if (detailsRequest != initialDetailsRequest) flipped = true
    }
    LaunchedEffect(sleepTimerRequest) {
        if (sleepTimerRequest != initialSleepTimerRequest) showSleepTimer = true
    }
    LaunchedEffect(flipped, currentTrackId) {
        if (flipped && currentTrackId != null) {
            // stats() snapshots all track aggregates. Suspending does not itself move that copy
            // off Main, and the first read can additionally load/aggregate the listening log.
            // A merged copy that plays on has no listens of its own: they are the kept track's.
            trackStats = withContext(Dispatchers.Default) {
                AppGraph.history.statsOrNone()[DuplicateMerges.standingFor(AppGraph.settings, currentTrackId)]
            }
        }
    }
    // The lyrics button exists only for songs that carry lyrics, so every track is probed for
    // them once it has settled: a bounded off-main read, delayed past rapid skipping so a run
    // through the queue does not read a tag for every stop on the way. Until the probe answers
    // the button is simply absent, and a song without lyrics never shows it at all.
    // A hidden player follows track changes too; it reads no tags until it is shown, and only a
    // completed read counts as done.
    LaunchedEffect(lyricsSource, lyricsSources, active) {
        val track = currentTrack ?: return@LaunchedEffect
        if (!lyricsReading.needsReading(lyricsSource, lyricsSources, active)) return@LaunchedEffect
        delay(LYRICS_PROBE_DELAY_MS)
        val read = readLyrics(track)?.takeIf { read -> read.lines.any { it.text.isNotBlank() } }
        lyricsReading = LyricsReading(source = lyricsSource, revision = lyricsSources, lyrics = read)
    }
    // While lyrics are open, the modal sheet owns Back so it can finish its exit before the parent
    // removes it. Otherwise Back collapses the full player as usual.
    PlatformBackHandler(enabled = ownsBack && !showLyrics, onBack = onClose)
    // Once it is parked below the pill, out of sight, the player forgets what a fresh player
    // would not show. Not at the start of the close: an expanded queue would visibly drop while
    // the player shrinks.
    // A wide window shows the queue beside the player instead of in a sheet under it; set by the
    // layout below, which is the only place that knows the width.
    var twoPane by remember { mutableStateOf(false) }
    LaunchedEffect(parked) {
        if (parked) {
            flipped = false
            // Without the sheet on screen its state has no anchors to settle between.
            if (!twoPane) sheetState.bottomSheetState.partialExpand()
        }
    }
    // Asked for from the player's own controls; a queue already on screen beside it needs nothing.
    val openQueue: () -> Unit = { if (!twoPane) scope.launch { sheetState.bottomSheetState.expand() } }

    // The player sheet grows this screen out of the mini-player pill and carries it while it is
    // dragged; nothing here moves for that, so a drag never recomposes the screen.
    // Kept composed below the pill, the player must not keep endless animations (its scrolling
    // names, the queue's playing bars) asking for frames while it is hidden.
    val motionHeld = rememberUpdatedState(!active)
    CompositionLocalProvider(LocalEndlessMotionHeld provides motionHeld) {
        // The floor and its cloud or cover run under the side safe areas too; the player itself stays clear of them.
        val sideBleed = rememberSideBleed()
        Surface(modifier = Modifier.fillMaxSize().underSides(sideBleed)) {
            val backdropUri = now.track?.artworkUri
                ?.takeIf { LocalAppearance.current.playerBackground == PlayerBackground.BLURRED_COVER }
            var backdropShown by remember(backdropUri) { mutableStateOf(false) }
            Box(
                modifier = Modifier
                    .fillMaxSize()
                    .background(MaterialTheme.colorScheme.surface)
                    .then(
                        // A track without a cover keeps the cloud, so the player never goes flat.
                        if (backdropUri == null || !backdropShown) {
                            Modifier.playerCloud(accent = accent, playing = active && now.isPlaying)
                        } else Modifier,
                    ),
            ) {
                if (backdropUri != null) {
                    PlayerCoverBackdrop(backdropUri, Modifier.matchParentSize(), onShownChange = { backdropShown = it })
                }
                Box(modifier = Modifier.fillMaxSize().clearOfSides(sideBleed)) {
                val navigationBarHeight = WindowInsets.navigationBars.asPaddingValues().calculateBottomPadding()
                // How far the queue sheet is open, 0 peeking to 1 open, read while drawing so a drag
                // redraws the bar's fade without recomposing.
                var sheetHostHeight by remember { mutableFloatStateOf(0f) }
                val peekPx = with(LocalDensity.current) { (QueuePeekHeight + navigationBarHeight).toPx() }
                val queueOpenFraction: () -> Float = {
                    val collapsed = sheetHostHeight - peekPx
                    val offset = runCatching { sheetState.bottomSheetState.requireOffset() }.getOrNull()
                    if (offset == null || collapsed <= 0f) 0f else ((collapsed - offset) / collapsed).coerceIn(0f, 1f)
                }
                // Whether any of the queue's rows can be seen: beside the player always, in the sheet once it
                // leaves its peek. Under the peek the current row is composed but off the screen's foot, and its
                // playing bars asked for every display frame (measured: 30-45 frames a second for nothing).
                val latestOpenFraction = rememberUpdatedState(queueOpenFraction)
                val queueRowsSeen by remember(twoPane) {
                    derivedStateOf { twoPane || latestOpenFraction.value() > QUEUE_SEEN_FRACTION }
                }
                val queueContent: @Composable (bottomInset: Dp) -> Unit = { bottomInset ->
                        QueueSheetContent(
                            bottomInset = bottomInset,
                            accent = accent,
                            queue = now.queue,
                            continuationIds = now.smartContinuationIds,
                            onExpand = openQueue,
                            currentIndex = now.queueIndex,
                            // The playing bars are an endless animation; a hidden player keeps none.
                            isPlaying = now.isPlaying && active && queueRowsSeen,
                            scrollToCurrentKey = parked,
                            showPauseButton = now.showPauseButton,
                            onTogglePlayback = { scope.launch { playback.togglePlayPause() } },
                            canReorder = true,
                            onPlayAt = { index -> PersonalSignals.pick(PickSurface.QUEUE); scope.launch { playback.playAt(index) } },
                            onTrackMenu = onQueueTrackMenu?.takeIf { surface.allows(PlayerEntry.QUEUE_ROW_MENU) },
                            onRemoveAt = { index -> scope.launch { playback.removeQueueItem(index) } },
                            onMove = { from, to ->
                                scope.launch { playback.moveQueueItem(from, to) }
                            },
                            onSaveQueue = onAddQueueToPlaylist?.takeIf { surface.allows(PlayerEntry.ADD_QUEUE_TO_PLAYLIST) },
                        )
                }
                val playerContent: @Composable ColumnScope.() -> Unit = {
                        // Matches the library's top bar geometry exactly, so the
                        // overflow lands in the same place before and after the morph. The bar is a
                        // handle too: pulling it down carries the player like the cover does.
                        Row(
                            modifier = Modifier
                                .fillMaxWidth()
                                .height(64.dp)
                                .playerExpansionDrag(
                                    onDrag = onCollapseDrag,
                                    onRelease = { velocity -> onCollapseRelease(velocity) },
                                    onAbandon = onCollapseAbandon,
                                )
                                .padding(horizontal = 4.dp),
                            verticalAlignment = Alignment.CenterVertically,
                        ) {
                            IconButton(onClick = onClose) {
                                Icon(
                                    Icons.Rounded.KeyboardArrowDown,
                                    contentDescription = stringResource(Res.string.action_close),
                                )
                            }
                            // Where the sound is going, before the first note says so.
                            val systemRoute = rememberAudioOutputRoute()
                            val outputChooser = rememberAudioOutputChooser()
                            val equalizerState = if (equalizer != null) {
                                equalizer.state.collectAsState().value
                            } else {
                                EqualizerState()
                            }
                            // The device the level belongs to names the label too, so name and level never come from
                            // two different detections (Android before 13, an iOS app back from suspension).
                            val outputRoute = reconcileOutputRoute(systemRoute, equalizerState)
                            // The route takes what the actions leave (they are measured first), so a long
                            // device name ellipsizes instead of squeezing the lock player's LatentJam button.
                            Box(modifier = Modifier.weight(1f)) {
                                if (outputRoute != null) {
                                    AudioOutputStatus(
                                        route = outputRoute,
                                        onOpen = outputChooser.takeIf { surface.allows(PlayerEntry.OUTPUT_CHOOSER) },
                                        // Not applied where the app's own audio graph is bypassed (iOS Music library items):
                                        // then the bar says so instead of showing a level the track does not get.
                                        preampMillibels = equalizerState.preampMillibels
                                            .takeIf { equalizerState.available && equalizerState.preampSupported } ?: 0,
                                        levelNotApplied = equalizerState.preampSupported && !equalizerState.available &&
                                            equalizerState.preampMillibels < 0,
                                    )
                                }
                            }
                            if (now.track != null) {
                                AnimatedVisibility(
                                    visible = lyrics != null,
                                    enter = fadeIn(tween(if (reduceMotion) Motion.REDUCED_MS else Motion.APPEAR_MS)),
                                    exit = fadeOut(tween(if (reduceMotion) Motion.REDUCED_MS else Motion.QUICK_MS)),
                                ) {
                                    IconButton(onClick = { showLyrics = true }) {
                                        Icon(
                                            imageVector = Icons.Rounded.Lyrics,
                                            contentDescription = stringResource(Res.string.info_lyrics),
                                        )
                                    }
                                }
                                // A temporary track (a file opened from another app) is no library track a heart can name.
                                if (!isTemporaryTrack(now.track)) IconButton(onClick = onToggleFavorite) {
                                    // A like bounces once under the finger; removing one stays calm,
                                    // and entering the screen with an old favourite stays still too.
                                    val trackId = checkNotNull(now.track).id
                                    val heartScale = remember(trackId) { Animatable(1f) }
                                    var wasFavorite by remember(trackId) { mutableStateOf(isFavorite) }
                                    LaunchedEffect(trackId, isFavorite, reduceMotion) {
                                        val turnedOn = isFavorite && !wasFavorite
                                        wasFavorite = isFavorite
                                        if (turnedOn && !reduceMotion) {
                                            heartScale.snapTo(0.6f)
                                            heartScale.animateTo(
                                                targetValue = 1f,
                                                animationSpec = spring(
                                                    dampingRatio = Spring.DampingRatioMediumBouncy,
                                                    stiffness = Spring.StiffnessMedium,
                                                ),
                                            )
                                        } else {
                                            // An unlike, a canceled bounce, or Reduce Motion changing
                                            // mid-flight always restores the stable resting scale.
                                            heartScale.snapTo(1f)
                                        }
                                    }
                                    Icon(
                                        modifier = Modifier.graphicsLayer {
                                            scaleX = heartScale.value
                                            scaleY = heartScale.value
                                        },
                                        imageVector = if (isFavorite) {
                                            Icons.Rounded.Favorite
                                        } else {
                                            Icons.Rounded.FavoriteBorder
                                        },
                                        contentDescription = stringResource(
                                            if (isFavorite) {
                                                Res.string.action_remove_favorite
                                            } else {
                                                Res.string.action_add_favorite
                                            },
                                        ),
                                        tint = if (isFavorite) {
                                            MaterialTheme.colorScheme.primary
                                        } else {
                                            LocalContentColor.current
                                        },
                                    )
                                }
                            }
                            // One tap to the full list of actions; the sleep timer lives there too.
                            if (onTrackMenu != null && surface.allows(PlayerEntry.TRACK_MENU)) {
                                OverflowButton(
                                    onClick = {
                                        haptics.play(PlayerHaptic.TAP)
                                        now.track?.let(onTrackMenu)
                                    },
                                )
                            }
                            onBrand?.let { brand -> BrandButton(onClick = brand) }
                        }

                        AdaptivePlayerContent(
                            modifier = Modifier.weight(1f),
                            artwork = {
                                PlayerArtworkCard(
                                    track = now.track,
                                    queueIndex = now.queueIndex,
                                    skipChangesTrack = { forward ->
                                        val live = playback.state.value
                                        if (forward) live.queue.size > 1 || live.shuffleMode == ShuffleMode.SMART
                                        else live.positionMs <= PREVIOUS_RESTART_THRESHOLD_MS && live.queue.size > 1
                                    },
                                    flipped = flipped,
                                    onFlip = if (surface.allows(PlayerEntry.COVER_DETAILS)) {
                                        { turned -> flipped = turned }
                                    } else null,
                                    onHold = if (onTrackMenu != null && surface.allows(PlayerEntry.TRACK_MENU)) {
                                        { now.track?.let(onTrackMenu) }
                                    } else null,
                                    onSkip = { forward ->
                                        scope.launch { if (forward) playback.next() else playback.previous() }
                                    },
                                    canSkipForward = now.queueIndex in 0 until now.queue.lastIndex ||
                                        now.repeatMode == RepeatMode.ALL ||
                                        now.shuffleMode == ShuffleMode.SMART,
                                    canSkipBackward = now.track != null &&
                                        (previousRestarts || now.queueIndex > 0 || now.repeatMode == RepeatMode.ALL),
                                    neighbourTrack = { forward ->
                                        // Use the same snapshot as the main cover; the live controller
                                        // can already be one entry ahead while Compose catches up.
                                        queueNeighbour(now, forward)
                                    },
                                    onCollapseDrag = onCollapseDrag,
                                    onCollapseRelease = onCollapseRelease,
                                    onCollapseAbandon = onCollapseAbandon,
                                    details = {
                                        now.track?.let { track ->
                                            TrackDetailsFace(
                                                track = track,
                                                stats = trackStats,
                                                // A temporary track's file is the app's own copy, and the map has no dot for it.
                                                onEditTags = onEditTags?.takeUnless { isTemporaryTrack(track) }?.let { edit -> { edit(track) } },
                                                onShowOnMap = onShowOnMap?.takeIf { !isTemporaryTrack(track) && leadsToLibrary(track) }?.let { show -> { show(track) } },
                                                onClose = { flipped = false },
                                                onOpenEqualizer = onOpenEqualizer,
                                            )
                                        }
                                    },
                                    modifier = artworkModifier,
                                )
                            },
                            controls = { compact ->
                                // Cover, colour and words now change as one event when the queue advances.
                                // The small fade-through keeps a skip legible without sending the whole
                                // player sideways like another page navigation.
                                AnimatedContent(
                                    targetState = TrackMetadataPresentation(
                                        track = now.track,
                                        sourceLabel = queueSourceLabel,
                                    ),
                                    contentKey = { it.track?.id },
                                    transitionSpec = { motionFadeThrough(reduceMotion) },
                                    modifier = Modifier.fillMaxWidth(),
                                    label = "track-metadata",
                                ) { shown ->
                                    val shownTrack = shown.track
                                    Column(
                                        modifier = Modifier.inactiveForMotion(
                                            shownTrack?.id != now.track?.id,
                                        ),
                                        horizontalAlignment = Alignment.CenterHorizontally,
                                    ) {
                                        MarqueeText(
                                            text = shownTrack?.title
                                                ?: stringResource(Res.string.now_playing_nothing),
                                            style = MaterialTheme.typography.headlineSmall,
                                            textAlign = TextAlign.Center,
                                            modifier = Modifier.fillMaxWidth(),
                                            enabled = shownTrack?.id == now.track?.id,
                                        )
                                    }
                                }
                                // The artist and the album, as a row of their own for the same reason as the
                                // source below: the shortest windows go without it, never without a button.
                                AnimatedContent(
                                    targetState = TrackMetadataPresentation(
                                        track = now.track,
                                        sourceLabel = queueSourceLabel,
                                    ),
                                    contentKey = { it.track?.id },
                                    transitionSpec = { motionFadeThrough(reduceMotion) },
                                    modifier = Modifier.layoutId(PlayerControlsPart.ARTIST),
                                    label = "track-artist",
                                ) { shown ->
                                    val shownTrack = shown.track
                                    Column(
                                        modifier = Modifier.inactiveForMotion(
                                            shownTrack?.id != now.track?.id,
                                        ),
                                        horizontalAlignment = Alignment.CenterHorizontally,
                                    ) {
                                        // Artist and album are places, so they are links: each opens
                                        // its own collection. The dash between them stays plain.
                                        Row(
                                            verticalAlignment = Alignment.CenterVertically,
                                            modifier = Modifier.padding(horizontal = 8.dp),
                                        ) {
                                            // A temporary track's artist and album are no collections of the library.
                                            val linksAllowed = surface.allows(PlayerEntry.ARTIST_ALBUM_LINKS) &&
                                                !isTemporaryTrack(shownTrack) && shownTrack?.let(leadsToLibrary) == true
                                            val artist = shownTrack?.artist
                                            val album = shownTrack?.album?.takeIf { it.isNotBlank() }
                                            MetadataLink(
                                                text = artist,
                                                onClick = if (shownTrack != null && artist != null && linksAllowed) {
                                                    onGoToArtist?.let { go -> { go(shownTrack) } }
                                                } else null,
                                                modifier = Modifier.weight(1f, fill = false),
                                            )
                                            if (artist != null && album != null) {
                                                Text(
                                                    text = " — ",
                                                    style = MaterialTheme.typography.bodyMedium,
                                                    color = MaterialTheme.colorScheme.onSurfaceVariant,
                                                )
                                            }
                                            if (album != null) {
                                                MetadataLink(
                                                    text = album,
                                                    onClick = onGoToAlbum?.takeIf { linksAllowed }?.let { go -> { go(shownTrack) } },
                                                    modifier = Modifier.weight(1f, fill = false),
                                                )
                                            }
                                        }
                                    }
                                }
                                // Where the queue came from, as a row of its own: a window too short for
                                // everything leaves it out before any button ([FittedPlayerControls]). It
                                // changes with the title above it, in the same fade.
                                AnimatedContent(
                                    targetState = TrackMetadataPresentation(
                                        track = now.track,
                                        sourceLabel = queueSourceLabel,
                                    ),
                                    contentKey = { it.track?.id },
                                    transitionSpec = { motionFadeThrough(reduceMotion) },
                                    modifier = Modifier.layoutId(PlayerControlsPart.SOURCE),
                                    label = "track-source",
                                ) { shown ->
                                    val shownTrack = shown.track
                                    if (shown.sourceLabel != null && shownTrack != null) {
                                        // A quiet chip: the source reads as "where this track came
                                        // from", and a tap goes there. A source that cannot be found
                                        // again raises the queue it produced instead.
                                        Row(
                                            verticalAlignment = Alignment.CenterVertically,
                                            horizontalArrangement = Arrangement.spacedBy(6.dp),
                                            modifier = Modifier
                                                .padding(top = 2.dp)
                                                .inactiveForMotion(shownTrack?.id != now.track?.id)
                                                .clip(RoundedCornerShape(14.dp.corner()))
                                                .then(
                                                    if (surface.allows(PlayerEntry.SOURCE_LINK)) {
                                                        Modifier.clickable(role = Role.Button) {
                                                            haptics.play(PlayerHaptic.TAP)
                                                            if (onOpenSource?.invoke() != true) {
                                                                openQueue()
                                                            }
                                                        }
                                                    } else Modifier,
                                                )
                                                .padding(horizontal = 10.dp, vertical = 5.dp),
                                        ) {
                                            Icon(
                                                imageVector = Icons.AutoMirrored.Rounded.QueueMusic,
                                                contentDescription = null,
                                                tint = MaterialTheme.colorScheme.onSurfaceVariant,
                                                modifier = Modifier.size(14.dp),
                                            )
                                            Text(
                                                text = stringResource(
                                                    Res.string.now_playing_source,
                                                    bidiWrap(shown.sourceLabel),
                                                ),
                                                style = MaterialTheme.typography.labelSmall,
                                                color = MaterialTheme.colorScheme.onSurfaceVariant,
                                                maxLines = 1,
                                                overflow = TextOverflow.Ellipsis,
                                            )
                                        }
                                    }
                                }

                                Spacer(
                                    modifier = Modifier
                                        .layoutId(PlayerControlsPart.GAPS)
                                        .height(if (compact) 8.dp else 12.dp),
                                )

                                PlayerSeekBar(playback = playback, durationMs = now.durationMs, lyrics = lyrics, active = active)

                                // The transport follows the time labels directly: the labels sit at the
                                // edges and the play button in the middle, so nothing touches. What matters
                                // is the line-to-button distance, kept equal to the button-to-next-up one.
                                // Previous, play and next keep time's direction in every language
                                // (TimeDirection). Repeat and the mode button are not about time: they
                                // keep following the reading direction, start and end swapped by hand.
                                val readingDirection = LocalLayoutDirection.current
                                val repeatButton: @Composable () -> Unit = {
                                    CompositionLocalProvider(LocalLayoutDirection provides readingDirection) {
                                        RepeatButton(mode = now.repeatMode) {
                                            scope.launch { playback.cycleRepeatMode() }
                                        }
                                    }
                                }
                                val modeButton: @Composable () -> Unit = {
                                    CompositionLocalProvider(LocalLayoutDirection provides readingDirection) {
                                        ModeButton(
                                            mode = now.shuffleMode,
                                            onCycle = { scope.launch { playback.cycleShuffleMode() } },
                                            onSelect = { chosen -> scope.launch { playback.setShuffleMode(chosen) } },
                                            smartQueueLength = smartQueueLength,
                                            onSmartQueueLength = onSmartQueueLength,
                                            menuEnabled = surface.allows(PlayerEntry.MODE_MENU),
                                        )
                                    }
                                }
                                TimeDirection {
                                    Row(
                                        modifier = Modifier.fillMaxWidth(),
                                        verticalAlignment = Alignment.CenterVertically,
                                        horizontalArrangement = Arrangement.SpaceBetween,
                                    ) {
                                        if (readingDirection == LayoutDirection.Ltr) repeatButton() else modeButton()
                                        SkipButton(forward = false, playback = playback, durationMs = now.durationMs, active = active)
                                        val playPauseDescription = stringResource(
                                            if (now.showPauseButton) {
                                                Res.string.action_pause
                                            } else {
                                                Res.string.action_play
                                            },
                                        )
                                        // The button says what it is doing with its shape: a circle waits,
                                        // a rounded square plays. Colour stays the same, so the state never
                                        // depends on it.
                                        val playInteraction = remember { MutableInteractionSource() }
                                        // A window with little height (a phone on its side) gets a smaller button,
                                        // in the same shapes: the circle is half its size, the square a third.
                                        val playSize = if (compact) PLAY_SIZE_COMPACT else PLAY_SIZE
                                        val playCorner by animateDpAsState(
                                            targetValue = if (now.showPauseButton) playSize / 3 else playSize / 2,
                                            animationSpec = tween(
                                                if (reduceMotion) Motion.REDUCED_MS else Motion.EMPHASIZED_MS,
                                            ),
                                            label = "play-shape",
                                        )
                                        FilledIconButton(
                                            onClick = {
                                                haptics.play(PlayerHaptic.TAP)
                                                scope.launch { playback.togglePlayPause() }
                                            },
                                            shape = RoundedCornerShape(playCorner),
                                            colors = playButtonColors(),
                                            interactionSource = playInteraction,
                                            modifier = Modifier
                                                .size(playSize)
                                                .scaleOnPress(playInteraction, Motion.BUTTON_PRESS_SCALE)
                                                .semantics { contentDescription = playPauseDescription },
                                        ) {
                                            AnimatedContent(
                                                targetState = now.showPauseButton,
                                                transitionSpec = { motionIconTransform(reduceMotion) },
                                                label = "play-pause",
                                            ) { playing ->
                                            Icon(
                                                imageVector = if (playing) {
                                                    Icons.Rounded.Pause
                                                } else {
                                                    Icons.Rounded.PlayArrow
                                                },
                                                contentDescription = null,
                                                modifier = Modifier
                                                    .size(playSize / 2)
                                                    .inactiveForMotion(playing != now.showPauseButton),
                                            )
                                            }
                                        }
                                        SkipButton(forward = true, playback = playback, durationMs = now.durationMs, active = active)
                                        if (readingDirection == LayoutDirection.Ltr) modeButton() else repeatButton()
                                    }
                                }

                                // The space and the row below are the first a short window goes without.
                                Spacer(
                                    modifier = Modifier
                                        .layoutId(PlayerControlsPart.NEXT_UP)
                                        .height(if (compact) 12.dp else 34.dp),
                                )

                                // What comes next, without opening the queue; a tap opens it anyway. Beside
                                // the queue it would only repeat the row under the playing one.
                                Box(modifier = Modifier.layoutId(PlayerControlsPart.NEXT_UP)) {
                                    if (!twoPane) NextUpRow(
                                        next = nextUpTrack(now),
                                        onOpenQueue = {
                                            haptics.play(PlayerHaptic.TAP)
                                            openQueue()
                                        },
                                    )
                                }

                                Spacer(modifier = Modifier.layoutId(PlayerControlsPart.GAPS).height(6.dp))
                            },
                        )
                }
                BoxWithConstraints(modifier = Modifier.fillMaxSize()) {
                val wide = playerIsTwoPane(maxWidth, maxHeight)
                SideEffect { twoPane = wide }
                if (wide) {
                    // An unfolded foldable or a tablet has the room to show the queue for good: the
                    // player on the start side, the queue as a card on the end side, no sheet.
                    Row(
                        modifier = Modifier
                            .fillMaxSize()
                            .windowInsetsPadding(
                                WindowInsets.safeDrawing.only(WindowInsetsSides.Top + WindowInsetsSides.Horizontal),
                            )
                            .navigationBarsPadding(),
                    ) {
                        Column(
                            modifier = Modifier.weight(1f).fillMaxHeight(),
                            horizontalAlignment = Alignment.CenterHorizontally,
                            content = playerContent,
                        )
                        Surface(
                            shape = RoundedCornerShape(24.dp.corner()),
                            color = MaterialTheme.colorScheme.surfaceContainerHigh,
                            modifier = Modifier
                                .weight(QUEUE_PANE_WEIGHT)
                                .fillMaxHeight()
                                .padding(top = 8.dp, end = 12.dp, bottom = 12.dp),
                        ) {
                            Column(modifier = Modifier.padding(top = 8.dp)) { queueContent(0.dp) }
                        }
                    }
                } else {
                // BottomSheetScaffold applies no insets of its own, and the app draws edge to edge, so
                // the sheet hangs from the raw bottom of the window. Its peek is therefore the title
                // plus the navigation bar's height: the "Queue · n" label sits above the buttons, and
                // the opened sheet's rows run on under them, the last one padded clear of the bar.
                // clipToBounds() keeps a dragged sheet from drawing past the scaffold.
                BottomSheetScaffold(
                    // Bound the sheet itself, not just the player behind it: its expanded anchor must
                    // stay below the status bar/camera throughout a drag. The outer background still
                    // draws to the edge, and the inset is consumed once for both player and queue.
                    modifier = Modifier
                        .windowInsetsPadding(
                            WindowInsets.safeDrawing.only(WindowInsetsSides.Top + WindowInsetsSides.Horizontal),
                        )
                        .clipToBounds()
                        .onSizeChanged { sheetHostHeight = it.height.toFloat() },
                    scaffoldState = sheetState,
                    // The sheet reaches the screen's foot and its peek includes the navigation bar,
                    // so the open queue runs on under the buttons; the title still peeks above them.
                    sheetPeekHeight = QueuePeekHeight + navigationBarHeight,
                    sheetShape = RoundedCornerShape(topStart = 24.dp.corner(), topEnd = 24.dp.corner()),
                    sheetContainerColor = MaterialTheme.colorScheme.surfaceContainerHigh,
                    sheetShadowElevation = 0.dp,
                    containerColor = Color.Transparent,
                    // The stock handle pads itself to 48 dp; the peek is a strip, not a toolbar.
                    sheetDragHandle = { CompactDragHandle() },
                    sheetContent = { queueContent(navigationBarHeight) },
                ) { sheetPadding ->
                    Column(
                        modifier = Modifier
                            .fillMaxSize()
                            .padding(bottom = sheetPadding.calculateBottomPadding()),
                        horizontalAlignment = Alignment.CenterHorizontally,
                        content = playerContent,
                    )
                }
                // Over the navigation bar, a fade of the sheet's own colour. Peeking, it is solid, so
                // no sliver of the first row shows under the title. Open, the rows pass under the bar
                // and fade out behind it, the way a list does under a transparent bar: behind three
                // buttons the rows show through murkily and the buttons keep the sheet's colour under them; behind the
                // gesture pill, which needs no protection, the rows simply pass under it.
                //
                // As wide as the sheet itself, which stops at its maximum width on a wide window (an
                // unfolded foldable, a landscape phone): a full-width strip there stuck out on both sides.
                val sheetColour = MaterialTheme.colorScheme.surfaceContainerHigh
                val tallBar = navigationBarHeight >= THREE_BUTTON_BAR_MIN
                Box(
                    modifier = Modifier
                        .align(Alignment.BottomCenter)
                        .widthIn(max = BottomSheetDefaults.SheetMaxWidth)
                        .fillMaxWidth()
                        .height(navigationBarHeight)
                        .drawBehind {
                            val open = queueOpenFraction()
                            val top = 1f - open * (if (tallBar) 0.6f else 1f)
                            val bottom = if (tallBar) 1f else 1f - open
                            drawRect(
                                Brush.verticalGradient(
                                    0f to sheetColour.copy(alpha = top),
                                    1f to sheetColour.copy(alpha = bottom),
                                ),
                            )
                        },
                )
                }
                }
                }
            }
        }
    }

    if (showSleepTimer && surface.allows(PlayerEntry.SLEEP_TIMER)) {
        SleepTimerDialog(
            state = sleepTimerState,
            onStart = { minutes ->
                showSleepTimer = false
                onStartSleepTimer(minutes)
            },
            onEndOfTrack = {
                showSleepTimer = false
                onSleepAtEndOfTrack()
            },
            onTurnOff = {
                showSleepTimer = false
                onCancelSleepTimer()
            },
            onDismiss = { showSleepTimer = false },
        )
    }

    if (showLyrics) {
        val shownTrack = currentTrack
        if (shownTrack != null) {
            PlayerLyricsSheet(
                track = shownTrack,
                lyrics = lyrics,
                loading = !lyricsReadComplete,
                playback = playback,
                active = active,
                onDismiss = { showLyrics = false },
            )
        }
    }
}

/**
 * Room for the player and its queue side by side, each at about a phone's width: an unfolded
 * foldable or a tablet. A phone on its side is wide enough but too short; its player already lays
 * the cover beside the controls, and halving its width as well would only make the player scroll.
 */
internal fun playerIsTwoPane(width: Dp, height: Dp): Boolean =
    width >= TWO_PANE_MIN_WIDTH && height >= TWO_PANE_MIN_HEIGHT

private val TWO_PANE_MIN_WIDTH = 700.dp
private val TWO_PANE_MIN_HEIGHT = 520.dp

/** The space above and below the controls beside the cover. */
private val CONTROLS_VERTICAL_PADDING = 4.dp

/** The queue card's share of a two-pane player's width, against the player's 1. */
private const val QUEUE_PANE_WEIGHT = 0.85f

/** Keep the anchored toolbar and queue reachable when a phone rotates or text grows. */
@Composable
private fun AdaptivePlayerContent(
    artwork: @Composable () -> Unit,
    controls: @Composable (compact: Boolean) -> Unit,
    modifier: Modifier = Modifier,
) {
    val fontScale = LocalDensity.current.fontScale.coerceAtLeast(1f)
    BoxWithConstraints(modifier = modifier.testTag("latentjam_full_player")) {
        val horizontalPadding = if (maxWidth < 360.dp) 16.dp else 24.dp
        val contentWidth = maxWidth - horizontalPadding * 2
        val contentHeight = maxHeight
        val compact = contentHeight < 400.dp * fontScale.coerceAtMost(1.5f)
        if (compact && contentWidth >= 552.dp) {
            Row(
                modifier = Modifier.fillMaxSize().padding(horizontal = horizontalPadding),
                horizontalArrangement = Arrangement.spacedBy(24.dp),
                verticalAlignment = Alignment.CenterVertically,
            ) {
                // A square cover can never be taller than the remaining player viewport.
                Box(
                    modifier = Modifier.width(minOf(contentHeight, contentWidth * 0.36f))
                        .fillMaxHeight().padding(vertical = 4.dp),
                    contentAlignment = Alignment.Center,
                ) { artwork() }
                // A phone on its side has room for the cover or for every row of the controls, not both: the rows
                // that fit are shown and the rest left out, so no button ends under the queue. The scroll is
                // for a window where not even the title, the seek bar and the buttons fit.
                FittedPlayerControls(
                    available = contentHeight - CONTROLS_VERTICAL_PADDING * 2,
                    modifier = Modifier.weight(1f).fillMaxHeight()
                        .verticalScroll(rememberScrollState()).padding(vertical = CONTROLS_VERTICAL_PADDING),
                ) { controls(true) }
            }
        } else if (compact) {
            // A split window or large text may leave too little width for two usable columns.
            // Scroll the body instead of shrinking touch targets or overlapping fixed children.
            // The same fit as beside the cover, with the cover itself the first to go: a window this short
            // showed the cover and nothing to play it with.
            FittedPlayerControls(
                available = contentHeight,
                modifier = Modifier.fillMaxSize().padding(horizontal = horizontalPadding)
                    .verticalScroll(rememberScrollState()),
            ) {
                Box(
                    modifier = Modifier.layoutId(PlayerControlsPart.COVER)
                        .size(minOf(contentWidth, 180.dp)).padding(vertical = 4.dp),
                    contentAlignment = Alignment.Center,
                ) { artwork() }
                Spacer(Modifier.layoutId(PlayerControlsPart.COVER).height(10.dp))
                controls(true)
            }
        } else {
            Column(
                modifier = Modifier.fillMaxSize().padding(horizontal = horizontalPadding),
                horizontalAlignment = Alignment.CenterHorizontally,
            ) {
                Box(
                    modifier = Modifier.weight(1f).fillMaxWidth().padding(vertical = 4.dp),
                    contentAlignment = Alignment.Center,
                ) { artwork() }
                Spacer(Modifier.height(10.dp))
                controls(false)
            }
        }
    }
}

/** A focused lyrics surface reached directly from the full player. */
@OptIn(ExperimentalMaterial3Api::class)
@Composable
private fun PlayerLyricsSheet(
    track: TrackDescriptor,
    lyrics: Lyrics?,
    loading: Boolean,
    playback: PlaybackController,
    active: Boolean,
    onDismiss: () -> Unit,
) {
    val sheetState = rememberModalBottomSheetState()
    val scope = rememberCoroutineScope()
    val reduceMotion = rememberReduceMotion()
    var dismissalInFlight by remember { mutableStateOf(false) }
    val contentState = when {
        loading -> PlayerLyricsContentState.LOADING
        lyrics == null -> PlayerLyricsContentState.MISSING
        else -> PlayerLyricsContentState.AVAILABLE
    }

    fun dismiss() {
        if (dismissalInFlight) return
        dismissalInFlight = true
        if (reduceMotion) {
            // Reduced motion deliberately removes the surface in one state change.
            onDismiss()
        } else {
            scope.hideSheetThen(sheetState::hide) { onDismiss() }
        }
    }

    AppModalSheet(
        onDismissRequest = ::dismiss,
        sheetState = sheetState,
        sheetGesturesEnabled = !dismissalInFlight,
    ) {
        if (contentState == PlayerLyricsContentState.AVAILABLE && lyrics != null && lyrics.synced) {
            SyncedLyricsBody(
                track = track,
                lyrics = lyrics,
                playback = playback,
                active = active,
                reduceMotion = reduceMotion,
                dismissEnabled = !dismissalInFlight,
                onDismiss = ::dismiss,
            )
        } else {
            Column(
                modifier = Modifier
                    .fillMaxWidth()
                    .navigationBarsPadding()
                    .verticalScroll(rememberScrollState())
                    .padding(start = 24.dp, end = 12.dp, bottom = 32.dp),
            ) {
                LyricsSheetHeader(
                    track = track,
                    dismissEnabled = !dismissalInFlight,
                    onDismiss = ::dismiss,
                )
                AnimatedContent(
                    targetState = contentState,
                    transitionSpec = { motionFadeThrough(reduceMotion) },
                    modifier = Modifier.fillMaxWidth(),
                    label = "player-lyrics-content",
                ) { shownState ->
                    Box(
                        modifier = Modifier
                            .fillMaxWidth()
                            .inactiveForMotion(shownState != contentState),
                    ) {
                        when (shownState) {
                            PlayerLyricsContentState.LOADING -> Box(
                                modifier = Modifier.fillMaxWidth().padding(vertical = 48.dp),
                                contentAlignment = Alignment.Center,
                            ) {
                                AppSpinner()
                            }
                            PlayerLyricsContentState.MISSING -> Text(
                                text = stringResource(Res.string.lyrics_not_found),
                                style = MaterialTheme.typography.bodyLarge,
                                color = MaterialTheme.colorScheme.onSurfaceVariant,
                                modifier = Modifier.padding(end = 12.dp, bottom = 24.dp),
                            )
                            PlayerLyricsContentState.AVAILABLE -> SelectionContainer {
                                Text(
                                    // The outgoing AVAILABLE subtree can live for one final frame
                                    // if its parent is disposed during a source change; keep that
                                    // frame drawable without asserting against the newer state.
                                    text = lyrics?.text.orEmpty(),
                                    style = MaterialTheme.typography.bodyLarge.metadata(),
                                    color = MaterialTheme.colorScheme.onSurface,
                                    modifier = Modifier.padding(end = 12.dp),
                                )
                            }
                        }
                    }
                }
            }
        }
    }
}

@Composable
private fun LyricsSheetHeader(
    track: TrackDescriptor,
    dismissEnabled: Boolean,
    onDismiss: () -> Unit,
) {
    Row(
        modifier = Modifier.fillMaxWidth(),
        verticalAlignment = Alignment.CenterVertically,
    ) {
        Text(
            text = stringResource(Res.string.info_lyrics),
            style = MaterialTheme.typography.headlineSmall,
            modifier = Modifier.weight(1f),
        )
        IconButton(onClick = onDismiss, enabled = dismissEnabled) {
            Icon(
                imageVector = Icons.Rounded.Close,
                contentDescription = stringResource(Res.string.action_close),
            )
        }
    }
    Row(
        modifier = Modifier
            .fillMaxWidth()
            .padding(top = 8.dp, end = 12.dp, bottom = 20.dp),
        verticalAlignment = Alignment.CenterVertically,
        horizontalArrangement = Arrangement.spacedBy(16.dp),
    ) {
        Artwork(uri = track.artworkUri, size = 56.dp)
        Column(modifier = Modifier.weight(1f)) {
            Text(
                text = track.title ?: stringResource(Res.string.track_untitled),
                style = MaterialTheme.typography.titleMedium.metadata(),
                maxLines = 2,
                overflow = TextOverflow.Ellipsis,
            )
            Text(
                text = track.artist ?: stringResource(Res.string.track_unknown_artist),
                style = MaterialTheme.typography.bodyMedium.metadata(),
                color = MaterialTheme.colorScheme.onSurfaceVariant,
                maxLines = 1,
                overflow = TextOverflow.Ellipsis,
            )
        }
    }
}

/**
 * Timed lyrics follow the song: the line being sung is emphasised, the list keeps it about a
 * third of the way down the sheet, and a tap on any timed line seeks there. The player's
 * position ticker is coarse (half a second), so the shown position is interpolated between
 * ticks; a finger on the list, or a scroll by a screen reader or a keyboard, pauses the
 * auto-scroll for a few seconds so reading ahead is not fought.
 */
@Composable
private fun SyncedLyricsBody(
    track: TrackDescriptor,
    lyrics: Lyrics,
    playback: PlaybackController,
    active: Boolean,
    reduceMotion: Boolean,
    dismissEnabled: Boolean,
    onDismiss: () -> Unit,
) {
    val scope = rememberCoroutineScope()
    val lifecycle = LocalLifecycleOwner.current.lifecycle
    val positionMs by remember(playback) {
        playback.state.map { it.positionMs }.distinctUntilChanged()
    }.collectPlayerState(playback.state.value.positionMs, active)
    val isPlaying by remember(playback) {
        playback.state.map { it.isPlaying }.distinctUntilChanged()
    }.collectPlayerState(playback.state.value.isPlaying, active)
    var shownPositionMs by remember { mutableLongStateOf(positionMs) }
    LaunchedEffect(positionMs, isPlaying, lifecycle, active) {
        shownPositionMs = positionMs
        if (!isPlaying || !active) return@LaunchedEffect
        lifecycle.repeatOnLifecycle(Lifecycle.State.STARTED) {
            // A suspended sheet must anchor to the current playhead on return, not interpolate
            // all of the time spent in the background from its last visible frame.
            val anchor = playback.state.value.positionMs
            val since = TimeSource.Monotonic.markNow()
            shownPositionMs = anchor
            while (true) {
                delay(LYRICS_TICK_MS)
                shownPositionMs = anchor + since.elapsedNow().inWholeMilliseconds
            }
        }
    }
    val lines = lyrics.lines
    val timeline = remember(lines) { LyricsTimeline(lines) }
    // The lit rows, and the first of them: what the view follows.
    val lit by remember(timeline) {
        derivedStateOf { timeline.litAt(shownPositionMs) }
    }
    // A state of its own, read inside the follower's snapshotFlow: a plain value there would be the one of the
    // composition that started the follower, and the view would stop following.
    val activeIndex by remember(timeline) {
        derivedStateOf { if (lit.isEmpty()) -1 else lit.first }
    }

    val listState = rememberLazyListState()
    var touching by remember { mutableStateOf(false) }
    var lastTouch by remember { mutableStateOf<TimeMark?>(null) }
    // A screen reader and a keyboard move the list without a touch; that is reading ahead all the same.
    val readingScrolls = remember { LyricsReadingScrolls { lastTouch = TimeSource.Monotonic.markNow() } }
    LaunchedEffect(listState, reduceMotion, timeline) {
        followLyrics(
            requests = snapshotFlow {
                LyricsFollowRequest(
                    activeIndex = activeIndex,
                    interacting = touching,
                    interactionEndedAt = lastTouch,
                    viewportHeight = listState.layoutInfo.viewportSize.height,
                    reduceMotion = reduceMotion,
                )
            },
        ) { request ->
            val offset = -(request.viewportHeight * LYRICS_ACTIVE_LINE_FRACTION).toInt()
            val target = LYRICS_HEADER_ITEMS + request.activeIndex
            if (request.reduceMotion) {
                listState.scrollToItem(target, offset)
            } else {
                listState.animateScrollToItem(target, offset)
            }
        }
    }

    LazyColumn(
        state = listState,
        modifier = Modifier
            .fillMaxWidth()
            .fillMaxHeight(LYRICS_SHEET_HEIGHT_FRACTION)
            .navigationBarsPadding()
            .fadingListTop { listState.canScrollBackward }
            .nestedScroll(readingScrolls)
            .pointerInput(Unit) {
                // Observe from the first finger contact, without consuming taps or scrolling.
                // Drag interactions arrive after touch slop and miss a held, stationary finger.
                // A tap is neither: it seeks to a line and wants the list to follow at once,
                // so only a drag or a finger held past the long-press timeout arms the hold.
                awaitEachGesture {
                    val down = awaitFirstDown(requireUnconsumed = false, pass = PointerEventPass.Initial)
                    val pressedAt = TimeSource.Monotonic.markNow()
                    var moved = false
                    touching = true
                    try {
                        do {
                            val event = awaitPointerEvent(PointerEventPass.Initial)
                            if (!moved) {
                                moved = event.changes.any { change ->
                                    (change.position - down.position).getDistance() >
                                        viewConfiguration.touchSlop
                                }
                            }
                        } while (event.changes.any { it.pressed })
                    } finally {
                        touching = false
                        val held = pressedAt.elapsedNow().inWholeMilliseconds >=
                            viewConfiguration.longPressTimeoutMillis
                        if (moved || held) lastTouch = TimeSource.Monotonic.markNow()
                    }
                }
            },
        contentPadding = PaddingValues(start = 24.dp, end = 12.dp, bottom = 160.dp),
    ) {
        item(key = "lyrics-header", contentType = "lyrics-header") {
            LyricsSheetHeader(track = track, dismissEnabled = dismissEnabled, onDismiss = onDismiss)
        }
        itemsIndexed(items = lines, key = { index, _ -> index }, contentType = { _, _ -> "lyric-line" }) { index, line ->
            val active = index in lit
            val color by animateColorAsState(
                targetValue = if (active) {
                    MaterialTheme.colorScheme.onSurface
                } else {
                    MaterialTheme.colorScheme.onSurfaceVariant.copy(alpha = 0.6f)
                },
                label = "lyric-line-colour",
            )
            val seekTo = line.timeMs
            // The animated ink is read by BasicText's draw node. A color-only animation must
            // not recompose/remeasure a lyric row each frame; font weight still changes once when
            // the active line changes. BasicText retains text/selection/click semantics.
            BasicText(
                // A timed but wordless line is an instrumental gap; show that it is one.
                text = line.text.ifBlank { if (seekTo != null) "♪" else "" },
                style = MaterialTheme.typography.titleLarge.metadata().copy(
                    fontWeight = if (active) FontWeight.SemiBold else FontWeight.Normal,
                ),
                color = { color },
                modifier = Modifier
                    .fillMaxWidth()
                    .then(
                        if (seekTo != null) {
                            Modifier.clickable { scope.launch { playback.seekTo(seekTo) } }
                        } else {
                            Modifier
                        },
                    )
                    .padding(end = 12.dp, top = 8.dp, bottom = 8.dp),
            )
        }
    }
}

private const val LYRICS_TICK_MS = 120L

/** How far the queue sheet has left its peek before its rows count as seen. */
private const val QUEUE_SEEN_FRACTION = 0.01f

private const val LYRICS_HEADER_ITEMS = 1
private const val LYRICS_ACTIVE_LINE_FRACTION = 0.35f
private const val LYRICS_SHEET_HEIGHT_FRACTION = 0.85f


/**
 * The next track as one quiet line under the transport: its cover, "Next: title — artist", and a
 * chevron. Absent at a hard end of the queue. Changes fade through like the metadata above.
 */
@Composable
private fun NextUpRow(next: TrackDescriptor?, onOpenQueue: () -> Unit) {
    val reduceMotion = rememberReduceMotion()
    AnimatedContent(
        targetState = next,
        contentKey = { it?.id },
        transitionSpec = { motionFadeThrough(reduceMotion) },
        modifier = Modifier.fillMaxWidth(),
        label = "next-up",
    ) { shown ->
        if (shown == null) {
            Spacer(modifier = Modifier.height(NEXT_UP_HEIGHT))
        } else {
            val title = shown.title ?: stringResource(Res.string.track_untitled)
            val artist = shown.artist ?: stringResource(Res.string.track_unknown_artist)
            Row(
                modifier = Modifier
                    .fillMaxWidth()
                    .heightIn(min = NEXT_UP_HEIGHT)
                    .clip(RoundedCornerShape(12.dp.corner()))
                    .clickable(role = Role.Button, onClick = onOpenQueue)
                    .inactiveForMotion(shown.id != next?.id)
                    .padding(horizontal = 4.dp),
                verticalAlignment = Alignment.CenterVertically,
                horizontalArrangement = Arrangement.spacedBy(12.dp),
            ) {
                Artwork(uri = shown.artworkUri, size = 28.dp, cornerRadius = 6.dp)
                Text(
                    text = stringResource(Res.string.now_playing_next, joinBidiWrapped(listOf(title, artist), " — ")),
                    style = MaterialTheme.typography.bodySmall,
                    color = MaterialTheme.colorScheme.onSurfaceVariant,
                    maxLines = 1,
                    overflow = TextOverflow.Ellipsis,
                    modifier = Modifier.weight(1f),
                )
                Icon(
                    imageVector = Icons.AutoMirrored.Rounded.KeyboardArrowRight,
                    contentDescription = null,
                    tint = MaterialTheme.colorScheme.onSurfaceVariant,
                    modifier = Modifier.size(18.dp),
                )
            }
        }
    }
}

/**
 * A 4 dp pill with just enough room to find it, instead of the stock handle's 48 dp of padding. The button that
 * Material makes of it, the only one that lowers the queue, takes its name from here.
 */
@Composable
private fun CompactDragHandle() {
    Box(
        modifier = Modifier
            .named(stringResource(Res.string.queue_title))
            .fillMaxWidth()
            .height(QueueHandleHeight)
            .padding(top = 8.dp, bottom = 6.dp),
        contentAlignment = Alignment.Center,
    ) {
        Box(
            modifier = Modifier
                .size(width = 32.dp, height = 4.dp)
                .clip(RoundedCornerShape(2.dp))
                .background(MaterialTheme.colorScheme.onSurfaceVariant.copy(alpha = 0.4f)),
        )
    }
}

/** Artist or album under the title: a link when there is somewhere to go, plain text otherwise. */
@Composable
private fun MetadataLink(text: String?, onClick: (() -> Unit)?, modifier: Modifier = Modifier) {
    if (text == null) return
    MarqueeText(
        text = text,
        style = MaterialTheme.typography.bodyMedium,
        color = MaterialTheme.colorScheme.onSurfaceVariant,
        textDecoration = if (onClick != null) TextDecoration.Underline else null,
        modifier = if (onClick != null) {
            modifier
                .clip(RoundedCornerShape(6.dp.corner()))
                .clickable(role = Role.Button, onClick = onClick)
                .padding(horizontal = 4.dp, vertical = 2.dp)
        } else {
            modifier.padding(horizontal = 4.dp, vertical = 2.dp)
        },
    )
}

/** The track a swipe in that direction reaches, honouring queue repeat; null at a hard end. */
internal fun queueNeighbour(now: NowPlaying, forward: Boolean): TrackDescriptor? {
    val size = now.queue.size
    if (now.queueIndex !in now.queue.indices) return null
    if (!forward && now.positionMs > PREVIOUS_RESTART_THRESHOLD_MS) return now.track
    // At a SMART tail the next recommendation may not exist yet. Do not promise a wrap that
    // the chooser can replace before the gesture or the natural transition lands.
    if (forward && now.shuffleMode == ShuffleMode.SMART && now.queueIndex == now.queue.lastIndex) {
        return null
    }
    val step = if (forward) 1 else -1
    val raw = now.queueIndex + step
    val index = if (now.repeatMode == RepeatMode.ALL) ((raw % size) + size) % size else raw
    return now.queue.getOrNull(index)
}

/** Natural completion repeats the current track in repeat-one; a manual skip still advances. */
internal fun nextUpTrack(now: NowPlaying): TrackDescriptor? =
    if (now.repeatMode == RepeatMode.ONE) now.track else queueNeighbour(now, forward = true)

@Composable
private fun SleepTimerDialog(
    state: SleepTimerState,
    onStart: (Int) -> Unit,
    onEndOfTrack: () -> Unit,
    onTurnOff: () -> Unit,
    onDismiss: () -> Unit,
) {
    AppAlertDialog(
        onDismissRequest = onDismiss,
        title = { Text(stringResource(Res.string.sleep_timer)) },
        text = {
            // The dialog gives its text what is left and no scroll: on a phone held sideways the last rows,
            // "Turn off" among them, were cut off.
            Column(Modifier.verticalScroll(rememberScrollState())) {
                SLEEP_TIMER_MINUTES.forEach { minutes ->
                    SleepTimerChoice(
                        label = pluralStringResource(
                            Res.plurals.sleep_timer_minutes,
                            minutes,
                            minutes,
                        ),
                        onClick = { onStart(minutes) },
                    )
                }
                SleepTimerChoice(
                    label = stringResource(Res.string.sleep_timer_end_of_track),
                    onClick = onEndOfTrack,
                )
                if (state !is SleepTimerState.Off) {
                    SleepTimerChoice(
                        label = stringResource(Res.string.sleep_timer_off),
                        onClick = onTurnOff,
                    )
                }
            }
        },
        confirmButton = {},
        dismissButton = {
            TextButton(onClick = onDismiss) {
                Text(stringResource(Res.string.action_cancel))
            }
        },
    )
}

@Composable
private fun SleepTimerChoice(label: String, onClick: () -> Unit) {
    Row(
        modifier = Modifier
            .fillMaxWidth()
            .clickable(role = Role.Button, onClick = onClick)
            .padding(horizontal = 4.dp, vertical = 14.dp),
        verticalAlignment = Alignment.CenterVertically,
    ) {
        Text(text = label, style = MaterialTheme.typography.bodyLarge)
    }
}

/** Repeat is a three-state control, so the icon itself changes, not just its tint. */
@Composable
private fun RepeatButton(mode: RepeatMode, onClick: () -> Unit) {
    val active = mode != RepeatMode.OFF
    val reduceMotion = rememberReduceMotion()
    val tint by animateColorAsState(
        targetValue = if (active) {
            MaterialTheme.colorScheme.primary
        } else {
            MaterialTheme.colorScheme.onSurfaceVariant
        },
        animationSpec = tween(
            if (reduceMotion) Motion.REDUCED_MS else Motion.APPEAR_MS,
        ),
        label = "repeat-tint",
    )
    val description = stringResource(
        when (mode) {
            RepeatMode.OFF -> Res.string.cd_repeat_off
            RepeatMode.ALL -> Res.string.cd_repeat_all
            RepeatMode.ONE -> Res.string.cd_repeat_one
        },
    )
    IconButton(
        onClick = onClick,
        modifier = Modifier
            .size(48.dp)
            .semantics { contentDescription = description },
        colors = IconButtonDefaults.iconButtonColors(
            contentColor = tint,
        ),
    ) {
        AnimatedContent(
            targetState = mode,
            transitionSpec = { motionIconTransform(reduceMotion) },
            label = "repeat-mode",
        ) { shownMode ->
        Icon(
            imageVector = if (shownMode == RepeatMode.ONE) Icons.Rounded.RepeatOne else Icons.Rounded.Repeat,
            contentDescription = null,
            modifier = Modifier.inactiveForMotion(shownMode != mode),
        )
        }
    }
}


/**
 * One queue entry.
 *
 * Three states have to be legible at a glance, because a queue is read while walking: what is
 * playing, what is behind you, and what is still to come. The current track keeps full contrast and
 * carries the equaliser beside its title. Played artwork is quieter, while metadata retains readable
 * contrast so going back to an earlier track remains as easy as choosing what comes next.
 */
@Composable
private fun QueueRow(
    /** Read by the current row alone, so the accent's cross-fade recomposes no other row. */
    accent: () -> TrackAccent,
    track: TrackDescriptor,
    isCurrent: Boolean,
    isPlayed: Boolean,
    isPlaying: Boolean,
    onClick: () -> Unit,
    /** Null leaves the row without its overflow (the lock screen). */
    onMenu: (() -> Unit)?,
    modifier: Modifier = Modifier,
    canMoveUp: Boolean = false,
    canMoveDown: Boolean = false,
    onMoveUp: () -> Unit = {},
    onMoveDown: () -> Unit = {},
    /**
     * Takes the row out of the queue: offered as an action of the row, because the swipe that does it is a
     * gesture a screen reader, a switch or a keyboard cannot make, and there was no other way.
     */
    onRemove: (() -> Unit)? = null,
    /** SMART could not recommend here and kept playing instead. Said plainly, not implied. */
    isContinuation: Boolean = false,
) {
    val reduceMotion = rememberReduceMotion()
    val accentInk = if (isCurrent) browseAccentInk(accent()) else Color.Unspecified
    val artworkAlpha by animateFloatAsState(
        targetValue = if (isPlayed) 0.6f else 1f,
        animationSpec = tween(
            if (reduceMotion) Motion.REDUCED_MS else Motion.APPEAR_MS,
        ),
        label = "queue-artwork-alpha",
    )
    val title = track.title ?: stringResource(Res.string.track_untitled)
    val moveUpLabel = stringResource(Res.string.settings_page_move_up, title)
    val moveDownLabel = stringResource(Res.string.settings_page_move_down, title)
    val removeLabel = stringResource(Res.string.info_cover_remove)
    Row(
        modifier = modifier
            .fillMaxWidth()
            .clickable(onClick = onClick)
            // Which row plays is otherwise told by bars and a colour.
            .stated(if (isCurrent) stringResource(Res.string.cd_now_playing) else null)
            .semantics {
                customActions = buildList {
                    if (canMoveUp) add(CustomAccessibilityAction(moveUpLabel) { onMoveUp(); true })
                    if (canMoveDown) add(CustomAccessibilityAction(moveDownLabel) { onMoveDown(); true })
                    if (onRemove != null) add(CustomAccessibilityAction(removeLabel) { onRemove(); true })
                }
            }
            .padding(start = 20.dp, end = 4.dp, top = 7.dp, bottom = 7.dp),
        verticalAlignment = Alignment.CenterVertically,
        horizontalArrangement = Arrangement.spacedBy(14.dp),
    ) {
        Box(modifier = Modifier.graphicsLayer { alpha = artworkAlpha }) {
            Artwork(uri = track.artworkUri, size = 44.dp, cornerRadius = 12.dp)
        }
        Column(modifier = Modifier.weight(1f)) {
            Text(
                text = track.title ?: stringResource(Res.string.track_untitled),
                style = MaterialTheme.typography.bodyMedium.metadata(),
                fontWeight = FontWeight.Normal,
                color = if (isCurrent) accentInk else MaterialTheme.colorScheme.onSurface,
                maxLines = 1,
                overflow = TextOverflow.Ellipsis,
            )
            Text(
                text = track.artist ?: stringResource(Res.string.track_unknown_artist),
                style = MaterialTheme.typography.bodySmall.metadata(),
                color = MaterialTheme.colorScheme.onSurfaceVariant,
                maxLines = 1,
                overflow = TextOverflow.Ellipsis,
            )
            if (isContinuation) {
                // Its own line rather than a suffix on the artist: the credit must not be
                // truncated to make room for a caveat about how the row got here.
                Text(
                    text = stringResource(Res.string.queue_row_continuation),
                    style = MaterialTheme.typography.labelSmall,
                    color = MaterialTheme.colorScheme.onSurfaceVariant,
                )
            }
        }
        if (isCurrent) PlayingBars(isPlaying = isPlaying, tint = accentInk)
        track.durationMs?.let { duration ->
            Text(
                text = formatDuration(duration),
                style = MaterialTheme.typography.labelSmall,
                color = MaterialTheme.colorScheme.onSurfaceVariant,
            )
        }
        if (onMenu != null) {
            IconButton(onClick = onMenu, modifier = Modifier.size(48.dp)) {
                Icon(
                    imageVector = Icons.Rounded.MoreVert,
                    // Named for its track, as in every other list: twenty rows each said "Track options".
                    contentDescription = stringResource(Res.string.cd_track_options_for, title),
                    tint = MaterialTheme.colorScheme.onSurfaceVariant,
                )
            }
        }
    }
}

/**
 * Three bars that rise and fall while audio is playing, and rest at a flat, even height when it is
 * paused — so a glance distinguishes "this is the current track" from "this is playing right now"
 * without a second icon.
 */
@Composable
private fun PlayingBars(isPlaying: Boolean, tint: Color) {
    val reduceMotion = rememberReduceMotion()
    Row(
        horizontalArrangement = Arrangement.spacedBy(3.dp),
        verticalAlignment = Alignment.Bottom,
        modifier = Modifier.height(18.dp),
    ) {
        if (!isPlaying || reduceMotion) {
            repeat(3) {
                Box(
                    modifier = Modifier
                        .width(3.dp)
                        .fillMaxHeight(0.45f)
                        .clip(RoundedCornerShape(2.dp))
                        .background(tint),
                )
            }
        } else {
            val transition = rememberInfiniteTransition(label = "playing-bars")
            // Staggered periods, so the bars never move as one block. The animated value is read
            // by the graphics layer rather than composition/layout, reducing this to a cheap draw
            // update instead of three remeasurements per frame.
            listOf(620, 430, 780).forEachIndexed { index, period ->
                val fraction by transition.animateFloat(
                    initialValue = 0.35f,
                    targetValue = 1f,
                    animationSpec = infiniteRepeatable(
                        animation = tween(period, easing = FastOutSlowInEasing),
                        repeatMode = AnimationRepeatMode.Reverse,
                        initialStartOffset = StartOffset(index * 130),
                    ),
                    label = "bar$index",
                )
                Box(
                    modifier = Modifier
                        .width(3.dp)
                        .fillMaxHeight()
                        .graphicsLayer {
                            transformOrigin = TransformOrigin(0.5f, 1f)
                            scaleY = fraction
                        }
                        .clip(RoundedCornerShape(2.dp))
                        .background(tint),
                )
            }
        }
    }
}

/**
 * The queue, always present at the bottom edge. The peek shows its handle and
 * label; dragging up reveals the list.
 */
@Composable
private fun QueueSheetContent(
    accent: () -> TrackAccent,
    queue: List<TrackDescriptor>,
    /** Rows SMART appended to keep playing while it could not recommend; labelled, never hidden. */
    continuationIds: Set<TrackId>,
    currentIndex: Int,
    isPlaying: Boolean,
    showPauseButton: Boolean,
    onTogglePlayback: () -> Unit,
    /** Both platforms reorder the visible traversal while keeping the current item loaded. */
    canReorder: Boolean,
    onPlayAt: (Int) -> Unit,
    onTrackMenu: ((TrackDescriptor) -> Unit)?,
    onRemoveAt: (Int) -> Unit,
    onMove: (from: Int, to: Int) -> Unit,
    onSaveQueue: (() -> Unit)?,
    onExpand: () -> Unit = {},
    /** Each change brings the list back to the current track, as a freshly opened player shows it. */
    scrollToCurrentKey: Any? = null,
    /** Room left after the last row, so a list that runs under the navigation bar ends above it. */
    bottomInset: Dp = 0.dp,
) {
    val listState = rememberLazyListState(
        initialFirstVisibleItemIndex = currentIndex.coerceAtLeast(0),
    )
    val latestCurrentIndex by rememberUpdatedState(currentIndex)
    LaunchedEffect(scrollToCurrentKey) {
        if (latestCurrentIndex >= 0) listState.scrollToItem(latestCurrentIndex)
    }
    val haptics = LocalHapticFeedback.current
    val reduceMotion = rememberReduceMotion()
    val queueIdentity = remember(queue) { queueIdentitySnapshot(queue) }
    val hasDuplicateIds = queueIdentity.hasDuplicateTrackIds
    var previouslyHadDuplicateIds by remember { mutableStateOf(hasDuplicateIds) }
    val ambiguousItemIdentity = hasDuplicateIds || previouslyHadDuplicateIds
    SideEffect { previouslyHadDuplicateIds = hasDuplicateIds }
    // Reordering floats the pressed row and commits ONE move on drop. Mutating the list mid-drag
    // would still replace the model under the finger and kill the gesture.
    Column(modifier = Modifier.fillMaxWidth()) {
        val expandLabel = stringResource(Res.string.queue_title)
        Box(
            modifier = Modifier
                .fillMaxWidth()
                .height(QueueTitleRowHeight)
                .clickable(role = Role.Button, onClickLabel = expandLabel, onClick = onExpand),
        ) {
            IconButton(
                onClick = onTogglePlayback,
                enabled = queue.isNotEmpty(),
                modifier = Modifier.align(Alignment.CenterStart).padding(start = 8.dp).size(48.dp),
            ) {
                Icon(
                    imageVector = if (showPauseButton) Icons.Rounded.Pause else Icons.Rounded.PlayArrow,
                    contentDescription = stringResource(
                        if (showPauseButton) Res.string.action_pause else Res.string.action_play,
                    ),
                    tint = MaterialTheme.colorScheme.onSurface,
                )
            }
            AnimatedContent(
                targetState = queue.size,
                transitionSpec = { motionFadeThrough(reduceMotion) },
                modifier = Modifier.align(Alignment.Center).padding(horizontal = 56.dp),
                label = "queue-count",
            ) { count ->
                Text(
                    text = if (count == 0) {
                        stringResource(Res.string.queue_title)
                    } else {
                        stringResource(Res.string.queue_title_count, count)
                    },
                    style = MaterialTheme.typography.titleSmall,
                    color = MaterialTheme.colorScheme.onSurface,
                    textAlign = TextAlign.Center,
                    maxLines = 1,
                    overflow = TextOverflow.Ellipsis,
                )
            }
            AnimatedContent(
                targetState = queue.isNotEmpty() && onSaveQueue != null,
                transitionSpec = { motionIconTransform(reduceMotion) },
                modifier = Modifier.align(Alignment.CenterEnd).padding(end = 8.dp),
                label = "save-queue",
            ) { canSave ->
                Box(modifier = Modifier.size(QueueTitleRowHeight), contentAlignment = Alignment.Center) {
                    if (canSave) {
                        // A queue worth keeping — often SMART's work — becomes a playlist in two taps.
                        IconButton(onClick = { onSaveQueue?.invoke() }, modifier = Modifier.size(QueueTitleRowHeight)) {
                            Icon(
                                imageVector = Icons.Rounded.LibraryAdd,
                                contentDescription =
                                    stringResource(Res.string.action_add_to_playlist),
                                tint = MaterialTheme.colorScheme.onSurfaceVariant,
                                modifier = Modifier.size(22.dp),
                            )
                        }
                    }
                }
            }
        }
        ReorderableLazyList(
            identity = queueIdentity,
            itemCount = queue.size,
            canReorder = canReorder,
            listState = listState,
            onMove = onMove,
            draggedItem = { index, modifier ->
                val track = queue[index]
                QueueRow(
                    accent = accent, track = track, isCurrent = index == currentIndex,
                    isPlayed = index < currentIndex, isPlaying = isPlaying,
                    isContinuation = track.id in continuationIds,
                    onClick = {}, onMenu = onTrackMenu?.let { {} },
                    modifier = modifier.background(MaterialTheme.colorScheme.surfaceContainerHigh)
                        .padding(horizontal = 8.dp),
                )
            },
        ) { draggingIndex ->
        FadingLazyColumn(state = listState, contentPadding = PaddingValues(bottom = bottomInset)) {
            // Stable IDs preserve row identity across ordinary reorders. Duplicate IDs cannot do
            // that safely, so those queues use positional keys and disable item animations.
            itemsIndexed(
                queue,
                key = { index, track -> queueLazyItemKey(queueIdentity, index, track) },
            ) { index, track ->
                // Duplicate occurrences cannot be distinguished by TrackId alone. Reset gesture
                // state on any structural queue change so a survivor never inherits a removed
                // duplicate's dismissed anchor. queueIdentity is reference-equal and therefore
                // avoids hashing/comparing the entire queue once for every visible row. Stable IDs
                // need no reset: their state already belongs to the track, and resetting rebuilt
                // every visible row each time SMART appended to the queue (a hitch on every change).
                androidx.compose.runtime.key(if (ambiguousItemIdentity) queueIdentity else Unit) {
                val currentRowIndex by rememberUpdatedState(index)
                var removalRequested by remember { mutableStateOf(false) }
                // Plain remember, not rememberSwipeToDismissBoxState: that one is saveable, and the
                // lazy list keeps a removed key's saved state, so a track swiped away and queued
                // again in the same session came back swiped away (only the red background).
                val swipeDensity = LocalDensity.current
                val swipeThreshold = SwipeToDismissBoxDefaults.positionalThreshold
                val dismissState = remember {
                    SwipeToDismissBoxState(
                        initialValue = SwipeToDismissBoxValue.Settled,
                        density = swipeDensity,
                        confirmValueChange = { value ->
                            // Anchored dragging can ask to confirm the same target more than once.
                            // Removing twice would consume the row that shifted into this index.
                            if (value != SwipeToDismissBoxValue.Settled && !removalRequested) {
                                removalRequested = true
                                onRemoveAt(currentRowIndex)
                            }
                            true
                        },
                        positionalThreshold = swipeThreshold,
                    )
                }
                Box(
                    modifier = Modifier
                        .animateItem(
                            fadeInSpec = if (ambiguousItemIdentity) null else tween(
                                if (reduceMotion) Motion.REDUCED_MS else Motion.APPEAR_MS,
                            ),
                            placementSpec = if (reduceMotion || ambiguousItemIdentity) {
                                null
                            } else {
                                tween(Motion.APPEAR_MS)
                            },
                            fadeOutSpec = if (ambiguousItemIdentity) null else tween(
                                if (reduceMotion) Motion.REDUCED_MS else Motion.REPLACE_MS,
                            ),
                        )
                        .graphicsLayer { alpha = if (draggingIndex == index) 0f else 1f },
                ) {
                    SwipeToDismissBox(
                        state = dismissState,
                        backgroundContent = {
                            Box(
                                modifier = Modifier
                                    .fillMaxSize()
                                    .background(MaterialTheme.colorScheme.errorContainer),
                                contentAlignment = when (dismissState.dismissDirection) {
                                    SwipeToDismissBoxValue.StartToEnd -> Alignment.CenterStart
                                    else -> Alignment.CenterEnd
                                },
                            ) {
                                Icon(
                                    imageVector = Icons.Rounded.Close,
                                    contentDescription = null,
                                    tint = MaterialTheme.colorScheme.onErrorContainer,
                                    modifier = Modifier.padding(horizontal = 24.dp),
                                )
                            }
                        },
                    ) {
                        QueueRow(
                            accent = accent,
                            track = track,
                            isCurrent = index == currentIndex,
                            // Everything above the playhead has been heard this session.
                            isPlayed = index < currentIndex,
                            isContinuation = track.id in continuationIds,
                            isPlaying = isPlaying,
                            onClick = { onPlayAt(index) },
                            onMenu = onTrackMenu?.let { menu -> { menu(track) } },
                            onRemove = {
                                if (!removalRequested) {
                                    removalRequested = true
                                    onRemoveAt(currentRowIndex)
                                }
                            },
                            canMoveUp = canReorder && index > 0,
                            canMoveDown = canReorder && index < queue.lastIndex,
                            onMoveUp = {
                                onMove(index, index - 1)
                                haptics.play(PlayerHaptic.SUCCESS)
                            },
                            onMoveDown = {
                                onMove(index, index + 1)
                                haptics.play(PlayerHaptic.SUCCESS)
                            },
                            // Opaque, or the removal background bleeds through while swiping.
                            modifier = Modifier
                                .background(MaterialTheme.colorScheme.surfaceContainerHigh)
                                .padding(horizontal = 8.dp)
                                .clip(RoundedCornerShape(16.dp.corner()))
                                .then(
                                    if (index == currentIndex) {
                                        // Tinted while drawing: the accent's cross-fade repaints
                                        // this row without recomposing it.
                                        val floor = MaterialTheme.colorScheme.surfaceContainerHigh
                                        Modifier.drawBehind {
                                            drawRect(accent().vivid.copy(alpha = 0.12f).compositeOver(floor))
                                        }
                                    } else {
                                        Modifier.background(MaterialTheme.colorScheme.surfaceContainerHigh)
                                    },
                                ),
                        )
                    }
                }
                }
            }
        }
        }
    }
}
