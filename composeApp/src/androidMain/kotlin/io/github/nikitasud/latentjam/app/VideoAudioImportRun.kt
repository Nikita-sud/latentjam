/*
 * Copyright (c) 2026 LatentJam Project
 * SPDX-License-Identifier: Apache-2.0
 */
package io.github.nikitasud.latentjam.app

import kotlinx.coroutines.CancellationException
import kotlinx.coroutines.CoroutineScope
import kotlinx.coroutines.Job
import kotlinx.coroutines.flow.MutableStateFlow
import kotlinx.coroutines.flow.StateFlow
import kotlinx.coroutines.launch
import kotlin.coroutines.CoroutineContext
import kotlin.coroutines.EmptyCoroutineContext

/**
 * One import of a video's sound at a time, in a [scope] that outlives the screen that started it.
 *
 * A long video read from a slow provider takes a while, and the listener may leave Settings meanwhile: the copy
 * goes on, and its [finished] outcome waits here until a screen shows it and [acknowledge]s it. A cancelled import
 * has no outcome: the listener asked for that and needs no message.
 *
 * The work runs in [context], which is where its thread is chosen: work that moved itself to another dispatcher
 * would lose what it returns if the cancel came as it finished, and a track that was published by then would be in
 * the library with nobody told. What the work returns is its outcome, cancelled meanwhile or not.
 */
internal class VideoAudioImportRun(
    private val scope: CoroutineScope,
    private val context: CoroutineContext = EmptyCoroutineContext,
) {
    private val lock = Any()
    private var job: Job? = null
    private val running = MutableStateFlow(false)
    private val outcome = MutableStateFlow<VideoAudioImportOutcome?>(null)

    val busy: StateFlow<Boolean> get() = running
    val finished: StateFlow<VideoAudioImportOutcome?> get() = outcome

    /** Starts [work] unless an import is already running; false when it is. */
    fun start(work: suspend () -> VideoAudioImportOutcome): Boolean {
        synchronized(lock) {
            if (running.value) return false
            running.value = true
            outcome.value = null
            val launched = scope.launch(context) {
                var result: VideoAudioImportOutcome? = null
                try {
                    result = work()
                } catch (cancelled: CancellationException) {
                    throw cancelled
                } catch (failure: Exception) {
                    println("VideoAudioImport: ended with ${failure::class.simpleName}")
                    result = VideoAudioImportOutcome.FAILED
                } catch (_: OutOfMemoryError) {
                    println("VideoAudioImport: ended with OutOfMemoryError")
                    result = VideoAudioImportOutcome.FAILED
                } finally {
                    outcome.value = result
                    running.value = false
                }
            }
            job = launched
            // A scope that is already over never runs the body, and its finally with it. Only while this is still
            // the latest import: the next one may have started between the finally above and this.
            launched.invokeOnCompletion { synchronized(lock) { if (job === launched) running.value = false } }
        }
        return true
    }

    fun cancel() {
        synchronized(lock) { job }?.cancel()
    }

    /** The outcome was shown; the next screen has nothing to show. */
    fun acknowledge() {
        outcome.value = null
    }
}
