/*
 * Copyright (c) 2026 LatentJam Project
 * SPDX-License-Identifier: Apache-2.0
 */
package io.github.nikitasud.latentjam.smart

import kotlinx.coroutines.test.runTest
import kotlin.test.Test
import kotlin.test.assertEquals
import kotlin.test.assertNotNull
import kotlin.test.assertNull
import kotlin.test.assertTrue

class VersionedIndexStoreTest {
    /** Files by name, each holding one version's snapshot (a load of another version reads nothing, as on disk). */
    private val files = HashMap<String, Pair<String, Map<TrackId, FloatArray>>>()

    private fun file(name: String) = object : IndexStore {
        override suspend fun load(modelVersion: String) = files[name]?.takeIf { it.first == modelVersion }?.second
        override suspend fun save(modelVersion: String, entries: Map<TrackId, FloatArray>) { files[name] = modelVersion to entries }
        override suspend fun clear() { files.remove(name) }
    }

    private fun row(x: Float) = mapOf(TrackId("t") to floatArrayOf(x))

    @Test
    fun savingAnotherEncoderPreservesAnUnmigratedLegacySnapshotForRollback() = runTest {
        files["smart_index.bin"] = "previous" to row(1f)
        val store = VersionedIndexStore("smart_index", store = ::file)
        assertNull(store.load("current"))
        store.saveSnapshot("current", StoredIndexSnapshot(row(2f)))
        val restart = VersionedIndexStore("smart_index", store = ::file)
        assertNotNull(restart.loadRows("previous") { _, _, _ -> })
        restart.save("current", row(3f))
        assertEquals("previous", files["smart_index.bin"]?.first)
        restart.save("previous", row(1f))
        assertNull(files["smart_index.bin"])
    }

    @Test
    fun resetOnlyDeletesNamedVersionsEvenIfOthersWereOpened() = runTest {
        files["smart_index.bin"] = "unrelated-legacy" to row(1f)
        val store = VersionedIndexStore("smart_index", store = ::file)
        store.save("previous", row(2f))
        store.save("previous-preview", row(5f))
        store.save("current", row(3f))
        store.save("unrelated", row(4f))
        store.clearAnalysisVersions("current", listOf("previous", "previous-preview"))
        assertEquals(setOf("smart_index.bin", "smart_index.unrelated.bin"), files.keys)
        store.clearAnalysisVersions("current", listOf("unrelated-legacy"))
        assertEquals(setOf("smart_index.unrelated.bin"), files.keys)
    }

    @Test
    fun twoEncodersKeepTheirOwnVectorsAndTheLegacyFileIsAdoptedThenRetired() = runTest {
        // An earlier release's single file holds encoder A; this build runs encoder B.
        files["smart_index.bin"] = "A" to row(1f)
        val store = VersionedIndexStore("smart_index", store = ::file)
        assertNull(store.load("B"), "B has nothing yet")
        assertEquals(1f, store.load("A")!!.getValue(TrackId("t"))[0], "A's first load adopts the legacy file")
        store.save("A", row(1f))
        store.save("B", row(2f))
        // The first save retires the legacy file: an upgrade must not keep the old vectors forever.
        assertEquals(setOf("smart_index.A.bin", "smart_index.B.bin"), files.keys)
        assertEquals(2f, store.load("B")!!.getValue(TrackId("t"))[0])
        assertEquals(1f, store.load("A")!!.getValue(TrackId("t"))[0])
        assertNull(files["smart_index.bin"])
        assertEquals("smart_index.mnv4-960-clean-a0-fma-v1-p50q4aq.bin", VersionedIndexStore.fileNameFor("smart_index", "mnv4-960-clean-a0-fma-v1-p50q4aq"))
        assertEquals("smart_energy.semantic-energy-v1-x_y.bin", VersionedIndexStore.fileNameFor("smart_energy", "semantic-energy-v1-x/y"))
    }

    @Test
    fun aReplacedFileThatCouldNotBeDeletedGoesAfterTheNextSave() = runTest {
        files["smart_index.A.bin"] = "A" to row(1f)
        files["smart_index.C.bin"] = "C" to row(3f)
        var failures = 1
        val store = VersionedIndexStore("smart_index", replaced = listOf("A", "C")) { name ->
            val real = file(name)
            object : IndexStore by real {
                override suspend fun clear() {
                    if (name == "smart_index.A.bin" && failures-- > 0) error("busy")
                    real.clear()
                }
            }
        }
        store.save("B", row(2f))
        assertEquals(setOf("smart_index.A.bin", "smart_index.B.bin"), files.keys)
        store.save("B", row(2f))
        assertEquals(setOf("smart_index.B.bin"), files.keys)
    }

    @Test
    fun theFilesOfAReplacedVersionGoOnceTheNewOneIsSaved() = runTest {
        files["smart_index.A.bin"] = "A" to row(1f)
        files["smart_index.C.bin"] = "C" to row(3f)
        val store = VersionedIndexStore("smart_index", replaced = listOf("A"), store = ::file)
        assertNull(store.load("B"), "the old vectors are not taken for the new version's")
        assertEquals(setOf("smart_index.A.bin", "smart_index.C.bin"), files.keys)
        store.save("B", row(2f))
        assertEquals(setOf("smart_index.B.bin", "smart_index.C.bin"), files.keys)
    }

    @Test
    fun theFirstSaveOfThisModelDropsWhatEveryEarlierReleaseKept() = runTest {
        for ((base, versions) in listOf("smart_index" to REPLACED_AUDIO_VERSIONS, "smart_energy" to REPLACED_ENERGY_VERSIONS)) {
            files.clear()
            files["$base.bin"] = "an older encoder" to row(1f)
            for (version in versions) files[VersionedIndexStore.fileNameFor(base, version)] = version to row(2f)
            VersionedIndexStore(base, replaced = versions, store = ::file).save("current", row(3f))
            assertEquals(setOf("$base.current.bin"), files.keys)
        }
        assertTrue(AUDIO_MODEL_VERSION !in REPLACED_AUDIO_VERSIONS && AUDIO_ENERGY_VERSION !in REPLACED_ENERGY_VERSIONS)
    }

    /** A store that only streams: a whole-snapshot load fails the test. [damagedAfter] rows, then damage (null). */
    private fun streaming(name: String, damagedAfter: Int? = null) = object : IndexStore {
        override suspend fun load(modelVersion: String): Map<TrackId, FloatArray>? = error("$name: loaded whole")
        override suspend fun loadSnapshot(modelVersion: String): StoredIndexSnapshot? = error("$name: loaded whole")
        override suspend fun loadRows(
            modelVersion: String,
            row: (id: TrackId, vector: FloatArray, identity: String?) -> Unit,
        ): Map<TrackId, String>? {
            val stored = files[name]?.takeIf { it.first == modelVersion }?.second ?: return null
            for ((i, e) in stored.entries.withIndex()) {
                if (damagedAfter != null && i == damagedAfter) return null
                row(e.key, e.value, null)
            }
            return if (damagedAfter != null) null else emptyMap()
        }
        override suspend fun save(modelVersion: String, entries: Map<TrackId, FloatArray>) { files[name] = modelVersion to entries }
        override suspend fun clear() { files.remove(name) }
    }

    @Test
    fun rowsStreamThroughAndTheLegacyFileIsReadOnlyWhenTheVersionFileGaveNothing() = runTest {
        files["smart_index.bin"] = "A" to row(1f)
        val got = ArrayList<Float>()
        assertNotNull(VersionedIndexStore("smart_index") { streaming(it) }.loadRows("A") { _, v, _ -> got += v[0] })
        assertEquals(listOf(1f), got)
        // A version file that delivers rows and then turns out damaged is no snapshot: the legacy file is not mixed in.
        files["smart_index.A.bin"] = "A" to mapOf(TrackId("a") to floatArrayOf(5f), TrackId("b") to floatArrayOf(6f))
        got.clear()
        assertNull(VersionedIndexStore("smart_index") { streaming(it, damagedAfter = 1) }.loadRows("A") { _, v, _ -> got += v[0] })
        assertEquals(listOf(5f), got)
    }
}
