/*
 * Copyright (c) 2026 LatentJam Project
 * SPDX-License-Identifier: Apache-2.0
 */
package io.github.nikitasud.latentjam.smart.text

/** Only explicit missing-field labels. Avoid fuzzy matching, punctuation folding and single-word stage names. */
internal object TrustedMetadata {
    private val missingCredits = setOf(
        "<unknown>", "unknown artist", "unknown artists", "no artist", "not specified",
        "various artists", "various artist", "varios artistas", "artistes divers", "artisti vari",
        "verschiedene interpreten", "разные исполнители", "различные исполнители",
        "неизвестный исполнитель", "невідомий виконавець", "unbekannter künstler", "unbekannter kunstler",
        "artiste inconnu", "artista desconocido", "artist necunoscut", "artista sconosciuto",
        "さまざまなアーティスト", "不明なアーティスト", "여러 아티스트",
    )
    private val widths = missingCredits.minOf { it.length }..missingCredits.maxOf { it.length }

    /** Keep every byte of a real credit. Changing the string also changes the persisted vector identity. */
    fun artist(value: String?): String? {
        val key = value?.trim() ?: return null
        if (key.isEmpty()) return null
        if (key.length in widths && key.lowercase() in missingCredits) return null
        return value
    }

    /** Same empty fields as Genres.normalize, without normalising or rewriting any real genre. */
    fun genre(value: String?): String? = when (value?.trim()?.lowercase()) {
        null, "", "<unknown>", "unknown", "other" -> null
        else -> value
    }
}
