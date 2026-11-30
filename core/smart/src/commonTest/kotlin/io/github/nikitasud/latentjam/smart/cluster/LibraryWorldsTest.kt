/*
 * Copyright (c) 2026 LatentJam Project
 * SPDX-License-Identifier: Apache-2.0
 */
package io.github.nikitasud.latentjam.smart.cluster

import io.github.nikitasud.latentjam.smart.Genres
import io.github.nikitasud.latentjam.smart.SemanticLabel
import io.github.nikitasud.latentjam.smart.TrackDescriptor
import io.github.nikitasud.latentjam.smart.TrackId
import io.github.nikitasud.latentjam.smart.TrackSemantics
import kotlin.math.cos
import kotlin.math.sin
import kotlin.random.Random
import kotlin.test.Test
import kotlin.test.assertEquals
import kotlin.test.assertFailsWith
import kotlin.test.assertFalse
import kotlin.test.assertNotNull
import kotlin.test.assertNull
import kotlin.test.assertTrue

/**
 * What a region of the library ends up being called.
 *
 * The rule that matters is not which name wins but that the name and the tracks beneath it come
 * from the same selection: a row that says one genre and shows another is the single failure this
 * surface has already been burned by.
 */
class LibraryWorldsTest {

    private val dim = 8
    private val random = Random(19)

    private fun vector(angle: Double, spread: Double = 0.04): FloatArray =
        FloatArray(dim) { d ->
            val base = when (d) {
                0 -> cos(angle)
                1 -> sin(angle)
                else -> 0.0
            }
            (base + if (spread > 0.0) random.nextDouble(-spread, spread) else 0.0).toFloat()
        }

    private class Corpus {
        val tracks = mutableListOf<TrackDescriptor>()
        val vectors = mutableMapOf<TrackId, FloatArray>()
    }

    private fun corpus(build: Corpus.() -> Unit): Corpus = Corpus().apply(build)

    private fun Corpus.add(
        id: String,
        angle: Double,
        title: String? = "T$id",
        artist: String? = null,
        genre: String? = null,
        spread: Double = 0.04,
    ) {
        val trackId = TrackId(id)
        tracks += TrackDescriptor(id = trackId, title = title, artist = artist, genre = genre)
        vectors[trackId] = vector(angle, spread)
    }

    private fun Corpus.discover(
        k: Int = 2,
        minSize: Int = 4,
        semantics: Map<TrackId, TrackSemantics> = emptyMap(),
    ) = LibraryWorlds.discover(
        library = tracks,
        vectors = vectors,
        dim = dim,
        k = k,
        minSize = minSize,
        semantics = semantics,
    )

    private fun semantics(vararg scores: Pair<SemanticLabel, Float>): TrackSemantics {
        val output = FloatArray(TrackSemantics.OUTPUT_SIZE)
        scores.forEach { (label, value) -> output[label.modelIndex] = value }
        return assertNotNull(TrackSemantics.fromModelOutput(output))
    }

    @Test
    fun `large libraries get more focused mixes without bloating the shelf`() {
        assertEquals(1, LibraryWorlds.recommendedK(4))
        assertEquals(2, LibraryWorlds.recommendedK(8))
        assertEquals(4, LibraryWorlds.recommendedK(16))
        assertEquals(7, LibraryWorlds.recommendedK(31))
        assertEquals(8, LibraryWorlds.recommendedK(209))
        assertEquals(15, LibraryWorlds.recommendedK(870))
        assertEquals(16, LibraryWorlds.recommendedK(5_000))
    }

    private fun smallSeparatedLibrary(): Corpus = corpus {
        listOf("Rock", "Electronic", "Jazz", "Classical").forEachIndexed { group, genre ->
            repeat(4) { index ->
                add("$group-$index", angle = group * kotlin.math.PI / 2, genre = genre, spread = 0.02)
            }
        }
    }

    @Test
    fun `sixteen indexed tracks can form four useful named worlds automatically`() {
        val library = smallSeparatedLibrary()

        val worlds = LibraryWorlds.discover(library.tracks, library.vectors, dim)

        assertEquals(setOf("Rock", "Electronic", "Jazz", "Classical"), worlds.map { it.name }.toSet())
        assertEquals(listOf(4, 4, 4, 4), worlds.map { it.tracks.size })
        assertTrue(worlds.all { world -> world.tracks.all(world::supportsName) })
        // Experiment callers can still request the old over-segmented result explicitly.
        assertTrue(library.discover(k = 8).size < worlds.size)
    }

    @Test
    fun `automatic cluster count uses usable vector population rather than unindexed library size`() {
        val library = smallSeparatedLibrary()
        repeat(80) { index ->
            val track = TrackDescriptor(id = TrackId("unindexed$index"), genre = "Pop")
            library.tracks += track
            when (index % 4) {
                0 -> library.vectors[track.id] = FloatArray(dim)
                1 -> library.vectors[track.id] = FloatArray(dim) { Float.NaN }
                2 -> library.vectors[track.id] = FloatArray(1) { 1f }
            }
        }
        // Repeated library rows must not earn additional cluster slots.
        library.tracks += library.tracks.take(16)

        val worlds = LibraryWorlds.discover(library.tracks, library.vectors, dim)

        assertEquals(setOf("Rock", "Electronic", "Jazz", "Classical"), worlds.map { it.name }.toSet())
        assertEquals(16, worlds.sumOf { it.tracks.size })
    }

    @Test
    fun `production fused discovery uses its supported population when the library is larger`() {
        val library = smallSeparatedLibrary()
        repeat(80) { library.tracks += TrackDescriptor(id = TrackId("unindexed$it"), genre = "Pop") }
        val space = assertNotNull(LibraryVectorFusion.build(
            ids = library.tracks.map { it.id },
            audio = library.vectors,
            metadata = library.vectors,
            audioDim = dim,
            metadataDim = dim,
        ))
        assertEquals(16, space.size)

        val worlds = LibraryWorlds.discover(library.tracks, space)

        assertEquals(setOf("Rock", "Electronic", "Jazz", "Classical"), worlds.map { it.name }.toSet())
        assertEquals(listOf(4, 4, 4, 4), worlds.map { it.tracks.size })
    }

    @Test
    fun `a world is named after the genre its members share`() {
        val library = corpus {
            repeat(10) { add("rap$it", angle = 0.3, genre = "Hip-Hop", artist = "Artist$it") }
            repeat(10) { add("rock$it", angle = 3.5, genre = "Hard Rock", artist = "Band$it") }
        }
        val worlds = library.discover()
        assertEquals(setOf("Hip-Hop", "Hard Rock"), worlds.map { it.name }.toSet())
    }

    @Test
    fun `spellings of one genre are counted as one without overclaiming the medoid subtype`() {
        val library = corpus {
            // Trap, Phonk and Hip-Hop are one family. Together they support Rap, but none of the
            // narrower tags is common enough to name the whole mix after the medoid alone.
            repeat(5) { add("a$it", angle = 0.3, genre = "Hip-Hop", artist = "Artist$it") }
            repeat(5) { add("b$it", angle = 0.3, genre = "Phonk", artist = "Other$it") }
            repeat(5) { add("c$it", angle = 0.3, genre = "Trap", artist = "Third$it") }
        }
        val world = library.discover(k = 1).single()
        assertEquals(15, world.tracks.size)
        assertEquals("Rap", world.name)
        assertTrue(world.tracks.all { Genres.normalize(it.genre) == "rap" })
    }

    @Test
    fun `broad rap support cannot turn a mixed cluster into a phonk mix`() {
        val library = corpus {
            // Keep a Phonk track first so it is the medoid and recreates the production failure:
            // a narrow label inherited from one central track despite a broader membership.
            add("phonk-medoid", angle = 0.3, spread = 0.0, genre = "Phonk", artist = "P0")
            repeat(4) { add("phonk$it", angle = 0.3, spread = 0.0, genre = "Phonk", artist = "P$it") }
            repeat(10) { add("trap$it", angle = 0.3, spread = 0.0, genre = "Trap", artist = "T$it") }
            repeat(10) { add("hiphop$it", angle = 0.3, spread = 0.0, genre = "Hip-Hop", artist = "H$it") }
            repeat(7) { add("other$it", angle = 0.3, spread = 0.0, genre = "Folk", artist = "F$it") }
        }

        val world = library.discover(k = 1).single()

        assertEquals("Rap", world.name)
        assertEquals(25, world.tracks.size)
        assertTrue(world.tracks.all { Genres.normalize(it.genre) == "rap" })
    }

    @Test
    fun `a supported subtype may name a mix and contradictory members are removed`() {
        val library = corpus {
            add("phonk-medoid", angle = 0.3, spread = 0.0, genre = "Phonk", artist = "P0")
            repeat(23) { add("phonk$it", angle = 0.3, spread = 0.0, genre = "Phonk", artist = "P$it") }
            repeat(6) { add("trap$it", angle = 0.3, spread = 0.0, genre = "Trap", artist = "T$it") }
            repeat(2) { add("other$it", angle = 0.3, spread = 0.0, genre = "Folk", artist = "F$it") }
        }

        val world = library.discover(k = 1).single()

        assertEquals("Phonk", world.name)
        assertEquals(24, world.tracks.size)
        assertTrue(world.tracks.all { it.genre == "Phonk" })
    }

    @Test
    fun `a region no single style or pair can name takes its two largest followings`() {
        val library = corpus {
            // Four real followings, none near MIN_SHARE and no pair covering two thirds: before
            // this, the region fell back to the localized "Discovery mix" placeholder.
            repeat(9) { add("rock$it", angle = 0.3, spread = 0.0, genre = "Hard Rock", artist = "R$it") }
            repeat(8) { add("pop$it", angle = 0.3, spread = 0.0, genre = "Pop", artist = "P$it") }
            repeat(7) { add("jazz$it", angle = 0.3, spread = 0.0, genre = "Jazz", artist = "J$it") }
            repeat(6) { add("folk$it", angle = 0.3, spread = 0.0, genre = "Folk", artist = "F$it") }
        }

        val world = library.discover(k = 1).single()

        assertEquals("Rock + Pop • Mix", world.name)
        assertEquals(LibraryWorldNameSource.MAJOR_FAMILIES, world.nameSource)
        // A descriptive name claims nothing about coverage, so nobody is dropped for its sake.
        assertEquals(30, world.tracks.size)
    }

    @Test
    fun `marginal styles keep the honest placeholder instead of an arbitrary pair`() {
        val library = corpus {
            // Five equal followings: any "two largest" here would be a coin toss, so the region
            // keeps the placeholder it can defend.
            repeat(6) { add("a$it", angle = 0.3, spread = 0.0, genre = "Ambient", artist = "A$it") }
            repeat(6) { add("b$it", angle = 0.3, spread = 0.0, genre = "Blues", artist = "B$it") }
            repeat(6) { add("c$it", angle = 0.3, spread = 0.0, genre = "Country", artist = "C$it") }
            repeat(6) { add("d$it", angle = 0.3, spread = 0.0, genre = "Reggae", artist = "D$it") }
            repeat(6) { add("e$it", angle = 0.3, spread = 0.0, genre = "Techno", artist = "E$it") }
        }

        val world = library.discover(k = 1).single()

        assertEquals(LibraryWorldNameSource.GENERIC, world.nameSource)
        assertEquals(30, world.tracks.size)
    }

    @Test
    fun `one style over half of a region names it on its own`() {
        val library = corpus {
            // From a real library: 19 of 32 tracks tagged Anime OST — short of MIN_SHARE, with no
            // second style to pair it with — stayed "Discovery mix", while two styles that split
            // half of another region between them got an "A + B" name.
            add("centre", angle = 0.3, spread = 0.0, genre = "Ambient", artist = "Alone")
            repeat(19) { add("ost$it", angle = 0.3, spread = 0.0, genre = "Anime OST", artist = "C$it") }
            repeat(3) { add("rock$it", angle = 0.3, spread = 0.0, genre = "Rock", artist = "R$it") }
            repeat(3) { add("pop$it", angle = 0.3, spread = 0.0, genre = "Pop", artist = "P$it") }
            repeat(6) { add("untagged$it", angle = 0.3, spread = 0.0, artist = "U$it") }
        }

        val world = library.discover(k = 1).single()

        // The tag's own spelling, not the lowercased family key.
        assertEquals("Anime OST • Mix", world.name)
        assertEquals(LibraryWorldNameSource.LEADING_STYLE, world.nameSource)
        // Descriptive: nobody is removed for the title, but a member of the style leads.
        assertEquals(32, world.tracks.size)
        assertEquals("Anime OST", world.representative.genre)
        assertTrue(world.supportsName(TrackDescriptor(TrackId("ost-cover"), genre = "Anime OST")))
        assertFalse(world.supportsName(TrackDescriptor(TrackId("rock-cover"), genre = "Rock")))
    }

    @Test
    fun `half of a region is the bar for a leading style`() {
        fun region(tagged: Int) = corpus {
            repeat(tagged) { add("ost$it", angle = 0.3, spread = 0.0, genre = "Anime OST", artist = "C$it") }
            repeat(32 - tagged) { add("untagged$it", angle = 0.3, spread = 0.0, artist = "U$it") }
        }.discover(k = 1).single()

        assertEquals(LibraryWorldNameSource.LEADING_STYLE, region(16).nameSource)
        assertEquals(LibraryWorldNameSource.GENERIC, region(15).nameSource)
    }

    @Test
    fun `a leading style split across subtypes is named by its family`() {
        val library = corpus {
            repeat(10) { add("film$it", angle = 0.3, spread = 0.0, genre = "Film Score", artist = "F$it") }
            repeat(8) { add("anime$it", angle = 0.3, spread = 0.0, genre = "Anime Soundtrack", artist = "A$it") }
            repeat(14) { add("untagged$it", angle = 0.3, spread = 0.0, artist = "U$it") }
        }

        val world = library.discover(k = 1).single()

        assertEquals("Soundtrack • Mix", world.name)
        assertEquals(LibraryWorldNameSource.LEADING_STYLE, world.nameSource)
    }

    @Test
    fun `a leading style with a real second following keeps the pair name`() {
        val library = corpus {
            // Rap leads with 17 of 32; Dance has a following of its own. The pair says more.
            repeat(17) { add("rap$it", angle = 0.3, spread = 0.0, genre = "Rap", artist = "R$it") }
            repeat(4) { add("dance$it", angle = 0.3, spread = 0.0, genre = "Dance", artist = "D$it") }
            repeat(11) { add("untagged$it", angle = 0.3, spread = 0.0, artist = "U$it") }
        }

        val world = library.discover(k = 1).single()

        assertEquals("Rap + Dance • Mix", world.name)
        assertEquals(LibraryWorldNameSource.MAJOR_FAMILIES, world.nameSource)
    }

    @Test
    fun `a supported genre replaces a contradictory medoid with the nearest truthful cover`() {
        val library = corpus {
            // One track sits exactly at the centre and will be the medoid; it is tagged unlike the
            // nineteen around it.
            add("centre", angle = 0.3, spread = 0.0, genre = "Ambient", artist = "Alone", title = "Drift")
            repeat(19) { add("rock$it", angle = 0.3, genre = "Hard Rock", artist = "Band$it") }
            repeat(12) { add("other$it", angle = 3.5, genre = "Disco", artist = "Other$it") }
        }
        val original = TrackClustering.cluster(
            library.tracks.map { it.id }, library.vectors, dim, k = 2, minSize = 4,
        ).first { TrackId("centre") in it.members }
        assertEquals("centre", original.medoid.value)

        val world = library.discover().first { it.name == "Hard Rock" }
        val expected = original.members.first { it.value != "centre" }
        assertEquals(expected, world.representative.id)
        assertTrue(world.tracks.all { it.genre == "Hard Rock" })
        assertTrue(world.tracks.all(world::supportsName))
    }

    @Test
    fun `a genre only a minority shares is not claimed`() {
        val library = corpus {
            repeat(3) { add("tagged$it", angle = 0.3, genre = "Jazz", artist = "Artist$it") }
            repeat(12) { add("untagged$it", angle = 0.3, genre = null, artist = "Artist$it") }
        }
        val world = library.discover(k = 1).single()
        assertTrue(world.name != "Jazz", "three tags in fifteen tracks named the whole world")
    }

    @Test
    fun `with no shared genre a world falls back to its dominant artist`() {
        val library = corpus {
            repeat(12) { add("own$it", angle = 0.3, artist = "The Same Band", genre = null) }
            repeat(3) { add("guest$it", angle = 0.3, artist = "Guest$it", genre = null) }
        }
        val world = library.discover(k = 1).single()
        assertEquals("The Same Band • Mix", world.name)
    }

    @Test
    fun `with nothing shared a world gets a neutral discovery label`() {
        val library = corpus {
            repeat(12) { add("t$it", angle = 0.3, title = "Song $it", artist = "Artist$it", genre = null) }
        }
        val world = library.discover(k = 1).single()
        assertEquals("Discovery mix", world.name)
    }

    @Test
    fun `a supported decade sharpens a genre mix name`() {
        val tracks = (0 until 12).map { index ->
            TrackDescriptor(
                id = TrackId("disco$index"),
                title = "Song $index",
                artist = "Artist $index",
                genre = "Disco",
                year = 1970 + index % 8,
            )
        }
        val vectors = tracks.associate { it.id to vector(0.3) }

        val world = LibraryWorlds.discover(tracks, vectors, dim, k = 1).single()

        assertEquals("Disco • 1970s", world.name)
        assertTrue(world.tracks.all(world::supportsName))
    }

    @Test
    fun `a narrow subtype below minimum size keeps the supported family`() {
        val library = corpus {
            repeat(3) { add("phonk$it", angle = 0.3, spread = 0.0, genre = "Phonk") }
            add("trap", angle = 0.3, spread = 0.0, genre = "Trap")
        }

        val world = library.discover(k = 1, minSize = 4).single()

        assertEquals("Rap", world.name)
        assertEquals(4, world.tracks.size)
    }

    @Test
    fun `a narrow decade below minimum size keeps the supported genre`() {
        val library = corpus {
            repeat(4) { add("rock$it", angle = 0.3, spread = 0.0, genre = "Rock") }
        }
        for (index in 0..2) library.tracks[index] = library.tracks[index].copy(year = 1995)

        val world = library.discover(k = 1, minSize = 4).single()

        assertEquals("Rock", world.name)
        assertEquals(4, world.tracks.size)
    }

    @Test
    fun `a genre decade intersection must cover sixty percent of the original region`() {
        val library = corpus {
            repeat(6) { add("rock$it", angle = 0.3, spread = 0.0, genre = "Rock") }
            repeat(4) { add("other$it", angle = 0.3, spread = 0.0, genre = "Jazz") }
        }
        for (index in 0..3) library.tracks[index] = library.tracks[index].copy(year = 1995)

        val world = library.discover(k = 1, minSize = 4).single()

        // Four of the six rock tracks is a majority within the genre, but only 40% of the region.
        assertEquals("Rock", world.name)
        assertEquals(6, world.tracks.size)
    }

    @Test
    fun `a shared original decade names untagged music without claiming a genre`() {
        val library = corpus {
            repeat(10) { add("track$it", angle = 0.3, spread = 0.0, artist = "Artist$it") }
        }
        // The medoid's edition is modern; the nearest supported member should represent the 90s.
        library.tracks[0] = library.tracks[0].copy(year = 2026)
        for (index in 1..7) {
            library.tracks[index] = library.tracks[index].copy(originalYear = 1994, year = 2026)
        }

        val world = library.discover(k = 1).single()

        assertEquals("1990s", world.name)
        assertEquals(LibraryWorldNameSource.DECADE, world.nameSource)
        assertEquals("track1", world.representative.id.value)
        assertEquals(7, world.tracks.size)
        assertTrue(world.tracks.all(world::supportsName))
        assertTrue(!world.supportsName(library.tracks.first()))
    }

    @Test
    fun `unknown years do not let a minority invent a decade name`() {
        val library = corpus {
            repeat(10) { add("track$it", angle = 0.3, spread = 0.0) }
        }
        for (index in 0..4) library.tracks[index] = library.tracks[index].copy(year = 1995)

        assertEquals("Discovery mix", library.discover(k = 1).single().name)
    }

    @Test
    fun `artist spelling differences and one odd medoid do not veto a supported artist`() {
        val library = corpus {
            add("guest", angle = 0.3, spread = 0.0, artist = "Someone else")
            add("main", angle = 0.3, spread = 0.0, artist = "The Band")
            repeat(6) { add("band$it", angle = 0.3, spread = 0.0, artist = "  THE BAND  ") }
        }

        val world = library.discover(k = 1).single()

        assertEquals("The Band • Mix", world.name)
        assertEquals("main", world.representative.id.value)
        assertEquals(7, world.tracks.size)
        assertTrue(world.tracks.all(world::supportsName))
    }

    @Test
    fun `unknown and compilation artist placeholders cannot name a region`() {
        for (artist in listOf("Unknown", "<unknown>", "Various Artists")) {
            val library = corpus {
                repeat(8) { add("track$it", angle = 0.3, spread = 0.0, artist = artist) }
            }
            assertEquals("Discovery mix", library.discover(k = 1).single().name, artist)
        }
    }

    @Test
    fun `calibrated majority semantics can replace an unclassified medoid`() {
        val library = corpus {
            repeat(8) { add("track$it", angle = 0.3, spread = 0.0) }
        }
        val predictions = library.tracks.drop(1).associate { track ->
            track.id to semantics(SemanticLabel.GENRE_HIP_HOP to 0.56f)
        }

        val world = library.discover(k = 1, semantics = predictions).single()

        assertEquals("Hip-Hop", world.name)
        assertEquals("track1", world.representative.id.value)
        assertEquals(7, world.tracks.size)
    }

    @Test
    fun `the biggest world leads and every world keeps its medoid first`() {
        val library = corpus {
            repeat(20) { add("big$it", angle = 0.3, genre = "Disco", artist = "Artist$it") }
            repeat(6) { add("small$it", angle = 3.5, genre = "Techno", artist = "Other$it") }
        }
        val worlds = library.discover()
        assertEquals(listOf("Disco", "Techno"), worlds.map { it.name })
        // The representative is taken from position 0 rather than recomputed, so the cover on a
        // card and the track SMART is seeded from cannot come apart.
        assertTrue(worlds.all { it.representative == it.tracks.first() })
    }

    @Test
    fun `a metadata sparse embedding region can still be offered without a false claim`() {
        val library = corpus {
            repeat(12) { add("t$it", angle = 0.3, title = null, artist = null, genre = null) }
        }
        assertEquals("Discovery mix", library.discover(k = 1).single().name)
    }

    @Test
    fun `tracks the index has not reached yet are absent rather than pooled together`() {
        val library = corpus {
            repeat(10) { add("known$it", angle = 0.3, genre = "Disco", artist = "Artist$it") }
            repeat(10) { add("known2$it", angle = 3.4, genre = "Techno", artist = "Other$it") }
        }
        // Ten tracks the encoder has not gotten to. Pooled, they would look like a real region.
        val unindexed = (1..10).map { index ->
            TrackDescriptor(id = TrackId("cold$index"), title = "Cold $index", genre = "Ska")
        }
        val worlds = LibraryWorlds.discover(library.tracks + unindexed, library.vectors, dim, k = 2)
        val named = worlds.flatMap { it.tracks }.map { it.id }
        assertTrue(unindexed.none { it.id in named }, "an unindexed track was placed in a world")
        assertNull(worlds.firstOrNull { it.name == "Ska" })
    }

    @Test
    fun `corroborated novelty routing splits music and uses a truthful name`() {
        val noveltyTitles = listOf(
            "Prowler Goku Meme",
            "To Be Continued (Green Screen)",
            "[Unknown TikTok Audio]",
            "Old Town Road (AI Cover)",
            "Goofy Ahh Parody",
        )
        val library = corpus {
            repeat(5) { index ->
                add(
                    id = "music$index",
                    angle = 0.3,
                    spread = 0.0,
                    title = "Ordinary song $index",
                    artist = "Band $index",
                    genre = "Rock",
                )
            }
            repeat(5) { index ->
                add(
                    id = "clip$index",
                    angle = 0.3,
                    spread = 0.0,
                    title = noveltyTitles[index],
                    artist = "Creator $index",
                    genre = null,
                )
            }
        }
        val predictions = buildMap {
            library.tracks.forEach { track ->
                put(
                    track.id,
                    if (track.id.value.startsWith("clip")) {
                        semantics(
                            SemanticLabel.MUSIC to 0.70f,
                            SemanticLabel.NOVELTY_PROXY to 0.80f,
                            SemanticLabel.MOOD_FUNNY to 0.60f,
                        )
                    } else {
                        semantics(SemanticLabel.MUSIC to 0.95f)
                    },
                )
            }
        }

        val worlds = library.discover(k = 1, minSize = 4, semantics = predictions)
        val music = worlds.single { it.content == LibraryWorldContent.MUSIC }
        val novelty = worlds.single { it.content == LibraryWorldContent.NOVELTY }

        assertEquals("Rock", music.name)
        assertTrue(music.tracks.all { it.id.value.startsWith("music") })
        assertEquals("Meme & Viral Audio", novelty.name)
        assertEquals(LibraryWorldNameSource.SEMANTIC, novelty.nameSource)
        assertEquals(LibraryWorldSemanticTitle.MEME_VIRAL_AUDIO, novelty.semanticTitle)
        assertTrue(novelty.tracks.all { it.id.value.startsWith("clip") })

        val admitted = worlds.flatMap { it.tracks }.map { it.id }
        assertEquals(admitted.size, admitted.toSet().size, "a track was routed into two worlds")
        assertEquals(library.tracks.map { it.id }.toSet(), admitted.toSet())
    }

    @Test
    fun `acoustic novelty proxy requires metadata corroboration`() {
        val library = corpus {
            repeat(8) { index ->
                // "Memento" also guards against raw substring matching on the marker "meme".
                add(
                    id = "track$index",
                    angle = 0.3,
                    spread = 0.0,
                    title = "Memento theme $index",
                    artist = "Composer $index",
                    genre = "Rock",
                )
            }
        }
        val predictions = library.tracks.associate { track ->
            track.id to semantics(
                SemanticLabel.MUSIC to 0.70f,
                SemanticLabel.NOVELTY_PROXY to 0.99f,
                SemanticLabel.MOOD_FUNNY to 0.99f,
            )
        }

        val world = library.discover(k = 1, minSize = 4, semantics = predictions).single()

        assertEquals(LibraryWorldContent.MUSIC, world.content)
        assertEquals("Rock", world.name)
        assertEquals(library.tracks.map { it.id }.toSet(), world.tracks.map { it.id }.toSet())
    }

    @Test
    fun `dominant speech and effects scores route into separate special worlds`() {
        val library = corpus {
            repeat(4) { index ->
                add(
                    id = "music$index",
                    angle = 0.3,
                    spread = 0.0,
                    title = "Ordinary song $index",
                    genre = "Rock",
                )
            }
            repeat(4) { index ->
                add(
                    id = "speech$index",
                    angle = 0.3,
                    spread = 0.0,
                    title = "Spoken item $index",
                )
            }
            repeat(4) { index ->
                add(
                    id = "effect$index",
                    angle = 0.3,
                    spread = 0.0,
                    title = "Transient item $index",
                )
            }
        }
        val predictions = library.tracks.associate { track ->
            track.id to when {
                track.id.value.startsWith("speech") -> semantics(
                    SemanticLabel.MUSIC to 0.08f,
                    SemanticLabel.SPEECH to 0.72f,
                    SemanticLabel.SOUND_EFFECTS to 0.60f,
                )
                track.id.value.startsWith("effect") -> semantics(
                    SemanticLabel.MUSIC to 0.08f,
                    SemanticLabel.SPEECH to 0.60f,
                    SemanticLabel.SOUND_EFFECTS to 0.72f,
                )
                else -> semantics(
                    SemanticLabel.MUSIC to 0.92f,
                    SemanticLabel.SPEECH to 0.12f,
                    SemanticLabel.SOUND_EFFECTS to 0.12f,
                )
            }
        }

        val worlds = library.discover(k = 1, minSize = 4, semantics = predictions)

        assertEquals(
            setOf(
                LibraryWorldContent.MUSIC,
                LibraryWorldContent.SPOKEN,
                LibraryWorldContent.SOUND_EFFECTS,
            ),
            worlds.map { it.content }.toSet(),
        )
        assertTrue(
            worlds.single { it.content == LibraryWorldContent.MUSIC }
                .tracks.all { it.id.value.startsWith("music") },
        )
        assertTrue(
            worlds.single { it.content == LibraryWorldContent.SPOKEN }
                .tracks.all { it.id.value.startsWith("speech") },
        )
        assertTrue(
            worlds.single { it.content == LibraryWorldContent.SOUND_EFFECTS }
                .tracks.all { it.id.value.startsWith("effect") },
        )
    }

    @Test
    fun `small corroborated novelty groups combine into one useful category`() {
        val library = corpus {
            repeat(4) { index ->
                add(
                    id = "rock$index",
                    angle = 0.0,
                    spread = 0.0,
                    title = "Rock song $index",
                    genre = "Rock",
                )
            }
            repeat(2) { index ->
                add(
                    id = "left-meme$index",
                    angle = 0.0,
                    spread = 0.0,
                    title = "Left Meme Clip $index",
                )
            }
            repeat(4) { index ->
                add(
                    id = "electronic$index",
                    angle = 3.14,
                    spread = 0.0,
                    title = "Electronic song $index",
                    genre = "Electronic",
                )
            }
            repeat(2) { index ->
                add(
                    id = "right-meme$index",
                    angle = 3.14,
                    spread = 0.0,
                    title = "Right Meme Clip $index",
                )
            }
        }

        val worlds = library.discover(k = 2, minSize = 4)
        val novelty = worlds.single { it.content == LibraryWorldContent.NOVELTY }

        assertEquals(4, novelty.tracks.size)
        assertTrue(novelty.tracks.all { "meme" in it.id.value })
        assertEquals(1, worlds.count { it.name == "Meme & Viral Audio" })
        assertEquals(2, worlds.count { it.content == LibraryWorldContent.MUSIC })
    }

    @Test
    fun `a special route below minimum size is omitted instead of leaking into music`() {
        val library = corpus {
            repeat(6) { index ->
                add(
                    id = "music$index",
                    angle = 0.3,
                    spread = 0.0,
                    title = "Song $index",
                    genre = "Rock",
                )
            }
            repeat(2) { index ->
                add(
                    id = "meme$index",
                    angle = 0.3,
                    spread = 0.0,
                    title = "Meme Clip $index",
                )
            }
        }

        val worlds = library.discover(k = 1, minSize = 4)

        assertNull(worlds.singleOrNull { it.content == LibraryWorldContent.NOVELTY })
        val music = worlds.single()
        assertEquals(LibraryWorldContent.MUSIC, music.content)
        assertTrue(music.tracks.all { it.id.value.startsWith("music") })
    }

    @Test
    fun `only held-out precise semantic genres can name metadata sparse music`() {
        val library = corpus {
            repeat(8) { index ->
                add(
                    id = "track$index",
                    angle = 0.3,
                    spread = 0.0,
                    title = "Track $index",
                )
            }
        }
        val aboveThreshold = library.tracks.associate { track ->
            track.id to semantics(SemanticLabel.GENRE_HIP_HOP to 0.551f)
        }
        val belowThreshold = library.tracks.associate { track ->
            track.id to semantics(SemanticLabel.GENRE_HIP_HOP to 0.549f)
        }

        assertEquals(
            "Hip-Hop",
            library.discover(k = 1, minSize = 4, semantics = aboveThreshold).single().name,
        )
        assertEquals(
            "Discovery mix",
            library.discover(k = 1, minSize = 4, semantics = belowThreshold).single().name,
        )
    }

    @Test
    fun `uncalibrated semantic outputs cannot make a mix title claim`() {
        val library = corpus {
            repeat(8) { index ->
                add(
                    id = "track$index",
                    angle = 0.3,
                    spread = 0.0,
                    title = "Track $index",
                )
            }
        }
        val predictions = library.tracks.associate { track ->
            track.id to semantics(
                SemanticLabel.GENRE_POP to 0.99f,
                SemanticLabel.GENRE_METAL to 0.99f,
                SemanticLabel.INSTRUMENTAL to 0.99f,
            )
        }

        val world = library.discover(k = 1, minSize = 4, semantics = predictions).single()

        assertEquals("Discovery mix", world.name)
        assertEquals(LibraryWorldNameSource.GENERIC, world.nameSource)
        assertNull(world.semanticTitle)
    }

    @Test
    fun `a low confidence boundary track is trimmed rather than used to fill a mix`() {
        val tracks = mutableListOf<TrackDescriptor>()
        val vectors = mutableMapOf<TrackId, FloatArray>()
        fun add(id: String, x: Float, y: Float) {
            val trackId = TrackId(id)
            tracks += TrackDescriptor(
                id = trackId,
                title = id,
                artist = id,
                genre = "Disco",
            )
            vectors[trackId] = floatArrayOf(x, y, 0f, 0f, 0f, 0f, 0f, 0f)
        }
        repeat(8) { add("left$it", x = 1f, y = 0f) }
        repeat(8) { add("right$it", x = -1f, y = 0f) }
        add("boundary", x = 0f, y = 1f)

        val clustered = TrackClustering.cluster(
            ids = tracks.map { it.id },
            vectors = vectors,
            dim = dim,
            k = 2,
            minSize = 4,
        )
        val boundaryEvidence = clustered
            .flatMap { it.memberships }
            .single { it.trackId.value == "boundary" }
        val coreEvidence = clustered
            .flatMap { it.memberships }
            .filterNot { it.trackId.value == "boundary" }
        assertTrue(
            boundaryEvidence.centroidSimilarity <
                coreEvidence.minOf { it.centroidSimilarity },
            "the fixture must put the extra track outside both compact cores: $boundaryEvidence",
        )

        val worlds = LibraryWorlds.discover(
            library = tracks,
            vectors = vectors,
            dim = dim,
            k = 2,
            minSize = 4,
        )
        val admittedIds = worlds.flatMap { it.tracks }.map { it.id.value }

        assertEquals(16, admittedIds.size)
        assertTrue("boundary" !in admittedIds, "the rejected edge was used to pad a mix")
    }

    @Test
    fun `an empty library has no worlds`() {
        assertTrue(LibraryWorlds.discover(emptyList(), emptyMap(), dim).isEmpty())
        val library = corpus { repeat(6) { add("t$it", angle = 0.3, genre = "Disco") } }
        assertTrue(LibraryWorlds.discover(library.tracks, emptyMap(), dim).isEmpty())
    }

    @Test
    fun `a non-positive minimum size is rejected rather than reaching k-means`() {
        val library = corpus { repeat(6) { add("t$it", angle = 0.3, genre = "Disco") } }
        val ids = library.tracks.map { it.id }

        // Zero is a floor, not "no floor": it used to return one-track regions instead of failing.
        assertFailsWith<IllegalArgumentException> {
            TrackClustering.cluster(ids, library.vectors, dim, k = 2, minSize = 0)
        }
        assertFailsWith<IllegalArgumentException> {
            TrackClustering.cluster(ids, library.vectors, dim, k = 2, minSize = -1)
        }

        // With nothing usable the old `n < minSize` guard no longer held and seeding drew from
        // Random.nextInt(0). The message pins the refusal to the parameter check rather than to the
        // Random failure that used to stand in for it.
        val unusable = assertFailsWith<IllegalArgumentException> {
            TrackClustering.cluster(ids, emptyMap(), dim, minSize = 0)
        }
        assertTrue(
            unusable.message?.contains("Minimum cluster size must be positive") == true,
            "an empty usable set was not refused by the parameter check: ${unusable.message}",
        )

        // The fused-matrix overload takes the same floor and feeds the same seeding.
        val space = LibraryVectorSpace(
            trackIds = ids,
            rows = FloatArray(ids.size * dim) { 1f },
            dim = dim,
            source = LibraryVectorSource.AUDIO,
        )
        assertFailsWith<IllegalArgumentException> {
            TrackClustering.cluster(space, k = 2, minSize = 0)
        }

        // The public world builder forwards the same floor to clustering.
        assertFailsWith<IllegalArgumentException> { library.discover(k = 2, minSize = 0) }
        assertFailsWith<IllegalArgumentException> { library.discover(k = 2, minSize = -1) }
    }

    @Test
    fun `style blend beats shared release decade`() {
        val library = corpus {
            repeat(4) { add("game$it", angle = 0.3, spread = 0.0, genre = "Video Game Music", artist = "Jeremy Soule") }
            repeat(4) { add("rock$it", angle = 0.3, spread = 0.0, genre = "Rock", artist = "Rock$it") }
            repeat(4) { add("pop$it", angle = 0.3, spread = 0.0, genre = "Pop", artist = "Pop$it") }
            // Set 2010s across 75% of tracks so a decade claim would clear 60%.
            tracks.take(9).forEachIndexed { i, t -> tracks[i] = t.copy(year = 2011) }
        }

        val world = library.discover(k = 1).single()

        assertEquals(LibraryWorldNameSource.GENRE_BLEND, world.nameSource)
        assertTrue(world.name != "2010s")
    }

    @Test
    fun `duplicate music world titles disambiguate with distinct subgenre qualifiers`() {
        val library = corpus {
            // 100% rock family in each cloud, with no single raw subtype hitting 60% alone.
            repeat(5) { add("hard$it", angle = 0.2, spread = 0.01, genre = "Hard Rock", artist = "BandA") }
            repeat(3) { add("rockA$it", angle = 0.2, spread = 0.01, genre = "Rock", artist = "BandA") }
            repeat(2) { add("popA$it", angle = 0.2, spread = 0.01, genre = "Pop Rock", artist = "BandA") }

            repeat(5) { add("russ$it", angle = 3.2, spread = 0.01, genre = "Russian Rock", artist = "BandB") }
            repeat(3) { add("rockB$it", angle = 3.2, spread = 0.01, genre = "Rock", artist = "BandB") }
            repeat(2) { add("punkB$it", angle = 3.2, spread = 0.01, genre = "Punk Rock", artist = "BandB") }
        }

        val worlds = library.discover(k = 2)

        assertEquals(2, worlds.size)
        assertEquals(
            setOf("Rock • Hard Rock", "Rock • Russian Rock"),
            worlds.map { it.name }.toSet(),
        )
        assertTrue(worlds.all { w -> w.supportsName(w.representative) })
        val hardWorld = worlds.first { it.name == "Rock • Hard Rock" }
        assertTrue(hardWorld.supportsName(TrackDescriptor(TrackId("hr"), genre = "Hard Rock")))
        assertTrue(!hardWorld.supportsName(TrackDescriptor(TrackId("pr"), genre = "Pop Rock")))
    }

    @Test
    fun `disambiguated worlds promote a qualifier-supporting representative and reset orphaned suffixes after playlist rename`() {
        val library = corpus {
            // Central track is plain "Rock" so promoting a "Punk Rock" representative must reorder index 0.
            add("plain0", angle = 0.2, spread = 0.0, genre = "Rock", artist = "BandA")
            repeat(3) { add("plainA$it", angle = 0.2, spread = 0.02, genre = "Rock", artist = "BandA") }
            repeat(5) { add("punk$it", angle = 0.2, spread = 0.02, genre = "Punk Rock", artist = "BandA") }

            repeat(9) { add("gym$it", angle = 3.2, spread = 0.01, genre = "Rock", artist = "BandB") }
        }

        val discovered = library.discover(k = 2)
        val punkWorld = discovered.first { it.name == "Rock • Punk Rock" }
        assertEquals("Punk Rock", punkWorld.representative.genre)
        assertTrue(punkWorld.supportsName(punkWorld.representative))

        // Renaming the sibling "Rock" cluster after a playlist removes the collision, so the orphaned suffix resets.
        val gymIds = (0 until 9).mapTo(HashSet()) { TrackId("gym$it") }
        val afterGroups = LibraryWorlds.namedAfterGroups(discovered, listOf("Gym" to gymIds))
        assertEquals(setOf("Gym", "Rock"), afterGroups.map { it.name }.toSet())
    }

    @Test
    fun `genre decade title and cover invariant survive mixed or missing years after incremental joins`() {
        val seventies = (0 until 6).map { i ->
            TrackDescriptor(TrackId("d70_$i"), title = "Boogie $i", artist = "Band $i", genre = "Disco", year = 1978)
        }
        val yearless = TrackDescriptor(TrackId("d_none"), title = "Unknown Cut", artist = "Band X", genre = "Disco", year = null)
        val eighties = TrackDescriptor(TrackId("d_80"), title = "Late Groove", artist = "Band Y", genre = "Disco", year = 1982)
        val joinedWorld = LibraryWorld(
            name = "Disco • 1970s",
            tracks = seventies + listOf(yearless, eighties),
            nameSource = LibraryWorldNameSource.GENRE,
        )

        assertEquals(null, joinedWorld.disambiguationSuffix())
        assertTrue(joinedWorld.supportsName(seventies[1]))
        assertTrue(!joinedWorld.supportsName(yearless), "yearless track must not replace a 1970s decade cover")
        assertTrue(!joinedWorld.supportsName(eighties), "1980s track must not replace a 1970s decade cover")

        val retitled = LibraryWorlds.namedAfterGroups(listOf(joinedWorld), emptyList())
        assertEquals("Disco • 1970s", retitled.single().name, "decade suffix must not be stripped when joined tracks lack 1970s year")
    }
}
