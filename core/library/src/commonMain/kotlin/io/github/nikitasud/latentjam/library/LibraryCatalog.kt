/*
 * Copyright (c) 2026 LatentJam Project
 * SPDX-License-Identifier: Apache-2.0
 */
package io.github.nikitasud.latentjam.library

import io.github.nikitasud.latentjam.library.tags.GenreTags
import io.github.nikitasud.latentjam.smart.TrackDescriptor
import io.github.nikitasud.latentjam.smart.TrackId
import io.github.nikitasud.latentjam.smart.text.nameKey

/**
 * An album as grouped from track metadata.
 *
 * @property key Stable grouping key derived from normalized album metadata.
 *   Artwork is used only to disambiguate same-named albums by different
 *   artists. This matters on iOS, where extracted artwork has historically
 *   had a per-track file URI even when every track belongs to one album.
 */
public data class AlbumGroup(
    public val key: String,
    public val title: String?,
    public val artist: String?,
    public val artworkUri: String?,
    public val tracks: List<TrackDescriptor>,
)

/**
 * An artist as grouped from track metadata (single-string artist for now).
 *
 * @property albumCount How many of the catalog's albums hold at least one of [tracks]: the titled
 *   album sections of the artist's page. Tracks that name no album count for none.
 * @property albumKeys The [AlbumGroup.key] of the album each of [tracks] is in, at that track's place; null for
 *   one that names no album. Which album a track is in is judged over the whole library and cannot be told
 *   from the artist's own tracks: the page lays them out by these.
 */
public data class ArtistGroup(
    public val name: String?,
    public val tracks: List<TrackDescriptor>,
    public val albumCount: Int,
    public val albumKeys: List<String?> = emptyList(),
)

/** A genre as grouped from track metadata (null = untagged tracks). */
public data class GenreGroup(
    public val name: String?,
    public val tracks: List<TrackDescriptor>,
)

/** A storage/source folder. [path] is the stable grouping key; [name] is its last segment. */
public data class FolderGroup(
    public val path: String,
    public val name: String,
    public val tracks: List<TrackDescriptor>,
)

/**
 * The whole library, grouped for browsing. Pure derivation from the flat
 * track list — no platform types, trivially testable.
 *
 * Sorting: albums by title, artists/genres/folders by name (case-insensitive),
 * unknown (null) buckets last; an album's tracks in release order (see [inAlbumOrder]), a
 * folder's tracks in folder order (see [inFolderOrder]), every other group's tracks by title.
 * Albums have no unknown bucket: a track that names no album is in no album, and is found among
 * the songs and among its artists', its genres' and its folder's tracks.
 */
public data class LibraryCatalog(
    public val songs: List<TrackDescriptor>,
    public val albums: List<AlbumGroup>,
    public val artists: List<ArtistGroup>,
    public val genres: List<GenreGroup>,
    public val folders: List<FolderGroup>,
) {
    /**
     * The album whose [AlbumGroup.key] is [key], or one saved by an earlier build ([currentAlbumKey]): a key kept
     * with a saved session finds its album after the way titles are read changed. Where two spellings of an artist or a
     * title were two albums and are one now, the one is also told apart otherwise (by artist, not by cover), so a key
     * no album has is last looked for as the key one of an album's own tracks would have been filed under.
     */
    public fun albumByKey(key: String): AlbumGroup? {
        albums.firstOrNull { it.key == key }?.let { return it }
        val current = currentAlbumKey(key)
        return albums.firstOrNull { it.key == current } ?: albums.filter { it.holdsTrackKeyed(current) }.singleOrNull()
    }

    /** The artist filed under [name], in whichever spelling it is shown; an empty name is the unknown artist's. */
    public fun artistByName(name: String): ArtistGroup? =
        artists.firstOrNull { it.name.orEmpty() == name } ?: nameKey(name)?.let { key -> artists.firstOrNull { nameKey(it.name) == key } }

    /** As [artistByName], for a genre. */
    public fun genreByName(name: String): GenreGroup? =
        genres.firstOrNull { it.name.orEmpty() == name } ?: nameKey(name)?.let { key -> genres.firstOrNull { nameKey(it.name) == key } }

    public companion object {

        public fun build(
            tracks: List<TrackDescriptor>,
            isKnownArtist: ((String) -> Boolean)? = null,
        ): LibraryCatalog {
            // Every grouping below orders its tracks by title, and each `sortedBy` used to
            // lowercase inside the comparator — so one title was rebuilt four times over, then
            // again on each of the O(n log n) comparisons. Keying once up front leaves the
            // comparators doing nothing but comparing. Same keys, same stable sort, same order.
            val titleKeys = HashMap<TrackId, String>(tracks.size)
            for (track in tracks) {
                titleKeys[track.id] = track.title?.lowercase() ?: UNKNOWN_LAST
            }

            fun List<TrackDescriptor>.byTitle(): List<TrackDescriptor> =
                map { it to titleKeys.getValue(it.id) }
                    .sortedBy { it.second }
                    .map { it.first }

            // Real albums first: a library assembled from loose downloads is mostly one-track
            // pseudo-albums, and alphabetizing them together drowns the actual albums the tab
            // exists to browse. Two alphabetical blocks — multi-track, then singles.
            // A track that names no album is in none: it makes no tile here, and stays on every other tab.
            val albums = tracks
                .albumGroups()
                .filterKeys { it.normalizedTitle != null }
                .map { (identity, grouped) ->
                    val ordered = inAlbumOrder(grouped)
                    AlbumGroup(
                        key = identity.stableKey(),
                        title = grouped.firstNotNullOfOrNull { it.album },
                        artist = grouped.firstNotNullOfOrNull { it.albumArtist?.takeIf(String::isNotBlank) }
                            ?: grouped.firstNotNullOfOrNull { it.artist },
                        // Songs can carry covers of their own (Android's MediaStoreArtwork): the
                        // album shows its first track's.
                        artworkUri = ordered.firstNotNullOfOrNull { it.artworkUri },
                        tracks = ordered,
                    )
                }
                .map { Triple(it, it.tracks.size < 2, SongSorting.sortKey(it.title)) }
                .sortedWith(compareBy({ it.second }, { it.third }))
                .map { it.first }

            // The album each track landed in, so an artist's album count is the albums of that
            // artist's own tracks — the same set the artist's page lays out by album. It used to be
            // looked up by the raw album-artist string, which missed "the beatles" beside
            // "The Beatles" and gave a featured artist 0 for every album they appear on.
            val albumKeysByTrack = HashMap<TrackId, String>(tracks.size)
            for (album in albums) {
                for (track in album.tracks) albumKeysByTrack[track.id] = album.key
            }

            // A collaboration belongs to EVERY credited artist: the tags' ARTISTS list is
            // authoritative when read. Otherwise the display credit is split where an artist
            // list confirms it ([ArtistCredits]); without one, only at semicolons, the list
            // separator by convention, because guessing "feat." or "&" apart blind ruins band
            // names. Spellings that differ in case, spacing or Unicode form ([nameKey]) collapse to one
            // group, shown as the first of them is tagged.
            val displayCredits = HashMap<String, List<String>>()
            val artists = tracks
                .flatMap { track ->
                    val credits: List<String?> = track.artists.ifEmpty {
                        val artist = track.artist ?: return@ifEmpty listOf(null)
                        displayCredits.getOrPut(artist) { ArtistCredits.of(emptyList(), artist, isKnownArtist) }
                    }
                    credits.map { it to track }
                }
                .groupBy { (name, _) -> nameKey(name) ?: name }
                .map { (_, entries) ->
                    val name = entries.first().first
                    val artistTracks = entries.map { it.second }.distinct().byTitle()
                    val albumKeys = artistTracks.map { albumKeysByTrack[it.id] }
                    ArtistGroup(
                        name = name,
                        tracks = artistTracks,
                        albumCount = albumKeys.filterNotNull().distinct().size,
                        albumKeys = albumKeys,
                    )
                }
                .sortedByKey { SongSorting.sortKey(it.name) }

            // A multi-genre track belongs to EVERY genre it carries: the tags may hold several
            // values (joined "; " canonically), and listing "Dirty Harry" under Trip Hop as well
            // as Electronic is the whole point of reading them. Spellings collapse to one group
            // named by the first seen, as the artists' do.
            val genres = tracks
                .flatMap { track ->
                    val split = GenreTags.split(track.genre)
                    when (split.size) {
                        0 -> listOf(null to track)
                        1 -> listOf(split.single() to track)
                        // One genre in two spellings lists the track once.
                        else -> split.distinctBy(::nameKey).map { it to track }
                    }
                }
                .groupBy { (name, _) -> nameKey(name) ?: name }
                .map { (_, entries) ->
                    GenreGroup(
                        name = entries.first().first,
                        tracks = entries.map { it.second }.byTitle(),
                    )
                }
                .sortedByKey { SongSorting.sortKey(it.name) }

            val folders = tracks
                .groupBy { it.folderPath?.trim('/') ?: DEFAULT_FOLDER }
                .map { (path, grouped) ->
                    FolderGroup(
                        path = path,
                        name = path.substringAfterLast('/'),
                        tracks = inFolderOrder(grouped),
                    )
                }
                .map {
                    Triple(
                        it,
                        SongSorting.sortKey(it.name),
                        SongSorting.sortKey(it.path),
                    )
                }
                .sortedWith(compareBy({ it.second }, { it.third }))
                .map { it.first }

            return LibraryCatalog(
                songs = tracks,
                albums = albums,
                artists = artists,
                genres = genres,
                folders = folders,
            )
        }

        /**
         * Release order: disc, then track number, as the tags state them. A disc number is
         * assumed to be 1 when only the track is tagged, so a half-tagged set still interleaves
         * correctly. Tracks without a number follow the numbered ones by title in natural order
         * ("Chapter 2" before "Chapter 10"), which is also the whole order of an album nobody numbered.
         */
        public fun inAlbumOrder(tracks: List<TrackDescriptor>): List<TrackDescriptor> =
            tracks
                .map { track ->
                    AlbumPlace(
                        track = track,
                        unnumbered = track.trackNumber == null,
                        disc = track.discNumber ?: 1,
                        number = track.trackNumber ?: 0,
                        // The title rail uses this same article/punctuation folding when an
                        // album has no track numbers and falls back to its titles' order
                        // ([SongSorting.followsInTitleOrder]).
                        title = SongSorting.sortKey(track.title),
                    )
                }
                .sortedWith(ALBUM_PLACE_ORDER)
                .map { it.track }

        /**
         * Folder order: disc, then track number, as the tags state them (numbered tracks first, a
         * missing disc number counting as 1, as in [inAlbumOrder]), then the file name in natural
         * order ("2 …" before "10 …"), then the title. An album folder plays as the album does; a
         * folder of untagged files lists as a file explorer would.
         */
        public fun inFolderOrder(tracks: List<TrackDescriptor>): List<TrackDescriptor> =
            tracks.sortedWith(FOLDER_TRACK_ORDER)

        /** [inFolderOrder] as a comparator, for callers that order tracks of several folders. */
        public val FOLDER_TRACK_ORDER: Comparator<TrackDescriptor> = Comparator { left, right ->
            compareValues(left.trackNumber == null, right.trackNumber == null).takeIf { it != 0 }
                ?: compareValues(left.discNumber ?: 1, right.discNumber ?: 1).takeIf { it != 0 }
                ?: compareValues(left.trackNumber ?: 0, right.trackNumber ?: 0).takeIf { it != 0 }
                ?: compareNatural(left.fileName.orEmpty(), right.fileName.orEmpty()).takeIf { it != 0 }
                ?: SongSorting.sortKey(left.title).compareTo(SongSorting.sortKey(right.title)).takeIf { it != 0 }
                ?: left.id.value.compareTo(right.id.value)
        }

        /**
         * The year an album came out: the year most of its [tracks] state, the earliest on a tie,
         * null when none states one. A track's original year wins over its edition year, so a 2011
         * remaster of a 1973 album sits in 1973 in a discography. A majority rather than the minimum
         * keeps one bonus track tagged with its reissue year from moving the whole album.
         *
         * The Year sort orders albums by it. Album cards and the album page show it too, but only
         * when at least half of the dated tracks agree on it, so a compilation's earliest single
         * vote is never shown as the album's year.
         */
        public fun releaseYear(tracks: List<TrackDescriptor>): Int? =
            tracks
                .mapNotNull { it.originalYear ?: it.year }
                .groupingBy { it }
                .eachCount()
                .entries
                .minWithOrNull(compareByDescending<Map.Entry<Int, Int>> { it.value }.thenBy { it.key })
                ?.key

        private class AlbumPlace(
            val track: TrackDescriptor,
            val unnumbered: Boolean,
            val disc: Int,
            val number: Int,
            val title: String,
        )

        // Titles in natural order, as file names are in a folder: an album nobody numbered, whose titles carry
        // the numbers ("Chapter 2", "Chapter 10"), listed and played 1, 10, 11, 2.
        private val ALBUM_PLACE_ORDER: Comparator<AlbumPlace> =
            compareBy<AlbumPlace>({ it.unnumbered }, { it.disc }, { it.number })
                .then { left, right -> compareNatural(left.title, right.title) }

        /** Sorts by a key computed once per element instead of once per comparison. */
        private inline fun <T> List<T>.sortedByKey(key: (T) -> String): List<T> =
            map { it to key(it) }
                .sortedBy { it.second }
                .map { it.first }

        private const val DEFAULT_FOLDER = "Music"

        /** Sorts after every real name; U+FFFF has no assigned character above it. */
        private const val UNKNOWN_LAST = "￿"


        /**
         * Builds album groups without treating a cache-file URI as album identity.
         *
         * One album artist (or, untagged, one artist) + one normalized title is unambiguously one
         * album even if each file exposes a different extracted-art URI. If the same title is
         * owned by multiple artists, shared artwork still joins compilations;
         * otherwise artwork/artist separates genuinely different releases.
         */
        private fun List<TrackDescriptor>.albumGroups(): Map<AlbumIdentity, List<TrackDescriptor>> {
            val result = LinkedHashMap<AlbumIdentity, List<TrackDescriptor>>()
            for ((albumTitle, sameTitle) in groupBy { nameKey(it.album) }) {
                if (albumTitle == null) {
                    for ((discriminator, grouped) in sameTitle.groupBy { it.albumDiscriminator() }) {
                        result[AlbumIdentity(albumTitle, discriminator)] = grouped
                    }
                    continue
                }

                val artists = sameTitle.mapNotNull { nameKey(it.albumOwner()) }.toSet()
                val artwork = sameTitle.mapNotNull { it.albumArtwork() }.toSet()
                when {
                    artists.size <= 1 -> {
                        val artist = artists.firstOrNull()
                        val releases = sameTitle.releases()
                        if (releases == null) {
                            result[AlbumIdentity(albumTitle, AlbumDiscriminator.Artist(artist))] = sameTitle
                        } else {
                            for ((release, grouped) in releases) {
                                result[AlbumIdentity(albumTitle, AlbumDiscriminator.Release(artist, release))] = grouped
                            }
                        }
                    }
                    artwork.size == 1 -> {
                        // One cover among several artists is a compilation's shared artwork, and a coverless track
                        // of that title is a file of it that lost its cover. Only one thing says otherwise: the
                        // cover is carried by ONE artist's tracks, and the coverless track is by someone else AND
                        // lies in a folder where no track has the cover. That is someone else's album of the same
                        // title: joined, Queen's "Greatest Hits" swallowed ABBA's. A guest's track in the album's
                        // own folder, a compilation's second disc, and a track that names no artist all stay.
                        val shared = AlbumIdentity(albumTitle, AlbumDiscriminator.Artwork(artwork.first()))
                        val covered = sameTitle.filter { it.albumArtwork() != null }
                        val coveredOwners = covered.mapNotNullTo(HashSet()) { nameKey(it.albumOwner()) }
                        val coveredFolders = covered.mapNotNullTo(HashSet()) { t ->
                            t.folderPath?.takeIf { it.isNotBlank() }?.let { t.storageVolume.orEmpty() to it }
                        }
                        val (joined, apart) = sameTitle.partition { track ->
                            val owner = nameKey(track.albumOwner())
                            track.albumArtwork() != null || coveredOwners.size != 1 || owner == null ||
                                owner in coveredOwners ||
                                track.folderPath?.takeIf { it.isNotBlank() }
                                    ?.let { (track.storageVolume.orEmpty() to it) in coveredFolders } == true
                        }
                        result[shared] = joined
                        for ((discriminator, grouped) in apart.groupBy { it.albumDiscriminator() }) {
                            result[AlbumIdentity(albumTitle, discriminator)] = grouped
                        }
                    }
                    else -> {
                        for ((discriminator, grouped) in sameTitle.groupBy { it.albumDiscriminator() }) {
                            result[AlbumIdentity(albumTitle, discriminator)] = grouped
                        }
                    }
                }
            }
            return result
        }

        /** Whether [track] names an album the Albums tab would file it under by title. */
        internal fun hasAlbumTitle(track: TrackDescriptor): Boolean = nameKey(track.album) != null

        /**
         * [tracks] split into the albums [build] lists them as, each album's tracks in [tracks]'
         * order, the albums in the order their titles first come. An album title is told apart as
         * written ("The Wall" is not "Wall"), never by its shelving key ([SongSorting.sortKey]).
         */
        internal fun albumsOf(tracks: List<TrackDescriptor>): List<List<TrackDescriptor>> =
            tracks.albumGroups().values.toList()

        /**
         * The album each of [tracks] is filed under in [build]'s album list, by that album's key; a track without an
         * album title has no entry. For callers that count per album and must agree with the Albums tab.
         */
        public fun albumKeys(tracks: List<TrackDescriptor>): Map<TrackId, String> {
            val keys = HashMap<TrackId, String>()
            for ((identity, grouped) in tracks.albumGroups()) {
                if (identity.normalizedTitle == null) continue
                val key = identity.stableKey()
                for (track in grouped) keys[track.id] = key
            }
            return keys
        }

        /**
         * What the album list takes for [track]'s album title: its case, its spacing, its Unicode form and
         * invisible formatting set aside ([nameKey]); null where it names none. Anything that groups tracks by album has
         * to group by this, or it shows as two what the list shows as one.
         */
        public fun albumTitleKey(track: TrackDescriptor): String? = nameKey(track.album)

        /** One album title's [tracks] as the separate releases the album list shows them as. */
        public fun separateReleases(tracks: List<TrackDescriptor>): List<List<TrackDescriptor>> =
            tracks.releases()?.values?.toList() ?: listOf(tracks)

        /**
         * One artist's releases that share a title — Weezer's two "Weezer" albums, two "Greatest Hits" —
         * both number their tracks from one, so a disc and track number taken twice gives them away.
         * They separate by folder, else by year, whichever leaves every place taken once. A two-disc
         * set stored disc by disc takes no place twice and stays whole, also beside another copy or
         * edition of the title ([withDiscFoldersJoined]). Null keeps them one album.
         */
        private fun List<TrackDescriptor>.releases(): Map<String, List<TrackDescriptor>>? {
            if (!takesAPlaceTwice()) return null
            for ((kind, release) in RELEASE_KEYS) {
                val parts = groupBy { track -> releaseKey(kind, release(track)) }
                if (parts.size > 1 && parts.values.none { it.takesAPlaceTwice() }) {
                    return if (kind == FOLDER_RELEASE) withDiscFoldersJoined(parts) else parts
                }
            }
            return null
        }

        /**
         * [parts], this title's tracks by folder, with the discs of one set as one release again: the folders side
         * by side in one folder whose numbered tracks all state their disc, when no two of them hold the same disc.
         * Where two do, as two editions side by side or a folder of other music with a copy in it, the sets are looked
         * for by the folders' names ([DISC_FOLDER_NAMES]). A folder whose tracks name no disc stays on its own.
         */
        private fun List<TrackDescriptor>.withDiscFoldersJoined(
            parts: Map<String, List<TrackDescriptor>>,
        ): Map<String, List<TrackDescriptor>> {
            val setOfPart = HashMap<String, String>()
            val siblings = parts.entries
                .filter { (_, tracks) -> tracks.stateTheirDiscs() }
                .groupBy { (_, tracks) -> parentFolder(tracks.first().folderPath) }
            for ((parent, discFolders) in siblings) {
                if (parent == null || discFolders.size < 2) continue
                var apart = discFolders
                for (nameOf in DISC_FOLDER_NAMES) {
                    for ((name, set) in apart.groupBy { (_, tracks) -> nameOf(tracks) }) {
                        if (name == null || set.size < 2) continue
                        val discs = set.flatMap { (_, tracks) -> tracks.mapNotNull { it.discNumber }.distinct() }
                        if (discs.size != discs.distinct().size) continue
                        // No path has two slashes in a row, so a name is never taken for a folder.
                        val release = releaseKey(DISC_SET_RELEASE, if (name.isEmpty()) parent else "$parent//$name")
                        for ((part, _) in set) setOfPart[part] = release
                    }
                    apart = apart.filterNot { (part, _) -> part in setOfPart }
                }
            }
            if (setOfPart.isEmpty()) return parts
            return groupBy { track ->
                val part = releaseKey(FOLDER_RELEASE, track.folderPath)
                setOfPart[part] ?: part
            }
        }

        /**
         * What the folders of one set have in common, tried in this order: nothing but the folder they lie in; the
         * whole name but for the disc's number ("Box CD1", "Box CD2"); the name up to that number, for discs with
         * names of their own ("CD1 - The Beginning", "CD2 - The End"). Null for a folder whose name does not tell.
         */
        private val DISC_FOLDER_NAMES: List<(List<TrackDescriptor>) -> String?> = listOf(
            { _ -> "" },
            { tracks -> tracks.discFolder()?.let { (name, number) -> name.replaceRange(number, "#") } },
            { tracks ->
                tracks.discFolder()
                    ?.takeIf { (name, number) -> isDiscMark(name, number.first) }
                    ?.let { (name, number) -> name.substring(0, number.first) + "#" }
            },
        )

        /** The name of these tracks' folder and where their disc's number stands in it; null when it does not. */
        private fun List<TrackDescriptor>.discFolder(): Pair<String, IntRange>? {
            val disc = mapNotNull { it.discNumber }.distinct().singleOrNull()?.toString() ?: return null
            val name = first().folderPath.orEmpty().trim('/').substringAfterLast('/').lowercase()
            val numbers = DIGITS.findAll(name).map { it.range }
                .filter { name.substring(it).trimStart('0') == disc }
                .toList()
            // In "Disc 2 of 2" the first number is the disc's; without such a word it is usually the last.
            val number = numbers.firstOrNull { isDiscMark(name, it.first) } ?: numbers.lastOrNull() ?: return null
            return name to number
        }

        /** Whether what stands before [at] in [name] ends in a word for a disc. */
        private fun isDiscMark(name: String, at: Int): Boolean {
            val before = name.substring(0, at).trimEnd { !it.isLetter() }
            return DISC_MARKS.any { before.endsWith(it) }
        }

        private val DIGITS = Regex("[0-9]+")

        private val DISC_MARKS = listOf("cd", "disc", "disk", "dvd")

        private fun List<TrackDescriptor>.stateTheirDiscs(): Boolean =
            any { it.trackNumber != null } && none { it.trackNumber != null && it.discNumber == null }

        /** The folder that holds [folder], empty for one at the top of its storage; null when the folder is not known. */
        private fun parentFolder(folder: String?): String? =
            folder?.trim('/')?.takeIf { it.isNotBlank() }?.substringBeforeLast('/', missingDelimiterValue = "")

        private fun releaseKey(kind: String, value: String?): String = "$kind:${value.stableComponent()}"

        private fun List<TrackDescriptor>.takesAPlaceTwice(): Boolean {
            val places = HashSet<Pair<Int, Int>>()
            return any { track -> track.trackNumber?.let { !places.add((track.discNumber ?: 1) to it) } == true }
        }

        private const val FOLDER_RELEASE = "folder"

        /** The disc folders of one set, by the folder that holds them. */
        private const val DISC_SET_RELEASE = "discs"

        private val RELEASE_KEYS: List<Pair<String, (TrackDescriptor) -> String?>> = listOf(
            FOLDER_RELEASE to { it.folderPath },
            "year" to { it.year?.toString() },
        )

        /**
         * Whose album a track belongs to: its album artist when tagged ("Various Artists" on a
         * compilation), otherwise its artist. Same-named albums are told apart by this, so a
         * compilation's per-track artists no longer split it.
         */
        private fun TrackDescriptor.albumOwner(): String? = albumArtist?.takeIf { it.isNotBlank() } ?: artist

        /**
         * The album's artwork, never a song's own cover (see [TrackDescriptor.albumArtworkUri]): one
         * song whose cover was edited, or removed, stays in its album.
         */
        private fun TrackDescriptor.albumArtwork(): String? = albumArtworkUri ?: artworkUri

        /** Whether [key], an album key in today's form, is what one of this album's tracks alone would be filed under. */
        private fun AlbumGroup.holdsTrackKeyed(key: String): Boolean {
            val title = nameKey(tracks.firstOrNull()?.album) ?: return false
            if (!key.startsWith("$KEY_PREFIX${title.stableComponent()}:")) return false
            return tracks.any { track ->
                val owner = nameKey(track.albumOwner())
                AlbumIdentity(title, AlbumDiscriminator.Artist(owner)).stableKey() == key ||
                    // A disc of a set, saved while each disc folder was an album of its own.
                    AlbumIdentity(title, AlbumDiscriminator.Release(owner, releaseKey(FOLDER_RELEASE, track.folderPath)))
                        .stableKey() == key ||
                    track.albumArtwork()?.let { AlbumIdentity(title, AlbumDiscriminator.Artwork(it)).stableKey() } == key
            }
        }

        /** Artwork and artist are different identity domains even when their strings happen to match. */
        private fun TrackDescriptor.albumDiscriminator(): AlbumDiscriminator =
            albumArtwork()?.let(AlbumDiscriminator::Artwork)
                ?: AlbumDiscriminator.Artist(nameKey(albumOwner()))

        /**
         * Album grouping is deliberately structural. Concatenating title, artist and artwork with
         * a delimiter makes valid metadata containing that delimiter collide and silently drops a
         * group when the resulting map is built.
         */
        private data class AlbumIdentity(
            val normalizedTitle: String?,
            val discriminator: AlbumDiscriminator,
        ) {
            /** A collision-free public string for Compose keys and other callers. */
            fun stableKey(): String = when (val part = discriminator) {
                is AlbumDiscriminator.Artist ->
                    "album:v2:${normalizedTitle.stableComponent()}:artist:${part.normalizedName.stableComponent()}"
                is AlbumDiscriminator.Artwork ->
                    "album:v2:${normalizedTitle.stableComponent()}:artwork:${part.uri.stableComponent()}"
                is AlbumDiscriminator.Release ->
                    "album:v2:${normalizedTitle.stableComponent()}:artist:${part.normalizedName.stableComponent()}" +
                        ":release:${part.release.stableComponent()}"
            }
        }

        private sealed interface AlbumDiscriminator {
            data class Artist(val normalizedName: String?) : AlbumDiscriminator
            data class Artwork(val uri: String) : AlbumDiscriminator
            data class Release(val normalizedName: String?, val release: String) : AlbumDiscriminator
        }

        /** Length-prefixing makes arbitrary punctuation in metadata unambiguous. */
        private fun String?.stableComponent(): String =
            this?.let { "${it.length}:$it" } ?: "null"

        /**
         * [saved], an album's [AlbumGroup.key] as an earlier build wrote it, as this build writes it: its title and artist
         * read again by today's rule. A key in no known form comes back as it is. The rule only ever joins
         * spellings the old one left apart, so a title read again from its old key reads as the title itself does.
         */
        public fun currentAlbumKey(saved: String): String {
            if (!saved.startsWith(KEY_PREFIX)) return saved
            var at = KEY_PREFIX.length
            fun component(): String? {
                if (saved.startsWith("null", at)) {
                    at += 4
                    return null
                }
                val colon = saved.indexOf(':', at)
                if (colon < 0) throw IllegalArgumentException()
                val length = saved.substring(at, colon).toIntOrNull()?.takeIf { it >= 0 } ?: throw IllegalArgumentException()
                if (colon + 1 + length > saved.length) throw IllegalArgumentException()
                at = colon + 1 + length
                return saved.substring(colon + 1, at)
            }
            fun expect(text: String): Boolean = saved.startsWith(text, at).also { if (it) at += text.length }
            return try {
                val title = nameKey(component())
                val rest = when {
                    expect(":artist:") -> {
                        val name = nameKey(component())
                        when {
                            at == saved.length -> ":artist:${name.stableComponent()}"
                            expect(":release:") -> ":artist:${name.stableComponent()}:release:${component().stableComponent()}"
                            else -> return saved
                        }
                    }
                    expect(":artwork:") -> ":artwork:${component().stableComponent()}"
                    else -> return saved
                }
                if (at != saved.length) saved else "$KEY_PREFIX${title.stableComponent()}$rest"
            } catch (_: IllegalArgumentException) {
                saved
            }
        }

        private const val KEY_PREFIX = "album:v2:"
    }
}
