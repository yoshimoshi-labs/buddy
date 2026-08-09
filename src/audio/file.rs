//! File-based transcription driver: decode a WAV file and run it through the same
//! VAD-based utterance segmenter the live pipeline uses, synchronously.
//!
//! This is the audio front-end for offline (file upload) transcription. Unlike the live
//! mic/system paths it has no cpal/threading constraints — the caller drives it on its own
//! thread, feeding each emitted [`UtteranceChunk`] to a transcription engine.

use std::path::Path;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::Sender;
use std::sync::Arc;

use anyhow::{Context, Result};

use super::mic::{build_resampler, downmix_to_mono, resample_chunk};
use super::segmenter::UtteranceSegmenter;
use super::{AudioSource, UtteranceChunk};

const TARGET_SAMPLE_RATE: u32 = 16_000;
const FRAME_SIZE: usize = 512;
/// Source-rate samples resampled per step. Bounds progress-report granularity and how
/// often cancellation is checked.
const RESAMPLE_CHUNK: usize = 4096;

/// Cooperative cancellation flag shared with the driver. Set to `true` to stop between
/// frames; the driver then returns early and the caller discards the partial result.
pub type CancelToken = Arc<AtomicBool>;

/// Decode a WAV file to interleaved f32 samples in `[-1.0, 1.0]`.
///
/// Returns `(interleaved_samples, sample_rate, channels)`. Supports int16/int24/int32 and
/// float32 sample formats. Non-WAV or corrupt files produce an `Err` so a batch can isolate
/// the failure to a single file rather than aborting.
pub fn decode_wav(path: &Path) -> Result<(Vec<f32>, u32, u16)> {
    let mut reader = hound::WavReader::open(path)
        .with_context(|| format!("opening WAV file {}", path.display()))?;
    let spec = reader.spec();

    let samples: Vec<f32> = match (spec.sample_format, spec.bits_per_sample) {
        (hound::SampleFormat::Float, 32) => reader
            .samples::<f32>()
            .collect::<std::result::Result<Vec<_>, _>>()
            .with_context(|| format!("reading float samples from {}", path.display()))?,
        (hound::SampleFormat::Int, 16) => reader
            .samples::<i16>()
            .map(|s| s.map(|v| v as f32 / i16::MAX as f32))
            .collect::<std::result::Result<Vec<_>, _>>()
            .with_context(|| format!("reading 16-bit samples from {}", path.display()))?,
        (hound::SampleFormat::Int, 24) => reader
            .samples::<i32>()
            // hound sign-extends 24-bit samples into i32; normalise by 2^23 - 1.
            .map(|s| s.map(|v| v as f32 / 8_388_607.0))
            .collect::<std::result::Result<Vec<_>, _>>()
            .with_context(|| format!("reading 24-bit samples from {}", path.display()))?,
        (hound::SampleFormat::Int, 32) => reader
            .samples::<i32>()
            .map(|s| s.map(|v| v as f32 / i32::MAX as f32))
            .collect::<std::result::Result<Vec<_>, _>>()
            .with_context(|| format!("reading 32-bit samples from {}", path.display()))?,
        (fmt, bits) => {
            anyhow::bail!("unsupported WAV sample format: {fmt:?} {bits}-bit");
        }
    };

    Ok((samples, spec.sample_rate, spec.channels))
}

/// Decode `path` and drive it through a fresh [`UtteranceSegmenter`], emitting utterance
/// chunks on `chunk_tx`.
///
/// - `vad_score` is the per-frame voice-activity score (same contract as the live pipeline);
///   the real caller wraps a Silero VAD, tests pass a closure.
/// - `cancel` is checked between frames; when set the driver returns early *without*
///   flushing, so the in-flight utterance is dropped along with the rest.
/// - `progress` receives `samples_fed / total_samples` in `[0.0, 1.0]`, monotonically
///   non-decreasing, reaching `1.0` only on full completion.
#[allow(clippy::too_many_arguments)]
pub fn drive_file<F, P>(
    path: &Path,
    source: AudioSource,
    vad_score: F,
    chunk_tx: Sender<UtteranceChunk>,
    cancel: &CancelToken,
    mut progress: P,
    speech_threshold: f32,
    silence_endpoint_ms: u32,
) -> Result<()>
where
    F: FnMut(&[f32]) -> f32,
    P: FnMut(f32),
{
    let (interleaved, sample_rate, channels) = decode_wav(path)?;
    let mono = downmix_to_mono(&interleaved, channels as usize);
    let total_source = mono.len().max(1); // avoid div-by-zero on empty input

    let mut segmenter = UtteranceSegmenter::new(
        vad_score,
        chunk_tx,
        source,
        speech_threshold,
        silence_endpoint_ms,
    );

    // 16 kHz samples awaiting frame-sized (512) feeding into the segmenter.
    let mut pending: Vec<f32> = Vec::new();
    let mut fed_source: usize = 0;
    progress(0.0);

    // Drains full frames out of `pending`. Returns false if cancellation was observed.
    macro_rules! drain_frames {
        () => {{
            let mut ok = true;
            while pending.len() >= FRAME_SIZE {
                if cancel.load(Ordering::Relaxed) {
                    ok = false;
                    break;
                }
                let frame: Vec<f32> = pending.drain(..FRAME_SIZE).collect();
                segmenter.process_frame(&frame);
            }
            ok
        }};
    }

    if sample_rate == TARGET_SAMPLE_RATE {
        for chunk in mono.chunks(RESAMPLE_CHUNK) {
            if cancel.load(Ordering::Relaxed) {
                return Ok(());
            }
            pending.extend_from_slice(chunk);
            if !drain_frames!() {
                return Ok(());
            }
            fed_source += chunk.len();
            progress(fed_source as f32 / total_source as f32);
        }
    } else {
        let mut resampler = build_resampler(sample_rate, RESAMPLE_CHUNK)?;
        let full = mono.chunks_exact(RESAMPLE_CHUNK);
        let remainder = full.remainder().to_vec();
        for chunk in full {
            if cancel.load(Ordering::Relaxed) {
                return Ok(());
            }
            let out = resample_chunk(&mut resampler, chunk)?;
            pending.extend_from_slice(&out);
            if !drain_frames!() {
                return Ok(());
            }
            fed_source += chunk.len();
            progress(fed_source as f32 / total_source as f32);
        }
        // Zero-pad the trailing partial chunk so the file's tail is resampled too.
        if !remainder.is_empty() {
            if cancel.load(Ordering::Relaxed) {
                return Ok(());
            }
            let mut last = remainder;
            last.resize(RESAMPLE_CHUNK, 0.0);
            let out = resample_chunk(&mut resampler, &last)?;
            pending.extend_from_slice(&out);
            if !drain_frames!() {
                return Ok(());
            }
            // Final progress is reported unconditionally as 1.0 below.
        }
    }

    // Any sub-frame tail (< 512 samples, ~32 ms) is dropped, matching the live path which
    // only feeds complete frames; `flush` still emits the open utterance's accumulated audio.
    segmenter.flush();
    progress(1.0);
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::audio::ChunkPass;
    use std::collections::HashSet;
    use std::f32::consts::PI;
    use std::sync::mpsc;
    use tempfile::tempdir;

    fn write_wav_i16(path: &Path, samples: &[i16], sample_rate: u32, channels: u16) {
        let spec = hound::WavSpec {
            channels,
            sample_rate,
            bits_per_sample: 16,
            sample_format: hound::SampleFormat::Int,
        };
        let mut w = hound::WavWriter::create(path, spec).unwrap();
        for &s in samples {
            w.write_sample(s).unwrap();
        }
        w.finalize().unwrap();
    }

    fn write_wav_f32(path: &Path, samples: &[f32], sample_rate: u32, channels: u16) {
        let spec = hound::WavSpec {
            channels,
            sample_rate,
            bits_per_sample: 32,
            sample_format: hound::SampleFormat::Float,
        };
        let mut w = hound::WavWriter::create(path, spec).unwrap();
        for &s in samples {
            w.write_sample(s).unwrap();
        }
        w.finalize().unwrap();
    }

    #[test]
    fn decode_mono_16bit() {
        let dir = tempdir().unwrap();
        let path = dir.path().join("mono.wav");
        let samples: Vec<i16> = vec![0, i16::MAX, i16::MIN, 0];
        write_wav_i16(&path, &samples, 16_000, 1);

        let (out, rate, channels) = decode_wav(&path).unwrap();
        assert_eq!(rate, 16_000);
        assert_eq!(channels, 1);
        assert_eq!(out.len(), 4);
        assert!((out[1] - 1.0).abs() < 1e-3, "max should map near 1.0");
        assert!((out[2] + 1.0).abs() < 1e-3, "min should map near -1.0");
    }

    #[test]
    fn decode_stereo_16bit_interleaved() {
        let dir = tempdir().unwrap();
        let path = dir.path().join("stereo.wav");
        // 3 stereo frames = 6 interleaved samples.
        let samples: Vec<i16> = vec![0, 0, i16::MAX, i16::MAX, i16::MIN, i16::MIN];
        write_wav_i16(&path, &samples, 44_100, 2);

        let (out, rate, channels) = decode_wav(&path).unwrap();
        assert_eq!(rate, 44_100);
        assert_eq!(channels, 2);
        assert_eq!(out.len(), 6, "interleaved length preserved");

        // Downmix collapses to 3 mono frames.
        let mono = downmix_to_mono(&out, channels as usize);
        assert_eq!(mono.len(), 3);
    }

    #[test]
    fn decode_float32() {
        let dir = tempdir().unwrap();
        let path = dir.path().join("float.wav");
        let samples: Vec<f32> = vec![0.0, 0.5, -0.5, 1.0];
        write_wav_f32(&path, &samples, 16_000, 1);

        let (out, _rate, _channels) = decode_wav(&path).unwrap();
        assert_eq!(out.len(), 4);
        assert!((out[1] - 0.5).abs() < 1e-6);
        assert!((out[2] + 0.5).abs() < 1e-6);
    }

    #[test]
    fn decode_bad_magic_errors() {
        let dir = tempdir().unwrap();
        let path = dir.path().join("garbage.wav");
        std::fs::write(&path, b"this is definitely not a wav file").unwrap();
        assert!(decode_wav(&path).is_err(), "corrupt file must error");
    }

    #[test]
    fn decode_missing_file_errors() {
        assert!(decode_wav(Path::new("/nonexistent/nope.wav")).is_err());
    }

    /// Simple amplitude-gate VAD stand-in: mean absolute amplitude over the frame.
    fn amplitude_vad(frame: &[f32]) -> f32 {
        let mean = frame.iter().map(|s| s.abs()).sum::<f32>() / frame.len() as f32;
        if mean > 0.1 {
            0.9
        } else {
            0.0
        }
    }

    /// Build a silence–tone–silence mono buffer at 16 kHz.
    fn silence_tone_silence(lead_s: f32, tone_s: f32, tail_s: f32) -> Vec<f32> {
        let rate = TARGET_SAMPLE_RATE as usize;
        let lead = (lead_s * rate as f32) as usize;
        let tone = (tone_s * rate as f32) as usize;
        let tail = (tail_s * rate as f32) as usize;
        let mut buf = vec![0.0f32; lead];
        for i in 0..tone {
            buf.push(0.6 * (2.0 * PI * 440.0 * i as f32 / rate as f32).sin());
        }
        buf.extend(std::iter::repeat(0.0).take(tail));
        buf
    }

    #[test]
    fn driver_silence_tone_silence_emits_one_utterance() {
        let dir = tempdir().unwrap();
        let path = dir.path().join("sts.wav");
        // 0.5 s lead, 1.5 s tone, 1.0 s trailing silence (well past the 500 ms endpoint).
        let buf = silence_tone_silence(0.5, 1.5, 1.0);
        let i16buf: Vec<i16> = buf.iter().map(|s| (s * i16::MAX as f32) as i16).collect();
        write_wav_i16(&path, &i16buf, 16_000, 1);

        let (tx, rx) = mpsc::channel();
        let cancel: CancelToken = Arc::new(AtomicBool::new(false));

        let mut progress_vals: Vec<f32> = Vec::new();
        drive_file(
            &path,
            AudioSource::Mic,
            amplitude_vad,
            tx,
            &cancel,
            |p| progress_vals.push(p),
            0.5,
            500,
        )
        .unwrap();

        let chunks: Vec<UtteranceChunk> = rx.try_iter().collect();
        let confirmed_ids: HashSet<_> = chunks
            .iter()
            .filter(|c| c.pass == ChunkPass::Confirmed)
            .map(|c| c.utterance_id)
            .collect();
        assert_eq!(confirmed_ids.len(), 1, "exactly one confirmed utterance");

        // start_sample should mark ~0.5 s (8000 samples), within a couple of frames.
        let confirmed = chunks
            .iter()
            .find(|c| c.pass == ChunkPass::Confirmed)
            .unwrap();
        let start = confirmed.start_sample.expect("file chunks carry start_sample");
        assert!(
            (start as i64 - 8_000).abs() < 1_024,
            "start_sample {start} not near 8000"
        );

        // Progress is monotonic non-decreasing and completes at 1.0.
        assert!(progress_vals.first().copied().unwrap() <= 0.01);
        for w in progress_vals.windows(2) {
            assert!(w[1] >= w[0], "progress must not decrease: {:?}", w);
        }
        assert_eq!(progress_vals.last().copied().unwrap(), 1.0);
    }

    #[test]
    fn driver_cancellation_stops_early() {
        let dir = tempdir().unwrap();
        let path = dir.path().join("long.wav");
        // ~4 s of tone so there are many progress steps to cancel within.
        let buf = silence_tone_silence(0.2, 4.0, 0.2);
        let i16buf: Vec<i16> = buf.iter().map(|s| (s * i16::MAX as f32) as i16).collect();
        write_wav_i16(&path, &i16buf, 16_000, 1);

        let (tx, _rx) = mpsc::channel();
        let cancel: CancelToken = Arc::new(AtomicBool::new(false));
        let cancel_for_cb = Arc::clone(&cancel);

        let mut last_progress = 0.0f32;
        drive_file(
            &path,
            AudioSource::Mic,
            amplitude_vad,
            tx,
            &cancel,
            |p| {
                last_progress = p;
                // Flip cancel partway through.
                if p > 0.3 {
                    cancel_for_cb.store(true, Ordering::Relaxed);
                }
            },
            0.5,
            500,
        )
        .unwrap();

        assert!(
            last_progress < 1.0,
            "cancelled run must not report completion, got {last_progress}"
        );
    }
}
