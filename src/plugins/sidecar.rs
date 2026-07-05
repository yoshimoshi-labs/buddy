use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

use super::LineSelection;

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct LLMThread {
    pub id: String,
    pub plugin_id: String,
    pub plugin_name: String,
    pub selection: LineSelection,
    /// Line index where the inline card attaches (= selection.end).
    pub anchor: usize,
    /// Fully rendered prompt sent to the provider.
    pub prompt: String,
    pub response: String,
    pub model: String,
    pub timestamp_ms: u64,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
struct SidecarFile {
    threads: Vec<LLMThread>,
}

pub struct Sidecar {
    path: PathBuf,
    threads: Vec<LLMThread>,
}

impl Sidecar {
    /// Derives the sidecar path from a transcript path by inserting `.llm` before the extension.
    /// `meeting.txt` → `meeting.llm.json`
    pub fn sidecar_path(transcript_path: &Path) -> PathBuf {
        let stem = transcript_path
            .file_stem()
            .unwrap_or_default()
            .to_string_lossy();
        let parent = transcript_path.parent().unwrap_or(Path::new("."));
        parent.join(format!("{stem}.llm.json"))
    }

    /// Opens an existing sidecar or starts with an empty thread list when the file is absent.
    pub fn open_or_create(transcript_path: &Path) -> anyhow::Result<Self> {
        let path = Self::sidecar_path(transcript_path);
        let threads = if path.exists() {
            let data = std::fs::read_to_string(&path)?;
            serde_json::from_str::<SidecarFile>(&data)
                .map(|f| f.threads)
                .unwrap_or_else(|e| {
                    log::warn!("Failed to parse sidecar {}: {e}", path.display());
                    Vec::new()
                })
        } else {
            Vec::new()
        };
        Ok(Self { path, threads })
    }

    pub fn threads(&self) -> &[LLMThread] {
        &self.threads
    }

    /// Appends a thread to memory and rewrites the whole sidecar file.
    pub fn append(&mut self, thread: LLMThread) -> anyhow::Result<()> {
        self.threads.push(thread);
        self.flush()
    }

    /// Replaces an existing thread (matched by id) and rewrites the file.
    /// Returns an error if the id is not found.
    pub fn replace(&mut self, thread: LLMThread) -> anyhow::Result<()> {
        let pos = self
            .threads
            .iter()
            .position(|t| t.id == thread.id)
            .ok_or_else(|| anyhow::anyhow!("Thread {} not found in sidecar", thread.id))?;
        self.threads[pos] = thread;
        self.flush()
    }

    /// Removes a thread by id. No-op if the id is not present.
    pub fn remove(&mut self, id: &str) -> anyhow::Result<()> {
        self.threads.retain(|t| t.id != id);
        self.flush()
    }

    fn flush(&self) -> anyhow::Result<()> {
        let file = SidecarFile {
            threads: self.threads.clone(),
        };
        let json = serde_json::to_string_pretty(&file)?;
        std::fs::write(&self.path, json)?;
        Ok(())
    }
}
