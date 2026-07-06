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
    pub provider: String,
    pub model: String,
    pub timestamp_ms: u64,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
struct SidecarFile {
    threads: Vec<LLMThread>,
}

pub struct Sidecar {
    path: Option<PathBuf>,
    threads: Vec<LLMThread>,
}

impl Sidecar {
    /// Creates an in-memory sidecar with no backing file.
    /// Threads accumulate in memory; call `write_threads_to` to persist.
    pub fn new_in_memory() -> Self {
        Self { path: None, threads: Vec::new() }
    }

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

    /// Writes the given threads to a derived sidecar path next to `transcript_path`.
    /// No-op if `threads` is empty.
    pub fn write_threads_to(threads: &[LLMThread], transcript_path: &Path) -> anyhow::Result<()> {
        if threads.is_empty() {
            return Ok(());
        }
        let path = Self::sidecar_path(transcript_path);
        let file = SidecarFile { threads: threads.to_vec() };
        let json = serde_json::to_string_pretty(&file)?;
        std::fs::write(&path, json)?;
        Ok(())
    }

    pub fn threads(&self) -> &[LLMThread] {
        &self.threads
    }

    /// Appends a thread to memory. In-memory sidecars are not flushed to disk here;
    /// call `write_threads_to` at export time.
    pub fn append(&mut self, thread: LLMThread) -> anyhow::Result<()> {
        self.threads.push(thread);
        self.flush()
    }

    /// Replaces an existing thread (matched by id).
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

    /// Writes to the backing file if one exists; no-op for in-memory sidecars.
    fn flush(&self) -> anyhow::Result<()> {
        let Some(ref path) = self.path else {
            return Ok(());
        };
        let file = SidecarFile { threads: self.threads.clone() };
        let json = serde_json::to_string_pretty(&file)?;
        std::fs::write(path, json)?;
        Ok(())
    }
}
