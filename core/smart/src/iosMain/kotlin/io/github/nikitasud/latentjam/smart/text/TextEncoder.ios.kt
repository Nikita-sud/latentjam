/*
 * Copyright (c) 2026 LatentJam Project
 * SPDX-License-Identifier: Apache-2.0
 */
package io.github.nikitasud.latentjam.smart.text

import io.github.nikitasud.latentjam.smart.EngineError
import io.github.nikitasud.latentjam.smart.IosInferenceLease
import io.github.nikitasud.latentjam.smart.IosInferenceRegistry
import io.github.nikitasud.latentjam.smart.SmartEngineException
import kotlinx.cinterop.ByteVar
import kotlinx.cinterop.ExperimentalForeignApi
import kotlinx.cinterop.reinterpret
import kotlinx.cinterop.readBytes
import org.koin.core.module.Module
import org.koin.dsl.module
import platform.Foundation.NSBundle
import platform.Foundation.NSFileManager

/** iOS text encoder: common WordPiece tokenizer, native ONNX Runtime transformer. */
@OptIn(ExperimentalForeignApi::class)
internal class IosTextEncoder : TextEncoder {

    private var tokenizer: BertWordPieceTokenizer? = null
    private var lease: IosInferenceLease? = null

    override suspend fun load(): Result<Unit> {
        val loadedTokenizer = try {
            val path = NSBundle.mainBundle.pathForResource(
                name = "text_vocab", ofType = "txt", inDirectory = "ml",
            ) ?: NSBundle.mainBundle.pathForResource(
                name = "text_vocab", ofType = "txt",
            ) ?: return failure("Bundled text vocabulary is missing")
            val data = NSFileManager.defaultManager.contentsAtPath(path)
                ?: return failure("Bundled text vocabulary is unreadable")
            val pointer = data.bytes?.reinterpret<ByteVar>()
                ?: return failure("Bundled text vocabulary is empty")
            val text = pointer.readBytes(data.length.toInt()).decodeToString()
            BertWordPieceTokenizer(
                BertWordPieceTokenizer.parseVocab(text.lineSequence()),
                maxLen = TextEncoder.MAX_TOKENS,
            )
        } catch (t: Throwable) {
            tokenizer = null
            return failure("Failed to load the text encoder: ${t.message}")
        }

        tokenizer = null
        val existingLease = lease?.takeIf { it.currentProvider() != null }
        if (existingLease == null) {
            lease?.release()
            lease = null
        }
        val activeLease = existingLease ?: IosInferenceRegistry.acquire()
            ?: return Result.failure(SmartEngineException(EngineError.ModelUnavailable))
        val provider = activeLease.currentProvider() ?: run {
            if (existingLease == null) activeLease.release()
            return Result.failure(SmartEngineException(EngineError.ModelUnavailable))
        }
        return try {
            val error = provider.loadText()
            if (error == null) {
                tokenizer = loadedTokenizer
                lease = activeLease
                Result.success(Unit)
            } else {
                tokenizer = null
                if (existingLease == null) activeLease.release()
                failure(error)
            }
        } catch (t: Throwable) {
            tokenizer = null
            if (existingLease == null) activeLease.release()
            failure("Failed to load the text encoder: ${t.message}")
        }
    }

    override fun encode(metadata: String): FloatArray? {
        if (metadata.isBlank()) return null
        val provider = lease?.currentProvider() ?: return null
        val ids = (tokenizer ?: return null).encode(metadata)
        return provider.encodeText(LongArray(ids.size) { ids[it].toLong() })
            ?.takeIf { it.size == TextEncoder.TEXT_DIM && it.all(Float::isFinite) }
    }

    override fun encodeDocument(text: String, maxChunks: Int): FloatArray? {
        val provider = lease?.currentProvider() ?: return null
        val tok = tokenizer ?: return null
        return encodeDocumentChunks(text, tok, maxChunks) { chunk ->
            provider.encodeText(LongArray(chunk.size) { chunk[it].toLong() })
        }
    }

    override fun close(): Unit {
        tokenizer = null
        lease?.release()
        lease = null
    }

    private fun <T> failure(message: String): Result<T> =
        Result.failure(SmartEngineException(EngineError.BackendFailure(message)))
}

@OptIn(ExperimentalForeignApi::class)
public actual fun smartTextEncoderModule(): Module = module {
    single<TextEncoder> { IosTextEncoder() }
    single {
        MusicEntityResolver {
            val path = NSBundle.mainBundle.pathForResource(
                name = "music_entities_250k", ofType = "bin", inDirectory = "ml",
            ) ?: NSBundle.mainBundle.pathForResource(
                name = "music_entities_250k", ofType = "bin",
            )
            val data = path?.let { NSFileManager.defaultManager.contentsAtPath(it) }
            val pointer = data?.bytes?.reinterpret<ByteVar>()
            if (pointer == null) null else AssetBytes.of(pointer.readBytes(data.length.toInt()))
        }
    }
    single {
        fun resource(name: String): ByteArray? {
            val path = NSBundle.mainBundle.pathForResource(name = name, ofType = "bin", inDirectory = "ml")
                ?: NSBundle.mainBundle.pathForResource(name = name, ofType = "bin")
            val data = path?.let { NSFileManager.defaultManager.contentsAtPath(it) }
            val pointer = data?.bytes?.reinterpret<ByteVar>()
            return if (pointer == null) null else pointer.readBytes(data.length.toInt())
        }
        ArtistKnowledge(
            get(),
            loadPack = { resource("artist_knowledge")?.let(AssetBytes::of) },
        )
    }
    single {
        fun resource(file: String): ByteArray? {
            val name = file.substringBeforeLast('.')
            val type = file.substringAfterLast('.')
            val path = NSBundle.mainBundle.pathForResource(name = name, ofType = type, inDirectory = "ml")
                ?: NSBundle.mainBundle.pathForResource(name = name, ofType = type)
            val data = path?.let { NSFileManager.defaultManager.contentsAtPath(it) }
            val pointer = data?.bytes?.reinterpret<ByteVar>()
            return if (pointer == null) null else pointer.readBytes(data.length.toInt())
        }
        val koin = getKoin()
        io.github.nikitasud.latentjam.smart.ranker.SmartRankerAssets(
            knowledge = get(),
            read = { name -> resource(name)?.let(AssetBytes::of) },
            audio = io.github.nikitasud.latentjam.smart.ranker.EngineAudioSource { koin.getOrNull() },
            imputationStore = koin.getOrNull(io.github.nikitasud.latentjam.smart.di.smartImputationQualifier),
        )
    }
}
