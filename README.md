# Buddy

A macOS app that transcribes your conversations in real time entirely on your device, and if enabled, lets AI act on what was said.

<p align="center">
  <img src="documentation/screens/main-transcript-page-dark.png" width="640" alt="Buddy transcript view (dark)" />
</p>

---

## What it does

Buddy listens to your microphone and your system audio simultaneously and produces a live, labeled transcript. Every word is processed locally using [Whisper](https://github.com/ggerganov/whisper.cpp) — nothing is sent out to transcribe.

Once words are on screen you can hand them off to an AI: summarize the last five minutes, extract action items, draft a reply, or anything else a plugin is wired up to do.

<p align="center">
  <img src="documentation/screens/main-transcript-page-light.png" width="640" alt="Buddy transcript view (light)" />
</p>

---

## Three things that make it different

### 1. Completely local transcription

Speech never leaves your machine. Whisper runs on-device via Metal, so transcription is fast and private regardless of network conditions. You pick the model that fits your hardware — from the 75 MB Tiny to the 809 MB Large v3 Turbo — and swap between them at any time.

<p align="center">
  <img src="documentation/screens/settings-page-1.png" width="640" alt="Model settings" />
</p>

Custom GGML Whisper models from any HuggingFace repo can be added from the same screen.

### 2. Your choice of AI or No AI

Buddy doesn't pick a provider for you. Plugins can call Claude, Gemini, OpenAI, or a local Ollama instance — you configure which keys to use and nothing is shared between providers. The built-in plugins already cover the common cases: summarize, assist, extract action items, and Q&A in each provider's flavor.

**Ollama** runs entirely on your machine alongside Whisper, so a full transcribe-and-analyze workflow can work with zero internet dependency. Point Buddy at your Ollama endpoint (default `http://localhost:11434`) and any model you have pulled is immediately available to plugins.

<p align="center">
  <img src="documentation/screens/settings-page-3.png" width="640" alt="AI / LLM and plugin settings" />
</p>

### 3. Plugins you write yourself

Every action button in the transcript view is a plugin. The built-ins are a starting point — you can edit them or add new ones entirely.

A plugin receives the transcript text and returns whatever you want rendered back in the UI. That could be a bullet-point summary, a drafted email, a list of follow-ups, a translated excerpt, or a call to an internal API. You pick the provider, write the prompt, and Buddy handles the rest — no build step, no separate process. Plugins can be enabled, disabled, reordered, or deleted from settings at any time.

---

## Controls

- **Which apps to capture** — choose any running GUI app as a system audio source; Buddy captures only those

<p align="center">
  <img src="documentation/screens/settings-page-2.png" width="640" alt="Audio capture and advanced settings" />
</p>

- **Transcription tuning** — language, speech sensitivity, pause detection, no-speech threshold
- **Preview model** — enable a second, faster model for a low-latency first pass while the primary model catches up

---

## Requirements

- macOS (Apple Silicon recommended for Metal acceleration)
- Microphone permission
- Screen recording permission (for system audio capture)

---
## Develop and Install

### Run in development

```sh
# install frontend deps once
npm --prefix frontend install

# start with hot-reload
cargo tauri dev
```

### Build a release DMG

```sh
cargo tauri build
# → src-tauri/target/release/bundle/dmg/Buddy_*.dmg
```

---


## Architecture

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

For a full breakdown of modules, services, and the IPC boundary, see [documentation/architecture.md](documentation/architecture.md).

---

## Built with

Buddy is built in **Rust** with a **Tauri 2** shell and a React frontend. The transcription core uses [whisper-rs](https://github.com/tazz4843/whisper-rs) (Metal-accelerated) and [ONNX Runtime](https://onnxruntime.ai/) for Moonshine.