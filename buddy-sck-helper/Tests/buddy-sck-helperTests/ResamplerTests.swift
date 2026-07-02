import XCTest
import ResamplerCore

final class ResamplerTests: XCTestCase {

    /// 48 kHz → 16 kHz sine wave: output length is 1/3 and the tone survives.
    func testDownsampleRatioAndTonePreservation() {
        let inputRate: Double = 48_000
        let outputRate: Double = 16_000
        let durationSeconds: Double = 1.0
        let frequency: Double = 440.0

        let inputCount = Int(inputRate * durationSeconds)
        let input: [Float] = (0 ..< inputCount).map { i in
            Float(sin(2 * Double.pi * frequency * Double(i) / inputRate))
        }

        var resampler = Resampler(inputRate: inputRate, outputRate: outputRate)
        let output = resampler.resample(input)

        // Length ratio must be 3:1 (±1 sample for rounding)
        let expectedCount = Int(outputRate * durationSeconds)
        XCTAssertEqual(output.count, expectedCount, accuracy: 1)

        // Tone survival: count zero crossings in the output.
        // A 440 Hz signal at 16 kHz has ~880 zero crossings per second (2 per cycle).
        let outputCrossings = zeroCrossings(output)
        let expectedCrossings = Int(2 * frequency * durationSeconds)
        XCTAssertEqual(outputCrossings, expectedCrossings, accuracy: 5)

        // Signal must not be clipped or silent — RMS close to 1/√2 ≈ 0.707 for a sine.
        let rms = sqrt(output.map { Double($0) * Double($0) }.reduce(0, +) / Double(output.count))
        XCTAssertEqual(rms, 1.0 / sqrt(2.0), accuracy: 0.05)
    }

    /// Multiple consecutive blocks produce the same result as a single large block.
    func testCrossBlockContinuity() {
        let inputRate: Double = 48_000
        let outputRate: Double = 16_000
        let frequency: Double = 1_000.0
        let totalSamples = 9600  // 200 ms at 48 kHz

        let signal: [Float] = (0 ..< totalSamples).map { i in
            Float(sin(2 * Double.pi * frequency * Double(i) / inputRate))
        }

        // Single-block reference
        var single = Resampler(inputRate: inputRate, outputRate: outputRate)
        let reference = single.resample(signal)

        // Two equal blocks
        var chunked = Resampler(inputRate: inputRate, outputRate: outputRate)
        let half = totalSamples / 2
        let part1 = chunked.resample(Array(signal[0 ..< half]))
        let part2 = chunked.resample(Array(signal[half...]))
        let combined = part1 + part2

        XCTAssertEqual(combined.count, reference.count, accuracy: 1)

        // Values should match to within floating-point tolerance
        let minCount = min(combined.count, reference.count)
        for i in 0 ..< minCount {
            XCTAssertEqual(combined[i], reference[i], accuracy: 1e-4,
                           "Mismatch at sample \(i)")
        }
    }

    // MARK: - Helpers

    private func zeroCrossings(_ samples: [Float]) -> Int {
        var count = 0
        for i in 1 ..< samples.count {
            if (samples[i - 1] >= 0) != (samples[i] >= 0) { count += 1 }
        }
        return count
    }
}
