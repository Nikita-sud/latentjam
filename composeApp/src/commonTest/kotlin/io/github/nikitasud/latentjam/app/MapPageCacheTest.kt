package io.github.nikitasud.latentjam.app

import io.github.nikitasud.latentjam.history.TrackStats
import io.github.nikitasud.latentjam.smart.TrackDescriptor
import io.github.nikitasud.latentjam.smart.TrackId
import io.github.nikitasud.latentjam.smart.cluster.LibraryLayout
import io.github.nikitasud.latentjam.smart.cluster.LibraryWorld
import io.github.nikitasud.latentjam.smart.cluster.StoredLibraryLayout
import kotlinx.coroutines.CancellationException
import kotlinx.coroutines.test.runTest
import kotlin.test.Test
import kotlin.test.assertEquals
import kotlin.test.assertFailsWith
import kotlin.test.assertNotSame
import kotlin.test.assertNull
import kotlin.test.assertSame
import kotlin.time.TestTimeSource
import kotlin.time.Duration.Companion.minutes

class MapPageCacheTest {
    private val a = TrackId("a")
    private val b = TrackId("b")
    private fun layout(fingerprint: Long = 10, ids: List<TrackId> = listOf(a, b)) =
        StoredLibraryLayout(ids.associateWith { floatArrayOf(0.2f, 0.4f) }, fingerprint)
    private val missing = StoredLibraryLayout(emptyMap(), null)
    private fun stats(plays: Int) = mapOf(a to TrackStats(plays, 0, 0, 0, 0))

    @Test fun `warm return reads neither disk nor history and retains render caches`() = runTest {
        val cache = MapPageCache()
        var loads = 0
        var reads = 0
        repeat(3) {
            val geometry = cache.layout(listOf(a, b), 10, { loads++; layout() }, { error("No recompute") })!!
            val page = cache.page(geometry, mapOf(a to 0, b to 1), listOf("A", "B"), 1) { reads++; stats(7) }
            val again = cache.page(geometry, mapOf(a to 0, b to 1), listOf("A", "B"), 1) { error("No read") }
            assertSame(page, again)
            assertSame(page.dotIndex, again.dotIndex)
            assertSame(page.centroids, again.centroids)
        }
        assertEquals(1, loads)
        assertEquals(1, reads)
    }

    @Test fun `map return reuses one dot style and rebuilds for selection lens scale and history`() = runTest {
        val cache = MapPageCache()
        val layout = layout()
        val page = cache.page(layout, mapOf(a to 0, b to 1), listOf("A", "B"), 1) { stats(7) }
        val initial = page.dotVisuals(MapLens.WORLDS, 0, 1f)
        assertSame(initial, page.dotVisuals(MapLens.WORLDS, 0, 1f))
        val scaled = page.dotVisuals(MapLens.WORLDS, 0, 2f)
        assertEquals(initial.maxRadiusPx * 2f, scaled.maxRadiusPx)
        val selected = page.dotVisuals(MapLens.WORLDS, 1, 2f)
        assertNotSame(scaled.layers, selected.layers)
        val plays = page.dotVisuals(MapLens.PLAYS, MapDot.NO_REGION, 2f)
        assertNotSame(selected, plays)
        val cleared = cache.page(layout, mapOf(a to 0, b to 1), listOf("A", "B"), 2) { emptyMap() }
        assertNotSame(plays, cleared.dotVisuals(MapLens.PLAYS, MapDot.NO_REGION, 2f))
    }

    @Test fun `history updates and clearing change facts without loading or computing geometry`() = runTest {
        val cache = MapPageCache()
        val geometry = cache.layout(listOf(a, b), 10, { layout() }, { error("No recompute") })!!
        val first = cache.page(geometry, mapOf(a to 0, b to 1), listOf("A", "B"), 1) { stats(7) }
        val second = cache.page(geometry, mapOf(a to 0, b to 1), listOf("A", "B"), 2) { stats(8) }
        assertEquals(8, second.dots.first { it.trackId == a }.plays)
        assertEquals(first.dots.map { it.x to it.y }, second.dots.map { it.x to it.y })
        val cleared = cache.page(geometry, mapOf(a to 0, b to 1), listOf("A", "B"), 3) { emptyMap() }
        assertEquals(2, cleared.listening.neverPlayed)
        assertEquals(0, cleared.listening.maxPlays)
        assertSame(geometry, cache.layout(listOf(a, b), 10, { error("No read") }, { error("No recompute") }))
    }

    @Test fun `new labels and region membership invalidate only the presentation`() = runTest {
        val cache = MapPageCache()
        val geometry = layout()
        val first = cache.page(geometry, mapOf(a to 0, b to 1), listOf("A", "B"), 1) { stats(4) }
        val localized = cache.page(geometry, mapOf(a to 0, b to 1), listOf("А", "Б"), 1) { stats(4) }
        assertNotSame(first, localized)
        assertEquals(listOf("А", "Б"), localized.regionNames)
        val regrouped = cache.page(geometry, mapOf(a to 1, b to 0), listOf("А", "Б"), 1) { stats(4) }
        assertEquals(1, regrouped.dots.first { it.trackId == a }.region)
        assertEquals(4, regrouped.listening.regions.first { it.region == 1 }.plays)
    }

    @Test fun `same ids with changed vectors recompute and then reuse new layout`() = runTest {
        val cache = MapPageCache()
        val old = cache.layout(listOf(a, b), 10, { layout() }, { error("No recompute") })!!
        var builds = 0
        val new = cache.layout(listOf(a, b), 11, { old }, { previous ->
            assertSame(old, previous)
            builds++
            layout(11)
        })!!
        assertEquals(11, new.fingerprint)
        assertSame(new, cache.layout(listOf(a, b), 11, { error("No read") }, { error("No recompute") }))
        assertEquals(1, builds)
    }

    @Test fun `deleted tracks do not survive in cached positions`() = runTest {
        val cache = MapPageCache()
        val old = cache.layout(listOf(a, b), 10, { layout() }, { error("No recompute") })!!
        val new = cache.layout(listOf(a), 12, { old }, { layout(12, listOf(a)) })!!
        val page = cache.page(new, mapOf(a to 0), listOf("A"), 1) { stats(2) }
        assertEquals(listOf(a), page.dots.map { it.trackId })
    }

    @Test fun `unclaimed dots and regions without dots retain their identities`() = runTest {
        val cache = MapPageCache()
        val page = cache.page(layout(), mapOf(a to 0, TrackId("not drawable") to 1), listOf("A", "B"), 1) { stats(1) }
        assertEquals(MapDot.NO_REGION, page.dots.first { it.trackId == b }.region)
        assertEquals(listOf(0, 1), page.listening.regions.map { it.region })
    }

    @Test fun `failed disk save still permits a warm in-memory return`() = runTest {
        val cache = MapPageCache()
        val computed = cache.layout(listOf(a, b), 10, { missing }, { layout() })!!
        assertSame(computed, cache.layout(listOf(a, b), 10, { error("Disk remains empty") }, { error("No recompute") }))
    }

    @Test fun `cancelled or mismatched builds never poison the cache`() = runTest {
        val cache = MapPageCache()
        assertFailsWith<CancellationException> {
            cache.layout(listOf(a, b), 10, { missing }, { throw CancellationException() })
        }
        assertNull(cache.layout(listOf(a, b), 10, { missing }, { layout(11) }))
        val built = cache.layout(listOf(a, b), 10, { missing }, { layout() })!!
        assertEquals(10, built.fingerprint)
    }

    @Test fun `a failed statistics read keeps the previous presentation retryable`() = runTest {
        val cache = MapPageCache()
        val geometry = layout()
        val old = cache.page(geometry, mapOf(a to 0), listOf("A"), 1) { stats(1) }
        assertFailsWith<IllegalStateException> {
            cache.page(geometry, mapOf(a to 0), listOf("A"), 2) { error("Read failed") }
        }
        assertSame(old, cache.page(geometry, mapOf(a to 0), listOf("A"), 1) { error("Cached") })
        assertEquals(2, cache.page(geometry, mapOf(a to 0), listOf("A"), 2) { stats(2) }.listening.maxPlays)
    }

    @Test fun aRecentlyComputedLayoutIsShownAgainWhileTheVectorsMove() = runTest {
        val clock = TestTimeSource()
        val cache = MapPageCache(clock)
        var computes = 0
        val compute: suspend (StoredLibraryLayout) -> StoredLibraryLayout? = { computes++; layout(fingerprint = 10L + computes) }
        val first = cache.layout(listOf(a, b), 11, { missing }, compute, reuseRecentFor = 5.minutes)!!
        // An analysed track moved the fingerprint: the layout from a minute ago is shown again.
        clock += 1.minutes
        assertSame(first, cache.layout(listOf(a, b), 99, { missing }, compute, reuseRecentFor = 5.minutes))
        assertEquals(1, computes)
        // After the window, or for another population, it is computed afresh.
        clock += 5.minutes
        cache.layout(listOf(a, b), 12, { missing }, compute, reuseRecentFor = 5.minutes)
        assertEquals(2, computes)
        assertEquals(null, cache.layout(listOf(a), 13, { missing }, { computes++; null }, reuseRecentFor = 5.minutes))
        assertEquals(3, computes)
        // Vectors of another kind (metadata only, then audio too) are never drawn from the old layout.
        val metadata = cache.layout(listOf(a, b), 14, { missing }, { computes++; layout(fingerprint = 14) }, reuseRecentFor = 5.minutes, source = "metadata")!!
        clock += 1.minutes
        assertSame(metadata, cache.layout(listOf(a, b), 15, { missing }, compute, reuseRecentFor = 5.minutes, source = "metadata"))
        val before = computes
        cache.layout(listOf(a, b), 16, { missing }, { computes++; layout(fingerprint = 16) }, reuseRecentFor = 5.minutes, source = "fused")
        assertEquals(before + 1, computes)
    }

    @Test fun `a background rebuild revision reloads the layout from disk`() = runTest {
        val cache = MapPageCache()
        val warm = cache.layout(listOf(a, b), 20, { layout(20) }, { error("No recompute") })!!
        assertSame(warm, cache.layout(listOf(a, b), 20, { error("No read") }, { error("No recompute") }))
        // Same vectors, so the same fingerprint: only the revision says disk holds a newer layout.
        val rebuilt = StoredLibraryLayout(listOf(a, b).associateWith { floatArrayOf(0.7f, 0.1f) }, 20)
        val swapped = cache.layout(listOf(a, b), 20, { rebuilt }, { error("No recompute") }, revision = 1)!!
        assertSame(rebuilt, swapped)
        assertSame(rebuilt, cache.layout(listOf(a, b), 20, { error("No read") }, { error("No recompute") }, revision = 1))
    }

    /** The layout a recompute starts from: one shown at revision 0, [disk] stored since, then the library changed. */
    private suspend fun warmStart(ids: List<TrackId>, disk: StoredLibraryLayout, revision: Long): StoredLibraryLayout? {
        val cache = MapPageCache()
        cache.layout(ids, 10, { layout(10, ids) }, { error("No recompute") })
        var start: StoredLibraryLayout? = null
        cache.layout(ids, 30, { disk }, { previous -> start = previous; layout(30, ids) }, revision = revision)
        return start
    }

    @Test fun `a library changed after a background rebuild starts from the rebuilt layout`() = runTest {
        val ids = List(LibraryLayout.EXACT_MAX_TRACKS + 1) { TrackId("t$it") }
        val rebuilt = StoredLibraryLayout(ids.associateWith { floatArrayOf(0.7f, 0.1f) }, 20)
        assertSame(rebuilt, warmStart(ids, rebuilt, revision = 1))
    }

    @Test fun `without a rebuilt layout to start from the one in memory is kept`() = runTest {
        val ids = List(LibraryLayout.EXACT_MAX_TRACKS + 1) { TrackId("t$it") }
        val other = StoredLibraryLayout(ids.associateWith { floatArrayOf(0.7f, 0.1f) }, 20)
        // No rebuild ran: the disk may only be behind, after a failed save.
        assertEquals(10, warmStart(ids, other, revision = 0)?.fingerprint)
        // A rebuild ran, and its layout cannot be read.
        assertEquals(10, warmStart(ids, missing, revision = 1)?.fingerprint)
        // A library small enough for the exact layout has no refresh state its start would have to match.
        assertEquals(10, warmStart(listOf(a, b), layout(20), revision = 1)?.fingerprint)
    }

    @Test fun `history updates reuse static map geometry and region changes invalidate the page`() = runTest {
        val cache = MapPageCache()
        val geometry = layout()
        val ta = TrackDescriptor(id = a, audioUri = "file:///a.mp3", artist = "Artist A", title = "Song A", genre = "Rock")
        val tb = TrackDescriptor(id = b, audioUri = "file:///b.mp3", artist = "Artist B", title = "Song B", genre = "Jazz")
        val regionsOne = listOf(
            LibraryWorld("Rock", listOf(ta)),
            LibraryWorld("Jazz", listOf(tb)),
        )
        val first = cache.page(geometry, mapOf(a to 0, b to 1), listOf("Rock", "Jazz"), 1, regionsOne) { stats(3) }
        val afterPlay = cache.page(geometry, mapOf(a to 0, b to 1), listOf("Rock", "Jazz"), 2, regionsOne) { stats(4) }
        assertNotSame(first, afterPlay)
        assertSame(first.dotIndex, afterPlay.dotIndex)
        assertSame(first.labelDensity, afterPlay.labelDensity)
        assertSame(first.centroids, afterPlay.centroids)
        assertSame(first.macroLabels, afterPlay.macroLabels)

        val regionsRenamed = listOf(
            LibraryWorld("Indie Rock", listOf(ta)),
            LibraryWorld("Jazz", listOf(tb)),
        )
        val rebuilt = cache.page(geometry, mapOf(a to 0, b to 1), listOf("Rock", "Jazz"), 2, regionsRenamed) { stats(4) }
        assertNotSame(afterPlay, rebuilt)
        assertNotSame(afterPlay.labelDensity, rebuilt.labelDensity)
        assertEquals(regionsRenamed, rebuilt.regions)
    }
}
