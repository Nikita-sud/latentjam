/*
 * Copyright (c) 2026 LatentJam Project
 * SPDX-License-Identifier: Apache-2.0
 */
package io.github.nikitasud.latentjam.app

import io.github.nikitasud.latentjam.library.AlbumSort
import io.github.nikitasud.latentjam.library.FolderSort
import io.github.nikitasud.latentjam.library.IosPrivateFiles
import io.github.nikitasud.latentjam.library.SongSort
import io.github.nikitasud.latentjam.playback.sanitizeCrossfadeSeconds
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.flow.MutableStateFlow
import kotlinx.coroutines.flow.StateFlow
import kotlinx.coroutines.flow.asStateFlow
import kotlinx.coroutines.withContext
import org.koin.core.module.Module
import org.koin.dsl.module
import platform.Foundation.NSNumber
import platform.Foundation.NSUserDefaults

internal actual val notificationFavoriteAvailable: Boolean = false

/** iOS gives apps no way to draw over the lock screen; Now Playing there is the system's. */
internal actual val lockScreenPlayerAvailable: Boolean = false

internal class IosAppSettings : AppSettings {

    private val defaults = NSUserDefaults.standardUserDefaults
    private val loudness = payloadFile(KEY_TRACK_LOUDNESS)
    private val genres = payloadFile(KEY_TRACK_GENRES)
    private val resumeQueue = IosLongText(
        name = KEY_RESUME_QUEUE_STATE,
        files = IosPrivateFiles.payloads(),
        readShort = { defaults.objectForKey(KEY_RESUME_QUEUE_STATE) as? String },
        writeShort = { text ->
            if (text == null) defaults.removeObjectForKey(KEY_RESUME_QUEUE_STATE) else defaults.setObject(text, KEY_RESUME_QUEUE_STATE)
        },
    )

    private fun payloadFile(key: String) = IosPayloadFile(
        name = key,
        files = IosPrivateFiles.payloads(),
        readLegacy = { defaults.objectForKey(key) as? String },
        removeLegacy = { defaults.removeObjectForKey(key) },
    )
    private val mutableTheme = MutableStateFlow(
        defaults.stringForKey(KEY_THEME)
            ?.let { stored -> ThemeMode.entries.firstOrNull { it.name == stored } }
            ?: ThemeMode.SYSTEM,
    )
    override val themeMode: StateFlow<ThemeMode> = mutableTheme.asStateFlow()
    private val mutablePageLayout = MutableStateFlow(
        pageLayoutFromPersisted(defaults.objectForKey(KEY_PAGE_LAYOUT) as? String),
    )
    override val pageLayout: StateFlow<PageLayout> = mutablePageLayout.asStateFlow()
    private val mutableStartPage = MutableStateFlow(
        mutablePageLayout.value.resolveStartPage(startPageFromPersisted(defaults.stringForKey(KEY_START_PAGE))),
    )
    override val startPage: StateFlow<StartPage> = mutableStartPage.asStateFlow()
    private val mutableTrackColorMode = MutableStateFlow(
        trackColorModeFromPersisted(defaults.stringForKey(KEY_TRACK_COLOR_MODE)),
    )
    override val trackColorMode: StateFlow<TrackColorMode> = mutableTrackColorMode.asStateFlow()
    private val mutableAppearance = MutableStateFlow(decodeAppearance(defaults.stringForKey(KEY_APPEARANCE)))
    override val appearance: StateFlow<Appearance> = mutableAppearance.asStateFlow()
    private val mutablePageHeaderStyle = MutableStateFlow(
        pageHeaderStyleFromPersisted(defaults.stringForKey(KEY_PAGE_HEADER_STYLE)),
    )
    override val pageHeaderStyle: StateFlow<PageHeaderStyle> = mutablePageHeaderStyle.asStateFlow()
    private val mutableSmartQueueLength = MutableStateFlow(readSmartQueueLength())
    override val smartQueueLength: StateFlow<Int> = mutableSmartQueueLength.asStateFlow()
    private val mutableArtistVariety = MutableStateFlow(
        artistVarietyFromPersisted((defaults.objectForKey(KEY_ARTIST_VARIETY) as? NSNumber)?.intValue),
    )
    override val artistVariety: StateFlow<Int> = mutableArtistVariety.asStateFlow()
    private val mutableIncludeNoveltyMixes = MutableStateFlow(readNoveltyMixPreference())
    override val includeNoveltyMixes: StateFlow<Boolean> = mutableIncludeNoveltyMixes.asStateFlow()
    private val mutableLearnFromHabits = MutableStateFlow(
        (defaults.objectForKey(KEY_LEARN_FROM_HABITS) as? NSNumber)?.boolValue ?: DEFAULT_LEARN_FROM_HABITS,
    )
    override val learnFromHabits: StateFlow<Boolean> = mutableLearnFromHabits.asStateFlow()
    private val mutableSmartEnabled = MutableStateFlow(
        (defaults.objectForKey(KEY_SMART_ENABLED) as? NSNumber)?.boolValue ?: DEFAULT_SMART_ENABLED,
    )
    override val smartEnabled: StateFlow<Boolean> = mutableSmartEnabled.asStateFlow()
    private val mutableUseFavourites = MutableStateFlow(
        (defaults.objectForKey(KEY_USE_FAVOURITES) as? NSNumber)?.boolValue ?: DEFAULT_USE_FAVOURITES,
    )
    override val useFavourites: StateFlow<Boolean> = mutableUseFavourites.asStateFlow()
    private val mutableSmartRanker = MutableStateFlow(
        (defaults.objectForKey(KEY_SMART_RANKER) as? NSNumber)?.boolValue ?: DEFAULT_SMART_RANKER,
    )
    override val smartRanker: StateFlow<Boolean> = mutableSmartRanker.asStateFlow()
    private val mutableNormalizeVolume = MutableStateFlow(
        normalizeVolumePreferenceFromPersisted(
            (defaults.objectForKey(KEY_NORMALIZE_VOLUME) as? NSNumber)?.boolValue,
        ),
    )
    override val normalizeVolume: StateFlow<Boolean> = mutableNormalizeVolume.asStateFlow()
    private val mutableCrossfadeSeconds = MutableStateFlow(
        sanitizeCrossfadeSeconds(
            (defaults.objectForKey(KEY_CROSSFADE_SECONDS) as? NSNumber)?.intValue ?: 0,
        ),
    )
    override val crossfadeSeconds: StateFlow<Int> = mutableCrossfadeSeconds.asStateFlow()
    private val mutableAdaptiveCrossfade = MutableStateFlow(
        (defaults.objectForKey(KEY_ADAPTIVE_CROSSFADE) as? NSNumber)?.boolValue ?: DEFAULT_ADAPTIVE_CROSSFADE,
    )
    override val adaptiveCrossfade: StateFlow<Boolean> = mutableAdaptiveCrossfade.asStateFlow()

    private val mutableRelativePlaylistPaths = MutableStateFlow(
        relativePlaylistPathsPreferenceFromPersisted(
            (defaults.objectForKey(KEY_RELATIVE_PLAYLIST_PATHS) as? NSNumber)?.boolValue,
        ),
    )
    override val relativePlaylistPaths: StateFlow<Boolean> = mutableRelativePlaylistPaths.asStateFlow()
    private val mutableSongSort = MutableStateFlow(
        songSortFromPersisted(defaults.objectForKey(KEY_SONG_SORT) as? String),
    )
    override val songSort: StateFlow<SortChoice<SongSort>> = mutableSongSort.asStateFlow()
    private val mutableAlbumSort = MutableStateFlow(
        albumSortFromPersisted(defaults.objectForKey(KEY_ALBUM_SORT) as? String),
    )
    override val albumSort: StateFlow<SortChoice<AlbumSort>> = mutableAlbumSort.asStateFlow()
    private val mutableGroupSortOrders = MutableStateFlow(groupSortOrdersFromPersisted(defaults.objectForKey(KEY_GROUP_SORT) as? String))
    override val groupSortOrders: StateFlow<GroupSortOrders> = mutableGroupSortOrders.asStateFlow()
    private val mutableFolderSort = MutableStateFlow(folderSortFromPersisted(defaults.objectForKey(KEY_FOLDER_SORT) as? String))
    override val folderSort: StateFlow<SortChoice<FolderSort>> = mutableFolderSort.asStateFlow()
    private val mutableArtistAlbumSort = MutableStateFlow(
        artistAlbumSortFromPersisted(defaults.objectForKey(KEY_ARTIST_ALBUM_SORT) as? String),
    )
    override val artistAlbumSort: StateFlow<SortChoice<AlbumSort>> = mutableArtistAlbumSort.asStateFlow()
    private val mutableFolderView = MutableStateFlow(
        folderViewFromPersisted(defaults.objectForKey(KEY_FOLDER_VIEW) as? String),
    )
    override val folderView: StateFlow<FolderView> = mutableFolderView.asStateFlow()
    private val mutableGenreViews = MutableStateFlow(
        GenreViews.fromPersisted(defaults.objectForKey(KEY_GENRE_VIEWS) as? String),
    )
    override val genreViews: StateFlow<GenreViews> = mutableGenreViews.asStateFlow()
    private val mutableAlbumFolders = MutableStateFlow(
        AlbumFolders.decode(defaults.objectForKey(KEY_ALBUM_FOLDERS) as? String),
    )
    override val albumFolders: StateFlow<Set<String>> = mutableAlbumFolders.asStateFlow()
    private val mutableCustomEqualizerPresets = MutableStateFlow(
        CustomEqualizerPresets.decode(defaults.objectForKey(KEY_CUSTOM_EQUALIZER_PRESETS) as? String),
    )
    override val customEqualizerPresets: StateFlow<List<CustomEqualizerPreset>> = mutableCustomEqualizerPresets.asStateFlow()

    private val mutablePlaylistSortOrders = MutableStateFlow(
        playlistSortOrdersFromPersisted(defaults.objectForKey(KEY_PLAYLIST_SORT_ORDERS) as? String),
    )
    override val playlistSortOrders: StateFlow<PlaylistSortOrders> = mutablePlaylistSortOrders.asStateFlow()
    private val mutableSaveListeningHistory = MutableStateFlow(readRecordingPreference(KEY_SAVE_HISTORY))
    override val saveListeningHistory: StateFlow<Boolean> = mutableSaveListeningHistory.asStateFlow()
    private val mutableRememberSearches = MutableStateFlow(readRecordingPreference(KEY_REMEMBER_SEARCHES))
    override val rememberSearches: StateFlow<Boolean> = mutableRememberSearches.asStateFlow()
    private val mutableResumePlayback = MutableStateFlow(readResumePlayback())
    override val resumePlayback: StateFlow<ResumePlayback?> = mutableResumePlayback.asStateFlow()

    override fun setThemeMode(mode: ThemeMode) {
        defaults.setObject(mode.name, KEY_THEME)
        mutableTheme.value = mode
    }

    override fun setStartPage(page: StartPage) {
        if (page !in mutablePageLayout.value.visiblePages) return
        defaults.setObject(page.persistedValue, KEY_START_PAGE)
        mutableStartPage.value = page
    }

    override fun setPageLayout(layout: PageLayout) {
        val normalized = layout.normalized()
        val startPage = normalized.resolveStartPage(mutableStartPage.value)
        defaults.setObject(encodePageLayout(normalized), KEY_PAGE_LAYOUT)
        defaults.setObject(startPage.persistedValue, KEY_START_PAGE)
        mutablePageLayout.value = normalized
        mutableStartPage.value = startPage
    }

    override fun setTrackColorMode(mode: TrackColorMode) {
        defaults.setObject(mode.persistedValue, KEY_TRACK_COLOR_MODE)
        mutableTrackColorMode.value = mode
    }

    override fun setAppearance(appearance: Appearance) {
        defaults.setObject(encodeAppearance(appearance), KEY_APPEARANCE)
        mutableAppearance.value = appearance
    }

    override fun setPageHeaderStyle(style: PageHeaderStyle) {
        defaults.setObject(style.persistedValue, KEY_PAGE_HEADER_STYLE)
        mutablePageHeaderStyle.value = style
    }

    override fun setSmartQueueLength(length: Int) {
        val sanitized = sanitizeSmartQueueLength(length)
        defaults.setInteger(sanitized.toLong(), KEY_SMART_QUEUE_LENGTH)
        mutableSmartQueueLength.value = sanitized
    }

    override fun setIncludeNoveltyMixes(enabled: Boolean) {
        defaults.setBool(enabled, KEY_INCLUDE_NOVELTY_MIXES)
        mutableIncludeNoveltyMixes.value = enabled
    }

    override fun setLearnFromHabits(enabled: Boolean) {
        defaults.setBool(enabled, KEY_LEARN_FROM_HABITS)
        mutableLearnFromHabits.value = enabled
    }

    override fun setSmartEnabled(enabled: Boolean) {
        defaults.setBool(enabled, KEY_SMART_ENABLED)
        mutableSmartEnabled.value = enabled
    }

    override fun setUseFavourites(enabled: Boolean) {
        defaults.setBool(enabled, KEY_USE_FAVOURITES)
        mutableUseFavourites.value = enabled
    }

    override fun setSmartRanker(enabled: Boolean) {
        defaults.setBool(enabled, KEY_SMART_RANKER)
        mutableSmartRanker.value = enabled
    }

    override fun setNormalizeVolume(enabled: Boolean) {
        defaults.setBool(enabled, KEY_NORMALIZE_VOLUME)
        mutableNormalizeVolume.value = enabled
    }

    override fun setCrossfadeSeconds(seconds: Int) {
        val sanitized = sanitizeCrossfadeSeconds(seconds)
        defaults.setInteger(sanitized.toLong(), KEY_CROSSFADE_SECONDS)
        mutableCrossfadeSeconds.value = sanitized
    }

    override fun setAdaptiveCrossfade(enabled: Boolean) {
        defaults.setBool(enabled, KEY_ADAPTIVE_CROSSFADE)
        mutableAdaptiveCrossfade.value = enabled
    }

    override fun setRelativePlaylistPaths(enabled: Boolean) {
        defaults.setBool(enabled, KEY_RELATIVE_PLAYLIST_PATHS)
        mutableRelativePlaylistPaths.value = enabled
    }

    override fun setArtistVariety(level: Int) {
        val sanitized = sanitizeArtistVariety(level)
        defaults.setInteger(sanitized.toLong(), KEY_ARTIST_VARIETY)
        mutableArtistVariety.value = sanitized
    }

    override fun setSongSort(choice: SortChoice<SongSort>) {
        defaults.setObject(encodeSortChoice(choice), KEY_SONG_SORT)
        mutableSongSort.value = choice
    }

    override fun setAlbumSort(choice: SortChoice<AlbumSort>) {
        defaults.setObject(encodeSortChoice(choice), KEY_ALBUM_SORT)
        mutableAlbumSort.value = choice
    }

    override fun setFolderSort(choice: SortChoice<FolderSort>) {
        defaults.setObject(encodeSortChoice(choice), KEY_FOLDER_SORT)
        mutableFolderSort.value = choice
    }

    override fun setGroupSortOrders(orders: GroupSortOrders) {
        defaults.setObject(encodeGroupSortOrders(orders), KEY_GROUP_SORT)
        mutableGroupSortOrders.value = orders
    }

    override fun setArtistAlbumSort(choice: SortChoice<AlbumSort>) {
        if (choice.sort !in ARTIST_ALBUM_SORTS) return
        defaults.setObject(encodeSortChoice(choice), KEY_ARTIST_ALBUM_SORT)
        mutableArtistAlbumSort.value = choice
    }

    override fun setFolderView(view: FolderView) {
        defaults.setObject(view.name, KEY_FOLDER_VIEW)
        mutableFolderView.value = view
    }

    override fun setGenreViews(views: GenreViews) {
        defaults.setObject(views.persisted(), KEY_GENRE_VIEWS)
        mutableGenreViews.value = views
    }

    override fun setAlbumFolders(folders: Set<String>) {
        // What is shown is what is kept: a set past the stored size loses the same folders in both.
        val stored = AlbumFolders.encode(folders)
        defaults.setObject(stored, KEY_ALBUM_FOLDERS)
        mutableAlbumFolders.value = AlbumFolders.decode(stored)
    }

    override fun setCustomEqualizerPresets(presets: List<CustomEqualizerPreset>) {
        // What is shown is what is kept: the stored text read back, so both follow the same rules.
        val stored = CustomEqualizerPresets.encode(presets)
        defaults.setObject(stored, KEY_CUSTOM_EQUALIZER_PRESETS)
        mutableCustomEqualizerPresets.value = CustomEqualizerPresets.decode(stored)
    }

    override fun setPlaylistSortOrders(orders: PlaylistSortOrders) {
        defaults.setObject(encodePlaylistSortOrders(orders), KEY_PLAYLIST_SORT_ORDERS)
        mutablePlaylistSortOrders.value = orders
    }

    override fun readTrackLoudnessPayload(): String? = loudness.read()

    override fun writeTrackLoudnessPayload(payload: String) = loudness.write(payload)

    override fun readTrackGenresPayload(): String? = genres.read()

    override fun writeTrackGenresPayload(payload: String) = genres.write(payload)

    override fun readAudioCarryOversPayload(): String? =
        defaults.objectForKey(KEY_AUDIO_CARRY_OVERS) as? String

    override fun writeAudioCarryOversPayload(payload: String) {
        defaults.setObject(payload, KEY_AUDIO_CARRY_OVERS)
    }

    override fun readDuplicateDismissalsPayload(): String? =
        defaults.objectForKey(KEY_DUPLICATE_DISMISSALS) as? String

    override fun writeDuplicateDismissalsPayload(payload: String) {
        defaults.setObject(payload, KEY_DUPLICATE_DISMISSALS)
    }

    override fun readDuplicateMergesPayload(): String? =
        defaults.objectForKey(KEY_DUPLICATE_MERGES) as? String

    override fun writeDuplicateMergesPayload(payload: String) {
        defaults.setObject(payload, KEY_DUPLICATE_MERGES)
    }

    override fun readListenCheckpointPayload(): String? =
        defaults.objectForKey(KEY_LISTEN_CHECKPOINT) as? String

    override fun writeListenCheckpointPayload(payload: String?) {
        if (payload == null) defaults.removeObjectForKey(KEY_LISTEN_CHECKPOINT) else defaults.setObject(payload, KEY_LISTEN_CHECKPOINT)
    }

    // A string, like the payloads above: NSUserDefaults' integer accessors are platform-width.
    override fun readMapRebuildRequestedAtMs(): Long =
        (defaults.objectForKey(KEY_MAP_REBUILD_REQUESTED_AT) as? String)?.toLongOrNull() ?: 0L

    override fun writeMapRebuildRequestedAtMs(epochMs: Long) {
        defaults.setObject(epochMs.toString(), KEY_MAP_REBUILD_REQUESTED_AT)
    }

    override suspend fun setSaveListeningHistory(enabled: Boolean): Result<Unit> =
        persistRecordingPreference(KEY_SAVE_HISTORY, enabled, mutableSaveListeningHistory)

    override suspend fun setRememberSearches(enabled: Boolean): Result<Unit> =
        persistRecordingPreference(KEY_REMEMBER_SEARCHES, enabled, mutableRememberSearches)

    /** Missing or type-corrupt values use the default; valid integers migrate to the nearest size. */
    private fun readSmartQueueLength(): Int {
        val stored = (defaults.objectForKey(KEY_SMART_QUEUE_LENGTH) as? NSNumber)
            ?.longLongValue
            ?.takeIf { it in Int.MIN_VALUE.toLong()..Int.MAX_VALUE.toLong() }
            ?.toInt()
        return smartQueueLengthFromPersisted(stored)
    }

    private fun readNoveltyMixPreference(): Boolean = noveltyMixPreferenceFromPersisted(
        (defaults.objectForKey(KEY_INCLUDE_NOVELTY_MIXES) as? NSNumber)?.boolValue,
    )

    /** Missing or type-corrupt values keep the migration-safe historical default. */
    private fun readRecordingPreference(key: String): Boolean = recordingPreferenceFromPersisted(
        (defaults.objectForKey(key) as? NSNumber)?.boolValue,
    )

    private fun readResumePlayback(): ResumePlayback? {
        val trackId = defaults.objectForKey(KEY_RESUME_TRACK) as? String ?: return null
        val mode = defaults.objectForKey(KEY_RESUME_MODE) as? String ?: return null
        val position = (defaults.objectForKey(KEY_RESUME_POSITION) as? NSNumber)?.longLongValue ?: 0L
        val encodedQueueState = resumeQueue.read()
        val queueState = encodedQueueState?.let(::decodeResumeQueueState)
        val legacyQueueIds = if (encodedQueueState == null) {
            (defaults.objectForKey(KEY_RESUME_QUEUE) as? String)
                ?.split(',')
                ?.filter { it.isNotEmpty() }
                .orEmpty()
        } else {
            emptyList()
        }
        return ResumePlayback(
            trackId = trackId,
            shuffleMode = mode,
            positionMs = position,
            // Absent on sessions saved before queue sources existed; null simply hides the label.
            sourceKind = defaults.objectForKey(KEY_RESUME_SOURCE_KIND) as? String,
            sourceName = defaults.objectForKey(KEY_RESUME_SOURCE_NAME) as? String,
            sourceReference = defaults.objectForKey(KEY_RESUME_SOURCE_REFERENCE) as? String,
            queueTrackIds = queueState?.queueTrackIds ?: legacyQueueIds,
            queueIndex = queueState?.queueIndex ?: -1,
            sourceQueueTrackIds = queueState?.sourceQueueTrackIds.orEmpty(),
            sourceQueuePersisted = queueState?.sourceQueuePersisted ?: false,
            smartContinuationIds = queueState?.smartContinuationIds.orEmpty(),
            smartPlanPositions = queueState?.smartPlanPositions.orEmpty(),
        )
    }

    override fun setResumePlayback(state: ResumePlayback?) {
        val previous = mutableResumePlayback.value
        if (state != null && previous?.sameSessionExceptPosition(state) == true) {
            defaults.setInteger(state.positionMs, KEY_RESUME_POSITION)
            mutableResumePlayback.value = state
            return
        }
        if (state == null) {
            defaults.removeObjectForKey(KEY_RESUME_TRACK)
            defaults.removeObjectForKey(KEY_RESUME_MODE)
            defaults.removeObjectForKey(KEY_RESUME_POSITION)
            defaults.removeObjectForKey(KEY_RESUME_SOURCE_KIND)
            defaults.removeObjectForKey(KEY_RESUME_SOURCE_NAME)
            defaults.removeObjectForKey(KEY_RESUME_SOURCE_REFERENCE)
            resumeQueue.write(null)
            defaults.removeObjectForKey(KEY_RESUME_QUEUE)
        } else {
            defaults.setObject(state.trackId, KEY_RESUME_TRACK)
            defaults.setObject(state.shuffleMode, KEY_RESUME_MODE)
            defaults.setInteger(state.positionMs, KEY_RESUME_POSITION)
            if (state.sourceKind == null) {
                defaults.removeObjectForKey(KEY_RESUME_SOURCE_KIND)
            } else {
                defaults.setObject(state.sourceKind, KEY_RESUME_SOURCE_KIND)
            }
            if (state.sourceName == null) {
                defaults.removeObjectForKey(KEY_RESUME_SOURCE_NAME)
            } else {
                defaults.setObject(state.sourceName, KEY_RESUME_SOURCE_NAME)
            }
            if (state.sourceReference == null) {
                defaults.removeObjectForKey(KEY_RESUME_SOURCE_REFERENCE)
            } else {
                defaults.setObject(state.sourceReference, KEY_RESUME_SOURCE_REFERENCE)
            }
            // One versioned value keeps live/source queue state paired and length-prefixes opaque
            // ids, including imported paths containing commas or delimiter characters.
            defaults.removeObjectForKey(KEY_RESUME_QUEUE)
            if (state.queueTrackIds.isEmpty()) {
                resumeQueue.write(null)
            } else {
                resumeQueue.write(
                    encodeResumeQueueState(
                        ResumeQueueState(
                            queueTrackIds = state.queueTrackIds,
                            sourceQueueTrackIds = state.sourceQueueTrackIds,
                            queueIndex = state.queueIndex,
                            sourceQueuePersisted = state.sourceQueuePersisted,
                            smartContinuationIds = state.smartContinuationIds,
                            smartPlanPositions = state.smartPlanPositions,
                        ),
                    ),
                )
            }
        }
        mutableResumePlayback.value = state
    }

    private suspend fun persistRecordingPreference(
        key: String,
        enabled: Boolean,
        state: MutableStateFlow<Boolean>,
    ): Result<Unit> = withContext(Dispatchers.Default) {
        val previous = state.value
        runCatching {
            defaults.setBool(enabled, key)
            check(defaults.synchronize()) { "Could not persist privacy preference" }
            state.value = enabled
        }.onFailure {
            // Keep the durable value and the observable flow aligned if the flush was rejected.
            defaults.setBool(previous, key)
            defaults.synchronize()
        }
    }

    private companion object {
        const val KEY_THEME = "theme_mode"
        const val KEY_START_PAGE = "start_page"
        const val KEY_PAGE_LAYOUT = "page_layout_v1"
        const val KEY_TRACK_COLOR_MODE = "track_color_mode"
        const val KEY_PAGE_HEADER_STYLE = "page_header_style"
        const val KEY_APPEARANCE = "appearance_v1"
        const val KEY_SMART_QUEUE_LENGTH = "smart_queue_length"
        const val KEY_INCLUDE_NOVELTY_MIXES = "include_novelty_mixes"
        const val KEY_LEARN_FROM_HABITS = "learn_from_habits_l1"
        const val KEY_SMART_ENABLED = "smart_enabled"
        const val KEY_USE_FAVOURITES = "smart_use_favourites"
        const val KEY_SMART_RANKER = "smart_ranker"
        const val KEY_SAVE_HISTORY = "save_listening_history"
        const val KEY_REMEMBER_SEARCHES = "remember_searches"
        const val KEY_RESUME_TRACK = "resume_track_id"
        const val KEY_RESUME_MODE = "resume_shuffle_mode"
        const val KEY_RESUME_POSITION = "resume_position_ms"
        const val KEY_RESUME_SOURCE_KIND = "resume_source_kind"
        const val KEY_RESUME_SOURCE_NAME = "resume_source_name"
        const val KEY_NORMALIZE_VOLUME = "normalize_volume"
        const val KEY_CROSSFADE_SECONDS = "crossfade_seconds"
        const val KEY_ADAPTIVE_CROSSFADE = "adaptive_crossfade"
        const val KEY_RELATIVE_PLAYLIST_PATHS = "relative_playlist_paths"
        const val KEY_ARTIST_VARIETY = "artist_variety"
        const val KEY_SONG_SORT = "song_sort"
        const val KEY_ALBUM_SORT = "album_sort"
        const val KEY_GROUP_SORT = "group_sort_orders"
        const val KEY_FOLDER_SORT = "folder_sort"
        const val KEY_ARTIST_ALBUM_SORT = "artist_album_sort"
        const val KEY_FOLDER_VIEW = "folder_view"
        const val KEY_GENRE_VIEWS = "genre_views"
        const val KEY_ALBUM_FOLDERS = "album_folders"
        const val KEY_CUSTOM_EQUALIZER_PRESETS = "custom_equalizer_presets"
        const val KEY_PLAYLIST_SORT_ORDERS = "playlist_sort_orders"
        const val KEY_TRACK_LOUDNESS = "track_loudness_v1"
        const val KEY_TRACK_GENRES = "track_genres_v1"
        const val KEY_AUDIO_CARRY_OVERS = "audio_carry_overs"
        const val KEY_DUPLICATE_DISMISSALS = "duplicate_dismissals_v1"
        const val KEY_DUPLICATE_MERGES = "duplicate_merges_v1"
        const val KEY_LISTEN_CHECKPOINT = "listen_in_progress"
        const val KEY_MAP_REBUILD_REQUESTED_AT = "map_rebuild_requested_at_ms"
        const val KEY_RESUME_SOURCE_REFERENCE = "resume_source_reference"
        const val KEY_RESUME_QUEUE_STATE = "resume_queue_state_v2"
        /** Read-only migration key used by builds before collision-safe queue state. */
        const val KEY_RESUME_QUEUE = "resume_queue_track_ids"
    }
}

actual fun appSettingsModule(): Module = module {
    single<AppSettings> { IosAppSettings() }
}
