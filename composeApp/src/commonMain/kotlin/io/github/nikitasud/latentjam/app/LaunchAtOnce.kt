/*
 * Copyright (c) 2026 LatentJam Project
 * SPDX-License-Identifier: Apache-2.0
 */
package io.github.nikitasud.latentjam.app

import kotlinx.coroutines.CoroutineScope
import kotlinx.coroutines.CoroutineStart
import kotlinx.coroutines.Job
import kotlinx.coroutines.launch

/**
 * Launches [block] and runs it up to its first suspension before returning. For work that lowers a process-wide
 * "running" flag in its `finally`: a screen's scope can be cancelled (a rotation, Back) between an ordinary launch and
 * the first step of what it launched, which then never runs, and the flag stays up until the app is restarted.
 */
internal fun CoroutineScope.launchAtOnce(block: suspend CoroutineScope.() -> Unit): Job =
    launch(start = CoroutineStart.UNDISPATCHED, block = block)
