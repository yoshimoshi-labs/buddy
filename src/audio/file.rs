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

/// Decode any supported audio file to interleaved f32 samples in `[-1.0, 1.0]`.
///
/// Dispatches on the file extension: `.wav` goes through `hound` ([`decode_wav`]),
/// everything else (`.mp3`, `.m4a`, …) through `symphonia` ([`decode_symphonia`]).
/// The rest of the driver is format-agnostic — it only sees the returned samples.
/// Returns `(interleaved_samples, sample_rate, channels)`.
pub fn decode_audio(path: &Path) -> Result<(Vec<f32>, u32, u16)> {
    let ext = path
        .extension()
        .and_then(|e| e.to_str())
        .map(|e| e.to_ascii_lowercase());
    match ext.as_deref() {
        Some("wav") => decode_wav(path),
        _ => decode_symphonia(path),
    }
}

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

/// Decode a compressed audio file (mp3/m4a) to interleaved f32 samples via `symphonia`.
///
/// Returns `(interleaved_samples, sample_rate, channels)` on the same contract as
/// [`decode_wav`]. Corrupt/unsupported files produce an `Err`, isolating the failure to a
/// single file. Individual undecodable packets are skipped rather than aborting the whole
/// decode (a partial file still yields a usable transcript).
pub fn decode_symphonia(path: &Path) -> Result<(Vec<f32>, u32, u16)> {
    use symphonia::core::audio::SampleBuffer;
    use symphonia::core::codecs::DecoderOptions;
    use symphonia::core::errors::Error as SymphoniaError;
    use symphonia::core::formats::FormatOptions;
    use symphonia::core::io::MediaSourceStream;
    use symphonia::core::meta::MetadataOptions;
    use symphonia::core::probe::Hint;

    let file = std::fs::File::open(path)
        .with_context(|| format!("opening audio file {}", path.display()))?;
    let mss = MediaSourceStream::new(Box::new(file), Default::default());

    // The extension hint helps the probe pick the right demuxer.
    let mut hint = Hint::new();
    if let Some(ext) = path.extension().and_then(|e| e.to_str()) {
        hint.with_extension(ext);
    }

    let probed = symphonia::default::get_probe()
        .format(&hint, mss, &FormatOptions::default(), &MetadataOptions::default())
        .with_context(|| format!("probing audio file {}", path.display()))?;
    let mut format = probed.format;

    let track = format
        .default_track()
        .ok_or_else(|| anyhow::anyhow!("no audio track in {}", path.display()))?;
    let track_id = track.id;
    let mut decoder = symphonia::default::get_codecs()
        .make(&track.codec_params, &DecoderOptions::default())
        .with_context(|| format!("no decoder for {}", path.display()))?;

    let mut interleaved: Vec<f32> = Vec::new();
    let mut sample_rate: u32 = track.codec_params.sample_rate.unwrap_or(0);
    let mut channels: u16 = track
        .codec_params
        .channels
        .map(|c| c.count() as u16)
        .unwrap_or(0);

    loop {
        let packet = match format.next_packet() {
            Ok(p) => p,
            // Clean end-of-stream: symphonia reports it as an UnexpectedEof IoError.
            Err(SymphoniaError::IoError(e))
                if e.kind() == std::io::ErrorKind::UnexpectedEof =>
            {
                break;
            }
            Err(e) => return Err(e).with_context(|| format!("reading {}", path.display())),
        };
        if packet.track_id() != track_id {
            continue;
        }
        match decoder.decode(&packet) {
            Ok(decoded) => {
                let spec = *decoded.spec();
                if sample_rate == 0 {
                    sample_rate = spec.rate;
                }
                if channels == 0 {
                    channels = spec.channels.count() as u16;
                }
                let mut buf = SampleBuffer::<f32>::new(decoded.capacity() as u64, spec);
                buf.copy_interleaved_ref(decoded);
                interleaved.extend_from_slice(buf.samples());
            }
            // A single corrupt/undecodable packet: skip it and keep going.
            Err(SymphoniaError::DecodeError(_)) => continue,
            Err(e) => return Err(e).with_context(|| format!("decoding {}", path.display())),
        }
    }

    if sample_rate == 0 || channels == 0 {
        anyhow::bail!("{}: no decodable audio", path.display());
    }
    Ok((interleaved, sample_rate, channels))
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
    let (interleaved, sample_rate, channels) = decode_audio(path)?;
    log::debug!(
        "drive_file: decoded {} — {} samples, {sample_rate} Hz, {channels} ch",
        path.display(),
        interleaved.len()
    );
    // Already mono (common for voice uploads): take the buffer as-is instead of
    // allocating and copying a second full-length Vec.
    let mono = if channels == 1 {
        interleaved
    } else {
        downmix_to_mono(&interleaved, channels as usize)
    };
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

    // Feeds full frames out of `pending`, passing slices (no per-frame allocation)
    // and dropping the consumed prefix in a single shift. Returns false if
    // cancellation was observed.
    macro_rules! drain_frames {
        () => {{
            let mut ok = true;
            let mut cursor = 0;
            while cursor + FRAME_SIZE <= pending.len() {
                if cancel.load(Ordering::Relaxed) {
                    ok = false;
                    break;
                }
                segmenter.process_frame(&pending[cursor..cursor + FRAME_SIZE]);
                cursor += FRAME_SIZE;
            }
            pending.drain(..cursor);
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
    fn decode_audio_routes_wav_to_hound() {
        let dir = tempdir().unwrap();
        let path = dir.path().join("mono.wav");
        let samples: Vec<i16> = vec![0, i16::MAX, i16::MIN, 0];
        write_wav_i16(&path, &samples, 16_000, 1);

        // The dispatcher must produce byte-identical output to the direct hound path.
        let via_dispatch = decode_audio(&path).unwrap();
        let via_hound = decode_wav(&path).unwrap();
        assert_eq!(via_dispatch, via_hound);
    }

    #[test]
    fn decode_audio_non_wav_garbage_errors() {
        // A file with a compressed-audio extension but junk content must error via
        // the symphonia path, not panic — feeds per-file failure isolation.
        let dir = tempdir().unwrap();
        let path = dir.path().join("garbage.mp3");
        std::fs::write(&path, b"not actually an mp3 stream at all").unwrap();
        assert!(decode_audio(&path).is_err());
    }

    /// Round-trip a generated tone through m4a (AAC) using macOS `afconvert`, then
    /// decode it with symphonia. Skipped if the conversion tool is unavailable or
    /// fails, so the test never blocks non-macOS / minimal environments.
    #[test]
    fn decode_symphonia_roundtrips_m4a() {
        let dir = tempdir().unwrap();
        let wav = dir.path().join("tone.wav");
        // 1 s of 440 Hz tone at 16 kHz mono.
        let buf = silence_tone_silence(0.0, 1.0, 0.0);
        let i16buf: Vec<i16> = buf.iter().map(|s| (s * i16::MAX as f32) as i16).collect();
        write_wav_i16(&wav, &i16buf, 16_000, 1);

        let m4a = dir.path().join("tone.m4a");
        let status = std::process::Command::new("afconvert")
            .args(["-f", "m4af", "-d", "aac"])
            .arg(&wav)
            .arg(&m4a)
            .status();
        match status {
            Ok(s) if s.success() && m4a.exists() => {}
            _ => return, // tool missing or failed — skip.
        }

        let (samples, rate, channels) = decode_symphonia(&m4a).unwrap();
        assert_eq!(rate, 16_000, "sample rate preserved through m4a");
        assert_eq!(channels, 1, "mono preserved");
        // AAC adds encoder delay/padding, so lengths differ; just require the
        // decode produced a comparable amount of audio (within ~25%).
        let ratio = samples.len() as f32 / i16buf.len() as f32;
        assert!(
            (0.75..1.25).contains(&ratio),
            "decoded length {} vs source {} (ratio {ratio})",
            samples.len(),
            i16buf.len()
        );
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
