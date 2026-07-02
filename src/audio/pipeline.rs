use std::sync::mpsc;

use ringbuf::traits::{Consumer, Observer};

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

impl AudioPipeline {
    pub fn start(
        transcript_tx: mpsc::Sender<TranscriptEntry>,
        ctx: egui::Context,
        engine: std::sync::Arc<std::sync::Mutex<Box<dyn crate::engine::TranscriptionEngine>>>,
    ) -> anyhow::Result<Self> {
        use super::segmenter::UtteranceSegmenter;
        use super::{AudioSource, ChunkPass};
        use crate::transcript::{EntryState, Speaker};

        // --- Mic path ---
        let (producer, mut consumer) = create_ring_buffer();
        let mic = MicCapture::start(producer)?;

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
            match create_system_path(chunk_tx.clone()) {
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
        std::thread::Builder::new()
            .name("confirmed-worker".into())
            .spawn(move || {
                for chunk in chunk_rx {
                    if chunk.pass != ChunkPass::Confirmed {
                        continue;
                    }
                    let speaker = match chunk.source {
                        AudioSource::Mic => Speaker::You,
                        AudioSource::System => Speaker::Them,
                    };
                    let text = {
                        let mut eng = engine.lock().unwrap();
                        eng.transcribe(&chunk.samples, 16_000)
                            .unwrap_or_else(|e| format!("(error: {e})"))
                    };
                    let entry = TranscriptEntry {
                        utterance_id: chunk.utterance_id,
                        speaker,
                        text,
                        state: EntryState::Confirmed,
                        timestamp: std::time::SystemTime::now(),
                    };
                    let _ = transcript_tx.send(entry);
                    ctx.request_repaint();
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
        // Stop mic segmenter
        let _ = self.stop_tx.send(());
        if let Some(t) = self.segmenter_thread.take() {
            let _ = t.join();
        }

        // Stop system segmenter then the capture process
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
) -> anyhow::Result<(
    SystemCapture,
    std::thread::JoinHandle<()>,
    mpsc::SyncSender<()>,
)> {
    let (producer, consumer) = create_system_ring_buffer();
    let capture = SystemCapture::start(producer)?;
    let (sys_stop_tx, sys_stop_rx) = mpsc::sync_channel::<()>(0);
    let seg_thread = start_system_segmenter(consumer, chunk_tx, sys_stop_rx)?;
    Ok((capture, seg_thread, sys_stop_tx))
}
