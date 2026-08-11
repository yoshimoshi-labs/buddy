// Shared payload / argument types for the backend adapter.
// These mirror backend wire types; keep in sync with src-tauri/src/.

export interface SettingsData {
  selected_apps: string[]
  confirmed_model: string
  preview_model: string
  allow_preview: boolean
  onboarding_complete: boolean
  custom_models: unknown[]
  plugin_render: string
  auto_export: boolean
  default_plugin_id: string | null
  allow_editing: boolean
  transcript_variant: 'toolbar' | 'minimal'
  /** Collapse the speaker pill on consecutive same-speaker lines so a run reads
   * as one voice. Optional/forward-compatible: the backend may not yet persist
   * it, in which case the frontend default applies. */
  collapse_speaker_runs?: boolean
  disabled_plugins: string[]
  use_keychain: boolean
  mic_label: string
  system_label: string
  speech_threshold: number
  silence_endpoint_ms: number
  no_speech_thold: number
  transcription_language: string
  transcription_engine: TranscriptionEngine
  fast_results: boolean
  apple_min_confidence: number
  transcription_glossary: string[]
}

export type TranscriptionEngine = 'Whisper' | 'Apple'

export interface ModelUiState {
  status: 'ready' | 'needs_download' | 'downloading' | 'error'
  files_done?: number
  total?: number
  current?: string
  message?: string
}

export interface ModelStateEntry {
  id: string
  display: string
  params: string | null
  size_hint: string
  source: 'builtin' | 'custom'
  state: ModelUiState
}

export interface PermissionStatus {
  microphone: boolean
  screen_recording: boolean
}

export interface ApiKeyStatus {
  anthropic: boolean
  gemini: boolean
  openai: boolean
}

export interface RunningApp {
  bundle_id: string
  name: string
}

export interface ModelProgress {
  model_id: string
  files_done: number
  total: number
  current_file: string
}

export interface SaveCustomWhisperArgs {
  [key: string]: unknown
  repo: string
  file: string
  label: string
  params: string | null
  sizeHint: string | null
}

export interface InvokePluginArgs {
  [key: string]: unknown
  pluginId: string
  selection: { item_ids: string[]; text: string }
  anchor: string | null
  customPrompt: string | null
}
