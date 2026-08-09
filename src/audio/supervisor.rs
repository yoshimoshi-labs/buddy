use std::sync::mpsc;
use std::thread;
use std::time::Duration;

use super::system::{create_ring_buffer, start_system_segmenter, SystemCapture};
use super::UtteranceChunk;

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum SystemAudioStatus {
    /// System audio was not configured (no apps selected or helper binary missing).
    Disabled,
    /// Helper is running and streaming normally.
    Running,
    /// First failure — one respawn attempt in progress.
    Reconnecting,
    /// Second failure or respawn failed — mic-only mode with persistent warning.
    MicOnly,
}

/// Everything the supervisor needs to track one live helper instance.
pub struct SpawnedHelper {
    pub eof_rx: mpsc::Receiver<()>,
    seg_stop_tx: mpsc::SyncSender<()>,
    seg_thread: thread::JoinHandle<()>,
    /// Drops/stops the underlying capture. Box<dyn FnOnce> makes this mockable in tests.
    stopper: Box<dyn FnOnce() + Send>,
}

impl SpawnedHelper {
    fn stop(self) {
        let _ = self.seg_stop_tx.send(());
        let _ = self.seg_thread.join();
        (self.stopper)();
    }
}

/// Abstraction over spawning the helper process; implement with a fake for unit tests.
pub trait HelperSpawner: Send + 'static {
    fn spawn(&mut self, chunk_tx: mpsc::Sender<UtteranceChunk>) -> anyhow::Result<SpawnedHelper>;
}

/// Production spawner: actually launches `buddy-sck-helper`.
pub struct RealHelperSpawner {
    pub apps: Vec<String>,
    pub speech_threshold: f32,
    pub silence_endpoint_ms: u32,
}

impl HelperSpawner for RealHelperSpawner {
    fn spawn(&mut self, chunk_tx: mpsc::Sender<UtteranceChunk>) -> anyhow::Result<SpawnedHelper> {
        let (producer, consumer) = create_ring_buffer();
        let (capture, eof_rx) = SystemCapture::start(producer, &self.apps)?;
        let (seg_stop_tx, seg_stop_rx) = mpsc::sync_channel::<()>(0);
        let seg_thread = start_system_segmenter(
            consumer,
            chunk_tx,
            seg_stop_rx,
            self.speech_threshold,
            self.silence_endpoint_ms,
        )?;
        Ok(SpawnedHelper {
            eof_rx,
            seg_stop_tx,
            seg_thread,
            stopper: Box::new(move || capture.stop()),
        })
    }
}

/// Watches the active helper for EOF; respawns exactly once on first failure,
/// then goes mic-only on the second.  Never tears down the session.
pub struct Supervisor {
    thread: thread::JoinHandle<()>,
    stop_tx: mpsc::SyncSender<()>,
}

impl Supervisor {
    pub fn start(
        initial: SpawnedHelper,
        spawner: impl HelperSpawner,
        status_tx: mpsc::Sender<SystemAudioStatus>,
        chunk_tx: mpsc::Sender<UtteranceChunk>,
    ) -> Self {
        let (stop_tx, stop_rx) = mpsc::sync_channel::<()>(0);

        let thread = thread::Builder::new()
            .name("helper-supervisor".into())
            .spawn(move || {
                supervisor_loop(initial, spawner, status_tx, chunk_tx, stop_rx);
            })
            .expect("failed to spawn helper-supervisor thread");

        Supervisor { thread, stop_tx }
    }

    pub fn stop(self) {
        let _ = self.stop_tx.send(());
        let _ = self.thread.join();
    }
}

fn supervisor_loop(
    mut current: SpawnedHelper,
    mut spawner: impl HelperSpawner,
    status_tx: mpsc::Sender<SystemAudioStatus>,
    chunk_tx: mpsc::Sender<UtteranceChunk>,
    stop_rx: mpsc::Receiver<()>,
) {
    let mut respawned = false;

    loop {
        if stop_rx.try_recv().is_ok() {
            current.stop();
            return;
        }

        let eof = match current.eof_rx.recv_timeout(Duration::from_millis(50)) {
            Ok(()) => true,
            Err(mpsc::RecvTimeoutError::Disconnected) => true,
            Err(mpsc::RecvTimeoutError::Timeout) => false,
        };

        if !eof {
            continue;
        }

        // Helper pipe is closed — clean up this instance.
        current.stop();

        if !respawned {
            respawned = true;
            let _ = status_tx.send(SystemAudioStatus::Reconnecting);

            match spawner.spawn(chunk_tx.clone()) {
                Ok(new_helper) => {
                    current = new_helper;
                    let _ = status_tx.send(SystemAudioStatus::Running);
                    // Continue monitoring the new helper.
                }
                Err(e) => {
                    log::error!("Failed to respawn buddy-sck-helper: {e}");
                    let _ = status_tx.send(SystemAudioStatus::MicOnly);
                    // Block until the pipeline tells us to stop.
                    let _ = stop_rx.recv();
                    return;
                }
            }
        } else {
            // Second failure — give up on system audio permanently for this session.
            let _ = status_tx.send(SystemAudioStatus::MicOnly);
            let _ = stop_rx.recv();
            return;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::audio::{AudioSource, ChunkPass, UtteranceChunk};
    use std::sync::{
        atomic::{AtomicUsize, Ordering},
        Arc,
    };
    use uuid::Uuid;

    // ── helpers ──────────────────────────────────────────────────────────────

    fn fake_helper(eof_rx: mpsc::Receiver<()>) -> SpawnedHelper {
        let (seg_stop_tx, _seg_stop_rx) = mpsc::sync_channel::<()>(1);
        let seg_thread = thread::spawn(|| {});
        SpawnedHelper {
            eof_rx,
            seg_stop_tx,
            seg_thread,
            stopper: Box::new(|| {}),
        }
    }

    struct FakeSpawner {
        spawn_count: Arc<AtomicUsize>,
        helpers: std::collections::VecDeque<anyhow::Result<SpawnedHelper>>,
    }

    impl HelperSpawner for FakeSpawner {
        fn spawn(
            &mut self,
            _chunk_tx: mpsc::Sender<UtteranceChunk>,
        ) -> anyhow::Result<SpawnedHelper> {
            self.spawn_count.fetch_add(1, Ordering::SeqCst);
            self.helpers
                .pop_front()
                .unwrap_or_else(|| Err(anyhow::anyhow!("no more fake helpers")))
        }
    }

    fn make_chunk() -> UtteranceChunk {
        UtteranceChunk {
            utterance_id: Uuid::new_v4(),
            source: AudioSource::Mic,
            samples: vec![0.0; 64],
            pass: ChunkPass::Confirmed,
            start_sample: None,
        }
    }

    // ── tests ─────────────────────────────────────────────────────────────────

    /// First EOF: supervisor respawns exactly once, status goes Reconnecting → Running.
    #[test]
    fn eof_respawn_exactly_once() {
        let (chunk_tx, _chunk_rx) = mpsc::channel::<UtteranceChunk>();
        let (status_tx, status_rx) = mpsc::channel::<SystemAudioStatus>();

        let (eof_tx1, eof_rx1) = mpsc::channel::<()>();
        let initial = fake_helper(eof_rx1);

        // Second helper stays alive indefinitely.
        let (_eof_tx2, eof_rx2) = mpsc::channel::<()>();
        let respawn_helper = fake_helper(eof_rx2);

        let spawn_count = Arc::new(AtomicUsize::new(0));
        let spawner = FakeSpawner {
            spawn_count: Arc::clone(&spawn_count),
            helpers: std::collections::VecDeque::from([Ok(respawn_helper)]),
        };

        let supervisor = Supervisor::start(initial, spawner, status_tx, chunk_tx);

        // Trigger EOF on the initial helper.
        eof_tx1.send(()).unwrap();

        let s1 = status_rx.recv_timeout(Duration::from_secs(2)).unwrap();
        assert_eq!(s1, SystemAudioStatus::Reconnecting);

        let s2 = status_rx.recv_timeout(Duration::from_secs(2)).unwrap();
        assert_eq!(s2, SystemAudioStatus::Running);

        assert_eq!(spawn_count.load(Ordering::SeqCst), 1);

        supervisor.stop();
    }

    /// Second EOF → MicOnly; only one respawn was attempted.
    #[test]
    fn second_eof_goes_mic_only() {
        let (chunk_tx, _chunk_rx) = mpsc::channel::<UtteranceChunk>();
        let (status_tx, status_rx) = mpsc::channel::<SystemAudioStatus>();

        let (eof_tx1, eof_rx1) = mpsc::channel::<()>();
        let initial = fake_helper(eof_rx1);

        let (eof_tx2, eof_rx2) = mpsc::channel::<()>();
        let respawn_helper = fake_helper(eof_rx2);

        let spawn_count = Arc::new(AtomicUsize::new(0));
        let spawner = FakeSpawner {
            spawn_count: Arc::clone(&spawn_count),
            helpers: std::collections::VecDeque::from([Ok(respawn_helper)]),
        };

        let supervisor = Supervisor::start(initial, spawner, status_tx, chunk_tx);

        // First failure.
        eof_tx1.send(()).unwrap();
        let s1 = status_rx.recv_timeout(Duration::from_secs(2)).unwrap();
        assert_eq!(s1, SystemAudioStatus::Reconnecting);
        let s2 = status_rx.recv_timeout(Duration::from_secs(2)).unwrap();
        assert_eq!(s2, SystemAudioStatus::Running);

        // Second failure.
        eof_tx2.send(()).unwrap();
        let s3 = status_rx.recv_timeout(Duration::from_secs(2)).unwrap();
        assert_eq!(s3, SystemAudioStatus::MicOnly);

        assert_eq!(spawn_count.load(Ordering::SeqCst), 1, "only one respawn attempted");

        supervisor.stop();
    }

    /// Respawn failure → immediate MicOnly without a second spawn attempt.
    #[test]
    fn respawn_failure_goes_mic_only() {
        let (chunk_tx, _chunk_rx) = mpsc::channel::<UtteranceChunk>();
        let (status_tx, status_rx) = mpsc::channel::<SystemAudioStatus>();

        let (eof_tx1, eof_rx1) = mpsc::channel::<()>();
        let initial = fake_helper(eof_rx1);

        let spawn_count = Arc::new(AtomicUsize::new(0));
        let spawner = FakeSpawner {
            spawn_count: Arc::clone(&spawn_count),
            helpers: std::collections::VecDeque::new(), // spawn always fails
        };

        let supervisor = Supervisor::start(initial, spawner, status_tx, chunk_tx);

        eof_tx1.send(()).unwrap();

        let s1 = status_rx.recv_timeout(Duration::from_secs(2)).unwrap();
        assert_eq!(s1, SystemAudioStatus::Reconnecting);

        let s2 = status_rx.recv_timeout(Duration::from_secs(2)).unwrap();
        assert_eq!(s2, SystemAudioStatus::MicOnly);

        assert_eq!(spawn_count.load(Ordering::SeqCst), 1);

        supervisor.stop();
    }

    /// Mic chunk_tx remains usable after supervisor goes MicOnly — session never stops.
    #[test]
    fn mic_path_unaffected_after_mic_only() {
        let (chunk_tx, chunk_rx) = mpsc::channel::<UtteranceChunk>();
        let (status_tx, status_rx) = mpsc::channel::<SystemAudioStatus>();

        let (eof_tx1, eof_rx1) = mpsc::channel::<()>();
        let initial = fake_helper(eof_rx1);

        let spawner = FakeSpawner {
            spawn_count: Arc::new(AtomicUsize::new(0)),
            helpers: std::collections::VecDeque::new(),
        };

        // Keep a clone for the "mic path" — this simulates the mic segmenter
        // holding its own clone of the shared chunk_tx.
        let mic_tx = chunk_tx.clone();

        let supervisor = Supervisor::start(initial, spawner, status_tx, chunk_tx);

        // Drive supervisor to MicOnly.
        eof_tx1.send(()).unwrap();
        // Drain Reconnecting + MicOnly.
        status_rx.recv_timeout(Duration::from_secs(2)).unwrap();
        status_rx.recv_timeout(Duration::from_secs(2)).unwrap();

        // Mic path can still send.
        mic_tx.send(make_chunk()).unwrap();
        let received = chunk_rx.recv_timeout(Duration::from_secs(1)).unwrap();
        assert_eq!(received.source, AudioSource::Mic);

        supervisor.stop();
    }
}
