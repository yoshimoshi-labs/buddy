import Foundation
import ScreenCaptureKit
import CoreMedia
import ResamplerCore

private let kInputRate: Double = 48_000
private let kOutputRate: Double = 16_000

final class AudioCapture: NSObject, SCStreamOutput, SCStreamDelegate {
    // Set after NSObject init so we can pass `self` to SCStream's initializer.
    private var stream: SCStream!
    private var resampler: Resampler
    private let stdoutHandle = FileHandle.standardOutput
    private let queue = DispatchQueue(label: "buddy.audio", qos: .userInteractive)

    private override init() {
        self.resampler = Resampler(inputRate: kInputRate, outputRate: kOutputRate)
        super.init()
    }

    static func start(bundleIDs: Set<String>) async throws -> AudioCapture {
        let content = try await SCShareableContent.excludingDesktopWindows(false, onScreenWindowsOnly: false)

        guard let display = content.displays.first else {
            throw CaptureError.noDisplay
        }

        let allApps = content.applications
        let targetApps = allApps.filter { bundleIDs.contains($0.bundleIdentifier) }
        let excludedApps = allApps.filter { !bundleIDs.contains($0.bundleIdentifier) }

        if targetApps.isEmpty {
            fputs("buddy-sck-helper: warning: none of the requested apps are currently running\n", stderr)
        } else {
            let found = targetApps.map(\.bundleIdentifier).sorted().joined(separator: ", ")
            fputs("buddy-sck-helper: capturing audio from: \(found)\n", stderr)
        }

        let filter = SCContentFilter(
            display: display,
            excludingApplications: excludedApps,
            exceptingWindows: []
        )

        let config = SCStreamConfiguration()
        config.capturesAudio = true
        config.excludesCurrentProcessAudio = true
        config.sampleRate = Int(kInputRate)
        config.channelCount = 1
        // Minimal video config — we only care about audio frames.
        config.minimumFrameInterval = CMTime(value: 1, timescale: 1)
        config.width = 2
        config.height = 2

        let instance = AudioCapture()
        instance.stream = SCStream(filter: filter, configuration: config, delegate: instance)
        try instance.stream.addStreamOutput(
            instance,
            type: SCStreamOutputType.audio,
            sampleHandlerQueue: instance.queue
        )
        try await instance.stream.startCapture()
        return instance
    }

    func stop() async throws {
        try await stream.stopCapture()
    }

    // MARK: - SCStreamOutput

    func stream(
        _ stream: SCStream,
        didOutputSampleBuffer sampleBuffer: CMSampleBuffer,
        of type: SCStreamOutputType
    ) {
        guard type == SCStreamOutputType.audio else { return }
        guard let samples = extractMonoF32(sampleBuffer), !samples.isEmpty else { return }
        let resampled = resampler.resample(samples)
        guard !resampled.isEmpty else { return }
        let data = resampled.withUnsafeBytes { Data($0) }
        stdoutHandle.write(data)
    }

    // MARK: - SCStreamDelegate

    func stream(_ stream: SCStream, didStopWithError error: Error) {
        fputs("buddy-sck-helper: stream stopped with error: \(error)\n", stderr)
    }

    // MARK: - Private

    private func extractMonoF32(_ sampleBuffer: CMSampleBuffer) -> [Float]? {
        guard let block = CMSampleBufferGetDataBuffer(sampleBuffer) else { return nil }
        let byteLength = CMBlockBufferGetDataLength(block)
        guard byteLength > 0 else { return nil }
        let sampleCount = byteLength / MemoryLayout<Float>.size
        var samples = [Float](repeating: 0, count: sampleCount)
        let status = CMBlockBufferCopyDataBytes(
            block,
            atOffset: 0,
            dataLength: byteLength,
            destination: &samples
        )
        guard status == kCMBlockBufferNoErr else {
            fputs("buddy-sck-helper: CMBlockBufferCopyDataBytes failed: \(status)\n", stderr)
            return nil
        }
        return samples
    }
}

enum CaptureError: Error, CustomStringConvertible {
    case noDisplay
    var description: String {
        "No display found — ScreenCaptureKit requires at least one active display"
    }
}
