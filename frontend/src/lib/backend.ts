// Single IPC adapter — the only file that imports @tauri-apps/api.
//
// Error policy: functions are transparent (promises reject with the raw Tauri
// error). Fire-and-forget call-sites handle errors with .catch(); call-sites
// that surface errors to users use try/catch + onToast(String(e)).

import { invoke } from '@tauri-apps/api/core'
import { listen, type UnlistenFn } from '@tauri-apps/api/event'
import { open, confirm } from '@tauri-apps/plugin-dialog'
import type { PluginConfig } from '../plugins/types'
import type {
  SessionEvent,
  SessionSnapshot,
  SessionMeta,
  FileJobDto,
  FolderWatchDto,
  WatchRuleDto,
} from '../session/types'
import type {
  SettingsData,
  ModelStateEntry,
  PermissionStatus,
  ApiKeyStatus,
  RunningApp,
  ModelProgress,
  SaveCustomWhisperArgs,
  InvokePluginArgs,
} from './backend.types'

// Re-export types so consumers can import from one place.
export type {
  SettingsData,
  ModelStateEntry,
  ModelUiState,
  PermissionStatus,
  ApiKeyStatus,
  RunningApp,
  ModelProgress,
  SaveCustomWhisperArgs,
  InvokePluginArgs,
} from './backend.types'

// ── Recording ──────────────────────────────────────────────────────────────

export const startRecording = () => invoke<void>('start_recording')
export const stopRecording = () => invoke<string | null>('stop_recording')
export const pauseRecording = () => invoke<void>('pause_recording')
export const resumeRecording = () => invoke<void>('resume_recording')
export const resetTranscript = () => invoke<void>('reset_transcript')

// ── Transcript items ───────────────────────────────────────────────────────

export const addNoteItem = (after: string | null, text = '') =>
  invoke<string>('add_note_item', { after, text })
export const updateItem = (id: string, text: string) =>
  invoke<void>('update_item', { id, text })
export const deleteItem = (id: string) => invoke<void>('delete_item', { id })
export const moveItem = (id: string, after: string | null) =>
  invoke<void>('move_item', { id, after })

// ── Session ────────────────────────────────────────────────────────────────

export const getSession = () =>
  invoke<{ session: SessionSnapshot; recovered_count: number }>('get_session')
export const loadSession = (id: string) => invoke<SessionSnapshot>('load_session', { id })
export const listSessions = () => invoke<SessionMeta[]>('list_sessions')
export const renameSession = (id: string, title: string) =>
  invoke<void>('rename_session', { id, title })
export const deleteSession = (id: string) => invoke<void>('delete_session', { id })
export const restoreSession = (id: string) => invoke<void>('restore_session', { id })
export const exportSession = (id: string) =>
  invoke<string | null>('export_session', { id })
export const exportTranscript = () => invoke<string | null>('export_transcript')

// ── File transcription ───────────────────────────────────────────────────────

export const startFileBatch = (
  files: string[],
  folders: string[],
  outputDir: string,
  format: 'txt' | 'md',
  extensions: string[],
) => invoke<FileJobDto[]>('start_file_batch', { files, folders, outputDir, format, extensions })

/** Recursively list transcribable media under `folder` matching `extensions`
 * (empty = every supported type). Backs the composer's per-folder match count. */
export const scanMediaFolder = (folder: string, extensions: string[]) =>
  invoke<string[]>('scan_media_folder', { folder, extensions })
export const cancelFileJob = (index: number) =>
  invoke<void>('cancel_file_job', { index })
export const cancelFileBatch = () => invoke<void>('cancel_file_batch')
export const fileBatchStatus = () => invoke<FileJobDto[]>('file_batch_status')
export const clearFileJobs = () => invoke<void>('clear_file_jobs')

/** Native multi-select open dialog filtered to supported audio files. Returns
 * absolute paths (empty if the user cancelled). */
export async function pickWavFiles(): Promise<string[]> {
  const result = await open({
    multiple: true,
    filters: [{ name: 'Audio', extensions: ['wav', 'mp3', 'm4a'] }],
  })
  if (result === null) return []
  return Array.isArray(result) ? result : [result]
}

/** Native macOS confirmation sheet for an irreversible action. Resolves true
 * when the user chooses the destructive button. */
export function confirmDestructive(message: string, okLabel: string): Promise<boolean> {
  return confirm(message, { title: 'Buddy', kind: 'warning', okLabel, cancelLabel: 'Cancel' })
}

/** Native folder picker for the export output directory (`null` if cancelled). */
export async function pickOutputDir(): Promise<string | null> {
  const result = await open({ directory: true, multiple: false })
  if (result === null) return null
  return Array.isArray(result) ? (result[0] ?? null) : result
}

/** Native folder picker for a watched directory (`null` if cancelled). */
export const pickFolder = pickOutputDir

// ── Folder watch ─────────────────────────────────────────────────────────────

export const getFolderWatch = () => invoke<FolderWatchDto>('get_folder_watch')
export const addWatchRule = (input: string, output: string, format: 'txt' | 'md') =>
  invoke<WatchRuleDto>('add_watch_rule', { input, output, format })
export const updateWatchRule = (
  id: string,
  patch: { name?: string; input?: string; output?: string; format?: 'txt' | 'md' },
) => invoke<WatchRuleDto>('update_watch_rule', { id, ...patch })
export const setWatchRuleEnabled = (id: string, enabled: boolean) =>
  invoke<WatchRuleDto>('set_watch_rule_enabled', { id, enabled })
export const deleteWatchRule = (id: string) =>
  invoke<void>('delete_watch_rule', { id })

// ── Settings ───────────────────────────────────────────────────────────────

export const getSettings = () => invoke<SettingsData>('get_settings')
export const saveSettings = (newSettings: SettingsData) =>
  invoke<void>('save_settings', { newSettings })
export const toggleKeychainStorage = (enable: boolean) =>
  invoke<void>('toggle_keychain_storage', { enable })

// ── Models ─────────────────────────────────────────────────────────────────

export const getModelStates = () => invoke<ModelStateEntry[]>('get_model_states')
export const downloadModel = (modelId: string) =>
  invoke<void>('download_model', { modelId })
export const deleteModel = (modelId: string) =>
  invoke<void>('delete_model', { modelId })
export const swapEngine = (modelId: string) => invoke<void>('swap_engine', { modelId })
export const swapPreviewEngine = (modelId: string) =>
  invoke<void>('swap_preview_engine', { modelId })
export const saveCustomWhisper = (args: SaveCustomWhisperArgs) =>
  invoke<void>('save_custom_whisper', args)
export const removeCustomWhisper = (modelId: string) =>
  invoke<void>('remove_custom_whisper', { modelId })

// ── API keys / providers ───────────────────────────────────────────────────

export const getApiKeyStatus = () => invoke<ApiKeyStatus>('get_api_key_status')
export const setApiKey = (provider: string, key: string | null) =>
  invoke<void>('set_api_key', { provider, key })
export const getOllamaEndpoint = () => invoke<string | null>('get_ollama_endpoint')
export const setOllamaEndpoint = (endpoint: string | null) =>
  invoke<void>('set_ollama_endpoint', { endpoint })

// ── Plugins ────────────────────────────────────────────────────────────────

export const getPlugins = () => invoke<PluginConfig[]>('get_plugins')
export const getAllPlugins = () => invoke<PluginConfig[]>('get_all_plugins')
export const savePlugin = (plugin: PluginConfig) =>
  invoke<void>('save_plugin', { plugin })
export const deletePlugin = (pluginId: string) =>
  invoke<void>('delete_plugin', { pluginId })
export const invokePlugin = (args: InvokePluginArgs) =>
  invoke<void>('invoke_plugin', args)
export const rerunPlugin = (threadId: string) =>
  invoke<void>('rerun_plugin', { threadId })
export const deleteThread = (threadId: string) =>
  invoke<void>('delete_thread', { threadId })

// ── System ─────────────────────────────────────────────────────────────────

export const checkPermissions = () => invoke<PermissionStatus>('check_permissions')
export const appleTranscriptionAvailable = () =>
  invoke<boolean>('apple_transcription_available')
export const listRunningApps = () => invoke<RunningApp[]>('list_running_apps')
export const openSystemSettings = (section: string) =>
  invoke<void>('open_system_settings', { section })

// ── Event subscriptions ────────────────────────────────────────────────────

export function onSessionEvent(cb: (e: SessionEvent) => void): Promise<UnlistenFn> {
  return listen<SessionEvent>('session-event', ({ payload }) => cb(payload))
}

export function onModelProgress(cb: (p: ModelProgress) => void): Promise<UnlistenFn> {
  return listen<ModelProgress>('model-progress', ({ payload }) => cb(payload))
}

export function onModelReady(cb: (p: { model_id: string }) => void): Promise<UnlistenFn> {
  return listen<{ model_id: string }>('model-ready', ({ payload }) => cb(payload))
}

export function onModelError(
  cb: (p: { model_id: string; message: string }) => void,
): Promise<UnlistenFn> {
  return listen<{ model_id: string; message: string }>('model-error', ({ payload }) => cb(payload))
}
