/*
 * Copyright (c) 2026 LatentJam Project
 * SPDX-License-Identifier: Apache-2.0
 */
package io.github.nikitasud.latentjam.history

/**
 * The records of a private line file's [text], as the iOS stores read it. A trailing newline would otherwise
 * yield a phantom empty final record. A line that ends in a carriage return (a file edited or brought in from
 * Windows) loses it, as Android's `File.readLines` drops it: the app never writes one.
 */
internal fun storedLines(text: String): List<String> =
    text.split("\n").map { it.removeSuffix("\r") }.dropLastWhile { it.isEmpty() }
