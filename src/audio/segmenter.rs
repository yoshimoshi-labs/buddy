use std::sync::mpsc::Sender;
use uuid::Uuid;

use super::{AudioSource, ChunkPass, UtteranceChunk};

const FRAME_SIZE: usize = 512;
const SAMPLE_RATE: u32 = 16_000;
const PREVIEW_INTERVAL_SAMPLES: usize = SAMPLE_RATE as usize; // 1 s
const MAX_UTTERANCE_SAMPLES: usize = SAMPLE_RATE as usize * 8; // 8 s cap

// Defaults used by tests and when no config is supplied.
pub const DEFAULT_SPEECH_THRESHOLD: f32 = 0.5;
pub const DEFAULT_SILENCE_ENDPOINT_MS: u32 = 500;

/// Build the Silero VAD used by every segmenter site, wrapped as the per-frame
/// score closure [`UtteranceSegmenter`] expects. Pins the one supported
/// configuration (16 kHz, 512-sample frames) in a single place so the live and
/// file paths can't drift.
pub fn build_silero_vad(
) -> Result<impl FnMut(&[f32]) -> f32, voice_activity_detector::Error> {
    let mut vad = voice_activity_detector::VoiceActivityDetector::builder()
        .sample_rate(SAMPLE_RATE as i64)
        .chunk_size(FRAME_SIZE)
        .build()?;
    Ok(move |frame: &[f32]| vad.predict(frame.iter().copied()))
}

enum SegmenterState {
    Idle,
    InUtterance {
        utterance_id: Uuid,
        audio_buf: Vec<f32>,
        silence_samples: usize,
        last_preview_sample: usize,
        start_sample: u64,
    },
}

pub struct UtteranceSegmenter<F> {
    vad_score: F,
    chunk_tx: Sender<UtteranceChunk>,
    source: AudioSource,
    state: SegmenterState,
    speech_threshold: f32,
    silence_endpoint_samples: usize,
    /// Running count of samples processed across all frames. Used to stamp each utterance
    /// with the sample offset where its speech began.
    samples_seen: u64,
}

impl<F: FnMut(&[f32]) -> f32> UtteranceSegmenter<F> {
    pub fn new(
        vad_score: F,
        chunk_tx: Sender<UtteranceChunk>,
        source: AudioSource,
        speech_threshold: f32,
        silence_endpoint_ms: u32,
    ) -> Self {
        let silence_endpoint_samples = (SAMPLE_RATE as usize * silence_endpoint_ms as usize) / 1000;
        Self {
            vad_score,
            chunk_tx,
            source,
            state: SegmenterState::Idle,
            speech_threshold,
            silence_endpoint_samples,
            samples_seen: 0,
        }
    }

    /// Process one 512-sample frame.
    pub fn process_frame(&mut self, frame: &[f32]) {
        debug_assert_eq!(frame.len(), FRAME_SIZE);
        let score = (&mut self.vad_score)(frame);
        let is_speech = score >= self.speech_threshold;

        // Sample offset at the start of this frame, before it is accounted for.
        let frame_start_sample = self.samples_seen;
        self.samples_seen += FRAME_SIZE as u64;

        match &mut self.state {
            SegmenterState::Idle => {
                if is_speech {
                    let utterance_id = Uuid::new_v4();
                    let audio_buf = frame.to_vec();
                    self.state = SegmenterState::InUtterance {
                        utterance_id,
                        audio_buf,
                        silence_samples: 0,
                        last_preview_sample: 0,
                        start_sample: frame_start_sample,
                    };
                }
                // Silent frame in Idle: drop
            }
            SegmenterState::InUtterance {
                utterance_id,
                audio_buf,
                silence_samples,
                last_preview_sample,
                start_sample,
            } => {
                audio_buf.extend_from_slice(frame);

                if is_speech {
                    *silence_samples = 0;
                } else {
                    *silence_samples += FRAME_SIZE;
                }

                let total = audio_buf.len();

                // Emit preview tick every 1 s of accumulated audio
                if total - *last_preview_sample >= PREVIEW_INTERVAL_SAMPLES {
                    *last_preview_sample = total;
                    let _ = self.chunk_tx.send(UtteranceChunk {
                        utterance_id: *utterance_id,
                        source: self.source,
                        samples: audio_buf.clone(),
                        pass: ChunkPass::Preview,
                        start_sample: Some(*start_sample),
                    });
                }

                // Check endpoint conditions
                let trailing_silence_hit = *silence_samples >= self.silence_endpoint_samples;
                let cap_hit = total >= MAX_UTTERANCE_SAMPLES;

                if trailing_silence_hit || cap_hit {
                    let id = *utterance_id;
                    let samples = audio_buf.clone();
                    let start = *start_sample;
                    self.state = SegmenterState::Idle;
                    let _ = self.chunk_tx.send(UtteranceChunk {
                        utterance_id: id,
                        source: self.source,
                        samples,
                        pass: ChunkPass::Confirmed,
                        start_sample: Some(start),
                    });
                }
            }
        }
    }

    /// Close any open utterance and emit a final Confirmed chunk.
    pub fn flush(&mut self) {
        let old_state = std::mem::replace(&mut self.state, SegmenterState::Idle);
        if let SegmenterState::InUtterance {
            utterance_id,
            audio_buf,
            start_sample,
            ..
        } = old_state
        {
            let _ = self.chunk_tx.send(UtteranceChunk {
                utterance_id,
                source: self.source,
                samples: audio_buf,
                pass: ChunkPass::Confirmed,
                start_sample: Some(start_sample),
            });
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::mpsc;

    const SILENCE: [f32; FRAME_SIZE] = [0.0; FRAME_SIZE];

    fn speech_frame() -> [f32; FRAME_SIZE] {
        [0.8; FRAME_SIZE]
    }

    fn silence_frames(n: usize) -> Vec<[f32; FRAME_SIZE]> {
        vec![[0.0; FRAME_SIZE]; n]
    }

    // 500 ms of silence = 8000 samples = ceil(8000/512) = 16 frames
    const DEFAULT_SILENCE_SAMPLES: usize =
        (SAMPLE_RATE as usize * DEFAULT_SILENCE_ENDPOINT_MS as usize) / 1000;
    const SILENCE_FRAMES_FOR_ENDPOINT: usize =
        (DEFAULT_SILENCE_SAMPLES + FRAME_SIZE - 1) / FRAME_SIZE;

    fn make_segmenter(
        tx: Sender<UtteranceChunk>,
    ) -> UtteranceSegmenter<impl FnMut(&[f32]) -> f32> {
        UtteranceSegmenter::new(
            |frame: &[f32]| {
                // Score based on mean amplitude: speech if > 0.4
                let mean = frame.iter().map(|s| s.abs()).sum::<f32>() / frame.len() as f32;
                if mean > 0.4 { 0.9 } else { 0.0 }
            },
            tx,
            AudioSource::Mic,
            DEFAULT_SPEECH_THRESHOLD,
            DEFAULT_SILENCE_ENDPOINT_MS,
        )
    }

    #[test]
    fn speech_onset_opens_exactly_one_utterance() {
        let (tx, rx) = mpsc::channel();
        let mut seg = make_segmenter(tx);
        seg.process_frame(&speech_frame());

        // No chunk emitted yet (need 1 s for preview or endpoint for confirm)
        assert!(rx.try_recv().is_err());
    }

    #[test]
    fn preview_tick_cumulative_audio() {
        let (tx, rx) = mpsc::channel();
        let mut seg = make_segmenter(tx);

        // Accumulate 1 s + 1 frame of speech to trigger a preview
        let frames_needed = PREVIEW_INTERVAL_SAMPLES / FRAME_SIZE + 1;
        for _ in 0..frames_needed {
            seg.process_frame(&speech_frame());
        }

        let chunk = rx.try_recv().expect("preview chunk expected");
        assert_eq!(chunk.pass, ChunkPass::Preview);
        // Preview contains all audio since onset (cumulative)
        assert!(chunk.samples.len() >= PREVIEW_INTERVAL_SAMPLES);
    }

    #[test]
    fn trailing_silence_emits_confirmed() {
        let (tx, rx) = mpsc::channel();
        let mut seg = make_segmenter(tx);

        // One speech frame to open utterance
        seg.process_frame(&speech_frame());

        // Enough silence frames to trigger endpoint
        for _ in 0..SILENCE_FRAMES_FOR_ENDPOINT + 1 {
            seg.process_frame(&SILENCE);
        }

        // Drain channel; last chunk must be Confirmed
        let chunks: Vec<_> = rx.try_iter().collect();
        assert!(!chunks.is_empty());
        let last = chunks.last().unwrap();
        assert_eq!(last.pass, ChunkPass::Confirmed);
    }

    #[test]
    fn trailing_silence_emits_exactly_one_confirmed_then_idle() {
        let (tx, rx) = mpsc::channel();
        let mut seg = make_segmenter(tx);

        seg.process_frame(&speech_frame());
        for _ in 0..SILENCE_FRAMES_FOR_ENDPOINT + 1 {
            seg.process_frame(&SILENCE);
        }

        // Extra silence should emit nothing further
        for _ in 0..20 {
            seg.process_frame(&SILENCE);
        }

        let chunks: Vec<_> = rx.try_iter().collect();
        let confirmed_count = chunks.iter().filter(|c| c.pass == ChunkPass::Confirmed).count();
        assert_eq!(confirmed_count, 1);
    }

    #[test]
    fn eight_second_cap_splits_utterance() {
        let (tx, rx) = mpsc::channel();
        let mut seg = make_segmenter(tx);

        // Feed 8 s + a bit of continuous speech
        let frames_for_8s = MAX_UTTERANCE_SAMPLES / FRAME_SIZE + 2;
        for _ in 0..frames_for_8s {
            seg.process_frame(&speech_frame());
        }

        let chunks: Vec<_> = rx.try_iter().collect();
        let confirmed: Vec<_> = chunks.iter().filter(|c| c.pass == ChunkPass::Confirmed).collect();
        assert!(!confirmed.is_empty(), "cap should emit a Confirmed chunk");

        // Next speech frame should open a new utterance id
        seg.process_frame(&speech_frame());
        // Force endpoint to get the new utterance's id
        for _ in 0..SILENCE_FRAMES_FOR_ENDPOINT + 1 {
            seg.process_frame(&SILENCE);
        }

        let new_chunks: Vec<_> = rx.try_iter().collect();
        let new_confirmed: Vec<_> = new_chunks
            .iter()
            .filter(|c| c.pass == ChunkPass::Confirmed)
            .collect();
        assert!(!new_confirmed.is_empty());

        // IDs must differ
        assert_ne!(
            confirmed[0].utterance_id,
            new_confirmed[0].utterance_id,
            "8s cap should open a new utterance_id"
        );
    }

    #[test]
    fn pure_silence_emits_nothing() {
        let (tx, rx) = mpsc::channel();
        let mut seg = make_segmenter(tx);
        for _ in 0..100 {
            seg.process_frame(&SILENCE);
        }
        assert!(rx.try_recv().is_err());
    }

    #[test]
    fn flush_mid_utterance_emits_confirmed() {
        let (tx, rx) = mpsc::channel();
        let mut seg = make_segmenter(tx);

        seg.process_frame(&speech_frame());
        seg.flush();

        let chunks: Vec<_> = rx.try_iter().collect();
        let last = chunks.last().expect("flush should emit a chunk");
        assert_eq!(last.pass, ChunkPass::Confirmed);
    }

    #[test]
    fn preview_reuses_same_utterance_id() {
        let (tx, rx) = mpsc::channel();
        let mut seg = make_segmenter(tx);

        // Trigger two preview ticks
        let frames_for_two_previews = (PREVIEW_INTERVAL_SAMPLES / FRAME_SIZE) * 2 + 2;
        for _ in 0..frames_for_two_previews {
            seg.process_frame(&speech_frame());
        }

        let chunks: Vec<_> = rx.try_iter().collect();
        let previews: Vec<_> = chunks.iter().filter(|c| c.pass == ChunkPass::Preview).collect();
        assert!(previews.len() >= 2, "expected at least 2 preview ticks");

        let first_id = previews[0].utterance_id;
        for p in &previews {
            assert_eq!(p.utterance_id, first_id, "all previews share same utterance_id");
        }
    }
}
