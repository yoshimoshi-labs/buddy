/// Linear-interpolation downsampler for mono f32 audio.
/// Designed for 48 kHz → 16 kHz (ratio 3.0), but handles any ratio.
/// Cross-block continuity is maintained via `cursor` state between calls.
public struct Resampler {
    public let ratio: Double   // inputRate / outputRate

    // Position within the next input block where the first output sample reads.
    // Carries fractional state across consecutive `resample(_:)` calls.
    private var cursor: Double = 0.0

    public init(inputRate: Double, outputRate: Double) {
        ratio = inputRate / outputRate
    }

    /// Downsample a block of mono f32 samples; returns the resampled block.
    public mutating func resample(_ input: [Float]) -> [Float] {
        guard !input.isEmpty else { return [] }
        var output: [Float] = []
        output.reserveCapacity(Int(Double(input.count) / ratio) + 1)

        while cursor < Double(input.count) {
            let lo = Int(cursor)
            let frac = Float(cursor - Double(lo))
            let s0 = input[lo]
            let s1 = lo + 1 < input.count ? input[lo + 1] : input[lo]
            output.append(s0 + frac * (s1 - s0))
            cursor += ratio
        }

        cursor -= Double(input.count)
        return output
    }
}
