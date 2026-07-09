# Architecture

Buddy is a native macOS app built with **Tauri 2**. The core library is pure Rust (`buddy` crate); the desktop shell is a thin Tauri wrapper (`buddy-tauri`); the UI is React/TypeScript served by Vite.

---

## Layer overview

```
┌─────────────────────────────────────────────────────────┐
│  Frontend  (React + TypeScript)                         │
│  Transcript · Settings · Sessions · Onboarding          │
└────────────────────────┬────────────────────────────────┘
                         │  Tauri IPC  (invoke / listen)
┌────────────────────────▼────────────────────────────────┐
│  Commands  (src-tauri/src/commands/)                    │
│  recording · models · plugins · session · system        │
└────────────────────────┬────────────────────────────────┘
                         │
┌────────────────────────▼────────────────────────────────┐
│  Service layer  (src/services/)                         │
│  RecordingService · SessionService · ModelService       │
│  PluginService · PluginRunner · SettingsService         │
└────────────────────────┬────────────────────────────────┘
                         │
┌────────────────────────▼────────────────────────────────┐
│  Core library  (src/)                                   │
│  AudioPipeline · Engines · Plugins · Store · Models     │
└─────────────────────────────────────────────────────────┘
```

---

## Data-flow diagram

```mermaid
flowchart TD
    MIC["Microphone\n(cpal)"]
    SYS["System audio\n(buddy-sck-helper)"]
    VAD["VAD + Segmenter\n(Silero)"]
    PIPE["AudioPipeline"]
    PREV["Preview engine\n(Moonshine ONNX)"]
    CONF["Confirmed engine\n(Whisper GGML / Metal)"]
    SESSION["SessionService\n(single writer)"]
    STORE["SessionStore\n(journal + snapshot)"]
    SINK["EventSink → Tauri emit"]
    FE["Frontend\nsession-event stream"]

    MIC --> PIPE
    SYS --> PIPE
    PIPE --> VAD
    VAD -->|utterance chunks| PREV
    VAD -->|utterance chunks| CONF
    PREV -->|provisional entries| SESSION
    CONF -->|confirmed entries| SESSION
    SESSION --> STORE
    SESSION --> SINK
    SINK --> FE

    subgraph Model management
        HF["HuggingFace Hub\n(hf-hub)"]
        CACHE["Local model cache"]
        MREG["ModelService\n(registry + download)"]
        HF --> CACHE
        MREG --> CACHE
        CACHE -->|load| CONF
        CACHE -->|load| PREV
    end

    subgraph Plugin execution
        FE2["Frontend\n(invoke plugin)"]
        PR["PluginRunner"]
        TMPL["Template expansion"]
        LLM["LLMProvider\n(Anthropic · Gemini · OpenAI · Ollama)"]
        FE2 --> PR
        PR --> TMPL
        TMPL --> LLM
        LLM -->|streaming deltas| SESSION
    end
```

---

## Key modules

### Audio pipeline (`src/audio/`)

| File | Responsibility |
|---|---|
| `mic.rs` | cpal ring-buffer capture |
| `system.rs` | spawns `buddy-sck-helper`, reads its PCM output |
| `supervisor.rs` | restarts the system-audio helper if it crashes |
| `segmenter.rs` | VAD → utterance boundary detection |
| `pipeline.rs` | wires mic + system into preview/confirmed workers |

Two parallel workers share all utterance chunks. The **preview worker** transcribes quickly (Moonshine) and emits provisional entries; the **confirmed worker** transcribes at full quality (Whisper) and replaces them. A stale-drop step discards previews whose utterance has already been confirmed.

### Engines (`src/engine/`)

| Engine | Model format | Acceleration |
|---|---|---|
| `whisper.rs` | GGML `.bin` via whisper-rs | Metal (Apple Silicon) |
| `moonshine.rs` | ONNX via ONNX Runtime | CPU / CoreML |

Both implement `TranscriptionEngine` — a single `transcribe(&[f32]) → String` method. The pipeline never knows which engine it is talking to.

### Service layer (`src/services/`)

`App` is a plain struct of service handles — no god mutex. Each service owns its own locks and threads.

| Service | What it owns |
|---|---|
| `RecordingService` | pipeline thread; translates start/pause/stop commands |
| `SessionService` | session aggregate; single-writer, journals every mutation |
| `ModelService` | model registry, download progress, engine hot-swap |
| `PluginService` | reads/writes `plugins.json`; provides ordered plugin list |
| `PluginRunner` | spawns async tasks for each plugin invocation; streams deltas back |
| `SettingsService` | loads/saves `settings.toml`; migrates legacy fields |

### Plugins (`src/plugins/`)

A plugin is a record in `plugins.json`: an id, a name, a provider (`anthropic` / `gemini` / `openai` / `ollama`), a model string, and a prompt template with `{{selection}}` and `{{prompt}}` placeholders.

`PluginRunner` expands the template, picks the right `LLMProvider`, streams the response as `session-event` deltas, and upserts the result into the session as an `LLMThread` item.

### Session & storage (`src/session.rs`, `src/store.rs`)

The session is an event-sourced aggregate: all changes go through `SessionService::apply(Mutation)`. Every mutation is appended to a per-session `journal.jsonl` before it is applied, so a crash mid-session can be replayed on next launch. On clean shutdown the journal is compacted into `session.json`.

---

## IPC boundary

The frontend talks to the backend exclusively via Tauri `invoke` calls and a single `session-event` event stream. All live updates (new transcript entries, model download progress, plugin streaming) arrive through that one stream — the frontend never polls.

```
Frontend                          Backend
   │                                 │
   │── invoke("start_recording") ───▶│
   │                                 │
   │◀─ session-event (upsert) ───────│  new transcript lines
   │◀─ session-event (llm_delta) ────│  streaming plugin output
   │◀─ model-progress ───────────────│  download %
```

---

## External dependencies

| Dependency | Purpose |
|---|---|
| `whisper-rs` | Whisper GGML inference (Metal) |
| `ort` (ONNX Runtime) | Moonshine inference |
| `voice_activity_detector` | Silero VAD for utterance segmentation |
| `hf-hub` | HuggingFace model downloads and cache |
| `cpal` | Cross-platform audio input |
| `buddy-sck-helper` | Swift helper that taps system audio via ScreenCaptureKit |
| `tauri 2` | Native window, IPC bridge, macOS entitlements |
| `confy` | TOML settings persistence |
| `keyring` | OS keychain for API keys |
