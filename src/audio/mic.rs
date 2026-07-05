use anyhow::Result;
use cpal::traits::{DeviceTrait, HostTrait, StreamTrait};
use ringbuf::{traits::*, HeapRb};
use rubato::{
    audioadapter_buffers::direct::InterleavedSlice, Async, FixedAsync, Resampler,
    SincInterpolationParameters, SincInterpolationType, WindowFunction,
};

const TARGET_SAMPLE_RATE: u32 = 16_000;
const RING_CAPACITY: usize = 160_000; // ≥ 10 s at 16 kHz

pub type AudioProducer = ringbuf::HeapProd<f32>;
pub type AudioConsumer = ringbuf::HeapCons<f32>;

pub fn create_ring_buffer() -> (AudioProducer, AudioConsumer) {
    HeapRb::<f32>::new(RING_CAPACITY).split()
}

/// Downmix interleaved multi-channel samples to mono by averaging.
pub fn downmix_to_mono(interleaved: &[f32], channels: usize) -> Vec<f32> {
    if channels == 1 {
        return interleaved.to_vec();
    }
    interleaved
        .chunks_exact(channels)
        .map(|frame| frame.iter().sum::<f32>() / channels as f32)
        .collect()
}

/// Build a rubato sinc resampler from `from_rate` to 16 kHz (fixed input).
pub fn build_resampler(from_rate: u32, chunk_size: usize) -> Result<Async<f32>> {
    let params = SincInterpolationParameters {
        sinc_len: 256,
        f_cutoff: 0.95,
        interpolation: SincInterpolationType::Linear,
        oversampling_factor: 128,
        window: WindowFunction::BlackmanHarris2,
    };
    let ratio = TARGET_SAMPLE_RATE as f64 / from_rate as f64;
    Ok(Async::<f32>::new_sinc(
        ratio,
        2.0,
        &params,
        chunk_size,
        1,
        FixedAsync::Input,
    )?)
}

/// Resample `chunk` (mono, `from_rate`) to 16 kHz, returning output samples.
pub fn resample_chunk(resampler: &mut Async<f32>, chunk: &[f32]) -> Result<Vec<f32>> {
    let adapter = InterleavedSlice::new(chunk, 1, chunk.len())
        .map_err(|e| anyhow::anyhow!("input adapter: {e:?}"))?;
    let output = resampler.process(&adapter, 0, None)?;
    Ok(output.take_data())
}

pub struct MicCapture {
    stream: cpal::Stream,
}

impl MicCapture {
    pub fn pause(&self) {
        if let Err(e) = self.stream.pause() {
            log::warn!("Failed to pause mic stream: {e}");
        }
    }

    pub fn resume(&self) {
        if let Err(e) = self.stream.play() {
            log::warn!("Failed to resume mic stream: {e}");
        }
    }

    pub fn start(mut producer: AudioProducer) -> Result<Self> {
        let host = cpal::default_host();
        let device = host
            .default_input_device()
            .ok_or_else(|| anyhow::anyhow!("No default input device"))?;

        let config = device.default_input_config()?;
        let sample_rate = config.sample_rate().0;
        let channels = config.channels() as usize;

        log::info!(
            "Mic: device={}, sample_rate={}, channels={}",
            device.name().unwrap_or_default(),
            sample_rate,
            channels
        );

        let chunk_size = 1024usize;
        let mut resampler = build_resampler(sample_rate, chunk_size)?;

        let mut mono_buf: Vec<f32> = Vec::new();
        let mut rms_accumulator: Vec<f32> = Vec::new();
        let rms_interval = TARGET_SAMPLE_RATE as usize;

        let err_fn = |err| log::error!("Audio stream error: {err}");

        let stream = device.build_input_stream(
            &config.into(),
            move |data: &[f32], _| {
                let mono = downmix_to_mono(data, channels);
                mono_buf.extend_from_slice(&mono);

                while mono_buf.len() >= chunk_size {
                    let chunk: Vec<f32> = mono_buf.drain(..chunk_size).collect();
                    match resample_chunk(&mut resampler, &chunk) {
                        Ok(samples) => {
                            for s in samples {
                                rms_accumulator.push(s);
                                producer.try_push(s).ok();
                            }
                            if rms_accumulator.len() >= rms_interval {
                                let rms = (rms_accumulator.iter().map(|s| s * s).sum::<f32>()
                                    / rms_accumulator.len() as f32)
                                    .sqrt();
                                log::debug!("Mic RMS: {:.4}", rms);
                                rms_accumulator.clear();
                            }
                        }
                        Err(e) => log::error!("Resample error: {e}"),
                    }
                }
            },
            err_fn,
            None,
        )?;

        stream.play()?;
        Ok(Self { stream })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use approx::assert_relative_eq;
    use std::f32::consts::PI;

    #[test]
    fn downmix_stereo_to_mono() {
        let stereo = vec![1.0f32, 0.0, 1.0, 0.0];
        let mono = downmix_to_mono(&stereo, 2);
        assert_eq!(mono.len(), 2);
        assert_relative_eq!(mono[0], 0.5, epsilon = 1e-6);
        assert_relative_eq!(mono[1], 0.5, epsilon = 1e-6);
    }

    #[test]
    fn downmix_mono_passthrough() {
        let samples = vec![0.1f32, 0.2, 0.3];
        let out = downmix_to_mono(&samples, 1);
        assert_eq!(out, samples);
    }

    #[test]
    fn resample_48k_to_16k_length() {
        let from_rate = 48_000u32;
        let chunk_size = 480usize;
        let mut resampler = build_resampler(from_rate, chunk_size).unwrap();

        let input_samples: Vec<f32> = (0..chunk_size)
            .map(|i| (2.0 * PI * 440.0 * i as f32 / from_rate as f32).sin())
            .collect();

        let out = resample_chunk(&mut resampler, &input_samples).unwrap();
        let out_len = out.len();

        let expected = (chunk_size as f64 * TARGET_SAMPLE_RATE as f64 / from_rate as f64) as usize;
        assert!(
            (out_len as isize - expected as isize).unsigned_abs() <= 5,
            "output len {out_len} not close to expected {expected}"
        );
    }

    #[test]
    fn resample_preserves_tone() {
        // Feed multiple chunks so the sinc resampler warms up past its startup transients.
        // Then verify the steady-state output has plausible amplitude (unit-amplitude sine
        // survives without being zeroed or blown up).
        let from_rate = 48_000u32;
        let chunk_size = 4800usize; // 100 ms at 48 kHz
        let mut resampler = build_resampler(from_rate, chunk_size).unwrap();

        let mut all_output: Vec<f32> = Vec::new();
        for chunk_idx in 0..15 {
            let offset = chunk_idx * chunk_size;
            let input: Vec<f32> = (0..chunk_size)
                .map(|i| (2.0 * PI * 440.0 * (offset + i) as f32 / from_rate as f32).sin())
                .collect();
            let out = resample_chunk(&mut resampler, &input).unwrap();
            all_output.extend_from_slice(&out);
        }

        // Skip the first 200 ms worth of output to clear startup transients
        let skip = 200 * TARGET_SAMPLE_RATE as usize / 1000; // 3200 samples at 16 kHz
        let steady = &all_output[skip.min(all_output.len())..];

        assert!(!steady.is_empty(), "expected steady-state output");

        // Peak amplitude in steady state should be near 1.0 (not zeroed, not clipped).
        let peak = steady.iter().cloned().fold(0.0f32, f32::max);
        assert!(peak > 0.5, "steady-state peak too low: {peak}");
        assert!(peak < 2.0, "steady-state peak too high: {peak}");
    }
}
