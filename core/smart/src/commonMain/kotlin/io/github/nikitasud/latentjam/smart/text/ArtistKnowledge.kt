/*
 * Copyright (c) 2026 LatentJam Project
 * SPDX-License-Identifier: Apache-2.0
 */
package io.github.nikitasud.latentjam.smart.text

/**
 * What an offline teacher knows about a library artist, as a vector for SMART's descriptor space and
 * as two facts (language, decade) for the track's trusted text.
 *
 * The artist resolves through [MusicEntityResolver] to entity ids, and [ArtistKnowledgePack] keeps one
 * descriptor per entity. An artist the pack does not know gets [ArtistAdapter]'s guess from the track's
 * own trusted-text vector instead. Every asset loads lazily and fails closed, so a build without them
 * behaves exactly as before.
 */
public class ArtistKnowledge(
    private val entities: MusicEntityResolver,
    loadAdapter: () -> ByteArray? = { null },
    loadPack: () -> AssetBytes?,
) {
    private val pack: ArtistKnowledgePack? by lazy {
        runCatching { loadPack()?.let(ArtistKnowledgePack::parse) }.getOrNull()
    }
    private val adapter: ArtistAdapter? by lazy {
        runCatching { loadAdapter()?.let(ArtistAdapter::parse) }.getOrNull()
    }

    /** Forces the lazy asset reads; intended for an app-lifetime background coroutine. */
    public fun preload() {
        pack
        adapter
    }

    /**
     * The descriptor for a track tagged [artist]. The whole tag is tried first, then [primaryArtist],
     * because a collaboration's tag rarely names a single entity. When the pack knows neither, the
     * adapter guesses from [text], the track's trusted-text vector. Null when there is nothing to go on.
     */
    public fun descriptor(artist: String?, primaryArtist: String? = null, text: FloatArray? = null): FloatArray? {
        val knowledge = pack
        val known = knowledge?.let { firstKnown(artist, primaryArtist, it::descriptor) }
        // Without the pack the adapter's guesses would be the only descriptors, a space it was never
        // measured alone in; it only fills the pack's gaps.
        if (known != null || knowledge == null) return known
        return text?.let { adapter?.descriptor(it) }
    }

    /**
     * The adapter fallback descriptor from [text] when the pack does not cover this artist (or its
     * pack entry was rejected as a foreign-script homonym). Null when the pack or adapter is absent.
     */
    public fun adapterDescriptor(text: FloatArray?): FloatArray? =
        if (pack == null || text == null) null else unpacked?.descriptor(text) ?: adapter?.descriptor(text)

    // Only for the length of [forManyTracks].
    private var unpacked: ArtistAdapter.Unpacked? = null

    /** [adapterDescriptor] is several times faster within [block], for some memory; one such run at a time, on one thread. */
    internal inline fun <T> forManyTracks(block: () -> T): T {
        unpacked = try {
            if (pack == null) null else adapter?.Unpacked()
        } catch (_: Throwable) {
            null // Without the memory for it the packed form gives the same answers.
        }
        try {
            return block()
        } finally {
            unpacked = null
        }
    }

    /**
     * The teacher's language and decade for a track tagged [artist], read from the same entity
     * [descriptor] uses. Null when the pack does not know the artist; the adapter guesses no facts.
     */
    public fun facts(artist: String?, primaryArtist: String? = null): ArtistFacts? =
        pack?.let { firstKnown(artist, primaryArtist, it::facts) }

    /**
     * The pack entity [descriptor] and [facts] read for a track tagged [artist], or null when the pack
     * knows no confident entity for it: the artist's identity for tables keyed by entity (co-listening).
     */
    public fun entity(artist: String?, primaryArtist: String? = null): Int? =
        pack?.let { firstKnown(artist, primaryArtist, it::entityOf) }

    /**
     * The artist list for [ArtistSets.parse]: a credit part is known when the pack holds an entity of exactly that name,
     * and its key is that entity, so aliases and spellings of one artist share a key. [KnownArtists.NONE] without the pack.
     */
    public fun knownArtists(): KnownArtists {
        val knowledge = pack ?: return KnownArtists.NONE
        return object : KnownArtists {
            override fun canonical(matchKey: Long): Long? = null

            override fun canonicalOf(raw: String): Long? {
                val ids = entities.resolve(raw).takeIf(IntArray::isNotEmpty) ?: return null
                return knowledge.namedEntity(ids, raw)?.let { ENTITY_KEY or it.toLong() }
            }
        }
    }

    /**
     * The facts of the pack entity an [ArtistSets] key from [knownArtists] names, or null for a name-hash key or an
     * entity the pack holds no confident record for.
     */
    public fun entityFacts(artistKey: Long): ArtistFacts? {
        if (artistKey ushr 31 != ENTITY_KEY ushr 31) return null // entity keys: ENTITY_KEY or a 31-bit id
        return pack?.factsOfEntity((artistKey and ENTITY_KEY.inv()).toInt())
    }

    private inline fun <T : Any> firstKnown(
        artist: String?,
        primaryArtist: String?,
        read: (IntArray, String) -> T?,
    ): T? = listOfNotNull(artist, primaryArtist?.takeIf { it != artist })
        .filter { TrustedMetadata.artist(it) != null }
        .firstNotNullOfOrNull { name -> entities.resolve(name).takeIf(IntArray::isNotEmpty)?.let { read(it, name) } }
}

/** Marks an artist key that names a pack entity, so it never equals a name hash (ArtistSets.keyHash). */
private const val ENTITY_KEY: Long = 0x4000_0000_0000_0000L

