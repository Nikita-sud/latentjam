/*
 * Copyright (c) 2026 LatentJam Project
 * SPDX-License-Identifier: Apache-2.0
 */
import AVFoundation
import ComposeApp
import Foundation

/// Runs every SMART graph in-process. No audio, tags, or embeddings leave the device.
///
/// The cache owns one native session per graph. Keep references to sessions in local variables
/// across a run. Clearing the cache during decoding invalidates the gate check without freeing
/// a handle another thread is still borrowing.
final class IosOnnxInferenceProvider: NSObject, SmartIosInferenceProvider {
    private var models: [ModelKind: InferenceSession] = [:]
    private let lock = NSLock()

    private func session(_ kind: ModelKind) throws -> InferenceSession {
        lock.lock()
        defer { lock.unlock() }
        if let ready = models[kind] { return ready }
        let model = try InferenceSession(kind)
        models[kind] = model
        return model
    }

    private func currentAudio() -> InferenceSession? {
        lock.lock()
        defer { lock.unlock() }
        return models[.audio]
    }

    private func load(_ kind: ModelKind) -> String? {
        do {
            _ = try session(kind)
            return nil
        } catch { return error.localizedDescription }
    }

    func loadAudio() -> String? { load(.audio) }
    func loadText() -> String? { load(.text) }
    func loadSemantic() -> String? { load(.semantic) }

    func embedAudio(
        uri: String,
        durationMs: Int64,
        outputDim: Int32,
        gate: SmartIosInferenceGate?
    ) -> SmartIosAudioEmbeddingResult {
        // With a gate the model is loaded, and each window run, under the engine's lock; decoding never is.
        guard outputDim == 384 else { return audioFailure(.backendFailure, "Invalid embedding width") }
        let loaded: InferenceSession?
        if let gate {
            guard gate.enter() else { return audioFailure(.unavailable, "Analysis stopped") }
            loaded = try? session(.audio)
            gate.exit()
        } else {
            loaded = try? session(.audio)
        }
        guard let audio = loaded else {
            return audioFailure(.backendFailure, "Audio model is unavailable")
        }
        do {
            let url: URL
            do {
                url = try IosAudioWindowDecoder.localURL(uri)
            } catch {
                // A file can become reachable again without its library identity changing (for
                // example after permission/storage restoration), so access failures are retryable.
                return audioFailure(.unavailable, error.localizedDescription)
            }
            let starts = windowStarts(durationMs: durationMs)
            var pooled = [Float](repeating: 0, count: Int(outputDim))
            var used = 0
            var decoded = 0
            var invalidEmbedding = false
            var invalidDecode: String?
            var unavailableDecode: String?
            let single = durationMs <= 10_000
            for start in starts {
                let window: DecodedWindow?
                do {
                    window = try IosAudioWindowDecoder.decodeWindow(url: url, startMs: start)
                } catch {
                    switch IosAudioWindowDecoder.classify(error, url: url) {
                    case .invalidAudio:
                        invalidDecode = invalidDecode ?? error.localizedDescription
                    case .unavailable:
                        unavailableDecode = unavailableDecode ?? error.localizedDescription
                    }
                    continue
                }
                guard let window else { continue }
                decoded += 1
                guard let waveform = coveredWaveform(window, mayBeShort: single) else {
                    invalidDecode = invalidDecode ?? coverageDetail(window, startMs: start)
                    continue
                }
                guard case let .ran(result) = try runWindow(
                    audio, waveform: waveform, gate: gate
                ) else { return audioFailure(.unavailable, "Analysis stopped") }
                guard let embedding = result else {
                    invalidEmbedding = true
                    continue
                }
                for index in pooled.indices { pooled[index] += embedding[index] }
                used += 1
            }
            if used == 0, durationMs > 10_000 {
                let window: DecodedWindow?
                do {
                    window = try IosAudioWindowDecoder.decodeWindow(url: url, startMs: 0)
                } catch {
                    switch IosAudioWindowDecoder.classify(error, url: url) {
                    case .invalidAudio:
                        invalidDecode = invalidDecode ?? error.localizedDescription
                    case .unavailable:
                        unavailableDecode = unavailableDecode ?? error.localizedDescription
                    }
                    window = nil
                }
                // The head retry holds all the audio the file may have: a short head is repeated, never dropped.
                if let window, let waveform = coveredWaveform(window, mayBeShort: true) {
                    decoded += 1
                    guard case let .ran(result) = try runWindow(
                        audio, waveform: waveform, gate: gate
                    ) else { return audioFailure(.unavailable, "Analysis stopped") }
                    if let embedding = result {
                        for index in pooled.indices { pooled[index] += embedding[index] }
                        used = 1
                    } else {
                        invalidEmbedding = true
                    }
                }
            }
            guard used > 0 else {
                // A single temporary crop failure prevents deterministic outcomes from other
                // crops becoming a durable marker.
                if let unavailableDecode {
                    return audioFailure(.unavailable, unavailableDecode)
                }
                let detail = invalidEmbedding
                    ? "Audio model produced no usable embedding"
                    : invalidDecode != nil
                        ? invalidDecode!
                    : decoded == 0
                        ? "Audio contained no decodable PCM window"
                        : "Audio produced no usable window"
                return audioFailure(.invalidAudio, detail)
            }
            normalize(&pooled)
            guard isUsable(pooled) else {
                return audioFailure(.invalidAudio, "Pooled audio embedding was unusable")
            }
            return SmartIosAudioEmbeddingResult(
                status: .success,
                embedding: KotlinFloatArray(pooled),
                technicalDetail: nil
            )
        } catch {
            // Only native inference throws from the remaining do scope. A session/runtime/model
            // failure must stay retryable and must never create a per-track durable marker.
            return audioFailure(.backendFailure, error.localizedDescription)
        }
    }

    private func audioFailure(
        _ status: SmartIosAudioEmbeddingStatus,
        _ detail: String
    ) -> SmartIosAudioEmbeddingResult {
        SmartIosAudioEmbeddingResult(
            status: status,
            embedding: nil,
            technicalDetail: detail
        )
    }

    func classifySemantics(
        embeddings: KotlinFloatArray,
        batchSize: Int32,
        inputDim: Int32,
        outputDim: Int32
    ) -> KotlinFloatArray? {
        guard batchSize > 0, inputDim == 384, outputDim == 27,
              Int(embeddings.size) == Int(batchSize) * 384 else { return nil }
        do {
            return KotlinFloatArray(try session(.semantic).classify(embeddings.swiftArray))
        } catch { return nil }
    }

    func encodeText(inputIds: KotlinLongArray) -> KotlinFloatArray? {
        guard (1...48).contains(inputIds.size) else { return nil }
        do {
            let ids = inputIds.swiftArray
            let tokens = try session(.text).tokenStates(ids)
            var pooled = [Float](repeating: 0, count: 384)
            for token in 0..<ids.count {
                let base = token * 384
                for dimension in pooled.indices { pooled[dimension] += tokens[base + dimension] }
            }
            let inverse = 1 / Float(ids.count)
            for index in pooled.indices { pooled[index] *= inverse }
            normalize(&pooled)
            return KotlinFloatArray(pooled)
        } catch { return nil }
    }

    func batchDots(
        matrixAddress: Int64, dim: Int32, queryAddress: Int64,
        rowsAddress: Int64, count: Int32, outputAddress: Int64
    ) -> Bool {
        guard let matrix = UnsafePointer<Float>(bitPattern: Int(matrixAddress)),
              let query = UnsafePointer<Float>(bitPattern: Int(queryAddress)),
              let rows = UnsafePointer<Int32>(bitPattern: Int(rowsAddress)),
              let output = UnsafeMutablePointer<Float>(bitPattern: Int(outputAddress)) else { return false }
        return LjBatchDots(matrix, dim, query, rows, count, output) != 0
    }

    func close() {
        lock.lock()
        defer { lock.unlock() }
        models.removeAll()
    }

    /// Opt-in end-to-end graph check used by simulator validation. Normal app launches do no work.
    func runSmokeIfRequested() {
        if ProcessInfo.processInfo.environment["LATENTJAM_BATCH_DOTS_BENCHMARK"] == "1" {
            // Run before the UI starts indexing so the opt-in timing has no competing app work.
            print(IosInferenceBridgeKt.runIosBatchDotsDiagnostics())
        }
        guard ProcessInfo.processInfo.environment["LATENTJAM_SMART_SMOKE"] == "1" else { return }
        DispatchQueue.global(qos: .userInitiated).async { [weak self] in
            guard let self else { return }
            defer { fflush(stdout) }
            #if DEBUG
            // The Music library reader against the file reader, on files written for the purpose.
            print("[SMART_SMOKE] \(IosAudioWindowDecoder.compareReaders())")
            #endif
            let started = CFAbsoluteTimeGetCurrent()
            do {
                let audio = try self.session(.audio)
                #if DEBUG
                try self.verifyGainRetries()
                #endif
                guard let audioEmbedding = try self.stableAudioEmbedding(
                    waveform: [Float](repeating: 0, count: 320_000), infer: audio.embed
                ) else { throw InferenceError.message("Unusable audio embedding") }
                // Exercise the same pooling and Kotlin array conversions used by the app.
                let inputIds = KotlinLongArray(size: 2)
                inputIds.set(index: 0, value: 2) // [CLS]
                inputIds.set(index: 1, value: 3) // [SEP]
                var unit = [Float](repeating: 0, count: 384)
                unit[0] = 1
                guard audioEmbedding.count == 384, self.isUsable(audioEmbedding),
                      let text = self.encodeText(inputIds: inputIds), text.size == 384,
                      self.isUsable(text.swiftArray),
                      let semantic = self.classifySemantics(
                        embeddings: KotlinFloatArray(unit + audioEmbedding),
                        batchSize: 2, inputDim: 384, outputDim: 27
                      ), semantic.size == 54,
                      semantic.swiftArray.allSatisfy({ $0.isFinite && $0 >= 0 && $0 <= 1 }) else {
                    throw InferenceError.message("A SMART graph failed finiteness checks")
                }
                let elapsed = Int((CFAbsoluteTimeGetCurrent() - started) * 1_000)
                print("[SMART_SMOKE] ok audio=384 text=384 semantics=27 elapsed_ms=\(elapsed)")
            } catch {
                print("[SMART_SMOKE] failed: \(error.localizedDescription)")
            }
        }
    }

    private func windowStarts(durationMs: Int64) -> [Int64] {
        guard durationMs > 10_000 else { return [0] }
        let span = durationMs - 10_000
        return [0.2, 0.5, 0.8].map { Int64(Double(span) * $0) }
    }

    /// WindowCoverage (core/smart commonMain) on this host's decode, the same rule as Android (AUD-02): a window short
    /// by at most 3,200 samples is used as decoded; otherwise its audio is repeated from its start to fill it
    /// (`samples[i] = samples[i % valid]`), unless a longer track should have filled it and less than half arrived,
    /// when it is dropped (nil).
    private func coveredWaveform(_ window: DecodedWindow, mayBeShort: Bool) -> [Float]? {
        let size = window.waveform.count
        let valid = window.valid
        if valid >= size - 3_200 { return window.waveform }
        guard valid > 0, mayBeShort || Double(valid) >= Double(size) * 0.5 else { return nil }
        var samples = window.waveform
        var at = valid
        while at < size {
            let count = min(valid, size - at)
            for index in 0..<count { samples[at + index] = samples[index] }
            at += count
        }
        return samples
    }

    private func coverageDetail(_ window: DecodedWindow, startMs: Int64) -> String {
        "Window at \(startMs)ms decoded \(window.valid) of \(window.waveform.count) samples"
    }

    private enum WindowRun {
        /// The window's embedding, or nil when no gain made it usable.
        case ran([Float]?)
        /// The gate refused, or the model was closed while this window decoded.
        case stopped
    }

    /// One window's inference, under `gate` when there is one (see `embedAudio`).
    private func runWindow(
        _ model: InferenceSession,
        waveform: [Float],
        gate: SmartIosInferenceGate?
    ) throws -> WindowRun {
        guard let gate else {
            return .ran(try stableAudioEmbedding(waveform: waveform, infer: model.embed))
        }
        guard gate.enter() else { return .stopped }
        defer { gate.exit() }
        // A model closed between two windows is never run.
        guard currentAudio() === model else { return .stopped }
        return .ran(try stableAudioEmbedding(waveform: waveform, infer: model.embed))
    }

    private func stableAudioEmbedding(
        waveform original: [Float],
        infer: ([Float]) throws -> [Float]?
    ) throws -> [Float]? {
        var anyResult = false
        var waveform = original
        var appliedGain: Float = 1
        for targetGain: Float in [1, 0.5, 0.25] {
            let scale = targetGain / appliedGain
            if scale != 1 {
                for index in waveform.indices { waveform[index] *= scale }
            }
            appliedGain = targetGain
            // The native graph also rejects non-finite outputs. A lower gain may recover
            // those. A thrown contract error, such as a bad waveform size, never retries.
            guard let embedding = try infer(waveform) else { continue }
            anyResult = true
            if isUsable(embedding) { return embedding }
        }
        // A failed backend must never permanently mark a track as invalid.
        guard anyResult else { throw InferenceError.audioRejected }
        return nil
    }

    #if DEBUG
    private func verifyGainRetries() throws {
        var gains: [Float] = []
        let recovered = try stableAudioEmbedding(waveform: [1]) { samples in
            gains.append(samples[0])
            return samples[0] == 0.25 ? samples : nil
        }
        guard gains == [1, 0.5, 0.25], recovered == [0.25] else {
            throw InferenceError.message("Audio gain retry failed")
        }
        do {
            _ = try stableAudioEmbedding(waveform: [1]) { _ in nil }
        } catch InferenceError.audioRejected {
            return
        }
        throw InferenceError.message("Failed audio inference did not surface a backend error")
    }
    #endif

    private func isUsable(_ values: [Float]) -> Bool {
        var normSquared: Double = 0
        for value in values {
            guard value.isFinite else { return false }
            normSquared += Double(value * value)
        }
        return normSquared.isFinite && normSquared > 1e-12
    }

    private func normalize(_ values: inout [Float]) {
        let norm = sqrt(values.reduce(0) { $0 + $1 * $1 })
        if norm > 1e-12 { for index in values.indices { values[index] /= norm } }
    }
}

/// Matches the model identifiers and tensor shapes in lj_infer.h.
private enum ModelKind: Int32 {
    case audio = 1, text = 2, semantic = 3

    var assetName: String {
        switch self {
        case .audio: return "mnv4_audio"
        case .text: return "text_encoder"
        case .semantic: return "universal_semantic_head"
        }
    }
}

private final class InferenceSession {
    private let handle: UnsafeMutableRawPointer

    init(_ kind: ModelKind) throws {
        let name = kind.assetName
        guard let url = Bundle.main.url(forResource: name, withExtension: "onnx", subdirectory: "ml")
            ?? Bundle.main.url(forResource: name, withExtension: "onnx") else {
            throw InferenceError.message("Bundled model \(name).onnx is missing")
        }
        let bytes = try Data(contentsOf: url, options: .mappedIfSafe)
        let loaded = bytes.withUnsafeBytes { raw in
            lj_infer_open(raw.bindMemory(to: UInt8.self).baseAddress, raw.count, kind.rawValue)
        }
        guard let loaded else { throw InferenceError.message("Could not load bundled model \(name)") }
        handle = loaded
    }

    deinit { lj_infer_close(handle) }

    func embed(_ waveform: [Float]) throws -> [Float]? {
        guard waveform.count == 320_000 else { throw InferenceError.message("Invalid waveform size") }
        var output = [Float](repeating: 0, count: 384)
        let ok = withExtendedLifetime(self) { lj_infer_audio(handle, waveform, &output) }
        return ok ? output : nil
    }

    func tokenStates(_ ids: [Int64]) throws -> [Float] {
        guard (1...48).contains(ids.count) else { throw InferenceError.message("Invalid text length") }
        var output = [Float](repeating: 0, count: ids.count * 384)
        let ok = withExtendedLifetime(self) { lj_infer_text(handle, ids, ids.count, &output) }
        guard ok else { throw InferenceError.message("Text inference failed") }
        return output
    }

    func classify(_ embeddings: [Float]) throws -> [Float] {
        guard !embeddings.isEmpty, embeddings.count.isMultiple(of: 384) else {
            throw InferenceError.message("Invalid semantic batch")
        }
        let rows = embeddings.count / 384
        var output = [Float](repeating: 0, count: rows * 27)
        try withExtendedLifetime(self) {
            try embeddings.withUnsafeBufferPointer { input in
                try output.withUnsafeMutableBufferPointer { result in
                    // The shared FFI bounds each batch to 4096 rows.
                    for start in stride(from: 0, to: rows, by: 4096) {
                        guard lj_infer_semantic(
                            handle, input.baseAddress?.advanced(by: start * 384), min(4096, rows - start),
                            result.baseAddress?.advanced(by: start * 27)
                        ) else { throw InferenceError.message("Semantic inference failed") }
                    }
                }
            }
        }
        return output
    }
}

private enum InferenceError: LocalizedError {
    case message(String)
    case audioRejected

    var errorDescription: String? {
        switch self {
        case let .message(value): return value
        case .audioRejected: return "Music inference failed"
        }
    }
}

private extension KotlinFloatArray {
    convenience init(_ values: [Float]) {
        self.init(size: Int32(values.count))
        for (index, value) in values.enumerated() { set(index: Int32(index), value: value) }
    }

    var swiftArray: [Float] {
        (0..<Int(size)).map { get(index: Int32($0)) }
    }
}

private extension KotlinLongArray {
    var swiftArray: [Int64] {
        (0..<Int(size)).map { get(index: Int32($0)) }
    }
}
