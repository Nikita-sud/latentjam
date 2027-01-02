/*
 * Copyright (c) 2026 LatentJam Project
 * SPDX-License-Identifier: Apache-2.0
 */
package io.github.nikitasud.latentjam.app

import androidx.compose.foundation.background
import androidx.compose.foundation.border
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.IntrinsicSize
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.fillMaxHeight
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.height
import androidx.compose.foundation.layout.heightIn
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.widthIn
import androidx.compose.foundation.selection.selectable
import androidx.compose.foundation.selection.selectableGroup
import androidx.compose.foundation.shape.CircleShape
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.Text
import androidx.compose.runtime.Composable
import androidx.compose.runtime.Immutable
import androidx.compose.runtime.collectAsState
import androidx.compose.runtime.getValue
import androidx.compose.runtime.remember
import androidx.compose.runtime.rememberUpdatedState
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.clip
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.graphics.graphicsLayer
import androidx.compose.ui.semantics.Role
import androidx.compose.ui.text.style.TextAlign
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.unit.dp
import io.github.nikitasud.latentjam.app.generated.resources.Res
import io.github.nikitasud.latentjam.app.generated.resources.count_artists
import io.github.nikitasud.latentjam.app.generated.resources.count_tracks
import io.github.nikitasud.latentjam.app.generated.resources.tab_albums
import io.github.nikitasud.latentjam.app.generated.resources.tab_artists
import io.github.nikitasud.latentjam.app.generated.resources.tab_tracks
import io.github.nikitasud.latentjam.app.generated.resources.track_unknown_album
import io.github.nikitasud.latentjam.app.generated.resources.track_unknown_artist
import io.github.nikitasud.latentjam.library.AlbumSort
import io.github.nikitasud.latentjam.library.ArtistGroup
import io.github.nikitasud.latentjam.library.GenreGroup
import io.github.nikitasud.latentjam.library.LibraryCatalog
import io.github.nikitasud.latentjam.smart.TrackDescriptor
import io.github.nikitasud.latentjam.smart.TrackId
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.flow.MutableStateFlow
import kotlinx.coroutines.flow.StateFlow
import kotlinx.coroutines.withContext
import org.jetbrains.compose.resources.getPluralString
import org.jetbrains.compose.resources.getString
import org.jetbrains.compose.resources.pluralStringResource
import org.jetbrains.compose.resources.stringResource

/**
 * A step of the way down from a genre (issue #52): the genre, one of its artists, one of that artist's albums. Every
 * step holds only the songs of the steps above it. The names are the groups' own, empty for the unknown one; [album]
 * is the album's key ([LibraryCatalog.albumByKey]), empty for the artist's songs that name no album.
 */
@Immutable
data class GenrePlace(val genre: String, val artist: String? = null, val album: String? = null) {
    /** The step Back goes to; null on the genre's own page, which goes back to the tab. */
    val parent: GenrePlace?
        get() = when {
            album != null -> copy(album = null)
            artist != null -> GenrePlace(genre)
            else -> null
        }

    /** 1 for a genre, 2 for an artist within it, 3 for an album of theirs. */
    val depth: Int get() = 1 + (if (artist != null) 1 else 0) + (if (album != null) 1 else 0)

    /**
     * The page's route. The genre's is the one it always had. The deeper ones have kinds of their own, which an
     * earlier build does not know and so opens nothing for; the lengths keep any names apart, whatever is in them.
     */
    val route: String
        get() = when {
            artist == null -> "genre:$genre"
            album == null -> "$GENRE_ARTIST_ROUTE${genre.length}:$genre$artist"
            else -> "$GENRE_ALBUM_ROUTE${genre.length}:${artist.length}:$genre$artist$album"
        }

    companion object {
        /** The place [route] names; null when it is no genre page's, or damaged. */
        fun of(route: String): GenrePlace? = when {
            route.startsWith("genre:") -> GenrePlace(route.removePrefix("genre:"))
            route.startsWith(GENRE_ARTIST_ROUTE) -> route.removePrefix(GENRE_ARTIST_ROUTE).let { rest ->
                val length = rest.lengthField() ?: return null
                val names = rest.substringAfter(':')
                if (length > names.length) null else GenrePlace(names.take(length), names.drop(length))
            }
            route.startsWith(GENRE_ALBUM_ROUTE) -> route.removePrefix(GENRE_ALBUM_ROUTE).let { rest ->
                val genre = rest.lengthField() ?: return null
                val afterGenre = rest.substringAfter(':')
                val artist = afterGenre.lengthField() ?: return null
                val names = afterGenre.substringAfter(':')
                if (genre > names.length || artist > names.length - genre) return null
                GenrePlace(names.take(genre), names.substring(genre, genre + artist), names.drop(genre + artist))
            }
            else -> null
        }

        private fun String.lengthField(): Int? =
            substringBefore(':', missingDelimiterValue = "").toIntOrNull()?.takeIf { it >= 0 }
    }
}

internal const val GENRE_ARTIST_ROUTE = "genreartist:"
internal const val GENRE_ALBUM_ROUTE = "genrealbum:"

/** An album's page, whole or only its songs of a genre: numbered songs under the album's artist and year. */
internal val CollectionSelection.isAlbumPage: Boolean
    get() = routeId.startsWith("album:") || routeId.startsWith(GENRE_ALBUM_ROUTE)

/** A page laid out by an artist's albums: the artist's, or the artist's within a genre. */
internal val CollectionSelection.isArtistPage: Boolean
    get() = routeId.startsWith("artist:") || routeId.startsWith(GENRE_ARTIST_ROUTE)

/** Where a list stands: its first shown item and how far that one is scrolled past. */
@Immutable
data class ListPlace(val index: Int, val offset: Int)

/** What a genre page lists: the groups below it (its artists; an artist's albums) or its songs. */
enum class GenreView { GROUPS, SONGS }

/** The listener's view of the two steps that have one: a genre, and an artist within a genre. */
@Immutable
data class GenreViews(val genre: GenreView = GenreView.GROUPS, val artist: GenreView = GenreView.GROUPS) {
    fun at(place: GenrePlace): GenreView = if (place.artist == null) genre else artist

    fun with(place: GenrePlace, view: GenreView): GenreViews =
        if (place.artist == null) copy(genre = view) else copy(artist = view)

    fun persisted(): String = "${genre.name},${artist.name}"

    companion object {
        fun fromPersisted(value: String?): GenreViews {
            val views = value.orEmpty().split(',').map { name -> GenreView.entries.firstOrNull { it.name == name } }
            return GenreViews(views.getOrNull(0) ?: GenreView.GROUPS, views.getOrNull(1) ?: GenreView.GROUPS)
        }
    }
}

internal val DEFAULT_GENRE_VIEWS: StateFlow<GenreViews> = MutableStateFlow(GenreViews())

/** One row of a genre page's groups; a null [name] is the unknown artist or album. */
@Immutable
internal data class GenrePageGroup(
    val place: GenrePlace,
    val name: String?,
    val tracks: List<TrackDescriptor>,
    /** How many albums an artist's [tracks] are in; null on an album's row. */
    val albumCount: Int?,
)

/**
 * The rows below this page: a genre's artists, or the albums of an artist within one. Null on every other page, and
 * for an artist whose songs of the genre are all in one album: a list of one album would only be one more tap.
 */
internal fun CollectionSelection.genreGroups(): List<GenrePageGroup>? {
    val at = place ?: return null
    return when {
        at.artist == null -> artists?.map { artist ->
            GenrePageGroup(at.copy(artist = artist.name.orEmpty()), artist.name, artist.tracks, artist.albumCount)
        }
        at.album == null -> sections?.map { album ->
            GenrePageGroup(at.copy(album = albumKeys[album.tracks.first().id].orEmpty()), album.railTitle, album.tracks, null)
        }
        else -> null
    }
}

/** The letters beside [groups]: names in alphabetical order have them, albums by year do not. */
internal fun CollectionSelection.genreGroupsRail(groups: List<GenrePageGroup>): CollectionRailPresentation {
    val alphabetical = place?.artist == null || railMode == CollectionRailMode.SECTION_TITLES
    if (!alphabetical) return CollectionRailPresentation(RailIndex(emptyList(), emptyList()), emptyList())
    val rail = railIndexOf(groups) { it.name }
    return CollectionRailPresentation(
        // The page's header is the list's first item.
        rail = rail.copy(startIndexes = rail.startIndexes.map { it + 1 }),
        artworkKeys = RailArtworkKeys(1 + groups.size) { row -> groups.getOrNull(row - 1)?.artworkKey() },
    )
}

internal fun GenrePageGroup.artworkKey(): ArtworkLoadKey? =
    tracks.firstNotNullOfOrNull { it.artworkUri }?.let { ArtworkLoadKey(itemId = place.route, uri = it) }

/** This artist with only the tracks [retain] keeps, the albums counted again; null when none is left. */
internal fun ArtistGroup.keeping(retain: (TrackDescriptor) -> Boolean): ArtistGroup? {
    val kept = tracks.indices.filter { retain(tracks[it]) }
    if (kept.isEmpty()) return null
    if (kept.size == tracks.size) return this
    val keys = kept.map { albumKeys.getOrNull(it) }
    return copy(tracks = kept.map(tracks::get), albumCount = keys.filterNotNull().distinct().size, albumKeys = keys)
}

/** The artists of [ids], A to Z, each with only those songs. A song of several artists is under each of them. */
internal fun LibraryCatalog.artistsOf(ids: Set<TrackId>): List<ArtistGroup> =
    artists.mapNotNull { artist -> artist.keeping { it.id in ids } }

/**
 * The page at [place], from this library. Null when the library no longer has it.
 *
 * An album all of whose songs are the artist's and of the genre opens as the album it is, under its own route, so what
 * is played from it is remembered as that album; only the way back differs.
 */
internal suspend fun LibraryCatalog.genrePage(place: GenrePlace, albumOrder: SortChoice<AlbumSort>): CollectionSelection? {
    val genre = genreByName(place.genre) ?: return null
    if (place.artist == null) return genre.toSelection().withGenreArtists(this)
    val artist = withContext(Dispatchers.Default) {
        val ids = genre.tracks.mapTo(HashSet()) { it.id }
        artistByName(place.artist)?.keeping { it.id in ids }
    } ?: return null
    if (place.album == null) return artist.toSelection(albumOrder).copy(routeId = place.route, place = place)
    val album = if (place.album.isEmpty()) null else albumByKey(place.album) ?: return null
    val tracks = withContext(Dispatchers.Default) {
        LibraryCatalog.inAlbumOrder(
            artist.tracks.filterIndexed { index, _ -> artist.albumKeys.getOrNull(index) == album?.key },
        )
    }
    if (tracks.isEmpty()) return null
    if (album != null && tracks.size == album.tracks.size) return album.toSelection().copy(place = place)
    return CollectionSelection(
        title = album?.title ?: getString(Res.string.track_unknown_album),
        subtitle = if (album != null) album.artist else artist.name ?: getString(Res.string.track_unknown_artist),
        artworkUri = tracks.firstNotNullOfOrNull { it.artworkUri },
        tracks = tracks,
        railMode = trackRailModeFor(tracks),
        allowsTrackSelection = true,
        routeId = place.route,
        place = place,
    )
}

/** The page at [place], or at the nearest step above it that the library still has. */
internal suspend fun LibraryCatalog.nearestGenrePage(
    place: GenrePlace,
    albumOrder: SortChoice<AlbumSort>,
): CollectionSelection? = generateSequence(place) { it.parent }.toList()
    .firstNotNullOfOrNull { genrePage(it, albumOrder) }

/** A genre's page with the artists of the songs it holds, as [catalog] reads them. */
internal suspend fun CollectionSelection.withGenreArtists(catalog: LibraryCatalog): CollectionSelection {
    val artists = withContext(Dispatchers.Default) { catalog.artistsOf(tracks.mapTo(HashSet()) { it.id }) }
    return copy(
        artists = artists,
        place = GenrePlace(routeId.removePrefix("genre:")),
        subtitle = genreSubtitle(artists.size, tracks.size),
    )
}

internal suspend fun genreSubtitle(artists: Int, tracks: Int): String =
    getPluralString(Res.plurals.count_artists, artists, artists) + SUBTITLE_SEPARATOR + trackCountLabel(tracks)

/**
 * An open page of a genre after a tag edit, laid out again as the library reads it now. A genre renamed is followed to
 * where most of the page's songs went, as an artist's page is; what the library no longer has keeps its songs.
 */
internal suspend fun CollectionSelection.refreshedGenrePage(
    catalog: LibraryCatalog,
    albumOrder: SortChoice<AlbumSort>,
): CollectionSelection {
    val at = place
    if (at != null) {
        catalog.genrePage(at, albumOrder)?.let { return it }
        val ids = tracks.mapTo(HashSet()) { it.id }
        if (at.artist == null) {
            val followed = withContext(Dispatchers.Default) { catalog.genreHoldingMostOf(ids) }
            if (followed != null) return genrePageOf(followed, catalog, albumOrder)
        } else if (at.album != null && routeId.startsWith("album:")) {
            refreshedAlbum(catalog, ids)?.let { return it.toSelection() }
        }
    }
    return withFreshTracks(catalog.songs.associateBy { it.id })
}

internal fun LibraryCatalog.genreHoldingMostOf(ids: Set<TrackId>): GenreGroup? = genres
    .map { genre -> genre to genre.tracks.count { it.id in ids } }
    .filter { it.second > 0 }
    .maxByOrNull { it.second }?.first

/** [genre]'s page; before the catalog is there, as the list of songs it always was. */
internal suspend fun genrePageOf(
    genre: GenreGroup,
    catalog: LibraryCatalog?,
    albumOrder: SortChoice<AlbumSort>,
): CollectionSelection = catalog?.genrePage(GenrePlace(genre.name.orEmpty()), albumOrder) ?: genre.toSelection()

/** The page [open] rebuilt: the same page to the listener, with the same way back. */
internal fun CollectionSelection.asPageOf(open: CollectionSelection): CollectionSelection =
    copy(routeId = open.routeId, place = place ?: open.place, leftAt = open.leftAt, openAt = open.openAt)

/** This page as opened from a row of [above], whose list stood at [left]. */
internal fun CollectionSelection.openedBelow(above: CollectionSelection, left: ListPlace): CollectionSelection =
    // The row's own page can be gone by now, and [above] itself, or the page above it, stands in for it.
    if (isBelow(above) && routeId != above.routeId) copy(leftAt = above.leftAt + left) else asPageOf(above)

/** This page as Back from [below] shows it: where the listener left it. A step that is gone is passed over. */
internal fun CollectionSelection.returnedToFrom(below: CollectionSelection): CollectionSelection {
    val climbed = ((below.place?.depth ?: 0) - (place?.depth ?: 0)).coerceAtLeast(0)
    return copy(leftAt = below.leftAt.dropLast(climbed), openAt = below.leftAt.getOrNull(below.leftAt.size - climbed))
}

/** Whether going from [from] to this page goes deeper; Back from a page below this one does not. */
internal fun CollectionSelection?.isBelow(from: CollectionSelection?): Boolean {
    if (this == null) return false
    val left = from?.place ?: return true
    return place == null || generateSequence(left.parent) { it.parent }.none { it == place }
}

/** What a genre page's own controls do; the rest of the page is any collection's. */
internal class GenrePageActions(
    val views: GenreViews,
    val onViewsChange: (GenreViews) -> Unit,
    /** Opens the page of a row; the list's present place is what Back returns to. */
    val onOpen: (GenrePlace, ListPlace) -> Unit,
    /** Selects every song of a row, or lets go of them. */
    val onToggleTracks: (List<TrackDescriptor>) -> Unit,
)

@Composable
internal fun rememberGenrePageActions(
    settings: AppSettings,
    onOpen: (GenrePlace, ListPlace) -> Unit,
    onToggleTracks: (List<TrackDescriptor>) -> Unit,
): GenrePageActions {
    val views by settings.genreViews.collectAsState()
    val open by rememberUpdatedState(onOpen)
    val toggle by rememberUpdatedState(onToggleTracks)
    return remember(settings, views) {
        GenrePageActions(views, settings::setGenreViews, { place, leftAt -> open(place, leftAt) }, { toggle(it) })
    }
}

/** The part of a genre page that lists groups: which page it is, and its rows while those are what it shows. */
@Immutable
internal class GenreGroupPage private constructor(
    val place: GenrePlace,
    val shown: List<GenrePageGroup>?,
    val actions: GenrePageActions,
) {
    companion object {
        /** Null for a page with no groups to offer, which is every page but a genre's and its artists'. */
        fun of(selection: CollectionSelection, actions: GenrePageActions?): GenreGroupPage? {
            val place = selection.place ?: return null
            if (actions == null) return null
            val hasGroups = when {
                place.artist == null -> selection.artists != null
                place.album == null -> selection.sections != null
                else -> false
            }
            if (!hasGroups) return null
            val shown = if (actions.views.at(place) == GenreView.GROUPS) selection.genreGroups() else null
            return GenreGroupPage(place, shown, actions)
        }
    }
}

/** The groups or the songs, as two named segments of one outlined pill. */
@Composable
internal fun GenreViewToggle(
    place: GenrePlace,
    view: GenreView,
    enabled: Boolean,
    onChange: (GenreView) -> Unit,
    modifier: Modifier = Modifier,
) {
    Row(
        modifier = modifier
            .widthIn(max = 360.dp)
            .fillMaxWidth()
            .height(IntrinsicSize.Min)
            .graphicsLayer { alpha = if (enabled) 1f else 0.38f }
            .border(1.dp, MaterialTheme.colorScheme.outlineVariant, CircleShape)
            .clip(CircleShape)
            .selectableGroup(),
    ) {
        val groups = stringResource(if (place.artist == null) Res.string.tab_artists else Res.string.tab_albums)
        val songs = stringResource(Res.string.tab_tracks)
        for ((option, label) in listOf(GenreView.GROUPS to groups, GenreView.SONGS to songs)) {
            val selected = option == view
            Box(
                modifier = Modifier.weight(1f).fillMaxHeight().heightIn(min = 48.dp)
                    .selectable(
                        selected = selected,
                        enabled = enabled,
                        role = Role.RadioButton,
                        onClick = { onChange(option) },
                    )
                    .background(if (selected) MaterialTheme.colorScheme.secondaryContainer else Color.Transparent)
                    .padding(horizontal = 12.dp, vertical = 6.dp),
                contentAlignment = Alignment.Center,
            ) {
                Text(
                    text = label,
                    style = MaterialTheme.typography.labelLarge,
                    color = if (selected) {
                        MaterialTheme.colorScheme.onSecondaryContainer
                    } else {
                        MaterialTheme.colorScheme.onSurfaceVariant
                    },
                    textAlign = TextAlign.Center,
                    maxLines = 2,
                    overflow = TextOverflow.Ellipsis,
                )
            }
        }
    }
}

/** An artist's or an album's row on a genre page, as the Artists tab draws one. */
@Composable
internal fun GenrePageGroupRow(
    group: GenrePageGroup,
    selectionMode: Boolean,
    selectedTrackIds: Set<TrackId>,
    artworkReporter: ((ArtworkLoadKey, ArtworkLoadState) -> Unit)?,
    onToggleTracks: (List<TrackDescriptor>) -> Unit,
    onOpen: () -> Unit,
) {
    val artwork = remember(group) { group.artworkKey() }
    GroupRow(
        title = group.name ?: stringResource(
            if (group.albumCount != null) Res.string.track_unknown_artist else Res.string.track_unknown_album,
        ),
        subtitle = if (group.albumCount != null) {
            artistSubtitle(tracks = group.tracks.size, albums = group.albumCount)
        } else {
            listOfNotNull(
                remember(group) { if (group.name == null) null else albumYearLabel(group.tracks) },
                pluralStringResource(Res.plurals.count_tracks, group.tracks.size, group.tracks.size),
            ).joinToString(SUBTITLE_SEPARATOR)
        },
        artworkUri = artwork?.uri,
        onArtworkLoadStateChanged = artworkReporter?.let { report ->
            artwork?.let { expected -> { requestUri, state -> report(expected.copy(uri = requestUri), state) } }
        },
        onLongClick = { onToggleTracks(group.tracks) },
        selectionState = if (selectionMode) selectedTrackIds.selectsAllOf(group.tracks) else null,
    ) {
        if (selectionMode) onToggleTracks(group.tracks) else onOpen()
    }
}
