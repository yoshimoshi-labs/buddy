import AVFoundation
import CoreMedia
import Foundation
import Speech

// Apple on-device speech helper. Two modes, one binary:
//
//   buddy-speech-helper --file <path> --locale <bcp47>   (one-shot, Phase 1)
//   buddy-speech-helper --live        --locale <bcp47> [--volatile] [--fast] [--contextual <terms>]  (streaming, Phase 2)
//
// --live flags: --volatile enables partial (preview) results; --fast biases the
// transcriber toward responsiveness over accuracy (both off by default);
// --contextual takes newline-separated glossary phrases fed to
// AnalysisContext.contextualStrings. Live results also carry a mean
// `.transcriptionConfidence` in a "confidence" field (0–1) when available.
//
// **--file** runs SpeechAnalyzer over one audio file and streams one JSON line
// per final segment, then exits. Contract (mirrored in `AppleFileTranscriber`):
//
//     { "type": "asset",   "state": "downloading", "progress": 0.42 }  // first run
//     { "type": "meta",    "duration_ms": 12345 }                      // once, up front
//     { "type": "segment", "start_ms": 0, "end_ms": 2000, "text": "…" }
//     { "type": "done" }
//     { "type": "error",   "message": "…" }                            // + nonzero exit
//
// **--live** reads raw PCM (32-bit float, little-endian, mono, 16 kHz) from
// stdin and streams recognition results until stdin closes. Volatile (partial)
// results and final results are tagged so the Rust side can map them to
// provisional / confirmed transcript entries (mirrored in `AppleLiveTranscriber`):
//
//     { "type": "asset",    "state": "downloading", "progress": 0.42 } // first run
//     { "type": "volatile", "text": "hel" }                            // partial, replaced
//     { "type": "final",    "start_ms": 0, "end_ms": 2000, "text": "…" }
//     { "type": "done" }                                               // stdin closed
//     { "type": "error",    "message": "…" }                           // + nonzero exit
//
// NOTE: SpeechAnalyzer is macOS 26+ and its API surface shifted across betas.
// The exact symbols used below (`analyzeSequence(from:)`, `start(inputSequence:)`,
// `AnalyzerInput`, `assetInstallationRequest(supporting:)`, the `SpeechTranscriber`
// initializer labels, `result.isFinal`, `result.range`) MUST be verified against
// the Speech SDK on the build machine — treat them as the documented shape, not
// settled facts.

// MARK: - stdout JSON

func emit(_ obj: [String: Any]) {
    guard let data = try? JSONSerialization.data(withJSONObject: obj),
          let line = String(data: data, encoding: .utf8) else { return }
    print(line)
    fflush(stdout)
}

func emitError(_ message: String) {
    emit(["type": "error", "message": message])
}

// MARK: - args

func argValue(_ name: String) -> String? {
    let args = CommandLine.arguments
    guard let i = args.firstIndex(of: name), i + 1 < args.count else { return nil }
    return args[i + 1]
}

func hasFlag(_ name: String) -> Bool {
    CommandLine.arguments.contains(name)
}

let localeId = argValue("--locale") ?? "en"

if hasFlag("--live") {
    if #available(macOS 26.0, *) {
        // Preview (partial hypotheses) is opt-in — mirrors the app's `allow_preview`
        // setting. `--fast` biases toward responsiveness over accuracy.
        let wantVolatile = hasFlag("--volatile")
        let wantFast = hasFlag("--fast")
        // Glossary terms (AnalysisContext.contextualStrings), newline-separated.
        let contextual = (argValue("--contextual") ?? "")
            .split(separator: "\n")
            .map { $0.trimmingCharacters(in: .whitespaces) }
            .filter { !$0.isEmpty }
        let exitCode = runBlocking {
            await runLive(localeId: localeId, volatile: wantVolatile, fast: wantFast, contextual: contextual)
        }
        exit(exitCode)
    } else {
        emitError("buddy-speech-helper requires macOS 26.0 or later")
        exit(1)
    }
} else if let filePath = argValue("--file") {
    if #available(macOS 26.0, *) {
        let exitCode = runBlocking {
            await runTranscription(filePath: filePath, localeId: localeId)
        }
        exit(exitCode)
    } else {
        emitError("buddy-speech-helper requires macOS 26.0 or later")
        exit(1)
    }
} else {
    emitError("missing --file or --live argument")
    exit(1)
}

// MARK: - shared setup

/// Resolve the requested language to the best-available supported locale (may be
/// region-qualified, e.g. "en" → "en-US") rather than guessing a region Rust-side,
/// and ensure the on-device model asset is installed (downloads on first run).
@available(macOS 26.0, *)
func prepareTranscriber(
    localeId: String,
    reportingOptions: Set<SpeechTranscriber.ReportingOption>,
    attributeOptions: Set<SpeechTranscriber.ResultAttributeOption> = [.audioTimeRange]
) async throws -> (SpeechTranscriber, SpeechAnalyzer) {
    let requested = Locale(identifier: localeId)
    let locale = await SpeechTranscriber.supportedLocale(equivalentTo: requested) ?? requested

    let transcriber = SpeechTranscriber(
        locale: locale,
        transcriptionOptions: [],
        reportingOptions: reportingOptions,
        attributeOptions: attributeOptions
    )
    let analyzer = SpeechAnalyzer(modules: [transcriber])

    if let request = try await AssetInventory.assetInstallationRequest(supporting: [transcriber]) {
        emit(["type": "asset", "state": "downloading", "progress": 0.0])
        try await request.downloadAndInstall()
        emit(["type": "asset", "state": "installed", "progress": 1.0])
    }

    return (transcriber, analyzer)
}

// MARK: - file transcription (--file, one-shot)

@available(macOS 26.0, *)
@Sendable
func runTranscription(filePath: String, localeId: String) async -> Int32 {
    do {
        let url = URL(fileURLWithPath: filePath)

        // Final results only (no .volatileResults); timing attribute on so each
        // result carries an audio time range.
        let (transcriber, analyzer) = try await prepareTranscriber(
            localeId: localeId, reportingOptions: [])

        let audioFile = try AVAudioFile(forReading: url)
        let sampleRate = audioFile.processingFormat.sampleRate
        let durationMs = sampleRate > 0
            ? Int((Double(audioFile.length) / sampleRate) * 1000.0)
            : 0
        emit(["type": "meta", "duration_ms": durationMs])

        // Drain results concurrently while the analyzer decodes the file.
        let consumer = Task {
            for try await result in transcriber.results {
                let text = String(result.text.characters)
                let range = result.range
                let startMs = max(0, Int(range.start.seconds * 1000.0))
                let endMs = max(0, Int(range.end.seconds * 1000.0))
                emit([
                    "type": "segment",
                    "start_ms": startMs,
                    "end_ms": endMs,
                    "text": text,
                ])
            }
        }

        _ = try await analyzer.analyzeSequence(from: audioFile)
        try await analyzer.finalizeAndFinishThroughEndOfInput()
        try await consumer.value

        emit(["type": "done"])
        return 0
    } catch {
        emitError("\(error)")
        return 1
    }
}

// MARK: - live transcription (--live, streaming from stdin)

@available(macOS 26.0, *)
@Sendable
func runLive(localeId: String, volatile: Bool, fast: Bool, contextual: [String]) async -> Int32 {
    do {
        // `.volatileResults` streams partial hypotheses (mapped to provisional
        // entries) before each final result replaces them — gated on the app's
        // preview toggle. `.fastResults` trades accuracy for lower latency on the
        // finals. With neither, only committed finals are emitted.
        var reportingOptions: Set<SpeechTranscriber.ReportingOption> = []
        if volatile { reportingOptions.insert(.volatileResults) }
        if fast { reportingOptions.insert(.fastResults) }
        // `.transcriptionConfidence` attaches a per-run confidence the Rust side
        // uses to drop low-confidence finals.
        let (transcriber, analyzer) = try await prepareTranscriber(
            localeId: localeId,
            reportingOptions: reportingOptions,
            attributeOptions: [.audioTimeRange, .transcriptionConfidence])

        // Glossary biasing: recognize supplied names/jargon even when out of the
        // model's vocabulary. Shared context object, set before analysis starts.
        if !contextual.isEmpty {
            let context = AnalysisContext()
            context.contextualStrings = [.general: contextual]
            try await analyzer.setContext(context)
        }

        // Format the analyzer wants for its input buffers; we convert the
        // 16 kHz mono PCM coming from stdin into it.
        let analyzerFormat = await SpeechAnalyzer.bestAvailableAudioFormat(
            compatibleWith: [transcriber])

        let (inputSequence, inputBuilder) = AsyncStream<AnalyzerInput>.makeStream()

        // Consume recognition results as they arrive; volatile → partial,
        // final → committed segment with an audio time range.
        let consumer = Task {
            for try await result in transcriber.results {
                let text = String(result.text.characters)
                if result.isFinal {
                    let range = result.range
                    let startMs = max(0, Int(range.start.seconds * 1000.0))
                    let endMs = max(0, Int(range.end.seconds * 1000.0))
                    var msg: [String: Any] = [
                        "type": "final",
                        "start_ms": startMs,
                        "end_ms": endMs,
                        "text": text,
                    ]
                    if let c = meanConfidence(result.text) { msg["confidence"] = c }
                    emit(msg)
                } else {
                    emit(["type": "volatile", "text": text])
                }
            }
        }

        try await analyzer.start(inputSequence: inputSequence)

        // Pump stdin PCM into the analyzer on a dedicated thread (blocking reads),
        // converting to the analyzer's format. `inputBuilder.yield` is safe from
        // any thread; `finish()` on EOF ends the input sequence.
        let srcFormat = AVAudioFormat(
            commonFormat: .pcmFormatFloat32, sampleRate: 16_000, channels: 1, interleaved: false)!
        let converter = analyzerFormat.flatMap { AVAudioConverter(from: srcFormat, to: $0) }

        let eof = DispatchSemaphore(value: 0)
        let reader = Thread {
            let handle = FileHandle.standardInput
            var leftover = Data()
            while true {
                let data = handle.availableData
                if data.isEmpty { break } // pipe closed → EOF
                leftover.append(data)
                let complete = (leftover.count / 4) * 4
                guard complete > 0 else { continue }
                let chunk = leftover.prefix(complete)
                leftover.removeFirst(complete)
                guard let inBuf = makeFloatBuffer(chunk, format: srcFormat) else { continue }
                let outBuf: AVAudioPCMBuffer
                if let converter, let target = analyzerFormat {
                    guard let converted = convertBuffer(inBuf, using: converter, to: target)
                    else { continue }
                    outBuf = converted
                } else {
                    outBuf = inBuf
                }
                inputBuilder.yield(AnalyzerInput(buffer: outBuf))
            }
            inputBuilder.finish()
            eof.signal()
        }
        reader.stackSize = 1 << 20
        reader.start()

        // Await stdin EOF without blocking the async cooperative pool.
        await withCheckedContinuation { (cont: CheckedContinuation<Void, Never>) in
            DispatchQueue.global().async { eof.wait(); cont.resume() }
        }

        try await analyzer.finalizeAndFinishThroughEndOfInput()
        try await consumer.value

        emit(["type": "done"])
        return 0
    } catch {
        emitError("\(error)")
        return 1
    }
}

// MARK: - confidence

/// Mean of the per-run `.transcriptionConfidence` attributes on a result's text,
/// or nil when the attribute isn't present. Gives the Rust side one 0–1 score to
/// threshold on. Least-confident spans pull the mean down, which is what we want.
@available(macOS 26.0, *)
func meanConfidence(_ attributed: AttributedString) -> Double? {
    var total = 0.0
    var count = 0
    for run in attributed.runs {
        if let confidence = run.transcriptionConfidence {
            total += confidence
            count += 1
        }
    }
    return count > 0 ? total / Double(count) : nil
}

// MARK: - PCM helpers

/// Build a mono float32 PCM buffer from little-endian f32 bytes (`data.count`
/// must be a multiple of 4).
func makeFloatBuffer(_ data: Data, format: AVAudioFormat) -> AVAudioPCMBuffer? {
    let frames = AVAudioFrameCount(data.count / 4)
    guard frames > 0,
          let buffer = AVAudioPCMBuffer(pcmFormat: format, frameCapacity: frames),
          let channel = buffer.floatChannelData
    else { return nil }
    buffer.frameLength = frames
    data.withUnsafeBytes { raw in
        let src = raw.bindMemory(to: Float.self)
        channel[0].update(from: src.baseAddress!, count: Int(frames))
    }
    return buffer
}

/// Convert `input` into `format` through `converter`, preserving converter state
/// across calls (so sample-rate conversion stays continuous).
@available(macOS 26.0, *)
func convertBuffer(
    _ input: AVAudioPCMBuffer, using converter: AVAudioConverter, to format: AVAudioFormat
) -> AVAudioPCMBuffer? {
    let ratio = format.sampleRate / input.format.sampleRate
    let capacity = AVAudioFrameCount(Double(input.frameLength) * ratio) + 1024
    guard let output = AVAudioPCMBuffer(pcmFormat: format, frameCapacity: capacity) else { return nil }

    var supplied = false
    var convError: NSError?
    converter.convert(to: output, error: &convError) { _, status in
        if supplied {
            status.pointee = .noDataNow
            return nil
        }
        supplied = true
        status.pointee = .haveData
        return input
    }
    if convError != nil { return nil }
    return output
}

// MARK: - helpers

/// Runs an async closure and blocks the calling thread until it returns.
func runBlocking<T: Sendable>(_ body: @escaping @Sendable () async -> T) -> T {
    let sem = DispatchSemaphore(value: 0)
    var result: T?
    Task {
        result = await body()
        sem.signal()
    }
    sem.wait()
    return result!
}
