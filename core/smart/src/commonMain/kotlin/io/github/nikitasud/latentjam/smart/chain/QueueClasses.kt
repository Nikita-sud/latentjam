/*
 * Copyright (c) 2026 LatentJam Project
 * SPDX-License-Identifier: Apache-2.0
 */
package io.github.nikitasud.latentjam.smart.chain

/**
 * Kinds of track that jar in a queue started outside them: children's songs, memes, political songs, chanson, karaoke,
 * spoken word, and dance music after a calm seed ([ChainTuning.queueClasses]). A candidate of a kind its seed is not of
 * loses [lambda] standard deviations of the hop's candidate scores, like [ChainTuning.artistRunPenalty]: it still
 * plays when nothing else fits. The lexicons are the ranker's tag classes; memes stay welcome after sound- and
 * mood-led seeds (soundtracks, games, comedy), and chanson pays after every seed outside it.
 */
internal class QueueClasses(val lambda: Float) {
    private class Kind(
        val name: String,
        val genre: List<String>,
        val tokens: Set<String> = emptySet(),
        val text: List<String> = emptyList(),
        /** The kind pays only after a seed of one of these kinds; empty is any seed. */
        val seedIn: Set<String> = emptySet(),
        /** The kind is free after a seed of one of these kinds. */
        val seedNotIn: Set<String> = emptySet(),
        /** False for kinds that only describe the seed. */
        val pays: Boolean = true,
    ) {
        fun matches(meta: TrackMeta): Boolean {
            val g = meta.genre.orEmpty().lowercase()
            if (genre.any { has(g, it) }) return true
            if (tokens.isNotEmpty() && g.split(';').any { it.trim() in tokens }) return true
            if (text.isEmpty()) return false
            val s = listOf(meta.title, meta.artist, meta.album).joinToString(" | ") { it.orEmpty() }.lowercase()
            return text.any { has(s, it) }
        }

        /**
         * Substring, except the short words that hide inside others ("memento", "post-rock", "radio edit"): those match
         * as whole words only (PLAN_FIXN2 Q). Queue hygiene adds its own unit to every jarring row, so a false match
         * would cost three spreads.
         */
        private fun has(s: String, entry: String): Boolean = WHOLE_WORDS[entry]?.containsMatchIn(s) ?: (entry in s)
    }

    /** The music classes depend on snapshot metadata. Only the penalties depend on the seed. */
    internal class Labels(tracks: List<SnapshotTrack>) {
        private val masks = IntArray(tracks.size) { row ->
            var mask = 0
            for (i in KINDS.indices) {
                if (KINDS[i].matches(tracks[row].meta)) mask = mask or (1 shl i)
            }
            mask
        }

        init {
            check(KINDS.size <= Int.SIZE_BITS)
        }

        fun penalised(seedRow: Int): BooleanArray {
            val seedKinds = HashSet<String>()
            for (i in KINDS.indices) {
                if ((masks[seedRow] and (1 shl i)) != 0) seedKinds.add(KINDS[i].name)
            }
            var paying = 0
            for (i in KINDS.indices) {
                val kind = KINDS[i]
                if (kind.pays && kind.name !in seedKinds &&
                    (kind.seedIn.isEmpty() || kind.seedIn.any { it in seedKinds }) &&
                    kind.seedNotIn.none { it in seedKinds }
                ) paying = paying or (1 shl i)
            }
            return BooleanArray(masks.size) { row -> row != seedRow && (masks[row] and paying) != 0 }
        }
    }

    fun penalised(snapshot: SmartSnapshot, seedRow: Int): BooleanArray =
        snapshot.queueLabels.penalised(seedRow)

    private companion object {
        /** Entries matched on word boundaries; "radio" never as a version note ("radio edit", "radio mix"). */
        val WHOLE_WORDS: Map<String, Regex> = listOf("happy birthday", "meme", "interview", "ost", "radio").associateWith { word ->
            val tail = if (word == "radio") "(?!\\s+(?:edit|mix|version))" else ""
            Regex("(?<![\\p{L}\\p{N}])" + Regex.escape(word) + "(?![\\p{L}\\p{N}])" + tail)
        }

        val KINDS = listOf(
            Kind(
                "kids",
                genre = listOf("children", "kids", "nursery", "lullab", "детск", "animation ost", "kid-friendly", "kid friendly"),
                // "Happy Birthday", never a bare "birthday" (The Birthday Massacre, the Beatles' "Birthday").
                text = listOf("смешарик", "smeshariki", "мультфильм", "happy birthday"),
            ),
            Kind(
                "meme",
                genre = listOf("meme", "sound effect", "tiktok", "voice recording", "ringtone", "game audio"),
                text = listOf("meme", "-мем", " мем", "sound effect"),
                seedNotIn = setOf("soundMood"),
            ),
            Kind(
                "political",
                genre = listOf("patriotic", "revolutionary song", "soviet song", "political", "military", "patriotic folk"),
                text = listOf("донбасс"),
            ),
            Kind("chanson", genre = listOf("chanson", "шансон")),
            Kind("karaoke", genre = listOf("karaoke"), text = listOf("karaoke", "originally performed by")),
            Kind(
                "spoken",
                genre = listOf(
                    "spoken word", "field recording", "audiobook", "podcast", "speech", "jingle", "comedy sketch", "interview",
                    "spoken weird", "sound poetry", "radio art", "audio collage", "sound collage", "musique concrete", "sound art",
                ),
                tokens = setOf("radio"),
                // Not carols: "Carol of the Bells" is a song (and with queue hygiene a false match costs three spreads).
                text = listOf("field recording", "audiobook", "interview"),
            ),
            Kind(
                "energetic",
                genre = listOf(
                    "electro house", "big room", "dubstep", "drum and bass", "drum & bass", "dnb", "trance", "hardstyle", "techno",
                    "eurodance", "breakbeat", "edm", "future bass", "hardcore", "phonk", "dance-pop", "deep house", "tech house",
                    "progressive house", "future house", "bass house",
                ),
                tokens = setOf("electro", "house", "dance", "electronic dance music"),
                seedIn = setOf("calm"),
            ),
            Kind(
                "calm",
                genre = listOf(
                    "ambient", "downtempo", "chill", "lo-fi", "lofi", "new age", "drone", "dungeon synth", "trip hop", "trip-hop",
                    "meditation", "sleep", "minimalism",
                ),
                pays = false,
            ),
            // Sound- and mood-led seeds, the owner rounds' typing words: memes fit after them.
            Kind(
                "soundMood",
                genre = listOf(
                    "ost", "soundtrack", "score", "anime", "game", "ambient", "chill", "lo-fi", "new age", "dungeon", "downtempo",
                    "meme", "comedy", "sound effect", "tiktok", "instrumental", "classical", "orchestral", "epic",
                ),
                pays = false,
            ),
        )
    }
}
