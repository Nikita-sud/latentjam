/*
 * Copyright (c) 2026 LatentJam Project
 * SPDX-License-Identifier: Apache-2.0
 */
package io.github.nikitasud.latentjam.smart.text

import android.content.Context
import android.content.res.AssetManager
import io.github.nikitasud.latentjam.smart.AUDIO_MODEL_VERSION
import io.github.nikitasud.latentjam.smart.EngineError
import io.github.nikitasud.latentjam.smart.InferenceSession
import io.github.nikitasud.latentjam.smart.SmartEngineException
import io.github.nikitasud.latentjam.smart.TEXT_INDEX_VERSION
import java.io.InputStream
import java.security.MessageDigest
import kotlin.math.sqrt
import org.koin.core.module.Module
import org.koin.dsl.module

/**
 * Android [TextEncoder]: lj-infer over the INT8 text encoder, with the tokenizer's vocabulary
 * read from assets.
 *
 * Token states are pooled in model order to keep stored text vectors compatible.
 */
internal class OnnxTextEncoder(
    private val openModel: () -> InputStream,
    private val openVocab: () -> InputStream,
    private val soundAssets: AssetManager? = null,
) : TextEncoder {

    constructor(context: Context) : this(
        openModel = { context.assets.open(MODEL_ASSET) },
        openVocab = { context.assets.open(VOCAB_ASSET) },
        soundAssets = context.assets,
    )

    private var session: InferenceSession? = null
    private var tokenizer: BertWordPieceTokenizer? = null
    private var projection: AudioQueryProjection? = null
    private var projectionAttempted = false

    override val supportsSoundSearch: Boolean
        get() = soundAssets != null && AUDIO_MODEL_VERSION == "fp-window48000-bn-qat-b32-51495f03-v1" &&
            TEXT_INDEX_VERSION == "student-s256x3m-emb4-int8-trusted-v1"

    // Called under the engine lock. A bad optional asset should cost at most one read per session.
    override fun encodeAudioQuery(query: String): FloatArray? {
        if (!supportsSoundSearch || query.isBlank() || session == null) return null
        if (!projectionAttempted) {
            projectionAttempted = true
            projection = runCatching { soundAssets?.loadSoundProjection() }.getOrNull()
        }
        val model = projection ?: return null
        return model.project(query, encode(query) ?: return null)
    }

    override suspend fun load(): Result<Unit> {
        if (session != null && tokenizer != null) return Result.success(Unit)
        return try {
            tokenizer = openVocab().bufferedReader(Charsets.UTF_8).useLines {
                BertWordPieceTokenizer(BertWordPieceTokenizer.parseVocab(it), maxLen = TextEncoder.MAX_TOKENS)
            }
            // Opened on the first uncached encode or query, with a single copy of the model.
            session = InferenceSession(openModel().use { it.readExactly() }, InferenceSession.Graph.Text)
            Result.success(Unit)
        } catch (t: Throwable) {
            close()
            Result.failure(
                SmartEngineException(
                    EngineError.BackendFailure("Failed to load text encoder: ${t.message}", t),
                ),
            )
        }
    }

    override fun encode(metadata: String): FloatArray? {
        if (metadata.isBlank()) return null
        val activeSession = session ?: return null
        val ids = (tokenizer ?: return null).encode(metadata)
        return try {
            meanPoolNormalize(activeSession.tokens(ids), ids.size)
        } catch (_: Exception) {
            null
        }
    }

    /** Mean-pool over tokens, then L2-normalise. The tokenizer emits no padding. */
    private fun meanPoolNormalize(tokens: FloatArray, count: Int): FloatArray {
        val pooled = FloatArray(TextEncoder.TEXT_DIM)
        for (i in 0 until count) {
            val offset = i * TextEncoder.TEXT_DIM
            for (d in pooled.indices) pooled[d] += tokens[offset + d]
        }
        val inverse = 1f / count
        var sumSq = 0.0
        for (d in 0 until TextEncoder.TEXT_DIM) {
            pooled[d] *= inverse
            sumSq += pooled[d].toDouble() * pooled[d]
        }
        val norm = sqrt(sumSq).toFloat()
        if (norm > 1e-12f) {
            for (d in 0 until TextEncoder.TEXT_DIM) pooled[d] /= norm
        }
        return pooled
    }

    override fun close() {
        runCatching { session?.close() }
        session = null
        tokenizer = null
        projection = null
        projectionAttempted = false
    }

    companion object {
        const val MODEL_ASSET = "ml/text_encoder.onnx"
        const val VOCAB_ASSET = "ml/text_vocab.txt"
    }
}

private fun AssetManager.loadSoundProjection(): AudioQueryProjection {
    fun version(name: String) = open(name).bufferedReader(Charsets.UTF_8).use { it.readText().trim() }
    fun checked(name: String, digest: String): ByteArray = open(name).use { it.readExactly() }.also {
        require(MessageDigest.getInstance("SHA-256").digest(it).toHexString() == digest)
    }
    require(version("ml/embedding_version.txt") == AUDIO_MODEL_VERSION)
    require(version("ml/text_encoder_version.txt") == TEXT_INDEX_VERSION)
    return AudioQueryProjection.fromBytes(
        checked("ml/linear384.f16", "c4a8c4fecc630cc3a200d5753203e394bafd49dc260d5a0a28b4e35bf5a9d2ad"),
        checked("ml/words.ljq", "cf13f3c79bd6a3ed4f9aff10dd77580edf477411b2ccf5429992b9e996fa8ef5"),
    )
}

public actual fun smartTextEncoderModule(): Module = module {
    single<TextEncoder> { OnnxTextEncoder(get<Context>()) }
    // The two packs are mapped from the APK, not copied onto the heap (see assetBytes).
    single {
        val context = get<Context>()
        MusicEntityResolver { context.assets.assetBytes(MUSIC_ENTITY_ASSET) }
    }
    single {
        val context = get<Context>()
        ArtistKnowledge(
            get(),
            loadPack = { context.assets.assetBytes(ARTIST_KNOWLEDGE_ASSET) },
            loadAdapter = {
                runCatching { context.assets.open(ARTIST_ADAPTER_ASSET).use { it.readBytes() } }.getOrNull()
            },
        )
    }
}

internal const val MUSIC_ENTITY_ASSET = "ml/music_entities_250k.bin"
internal const val ARTIST_KNOWLEDGE_ASSET = "ml/artist_knowledge.bin"
internal const val ARTIST_ADAPTER_ASSET = "ml/artist_adapter.bin"
