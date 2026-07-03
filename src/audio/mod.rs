pub mod mic;
pub mod pipeline;
pub mod segmenter;
pub mod supervisor;
pub mod system;

use serde::{Deserialize, Serialize};
use uuid::Uuid;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum AudioSource {
    Mic,
    System,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ChunkPass {
    Preview,
    Confirmed,
}

#[derive(Debug, Clone)]
pub struct UtteranceChunk {
    pub utterance_id: Uuid,
    pub source: AudioSource,
    pub samples: Vec<f32>,
    pub pass: ChunkPass,
}
