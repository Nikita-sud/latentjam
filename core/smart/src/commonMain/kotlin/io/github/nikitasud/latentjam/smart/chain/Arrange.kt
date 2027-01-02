/*
 * Copyright (c) 2026 LatentJam Project
 * SPDX-License-Identifier: Apache-2.0
 */
package io.github.nikitasud.latentjam.smart.chain

import io.github.nikitasud.latentjam.smart.SmartHistoryEvent
import io.github.nikitasud.latentjam.smart.TrackId

internal object Arrange {
    private fun distances(rows: Array<FloatArray>): DoubleArray? {
        val len = DoubleArray(11) { i -> kotlin.math.sqrt(rows[i].sumOf { it.toDouble()*it }) }
        if (len.any { !it.isFinite() || it <= 0.0 }) return null
        val out = DoubleArray(121)
        for (i in 0..10) for (j in 0 until i) {
            var dot = 0.0
            for (k in rows[i].indices) dot += rows[i][k].toDouble()*rows[j][k]
            val value = 1.0-(dot/(len[i]*len[j])).coerceIn(-1.0,1.0)
            out[11*i+j] = value
            out[11*j+i] = value
        }
        return out
    }

    fun apply(snapshot: SmartSnapshot, base: List<Int>, history: List<SmartHistoryEvent>,
              profile: (TrackId) -> FloatArray?): List<Int> =
        apply(snapshot, base, history, null, profile)

    fun apply(snapshot: SmartSnapshot, base: List<Int>, history: List<SmartHistoryEvent>,
              changed: MutableSet<Int>?,
              profile: (TrackId) -> FloatArray?): List<Int> {
        if (base.size <= 10 || history.size < 2) return base
        // SessionOrder only permutes the first ten rows. Check the same eleven stable
        // cache entries first, before scanning up to 10,000 past events on a missing profile.
        val cached = Array(11) { profile(snapshot.tracks[base[it]].id) ?: return base }
        if (cached.any { it.size != 27 }) return base
        val proposal = SessionOrder.apply(snapshot,base,history)
        val rows = Array(11) { snapshot.tracks[proposal[it]] }
        val profiles = if (proposal === base) cached else Array(11) { cached[base.indexOf(proposal[it])] }
        val sound = distances(Array(11) { snapshot.rawAudio.row(proposal[it]) }) ?: return base
        val tags = distances(profiles) ?: return base
        val shared = IntArray(121)
        for (i in 0..10) for (j in 0 until i) {
            if (rows[i].meta.sharesArtistWith(rows[j].meta)) {
                shared[11*i+j] = 1
                shared[11*j+i] = 1
            }
        }
        val indices = IntArray(11) { proposal.indexOf(base[it]) }
        val prefix = ListeningContext.protectedCount(history)
        val route = BlockSearch(indices,prefix,sound,tags,shared).solve()
        val candidate = base.toMutableList().also { out ->
            for (i in prefix until 10) out[i] = proposal[route[i]]
        }
        fun tailRun(plan: List<Int>): Int {
            val who = snapshot.tracks[plan.last()].meta.artistKey
            if (who.isEmpty()) return 0
            var run = 0
            for (i in plan.indices.reversed()) {
                if (!snapshot.tracks[plan[i]].meta.hasArtist(who)) break
                run++
            }
            return run
        }
        val target = tailRun(base)
        fun preserved(plan: List<Int>): Boolean {
            for (k in 0 until ChainConfig.CHAIN_ARTIST_SPACING) {
                if (plan[plan.lastIndex-k] != base[base.lastIndex-k]) return false
            }
            return tailRun(plan) == target
        }
        val accepted = when {
            preserved(candidate) -> candidate
            preserved(proposal) -> proposal
            else -> base
        }
        if (changed != null) {
            BridgeFeedback.record(changed, base, proposal, accepted) {
                BridgeFeedback.control(base, prefix, indices, sound, tags, shared, ::preserved)
            }
        }
        return accepted
    }
}
