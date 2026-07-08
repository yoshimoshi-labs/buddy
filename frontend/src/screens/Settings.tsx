import { useState, useEffect } from 'react'
import { invoke } from '@tauri-apps/api/core'
import { listen } from '@tauri-apps/api/event'
import './Settings.css'

import ModelsSection from '../components/settings/ModelsSection'
import type { ModelStateEntry } from '../components/settings/ModelsSection'
import AudioSourcesSection from '../components/settings/AudioSourcesSection'
import PermissionsSection from '../components/settings/PermissionsSection'
import ApiKeysSection from '../components/settings/ApiKeysSection'
import type { ApiKeyStatus } from '../components/settings/ApiKeysSection'
import PluginsSection from '../components/settings/PluginsSection'
import type { PluginConfig } from '../components/settings/PluginsSection'
import DisplaySection from '../components/settings/DisplaySection'
import StorageSection from '../components/settings/StorageSection'

interface PermissionStatus {
  microphone: boolean
  screen_recording: boolean
}

interface RunningApp {
  bundle_id: string
  name: string
}

interface SettingsData {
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
  transcript_variant: string
  disabled_plugins: string[]
  use_keychain: boolean
}

interface Props {
  onToast: (msg: string) => void
  transcriptVariant: 'toolbar' | 'minimal'
  onSetVariant: (v: 'toolbar' | 'minimal') => void
  allowEditing: boolean
  onSetAllowEditing: (v: boolean) => void
}

export default function Settings({ onToast, transcriptVariant, onSetVariant, allowEditing, onSetAllowEditing }: Props) {
  const [expanded, setExpanded] = useState({
    transcriptionService: true,
    capture: true,
    permissions: true,
    appearance: true,
    storage: true,
    ai: true,
    plugins: true,
  })
  const [settings, setSettings] = useState<SettingsData | null>(null)
  const [modelStates, setModelStates] = useState<ModelStateEntry[]>([])
  const [runningApps, setRunningApps] = useState<RunningApp[]>([])
  const [search, setSearch] = useState('')
  const [refreshing, setRefreshing] = useState(false)
  const [perms, setPerms] = useState<PermissionStatus | null>(null)
  const [apiKeyStatus, setApiKeyStatus] = useState<ApiKeyStatus>({ anthropic: false, gemini: false, openai: false })
  const [ollamaEndpoint, setOllamaEndpoint] = useState<string | null>(null)
  const [pluginsList, setPluginsList] = useState<PluginConfig[]>([])

  useEffect(() => {
    invoke<SettingsData>('get_settings').then(setSettings)
    invoke<ModelStateEntry[]>('get_model_states').then(setModelStates)
    invoke<RunningApp[]>('list_running_apps').then(setRunningApps)
    invoke<PermissionStatus>('check_permissions').then(setPerms).catch(() => {})
    invoke<ApiKeyStatus>('get_api_key_status').then(setApiKeyStatus).catch(() => {})
    invoke<string | null>('get_ollama_endpoint').then(setOllamaEndpoint).catch(() => {})
    invoke<PluginConfig[]>('get_all_plugins').then(setPluginsList).catch(() => {})
  }, [])

  useEffect(() => {
    const unlistenProgress = listen<{ model_id: string; files_done: number; total: number; current_file: string }>(
      'model-progress',
      ({ payload: { model_id, files_done, total, current_file } }) => {
        setModelStates(prev =>
          prev.map(m =>
            m.id === model_id
              ? { ...m, state: { status: 'downloading', files_done, total, current: current_file } }
              : m
          )
        )
      }
    )
    const unlistenReady = listen<{ model_id: string }>('model-ready', ({ payload }) => {
      setModelStates(prev =>
        prev.map(m => m.id === payload.model_id ? { ...m, state: { status: 'ready' } } : m)
      )
    })
    const unlistenError = listen<{ model_id: string; message: string }>('model-error', ({ payload }) => {
      setModelStates(prev =>
        prev.map(m =>
          m.id === payload.model_id ? { ...m, state: { status: 'error', message: payload.message } } : m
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
        invoke<PermissionStatus>('check_permissions').then(setPerms).catch(() => {})
      }
      return next
    })
  }

  async function handleToggleAllowPreview() {
    if (!settings) return
    try {
      const updated = { ...settings, allow_preview: !settings.allow_preview }
      await invoke('save_settings', { newSettings: updated })
      setSettings(updated)
    } catch (e) {
      onToast(String(e))
    }
  }

  async function handleDownload(modelId: string) {
    setModelStates(prev =>
      prev.map(m => m.id === modelId ? { ...m, state: { status: 'downloading', files_done: 0, total: 0 } } : m)
    )
    try {
      await invoke('download_model', { modelId })
    } catch (e) {
      setModelStates(prev =>
        prev.map(m => m.id === modelId ? { ...m, state: { status: 'needs_download' } } : m)
      )
      onToast(String(e))
    }
  }

  async function handleDelete(modelId: string) {
    try {
      await invoke('delete_model', { modelId })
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
      await invoke('swap_engine', { modelId })
      setSettings({ ...settings, confirmed_model: modelId })
    } catch (e) {
      onToast(String(e))
    }
  }

  async function handleSwapPreview(modelId: string) {
    if (!settings) return
    try {
      await invoke('swap_preview_engine', { modelId })
      setSettings({ ...settings, preview_model: modelId })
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
      await invoke('save_custom_whisper', {
        repo,
        file,
        label,
        params: params || null,
        sizeHint: sizeHint || null,
      })
      const updated = await invoke<SettingsData>('get_settings')
      setSettings(updated)
      setModelStates(await invoke<ModelStateEntry[]>('get_model_states'))
    } catch (e) {
      onToast(String(e))
      throw e
    }
  }

  async function handleRemoveCustom(modelId: string) {
    try {
      await invoke('remove_custom_whisper', { modelId })
      setSettings(await invoke<SettingsData>('get_settings'))
      setModelStates(await invoke<ModelStateEntry[]>('get_model_states'))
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
    const updated = { ...settings, selected_apps: selected }
    try {
      await invoke('save_settings', { newSettings: updated })
      setSettings(updated)
    } catch (e) {
      onToast(String(e))
    }
  }

  async function handleRefresh() {
    setRefreshing(true)
    try {
      setRunningApps(await invoke<RunningApp[]>('list_running_apps'))
    } catch (e) {
      onToast(String(e))
    } finally {
      setRefreshing(false)
    }
  }

  async function handleSetPluginRender(value: string) {
    if (!settings) return
    try {
      const updated = { ...settings, plugin_render: value }
      await invoke('save_settings', { newSettings: updated })
      setSettings(updated)
      window.dispatchEvent(new CustomEvent('plugin-render-change', { detail: value }))
    } catch (e) {
      onToast(String(e))
    }
  }

  async function handleTogglePlugin(pluginId: string) {
    if (!settings) return
    const disabled = settings.disabled_plugins ?? []
    const next = disabled.includes(pluginId)
      ? disabled.filter(id => id !== pluginId)
      : [...disabled, pluginId]
    const updated = { ...settings, disabled_plugins: next }
    try {
      await invoke('save_settings', { newSettings: updated })
      setSettings(updated)
    } catch (e) {
      onToast(String(e))
    }
  }

  async function handleSetDefaultPlugin(pluginId: string | null) {
    if (!settings) return
    try {
      const updated = { ...settings, default_plugin_id: pluginId }
      await invoke('save_settings', { newSettings: updated })
      setSettings(updated)
    } catch (e) {
      onToast(String(e))
    }
  }

  async function handleOpenSystemSettings(section: string) {
    try {
      await invoke('open_system_settings', { section })
    } catch {
      // best-effort
    }
  }

  async function handleToggleKeychain() {
    if (!settings) return
    const enable = !settings.use_keychain
    try {
      await invoke('toggle_keychain_storage', { enable })
      setSettings({ ...settings, use_keychain: enable })
    } catch (e) {
      onToast(String(e))
    }
  }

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
              <div className="settings-section-header" style={{ cursor: 'default' }}>
                <span className="settings-section-label">Allow Preview</span>
                <div className="settings-flex-gap" />
                <button
                  className={`toggle-switch${settings?.allow_preview ? ' toggle-switch--on' : ''}`}
                  onClick={handleToggleAllowPreview}
                />
              </div>
              {settings?.allow_preview && (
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
            <DisplaySection
              settings={settings as never}
              transcriptVariant={transcriptVariant}
              allowEditing={allowEditing}
              pluginRender={settings?.plugin_render ?? 'inline'}
              onSetVariant={onSetVariant}
              onSetAllowEditing={onSetAllowEditing}
              onSetPluginRender={handleSetPluginRender}
              onSettingsChange={s => setSettings(s as unknown as SettingsData)}
            />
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
            <StorageSection
              settings={settings as never}
              onSettingsChange={s => setSettings(s as unknown as SettingsData)}
              onToast={onToast}
            />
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
