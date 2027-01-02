/*
 * Copyright (c) 2026 LatentJam Project
 * SPDX-License-Identifier: Apache-2.0
 */
package io.github.nikitasud.latentjam.app

import io.github.nikitasud.latentjam.smart.associateById
import androidx.compose.animation.AnimatedContent
import androidx.compose.animation.core.tween
import androidx.compose.foundation.clickable
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.FlowRow
import androidx.compose.foundation.layout.PaddingValues
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.height
import androidx.compose.foundation.layout.heightIn
import androidx.compose.foundation.layout.imePadding
import androidx.compose.foundation.layout.navigationBarsPadding
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.layout.statusBarsPadding
import androidx.compose.foundation.lazy.LazyColumn
import androidx.compose.foundation.lazy.rememberLazyListState
import androidx.compose.foundation.lazy.items
import androidx.compose.foundation.lazy.itemsIndexed
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.foundation.text.BasicTextField
import androidx.compose.foundation.text.KeyboardActions
import androidx.compose.foundation.text.KeyboardOptions
import androidx.compose.material.icons.Icons
import androidx.compose.material.icons.rounded.Close
import androidx.compose.material.icons.rounded.History
import androidx.compose.material3.Icon
import androidx.compose.material3.IconButton
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.Surface
import androidx.compose.material3.Text
import androidx.compose.material3.TextButton
import androidx.compose.runtime.Composable
import androidx.compose.runtime.DisposableEffect
import androidx.compose.runtime.getValue
import androidx.compose.runtime.setValue
import androidx.compose.runtime.withFrameNanos
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.runtime.collectAsState
import androidx.compose.runtime.mutableIntStateOf
import androidx.compose.runtime.mutableLongStateOf
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.rememberCoroutineScope
import androidx.compose.runtime.saveable.rememberSaveable
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.geometry.Rect
import androidx.compose.ui.focus.FocusRequester
import androidx.compose.ui.focus.focusRequester
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.graphics.SolidColor
import androidx.compose.ui.graphics.graphicsLayer
import androidx.compose.ui.platform.LocalSoftwareKeyboardController
import androidx.compose.ui.platform.LocalFocusManager
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.text.TextRange
import androidx.compose.ui.text.input.TextFieldValue
import androidx.compose.ui.text.input.ImeAction
import androidx.compose.ui.text.style.TextAlign
import androidx.compose.ui.unit.Dp
import androidx.compose.ui.unit.dp
import androidx.compose.ui.unit.sp
import io.github.nikitasud.latentjam.app.generated.resources.Res
import io.github.nikitasud.latentjam.app.generated.resources.action_clear
import io.github.nikitasud.latentjam.app.generated.resources.cd_clear_query
import io.github.nikitasud.latentjam.app.generated.resources.cd_forget_search
import io.github.nikitasud.latentjam.app.generated.resources.count_tracks
import io.github.nikitasud.latentjam.app.generated.resources.search_hint_count
import io.github.nikitasud.latentjam.app.generated.resources.search_no_matches
import io.github.nikitasud.latentjam.app.generated.resources.search_by_text
import io.github.nikitasud.latentjam.app.generated.resources.search_by_sound
import io.github.nikitasud.latentjam.app.generated.resources.search_sound_placeholder
import io.github.nikitasud.latentjam.app.generated.resources.search_sound_failed
import io.github.nikitasud.latentjam.app.generated.resources.action_retry
import io.github.nikitasud.latentjam.app.generated.resources.search_sound_hint
import io.github.nikitasud.latentjam.app.generated.resources.search_sound_unavailable
import io.github.nikitasud.latentjam.app.generated.resources.search_placeholder
import io.github.nikitasud.latentjam.app.generated.resources.search_recent_title
import io.github.nikitasud.latentjam.history.TrackStats
import io.github.nikitasud.latentjam.history.epochMillis
import io.github.nikitasud.latentjam.smart.EngineState
import io.github.nikitasud.latentjam.smart.ScoredTrack
import io.github.nikitasud.latentjam.smart.TrackDescriptor
import io.github.nikitasud.latentjam.smart.TrackId
import io.github.nikitasud.latentjam.smart.idList
import io.github.nikitasud.latentjam.smart.text.SearchFold
import kotlin.math.pow
import kotlin.time.TimeSource
import kotlinx.coroutines.CancellationException
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.currentCoroutineContext
import kotlinx.coroutines.delay
import kotlinx.coroutines.ensureActive
import kotlinx.coroutines.flow.Flow
import kotlinx.coroutines.flow.collectLatest
import kotlinx.coroutines.flow.first
import kotlinx.coroutines.flow.map
import kotlinx.coroutines.launch
import kotlinx.coroutines.withContext
import org.jetbrains.compose.resources.pluralStringResource
import org.jetbrains.compose.resources.stringResource

/**
 * Full-screen library search: auto-focused field, live filtering over
 * title / artist / album, results playable in place (the result list becomes
 * the queue).
 *
 * With an empty field it shows what you searched for before, so returning to
 * search offers a way back into a previous thread instead of a blank page.
 * Each entry can be dismissed individually — a history you can't prune stops
 * being useful.
 */
@Composable
internal fun SearchScreen(
    songs: List<TrackDescriptor>,
    /** The library as last scanned: [songs] were made from it, or from the one before. */
    library: AutomaticIndexingRequest?,
    /** [songs] is empty because the library is still being read, not because it holds none. */
    songsOnTheirWay: Boolean = false,
    currentTrackId: TrackId?,
    accent: TrackAccent? = null,
    active: Boolean = true,
    readyForInput: Boolean = true,
    /** Take focus (and the keyboard) once ready; false when returning to a search left without it. */
    focusOnReady: Boolean = true,
    openProgress: () -> Float = { 1f },
    buttonBounds: Rect? = null,
    /** Whether the player is audibly running; animates the current row's badge. */
    currentTrackPlaying: Boolean = false,
    selectedTrackIds: Set<TrackId> = emptySet(),
    /** What the selection's contextual bar offers; the same object drives the bottom action bar. */
    selectionCommands: SelectionCommands,
    onToggleSelection: (TrackDescriptor) -> Unit = {},
    onStartSelection: (TrackDescriptor) -> Unit = {},
    onClearSelection: () -> Unit = {},
    /** The results on screen, told each time they settle: a selection is taken in their order. */
    onResultsShown: (List<TrackDescriptor>) -> Unit = {},
    onPlay: (queue: List<TrackDescriptor>, index: Int) -> Unit,
    onTrackMenu: (TrackDescriptor) -> Unit,
    onClose: () -> Unit,
    /** Room at the foot of the results for the mini-player floating over this screen. */
    bottomInset: Dp = 0.dp,
) {
    // The same long-press promise as every other track list: back leaves selection first.
    val selectionMode = selectedTrackIds.isNotEmpty()

    val scope = rememberCoroutineScope()
    // Search lives inside the browse stack, which leaves composition during the player morph.
    // Save the text alongside its result-list scroll position so returning never becomes a new
    // search session merely because the listener checked Now Playing.
    // Keep the caret too: the contextual selection bar temporarily removes the editor.
    var queryField by rememberSaveable(stateSaver = TextFieldValue.Saver) {
        mutableStateOf(TextFieldValue(""))
    }
    val query = queryField.text
    val smartEnabled by AppGraph.settings.smartEnabled.collectAsState()
    // Start during the opening animation, before the field takes focus. The effect is
    // cancelled if Search closes, is covered by the player or SMART is switched off.
    LaunchedEffect(active, smartEnabled) {
        if (!active || !smartEnabled) return@LaunchedEffect
        val engine = AppGraph.engine
        engine.state.first { it is EngineState.Ready }
        engine.warmSearch()
    }
    val canSearchSound = smartEnabled && AppGraph.engine.supportsSoundSearch
    var preferSound by rememberSaveable { mutableStateOf(false) }
    val bySound = canSearchSound && preferSound
    val engineState = if (bySound) AppGraph.engine.state.collectAsState().value else null
    val soundReady = ((engineState as? EngineState.Ready)?.indexedCount ?: 0) > 0
    // What was analysed is still being read: nothing can be said of it yet.
    val soundStarting = engineState is EngineState.Uninitialized || engineState is EngineState.Initializing
    val resultsListState = rememberLazyListState()
    var resultScrollQuery by rememberSaveable { mutableStateOf<String?>(null) }
    var recent by remember { mutableStateOf<List<String>>(emptyList()) }
    var semantic by remember(songs) { mutableStateOf<List<ScoredTrack>>(emptyList()) }
    var semanticQuery by remember(songs) { mutableStateOf("") }
    var searchIndex by remember(songs) { mutableStateOf<SearchIndex?>(null) }
    var results by remember(songs, bySound) { mutableStateOf<List<TrackDescriptor>>(emptyList()) }
    var lyricDocuments by remember(songs) { mutableStateOf<Map<TrackId, LyricSearchDocument>>(emptyMap()) }
    var lyricSnippets by remember(songs, bySound) { mutableStateOf<Map<TrackId, String>>(emptyMap()) }
    var indexingLyrics by remember(songs) { mutableStateOf(true) }
    val lyricsReader = rememberLyricsReader(reportReadFailures = true)
    val lyricsStorage = rememberLyricsSearchStorage()
    val lyricsSources = rememberLyricsSourcesRevision()
    val sidecarFingerprints = rememberSidecarFingerprints()
    LaunchedEffect(songs, readyForInput, active, lyricsSources) {
        if (!active || !readyForInput) return@LaunchedEffect
        indexingLyrics = true
        withContext(Dispatchers.Default) {
            AppGraph.lyricsSearchCache.load(
                songs,
                lyricsStorage,
                lyricsReader,
                lyricsSources,
                sidecarFingerprints,
                // Pending only while songs are read: the cached index answers at once, and the
                // sidecar check behind it must not hold a query at "Loading".
                reading = { indexingLyrics = it },
                mayBeOutOfSight = library.unlistedSongsToKeep(),
            ) { snapshot ->
                lyricDocuments = snapshot
            }
        }
        indexingLyrics = false
    }
    var resultQuery by remember(songs, bySound) { mutableStateOf("") }
    var isSearching by remember(songs, bySound) { mutableStateOf(false) }
    // The last description could not be searched for, which is not the same as nothing sounding like it.
    var soundFailed by remember(songs, bySound) { mutableStateOf(false) }
    var soundRetries by remember { mutableIntStateOf(0) }
    var trackStats by remember { mutableStateOf<Map<TrackId, TrackStats>>(emptyMap()) }
    // A slower read from an older action must not replace the result of a newer record/remove/clear.
    var recentOperationRevision by remember { mutableLongStateOf(0L) }
    val entityResolver = AppGraph.musicEntities
    val rememberSearches by AppGraph.settings.rememberSearches.collectAsState()
    val historyRevision by AppGraph.historyRevision.collectAsState()

    // Normalize/tokenize the library once, off the UI thread. The old path rebuilt all fields,
    // tokens and edit-distance inputs synchronously in composition for every typed character.
    LaunchedEffect(songs) {
        searchIndex = try {
            withContext(Dispatchers.Default) { SearchIndex.build(songs) }
        } catch (failure: Throwable) {
            if (!failure.isOutOfMemory()) throw failure
            // A library too large for this heap: Search finds nothing, and the app stays up. An index of no
            // tracks, not none at all, which would read as "still loading" for good.
            SearchIndex.build(emptyList())
        }
    }
    // Per-track play aggregates for affinity ordering; reloaded whenever the log gains an event.
    LaunchedEffect(historyRevision) {
        val loaded = try {
            withContext(Dispatchers.Default) { AppGraph.history.stats() }
        } catch (cancelled: CancellationException) {
            throw cancelled
        } catch (failure: Throwable) {
            // Affinity is an enhancement. Keep the last good ordering if its local file is
            // temporarily unreadable instead of letting a persistence exception kill Search.
            println("Search: could not load listening affinity: $failure")
            null
        }
        if (loaded != null) trackStats = loaded
    }
    // Keep text ranking and audio retrieval independent. Switching modes immediately clears
    // the previous queue, even when the field still contains the exact same query.
    LaunchedEffect(bySound, soundReady, active, searchIndex, query, soundRetries) {
        if (!bySound || !active) return@LaunchedEffect
        val needle = query.trim()
        val index = searchIndex
        if (needle.isEmpty() || !soundReady || index == null) {
            results = emptyList()
            // Not answered: "No matches" would say otherwise in the moment the analysis is there.
            resultQuery = ""
            isSearching = false
            return@LaunchedEffect
        }
        isSearching = true
        val libraryIds by lazy { library?.tracks?.idList() }
        // An answer from the songs analysed so far is asked for once more when all of them are.
        semanticAnswers(
            smartOn = AppGraph.settings.smartEnabled,
            vectorsReady = AppGraph.automaticIndexing.map { it.complete && it.trackIds == libraryIds },
            ask = { AppGraph.engine.soundSearch(needle, SEMANTIC_CANDIDATE_LIMIT) },
            show = { found ->
                results = soundMatches(index.byId, found.orEmpty())
                soundFailed = found == null
                resultQuery = needle
                isSearching = false
            },
        )
    }

    LaunchedEffect(bySound, searchIndex, query, semantic, semanticQuery, entityResolver, trackStats, lyricDocuments) {
        if (bySound) return@LaunchedEffect
        val needle = query.trim()
        val index = searchIndex
        if (needle.isBlank()) {
            isSearching = false
            results = emptyList()
            lyricSnippets = emptyMap()
            resultQuery = needle
        } else if (index == null) {
            isSearching = true
            results = emptyList()
            resultQuery = ""
        } else {
            isSearching = true
            val matchingSemantic = semantic.takeIf { semanticQuery == needle }.orEmpty()
            val nowMs = epochMillis()
            val calculated = withContext(Dispatchers.Default) {
                val context = currentCoroutineContext()
                // A year or decade in the query is a filter, not lyric text: "серебро 1985" must
                // find the line "серебро" and keep it to 1985, so the texts are searched for the
                // cleaned phrase the year branch recurses on. hybridSearch asks the tier for
                // whatever phrase its level searches, so the map below answers both it and the
                // snippet shown beside a result.
                val snippetsByPhrase = mutableMapOf<String, Map<TrackId, String>>()
                fun snippetsFor(phrase: String): Map<TrackId, String> = snippetsByPhrase.getOrPut(phrase) {
                    searchLyrics(lyricDocuments, phrase) { context.ensureActive() }
                }
                val snippets = snippetsFor(lyricSearchPhrase(needle))
                val tracks = hybridSearch(
                    index = index,
                    query = needle,
                    semantic = matchingSemantic,
                    aliasMatches = entityResolver.searchMatcher(),
                    stats = trackStats,
                    nowMs = nowMs,
                    lyrics = LyricHits { phrase -> snippetsFor(phrase).keys },
                ) {
                    context.ensureActive()
                }
                tracks to snippets
            }
            results = calculated.first
            lyricSnippets = calculated.second
            resultQuery = needle
            isSearching = false
        }
    }
    val focusRequester = remember { FocusRequester() }
    val focusManager = LocalFocusManager.current
    val keyboard = LocalSoftwareKeyboardController.current
    val reduceMotion = rememberReduceMotion()

    fun closeSearch() {
        focusManager.clearFocus(force = true)
        keyboard?.hide()
        onClose()
    }
    PlatformBackHandler(enabled = active) {
        if (selectionMode) onClearSelection() else closeSearch()
    }
    // History IO must not decide when Android brings the editor into view. Wait for the
    // fixed-position surface to settle, including a cancelled exit/re-entry, then focus once.
    LaunchedEffect(active, readyForInput, selectionMode) {
        if (!active) {
            focusManager.clearFocus(force = true)
            keyboard?.hide()
        } else if (readyForInput && focusOnReady && !selectionMode) {
            // The contextual bar removes the field during selection. Refocus the new field
            // after selection ends, once it is attached again.
            withFrameNanos { }
            focusRequester.requestFocus()
        }
    }
    DisposableEffect(Unit) {
        onDispose { focusManager.clearFocus(force = true) }
    }

    suspend fun refreshRecent(expectedRevision: Long = recentOperationRevision) {
        val loaded = try {
            AppGraph.recentSearches.recent()
        } catch (cancelled: CancellationException) {
            throw cancelled
        } catch (failure: Throwable) {
            // The last successfully rendered shortcuts remain usable. Search itself does not own a
            // snackbar surface, so report diagnostically without replacing them with a false empty.
            println("Search: could not load recent searches: $failure")
            null
        }
        if (loaded != null && recentOperationRevision == expectedRevision) recent = loaded
    }

    LaunchedEffect(Unit) {
        refreshRecent(recentOperationRevision)
    }

    // Encoder inference is local and fast, but still unnecessary on every keypress. Exact metadata
    // matches update immediately above; semantic expansion follows after the user pauses typing.
    LaunchedEffect(songs, query, bySound) {
        semantic = emptyList()
        semanticQuery = ""
        val needle = query.trim()
        if (bySound || needle.length < MIN_SEMANTIC_QUERY_CHARS) return@LaunchedEffect
        // Compared only once the analysis says its text vectors are ready, and not again after that.
        val libraryIds by lazy { library?.tracks?.idList() }
        semanticAnswers(
            smartOn = AppGraph.settings.smartEnabled,
            vectorsReady = AppGraph.automaticIndexing.map { it.metadataReady && it.trackIds == libraryIds },
            ask = {
                val started = TimeSource.Monotonic.markNow()
                AppGraph.engine.semanticSearch(needle, SEMANTIC_CANDIDATE_LIMIT).also { found ->
                    println(
                        "SMART search: ${found.size} local candidates in " +
                            "${started.elapsedNow().inWholeMilliseconds} ms",
                    )
                }
            },
            show = { found ->
                semantic = found.orEmpty()
                semanticQuery = if (found == null) "" else needle
            },
        )
    }

    fun remember(queryToKeep: String) {
        if (!rememberSearches) return
        val operationRevision = ++recentOperationRevision
        scope.launch {
            try {
                AppGraph.recentSearches.record(queryToKeep)
                refreshRecent(operationRevision)
            } catch (cancelled: CancellationException) {
                throw cancelled
            } catch (failure: Throwable) {
                // A failed write publishes no in-memory store change; leave the visible list alone.
                println("Search: could not record recent search: $failure")
            }
        }
    }

    val accentInk = accent?.let { browseAccentInk(it) } ?: MaterialTheme.colorScheme.primary
    Surface(
        modifier = Modifier.fillMaxSize(),
        color = Color.Transparent,
        contentColor = MaterialTheme.colorScheme.onSurface,
    ) {
        Column(
            modifier = Modifier
                .fillMaxSize()
                .statusBarsPadding()
                .navigationBarsPadding()
                .imePadding(),
        ) {
            // A selection swaps the field for the contextual bar the other track lists show; the
            // query stays, and returns with the field once the selection ends.
            AnimatedContent(
                targetState = SelectionBarPresentation(
                    selecting = selectionMode,
                    count = selectedTrackIds.size,
                    allSelected = false,
                    commands = selectionCommands,
                ),
                contentKey = { it.selecting },
                transitionSpec = { motionFadeThrough(reduceMotion) },
                label = "search-contextual-app-bar",
            ) { bar ->
            Box(
                modifier = Modifier.fillMaxWidth().inactiveForMotion(bar.selecting != selectionMode),
            ) {
            if (bar.selecting) {
                SelectionTopAppBar(
                    count = bar.count,
                    allSelected = bar.allSelected,
                    commands = bar.commands,
                    onClose = onClearSelection,
                    // Search has no "all" of its own to offer: results change with every keystroke.
                    onToggleAll = null,
                    // The field's 48 dp and its padding: the results stay put as the bars swap.
                    modifier = Modifier.heightIn(min = 64.dp),
                )
            } else {
            SearchNavigationBar(
                progress = openProgress,
                origin = buttonBounds,
                onClose = ::closeSearch,
            ) {
                    BasicTextField(
                        value = queryField,
                        onValueChange = { queryField = it.withinSearchLimit() },
                        enabled = active && readyForInput,
                        modifier = Modifier.weight(1f).padding(start = 14.dp)
                            .heightIn(min = 48.dp).focusRequester(focusRequester),
                        textStyle = MaterialTheme.typography.bodyLarge.copy(
                            color = MaterialTheme.colorScheme.onSurface,
                        ).metadata(),
                        cursorBrush = SolidColor(accentInk),
                        singleLine = true,
                        keyboardOptions = KeyboardOptions(imeAction = ImeAction.Search),
                        keyboardActions = KeyboardActions(onSearch = {
                            focusManager.clearFocus()
                            // The searches kept are offered for names, which a description of a sound finds none of.
                            if (!bySound) remember(query)
                        }),
                        decorationBox = { editor ->
                            Box(contentAlignment = Alignment.CenterStart) {
                                if (query.isEmpty()) {
                                    Text(
                                        text = stringResource(if (bySound) Res.string.search_sound_placeholder else Res.string.search_placeholder),
                                        style = MaterialTheme.typography.bodyLarge,
                                        color = MaterialTheme.colorScheme.onSurfaceVariant,
                                        maxLines = 1,
                                    )
                                }
                                editor()
                            }
                        },
                    )
                    AnimatedContent(
                        targetState = query.isNotEmpty(),
                        transitionSpec = { motionIconTransform(reduceMotion) },
                        label = "clear-query",
                    ) { showClear ->
                        // Reserve the same slot in both states so the query never shifts.
                        Box(modifier = Modifier.size(48.dp), contentAlignment = Alignment.Center) {
                            if (showClear) {
                                IconButton(onClick = { queryField = TextFieldValue("") }, modifier = Modifier.size(48.dp)) {
                                    Icon(
                                        Icons.Rounded.Close,
                                        contentDescription = stringResource(Res.string.cd_clear_query),
                                    )
                                }
                            }
                        }
                    }
            }
            }
            }
            }

            if (canSearchSound && !selectionMode) {
                // One under the other where the font is so large that they do not fit side by side.
                FlowRow(
                    modifier = Modifier.fillMaxWidth().padding(horizontal = 20.dp),
                    horizontalArrangement = Arrangement.spacedBy(8.dp),
                    verticalArrangement = Arrangement.spacedBy(4.dp),
                ) {
                    AppChoiceChip(
                        selected = !bySound,
                        onClick = { preferSound = false },
                        label = stringResource(Res.string.search_by_text),
                    )
                    AppChoiceChip(
                        selected = bySound,
                        onClick = { preferSound = true },
                        label = stringResource(Res.string.search_by_sound),
                    )
                }
            }

            val trimmedQuery = query.trim()
            val searchPending = query.isNotBlank() &&
                (isSearching || resultQuery != trimmedQuery)
            // While a search is pending the last settled results stay on screen, and stay the ones told.
            LaunchedEffect(results, searchPending) {
                if (!searchPending) onResultsShown(results)
            }
            var showSearchProgress by remember { mutableStateOf(false) }
            val lyricsPending = !bySound && indexingLyrics && trimmedQuery.length >= 3
            // One wait, whatever it is for: the songs arriving under a query begin its search, and the spinner stays.
            val answerPending = searchPending || lyricsPending || (songsOnTheirWay && query.isNotBlank())
            LaunchedEffect(answerPending, trimmedQuery) {
                showSearchProgress = false
                if (answerPending) {
                    // Most local metadata searches finish within a frame. Only disclose work that
                    // lasts long enough to be perceived, otherwise the spinner itself is flicker.
                    delay(SEARCH_PROGRESS_DELAY_MS)
                    showSearchProgress = true
                }
            }
            val contentMode = searchContentMode(
                query = query,
                resultQuery = resultQuery,
                songsOnTheirWay = songsOnTheirWay,
                searchPending = searchPending,
                lyricsPending = lyricsPending,
                showProgress = showSearchProgress,
                hasResults = results.isNotEmpty(),
                hasRecent = recent.isNotEmpty(),
                bySound = bySound,
                soundReady = soundReady,
                soundStarting = soundStarting,
            )
            // The mode is deliberately the animation key. Results can be recomputed or reordered
            // many times while somebody types; those updates stay immediate instead of repeatedly
            // fading the whole list. Only a meaningful content-state boundary gets motion.
            val presentation = SearchPresentation(
                mode = contentMode,
                bySound = bySound,
                soundFailed = soundFailed,
                query = if (searchPending && resultQuery.isNotBlank()) {
                    resultQuery
                } else {
                    trimmedQuery
                },
                results = results,
                lyricSnippets = lyricSnippets,
                recent = recent,
            )
            // Keep the query marker beside the saveable list state, outside transient content
            // modes. Returning from the player must not turn a restored query into a new search.
            // A changed/cleared query still starts from the best match; late semantic results
            // for the same query preserve the reader's position.
            LaunchedEffect(presentation.query, bySound) {
                val scrollKey = if (bySound) "sound/" + presentation.query else "text/" + presentation.query
                if (resultScrollQuery != scrollKey) {
                    resultsListState.scrollToItem(0)
                    resultScrollQuery = scrollKey
                }
            }
            Box(modifier = Modifier.fillMaxWidth().weight(1f).graphicsLayer {
                val p = if (reduceMotion) 1f else navigationPhase(openProgress(), 0.45f, 1f)
                alpha = p
                translationY = 12.dp.toPx() * (1f - p)
            }) {
                AnimatedContent(
                    targetState = presentation,
                    contentKey = { it.mode },
                    transitionSpec = { motionFadeThrough(reduceMotion) },
                    modifier = Modifier.fillMaxSize(),
                    label = "search-content-mode",
                ) { shown ->
                Box(
                    modifier = Modifier
                        .fillMaxSize()
                        .inactiveForMotion(shown.mode != presentation.mode),
                ) {
                when (shown.mode) {
                    SearchContentMode.Loading -> SearchLoading()

                    SearchContentMode.NoMatches -> if (shown.soundFailed) {
                        SoundSearchFailed(onRetry = { soundRetries++ })
                    } else {
                        CenteredHint(stringResource(Res.string.search_no_matches, bidiWrap(shown.query)), announce = true)
                    }

                    SearchContentMode.Results -> LazyColumn(
                        state = resultsListState,
                        modifier = Modifier.fillMaxSize().fadingListTop { resultsListState.canScrollBackward },
                        contentPadding = PaddingValues(bottom = bottomInset),
                    ) {
                        item(key = "result-count", contentType = "result-count") {
                            Text(
                                // A list cut at its limit says nothing: "80 tracks" there read as all there are,
                                // for a query that matches thousands. The row stays, for the space it gives.
                                text = if (resultsAreCut(shown.results.size, shown.bySound)) "" else pluralStringResource(
                                    Res.plurals.count_tracks, shown.results.size, shown.results.size,
                                ).uppercaseForDisplay(),
                                style = MaterialTheme.typography.labelSmall.copy(
                                    letterSpacing = 0.4.sp,
                                ),
                                color = MaterialTheme.colorScheme.onSurfaceVariant,
                                modifier = Modifier.padding(start = 20.dp, end = 20.dp, top = 18.dp, bottom = 8.dp),
                            )
                        }
                        // Do not use animateItem here: search rank is allowed to change while the
                        // query and semantic expansion settle, and rows chasing their old position
                        // would make typing feel unstable.
                        itemsIndexed(
                            shown.results,
                            key = { _, track -> track.id.value },
                            contentType = { _, _ -> "search-track" },
                        ) { index, track ->
                            TrackRow(
                                track = track,
                                currentAccent = accentInk,
                                showDuration = false,
                                isCurrent = track.id == currentTrackId,
                                isPlaying = currentTrackPlaying,
                                highlightQuery = if (shown.bySound) "" else shown.query,
                                lyricSnippet = shown.lyricSnippets[track.id],
                                onClick = {
                                    // A pending query deliberately keeps the settled snapshot
                                    // usable. The visible row therefore plays the visible queue,
                                    // rather than accepting a tap that silently does nothing.
                                    if (selectionMode) {
                                        onToggleSelection(track)
                                    } else {
                                        if (!shown.bySound) remember(shown.query)
                                        AppGraph.queueSource.value = QueueSource(
                                            QueueSourceKind.SEARCH,
                                            shown.query.takeIf { it.isNotEmpty() },
                                        )
                                        onPlay(shown.results, index)
                                    }
                                },
                                onLongClick = {
                                    if (selectionMode) {
                                        onToggleSelection(track)
                                    } else {
                                        onStartSelection(track)
                                    }
                                },
                                selectionState =
                                    if (selectionMode) track.id in selectedTrackIds else null,
                                onMenu = if (selectionMode) {
                                    null
                                } else {
                                    { onTrackMenu(track) }
                                },
                            )
                        }
                    }

                    SearchContentMode.Recent -> RecentSearchList(
                        recent = shown.recent,
                        bottomInset = bottomInset,
                        onPick = { picked ->
                            queryField = TextFieldValue(picked, selection = TextRange(picked.length))
                            focusManager.clearFocus()
                            remember(picked)
                        },
                        onRemove = { removed ->
                            val operationRevision = ++recentOperationRevision
                            scope.launch {
                                try {
                                    AppGraph.recentSearches.remove(removed)
                                    refreshRecent(operationRevision)
                                } catch (cancelled: CancellationException) {
                                    throw cancelled
                                } catch (failure: Throwable) {
                                    println("Search: could not remove recent search: $failure")
                                }
                            }
                        },
                        onClearAll = {
                            val operationRevision = ++recentOperationRevision
                            scope.launch {
                                try {
                                    AppGraph.recentSearches.clear()
                                    refreshRecent(operationRevision)
                                } catch (cancelled: CancellationException) {
                                    throw cancelled
                                } catch (failure: Throwable) {
                                    println("Search: could not clear recent searches: $failure")
                                }
                            }
                        },
                    )

                    SearchContentMode.Blank -> CenteredHint(
                        if (shown.bySound) {
                            stringResource(if (soundReady || soundStarting) Res.string.search_sound_hint else Res.string.search_sound_unavailable)
                        } else pluralStringResource(
                            Res.plurals.search_hint_count,
                            songs.size,
                            songs.size,
                        ),
                    )
                }
                }
                }
                androidx.compose.animation.AnimatedVisibility(
                    visible = (searchPending || lyricsPending) && showSearchProgress && results.isNotEmpty(),
                    modifier = Modifier.align(Alignment.TopCenter),
                    enter = androidx.compose.animation.fadeIn(tween(
                        if (reduceMotion) Motion.REDUCED_MS else Motion.QUICK_MS,
                    )),
                    exit = androidx.compose.animation.fadeOut(tween(
                        if (reduceMotion) Motion.REDUCED_MS else Motion.QUICK_MS,
                    )),
                ) {
                    AppLinearProgress(
                        modifier = Modifier.fillMaxWidth().height(2.dp),
                    )
                }
            }
        }
    }
}

/** Only rows still present in the visible library may be played from an audio result. */
internal fun soundMatches(
    byId: Map<TrackId, TrackDescriptor>,
    neighbours: List<ScoredTrack>,
): List<TrackDescriptor> = neighbours.asSequence()
    .filter { it.score.isFinite() }
    .mapNotNull { byId[it.trackId] }
    .distinctBy { it.id }
    .take(SEMANTIC_RESULT_LIMIT)
    .toList()

/** Whether [count] rows are only the first of more: each kind of search has its own limit. */
internal fun resultsAreCut(count: Int, bySound: Boolean): Boolean =
    count >= if (bySound) SEMANTIC_RESULT_LIMIT else SEARCH_RESULT_LIMIT

internal enum class SearchContentMode {
    Blank,
    Recent,
    Loading,
    NoMatches,
    Results,
}

/** What the page under the search field shows for [query]; [resultQuery] is the one the results on hand answer. */
internal fun searchContentMode(
    query: String,
    resultQuery: String,
    songsOnTheirWay: Boolean,
    searchPending: Boolean,
    lyricsPending: Boolean,
    showProgress: Boolean,
    hasResults: Boolean,
    hasRecent: Boolean,
    bySound: Boolean = false,
    soundReady: Boolean = false,
    soundStarting: Boolean = false,
): SearchContentMode = when {
    // Nothing was searched: "No matches" would say it of a library not read yet.
    songsOnTheirWay && query.isNotBlank() -> SearchContentMode.Loading
    // The words and recent searches of the text search say nothing about a description of a sound.
    bySound && query.isNotBlank() && soundStarting -> SearchContentMode.Loading
    bySound && (query.isBlank() || !soundReady) -> SearchContentMode.Blank
    bySound && searchPending && resultQuery.isBlank() -> SearchContentMode.Loading
    // Preserve the last settled answer while a replacement is calculated. Its actions
    // are freshness-gated where they are drawn, and a thin progress line communicates the refresh.
    searchPending && resultQuery.isNotBlank() -> if (hasResults) SearchContentMode.Results else SearchContentMode.NoMatches
    searchPending && showProgress -> SearchContentMode.Loading
    searchPending && hasRecent -> SearchContentMode.Recent
    searchPending -> SearchContentMode.Blank
    lyricsPending && !hasResults -> SearchContentMode.Loading
    query.isNotBlank() && !hasResults -> SearchContentMode.NoMatches
    query.isNotBlank() -> SearchContentMode.Results
    hasRecent -> SearchContentMode.Recent
    else -> SearchContentMode.Blank
}

/**
 * Asks the descriptive tier about one query and gives [show] what it finds; null while SMART is switched off, for the
 * tier reads the analysis. Runs for as long as the query stands, so SMART switched on under it is answered too.
 *
 * The engine answers from the text vectors it has: none before it is loaded, and too few on a first run, which read
 * as "No matches" until the query was edited. So a query asked before [vectorsReady] is asked once more when they
 * are; the first answer stays until the second one is there.
 */
internal suspend fun semanticAnswers(
    smartOn: Flow<Boolean>,
    vectorsReady: Flow<Boolean>,
    ask: suspend () -> List<ScoredTrack>?,
    show: (List<ScoredTrack>?) -> Unit,
) {
    smartOn.collectLatest { on ->
        if (!on) {
            show(null)
            return@collectLatest
        }
        delay(SEMANTIC_DEBOUNCE_MS)
        // Read before the question: vectors that become ready while it is answered are asked for again.
        val ready = vectorsReady.first()
        show(ask())
        if (ready) return@collectLatest
        vectorsReady.first { it }
        show(ask())
    }
}

/** Payload retained with an outgoing mode so its exit never recomposes into empty content. */
private data class SearchPresentation(
    val mode: SearchContentMode,
    val bySound: Boolean,
    val soundFailed: Boolean,
    val query: String,
    val results: List<TrackDescriptor>,
    val lyricSnippets: Map<TrackId, String>,
    val recent: List<String>,
)

@Composable
private fun RecentSearchList(
    recent: List<String>,
    bottomInset: Dp,
    onPick: (String) -> Unit,
    onRemove: (String) -> Unit,
    onClearAll: () -> Unit,
) {
    val reduceMotion = rememberReduceMotion()
    Column {
        Row(
            modifier = Modifier.fillMaxWidth().padding(start = 20.dp, end = 8.dp),
            verticalAlignment = Alignment.CenterVertically,
        ) {
            Text(
                text = stringResource(Res.string.search_recent_title),
                style = MaterialTheme.typography.labelLarge,
                color = MaterialTheme.colorScheme.onSurfaceVariant,
                modifier = Modifier.weight(1f),
            )
            TextButton(onClick = onClearAll) { Text(stringResource(Res.string.action_clear)) }
        }
        Surface(
            modifier = Modifier.fillMaxWidth().padding(horizontal = 20.dp, vertical = 4.dp),
            shape = RoundedCornerShape(16.dp.corner()),
            color = MaterialTheme.colorScheme.surfaceContainer,
        ) {
            FadingLazyColumn(contentPadding = PaddingValues(bottom = bottomInset)) {
                items(recent, key = { it }) { entry ->
                    Row(
                        modifier = Modifier
                            .animateItem(
                                fadeInSpec = tween(
                                    if (reduceMotion) Motion.REDUCED_MS else Motion.APPEAR_MS,
                                ),
                                placementSpec = if (reduceMotion) {
                                    null
                                } else {
                                    tween(Motion.APPEAR_MS)
                                },
                                fadeOutSpec = tween(
                                    if (reduceMotion) Motion.REDUCED_MS else Motion.QUICK_MS,
                                ),
                            )
                            .fillMaxWidth()
                            .clickable { onPick(entry) }
                            .padding(start = 20.dp, end = 4.dp, top = 4.dp, bottom = 4.dp),
                        verticalAlignment = Alignment.CenterVertically,
                        horizontalArrangement = Arrangement.spacedBy(8.dp),
                    ) {
                        Icon(
                            imageVector = Icons.Rounded.History,
                            contentDescription = null,
                            tint = MaterialTheme.colorScheme.onSurfaceVariant,
                        )
                        Text(
                            text = entry,
                            style = MaterialTheme.typography.bodyLarge.metadata(),
                            // A pasted query of kilobytes is one row, not a page of them.
                            maxLines = 2,
                            overflow = TextOverflow.Ellipsis,
                            modifier = Modifier.weight(1f).padding(vertical = 12.dp),
                        )
                        IconButton(onClick = { onRemove(entry) }, modifier = Modifier.size(48.dp)) {
                            Icon(
                                imageVector = Icons.Rounded.Close,
                                contentDescription = stringResource(Res.string.cd_forget_search, entry),
                                tint = MaterialTheme.colorScheme.onSurfaceVariant,
                            )
                        }
                    }
                }
            }
        }
    }
}

@Composable
private fun CenteredHint(text: String, announce: Boolean = false) {
    Box(modifier = Modifier.fillMaxSize().padding(20.dp), contentAlignment = Alignment.Center) {
        Text(
            text = text,
            style = MaterialTheme.typography.bodyMedium,
            color = MaterialTheme.colorScheme.onSurfaceVariant,
            textAlign = TextAlign.Center,
            // "No matches" follows what is typed, and was only seen. The blank page's count of songs is not spoken
            // each time a scan changes it.
            modifier = if (announce) Modifier.announced() else Modifier,
        )
    }
}

@Composable
private fun SoundSearchFailed(onRetry: () -> Unit) {
    Column(
        modifier = Modifier.fillMaxSize().padding(20.dp),
        verticalArrangement = Arrangement.Center,
        horizontalAlignment = Alignment.CenterHorizontally,
    ) {
        Text(
            text = stringResource(Res.string.search_sound_failed),
            style = MaterialTheme.typography.bodyMedium,
            color = MaterialTheme.colorScheme.onSurfaceVariant,
            textAlign = TextAlign.Center,
            modifier = Modifier.announced(),
        )
        TextButton(onClick = onRetry) { Text(stringResource(Res.string.action_retry)) }
    }
}

@Composable
private fun SearchLoading() {
    Box(modifier = Modifier.fillMaxSize(), contentAlignment = Alignment.Center) {
        AppSpinner()
    }
}

/**
 * The lyric tier of one search level: the tracks whose lyrics contain the phrase that level is
 * looking for. A lookup rather than a set, because a year or decade in a query is a filter and not
 * lyric text: the year branch recurses on the cleaned subject, and the texts must be searched for
 * that subject, with its hits passing the same year filter as every other candidate.
 */
internal fun interface LyricHits {
    fun matching(phrase: String): Set<TrackId>
}

/**
 * The phrase whose lyrics answer [query]: a year or decade in the query is a filter, not lyric
 * text, so "серебро 1985" searches the texts for "серебро" — the subject [hybridSearch]'s year
 * branch itself recurses on — and then keeps those hits to 1985. A time-only query ("80s") keeps
 * the query as written: it has no words to look for, and the year branch is what answers it.
 */
internal fun lyricSearchPhrase(query: String): String =
    SearchYears.parse(query)?.subject?.takeIf { it.isNotBlank() } ?: query

/**
 * Exact search stays authoritative; cosine hits only expand it when the model is confident.
 *
 * [lyricMatches] answers for the query as written, which is all a caller holding one pre-matched
 * phrase can say; pass [lyrics] instead when the texts can be looked up again, so a query naming a
 * year or decade has its cleaned subject searched.
 */
internal fun hybridSearch(
    songs: List<TrackDescriptor>,
    query: String,
    semantic: List<ScoredTrack>,
    aliasMatches: (query: String, artist: String?) -> Boolean = { _, _ -> false },
    stats: Map<TrackId, TrackStats> = emptyMap(),
    nowMs: Long = 0L,
    lyricMatches: Set<TrackId> = emptySet(),
    lyrics: LyricHits? = null,
): List<TrackDescriptor> = hybridSearch(
    index = SearchIndex.build(songs),
    query = query,
    semantic = semantic,
    aliasMatches = aliasMatches,
    stats = stats,
    nowMs = nowMs,
    lyrics = lyrics ?: LyricHits { lyricMatches },
)

private fun hybridSearch(
    index: SearchIndex,
    query: String,
    semantic: List<ScoredTrack>,
    aliasMatches: (String, String?) -> Boolean,
    stats: Map<TrackId, TrackStats> = emptyMap(),
    nowMs: Long = 0L,
    lyrics: LyricHits = LyricHits { emptySet() },
    readYears: Boolean = true,
    yearFilter: SearchYears? = null,
    checkCancelled: () -> Unit = {},
): List<TrackDescriptor> {
    val needle = query.trim()
    val normalizedNeedle = normalizeSearchText(needle)
    if (normalizedNeedle.isEmpty()) {
        checkCancelled()
        return symbolNameMatches(index, needle).filter { yearFilter?.admits(it) != false }
    }
    // A query is read both ways too: "hip-hop" typed for a tag written "Hip Hop", "ac/dc" for "AC DC".
    val lexical = lexicalRanking(
        index, normalizedNeedle, spacedSearchText(needle, normalizedNeedle, spoken = false), stats, nowMs, checkCancelled,
    )
    val (strong, weak) = lexical.partition { it.rank % QUALITY_SPAN <= 2 }

    val years = if (readYears) SearchYears.parse(needle) else null
    if (years != null) {
        // "rock 80s", "песни 80-х", "1985": the rest of the query, kept to those years by the tags.
        // A title or album that literally is the query ("1985", "Summer of '69") still leads.
        val within = if (years.subject.isBlank()) {
            index.songs.asSequence()
                .onEach { checkCancelled() }
                .filter(years::admits)
                .sortedWith(
                    compareByDescending<TrackDescriptor> { track ->
                        val stat = stats[track.id]
                        SearchAffinity.affinity(stat?.listens ?: 0, stat?.lastListenedAtMs ?: 0L, nowMs)
                    }.thenBy { it.title.orEmpty().lowercase() },
                )
                .toList()
        } else {
            // The recursion searches the cleaned subject and asks the lyric tier for that same
            // subject, so "серебро 1985" looks for "серебро" instead of the whole phrase.
            hybridSearch(
                index, years.subject, semantic, aliasMatches, stats, nowMs, lyrics, readYears = false,
                yearFilter = years,
                checkCancelled = checkCancelled,
            )
        }
        // Nothing from those years: the number was a name after all ("Taylor Swift 1989").
        if (within.isNotEmpty()) {
            return (strong.map { it.track } + within).distinctBy { it.id }.take(SEARCH_RESULT_LIMIT)
        }
    }

    // A complete multi-word title names a recording, so typo-family and alias guesses are noise.
    // With the artist or album named too ("eminem mockingbird") nothing else is meant. A bare
    // title can also read as a description ("summer vibes"): a confident semantic cluster still
    // follows its literal matches. Single-word queries such as "rock" keep every tier.
    val queryTokens = searchTokens(normalizedNeedle)
    val titleHits = if (queryTokens.size > 1) {
        strong.filter { it.rank == 0 && yearFilter?.admits(it.track) != false }
    } else {
        emptyList()
    }
    val namesRecording = titleHits.isNotEmpty()
    // A title is read both ways it can be typed (see fieldQuality): "anti hero" is the whole of "Anti-Hero".
    val namesMoreThanTheTitle = titleHits.any { hit ->
        val title = hit.track.title.orEmpty()
        val normalized = normalizeSearchText(title)
        val titleWords = searchTokens(normalized) + spacedSearchText(title, normalized)?.let(::searchTokens).orEmpty()
        // The query's own two readings: "wu-tang forever" is the whole of "Wu Tang Forever".
        val asSpaced = spacedSearchText(needle, normalizedNeedle, spoken = false)?.let(::searchTokens)
        !searchTokens(normalized).containsAll(queryTokens) &&
            spacedSearchText(title, normalized)?.let(::searchTokens)?.containsAll(queryTokens) != true &&
            asSpaced?.let(titleWords::containsAll) != true
    }
    if (namesMoreThanTheTitle) {
        return strong.asSequence().map { it.track }
            .filter { yearFilter?.admits(it) != false }
            .take(SEARCH_RESULT_LIMIT)
            .toList()
    }

    val entities = index.songs.asSequence()
        .onEach { checkCancelled() }
        .filter { aliasMatches(needle, it.artist) }
    val expanded = SemanticGate.gate(semantic) { candidate ->
        checkCancelled()
        yearFilter == null || index.byId[candidate.trackId]?.let(yearFilter::admits) == true
    }.asSequence()
        .onEach { checkCancelled() }
        .mapNotNull { index.byId[it.trackId] }
        .take(SEMANTIC_RESULT_LIMIT)

    // The lyric tier answers for this level's own phrase: under a year query that is the cleaned
    // subject, and its hits pass the year filter below like any other candidate.
    val lyricHits = lyrics.matching(needle)

    // Recover only after all exact and prefix readings have failed. Keep literal aliases
    // and lyric matches ahead of any inferred spelling, and respect the active year filter.
    val recovered = if (strong.none { yearFilter?.admits(it.track) != false }) QueryRecovery.parse(needle)?.run {
        // Rank is field-major. A title substring can hide a literal artist match on the
        // same track, giving the whole document a weak rank despite that literal reading.
        for (hit in weak) {
            if (yearFilter?.admits(hit.track) == false) continue
            val doc = index.documents[hit.libraryOrder]
            if (doc.fields.any { it?.startsWith(normalizedNeedle) == true } ||
                doc.spacedFields.any { it?.startsWith(normalizedNeedle) == true }
            ) return@run emptyList()
        }
        index.documents.forEachIndexed { i, doc ->
            if (i % CANCELLATION_CHECK_INTERVAL == 0) checkCancelled()
            if (yearFilter?.admits(doc.track) != false) consider(doc.track, doc.fields, doc.spacedFields)
        }
        results()
    } else null

    // An alias hit is knowledge, not chance: "tsoi" resolving to Кино through the MusicBrainz
    // member index is an exact identification and belongs above typo-family and bare-substring
    // guesses — the reported failure had every Кино track buried under "Can\u2019t Stop"-grade
    // fuzz. Confident lexical tiers (exact, prefix, token-prefix) still lead.
    return (
        strong.asSequence().map { it.track } +
            (if (namesRecording) emptySequence() else entities) +
            index.songs.asSequence().filter { it.id in lyricHits } +
            recovered.orEmpty().asSequence() +
            (if (namesRecording) emptySequence() else weak.asSequence().map { it.track }) +
            expanded
        )
        // Constrain candidates before the cap: newer matches must not crowd out older songs
        // when the subject is common (e.g. "rock 80s" in a large library).
        .filter { yearFilter?.admits(it) != false }
        .distinctBy { it.id }
        .take(SEARCH_RESULT_LIMIT)
        .toList()
}

/**
 * What a query with no letter or digit in it finds: the names that have none either ("!!!", "÷", "?"). The index
 * holds no form of such a name and the query normalizes to nothing, so typed exactly it used to find nothing. A name
 * beginning with the query, compared as written; the whole name first, a title before an artist or an album, then
 * library order. Names with letters are not looked at: "Why?" is reached by "why", not by its question mark.
 */
private fun symbolNameMatches(index: SearchIndex, needle: String): List<TrackDescriptor> {
    if (needle.isEmpty()) return emptyList()
    return index.documents.mapNotNull { document ->
        val track = document.track
        var best: Int? = null
        listOf(track.title, track.artist, track.album).forEachIndexed { field, value ->
            // A field with an indexed form has letters or digits.
            if (document.fields[field] != null) return@forEachIndexed
            val name = value?.trim() ?: return@forEachIndexed
            if (!name.startsWith(needle, ignoreCase = true)) return@forEachIndexed
            val rank = FIELD_TIERS[field] * 2 + if (name.length == needle.length) 0 else 1
            if (best == null || rank < best!!) best = rank
        }
        best?.let { it to document }
    }
        .sortedWith(compareBy({ it.first }, { it.second.libraryOrder }))
        .take(SEARCH_RESULT_LIMIT)
        .map { it.second.track }
}

/**
 * Within a lexical-rank tier, order by play affinity (plays × recency decay) then name — a
 * frequently/recently played match floats to the top of its group. The rank itself keeps the
 * exact/prefix tiers pinned above deeper substring/fuzzy matches, so an exact title is never
 * buried under a more-played substring hit.
 */
private fun lexicalRanking(
    index: SearchIndex,
    normalizedNeedle: String,
    /** The query with its hyphens and slashes read as spaces, where that is another reading ([spacedSearchText]). */
    spacedNeedle: String?,
    stats: Map<TrackId, TrackStats>,
    nowMs: Long,
    checkCancelled: () -> Unit,
): List<RankedTrack> {
    val queryTokens = searchTokens(normalizedNeedle)
    val spacedQuery = spacedNeedle?.let(::SpacedQuery)
    return index.documents.mapIndexedNotNull { documentIndex, document ->
        if (documentIndex % CANCELLATION_CHECK_INTERVAL == 0) checkCancelled()
        val joined = document.lexicalRank(normalizedNeedle, queryTokens)
        val spaced = spacedQuery?.let { query ->
            val phrase = document.phraseRank(query)
            val words = document.wholeWordsRank(query.words)
            if (phrase != null && words != null) minOf(phrase, words) else phrase ?: words
        }
        // The better of the two readings.
        val found = if (joined != null && spaced != null) minOf(joined, spaced) else joined ?: spaced
        (found ?: document.unfinishedPhRank(normalizedNeedle, queryTokens))?.let { rank ->
            val stat = stats[document.track.id]
            RankedTrack(
                track = document.track,
                rank = rank,
                // By listens, not starts: a track skipped five times this week climbed above one heard through.
                affinity = SearchAffinity.affinity(stat?.listens ?: 0, stat?.lastListenedAtMs ?: 0L, nowMs),
                nameKey = document.fields.firstOrNull { it != null } ?: "",
                libraryOrder = document.libraryOrder,
            )
        }
    }.sortedWith(
        compareBy<RankedTrack> { it.rank }
            .thenByDescending { it.affinity }
            .thenBy { it.nameKey }
            .thenBy { it.libraryOrder },
    )
}

/**
 * Confidence gate for the semantic ("Sounds like") tier, ported from the validated absolute rule:
 * show the section only when `cos_top1 >= MIN_TOP1` AND `cos_top1 − mean(cos[BG_LO:BG_HI]) >=
 * MIN_MARGIN`. The margin against the deep background band — not the near neighbours — is what kills
 * diffuse "blob" false positives (a diffuse match has a high background mean; a real cluster sits
 * far above its tail). With fewer than [BG_HI] scored candidates the band can't be measured, so the
 * section declines rather than guess. [ranked] must be sorted by score descending (as the engine
 * returns it); when the gate fires the top [TOP_K] eligible rows are shown. A year restriction
 * filters before that cap, and its own best match must clear the confidence gate against the
 * original background. Strong matches from other years cannot lend it false confidence. Eligible
 * rows come only from above the background band: below it they are the noise the gate measures.
 */
internal object SemanticGate {
    const val MIN_TOP1 = 0.45f
    const val MIN_MARGIN = 0.22f
    const val BG_LO = 50
    const val BG_HI = 150
    const val TOP_K = 10

    fun gate(
        ranked: List<ScoredTrack>,
        eligible: (ScoredTrack) -> Boolean = { true },
    ): List<ScoredTrack> {
        if (ranked.size < BG_HI) return emptyList()
        val candidates = ranked.asSequence().take(BG_LO).filter(eligible).take(TOP_K).toList()
        val top1 = candidates.firstOrNull()?.score ?: return emptyList()
        var bgSum = 0.0
        for (i in BG_LO until BG_HI) bgSum += ranked[i].score
        val bgMean = (bgSum / (BG_HI - BG_LO)).toFloat()
        if (top1 < MIN_TOP1 || top1 - bgMean < MIN_MARGIN) return emptyList()
        return candidates
    }
}

/**
 * Affinity for a lexical result group: `plays × 2^(−ageDays / HALF_LIFE_DAYS)`. Recent plays count
 * for more, and a never-played track scores exactly 0 so unheard matches keep their alphabetical
 * order among themselves.
 */
internal object SearchAffinity {
    const val HALF_LIFE_DAYS = 30.0
    private const val DAY_MS = 24L * 60L * 60L * 1000L

    fun affinity(plays: Int, lastPlayedAtMs: Long, nowMs: Long): Double {
        if (plays <= 0) return 0.0
        val ageDays = ((nowMs - lastPlayedAtMs).coerceAtLeast(0L)).toDouble() / DAY_MS
        return plays * 2.0.pow(-ageDays / HALF_LIFE_DAYS)
    }
}

/**
 * Field-major rank: WHERE the query matched outranks HOW well it matched. A query in the TITLE
 * beats any artist/album match, which beats a genre match — someone typing "young" wants
 * "Forever Young" before the discography of an artist named Young. Within a field tier the
 * match quality orders as before: 0 exact, 1 prefix, 2 token-prefix, 3 word-family/typo,
 * 4 substring. Smaller is better; null is no match anywhere.
 */
private fun SearchDocument.lexicalRank(
    normalizedNeedle: String,
    queryTokens: List<String>,
): Int? {
    var best: Int? = null
    for (fieldIndex in fields.indices) {
        val field = fields[fieldIndex] ?: continue
        val quality = fieldQuality(
            field, fieldTokens[fieldIndex], spacedFields[fieldIndex], spacedTokens[fieldIndex], normalizedNeedle, queryTokens,
        ) ?: continue
        val rank = FIELD_TIERS[fieldIndex] * QUALITY_SPAN + quality
        if (best == null || rank < best) best = rank
    }
    // A recording query can span metadata fields: "eminem mockingbird" must match
    // artist + title. Genre is excluded so an unrelated genre tag cannot identify a song.
    if (queryTokens.size > 1) {
        val identityTokens = fieldTokens.take(3).flatten() + spacedTokens.take(3).flatten()
        // A typed "and" stands for the ampersand of a name here too ("simon and garfunkel the boxer"): the word
        // is in no field's words (see SearchIndex.build), only in the phrase a field is read as ([spokenAnd]).
        if (queryTokens.indices.all { at ->
                identityTokens.any { it.startsWith(queryTokens[at]) } || (queryTokens[at] == "and" && spokenAnd(queryTokens, at))
            }
        ) {
            val titleTokens = fieldTokens[0]
            val spacedTitle = spacedTokens[0]
            val completeTitle = (titleTokens.isNotEmpty() && titleTokens.all { it in queryTokens }) ||
                (spacedTitle.isNotEmpty() && spacedTitle.all { it in queryTokens })
            val touchesTitle = queryTokens.any { query ->
                titleTokens.any { it.startsWith(query) } || spacedTitle.any { it.startsWith(query) }
            }
            val rank = when {
                completeTitle -> 0
                touchesTitle -> 2
                else -> QUALITY_SPAN + 2
            }
            if (best == null || rank < best) best = rank
        }
    }
    return best
}

/**
 * The rank of a query read with its hyphens and slashes as spaces ([spacedSearchText]), where a field holds that
 * phrase as whole words: the field is it, starts with it, or has it inside. Only as a phrase. Read as loose words
 * the way a typed query is, "a-ha" was "a" and "ha", which every title with a word in "ha…" beside any word in
 * "a…" matched across its fields, and the band itself was pushed off the list.
 *
 * A phrase whose last word is still being typed ("wu-ta" on the way to "wu-tang") is found too, as the weakest
 * match there is ([UNFINISHED_PHRASE_RANK]): the list must not empty between two keystrokes, and a name typed in
 * full ("a-ha") stays above a title that only begins the same way ("A Hard Day's Night").
 */
private fun SearchDocument.phraseRank(query: SpacedQuery): Int? {
    var best: Int? = null
    var unfinished = false
    for (fieldIndex in fields.indices) {
        val quality = minOfNotNull(
            fields[fieldIndex]?.let(query::quality),
            spacedFields[fieldIndex]?.let(query::quality),
        )
        if (quality == null) {
            if (!unfinished) {
                unfinished = fields[fieldIndex]?.let(query::begins) == true || spacedFields[fieldIndex]?.let(query::begins) == true
            }
            continue
        }
        val rank = FIELD_TIERS[fieldIndex] * QUALITY_SPAN + quality
        if (best == null || rank < best) best = rank
    }
    return best ?: UNFINISHED_PHRASE_RANK.takeIf { unfinished }
}

/**
 * The rank of a query typed up to the "p" of a "ph". The fold makes one "f" of that pair, so "alp" on the way to
 * "alphaville" began no word of the index, and the song that "al" and "alph" find was gone for one letter in between.
 * As with an unfinished phrase the weakest match there is, and only where the name itself is written with a "ph":
 * "step" is no beginning of "Stefani". Letters inside a word count as they do for any query: "morp" of "Metamorphosis".
 */
private fun SearchDocument.unfinishedPhRank(normalizedNeedle: String, queryTokens: List<String>): Int? {
    val last = queryTokens.lastOrNull()?.takeIf { it.endsWith('p') } ?: return null
    val folded = last.dropLast(1) + "f"
    fun begins(field: Int, word: String) =
        fieldTokens[field].any { it.startsWith(word) } || spacedTokens[field].any { it.startsWith(word) }
    // A genre does not take part in a query of several words, as in [lexicalRank].
    val searched = if (queryTokens.size == 1) fields.indices else 0..2
    val written = listOf(track.title, track.artist, track.album, track.genre)
    val foldedNeedle = normalizedNeedle.dropLast(1) + "f"
    if (fields.indices.any { field ->
            fields[field]?.contains(foldedNeedle) == true &&
                written[field]?.let { name -> writtenReadings(name).any { normalizedNeedle in it } } == true
        }
    ) {
        return UNFINISHED_PHRASE_RANK
    }
    if (searched.none { field ->
            begins(field, folded) &&
                written[field]?.let { name -> writtenReadings(name).any { it.startsWith(last) || " $last" in it } } == true
        }
    ) {
        return null
    }
    val others = queryTokens.dropLast(1)
    if (!others.indices.all { at -> searched.any { begins(it, others[at]) } || (others[at] == "and" && spokenAnd(queryTokens, at)) }) return null
    return UNFINISHED_PHRASE_RANK
}

/** [name] in both readings of the index, its "ph" left as it is: folded letter by letter, no pair is made one. */
internal fun writtenReadings(name: String): List<String> {
    fun read(joiners: String) = buildString {
        for (letter in name) {
            if (letter in joiners) append(' ')
            for (folded in SearchFold.fold(letter.toString())) {
                if (folded.isLetterOrDigit() || folded.isCombiningMark()) append(folded)
                else if (isNotEmpty() && last() != ' ') append(' ')
            }
        }
    }
    return if (name.any { it in SEARCH_JOINERS }) listOf(read(""), read(SEARCH_JOINERS)) else listOf(read(""))
}

private fun minOfNotNull(first: Int?, second: Int?): Int? =
    if (first != null && second != null) minOf(first, second) else first ?: second

/**
 * A query read with its hyphens and slashes as spaces, with what every document is asked about it made once: this
 * runs for each field of each track at each keystroke.
 */
private class SpacedQuery(val phrase: String) {
    val words: List<String> = searchTokens(phrase)
    private val atStart = "$phrase "
    private val atEnd = " $phrase"
    private val inside = " $phrase "

    /** 0 the whole of [text], 1 its first words, 4 words inside it; null when it does not hold the phrase. */
    fun quality(text: String): Int? = when {
        text == phrase -> 0
        text.startsWith(atStart) -> 1
        text.endsWith(atEnd) || text.contains(inside) -> 4
        else -> null
    }

    /** Whether [text] holds the phrase with its last word still unfinished. */
    fun begins(text: String): Boolean = text.startsWith(phrase) || text.contains(atEnd)
}

/**
 * Whether the "and" at [at] of [queryTokens] is the ampersand of a name: a field read with "&" as "and" holds it
 * beside the query's word before or after it ("simon and", "and garfunkel"). Not any ampersand anywhere: "black and
 * white" is not "White Christmas" by "Black Eyed Peas & Friends".
 */
private fun SearchDocument.spokenAnd(queryTokens: List<String>, at: Int): Boolean {
    val before = queryTokens.getOrNull(at - 1)
    val after = queryTokens.getOrNull(at + 1)
    for (fieldIndex in 0 until 3) {
        val spaced = spacedFields[fieldIndex] ?: continue
        if (before != null && (spaced.startsWith("$before and ") || spaced.contains(" $before and "))) return true
        if (after != null && (spaced.contains(" and $after"))) return true
    }
    return false
}

/**
 * The rank of a query read with its hyphens and slashes as spaces whose words are spread over the title, the
 * artist and the album, as [lexicalRank] lets a typed query be ("anti-hero taylor" for "Anti Hero" by Taylor
 * Swift, "ac/dc thunderstruck" for "AC DC"). Each word must be a whole word of a field, not the start of one:
 * that is what keeps the "a" and "ha" of "a-ha" from finding "Hallelujah" by Alexandra Burke.
 *
 * From three words on. A hyphenated pair alone ("go-go", "x-ray", "a-ha") names no recording across fields: it
 * was any title with the word "go", or Lil Nas X with Billy Ray Cyrus, above the band it names. A pair is looked
 * for as a phrase only ([phraseRank]).
 */
private fun SearchDocument.wholeWordsRank(words: List<String>): Int? {
    if (words.size < 3) return null
    fun held(word: String, field: Int) = word in fieldTokens[field] || word in spacedTokens[field]
    if (!words.all { held(it, 0) || held(it, 1) || held(it, 2) }) return null
    val title = fieldTokens[0]
    val spacedTitle = spacedTokens[0]
    val completeTitle = (title.isNotEmpty() && title.all { it in words }) ||
        (spacedTitle.isNotEmpty() && spacedTitle.all { it in words })
    return when {
        completeTitle -> 0
        words.any { held(it, 0) } -> 2
        else -> QUALITY_SPAN + 2
    }
}

/** Title first; artist and album share a tier ("or" in the spec is deliberate); genre last. */
private val FIELD_TIERS = intArrayOf(0, 1, 1, 2)
private const val QUALITY_SPAN = 5

/** Below every other match: the last field tier's weakest quality. */
private const val UNFINISHED_PHRASE_RANK = 2 * QUALITY_SPAN + 4

/**
 * How well the query matches one field. The field is read both ways it can be typed: as the fold leaves it
 * ([field], [tokens]: "Anti-Hero" is "antihero") and, where it holds a hyphen, a slash or an underscore, with those
 * as spaces ([spaced], [spacedTokens]: "anti hero"; null and empty otherwise). The better reading counts.
 */
private fun fieldQuality(
    field: String,
    tokens: List<String>,
    spaced: String?,
    spacedTokens: List<String>,
    normalizedNeedle: String,
    queryTokens: List<String>,
): Int? {
    if (field == normalizedNeedle || spaced == normalizedNeedle) return 0
    if (field.startsWith(normalizedNeedle) || spaced?.startsWith(normalizedNeedle) == true) return 1
    if (tokens.any { it.startsWith(normalizedNeedle) } || spacedTokens.any { it.startsWith(normalizedNeedle) }) return 2
    if (queryTokens.isNotEmpty() &&
        queryTokens.all { queryToken ->
            tokens.any { fieldToken -> relatedSearchTokens(queryToken, fieldToken) } ||
                spacedTokens.any { fieldToken -> relatedSearchTokens(queryToken, fieldToken) }
        }
    ) {
        return 3
    }
    // Inside the spaced reading only a query of several words is looked for: one word found there and not in the
    // field itself is nearly always a piece of the "and" an ampersand is read as.
    if (field.contains(normalizedNeedle) || (' ' in normalizedNeedle && spaced?.contains(normalizedNeedle) == true)) return 4
    return null
}

/**
 * [value] normalized with its hyphens, slashes and underscores read as spaces, or null where that is the reading
 * [normalized] already gives. The fold deletes ASCII punctuation, which joins "Anti-Hero" into one word; typed
 * "anti hero", "wu tang", "hip hop" or "ac dc", or as an untagged file's name with spaces for its underscores, the
 * name found nothing.
 */
private fun spacedSearchText(value: String?, normalized: String?, spoken: Boolean = true): String? {
    if (value == null || normalized == null) return null
    val said = spoken && ('&' in value || SPACED_PLUS in value)
    if (!said && value.none { it in SEARCH_JOINERS }) return null
    // "&" and a "+" that stands between two words are said "and", and typed so: "simon and garfunkel",
    // "florence and the machine". The fold deletes both signs, so the word found nothing.
    val text = if (said) value.replace(SPACED_PLUS, " and ").replace("&", " and ") else value
    val spaced = normalizeSearchText(text.map { if (it in SEARCH_JOINERS) ' ' else it }.joinToString(""))
    return spaced.takeIf { it.isNotEmpty() && it != normalized }
}

private const val SEARCH_JOINERS = "-/_\u2010\u2011"
private const val SPACED_PLUS = " + "

// Fold first (NFD diacritic strip + Cyrillic→Latin transliteration, applied symmetrically to the
// index and the query), then collapse the folded text to single-spaced alphanumeric tokens. The
// fold is what lets a Latin-keyboard query reach non-Latin metadata; the collapse keeps the tokens
// and edit-distance inputs the fuzzy matcher already expects.
internal fun normalizeSearchText(value: String): String = buildString(value.length) {
    var previousSpace = true
    SearchFold.fold(value).forEach { character ->
        when {
            character.isLetterOrDigit() -> {
                append(character)
                previousSpace = false
            }
            // A mark the fold kept is part of the letter before it (a kana voicing mark, an Indic vowel sign):
            // read as a separator it broke the word into single consonants. One with no letter before it is dropped.
            character.isCombiningMark() -> if (!previousSpace) append(character)
            !previousSpace -> {
                append(' ')
                previousSpace = true
            }
        }
    }
    if (isNotEmpty() && last() == ' ') setLength(length - 1)
}

private fun Char.isCombiningMark(): Boolean = when (category) {
    CharCategory.NON_SPACING_MARK, CharCategory.COMBINING_SPACING_MARK, CharCategory.ENCLOSING_MARK -> true
    else -> false
}

private fun searchTokens(value: String): List<String> =
    value.split(' ').filter { it.isNotBlank() }

private fun relatedSearchTokens(queryToken: String, fieldToken: String): Boolean {
    if (queryToken == fieldToken) return true
    // Typing progressively: the query being a prefix of a real word is kinship at any length.
    if (fieldToken.startsWith(queryToken)) return true
    // The reverse only counts when the field token is a word, not an initial: a 1-2 letter
    // token ("t" from "Mousse T.") would otherwise claim kinship with EVERY query it starts.
    if (fieldToken.length >= 3 && queryToken.startsWith(fieldToken)) return true
    if (queryToken.length < 4 || fieldToken.length < 4 ||
        queryToken.first() != fieldToken.first()
    ) {
        return false
    }
    val allowedEdits = if (maxOf(queryToken.length, fieldToken.length) >= 8) 2 else 1
    return editDistanceAtMost(queryToken, fieldToken, allowedEdits)
}

private fun editDistanceAtMost(left: String, right: String, limit: Int): Boolean {
    if (kotlin.math.abs(left.length - right.length) > limit) return false
    var previous = IntArray(right.length + 1) { it }
    for (leftIndex in left.indices) {
        val current = IntArray(right.length + 1)
        current[0] = leftIndex + 1
        var rowMinimum = current[0]
        for (rightIndex in right.indices) {
            current[rightIndex + 1] = minOf(
                current[rightIndex] + 1,
                previous[rightIndex + 1] + 1,
                previous[rightIndex] + if (left[leftIndex] == right[rightIndex]) 0 else 1,
            )
            rowMinimum = minOf(rowMinimum, current[rightIndex + 1])
        }
        if (rowMinimum > limit) return false
        previous = current
    }
    return previous[right.length] <= limit
}

private data class RankedTrack(
    val track: TrackDescriptor,
    val rank: Int,
    val affinity: Double,
    val nameKey: String,
    val libraryOrder: Int,
)

private data class SearchDocument(
    val track: TrackDescriptor,
    val fields: List<String?>,
    val fieldTokens: List<List<String>>,
    /** Per field, its other reading ([spacedSearchText]) and that reading's tokens; null and empty for most. */
    val spacedFields: List<String?>,
    val spacedTokens: List<List<String>>,
    val libraryOrder: Int,
)

private class SearchIndex private constructor(
    val songs: List<TrackDescriptor>,
    val documents: List<SearchDocument>,
    val byId: Map<TrackId, TrackDescriptor>,
) {
    companion object {
        /** One value of one field, read for search once: an artist, an album or a genre is on many tracks. */
        private class Read(val field: String?, val tokens: List<String>, val spaced: String?, val spacedTokens: List<String>)

        fun build(songs: List<TrackDescriptor>): SearchIndex {
            // An album's name is on every one of its tracks, an artist's on all of theirs, a genre's on
            // thousands: each was normalised and split anew for every track, and every track kept its own
            // copy. Each distinct value is read once and shared between the tracks that carry it.
            val read = HashMap<String, Read>()
            fun read(value: String?): Read? = value?.let { raw ->
                read.getOrPut(raw) {
                    val field = normalizeSearchText(raw).takeIf { it.isNotEmpty() }
                    val spaced = spacedSearchText(raw, field)
                    // The words of the spaced reading leave the spoken "and" out: it is found as part of the
                    // phrase ("simon and garfunkel"), and as a word of its own it made every name with an
                    // ampersand a match for a query that only begins "an…".
                    val words = spacedSearchText(raw, field, spoken = false)
                    Read(field, field?.let(::searchTokens).orEmpty(), spaced, words?.let(::searchTokens).orEmpty())
                }
            }
            val documents = songs.mapIndexed { index, track ->
                // POSITIONAL on purpose: index 0 is always the title, 1 the artist, 2 the album,
                // 3 the genre — the rank is field-major and must know which field matched.
                val values = listOf(read(track.title), read(track.artist), read(track.album), read(track.genre))
                val plain = values.all { it?.spaced == null }
                SearchDocument(
                    track = track,
                    fields = values.map { it?.field },
                    fieldTokens = values.map { it?.tokens.orEmpty() },
                    spacedFields = if (plain) NO_SPACED_FIELDS else values.map { it?.spaced },
                    spacedTokens = if (plain) NO_SPACED_TOKENS else values.map { it?.spacedTokens.orEmpty() },
                    libraryOrder = index,
                )
            }
            return SearchIndex(songs, documents, songs.associateById())
        }
    }
}

/** Shared by every document none of whose four fields has another reading. */
private val NO_SPACED_FIELDS: List<String?> = listOf(null, null, null, null)
private val NO_SPACED_TOKENS: List<List<String>> = listOf(emptyList(), emptyList(), emptyList(), emptyList())

private const val MIN_SEMANTIC_QUERY_CHARS = 2
private const val SEMANTIC_DEBOUNCE_MS = 180L

/** Avoid flashing progress UI for local searches that complete before somebody can perceive it. */
private const val SEARCH_PROGRESS_DELAY_MS = 140L
// The confidence gate measures a background band up to rank [SemanticGate.BG_HI]; fetch enough
// candidates to fill it, or the section always declines. 200 gives the band real headroom.
private const val SEMANTIC_CANDIDATE_LIMIT = 200
private const val SEMANTIC_RESULT_LIMIT = 24
internal const val SEARCH_RESULT_LIMIT = 80
private const val CANCELLATION_CHECK_INTERVAL = 32

/** The query is kept in the saved state, which a pasted book would overflow; no title is near this long. */
internal const val MAX_SEARCH_QUERY = 1_000

internal fun TextFieldValue.withinSearchLimit(): TextFieldValue =
    if (text.length <= MAX_SEARCH_QUERY) this else TextFieldValue(text.take(MAX_SEARCH_QUERY), TextRange(MAX_SEARCH_QUERY))
