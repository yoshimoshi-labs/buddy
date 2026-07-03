use std::collections::{HashMap, HashSet};
use std::sync::mpsc;

use ringbuf::traits::{Consumer, Observer};
use uuid::Uuid;

use super::mic::{create_ring_buffer, MicCapture};
use super::system::{create_ring_buffer as create_system_ring_buffer, SystemCapture, start_system_segmenter};
use crate::transcript::TranscriptEntry;

pub struct AudioPipeline {
    _mic: MicCapture,
    system: Option<SystemCapture>,
    segmenter_thread: Option<std::thread::JoinHandle<()>>,
    system_segmenter_thread: Option<std::thread::JoinHandle<()>>,
    stop_tx: mpsc::SyncSender<()>,
    system_stop_tx: Option<mpsc::SyncSender<()>>,
}

/// Partition a batch of chunks: forward Confirmed chunks directly (recording their IDs), and
/// dedup Preview chunks — keeping only the latest per utterance_id and dropping any whose
/// utterance has already been confirmed.
///
/// Returns `(confirmed_chunks, surviving_previews)`.
pub(crate) fn apply_stale_drop(
    batch: Vec<super::UtteranceChunk>,
    confirmed_ids: &mut HashSet<Uuid>,
) -> (Vec<super::UtteranceChunk>, Vec<super::UtteranceChunk>) {
    use super::ChunkPass;

    let mut to_confirm: Vec<super::UtteranceChunk> = Vec::new();
    let mut previews: Vec<super::UtteranceChunk> = Vec::new();

    for chunk in batch {
        if chunk.pass == ChunkPass::Confirmed {
            confirmed_ids.insert(chunk.utterance_id);
            to_confirm.push(chunk);
        } else {
            previews.push(chunk);
        }
    }

    // Keep only the latest preview per utterance_id; drop those that are already confirmed.
    let mut latest: HashMap<Uuid, super::UtteranceChunk> = HashMap::new();
    for p in previews {
        if !confirmed_ids.contains(&p.utterance_id) {
            latest.insert(p.utterance_id, p);
        }
    }

    (to_confirm, latest.into_values().collect())
}

/// Transcribe a chunk with the given engine and build the transcript entry for it.
fn transcribe_chunk(
    chunk: super::UtteranceChunk,
    engine: &std::sync::Mutex<Box<dyn crate::engine::TranscriptionEngine>>,
    state: crate::transcript::EntryState,
) -> TranscriptEntry {
    use super::AudioSource;
    use crate::transcript::Speaker;

    let speaker = match chunk.source {
        AudioSource::Mic => Speaker::You,
        AudioSource::System => Speaker::Them,
    };
    let text = engine
        .lock()
        .unwrap()
        .transcribe(&chunk.samples, 16_000)
        .unwrap_or_else(|e| format!("(error: {e})"));
    TranscriptEntry {
        utterance_id: chunk.utterance_id,
        speaker,
        text,
        state,
        timestamp: std::time::SystemTime::now(),
    }
}

impl AudioPipeline {
    pub fn start(
        transcript_tx: mpsc::Sender<TranscriptEntry>,
        ctx: egui::Context,
        preview_engine: std::sync::Arc<std::sync::Mutex<Box<dyn crate::engine::TranscriptionEngine>>>,
        confirmed_engine: std::sync::Arc<std::sync::Mutex<Box<dyn crate::engine::TranscriptionEngine>>>,
        selected_apps: Vec<String>,
    ) -> anyhow::Result<Self> {
        use super::segmenter::UtteranceSegmenter;
        use super::AudioSource;
        use crate::transcript::EntryState;

        // --- Mic path ---
        let (producer, mut consumer) = create_ring_buffer();
        let mic = MicCapture::start(producer)?;

        // Single chunk channel: all UtteranceChunks (Preview + Confirmed) from both sources.
        let (chunk_tx, chunk_rx) = mpsc::channel::<super::UtteranceChunk>();
        let (stop_tx, stop_rx) = mpsc::sync_channel::<()>(0);

        let chunk_tx_mic = chunk_tx.clone();
        let seg_thread = std::thread::Builder::new()
            .name("mic-segmenter".into())
            .spawn(move || {
                let mut segmenter = UtteranceSegmenter::new(
                    |frame: &[f32]| {
                        // Stub VAD: classify by RMS. Replaced in Task 1.3 with Silero.
                        let rms = (frame.iter().map(|s| s * s).sum::<f32>() / frame.len() as f32)
                            .sqrt();
                        if rms > 0.01 { 0.9 } else { 0.0 }
                    },
                    chunk_tx_mic,
                    AudioSource::Mic,
                );

                let mut frame_buf = vec![0f32; 512];
                let mut frame_filled = 0usize;

                loop {
                    if stop_rx.try_recv().is_ok() {
                        segmenter.flush();
                        break;
                    }

                    let available = consumer.occupied_len();
                    if available == 0 {
                        std::thread::sleep(std::time::Duration::from_millis(5));
                        continue;
                    }

                    for _ in 0..available {
                        if let Some(sample) = consumer.try_pop() {
                            frame_buf[frame_filled] = sample;
                            frame_filled += 1;
                            if frame_filled == 512 {
                                segmenter.process_frame(&frame_buf);
                                frame_filled = 0;
                            }
                        }
                    }
                }
            })?;

        // --- System audio path ---
        let (system_capture, system_segmenter_thread, system_stop_tx) =
            match create_system_path(chunk_tx.clone(), selected_apps) {
                Ok(triplet) => {
                    let (cap, thread, tx) = triplet;
                    (Some(cap), Some(thread), Some(tx))
                }
                Err(e) => {
                    log::warn!("System audio unavailable: {e}");
                    (None, None, None)
                }
            };

        // --- Confirmed worker ---
        let (confirmed_tx, confirmed_rx) = mpsc::channel::<super::UtteranceChunk>();
        let transcript_tx_confirmed = transcript_tx.clone();
        let ctx_confirmed = ctx.clone();

        std::thread::Builder::new()
            .name("confirmed-worker".into())
            .spawn(move || {
                for chunk in confirmed_rx {
                    let entry = transcribe_chunk(chunk, &confirmed_engine, EntryState::Confirmed);
                    let _ = transcript_tx_confirmed.send(entry);
                    ctx_confirmed.request_repaint();
                }
            })?;

        // --- Preview worker ---
        // Receives ALL chunks from both segmenters. Routes Confirmed chunks to the confirmed
        // worker and applies stale-drop before transcribing the surviving Previews.
        std::thread::Builder::new()
            .name("preview-worker".into())
            .spawn(move || {
                let mut confirmed_ids: HashSet<Uuid> = HashSet::new();

                loop {
                    // Block until at least one chunk is available.
                    let first = match chunk_rx.recv() {
                        Ok(c) => c,
                        Err(_) => break,
                    };

                    // Drain any additional immediately pending chunks (enables stale-drop).
                    let mut batch = vec![first];
                    while let Ok(c) = chunk_rx.try_recv() {
                        batch.push(c);
                    }

                    let (to_confirm, to_preview) =
                        apply_stale_drop(batch, &mut confirmed_ids);

                    for chunk in to_confirm {
                        let _ = confirmed_tx.send(chunk);
                    }

                    for chunk in to_preview {
                        let entry =
                            transcribe_chunk(chunk, &preview_engine, EntryState::Provisional);
                        let _ = transcript_tx.send(entry);
                        ctx.request_repaint();
                    }
                }
            })?;

        Ok(Self {
            _mic: mic,
            system: system_capture,
            segmenter_thread: Some(seg_thread),
            system_segmenter_thread,
            stop_tx,
            system_stop_tx,
        })
    }

    pub fn stop(mut self) {
        let _ = self.stop_tx.send(());
        if let Some(t) = self.segmenter_thread.take() {
            let _ = t.join();
        }

        if let Some(tx) = self.system_stop_tx.take() {
            let _ = tx.send(());
        }
        if let Some(t) = self.system_segmenter_thread.take() {
            let _ = t.join();
        }
        if let Some(cap) = self.system.take() {
            cap.stop();
        }
    }
}

fn create_system_path(
    chunk_tx: mpsc::Sender<super::UtteranceChunk>,
    apps: Vec<String>,
) -> anyhow::Result<(
    SystemCapture,
    std::thread::JoinHandle<()>,
    mpsc::SyncSender<()>,
)> {
    let (producer, consumer) = create_system_ring_buffer();
    let capture = SystemCapture::start(producer, &apps)?;
    let (sys_stop_tx, sys_stop_rx) = mpsc::sync_channel::<()>(0);
    let seg_thread = start_system_segmenter(consumer, chunk_tx, sys_stop_rx)?;
    Ok((capture, seg_thread, sys_stop_tx))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::audio::{AudioSource, ChunkPass, UtteranceChunk};

    fn make_preview(id: Uuid, len: usize) -> UtteranceChunk {
        UtteranceChunk {
            utterance_id: id,
            source: AudioSource::Mic,
            samples: vec![0.0; len],
            pass: ChunkPass::Preview,
        }
    }

    fn make_confirmed(id: Uuid, len: usize) -> UtteranceChunk {
        UtteranceChunk {
            utterance_id: id,
            source: AudioSource::Mic,
            samples: vec![0.0; len],
            pass: ChunkPass::Confirmed,
        }
    }

    #[test]
    fn stale_drop_p1_p2_same_utterance_keeps_latest() {
        let id = Uuid::new_v4();
        let batch = vec![make_preview(id, 100), make_preview(id, 200)];
        let mut ids = HashSet::new();
        let (confirmed, surviving) = apply_stale_drop(batch, &mut ids);

        assert!(confirmed.is_empty());
        assert_eq!(surviving.len(), 1);
        // The surviving preview is the latest (len=200).
        assert_eq!(surviving[0].samples.len(), 200);
    }

    #[test]
    fn stale_drop_p1_then_confirmed_drops_preview() {
        let id = Uuid::new_v4();
        let batch = vec![make_preview(id, 100), make_confirmed(id, 500)];
        let mut ids = HashSet::new();
        let (confirmed, surviving) = apply_stale_drop(batch, &mut ids);

        assert_eq!(confirmed.len(), 1);
        assert_eq!(confirmed[0].utterance_id, id);
        assert!(surviving.is_empty(), "preview superseded by Confirmed must be dropped");
    }

    #[test]
    fn stale_drop_different_utterances_never_dropped() {
        let id1 = Uuid::new_v4();
        let id2 = Uuid::new_v4();
        let batch = vec![make_preview(id1, 100), make_preview(id2, 200)];
        let mut ids = HashSet::new();
        let (confirmed, surviving) = apply_stale_drop(batch, &mut ids);

        assert!(confirmed.is_empty());
        assert_eq!(surviving.len(), 2, "previews for different utterances are never dropped");
    }

    #[test]
    fn stale_drop_confirmed_never_dropped() {
        let id = Uuid::new_v4();
        let batch = vec![make_confirmed(id, 500)];
        let mut ids = HashSet::new();
        let (confirmed, surviving) = apply_stale_drop(batch, &mut ids);

        assert_eq!(confirmed.len(), 1);
        assert!(surviving.is_empty());
    }

    #[test]
    fn stale_drop_confirmed_id_persists_across_batches() {
        // A confirmed ID from batch 1 should still suppress previews in batch 2.
        let id = Uuid::new_v4();
        let mut ids = HashSet::new();

        let batch1 = vec![make_confirmed(id, 500)];
        let (c1, p1) = apply_stale_drop(batch1, &mut ids);
        assert_eq!(c1.len(), 1);
        assert!(p1.is_empty());

        // batch 2: late preview for the same utterance
        let batch2 = vec![make_preview(id, 100)];
        let (c2, p2) = apply_stale_drop(batch2, &mut ids);
        assert!(c2.is_empty());
        assert!(p2.is_empty(), "late preview after confirmed must be dropped");
    }

    #[test]
    fn confirmed_chunk_carries_same_utterance_id() {
        use crate::transcript::{EntryState, Speaker, TranscriptEntry};
        use crate::engine::TranscriptionEngine;
        use std::sync::{Arc, Mutex};

        struct FakeEngine;
        impl TranscriptionEngine for FakeEngine {
            fn transcribe(&mut self, _: &[f32], _: u32) -> anyhow::Result<String> {
                Ok("ok".into())
            }
            fn name(&self) -> &str { "fake" }
            fn model_label(&self) -> &str { "fake" }
        }

        let (chunk_tx, chunk_rx) = mpsc::channel::<UtteranceChunk>();
        let (entry_tx, entry_rx) = mpsc::channel::<TranscriptEntry>();

        let eng: Arc<Mutex<Box<dyn TranscriptionEngine>>> =
            Arc::new(Mutex::new(Box::new(FakeEngine)));
        let eng2 = Arc::clone(&eng);

        std::thread::spawn(move || {
            for chunk in chunk_rx {
                let speaker = match chunk.source {
                    AudioSource::Mic => Speaker::You,
                    AudioSource::System => Speaker::Them,
                };
                let text = eng2.lock().unwrap().transcribe(&chunk.samples, 16_000).unwrap();
                let _ = entry_tx.send(TranscriptEntry {
                    utterance_id: chunk.utterance_id,
                    speaker,
                    text,
                    state: EntryState::Confirmed,
                    timestamp: std::time::SystemTime::now(),
                });
            }
        });

        let id = Uuid::new_v4();
        chunk_tx.send(make_confirmed(id, 64)).unwrap();

        let entry = entry_rx.recv_timeout(std::time::Duration::from_secs(2)).unwrap();
        assert_eq!(entry.utterance_id, id, "confirmed entry must carry the same utterance_id");
        assert_eq!(entry.state, EntryState::Confirmed);
    }
}
