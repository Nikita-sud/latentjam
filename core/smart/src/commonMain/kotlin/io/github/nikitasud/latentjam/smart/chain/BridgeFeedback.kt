/*
 * Copyright (c) 2026 LatentJam Project
 * SPDX-License-Identifier: Apache-2.0
 */
package io.github.nikitasud.latentjam.smart.chain

/** Attribute an actual promotion only if disabling SessionOrder would also have ranked it later. */
internal object BridgeFeedback {
    fun record(
        changed: MutableSet<Int>,
        base: List<Int>,
        proposal: List<Int>,
        accepted: List<Int>,
        withoutSession: () -> List<Int>,
    ) {
        if (proposal == base || accepted == base) return
        var control: List<Int>? = null
        for (slot in 1 until 10) {
            val row = accepted[slot]
            if (row in changed) continue
            val original = base.indexOf(row)
            if (original <= slot) continue
            // Without a session promotion, BlockSearch and the fallback preserve the original five.
            if (slot < 5 && original >= 5) {
                changed.add(row)
                continue
            }
            val reference = control ?: withoutSession().also { control = it }
            if (reference.indexOf(row) > slot) changed.add(row)
        }
    }

    /** The same search, tie breaks, protected prefix and tail check with only SessionOrder removed. */
    fun control(
        base: List<Int>, prefix: Int, original: IntArray,
        sound: DoubleArray, tags: DoubleArray, shared: IntArray,
        preserved: (List<Int>) -> Boolean,
    ): List<Int> {
        // Read the existing symmetric matrices in baseline order. Do not visit semanticCache again.
        fun at(k: Int): Int = original[k / 11] * 11 + original[k % 11]
        val route = BlockSearch(
            IntArray(11) { it }, prefix,
            DoubleArray(121) { sound[at(it)] },
            DoubleArray(121) { tags[at(it)] },
            IntArray(121) { shared[at(it)] },
        ).solve()
        val candidate = base.toMutableList()
        for (i in prefix until 10) candidate[i] = base[route[i]]
        return if (preserved(candidate)) candidate else base
    }
}
