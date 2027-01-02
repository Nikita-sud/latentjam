/*
 * Copyright (c) 2026 LatentJam Project
 * SPDX-License-Identifier: Apache-2.0
 */
package io.github.nikitasud.latentjam.smart

import kotlinx.coroutines.CancellationException

/**
 * One snapshot file per model version (`<base>.<version>.bin`) beside the single legacy file (`<base>.bin`) that
 * released builds read and write. Builds with different audio encoders on one phone then keep each other's vectors:
 * installing one never makes the other re-analyse the library. A version's first load adopts the legacy file when
 * it holds that version (the stores check the version on load). Saving the version that adopted the legacy file
 * retires it: by then the versioned file holds everything it could have offered. The files of the versions in
 * [replaced], which no build will read again, go with the first save, and the legacy file with them: an upgrade whose
 * encoder changed would otherwise keep the previous release's vectors on disk forever (up to 64 MiB).
 */
public class VersionedIndexStore(
    private val baseName: String,
    private val replaced: List<String> = emptyList(),
    private val store: (fileName: String) -> IndexStore,
) : IndexStore {
    private val stores = HashMap<String, IndexStore>()
    private val legacy: IndexStore by lazy { store("$baseName.bin") }
    private var adoptedLegacy: String? = null
    private var replacedRetired = false

    private fun forVersion(modelVersion: String): IndexStore =
        stores.getOrPut(modelVersion) { store(fileNameFor(baseName, modelVersion)) }

    override suspend fun load(modelVersion: String): Map<TrackId, FloatArray>? =
        loadSnapshot(modelVersion)?.entries

    override suspend fun loadSnapshot(modelVersion: String): StoredIndexSnapshot? =
        forVersion(modelVersion).loadSnapshot(modelVersion)
            ?: legacy.loadSnapshot(modelVersion)?.also { adoptedLegacy = modelVersion }

    /**
     * Streams like the stores it wraps (never one map of the whole library: the default would load the snapshot
     * whole). The legacy file is read only when the version's own file delivered nothing: rows from a damaged
     * version file are never mixed with the legacy file's (the receiver discards them on null, as for any store).
     */
    override suspend fun loadRows(
        modelVersion: String,
        row: (id: TrackId, vector: FloatArray, identity: String?) -> Unit,
    ): Map<TrackId, String>? {
        var delivered = 0
        val own = forVersion(modelVersion).loadRows(modelVersion) { id, vector, identity ->
            delivered++
            row(id, vector, identity)
        }
        if (own != null || delivered > 0) return own
        return legacy.loadRows(modelVersion, row)?.also { adoptedLegacy = modelVersion }
    }

    override suspend fun save(modelVersion: String, entries: Map<TrackId, FloatArray>) {
        forVersion(modelVersion).save(modelVersion, entries)
        retireLegacy(modelVersion)
    }

    override suspend fun saveSnapshot(modelVersion: String, snapshot: StoredIndexSnapshot) {
        forVersion(modelVersion).saveSnapshot(modelVersion, snapshot)
        retireLegacy(modelVersion)
    }

    private suspend fun retireLegacy(modelVersion: String) {
        if (adoptedLegacy == modelVersion || (replaced.isNotEmpty() && !replacedRetired)) {
            if (cleared(legacy)) adoptedLegacy = null
        }
        if (replacedRetired) return
        var all = true
        for (version in replaced) if (version != modelVersion && !cleared(forVersion(version))) all = false
        // A file that could not be deleted now is tried again after the next save.
        replacedRetired = all
    }

    private suspend fun cleared(store: IndexStore): Boolean = try {
        store.clear()
        true
    } catch (cancelled: CancellationException) {
        throw cancelled
    } catch (_: Exception) {
        false
    }

    /** Explicit reset only. Each selected store owns its segments, manifest and platform-specific backup files.
     * A previous release may never have been opened in this process. Keep unrelated builds, even in the legacy slot.
     */
    internal suspend fun clearAnalysisVersions(current: String, previous: List<String>) {
        val versions = (previous + current).distinct()
        for (version in versions) forVersion(version).clear()
        if (versions.any { version -> legacy.loadRows(version) { _, _, _ -> } != null }) {
            legacy.clear()
            adoptedLegacy = null
        }
    }

    /** Deletes the snapshots of the versions this store has used, and the legacy file. */
    override suspend fun clear() {
        for (s in stores.values) s.clear()
        legacy.clear()
        adoptedLegacy = null
    }

    public companion object {
        /** `<base>.<version>.bin`, the version reduced to file-name characters. */
        public fun fileNameFor(baseName: String, modelVersion: String): String =
            "$baseName.${modelVersion.map { if (it.isLetterOrDigit() || it == '-' || it == '_' || it == '.') it else '_' }.joinToString("")}.bin"
    }
}
