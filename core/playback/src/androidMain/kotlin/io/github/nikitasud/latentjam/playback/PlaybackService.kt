/*
 * Copyright (c) 2026 LatentJam Project
 * SPDX-License-Identifier: Apache-2.0
 */
package io.github.nikitasud.latentjam.playback

import android.app.ActivityManager
import android.app.Notification
import android.app.NotificationChannel
import android.app.NotificationManager
import android.app.PendingIntent
import android.content.ComponentName
import android.content.Intent
import android.content.pm.ServiceInfo
import android.content.res.Configuration
import android.os.Build
import android.os.Handler
import android.os.Looper
import android.net.Uri
import android.os.SystemClock
import android.service.quicksettings.TileService
import android.view.KeyEvent
import androidx.annotation.RequiresApi
import androidx.media3.common.AudioAttributes
import androidx.media3.common.C
import androidx.media3.common.MediaItem
import androidx.media3.common.MediaLibraryInfo
import androidx.media3.common.MediaMetadata
import androidx.media3.common.PlaybackException
import androidx.media3.common.Player
import androidx.media3.common.util.UnstableApi
import androidx.media3.datasource.DataSourceBitmapLoader
import androidx.media3.datasource.DefaultDataSource
import androidx.media3.exoplayer.ExoPlayer
import androidx.media3.exoplayer.source.ProgressiveMediaSource
import androidx.media3.exoplayer.source.ShuffleOrder.DefaultShuffleOrder
import androidx.media3.session.CommandButton
import androidx.media3.session.LibraryResult
import androidx.media3.session.MediaLibraryService
import androidx.media3.session.MediaNotification
import androidx.media3.session.MediaSession
import androidx.media3.session.SessionCommand
import androidx.media3.session.SessionCommands
import androidx.media3.session.SessionResult
import com.google.common.collect.ImmutableList
import com.google.common.util.concurrent.Futures
import com.google.common.util.concurrent.ListenableFuture
import com.google.common.util.concurrent.MoreExecutors
import com.google.common.util.concurrent.SettableFuture
import io.github.nikitasud.latentjam.smart.TrackDescriptor
import io.github.nikitasud.latentjam.smart.TrackId
import kotlinx.coroutines.CancellationException
import kotlinx.coroutines.CoroutineScope
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.SupervisorJob
import kotlinx.coroutines.cancel
import kotlinx.coroutines.flow.collectLatest
import kotlinx.coroutines.flow.combine
import kotlinx.coroutines.launch
import kotlinx.coroutines.withContext

/**
 * Background playback host: one ExoPlayer inside a Media3 [MediaSessionService].
 *
 * Media3 supplies the media notification, lock-screen/system controls, audio
 * focus, and becoming-noisy handling — this class only assembles the pieces.
 * The UI never touches this service directly; [AndroidPlaybackController]
 * connects through a `MediaController`, which keeps playback alive across
 * activity death (the "works like a real player" contract).
 *
 * Declared in the :androidApp manifest with
 * `androidx.media3.session.MediaSessionService` intent-filter and
 * `mediaPlayback` foreground-service type.
 */
@UnstableApi
public class PlaybackService : MediaLibraryService() {

    private var mediaSession: MediaLibrarySession? = null
    private var playbackPlayer: ExoPlayer? = null
    private var crossfade: CrossfadeCoordinator? = null
    private var transportFades: SessionTransportFades? = null
    private var pendingResumptionMode: ShuffleMode? = null

    /**
     * A play press put the service in the foreground itself and Media3 has not taken over yet; see
     * [enterForegroundForPlay]. Until Media3 asks for the foreground on its own, its notification
     * updates would see an empty queue and drop the foreground before the player asks for focus.
     */
    private var promotionPending = false

    /** Saved-queue reads still running for a play press: they end in a queue or in a refusal. */
    private val resumptionsInFlight = mutableSetOf<ListenableFuture<*>>()
    private val mainHandler = Handler(Looper.getMainLooper())

    /** The newest start delivered to [onStartCommand]; 0 before any. */
    private var lastStartId = 0
    private val promotionWatch = object : Runnable {
        override fun run() {
            when (promotionWatch(promotionPending, resumptionsInFlight.isNotEmpty())) {
                PromotionWatch.Done -> Unit
                PromotionWatch.Wait -> mainHandler.postDelayed(this, PROMOTION_RECHECK_MS)
                PromotionWatch.Exit -> if ((playbackPlayer?.mediaItemCount ?: 0) > 0) {
                    // A queue arrived but never played (an error, a pause at once): Media3 draws
                    // its own card for it and decides the foreground from there.
                    promotionPending = false
                    PlaybackSessionState.clearStartPending()
                    requestTileRedraw()
                    triggerNotificationUpdate()
                } else {
                    recordExternalMediaEvent("service", "foreground released: nothing started")
                    exitPromotion()
                }
            }
        }
    }

    /** Gives back a foreground this process inherited with nothing to play; see [emptyServiceCheck]. */
    private val emptyServiceWatch = object : Runnable {
        override fun run() {
            val check = emptyServiceCheck(
                hasQueue = (playbackPlayer?.mediaItemCount ?: 0) > 0,
                promotionPending = promotionPending,
                resumptionInFlight = resumptionsInFlight.isNotEmpty(),
            )
            when (check) {
                EmptyServiceCheck.Keep -> Unit
                EmptyServiceCheck.Wait -> mainHandler.postDelayed(this, PROMOTION_RECHECK_MS)
                EmptyServiceCheck.Release -> {
                    val manager = getSystemService(NotificationManager::class.java)
                    // The card a killed process left on Media3's id: an empty player has none.
                    val leftCard = runCatching {
                        manager?.activeNotifications?.any { it.id == MEDIA_NOTIFICATION_ID }
                    }.getOrNull() == true
                    if (leftCard) {
                        recordExternalMediaEvent("service", "foreground released: empty after restart")
                    }
                    stopForeground(STOP_FOREGROUND_REMOVE)
                    manager?.cancel(MEDIA_NOTIFICATION_ID)
                    stopStarted()
                }
            }
        }
    }
    private val serviceScope = CoroutineScope(SupervisorJob() + Dispatchers.Main.immediate)

    private val sessionCallback = object : MediaLibrarySession.Callback {
        override fun onConnect(
            session: MediaSession,
            controller: MediaSession.ControllerInfo,
        ): MediaSession.ConnectionResult {
            if (controller.packageName != packageName) {
                recordExternalMediaEvent(
                    source = controller.packageName,
                    what = "connect trusted=${controller.isTrusted}",
                )
            }
            // The service has to be exported so Android System UI, Bluetooth controls and the
            // app's own MediaController can reach the session. Media3 1.10's default callback,
            // however, builds an accepted result with DEFAULT_PLAYER_COMMANDS before it knows
            // who is connecting — so who gets what is decided here.
            //
            // Untrusted callers used to be REJECTED outright, and that rejection ate the
            // headphones' pause: on this OEM the Google app dispatches Bluetooth taps, Media3
            // holds PLAY_PAUSE ~300ms for double-click detection and then executes it AS that
            // caller — which must therefore be connected. The black box caught the exact
            // pattern live (XM6, 2026-08-15): key=85 arrives, +301ms the dispatcher's connect
            // is refused, the deferred toggle dies, playback never flips. NEXT worked because
            // only PLAY_PAUSE is deferred.
            //
            // So: untrusted callers now connect with a TRANSPORT-AND-VOLUME surface — exactly
            // the reach any installed app already has through the system's media-key dispatch
            // and AudioManager — and none of what the rejection was protecting: no queue
            // mutation, no setting media items, no stop, no custom commands. Device volume is
            // in because an OEM's output panel drives the slider through the session; without
            // these commands its slider moves and the sound does not.
            if (!controller.isTrusted) {
                return MediaSession.ConnectionResult.AcceptedResultBuilder(session)
                    .setAvailableSessionCommands(SessionCommands.EMPTY)
                    .setAvailablePlayerCommands(
                        Player.Commands.Builder()
                            .addAll(
                                Player.COMMAND_PLAY_PAUSE,
                                Player.COMMAND_SEEK_TO_NEXT,
                                Player.COMMAND_SEEK_TO_PREVIOUS,
                                Player.COMMAND_SEEK_TO_NEXT_MEDIA_ITEM,
                                Player.COMMAND_SEEK_TO_PREVIOUS_MEDIA_ITEM,
                                Player.COMMAND_SEEK_BACK,
                                Player.COMMAND_SEEK_FORWARD,
                                Player.COMMAND_SEEK_IN_CURRENT_MEDIA_ITEM,
                                Player.COMMAND_GET_DEVICE_VOLUME,
                                Player.COMMAND_SET_DEVICE_VOLUME_WITH_FLAGS,
                                Player.COMMAND_ADJUST_DEVICE_VOLUME_WITH_FLAGS,
                            )
                            .build(),
                    )
                    .build()
            }
            val result = super.onConnect(session, controller)
            if (!result.isAccepted) return result
            return MediaSession.ConnectionResult.AcceptedResultBuilder(session)
                .setAvailableSessionCommands(
                    result.availableSessionCommands.buildUpon()
                        .add(CycleShuffleModeCommand)
                        .add(ToggleFavoriteCommand)
                        .build(),
                )
                .setAvailablePlayerCommands(result.availablePlayerCommands)
                .build()
        }

        private val pressesAfterPlay = PressesAfterPlay(android.view.ViewConfiguration.getDoubleTapTimeout().toLong())

        private val doublePress = DoublePress(android.view.ViewConfiguration.getDoubleTapTimeout().toLong())

        override fun onMediaButtonEvent(
            session: MediaSession,
            controllerInfo: MediaSession.ControllerInfo,
            intent: Intent,
        ): Boolean {
            @Suppress("DEPRECATION")
            val keyEvent =
                intent.getParcelableExtra<android.view.KeyEvent>(Intent.EXTRA_KEY_EVENT)
            recordExternalMediaEvent(
                source = controllerInfo.packageName,
                what = "key=${keyEvent?.keyCode} action=${keyEvent?.action}",
            )
            val player = session.player
            val nowMs = android.os.SystemClock.elapsedRealtime()
            if (keyEvent != null && pressesAfterPlay.swallow(keyEvent.keyCode, keyEvent.action, keyEvent.repeatCount, nowMs)) {
                return true
            }
            if (keyEvent != null && toggleKeyMeansPlay(
                    keyEvent.keyCode, keyEvent.action, keyEvent.repeatCount,
                    player.playWhenReady, player.playbackState, AndroidTransportFade.pausePending.value,
                    queueEmpty = player.mediaItemCount == 0,
                )
            ) {
                // What the Play button does: the ended queue's last track starts again, a stopped player prepares.
                androidx.media3.common.util.Util.handlePlayButtonAction(player)
                pressesAfterPlay.played(nowMs)
                return true
            }
            val fades = transportFades
            // Media3 looks for double presses only in what comes from outside, as these keys do.
            val doubled = keyEvent != null && controllerInfo.controllerVersion == MediaSession.ControllerInfo.LEGACY_CONTROLLER_VERSION &&
                doublePress.isSecond(keyEvent.keyCode, keyEvent.action, keyEvent.repeatCount, nowMs)
            if (keyEvent != null && fades != null && nextKeyWaitsForSmart(
                    if (doubled) android.view.KeyEvent.KEYCODE_MEDIA_NEXT else keyEvent.keyCode, keyEvent.action, keyEvent.repeatCount, AndroidShuffleModeRegistry.mode.value,
                    player.currentMediaItem?.mediaId, player.hasNextMediaItem(), player.playbackState,
                )
            ) {
                fades.next(deferrable = true, appOp = true) { playbackPlayer?.seekToNextMediaItem() }
                // Media3 holds the first of two presses and would make a pause of it: it has to see the second.
                if (!doubled) return true
            }
            return super.onMediaButtonEvent(session, controllerInfo, intent)
        }

        override fun onPlayerCommandRequest(
            session: MediaSession,
            controller: MediaSession.ControllerInfo,
            playerCommand: Int,
        ): Int {
            if (controller.packageName != packageName) {
                recordExternalMediaEvent(
                    source = controller.packageName,
                    what = "playerCommand=$playerCommand",
                )
            }
            return super.onPlayerCommandRequest(session, controller, playerCommand)
        }

        override fun onCustomCommand(
            session: MediaSession,
            controller: MediaSession.ControllerInfo,
            customCommand: SessionCommand,
            args: android.os.Bundle,
        ): ListenableFuture<SessionResult> {
            if (controller.isTrusted) {
                when (customCommand) {
                    ToggleFavoriteCommand -> {
                        // Capture the item now: a transition while storage suspends must never
                        // apply this tap to the next song. Empty/unready sessions cannot heart.
                        val state = NotificationFavoritesRegistry.state.value
                        // A temporary track (a file opened from another app) is no library track a heart can name.
                        val id = playbackPlayer?.currentMediaItem?.mediaId?.takeIf { it.isNotBlank() && !isTemporaryTrackId(it) }
                        val toggle = NotificationFavoritesRegistry.toggleFavorite
                        if (!state.enabled || !state.ready || id == null || toggle == null) {
                            return Futures.immediateFuture(
                                SessionResult(SessionResult.RESULT_ERROR_INVALID_STATE),
                            )
                        }
                        return favoriteCommandFuture(TrackId(id), toggle)
                    }
                    CycleShuffleModeCommand -> {
                        AndroidShuffleModeRegistry.cycle()
                        return Futures.immediateFuture(SessionResult(SessionResult.RESULT_SUCCESS))
                    }
                }
            }
            return super.onCustomCommand(session, controller, customCommand, args)
        }

        override fun onGetLibraryRoot(
            session: MediaLibrarySession,
            browser: MediaSession.ControllerInfo,
            params: LibraryParams?,
        ): ListenableFuture<LibraryResult<MediaItem>> = Futures.immediateFuture(
            LibraryResult.ofItem(folderItem(BROWSE_ROOT_ID, "LatentJam"), params),
        )

        override fun onGetChildren(
            session: MediaLibrarySession,
            browser: MediaSession.ControllerInfo,
            parentId: String,
            page: Int,
            pageSize: Int,
            params: LibraryParams?,
        ): ListenableFuture<LibraryResult<ImmutableList<MediaItem>>> = browseFuture {
            val catalog = MediaBrowseRegistry.catalog?.invoke()
                ?: return@browseFuture LibraryResult.ofError(
                    LibraryResult.RESULT_ERROR_INVALID_STATE,
                    params,
                )
            val children = childrenOf(catalog, parentId)
                ?: return@browseFuture LibraryResult.ofError(
                    LibraryResult.RESULT_ERROR_BAD_VALUE,
                    params,
                )
            val resultPage = browsePage(children, page, pageSize)
                ?: return@browseFuture LibraryResult.ofError(
                    LibraryResult.RESULT_ERROR_BAD_VALUE,
                    params,
                )
            if (parentId == BROWSE_TRACKS_ID || catalog.collections.any { it.id == parentId }) {
                lastListedRows[browser.packageName] = ListedRows.Parent(parentId)
            }
            LibraryResult.ofItemList(ImmutableList.copyOf(resultPage), params)
        }

        override fun onGetItem(
            session: MediaLibrarySession,
            browser: MediaSession.ControllerInfo,
            mediaId: String,
        ): ListenableFuture<LibraryResult<MediaItem>> = browseFuture {
            val catalog = MediaBrowseRegistry.catalog?.invoke()
                ?: return@browseFuture LibraryResult.ofError(
                    LibraryResult.RESULT_ERROR_INVALID_STATE,
                )
            resolveBrowseItem(catalog, mediaId)?.let { LibraryResult.ofItem(it, null) }
                ?: LibraryResult.ofError(LibraryResult.RESULT_ERROR_BAD_VALUE)
        }

        override fun onSearch(
            session: MediaLibrarySession,
            browser: MediaSession.ControllerInfo,
            query: String,
            params: LibraryParams?,
        ): ListenableFuture<LibraryResult<Void>> = browseFuture {
            if (query.isBlank()) {
                return@browseFuture LibraryResult.ofError(
                    LibraryResult.RESULT_ERROR_BAD_VALUE,
                    params,
                )
            }
            val catalog = MediaBrowseRegistry.catalog?.invoke()
                ?: return@browseFuture LibraryResult.ofError(
                    LibraryResult.RESULT_ERROR_INVALID_STATE,
                    params,
                )
            // The whole library is compared: not on the main thread, which the player and the screen share.
            val count = withContext(Dispatchers.Default) { rankMediaSearch(catalog.tracks, query).size }
            session.notifySearchResultChanged(browser, query, count, params)
            LibraryResult.ofVoid(params)
        }

        override fun onGetSearchResult(
            session: MediaLibrarySession,
            browser: MediaSession.ControllerInfo,
            query: String,
            page: Int,
            pageSize: Int,
            params: LibraryParams?,
        ): ListenableFuture<LibraryResult<ImmutableList<MediaItem>>> = browseFuture {
            val catalog = MediaBrowseRegistry.catalog?.invoke()
                ?: return@browseFuture LibraryResult.ofError(
                    LibraryResult.RESULT_ERROR_INVALID_STATE,
                    params,
                )
            val matches = withContext(Dispatchers.Default) { rankMediaSearch(catalog.tracks, query) }
            val resultPage = browsePage(matches, page, pageSize)
                ?: return@browseFuture LibraryResult.ofError(
                    LibraryResult.RESULT_ERROR_BAD_VALUE,
                    params,
                )
            lastListedRows[browser.packageName] = ListedRows.Search(query)
            LibraryResult.ofItemList(
                ImmutableList.copyOf(resultPage.map(::playableItem)),
                params,
            )
        }

        // Add to queue and replace. A replace left with nothing that can play would delete the rows
        // it names, so it fails instead, like a set that finds nothing: see [playableRequestFrom].
        override fun onAddMediaItems(
            mediaSession: MediaSession,
            controller: MediaSession.ControllerInfo,
            mediaItems: MutableList<MediaItem>,
        ): ListenableFuture<MutableList<MediaItem>> = browseFuture {
            playableRequestFrom(controller, mediaItems).items.toMutableList()
        }

        // A queue set from outside the app (Android Auto's browse tree, a voice request, another
        // app's media browser) starts on the listener's pick, but nothing announces it: the app's
        // controller announces only its own commands, and leaves a queue it restores at launch
        // unexplained. So the pick is announced here once resolved. Media3 installs the queue only
        // after this future completes, so the player's transition finds the announcement waiting.
        // Resumption and Add to queue take other callbacks and stay unannounced, and so does a
        // request that leaves the music to the app, which picks no track: see [playAnything].
        //
        // The items resolve here, not through Media3's default, which pairs the start it was given
        // with whatever onAddMediaItems returns: once a row that cannot play drops out, that start
        // points at another track, or past the end.
        override fun onSetMediaItems(
            mediaSession: MediaSession,
            controller: MediaSession.ControllerInfo,
            mediaItems: MutableList<MediaItem>,
            startIndex: Int,
            startPositionMs: Long,
        ): ListenableFuture<MediaSession.MediaItemsWithStartPosition> {
            if (asksForAnything(mediaItems.map(::requestedRow))) return playAnything(controller)
            // One track picked in a car or asked for by voice becomes the list it was picked from; see [expandedPick].
            var expanded = false
            var source: List<TrackDescriptor>? = null
            val resolved = browseFuture {
                val pick = expandedPickFrom(controller, mediaItems)
                source = pick?.source
                pick?.queue?.also { expanded = true } ?: run {
                    val request = playableRequestFrom(
                        controller,
                        mediaItems,
                        startIndex.takeUnless { it == C.INDEX_UNSET },
                        startPositionMs.takeUnless { it == C.TIME_UNSET },
                    )
                    MediaSession.MediaItemsWithStartPosition(
                        request.items,
                        request.startIndex ?: C.INDEX_UNSET,
                        request.startPositionMs ?: C.TIME_UNSET,
                    )
                }
            }
            if (controller.packageName == packageName) return resolved
            return Futures.transform(
                resolved,
                { queue ->
                    if (expanded) expandedQueueSize = queue.mediaItems.size
                    AndroidPlaybackStarts.announceExternalQueue(
                        queue.mediaItems,
                        queue.startIndex,
                        shuffled = playbackPlayer?.shuffleModeEnabled == true,
                        source = source,
                    )
                    queue
                },
                // The request resolves on the main thread, where the ledger and player live.
                MoreExecutors.directExecutor(),
            )
        }

        override fun onPlaybackResumption(
            mediaSession: MediaSession,
            controller: MediaSession.ControllerInfo,
            isForPlayback: Boolean,
        ): ListenableFuture<MediaSession.MediaItemsWithStartPosition> = resumptionFuture {
            // Without isForPlayback (System UI's boot-time "recent media" card) Media3 only reads the queue's metadata.
            val resume = MediaBrowseRegistry.resumption?.invoke(isForPlayback) ?: run {
                // A play press may have put the service in the foreground for this queue.
                exitPromotion()
                throw UnsupportedOperationException("No saved playback queue")
            }
            if (isForPlayback) installedResumption(resume) else resumedItems(resume)
        }
    }


    /** The list each controller outside the app was shown last, by its package; main thread only. */
    private val lastListedRows = HashMap<String, ListedRows>()

    /** The size of an expanded pick ([expandedPick]) about to be installed; null when none is. */
    private var expandedQueueSize: Int? = null

    /**
     * The list a single pick belongs to ([expandedPick]): its [source], and the [queue] to install when that list is
     * what plays. A null queue leaves the request to play as it came: in SMART, the pick alone.
     */
    private class PickedList(val queue: MediaSession.MediaItemsWithStartPosition?, val source: List<TrackDescriptor>)

    /**
     * The list around a single track [controller] picked, when [expandedPick] finds one. Nothing is read or built for
     * the app's own controller, nor for a request that is not one bare row: those play as they came.
     */
    private suspend fun expandedPickFrom(
        controller: MediaSession.ControllerInfo,
        mediaItems: List<MediaItem>,
    ): PickedList? {
        val fromApp = controller.packageName == packageName
        val requested = mediaItems.map(::requestedRow)
        if (fromApp || requested.singleOrNull()?.carriesAudio != false) return null
        val mode = pickShuffleMode()
        val listed = lastListedRows[controller.packageName]
        // The whole library and its playlists are read for this, and a long list becomes as many media items.
        val picked = withContext(Dispatchers.IO) {
            val catalog = MediaBrowseRegistry.catalog?.invoke() ?: return@withContext null
            val pick = expandedPick(
                fromApp = fromApp,
                requested = requested,
                mode = mode,
                listedRows = when (listed) {
                    is ListedRows.Parent -> if (listed.id == BROWSE_TRACKS_ID) {
                        catalog.tracks
                    } else {
                        catalog.collections.firstOrNull { it.id == listed.id }?.tracks
                    }
                    is ListedRows.Search -> rankMediaSearch(catalog.tracks, listed.query)
                    null -> null
                },
                allRows = catalog.tracks,
                idOf = { it.id.value },
                search = { words -> rankMediaSearch(catalog.tracks, words) },
            ) ?: return@withContext null
            PickedList(
                queue = if (pick.sourceOnly) {
                    null
                } else {
                    MediaSession.MediaItemsWithStartPosition(pick.rows.map(::playableItem), pick.startIndex, C.TIME_UNSET)
                },
                source = pick.rows,
            )
        } ?: return null
        // Back on the main thread, where the black box reads the player.
        recordExternalMediaEvent(
            controller.packageName,
            if (picked.queue == null) {
                "pick played alone, from a list of ${picked.source.size} rows"
            } else {
                "pick played with its list: ${picked.source.size} rows"
            },
        )
        return picked
    }

    /**
     * The shuffle mode a pick from outside is played in. In a process where the app's controller has not connected and
     * nothing is loaded, the mode the listener left is put in force first ([coldPickMode]), on the player too, as the
     * controller would have done had it connected before the pick.
     */
    private fun pickShuffleMode(): ShuffleMode {
        val saved = coldPickMode(
            appControllerConnected = mediaSession?.connectedControllers
                ?.any(::isAppController) == true,
            playerEmpty = (playbackPlayer?.mediaItemCount ?: 0) == 0,
            saved = PlaybackWidgetStateStore.read(this),
        )
        if (saved != null) {
            AndroidShuffleModeRegistry.set(saved)
            // What the registry kept: SMART is not a mode while it is switched off.
            playbackPlayer?.shuffleModeEnabled = AndroidShuffleModeRegistry.mode.value == ShuffleMode.ON
        }
        return AndroidShuffleModeRegistry.mode.value
    }

    /**
     * Shuffle draws its order without regard to the row a queue starts on, so the rows it put before that row would
     * never play. For an expanded pick the order is turned to begin at the pick, as the app's own shuffled start is.
     */
    private fun startShuffleAtExpandedPick() {
        val size = expandedQueueSize ?: return
        expandedQueueSize = null
        val player = playbackPlayer ?: return
        if (!player.shuffleModeEnabled || size < 2 || player.mediaItemCount != size) return
        player.setShuffleOrder(
            DefaultShuffleOrder(
                shuffleOrderStartingAt(nativeTraversal(player), player.currentMediaItemIndex),
                System.nanoTime(),
            ),
        )
    }

    /** [browseFuture] for a saved-queue read, counted so the foreground is not released under it. */
    private fun <T : Any> resumptionFuture(block: suspend () -> T): ListenableFuture<T> {
        val future = browseFuture(block)
        resumptionsInFlight += future
        // Completed and cancelled on the main thread, like every other use of the set.
        future.addListener({ resumptionsInFlight -= future }, MoreExecutors.directExecutor())
        return future
    }

    /** Bridges the coroutine-shaped catalog into Media3's ListenableFuture callbacks. */
    private fun <T : Any> browseFuture(block: suspend () -> T): ListenableFuture<T> {
        val future = SettableFuture.create<T>()
        val job = serviceScope.launch {
            try {
                future.set(block())
            } catch (cancelled: CancellationException) {
                future.cancel(false)
                throw cancelled
            } catch (failure: Throwable) {
                future.setException(failure)
            }
        }
        future.addListener(
            { if (future.isCancelled) job.cancel() },
            MoreExecutors.directExecutor(),
        )
        job.invokeOnCompletion { failure ->
            if (failure != null && !future.isDone) future.setException(failure)
        }
        return future
    }

    private fun childrenOf(catalog: MediaBrowseCatalog, parentId: String): List<MediaItem>? {
        return when (parentId) {
            BROWSE_ROOT_ID -> listOf(
                folderItem(BROWSE_COLLECTIONS_ID, catalog.collectionsTitle),
                folderItem(BROWSE_TRACKS_ID, catalog.tracksTitle),
            )
            BROWSE_COLLECTIONS_ID -> catalog.collections.map { folderItem(it.id, it.title) }
            BROWSE_TRACKS_ID -> catalog.tracks.map(::playableItem)
            else -> catalog.collections.firstOrNull { it.id == parentId }
                ?.tracks?.map(::playableItem)
        }
    }

    private fun resolveBrowseItem(catalog: MediaBrowseCatalog, mediaId: String): MediaItem? =
        when (mediaId) {
            BROWSE_ROOT_ID -> folderItem(BROWSE_ROOT_ID, "LatentJam")
            BROWSE_COLLECTIONS_ID -> folderItem(
                BROWSE_COLLECTIONS_ID,
                catalog.collectionsTitle,
            )
            BROWSE_TRACKS_ID -> folderItem(BROWSE_TRACKS_ID, catalog.tracksTitle)
            else -> catalog.collections.firstOrNull { it.id == mediaId }
                ?.let { folderItem(it.id, it.title) }
                ?: resolvePlayable(catalog, mediaId)
        }

    /**
     * What [controller]'s request for [mediaItems] can play; see [playableRequest]. External
     * browsers (Android Auto) send browse-only items with no URI, resolved here by id or search
     * query. In-process items arrive complete and pass through untouched, so the in-app play path
     * is unchanged.
     *
     * A request none of whose items can play throws. Media3 returns an error result to a Media3
     * controller, and the legacy playFrom, prepareFrom and addQueueItem path drops the request, so
     * the queue that was playing plays on.
     */
    private suspend fun playableRequestFrom(
        controller: MediaSession.ControllerInfo,
        mediaItems: List<MediaItem>,
        startIndex: Int? = null,
        startPositionMs: Long? = null,
    ): PlayableRequest<MediaItem> {
        // The catalog is what lets a row with no URI be resolved by id or search query, so only a
        // request carrying such a row needs it at all: the in-app path sends complete items and
        // stays untouched. Building it scans the whole library and its playlists, and the service
        // callbacks run on Dispatchers.Main.immediate, so it is deferred until an unresolved row is
        // actually seen and then built off the main thread — otherwise every set from the app waits
        // for that scan before Media3 installs the queue.
        val catalog = if (mediaItems.any { it.localConfiguration == null }) {
            withContext(Dispatchers.IO) { MediaBrowseRegistry.catalog?.invoke() }
        } else {
            null
        }
        val rows = mediaItems.map { item ->
            if (item.localConfiguration != null) {
                item
            } else {
                catalog?.let { available ->
                    resolvePlayable(available, item.mediaId)
                        ?: item.requestMetadata.searchQuery
                            ?.let { query -> resolveSearchPlayable(available, query) }
                }
            }
        }
        return playableRequest(rows, startIndex, startPositionMs) ?: run {
            // Nothing else marks the refusal: the black box would show the request arrive, then
            // nothing, like a command that went missing.
            recordExternalMediaEvent(
                source = controller.packageName,
                what = "refused: none of ${mediaItems.size} requested items can play",
            )
            throw UnsupportedOperationException("None of the requested items can play")
        }
    }

    private fun requestedRow(item: MediaItem): RequestedRow = RequestedRow(
        mediaId = item.mediaId,
        searchQuery = item.requestMetadata.searchQuery,
        carriesAudio = item.localConfiguration != null,
    )

    /**
     * Answers a request that leaves the music to the app, such as a voice "play music on LatentJam"
     * (see [asksForAnything]): the queue already loaded, or else the one saved for the next launch,
     * installed the way playback resumption installs it. With neither, the request is refused like
     * one that cannot play.
     *
     * The loaded queue is answered with [KeepLoadedQueue], which [LoadedQueueKeeper] leaves
     * uninstalled, so its track carries on from where it stands and its shuffle order stays. Media3
     * then prepares the player if it must, restarts a track that ended, and plays only for a
     * controller that asked to play rather than prepare. The listener asked for music, not for the
     * track either queue starts on, so neither is announced as their pick.
     */
    private fun playAnything(
        controller: MediaSession.ControllerInfo,
    ): ListenableFuture<MediaSession.MediaItemsWithStartPosition> {
        if ((playbackPlayer?.mediaItemCount ?: 0) > 0) {
            recordExternalMediaEvent(controller.packageName, "play anything: the loaded queue")
            return Futures.immediateFuture(
                loadedQueueAsItStands(),
            )
        }
        return resumptionFuture {
            val resume = MediaBrowseRegistry.resumption?.invoke(true) ?: run {
                exitPromotion()
                recordExternalMediaEvent(
                    source = controller.packageName,
                    what = "refused: no queue loaded or saved",
                )
                throw UnsupportedOperationException("No queue loaded or saved")
            }
            recordExternalMediaEvent(controller.packageName, "play anything: the saved queue")
            installedResumption(resume)
        }
    }

    /** The saved queue for Media3 to install and play, or the one a tap loaded while it was read. */
    private fun installedResumption(resume: MediaPlaybackResume): MediaSession.MediaItemsWithStartPosition {
        val player = playbackPlayer
        val queue = resumptionToInstall(
            saved = resume,
            loadedRows = player?.mediaItemCount ?: 0,
            waiting = AndroidRowsAwaitingRestore.waiting(playing = player?.playWhenReady == true),
        )
        if (queue !== resume) {
            // Not installed as it was announced: the app's controller must not wait for it, but for what is.
            MediaBrowseRegistry.clearActiveResumption(resume)
            queue?.let(MediaBrowseRegistry::announceActiveResumption)
        }
        if (queue == null) return loadedQueueAsItStands()
        pendingResumptionMode = queue.shuffleMode
        return resumedItems(queue)
    }

    private fun resumedItems(resume: MediaPlaybackResume) = MediaSession.MediaItemsWithStartPosition(
        resume.tracks.map(::playableItem),
        resume.startIndex,
        resume.startPositionMs(),
    )

    private fun resolvePlayable(catalog: MediaBrowseCatalog, mediaId: String): MediaItem? {
        if (mediaId.isBlank()) return null
        val track = catalog.tracks.firstOrNull { it.id.value == mediaId }
            ?: catalog.collections.asSequence()
                .flatMap { it.tracks.asSequence() }
                .firstOrNull { it.id.value == mediaId }
        return track?.takeIf { !it.audioUri.isNullOrBlank() }?.let(::playableItem)
    }

    private suspend fun resolveSearchPlayable(catalog: MediaBrowseCatalog, query: String): MediaItem? =
        withContext(Dispatchers.Default) { rankMediaSearch(catalog.tracks, query).firstOrNull() }?.let(::playableItem)

    private fun folderItem(id: String, title: String): MediaItem = MediaItem.Builder()
        .setMediaId(id)
        .setMediaMetadata(
            MediaMetadata.Builder()
                .setTitle(title)
                .setIsBrowsable(true)
                .setIsPlayable(false)
                .setMediaType(MediaMetadata.MEDIA_TYPE_FOLDER_MIXED)
                .build(),
        )
        .build()

    private fun playableItem(track: TrackDescriptor): MediaItem = MediaItem.Builder()
        .setMediaId(track.id.value)
        .setUri(track.audioUri)
        .setMediaMetadata(
            MediaMetadata.Builder()
                // A temporary track's id is a name of the app's own making, nothing a lock screen should show.
                .setTitle(track.title ?: if (track.id.isTemporary) track.fileName.orEmpty() else track.id.value)
                .setArtist(track.artist)
                .setAlbumTitle(track.album)
                .setGenre(track.genre)
                .setDurationMs(track.durationMs)
                .setArtworkUri(track.artworkUri?.let(Uri::parse))
                .setIsBrowsable(false)
                .setIsPlayable(true)
                .setMediaType(MediaMetadata.MEDIA_TYPE_MUSIC)
                .build(),
        )
        .build()


    /**
     * Durable black box for the transport surface no test bench can reach: headphone taps,
     * OEM Bluetooth stacks, System UI. One line per EXTERNAL command with the source package,
     * what arrived, and whether audio was actually playing at that instant — so "my headphones
     * did not pause it" becomes attributable days later instead of folklore. Bounded on disk
     * and best-effort by design — see [MediaBlackBox], which SMART's abstentions share.
     */
    private fun recordExternalMediaEvent(source: String?, what: String) {
        MediaBlackBox.record(
            filesDir,
            "${source ?: "?"} $what playing=${playbackPlayer?.isPlaying}",
        )
    }

    /** Keeps stateful notification icons in step with changes from either the app or System UI. */
    private val playerListener = object : Player.Listener {
        override fun onPlayerError(error: PlaybackException) {
            // The output refused a float track and float is off now: the same track again, where it was, in 16-bit.
            if (error.errorCode == PlaybackException.ERROR_CODE_AUDIO_TRACK_INIT_FAILED && AndroidFloatOutput.takeRestart(error.timestampMs)) {
                recordExternalMediaEvent("player", "float output refused; 16-bit from now on")
                crossfade?.resumeInterruptedJoin(allowPaused = true)
                playbackPlayer?.prepare()
            }
        }

        // The black box records commands ARRIVING; these two record what playback DID and why.
        // Together they close the loop: a pause that executed and was then undone by focus or a
        // remote becomes two attributable lines instead of "the tap did nothing".
        override fun onPlayWhenReadyChanged(playWhenReady: Boolean, reason: Int) {
            val cause = when (reason) {
                Player.PLAY_WHEN_READY_CHANGE_REASON_USER_REQUEST -> "user"
                Player.PLAY_WHEN_READY_CHANGE_REASON_AUDIO_FOCUS_LOSS -> "focus-loss"
                Player.PLAY_WHEN_READY_CHANGE_REASON_AUDIO_BECOMING_NOISY -> "becoming-noisy"
                Player.PLAY_WHEN_READY_CHANGE_REASON_REMOTE -> "remote"
                Player.PLAY_WHEN_READY_CHANGE_REASON_END_OF_MEDIA_ITEM -> "end-of-item"
                else -> "reason-$reason"
            }
            recordExternalMediaEvent("player", "playWhenReady=$playWhenReady cause=$cause")
        }

        override fun onPlaybackSuppressionReasonChanged(playbackSuppressionReason: Int) {
            val cause = when (playbackSuppressionReason) {
                Player.PLAYBACK_SUPPRESSION_REASON_NONE -> "none"
                Player.PLAYBACK_SUPPRESSION_REASON_TRANSIENT_AUDIO_FOCUS_LOSS ->
                    "transient-focus-loss"
                else -> "reason-$playbackSuppressionReason"
            }
            recordExternalMediaEvent("player", "suppression=$cause")
        }

        override fun onTimelineChanged(timeline: androidx.media3.common.Timeline, reason: Int) {
            val installingResumption = pendingResumptionMode != null
            applyPendingResumptionMode()
            if (!installingResumption) clearStaleActiveResumption()
            startShuffleAtExpandedPick()
        }

        // How each play began is read here, from the player itself, for the listening log — see
        // [AndroidPlaybackStarts] for why the app's own MediaController cannot be trusted with it.
        override fun onPositionDiscontinuity(
            oldPosition: Player.PositionInfo,
            newPosition: Player.PositionInfo,
            reason: Int,
        ) = AndroidPlaybackStarts.onPositionDiscontinuity(oldPosition, newPosition, reason)

        override fun onMediaItemTransition(mediaItem: MediaItem?, reason: Int) {
            playbackPlayer?.let { AndroidPlaybackStarts.onMediaItemTransition(it, mediaItem, reason) }
            refreshMediaButtons()
        }

        override fun onShuffleModeEnabledChanged(shuffleModeEnabled: Boolean) {
            transportFades?.dropNextAtTail()
            val currentMode = AndroidShuffleModeRegistry.mode.value
            // SMART intentionally maps to ExoPlayer shuffle=false. An actual external change to
            // true still exits SMART and becomes normal random shuffle.
            if (!(currentMode == ShuffleMode.SMART && !shuffleModeEnabled)) {
                AndroidShuffleModeRegistry.set(
                    if (shuffleModeEnabled) ShuffleMode.ON else ShuffleMode.OFF,
                )
            }
            refreshMediaButtons()
        }

        override fun onRepeatModeChanged(repeatMode: Int) = refreshMediaButtons()

        override fun onEvents(player: Player, events: Player.Events) {
            val publishes = publishesWidgetSnapshot(
                widgetStateChanged = events.containsAnyWidgetStateEvent(),
                hasCurrentItem = player.currentMediaItem != null,
                timelineChanged = events.contains(Player.EVENT_TIMELINE_CHANGED),
            )
            if (publishes) publishWidgetSnapshot(player)
            publishTileState(player)
        }
    }

    private var lastQueueEditRequest: Long? = null

    /** Runs synchronously inside the ordered metadata command, before later prepare/play calls. */
    private fun applyQueueEdit(marker: android.os.Bundle) {
        val player = playbackPlayer ?: return
        val operation = marker.getString(AndroidQueueCommand.OPERATION)
        if (operation in LISTENER_QUEUE_EDITS) transportFades?.dropNextAtTail()
        when (operation) {
            AndroidQueueCommand.START, AndroidQueueCommand.RESTORE -> {
                if (
                    !player.shuffleModeEnabled ||
                    player.currentMediaItem?.mediaId != marker.getString(AndroidQueueCommand.MEDIA_ID) ||
                    player.currentMediaItemIndex != marker.getInt(AndroidQueueCommand.INDEX, -1) ||
                    player.mediaItemCount != marker.getInt(AndroidQueueCommand.SIZE, -1)
                ) return
                val order = if (marker.getString(AndroidQueueCommand.OPERATION) == AndroidQueueCommand.RESTORE) {
                    restoredOnIdentityTraversal(player.mediaItemCount)
                } else {
                    shuffleOrderStartingAt(nativeTraversal(player), player.currentMediaItemIndex)
                }
                player.setShuffleOrder(DefaultShuffleOrder(order, System.nanoTime()))
            }
            AndroidQueueCommand.PLAY_NEXT, AndroidQueueCommand.APPEND -> {
                val item = runCatching {
                    marker.getBundle(AndroidQueueCommand.ITEM)?.let {
                        MediaItem.fromBundle(it, MediaLibraryInfo.INTERFACE_VERSION)
                    }
                }.getOrNull() ?: return
                if (item.localConfiguration == null || item.mediaId.isBlank()) return
                insertManualQueueItem(
                    player, item,
                    playNext = marker.getString(AndroidQueueCommand.OPERATION) == AndroidQueueCommand.PLAY_NEXT,
                )
            }
            AndroidQueueCommand.CHANGE -> AndroidQueueChanges.take(marker.getLong(AndroidQueueCommand.CHANGE_ID))
                ?.let { change -> AndroidPlaybackStarts.whileRowsAreReplaced { change(player) } }
            AndroidQueueCommand.T_PAUSE -> transportFades?.pause(deferrable = true)
            AndroidQueueCommand.T_NEXT -> transportFades?.next(deferrable = true, appOp = true) {
                player.seekToNextMediaItem()
            }
            AndroidQueueCommand.T_PREVIOUS -> transportFades?.previous(deferrable = true, appOp = true)
            AndroidQueueCommand.T_SEEK -> {
                val positionMs = marker.getLong(AndroidQueueCommand.POSITION, C.TIME_UNSET)
                if (positionMs != C.TIME_UNSET) {
                    transportFades?.seek(deferrable = true) { player.seekTo(positionMs) }
                }
            }
            AndroidQueueCommand.T_PICK -> {
                val index = marker.getInt(AndroidQueueCommand.INDEX, -1)
                val mediaId = marker.getString(AndroidQueueCommand.MEDIA_ID)
                if (index >= 0 && mediaId != null) {
                    transportFades?.pick(index, 0L, deferrable = true, mediaId = mediaId, appOp = true)
                }
            }
            AndroidQueueCommand.MOVE -> {
                if (!player.shuffleModeEnabled ||
                    player.mediaItemCount != marker.getInt(AndroidQueueCommand.SIZE, -1)
                ) return
                val reordered = shuffleOrderMovingRow(
                    nativeTraversal(player),
                    marker.getInt(AndroidQueueCommand.FROM, -1),
                    marker.getInt(AndroidQueueCommand.TO, -1),
                )
                player.setShuffleOrder(DefaultShuffleOrder(reordered, System.nanoTime()))
            }
        }
    }

    private fun nativeTraversal(player: ExoPlayer): IntArray = player.shuffleOrder.let { order ->
        boundedQueueOrder(player.mediaItemCount, order.firstIndex, order::getNextIndex)
    }

    /** Restores the saved logical queue order after Media3 installs resumption's media items. */
    private fun applyPendingResumptionMode() {
        val mode = pendingResumptionMode ?: return
        val player = playbackPlayer?.takeIf { it.mediaItemCount > 0 } ?: return
        pendingResumptionMode = null
        AndroidShuffleModeRegistry.set(mode)
        when (mode) {
            ShuffleMode.ON -> {
                // The persisted queue is already in traversal order. Identity shuffle preserves
                // that exact Next chain while retaining native shuffle semantics and UI state.
                player.setShuffleOrder(
                    DefaultShuffleOrder(
                        restoredOnIdentityTraversal(player.mediaItemCount),
                        System.nanoTime(),
                    ),
                )
                player.shuffleModeEnabled = true
            }
            ShuffleMode.OFF, ShuffleMode.SMART -> player.shuffleModeEnabled = false
        }
        refreshMediaButtons()
    }

    /** A later, unrelated queue must not leave the prior resumption handoff globally retained. */
    private fun clearStaleActiveResumption() {
        val resume = MediaBrowseRegistry.currentActiveResumption() ?: return
        val player = playbackPlayer ?: return
        val actualIds = (0 until player.mediaItemCount).map { player.getMediaItemAt(it).mediaId }
        if (actualIds != resume.tracks.map { it.id.value }) {
            MediaBrowseRegistry.clearActiveResumption(resume)
        }
    }

    override fun onCreate() {
        super.onCreate()
        // After the foreground deadline of any start already delivered (10 s at most).
        mainHandler.postDelayed(emptyServiceWatch, EMPTY_SERVICE_CHECK_MS)
        // The app-owned PCM chain applies tone controls on every local output route.
        val player = ExoPlayer.Builder(this, EqualizerRenderersFactory(this))
            // Every queue row is a local progressive file. The default factory first infers each
            // row's container from its URI, which parses all of them when a queue is set: 1.5 MB
            // more heap for a 10,000-song "play all" (measured), for nothing. Small reads come from a
            // read-ahead buffer: a seek in a FLAC without a seek table reads a few bytes at a time.
            // ALAC tracks reach the player already decoded to PCM: Android has no ALAC decoder
            // (issue #34).
            .setMediaSourceFactory(
                ProgressiveMediaSource.Factory(
                    ReadAheadDataSource.Factory(DefaultDataSource.Factory(this)),
                    DecodedPcmMediaExtractor.Factory(),
                ).setContinueLoadingCheckIntervalBytes(PlaybackBuffer.CHECK_INTERVAL_BYTES),
            )
            // Less read-ahead where the heap is small: decoded tracks would fill it.
            .setLoadControl(PlaybackBuffer.loadControl())
            .setAudioAttributes(AudioAttributes.DEFAULT, /* handleAudioFocus = */ true)
            .setHandleAudioBecomingNoisy(true)
            .setMaxSeekToPreviousPositionMs(PREVIOUS_RESTART_THRESHOLD_MS)
            .setStuckPlayingNotEndingTimeoutMs(PLAYING_PAST_STATED_END_TIMEOUT_MS)
            .build()
        // Media3 dispatches session commands on the player's looper. A command whose caller has
        // no package name would crash there before any callback below could refuse it.
        val blackBoxDir = filesDir
        NamelessControllerGuard.install(player.applicationLooper) {
            MediaBlackBox.record(blackBoxDir, "? rejected: controller without a package name")
        }
        // The listener's persisted repeat choice belongs to the transport this service is about to
        // host: the widget and the player screen show it again as soon as the app connects (see
        // [initialPlaybackModes]), and until now only the shuffle half reached a player. Applied
        // before the session and the listener exist — see [applyPersistedRepeatMode] for why.
        applyPersistedRepeatMode(player)
        playbackPlayer = player
        val fades = SessionTransportFades(
            player = player,
            scope = serviceScope,
            nowMs = SystemClock::elapsedRealtime,
            routeGuardHoldMs = { routeGuardHoldMs(AndroidEqualizerController.get(this).meter.outputBufferUs) },
            output = AndroidEqualizerController.get(this).meter,
            heldByCall = {
                phoneCallHoldsSound(player.playbackSuppressionReason, getSystemService(android.media.AudioManager::class.java)?.mode ?: android.media.AudioManager.MODE_NORMAL)
            },
            // During an overlap the next row is already sounding: Next from any controller
            // carries on from there instead of replaying its opening.
            landNext = {
                val coordinator = crossfade
                coordinator?.nextFromOverlap()?.let(coordinator::seekTo) != null
            },
        )
        transportFades = fades
        // A new output with a lower level, or a level lowered by hand, playing or paused: what is buffered was
        // processed louder, and the listener who pulls the level down must not wait out the buffer to hear it.
        serviceScope.launch {
            val drops = AndroidEqualizerController.get(this@PlaybackService).levelDrops
            drops.signal.collect { drops.take()?.let { drop -> fades.guardLevelDrop(drop.fromMillibels, drop.toMillibels, drop.byHand) } }
        }
        val sessionPlayer = object : TransportFadingPlayer(player, fades, ::commandMayWaitForFade) {
            override fun setPlaylistMetadata(playlistMetadata: MediaMetadata) {
                val marker = playlistMetadata.extras?.getBundle(AndroidQueueCommand.KEY)
                if (marker == null) {
                    super.setPlaylistMetadata(playlistMetadata)
                    return
                }
                // Intercept the ordered command itself: MediaMetadata.equals intentionally
                // ignores bundle contents, so an onPlaylistMetadataChanged listener silently
                // loses every subsequent edit. Do not publish private commands as metadata.
                val request = marker.getLong(AndroidQueueCommand.REQUEST)
                if (lastQueueEditRequest == request) return
                lastQueueEditRequest = request
                applyQueueEdit(marker)
            }
        }
        val sessionBuilder = MediaLibrarySession.Builder(this, sessionPlayer, sessionCallback)
            // Held back by a call or a spoken direction, the music still means to go on: the system's button offers
            // Pause, as the app and the widget do. It offered a Play that a call leaves without effect
            // ([phoneCallHoldsSound]), and no way to keep the music from coming back after the call.
            .setShowPlayButtonIfPlaybackIsSuppressed(false)
            .setMediaButtonPreferences(
                mediaButtonPreferences(player, AndroidShuffleModeRegistry.mode.value),
            )
            // Decoded at the session's size limit, as Media3's own loader is; Media3 still caches
            // around it. A full-size decode of a 3000 px cover costs ~36 MB on a small phone.
            .setBitmapLoader(
                sessionCoverLimit(MediaSession.getBitmapDimensionLimit(this), platformSessionBitmapLimit(this)).let { limit ->
                    TrackCoverBitmapLoader(
                        DataSourceBitmapLoader.Builder(this).setMaximumOutputDimension(limit).build(),
                        resolver = contentResolver,
                        maxDimension = limit,
                    )
                },
            )
        appLaunchPendingIntent()?.let(sessionBuilder::setSessionActivity)
        mediaSession = sessionBuilder.build()
        player.addListener(playerListener)
        // While the sleep timer waits for the end of the track, the player itself stops there.
        crossfade = CrossfadeCoordinator(this, player, pauseAtItemEnd = { player.pauseAtEndOfMediaItems = it })
            .also { it.start() }
        serviceScope.launch {
            NotificationFavoritesRegistry.state.collectLatest { refreshMediaButtons() }
        }
        // A pause fading out raises no player event; the widget hears of it here.
        serviceScope.launch {
            AndroidTransportFade.pausePending.collectLatest {
                playbackPlayer?.let(::publishTileState)
                playbackPlayer?.takeIf { it.currentMediaItem != null }?.let(::publishWidgetSnapshot)
            }
        }
        // If Android recreated the service after an unclean process death, the persisted timing
        // anchor must no longer claim that progress is live while Media3 restores the queue.
        PlaybackWidgetStateStore.markPaused(this)
        serviceScope.launch {
            // Also when SMART is switched off or on in settings: the button is named after what a press leads to.
            AndroidShuffleModeRegistry.mode.combine(AndroidShuffleModeRegistry.smartAvailableChanges) { mode, _ -> mode }.collectLatest {
                refreshMediaButtons()
                // SMART and OFF both map to ExoPlayer shuffle=false, so only this logical-mode
                // bridge can distinguish them for the widget. Preserve prior metadata until a
                // real timeline arrives when the service has just been recreated empty.
                playbackPlayer?.takeIf { it.currentMediaItem != null }
                    ?.let(::publishWidgetSnapshot)
            }
        }
    }

    /**
     * Whether the command being handled may wait for its fade. Not for the app's own controller,
     * which masks it and would flicker back (the app sends ordered ops instead), nor for Media3's
     * own housekeeping, which has no caller.
     */
    private fun commandMayWaitForFade(): Boolean {
        val caller = mediaSession?.controllerForCurrentRequest ?: return false
        return !isAppController(caller)
    }

    /**
     * Whether [controller] is the app's own, by the hint it connects with. The hints are a Bundle the connecting app
     * filled, and before Android 13 a Bundle is unparcelled whole at its first read: a value of a class this app
     * does not have throws there, so any app that connected with such a hint ended the process, and the music, with
     * one command. Hints that cannot be read are not the app's.
     */
    private fun isAppController(controller: MediaSession.ControllerInfo): Boolean = try {
        controller.connectionHints.getBoolean(APP_CONTROLLER_HINT, false)
    } catch (_: RuntimeException) {
        false
    }

    override fun onGetSession(controllerInfo: MediaSession.ControllerInfo): MediaLibrarySession? =
        mediaSession

    /**
     * Freezes the widget clock on the way out of the task, not only on the way out of the process.
     *
     * A snapshot whose anchor says "playing" outlives the process that could correct it: the launcher
     * keeps the Chronometer ticking until some later render replaces it, and after a crash or a
     * force-stop until the periodic widget update arrives. Publishing the paused snapshot here — and
     * from [onDestroy], which covers every other teardown — turns normal completion into an immediate
     * correction, leaving only the crash case to the update period.
     *
     * Playback that survives the swipe keeps the live snapshot: until the transport itself leaves the
     * playing state, `playWhenReady` still describes the truth the widget shows, and [onDestroy]
     * freezes it when the service finally stops. Overriding this does not change what the service
     * does — `MediaLibraryService.onTaskRemoved` still decides whether a swipe stops playback or
     * leaves it running, and it is still called.
     */
    override fun onTaskRemoved(rootIntent: Intent?) {
        // A swipe while a play press is still reading its queue must not be followed by music.
        if (promotionPending) {
            resumptionsInFlight.toList().forEach { it.cancel(false) }
            exitPromotion()
        }
        if (playbackPlayer?.playWhenReady != true) PlaybackWidgetStateStore.markPaused(this)
        super.onTaskRemoved(rootIntent)
    }

    override fun onDestroy() {
        mainHandler.removeCallbacks(promotionWatch)
        mainHandler.removeCallbacks(emptyServiceWatch)
        promotionPending = false
        PlaybackSessionState.clear()
        requestTileRedraw()
        PlaybackWidgetStateStore.markPaused(this)
        MediaBrowseRegistry.clearActiveResumption()
        // A queue announced to the app's controller and never installed is not waited for without a player.
        AndroidPlaybackStarts.forgetExternalQueue()
        serviceScope.cancel()
        transportFades?.release()
        transportFades = null
        playbackPlayer?.removeListener(playerListener)
        crossfade?.release()
        crossfade = null
        mediaSession?.run {
            player.release()
            release()
        }
        playbackPlayer = null
        mediaSession = null
        super.onDestroy()
    }

    /** Captures player state only on discrete Media3 events; progress is projected by readers. */
    private fun publishWidgetSnapshot(player: Player) {
        val currentItem = player.currentMediaItem
        val metadata = currentItem?.mediaMetadata
        val nextIndex = player.nextMediaItemIndex
        val nextItem = nextIndex
            .takeIf { it != C.INDEX_UNSET && it in 0 until player.mediaItemCount }
            ?.let(player::getMediaItemAt)
        val elapsedRealtimeMs = SystemClock.elapsedRealtime()
        PlaybackWidgetStateStore.publish(
            this,
            PlaybackWidgetSnapshot(
                mediaId = currentItem?.mediaId.orEmpty(),
                title = metadata?.title?.toString().orEmpty(),
                artist = metadata?.artist?.toString().orEmpty(),
                artworkUri = metadata?.artworkUri?.toString(),
                // The transport the listener asked for, not the instantaneous player flag: a seek
                // buffers for a moment, and reading isPlaying flipped the widget to Play and froze
                // its clock while the music was merely on its way. Same rule as the in-app player,
                // see [showPauseButton]. A pause fading out already shows as paused.
                isPlaying = showPauseButton(
                    playWhenReady = player.playWhenReady,
                    playbackState = player.playbackState,
                    pausePending = AndroidTransportFade.pausePending.value,
                ),
                positionMs = player.currentPosition.coerceAtLeast(0),
                durationMs = player.duration
                    .takeUnless { it == C.TIME_UNSET }
                    ?.coerceAtLeast(0)
                    ?: 0,
                hasPrevious = player.previousMediaItemIndex != C.INDEX_UNSET,
                hasNext = nextIndex != C.INDEX_UNSET,
                repeatMode = player.repeatMode.toWidgetRepeatMode(),
                shuffleMode = AndroidShuffleModeRegistry.mode.value,
                nextTitle = nextItem?.mediaMetadata?.title?.toString()
                    ?: nextItem?.mediaId?.takeIf(String::isNotBlank),
                capturedElapsedRealtimeMs = elapsedRealtimeMs,
                capturedBootCount = PlaybackWidgetStateStore.currentBootCount(this),
                // A phone call holds the sound back with the transport still meaning to play: the
                // button stays, the widget's clock must not count on.
                suppressed = player.playbackSuppressionReason != Player.PLAYBACK_SUPPRESSION_REASON_NONE,
            ),
        )
    }

    /**
     * Puts the listener's persisted repeat choice onto the freshly built player.
     *
     * The widget snapshot survives process death and is what the app reads to restore both
     * transport modes before a command reaches an empty service (see [initialPlaybackModes]) — but
     * only [AndroidShuffleModeRegistry] carried its half all the way to the player, so the restored
     * repeat was shown by the player screen and the widget while the new player repeated nothing and
     * stopped at the end of the queue. A snapshot with no track is a player that never played
     * anything, or a queue the listener emptied, so there is no choice to carry over — the same rule
     * [initialPlaybackModes] follows.
     *
     * It runs on the bare player, before the media session is built and before [playerListener] is
     * attached. The session then starts with the right repeat button, and the repeat change this
     * raises on a still-empty player reaches no listener: published, it replaced the widget's last
     * track with a blank snapshot, so the next cold start found no track and restored no repeat.
     */
    private fun applyPersistedRepeatMode(player: Player) {
        val persisted = PlaybackWidgetStateStore.read(this)
        if (persisted.mediaId.isBlank()) return
        player.repeatMode = persisted.repeatMode.toNativeRepeatMode()
    }

    /**
     * Requests repeat (or the chosen favorite action) on the left secondary slot and the
     * three-state shuffle on the right secondary slot. Android's legacy System UI bridge ignores
     * explicit secondary slots, so OVERFLOW also keeps both actions visible there; it preserves
     * their secondary-action-before-shuffle order even when an OEM chooses the precise placement.
     */
    private fun mediaButtonPreferences(
        player: Player,
        shuffleMode: ShuffleMode,
    ): List<CommandButton> = listOf(
        secondaryMediaButton(player),
        CommandButton.Builder(shuffleIcon(shuffleMode))
            .apply {
                // SMART wears the app's own mark, exactly like the in-app player. Media3 takes a
                // drawable resource here; the semantic icon stays UNDEFINED so nothing overrides it.
                if (shuffleMode == ShuffleMode.SMART) {
                    setCustomIconResId(R.drawable.ic_shuffle_smart_mark)
                }
            }
            .setDisplayName(shuffleActionName(shuffleMode))
            .setSessionCommand(CycleShuffleModeCommand)
            .setSlots(CommandButton.SLOT_FORWARD_SECONDARY, CommandButton.SLOT_OVERFLOW)
            .build(),
    )

    private fun secondaryMediaButton(player: Player): CommandButton {
        val state = NotificationFavoritesRegistry.state.value
        // A temporary track (a file opened from another app) cannot be a favourite: it gets the repeat button instead.
        val temporary = player.currentMediaItem?.mediaId?.let(::isTemporaryTrackId) == true
        if (!state.enabled || temporary) {
            return CommandButton.Builder(repeatIcon(player.repeatMode))
                .setDisplayName(repeatActionName(player.repeatMode))
                .setPlayerCommand(Player.COMMAND_SET_REPEAT_MODE, nextRepeatMode(player.repeatMode))
                .setSlots(CommandButton.SLOT_BACK_SECONDARY, CommandButton.SLOT_OVERFLOW)
                .build()
        }
        val id = player.currentMediaItem?.mediaId?.takeIf { it.isNotBlank() }?.let(::TrackId)
        val favorite = id != null && id in state.favoriteIds
        return CommandButton.Builder(CommandButton.ICON_UNDEFINED)
            .setCustomIconResId(
                if (favorite) R.drawable.ic_favorite_filled else R.drawable.ic_favorite_outline,
            )
            .setDisplayName(getString(
                if (favorite) R.string.media_session_unfavorite else R.string.media_session_favorite,
            ))
            .setSessionCommand(ToggleFavoriteCommand)
            .setEnabled(id != null && state.ready && NotificationFavoritesRegistry.toggleFavorite != null)
            .setSlots(CommandButton.SLOT_BACK_SECONDARY, CommandButton.SLOT_OVERFLOW)
            .build()
    }

    private fun favoriteCommandFuture(
        id: TrackId,
        toggle: suspend (TrackId) -> Unit,
    ): ListenableFuture<SessionResult> {
        val result = SettableFuture.create<SessionResult>()
        val job = serviceScope.launch {
            try {
                toggle(id)
                refreshMediaButtons()
                result.set(SessionResult(SessionResult.RESULT_SUCCESS))
            } catch (cancelled: CancellationException) {
                result.cancel(false)
                throw cancelled
            } catch (_: Throwable) {
                result.set(SessionResult(SessionResult.RESULT_ERROR_UNKNOWN))
            }
        }
        job.invokeOnCompletion { if (!result.isDone) result.cancel(false) }
        return result
    }

    /** The buttons carry their names as finished text, which does not follow a new language by itself. */
    override fun onConfigurationChanged(newConfig: Configuration) {
        super.onConfigurationChanged(newConfig)
        val languages = newConfig.locales.toLanguageTags()
        if (languages == buttonLanguages) return
        buttonLanguages = languages
        refreshMediaButtons()
    }

    /** The languages the names of the media buttons were last made in, once a change of them was seen. */
    private var buttonLanguages: String? = null

    private fun refreshMediaButtons() {
        val player = playbackPlayer ?: return
        mediaSession?.setMediaButtonPreferences(
            mediaButtonPreferences(player, AndroidShuffleModeRegistry.mode.value),
        )
    }

    /**
     * Inserts without surrendering Play Next semantics to ExoPlayer's random insertion rule.
     *
     * `DefaultShuffleOrder.cloneAndInsert` intentionally chooses a random traversal slot. This
     * service is the only layer that owns the real ExoPlayer (the app sees a MediaController), so
     * it appends physically and then installs the old permutation with that new index directly
     * after the playhead or at the traversal end. Native media controls use that same order.
     */
    private fun insertManualQueueItem(player: ExoPlayer, item: MediaItem, playNext: Boolean) {
        if (!player.shuffleModeEnabled || player.mediaItemCount == 0) {
            val insertAt = if (playNext && player.mediaItemCount > 0) {
                (player.currentMediaItemIndex + 1).coerceAtMost(player.mediaItemCount)
            } else player.mediaItemCount
            player.addMediaItem(insertAt, item)
            return
        }
        val oldTraversal = nativeTraversal(player)
        val extendedTraversal = if (playNext) {
            shuffleOrderAppendingNext(oldTraversal, player.currentMediaItemIndex)
        } else {
            // A missing playhead means append to the end of traversal, not a random position.
            shuffleOrderAppendingNext(oldTraversal, currentMediaItemIndex = -1)
        }
        player.addMediaItem(item)
        player.setShuffleOrder(DefaultShuffleOrder(extendedTraversal, System.nanoTime()))
    }

    private fun shuffleIcon(mode: ShuffleMode): Int = when (mode) {
        ShuffleMode.OFF -> CommandButton.ICON_SHUFFLE_OFF
        ShuffleMode.ON -> CommandButton.ICON_SHUFFLE_ON
        // The drawable set in mediaButtonPreferences supplies the glyph; no built-in star.
        ShuffleMode.SMART -> CommandButton.ICON_UNDEFINED
    }

    // Media3 takes CommandButton.displayName as plain text and does not localize it, while the
    // notification, Android Auto/head units and accessibility services all read it aloud or show
    // it, so the labels live in res/values and its translations rather than here.
    private fun shuffleActionName(mode: ShuffleMode): String = getString(
        // Named after what a press leads to, which has no SMART step while SMART is switched off.
        when (AndroidShuffleModeRegistry.next(mode)) {
            ShuffleMode.ON -> R.string.media_session_shuffle_on
            ShuffleMode.SMART -> R.string.media_session_shuffle_smart_on
            ShuffleMode.OFF -> R.string.media_session_shuffle_off
        },
    )

    private fun repeatIcon(repeatMode: Int): Int = when (repeatMode) {
        Player.REPEAT_MODE_ALL -> CommandButton.ICON_REPEAT_ALL
        Player.REPEAT_MODE_ONE -> CommandButton.ICON_REPEAT_ONE
        else -> CommandButton.ICON_REPEAT_OFF
    }

    private fun repeatActionName(repeatMode: Int): String = getString(
        when (repeatMode) {
            Player.REPEAT_MODE_OFF -> R.string.media_session_repeat_all
            Player.REPEAT_MODE_ALL -> R.string.media_session_repeat_one
            else -> R.string.media_session_repeat_off
        },
    )

    private fun nextRepeatMode(repeatMode: Int): Int = when (repeatMode) {
        Player.REPEAT_MODE_OFF -> Player.REPEAT_MODE_ALL
        Player.REPEAT_MODE_ALL -> Player.REPEAT_MODE_ONE
        else -> Player.REPEAT_MODE_OFF
    }

    private fun Int.toWidgetRepeatMode(): RepeatMode = when (this) {
        Player.REPEAT_MODE_ALL -> RepeatMode.ALL
        Player.REPEAT_MODE_ONE -> RepeatMode.ONE
        else -> RepeatMode.OFF
    }

    private fun RepeatMode.toNativeRepeatMode(): Int = when (this) {
        RepeatMode.ALL -> Player.REPEAT_MODE_ALL
        RepeatMode.ONE -> Player.REPEAT_MODE_ONE
        RepeatMode.OFF -> Player.REPEAT_MODE_OFF
    }

    private fun Player.Events.containsAnyWidgetStateEvent(): Boolean =
        contains(Player.EVENT_TIMELINE_CHANGED) ||
            contains(Player.EVENT_MEDIA_ITEM_TRANSITION) ||
            contains(Player.EVENT_MEDIA_METADATA_CHANGED) ||
            contains(Player.EVENT_PLAYBACK_STATE_CHANGED) ||
            contains(Player.EVENT_PLAY_WHEN_READY_CHANGED) ||
            contains(Player.EVENT_IS_PLAYING_CHANGED) ||
            contains(Player.EVENT_PLAYBACK_SUPPRESSION_REASON_CHANGED) ||
            contains(Player.EVENT_POSITION_DISCONTINUITY) ||
            contains(Player.EVENT_REPEAT_MODE_CHANGED) ||
            contains(Player.EVENT_SHUFFLE_MODE_ENABLED_CHANGED)

    /**
     * The key of a media-button start. Read untyped and cast on every version: Media3 does the same with no handler
     * of its own, and the typed getter of Android 13 answers null for a value of another class instead of throwing,
     * which let such a start through to it.
     */
    @Suppress("DEPRECATION")
    private fun mediaButtonKeyEvent(intent: Intent): KeyEvent? =
        intent.extras?.get(Intent.EXTRA_KEY_EVENT) as KeyEvent?

    override fun onStartCommand(intent: Intent?, flags: Int, startId: Int): Int {
        lastStartId = startId
        if (intent != null) {
            // The service is exported, and the extras are whatever the sender put there: ones that cannot be read
            // (see [isAppController]) are dropped, here and for Media3, and the start is a plain one.
            val key = try {
                // Every value: from Android 13 each is read when asked for, and Media3 asks for others than this one.
                @Suppress("DEPRECATION")
                intent.extras?.let { extras -> for (name in extras.keySet()) extras.get(name) }
                mediaButtonKeyEvent(intent)
            } catch (_: Throwable) {
                // An Error too: a parcel made to nest without end runs the stack out while it is read.
                intent.replaceExtras(android.os.Bundle())
                null
            }
            val promotes = promotesForMediaButton(
                action = intent.action,
                keyCode = key?.keyCode,
                keyAction = key?.action,
                dismissed = intent.getBooleanExtra(MediaNotification.NOTIFICATION_DISMISSED_EVENT_KEY, false),
                sdkInt = Build.VERSION.SDK_INT,
            )
            if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.O) {
                if (promotes) enterForegroundForPlay() else answerForegroundStart()
            }
        }
        return super.onStartCommand(intent, flags, startId)
    }

    /**
     * Enters the foreground before Media3 handles a play press that started this service.
     *
     * From Android 15 audio focus goes only to an app on screen or running a foreground service.
     * Media3 enters the foreground once its notification sees the player buffering — a few hops
     * after the player asked for focus — so the first play from a cold process (the Quick Settings
     * tile, a headset) was refused and the music stopped at once. And a press that started the
     * service with `startForegroundService` and found no queue was never answered: Android killed
     * the app half a minute later. The notification already on Media3's id is reused, so a paused
     * card keeps its look; otherwise a plain one stands in until Media3 draws its own over it.
     */
    @RequiresApi(Build.VERSION_CODES.O)
    private fun enterForegroundForPlay() {
        val manager = getSystemService(NotificationManager::class.java) ?: return
        val posted = runCatching {
            manager.activeNotifications.firstOrNull { it.id == MEDIA_NOTIFICATION_ID }?.notification
        }.getOrNull()
        val notification = posted ?: placeholderNotification(manager)
        try {
            startMediaForeground(notification)
        } catch (refused: Exception) {
            // ForegroundServiceStartNotAllowedException and its relatives: Media3 carries on as
            // before this change.
            recordExternalMediaEvent("service", "foreground refused: ${refused.javaClass.simpleName}")
            return
        }
        if ((playbackPlayer?.mediaItemCount ?: 0) == 0) {
            promotionPending = true
            mainHandler.removeCallbacks(promotionWatch)
            mainHandler.postDelayed(promotionWatch, PROMOTION_WATCH_MS)
        }
    }

    /**
     * Enters the foreground and leaves it at once, for a start that plays nothing. Any app may start this exported
     * service with `startForegroundService`, and one that does not enter the foreground then is ended by Android some
     * seconds later, with the listener in the app. The intent does not say how it was sent, so every such start is
     * answered; a card that is up stays as it is. Not while Media3 or a play press holds the foreground: that is the
     * answer.
     */
    @RequiresApi(Build.VERSION_CODES.O)
    private fun answerForegroundStart() {
        if (promotionPending || inForeground()) return
        val manager = getSystemService(NotificationManager::class.java) ?: return
        val posted = runCatching {
            manager.activeNotifications.firstOrNull { it.id == MEDIA_NOTIFICATION_ID }?.notification
        }.getOrNull()
        try {
            startMediaForeground(posted ?: placeholderNotification(manager))
            stopForeground(if (posted == null) STOP_FOREGROUND_REMOVE else STOP_FOREGROUND_DETACH)
        } catch (_: Exception) {
            // An ordinary start from the background, which may not enter the foreground and need not.
        }
    }

    /**
     * Whether this service is in the foreground now. Asked of the system, which answers for an app's own services:
     * Media3's `isPlaybackOngoing` says only that it has been once, and stays so after the foreground is given back.
     */
    @Suppress("DEPRECATION")
    private fun inForeground(): Boolean = runCatching {
        getSystemService(ActivityManager::class.java)?.getRunningServices(Int.MAX_VALUE)
            ?.any { it.service.className == javaClass.name && it.foreground }
    }.getOrNull() == true

    @RequiresApi(Build.VERSION_CODES.O)
    private fun startMediaForeground(notification: Notification) {
        if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.Q) {
            startForeground(MEDIA_NOTIFICATION_ID, notification, ServiceInfo.FOREGROUND_SERVICE_TYPE_MEDIA_PLAYBACK)
        } else {
            startForeground(MEDIA_NOTIFICATION_ID, notification)
        }
    }

    /** Same channel and icon Media3's default notification uses, so nothing new appears in settings. */
    @RequiresApi(Build.VERSION_CODES.O)
    private fun placeholderNotification(manager: NotificationManager): Notification {
        if (manager.getNotificationChannel(MEDIA_CHANNEL_ID) == null) {
            manager.createNotificationChannel(
                NotificationChannel(
                    MEDIA_CHANNEL_ID,
                    getString(androidx.media3.session.R.string.default_notification_channel_name),
                    NotificationManager.IMPORTANCE_LOW,
                ),
            )
        }
        val title = PlaybackWidgetStateStore.read(this).title
        return Notification.Builder(this, MEDIA_CHANNEL_ID)
            .setSmallIcon(androidx.media3.session.R.drawable.media3_notification_small_icon)
            .setContentTitle(title.takeIf { it.isNotBlank() } ?: applicationInfo.loadLabel(packageManager))
            .setContentIntent(appLaunchPendingIntent())
            .setOngoing(true)
            .setShowWhen(false)
            .build()
    }

    /** The play press found nothing to play: give the foreground back and stop being started. */
    private fun exitPromotion() {
        if (!promotionPending) return
        promotionPending = false
        mainHandler.removeCallbacks(promotionWatch)
        PlaybackSessionState.clearStartPending()
        requestTileRedraw()
        stopForeground(STOP_FOREGROUND_REMOVE)
        stopStarted()
    }

    /**
     * Ends this service's started state, but not for a start Android delivered after the last one
     * seen here: a `startForegroundService` still waiting for its `onStartCommand` would otherwise
     * be torn down before it could enter the foreground, which Android answers with a crash. Bound
     * clients (the app's own controller) still keep the service alive.
     */
    private fun stopStarted() {
        if (lastStartId == 0) stopSelf() else stopSelfResult(lastStartId)
    }

    /**
     * While a play press holds the foreground for an empty player, Media3's updates are held back:
     * each one would see no queue yet and drop the foreground before the player asked for focus —
     * one comes from every button refresh while the saved queue is installed. The first update in
     * which Media3 itself asks for the foreground means its notification sees the queue playing;
     * from there on it owns the foreground again, the ten minutes it keeps after a pause included.
     */
    override fun onUpdateNotification(session: MediaSession, startInForegroundRequired: Boolean) {
        if (promotionPending) {
            if (!startInForegroundRequired) return
            promotionPending = false
            mainHandler.removeCallbacks(promotionWatch)
        }
        super.onUpdateNotification(session, startInForegroundRequired)
    }

    private fun publishTileState(player: Player) {
        val changed = PlaybackSessionState.publish(
            hasQueue = player.mediaItemCount > 0,
            showsPause = showPauseButton(
                playWhenReady = player.playWhenReady,
                playbackState = player.playbackState,
                pausePending = AndroidTransportFade.pausePending.value,
            ),
        )
        if (changed) requestTileRedraw()
    }

    /** Lets an open shade redraw the tile; it reads [PlaybackSessionState] when it listens. */
    private fun requestTileRedraw() {
        // The tile of a shade that is open now is told directly: the system's request below reaches only tiles
        // declared "active", and is kept for a system that binds this one that way.
        PlaybackSessionState.tileMayHaveChanged()
        try {
            TileService.requestListeningState(this, ComponentName(this, PlaybackTileService::class.java))
        } catch (_: RuntimeException) {
            // The tile is not added, or the system refused; it reads the state next time it shows.
        }
    }

    /**
     * Explicitly owns the media-notification body tap.
     *
     * Media3 can infer this for some manifest/task combinations, but that inference is not stable
     * across OEM System UI implementations. Supplying the launch PendingIntent makes the mini
     * player return to the existing LatentJam task everywhere and avoids a second activity.
     */
    private fun appLaunchPendingIntent(): PendingIntent? {
        val launchIntent = packageManager.getLaunchIntentForPackage(packageName) ?: return null
        launchIntent.addFlags(Intent.FLAG_ACTIVITY_CLEAR_TOP or Intent.FLAG_ACTIVITY_SINGLE_TOP)
        return PendingIntent.getActivity(
            this,
            MEDIA_NOTIFICATION_REQUEST_CODE,
            launchIntent,
            PendingIntent.FLAG_UPDATE_CURRENT or PendingIntent.FLAG_IMMUTABLE,
        )
    }

    private companion object {
        /** Queue edits the listener makes (not SMART's own appends, which go straight to the player). */
        val LISTENER_QUEUE_EDITS = setOf(
            AndroidQueueCommand.START, AndroidQueueCommand.RESTORE, AndroidQueueCommand.PLAY_NEXT,
            AndroidQueueCommand.APPEND, AndroidQueueCommand.MOVE,
        )
        const val BROWSE_ROOT_ID = "browse-root"
        const val BROWSE_COLLECTIONS_ID = "browse-collections"
        const val BROWSE_TRACKS_ID = "browse-tracks"

        const val MEDIA_NOTIFICATION_REQUEST_CODE = 4202

        /** Media3's DefaultMediaNotificationProvider id and channel, which this service uses. */
        const val MEDIA_NOTIFICATION_ID = 1001
        const val MEDIA_CHANNEL_ID = "default_channel_id"

        const val PROMOTION_WATCH_MS = 15_000L
        const val PROMOTION_RECHECK_MS = 5_000L
        const val EMPTY_SERVICE_CHECK_MS = 15_000L
    }
}

/**
 * The largest side of a cover handed to the media session: Media3's limit, but never above the platform's own.
 *
 * Media3 allows at least 320 dp whatever the system is configured for, and files the one cover bitmap under two
 * metadata keys. A system whose own limit is lower scales each oversized bitmap itself in `MediaSession.setMetadata`,
 * key by key; where the source does not survive that, the second key meets a recycled bitmap and the app closes on
 * the first track with "cannot use a recycled source in createBitmap" (issue #37, a custom Android 15/16 build). A
 * cover within the platform's limit is never scaled by it.
 */
internal fun sessionCoverLimit(media3Limit: Int, platformLimit: Int): Int =
    if (platformLimit > 0) minOf(media3Limit, platformLimit) else media3Limit

/**
 * What the platform scales a session bitmap down to (`config_mediaMetadataBitmapMaxSize`, read as MediaSession reads
 * it: through the service's own resources), or 0 when the system does not say.
 */
private fun platformSessionBitmapLimit(context: android.content.Context): Int = try {
    val id = android.content.res.Resources.getSystem().getIdentifier("config_mediaMetadataBitmapMaxSize", "dimen", "android")
    if (id == 0) 0 else context.resources.getDimensionPixelSize(id)
} catch (_: RuntimeException) {
    0
}
