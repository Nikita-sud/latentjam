/*
 * Copyright (c) 2026 LatentJam Project
 * SPDX-License-Identifier: Apache-2.0
 */
package io.github.nikitasud.latentjam.history

/** Small text files in the app's private directory, where the listening history is, and like it in no system backup. */
public interface PrivateLineFiles {
    /** The lines of [name]; none where there is no such file. */
    public suspend fun read(name: String): List<String>

    /** Replaces [name] as a whole: after a failure or a death it holds either the old lines or the new ones. */
    public suspend fun write(name: String, lines: List<String>)
}
