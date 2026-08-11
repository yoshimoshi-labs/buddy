import { useState, useEffect } from 'react'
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

interface Props {
  onToast: (msg: string) => void
}

export default function Settings({ onToast }: Props) {
  const { settings, refresh, update } = useSettings()
  const [expanded, setExpanded] = useState({
    transcriptionService: false,
    capture: false,
    permissions: false,
    appearance: false,
    storage: false,
    ai: false,
    plugins: false,
    advanced: false,
  })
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

  function toggleSection(key: keyof typeof expanded) {
    setExpanded(e => {
      const next = { ...e, [key]: !e[key] }
      if (key === 'permissions' && next.permissions) {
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

  return (
    <div className="settings-screen">
      <div className="settings-inner">

        {/* ── Transcription Service ────────────────────────────────── */}
        <section className="settings-section">
          <div className="settings-section-header" onClick={() => toggleSection('transcriptionService')}>
            <span className="settings-section-label">Transcription Service</span>
            <div className="settings-flex-gap" />
            <span className={`settings-chevron${expanded.transcriptionService ? ' open' : ''}`}>▶</span>
          </div>
          {expanded.transcriptionService && (
            <>
              {appleAvailable && (
                <div className="settings-card storage-row">
                  <div style={{ display: 'flex', flexDirection: 'column', gap: 2 }}>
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
                <div style={{ display: 'flex', flexDirection: 'column', gap: 2 }}>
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
                  <div className="settings-section-header" style={{ cursor: 'default' }}>
                    <span className="settings-section-label">Models</span>
                  </div>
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
                  <div className="settings-section-header" style={{ cursor: 'default' }}>
                    <span className="settings-section-label">Transcription model</span>
                  </div>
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
              <div className="settings-section-header" style={{ cursor: 'default' }}>
                <span className="settings-section-label">Allow Preview</span>
                <div className="settings-flex-gap" />
                <button
                  className={`toggle-switch${settings?.allow_preview ? ' toggle-switch--on' : ''}`}
                  onClick={handleToggleAllowPreview}
                />
              </div>
              {settings?.allow_preview && engine === 'Whisper' && (
                <div className="settings-card anim">
                  <div className="storage-row">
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
                </div>
              )}

              {/* Apple-only: bias SpeechTranscriber toward responsiveness. */}
              {engine === 'Apple' && (
                <div className="settings-section-header" style={{ cursor: 'default' }}>
                  <div style={{ display: 'flex', flexDirection: 'column', gap: 2 }}>
                    <span className="settings-section-label">Fast results</span>
                    <span className="ai-row-sub">Lower latency, slightly less accurate finals</span>
                  </div>
                  <div className="settings-flex-gap" />
                  <button
                    className={`toggle-switch${settings?.fast_results ? ' toggle-switch--on' : ''}`}
                    onClick={handleToggleFastResults}
                  />
                </div>
              )}

              {/* Advanced tuning for the active engine (VAD knobs for Whisper,
                  confidence gate + glossary for Apple). */}
              <div
                className="settings-section-header"
                onClick={() => toggleSection('advanced')}
              >
                <span className="settings-section-label">Advanced</span>
                <div className="settings-flex-gap" />
                <span className={`settings-chevron${expanded.advanced ? ' open' : ''}`}>▶</span>
              </div>
              {expanded.advanced && (
                <AdvancedSection />
              )}
            </>
          )}
        </section>

        {/* ── Capture System Audio From ────────────────────────────── */}
        <section className="settings-section">
          <div className="settings-section-header" onClick={() => toggleSection('capture')}>
            <span className="settings-section-label">Capture System Audio From</span>
            <span className="settings-section-summary">{captureSummary}</span>
            <div className="settings-flex-gap" />
            <span className={`settings-chevron${expanded.capture ? ' open' : ''}`}>▶</span>
          </div>
          {expanded.capture && (
            <AudioSourcesSection
              runningApps={runningApps}
              selectedApps={settings?.selected_apps ?? []}
              search={search}
              refreshing={refreshing}
              onToggleApp={handleToggleApp}
              onSearch={setSearch}
              onRefresh={handleRefresh}
            />
          )}
        </section>

        {/* ── Permissions ──────────────────────────────────────────── */}
        <section className="settings-section">
          <div className="settings-section-header" onClick={() => toggleSection('permissions')}>
            <span className="settings-section-label">Permissions</span>
            <div className="settings-flex-gap" />
            <span className={`settings-chevron${expanded.permissions ? ' open' : ''}`}>▶</span>
          </div>
          {expanded.permissions && (
            <PermissionsSection perms={perms} onOpenSystemSettings={handleOpenSystemSettings} />
          )}
        </section>

        {/* ── Appearance ──────────────────────────────────────────── */}
        <section className="settings-section">
          <div className="settings-section-header" onClick={() => toggleSection('appearance')}>
            <span className="settings-section-label">Appearance</span>
            <div className="settings-flex-gap" />
            <span className={`settings-chevron${expanded.appearance ? ' open' : ''}`}>▶</span>
          </div>
          {expanded.appearance && (
            <DisplaySection />
          )}
        </section>

        {/* ── Transcript Storage ───────────────────────────────────── */}
        <section className="settings-section">
          <div className="settings-section-header" onClick={() => toggleSection('storage')}>
            <span className="settings-section-label">Transcript Storage</span>
            <div className="settings-flex-gap" />
            <span className={`settings-chevron${expanded.storage ? ' open' : ''}`}>▶</span>
          </div>
          {expanded.storage && (
            <StorageSection onToast={onToast} />
          )}
        </section>

        {/* ── AI / LLM ────────────────────────────────────────────── */}
        <section className="settings-section">
          <div className="settings-section-header" onClick={() => toggleSection('ai')}>
            <span className="settings-section-label">AI / LLM</span>
            <div className="settings-flex-gap" />
            <span className={`settings-chevron${expanded.ai ? ' open' : ''}`}>▶</span>
          </div>
          {expanded.ai && (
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
          )}
        </section>

        {/* ── Plugins ─────────────────────────────────────────────── */}
        <section className="settings-section">
          <div className="settings-section-header" onClick={() => toggleSection('plugins')}>
            <span className="settings-section-label">Plugins</span>
            <span className="settings-section-summary">
              {pluginsList.length > 0
                ? `${pluginsList.filter(p => !(settings?.disabled_plugins ?? []).includes(p.id)).length}/${pluginsList.length} enabled`
                : 'None'}
            </span>
            <div className="settings-flex-gap" />
            <span className={`settings-chevron${expanded.plugins ? ' open' : ''}`}>▶</span>
          </div>
          {expanded.plugins && (
            <PluginsSection
              plugins={pluginsList}
              disabledPlugins={settings?.disabled_plugins ?? []}
              defaultPluginId={settings?.default_plugin_id ?? null}
              onPluginsChange={setPluginsList}
              onToggle={handleTogglePlugin}
              onSetDefault={handleSetDefaultPlugin}
              onToast={onToast}
            />
          )}
        </section>

      </div>
    </div>
  )
}
