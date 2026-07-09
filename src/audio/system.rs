use std::io::Read;
use std::process::{Child, Command, Stdio};
use std::thread;

use ringbuf::{traits::*, HeapRb};

use super::segmenter::UtteranceSegmenter;
use super::{AudioSource, UtteranceChunk};

const RING_CAPACITY: usize = 160_000; // ≥ 10 s at 16 kHz

pub type SystemProducer = ringbuf::HeapProd<f32>;
pub type SystemConsumer = ringbuf::HeapCons<f32>;

pub fn create_ring_buffer() -> (SystemProducer, SystemConsumer) {
    HeapRb::<f32>::new(RING_CAPACITY).split()
}

/// Merges `new_bytes` into `leftover` and extracts complete f32 little-endian samples.
/// Any trailing bytes that don't form a complete f32 stay in `leftover`.
pub fn parse_pcm_bytes(leftover: &mut Vec<u8>, new_bytes: &[u8]) -> Vec<f32> {
    leftover.extend_from_slice(new_bytes);
    let complete = leftover.len() / 4;
    let samples: Vec<f32> = leftover[..complete * 4]
        .chunks_exact(4)
        .map(|b| f32::from_le_bytes(b.try_into().unwrap()))
        .collect();
    leftover.drain(..complete * 4);
    samples
}

pub struct SystemCapture {
    child: Option<Child>,
    reader_thread: Option<thread::JoinHandle<()>>,
    stderr_thread: Option<thread::JoinHandle<()>>,
}

impl SystemCapture {
    /// Spawns the helper process. Returns `(capture, eof_rx)` where `eof_rx` fires once
    /// when the PCM reader thread exits (pipe EOF or error).
    pub fn start(
        producer: SystemProducer,
        apps: &[String],
    ) -> anyhow::Result<(Self, std::sync::mpsc::Receiver<()>)> {
        anyhow::ensure!(!apps.is_empty(), "no apps selected for system audio capture");
        let helper_path = find_helper_binary()?;

        let mut child = Command::new(&helper_path)
            .arg("--apps")
            .args(apps)
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()
            .map_err(|e| anyhow::anyhow!("Failed to spawn buddy-sck-helper at {helper_path:?}: {e}"))?;

        let stdout = child.stdout.take().expect("stdout piped");
        let stderr = child.stderr.take().expect("stderr piped");

        let (eof_tx, eof_rx) = std::sync::mpsc::channel::<()>();

        let reader_thread = thread::Builder::new()
            .name("system-audio-reader".into())
            .spawn(move || pcm_reader(stdout, producer, eof_tx))?;

        let stderr_thread = thread::Builder::new()
            .name("system-audio-stderr".into())
            .spawn(move || stderr_logger(stderr))?;

        Ok((
            Self {
                child: Some(child),
                reader_thread: Some(reader_thread),
                stderr_thread: Some(stderr_thread),
            },
            eof_rx,
        ))
    }

    pub fn stop(mut self) {
        self.kill_child();
        if let Some(t) = self.reader_thread.take() {
            let _ = t.join();
        }
        if let Some(t) = self.stderr_thread.take() {
            let _ = t.join();
        }
    }

    fn kill_child(&mut self) {
        if let Some(mut child) = self.child.take() {
            let pid = child.id() as libc::pid_t;
            // SIGTERM lets the Swift helper flush and exit cleanly.
            unsafe { libc::kill(pid, libc::SIGTERM) };
            let _ = child.wait();
        }
    }
}

impl Drop for SystemCapture {
    fn drop(&mut self) {
        // Reached only if stop() was never called (crash, dev restart, etc.).
        self.kill_child();
    }
}

/// Spawns a segmenter thread that drains `consumer` into `segmenter` until `stop_rx` fires.
/// Returns the thread handle.
pub fn start_system_segmenter(
    mut consumer: SystemConsumer,
    chunk_tx: std::sync::mpsc::Sender<UtteranceChunk>,
    stop_rx: std::sync::mpsc::Receiver<()>,
    speech_threshold: f32,
    silence_endpoint_ms: u32,
) -> anyhow::Result<thread::JoinHandle<()>> {
    let handle = thread::Builder::new()
        .name("system-segmenter".into())
        .spawn(move || {
            let mut vad = voice_activity_detector::VoiceActivityDetector::builder()
                .sample_rate(16_000i64)
                .chunk_size(512usize)
                .build()
                .expect("Silero VAD init failed");

            let mut segmenter = UtteranceSegmenter::new(
                move |frame: &[f32]| vad.predict(frame.iter().copied()),
                chunk_tx,
                AudioSource::System,
                speech_threshold,
                silence_endpoint_ms,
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
                    thread::sleep(std::time::Duration::from_millis(5));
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
    Ok(handle)
}

fn find_helper_binary() -> anyhow::Result<std::path::PathBuf> {
    // Sibling to the buddy binary when installed.
    if let Ok(exe) = std::env::current_exe() {
        let candidate = exe
            .parent()
            .unwrap_or(std::path::Path::new("."))
            .join("buddy-sck-helper");
        if candidate.exists() {
            return Ok(candidate);
        }
    }

    // During development, look in the Swift package's build output.
    let manifest_dir = std::path::Path::new(env!("CARGO_MANIFEST_DIR"));
    for profile in ["debug", "release"] {
        let candidate = manifest_dir
            .join("buddy-sck-helper")
            .join(".build")
            .join(profile)
            .join("buddy-sck-helper");
        if candidate.exists() {
            return Ok(candidate);
        }
    }

    Err(anyhow::anyhow!(
        "buddy-sck-helper not found. Build it with `swift build` inside buddy-sck-helper/."
    ))
}

fn pcm_reader(mut pipe: impl Read, mut producer: SystemProducer, eof_tx: std::sync::mpsc::Sender<()>) {
    let mut buf = [0u8; 4096];
    let mut leftover: Vec<u8> = Vec::new();

    loop {
        match pipe.read(&mut buf) {
            Ok(0) => break,
            Ok(n) => {
                for sample in parse_pcm_bytes(&mut leftover, &buf[..n]) {
                    producer.try_push(sample).ok();
                }
            }
            Err(e) => {
                log::error!("system audio pipe read error: {e}");
                break;
            }
        }
    }
    // Signal EOF; supervisor detects this and can respawn.
    let _ = eof_tx.send(());
}

fn stderr_logger(mut pipe: impl Read) {
    let mut buf = [0u8; 1024];
    let mut line_buf = String::new();

    loop {
        match pipe.read(&mut buf) {
            Ok(0) => break,
            Ok(n) => {
                if let Ok(s) = std::str::from_utf8(&buf[..n]) {
                    line_buf.push_str(s);
                    while let Some(pos) = line_buf.find('\n') {
                        let line: String = line_buf.drain(..=pos).collect();
                        log::info!("sck-helper: {}", line.trim_end());
                    }
                }
            }
            Err(e) => {
                log::error!("system audio stderr read error: {e}");
                break;
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::audio::AudioSource;
    use crate::transcript::Speaker;

    #[test]
    fn parse_pcm_aligned_bytes() {
        let samples = [1.0f32, -0.5f32, 0.25f32];
        let bytes: Vec<u8> = samples.iter().flat_map(|s| s.to_le_bytes()).collect();
        let mut leftover = Vec::new();
        let out = parse_pcm_bytes(&mut leftover, &bytes);
        assert_eq!(out.len(), 3);
        assert_eq!(out[0], 1.0f32);
        assert_eq!(out[1], -0.5f32);
        assert_eq!(out[2], 0.25f32);
        assert!(leftover.is_empty());
    }

    #[test]
    fn parse_pcm_split_across_reads() {
        let sample = 1.234f32;
        let bytes = sample.to_le_bytes();

        let mut leftover = Vec::new();

        // First read: 3 bytes (incomplete f32)
        let out1 = parse_pcm_bytes(&mut leftover, &bytes[..3]);
        assert!(out1.is_empty(), "incomplete f32 should not yield a sample");
        assert_eq!(leftover.len(), 3);

        // Second read: remaining 1 byte + another complete f32
        let sample2 = -0.5f32;
        let bytes2 = sample2.to_le_bytes();
        let mut second_read = vec![bytes[3]];
        second_read.extend_from_slice(&bytes2);

        let out2 = parse_pcm_bytes(&mut leftover, &second_read);
        assert_eq!(out2.len(), 2);
        assert!((out2[0] - sample).abs() < 1e-6);
        assert!((out2[1] - sample2).abs() < 1e-6);
        assert!(leftover.is_empty());
    }

    #[test]
    fn parse_pcm_trailing_bytes_held() {
        let sample = 0.5f32;
        let mut all_bytes: Vec<u8> = sample.to_le_bytes().to_vec();
        all_bytes.push(0xAB); // dangling byte

        let mut leftover = Vec::new();
        let out = parse_pcm_bytes(&mut leftover, &all_bytes);
        assert_eq!(out.len(), 1);
        assert_eq!(leftover, vec![0xAB]);
    }

    #[test]
    fn source_to_speaker_mapping() {
        // This mirrors the mapping in pipeline.rs and the confirmed worker.
        let mapping = |src: AudioSource| -> Speaker {
            match src {
                AudioSource::Mic => Speaker::You,
                AudioSource::System => Speaker::Them,
            }
        };
        assert_eq!(mapping(AudioSource::Mic), Speaker::You);
        assert_eq!(mapping(AudioSource::System), Speaker::Them);
    }
}
