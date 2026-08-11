import { useState, useEffect, type ReactNode } from 'react'
import * as backend from '../lib/backend'
import type { ModelStateEntry, PermissionStatus, ApiKeyStatus, RunningApp } from '../lib/backend'
import { useSettings } from '../hooks/useSettings'
import './Settings.css'

import ModelsSection from '../components/settings/ModelsSection'
import AudioSourcesSection from '../components/settings/AudioSourcesSection'
import PermissionsSection from '../components/settings/PermissionsSection'
import ApiKeysSection from '../components/settings/ApiKeysSection'
import PluginsSection from '../components/settings/PluginsSection'
import type { PluginConfig } from '../plugins/types'
import DisplaySection from '../components/settings/DisplaySection'
import StorageSection from '../components/settings/StorageSection'
import AdvancedSection from '../components/settings/AdvancedSection'

// Shared by both engines (Whisper sets it via whisper.cpp's language param; Apple
// resolves it to a SpeechAnalyzer locale). Kept here since the selector lives in
// the Transcription Service section for both engines.
const LANGUAGES = [
  { value: 'auto', label: 'Auto-detect' },
  { value: 'en', label: 'English' },
  { value: 'es', label: 'Spanish' },
  { value: 'fr', label: 'French' },
  { value: 'de', label: 'German' },
  { value: 'it', label: 'Italian' },
  { value: 'pt', label: 'Portuguese' },
  { value: 'nl', label: 'Dutch' },
  { value: 'pl', label: 'Polish' },
  { value: 'ru', label: 'Russian' },
  { value: 'zh', label: 'Chinese' },
  { value: 'ja', label: 'Japanese' },
  { value: 'ko', label: 'Korean' },
  { value: 'ar', label: 'Arabic' },
  { value: 'hi', label: 'Hindi' },
]

// ── Accordion state (persisted) ─────────────────────────────────────
// Four top-level groups plus the nested Advanced sub-section. Expansion is
// remembered across visits; on a first-ever open only Transcription is open.
type ExpandedState = {
  transcription: boolean
  audioCapture: boolean
  aiPlugins: boolean
  general: boolean
  advanced: boolean
}

const EXPANDED_STORAGE_KEY = 'buddy.settings.expanded'
const DEFAULT_EXPANDED: ExpandedState = {
  transcription: true,
  audioCapture: false,
  aiPlugins: false,
  general: false,
  advanced: false,
}

function loadExpanded(): ExpandedState {
  try {
    const raw = localStorage.getItem(EXPANDED_STORAGE_KEY)
    if (raw) return { ...DEFAULT_EXPANDED, ...JSON.parse(raw) }
  } catch {
    // corrupt or unavailable storage — fall through to defaults
  }
  return DEFAULT_EXPANDED
}

// ── Header primitives ───────────────────────────────────────────────
// One authored chevron shared by group headers and the nested Advanced
// toggle; sized per context in CSS. Never a Unicode glyph.
function Chevron({ open }: { open: boolean }) {
  return (
    <svg
      className={`settings-chevron${open ? ' open' : ''}`}
      viewBox="0 0 7 12"
      fill="none"
      aria-hidden="true"
    >
      <path
        d="M1 1.5 5.5 6 1 10.5"
        stroke="currentColor"
        strokeWidth="1.6"
        strokeLinecap="round"
        strokeLinejoin="round"
      />
    </svg>
  )
}

function GroupHeader({
  title,
  summary,
  open,
  onToggle,
}: {
  title: string
  summary?: string
  open: boolean
  onToggle: () => void
}) {
  return (
    <button type="button" className="settings-group-header" aria-expanded={open} onClick={onToggle}>
      <span className="settings-group-title">{title}</span>
      <div className="settings-flex-gap" />
      {summary && <span className="settings-group-summary">{summary}</span>}
      <Chevron open={open} />
    </button>
  )
}

function SubHead({ children, right }: { children: ReactNode; right?: ReactNode }) {
  return (
    <div className="settings-subhead">
      <span className="settings-subhead-label">{children}</span>
      {right && (
        <>
          <div className="settings-flex-gap" />
          {right}
        </>
      )}
    </div>
  )
}

interface Props {
  onToast: (msg: string) => void
}

export default function Settings({ onToast }: Props) {
  const { settings, refresh, update } = useSettings()
  const [expanded, setExpanded] = useState<ExpandedState>(loadExpanded)
  const [modelStates, setModelStates] = useState<ModelStateEntry[]>([])
  const [runningApps, setRunningApps] = useState<RunningApp[]>([])
  const [search, setSearch] = useState('')
  const [refreshing, setRefreshing] = useState(false)
  const [perms, setPerms] = useState<PermissionStatus | null>(null)
  const [apiKeyStatus, setApiKeyStatus] = useState<ApiKeyStatus>({ anthropic: false, gemini: false, openai: false })
  const [ollamaEndpoint, setOllamaEndpoint] = useState<string | null>(null)
  const [pluginsList, setPluginsList] = useState<PluginConfig[]>([])
  // The Apple engine only exists on macOS 26+; without it there is no engine
  // choice to offer, so the selector is hidden and Whisper stays implicit.
  const [appleAvailable, setAppleAvailable] = useState(false)

  useEffect(() => {
    backend.getModelStates().then(setModelStates)
    backend.listRunningApps().then(setRunningApps)
    backend.checkPermissions().then(setPerms).catch(() => {})
    backend.getApiKeyStatus().then(setApiKeyStatus).catch(() => {})
    backend.getOllamaEndpoint().then(setOllamaEndpoint).catch(() => {})
    backend.getAllPlugins().then(setPluginsList).catch(() => {})
    backend.appleTranscriptionAvailable().then(setAppleAvailable).catch(() => setAppleAvailable(false))
  }, [])

  // Persist expansion so the screen reopens the way the user left it.
  useEffect(() => {
    try {
      localStorage.setItem(EXPANDED_STORAGE_KEY, JSON.stringify(expanded))
    } catch {
      // best-effort
    }
  }, [expanded])

  useEffect(() => {
    const unlistenProgress = backend.onModelProgress(({ model_id, files_done, total, current_file }) => {
      setModelStates(prev =>
        prev.map(m =>
          m.id === model_id
            ? { ...m, state: { status: 'downloading', files_done, total, current: current_file } }
            : m
        )
      )
    })
    const unlistenReady = backend.onModelReady(({ model_id }) => {
      setModelStates(prev =>
        prev.map(m => m.id === model_id ? { ...m, state: { status: 'ready' } } : m)
      )
    })
    const unlistenError = backend.onModelError(({ model_id, message }) => {
      setModelStates(prev =>
        prev.map(m =>
          m.id === model_id ? { ...m, state: { status: 'error', message } } : m
        )
      )
    })
    return () => {
      unlistenProgress.then(u => u())
      unlistenReady.then(u => u())
      unlistenError.then(u => u())
    }
  }, [])

  function toggleSection(key: keyof ExpandedState) {
    setExpanded(e => {
      const next = { ...e, [key]: !e[key] }
      // Re-check permissions whenever the group that surfaces them opens.
      if (key === 'audioCapture' && next.audioCapture) {
        backend.checkPermissions().then(setPerms).catch(() => {})
      }
      return next
    })
  }

  async function handleToggleAllowPreview() {
    if (!settings) return
    try {
      await update({ allow_preview: !settings.allow_preview })
    } catch (e) {
      onToast(String(e))
    }
  }

  async function handleToggleFastResults() {
    if (!settings) return
    try {
      await update({ fast_results: !settings.fast_results })
    } catch (e) {
      onToast(String(e))
    }
  }

  async function handleDownload(modelId: string) {
    setModelStates(prev =>
      prev.map(m => m.id === modelId ? { ...m, state: { status: 'downloading', files_done: 0, total: 0 } } : m)
    )
    try {
      await backend.downloadModel(modelId)
    } catch (e) {
      setModelStates(prev =>
        prev.map(m => m.id === modelId ? { ...m, state: { status: 'needs_download' } } : m)
      )
      onToast(String(e))
    }
  }

  async function handleDelete(modelId: string) {
    try {
      await backend.deleteModel(modelId)
      setModelStates(prev =>
        prev.map(m => m.id === modelId ? { ...m, state: { status: 'needs_download' } } : m)
      )
      onToast('Model deleted.')
    } catch (e) {
      onToast(String(e))
    }
  }

  async function handleSwap(modelId: string) {
    if (!settings) return
    try {
      await backend.swapEngine(modelId)
      await refresh()
    } catch (e) {
      onToast(String(e))
    }
  }

  async function handleSwapPreview(modelId: string) {
    if (!settings) return
    try {
      await backend.swapPreviewEngine(modelId)
      await refresh()
    } catch (e) {
      onToast(String(e))
    }
  }

  async function handleSaveCustom(repo: string, file: string, label: string, params: string, sizeHint: string) {
    if (!repo || !file || !label) {
      onToast('All three fields are required.')
      return
    }
    try {
      await backend.saveCustomWhisper({ repo, file, label, params: params || null, sizeHint: sizeHint || null })
      await refresh()
      setModelStates(await backend.getModelStates())
    } catch (e) {
      onToast(String(e))
      throw e
    }
  }

  async function handleRemoveCustom(modelId: string) {
    try {
      await backend.removeCustomWhisper(modelId)
      await refresh()
      setModelStates(await backend.getModelStates())
      onToast('Custom model removed.')
    } catch (e) {
      onToast(String(e))
    }
  }

  async function handleToggleApp(bundleId: string) {
    if (!settings) return
    const selected = settings.selected_apps.includes(bundleId)
      ? settings.selected_apps.filter(id => id !== bundleId)
      : [...settings.selected_apps, bundleId]
    try {
      await update({ selected_apps: selected })
    } catch (e) {
      onToast(String(e))
    }
  }

  async function handleRefresh() {
    setRefreshing(true)
    try {
      setRunningApps(await backend.listRunningApps())
    } catch (e) {
      onToast(String(e))
    } finally {
      setRefreshing(false)
    }
  }

  async function handleTogglePlugin(pluginId: string) {
    if (!settings) return
    const disabled = settings.disabled_plugins ?? []
    const next = disabled.includes(pluginId)
      ? disabled.filter(id => id !== pluginId)
      : [...disabled, pluginId]
    try {
      await update({ disabled_plugins: next })
    } catch (e) {
      onToast(String(e))
    }
  }

  async function handleSetDefaultPlugin(pluginId: string | null) {
    try {
      await update({ default_plugin_id: pluginId })
    } catch (e) {
      onToast(String(e))
    }
  }

  async function handleOpenSystemSettings(section: string) {
    try {
      await backend.openSystemSettings(section)
    } catch {
      // best-effort
    }
  }

  async function handleToggleKeychain() {
    if (!settings) return
    const enable = !settings.use_keychain
    try {
      await backend.toggleKeychainStorage(enable)
      await refresh()
    } catch (e) {
      onToast(String(e))
    }
  }

  const engine = settings?.transcription_engine ?? 'Whisper'
  const language = settings?.transcription_language ?? 'en'
  const readyModels = modelStates.filter(m => m.state.status === 'ready')
  const selectedCount = settings?.selected_apps.length ?? 0
  const captureSummary = selectedCount === 0 ? 'None selected' : `${selectedCount} app${selectedCount > 1 ? 's' : ''}`

  // ── Live group summaries (visible while a group is collapsed) ──────
  const confirmedDisplay = readyModels.find(m => m.id === settings?.confirmed_model)?.display
  const transcriptionSummary = engine === 'Apple' ? 'Apple Speech' : (confirmedDisplay ?? 'No model')

  const permsSummary =
    perms === null ? null : perms.microphone && perms.screen_recording ? 'Permissions OK' : 'Check permissions'
  const audioSummary = permsSummary ? `${captureSummary} · ${permsSummary}` : captureSummary

  const keysSet = [apiKeyStatus.anthropic, apiKeyStatus.gemini, apiKeyStatus.openai].filter(Boolean).length
  const totalPlugins = pluginsList.length
  const enabledPlugins = pluginsList.filter(p => !(settings?.disabled_plugins ?? []).includes(p.id)).length
  const aiSummary =
    keysSet === 0 && totalPlugins === 0
      ? 'Not configured'
      : `${keysSet} key${keysSet === 1 ? '' : 's'} · ${enabledPlugins}/${totalPlugins} plugins`

  const layoutName = (settings?.transcript_variant ?? 'toolbar') === 'minimal' ? 'Minimal' : 'Toolbar'
  const generalSummary = `${layoutName} · Auto-export ${settings?.auto_export ? 'on' : 'off'}`

  return (
    <div className="settings-screen">
      <div className="settings-inner">

        {/* ── Transcription ────────────────────────────────────────── */}
        <section className="settings-group">
          <GroupHeader
            title="Transcription"
            summary={transcriptionSummary}
            open={expanded.transcription}
            onToggle={() => toggleSection('transcription')}
          />
          {expanded.transcription && (
            <div className="settings-group-body anim">
              {appleAvailable && (
                <div className="settings-card storage-row">
                  <div className="settings-row-stack">
                    <span className="storage-label">Engine</span>
                    <span className="ai-row-sub">Whisper (portable) or Apple on-device speech (macOS 26+)</span>
                  </div>
                  <div className="settings-flex-gap" />
                  <select
                    className="storage-select"
                    value={engine}
                    onChange={e => { void update({ transcription_engine: e.target.value as 'Whisper' | 'Apple' }) }}
                  >
                    <option value="Whisper">Whisper</option>
                    <option value="Apple">Apple</option>
                  </select>
                </div>
              )}

              <div className="settings-card storage-row">
                <div className="settings-row-stack">
                  <span className="storage-label">Language</span>
                  <span className="ai-row-sub">Transcription language</span>
                </div>
                <div className="settings-flex-gap" />
                <select
                  className="storage-select"
                  value={language}
                  onChange={e => { void update({ transcription_language: e.target.value }) }}
                >
                  {LANGUAGES.map(l => (
                    <option key={l.value} value={l.value}>{l.label}</option>
                  ))}
                </select>
              </div>

              {/* Whisper-only: Apple's SpeechAnalyzer needs no downloadable model
                  and does its own endpointing. */}
              {engine === 'Whisper' && (
                <>
                  <SubHead>Models</SubHead>
                  <ModelsSection
                    modelStates={modelStates}
                    confirmedModel={settings?.confirmed_model ?? ''}
                    previewModel={settings?.preview_model ?? 'moonshine-tiny'}
                    allowPreview={settings?.allow_preview ?? false}
                    onDownload={handleDownload}
                    onDelete={handleDelete}
                    onRemoveCustom={handleRemoveCustom}
                    onSaveCustom={handleSaveCustom}
                    onToast={onToast}
                  />

                  <SubHead>Active model</SubHead>
                  <div className="settings-card">
                    <div className="storage-row">
                      <span className="storage-label">Model</span>
                      <div className="settings-flex-gap" />
                      <select
                        className="storage-select"
                        value={settings?.confirmed_model ?? ''}
                        onChange={e => handleSwap(e.target.value)}
                        disabled={readyModels.length === 0}
                      >
                        {readyModels.length === 0 && <option value="">No models installed</option>}
                        {readyModels.map(m => (
                          <option key={m.id} value={m.id}>{m.display}</option>
                        ))}
                      </select>
                    </div>
                  </div>
                </>
              )}

              {/* Preview applies to both engines: Whisper swaps in a small preview
                  model, Apple emits volatile (partial) results. */}
              <SubHead>Preview</SubHead>
              <div className="settings-card storage-row">
                <span className="storage-label">Allow preview</span>
                <div className="settings-flex-gap" />
                <button
                  className={`toggle-switch${settings?.allow_preview ? ' toggle-switch--on' : ''}`}
                  role="switch"
                  aria-checked={settings?.allow_preview ?? false}
                  aria-label="Allow preview"
                  onClick={handleToggleAllowPreview}
                />
              </div>
              {settings?.allow_preview && engine === 'Whisper' && (
                <div className="settings-card storage-row">
                  <span className="storage-label">Preview model</span>
                  <div className="settings-flex-gap" />
                  <select
                    className="storage-select"
                    value={settings?.preview_model ?? ''}
                    onChange={e => handleSwapPreview(e.target.value)}
                    disabled={readyModels.length === 0}
                  >
                    {readyModels.length === 0 && <option value="">No models installed</option>}
                    {readyModels.map(m => (
                      <option key={m.id} value={m.id}>{m.display}</option>
                    ))}
                  </select>
                </div>
              )}

              {/* Apple-only: bias SpeechTranscriber toward responsiveness. */}
              {engine === 'Apple' && (
                <div className="settings-card storage-row">
                  <div className="settings-row-stack">
                    <span className="storage-label">Fast results</span>
                    <span className="ai-row-sub">Lower latency, slightly less accurate finals</span>
                  </div>
                  <div className="settings-flex-gap" />
                  <button
                    className={`toggle-switch${settings?.fast_results ? ' toggle-switch--on' : ''}`}
                    role="switch"
                    aria-checked={settings?.fast_results ?? false}
                    aria-label="Fast results"
                    onClick={handleToggleFastResults}
                  />
                </div>
              )}

              {/* Advanced tuning for the active engine (VAD knobs for Whisper,
                  confidence gate + glossary for Apple). */}
              <button
                type="button"
                className="settings-subhead settings-subhead--button"
                aria-expanded={expanded.advanced}
                onClick={() => toggleSection('advanced')}
              >
                <span className="settings-subhead-label">Advanced</span>
                <div className="settings-flex-gap" />
                <Chevron open={expanded.advanced} />
              </button>
              {expanded.advanced && <AdvancedSection />}
            </div>
          )}
        </section>

        {/* ── Audio & Capture ──────────────────────────────────────── */}
        <section className="settings-group">
          <GroupHeader
            title="Audio & Capture"
            summary={audioSummary}
            open={expanded.audioCapture}
            onToggle={() => toggleSection('audioCapture')}
          />
          {expanded.audioCapture && (
            <div className="settings-group-body anim">
              <SubHead>Capture system audio</SubHead>
              <AudioSourcesSection
                runningApps={runningApps}
                selectedApps={settings?.selected_apps ?? []}
                search={search}
                refreshing={refreshing}
                onToggleApp={handleToggleApp}
                onSearch={setSearch}
                onRefresh={handleRefresh}
              />

              <SubHead>Permissions</SubHead>
              <PermissionsSection perms={perms} onOpenSystemSettings={handleOpenSystemSettings} />
            </div>
          )}
        </section>

        {/* ── AI & Plugins ─────────────────────────────────────────── */}
        <section className="settings-group">
          <GroupHeader
            title="AI & Plugins"
            summary={aiSummary}
            open={expanded.aiPlugins}
            onToggle={() => toggleSection('aiPlugins')}
          />
          {expanded.aiPlugins && (
            <div className="settings-group-body anim">
              <SubHead>Provider keys</SubHead>
              <ApiKeysSection
                status={apiKeyStatus}
                ollamaEndpoint={ollamaEndpoint}
                useKeychain={settings?.use_keychain ?? false}
                onToast={onToast}
                onStatusChange={(provider, isSet) =>
                  setApiKeyStatus(prev => ({ ...prev, [provider]: isSet }))
                }
                onOllamaEndpointChange={setOllamaEndpoint}
                onToggleKeychain={handleToggleKeychain}
              />

              <SubHead>Plugins</SubHead>
              <PluginsSection
                plugins={pluginsList}
                disabledPlugins={settings?.disabled_plugins ?? []}
                defaultPluginId={settings?.default_plugin_id ?? null}
                onPluginsChange={setPluginsList}
                onToggle={handleTogglePlugin}
                onSetDefault={handleSetDefaultPlugin}
                onToast={onToast}
              />
            </div>
          )}
        </section>

        {/* ── General ──────────────────────────────────────────────── */}
        <section className="settings-group">
          <GroupHeader
            title="General"
            summary={generalSummary}
            open={expanded.general}
            onToggle={() => toggleSection('general')}
          />
          {expanded.general && (
            <div className="settings-group-body anim">
              <SubHead>Appearance</SubHead>
              <DisplaySection />

              <SubHead>Transcript storage</SubHead>
              <StorageSection onToast={onToast} />
            </div>
          )}
        </section>

      </div>
    </div>
  )
}
