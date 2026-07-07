import { useState, useEffect } from 'react'
import { invoke } from '@tauri-apps/api/core'
import { listen } from '@tauri-apps/api/event'
import { open as openDialog } from '@tauri-apps/plugin-dialog'
import './Settings.css'

interface ModelUiState {
  status: 'ready' | 'needs_download' | 'downloading' | 'error'
  files_done?: number
  total?: number
  current?: string
  message?: string
}

interface ModelStateEntry {
  id: string
  display: string
  params: string | null
  size_hint: string
  source: 'builtin' | 'custom'
  state: ModelUiState
}

interface PermissionStatus {
  microphone: boolean
  screen_recording: boolean
}

interface CustomModelConfig {
  repo: string
  file: string
  label: string
  params?: string | null
  size_hint?: string | null
}

interface SettingsData {
  selected_apps: string[]
  confirmed_model: string
  onboarding_complete: boolean
  custom_models: CustomModelConfig[]
  anthropic_api_key?: string | null
  google_gemini_api_key?: string | null
  openai_api_key?: string | null
  plugin_render: string
  auto_export: boolean
  default_plugin_id: string | null
  allow_editing: boolean
  transcript_variant: string
  disabled_plugins: string[]
}

interface PluginConfig {
  id: string
  name: string
  provider: string
  model: string
  template: string
}

interface RunningApp {
  bundle_id: string
  name: string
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
    model: true,
    capture: true,
    permissions: true,
    storage: true,
    ai: true,
    plugins: true,
  })
  const [settings, setSettings] = useState<SettingsData | null>(null)
  const [modelStates, setModelStates] = useState<ModelStateEntry[]>([])
  const [runningApps, setRunningApps] = useState<RunningApp[]>([])
  const [search, setSearch] = useState('')
  const [refreshing, setRefreshing] = useState(false)
  const [storageChoice, setStorageChoice] = useState<'documents' | 'icloud' | 'custom'>('documents')
  const [customFolder, setCustomFolder] = useState<string | null>(null)
  const [perms, setPerms] = useState<PermissionStatus | null>(null)
  const [showCustomForm, setShowCustomForm] = useState(false)
  const [customRepo, setCustomRepo] = useState('')
  const [customFile, setCustomFile] = useState('')
  const [customLabel, setCustomLabel] = useState('')
  const [customParams, setCustomParams] = useState('')
  const [customSizeHint, setCustomSizeHint] = useState('')
  const [customSaving, setCustomSaving] = useState(false)
  const [apiKey, setApiKey] = useState('')
  const [apiKeySaving, setApiKeySaving] = useState(false)
  const [geminiApiKey, setGeminiApiKey] = useState('')
  const [geminiApiKeySaving, setGeminiApiKeySaving] = useState(false)
  const [openaiApiKey, setOpenaiApiKey] = useState('')
  const [openaiApiKeySaving, setOpenaiApiKeySaving] = useState(false)
  const [pluginsList, setPluginsList] = useState<PluginConfig[]>([])
  const [editingPlugin, setEditingPlugin] = useState<PluginConfig | null>(null)
  const [pluginSaving, setPluginSaving] = useState(false)
  const [showAddPlugin, setShowAddPlugin] = useState(false)
  const [newPlugin, setNewPlugin] = useState<PluginConfig>({
    id: '',
    name: '',
    provider: 'anthropic',
    model: 'claude-sonnet-4-6',
    template: '{{selection}}',
  })

  useEffect(() => {
    invoke<SettingsData>('get_settings').then(s => {
      setSettings(s)
      setApiKey(s.anthropic_api_key ?? '')
      setGeminiApiKey(s.google_gemini_api_key ?? '')
      setOpenaiApiKey(s.openai_api_key ?? '')
    })
    invoke<ModelStateEntry[]>('get_model_states').then(setModelStates)
    invoke<RunningApp[]>('list_running_apps').then(setRunningApps)
    invoke<PermissionStatus>('check_permissions').then(setPerms).catch(() => {})
    invoke<PluginConfig[]>('get_all_plugins').then(setPluginsList).catch(() => {})
  }, [])

  useEffect(() => {
    const unlistenProgress = listen<{
      model_id: string
      files_done: number
      total: number
      current_file: string
    }>('model-progress', (event) => {
      const { model_id, files_done, total, current_file } = event.payload
      setModelStates(prev =>
        prev.map(m =>
          m.id === model_id
            ? { ...m, state: { status: 'downloading', files_done, total, current: current_file } }
            : m
        )
      )
    })

    const unlistenReady = listen<{ model_id: string }>('model-ready', (event) => {
      setModelStates(prev =>
        prev.map(m =>
          m.id === event.payload.model_id ? { ...m, state: { status: 'ready' } } : m
        )
      )
    })

    const unlistenError = listen<{ model_id: string; message: string }>('model-error', (event) => {
      setModelStates(prev =>
        prev.map(m =>
          m.id === event.payload.model_id
            ? { ...m, state: { status: 'error', message: event.payload.message } }
            : m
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

  async function handleDownload(modelId: string) {
    setModelStates(prev =>
      prev.map(m =>
        m.id === modelId ? { ...m, state: { status: 'downloading', files_done: 0, total: 0 } } : m
      )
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

  async function handleSaveCustom() {
    if (!customRepo.trim() || !customFile.trim() || !customLabel.trim()) {
      onToast('All three fields are required.')
      return
    }
    setCustomSaving(true)
    try {
      await invoke('save_custom_whisper', {
        repo: customRepo.trim(),
        file: customFile.trim(),
        label: customLabel.trim(),
        params: customParams.trim() || null,
        sizeHint: customSizeHint.trim() || null,
      })
      const updated = await invoke<SettingsData>('get_settings')
      setSettings(updated)
      const states = await invoke<ModelStateEntry[]>('get_model_states')
      setModelStates(states)
      setShowCustomForm(false)
      setCustomRepo('')
      setCustomFile('')
      setCustomLabel('')
      setCustomParams('')
      setCustomSizeHint('')
    } catch (e) {
      onToast(String(e))
    } finally {
      setCustomSaving(false)
    }
  }

  async function handleRemoveCustom(modelId: string) {
    try {
      await invoke('remove_custom_whisper', { modelId })
      const updated = await invoke<SettingsData>('get_settings')
      setSettings(updated)
      const states = await invoke<ModelStateEntry[]>('get_model_states')
      setModelStates(states)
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
      const apps = await invoke<RunningApp[]>('list_running_apps')
      setRunningApps(apps)
    } catch (e) {
      onToast(String(e))
    } finally {
      setRefreshing(false)
    }
  }

  async function handleSaveApiKey() {
    if (!settings) return
    setApiKeySaving(true)
    try {
      const updated = { ...settings, anthropic_api_key: apiKey.trim() || null }
      await invoke('save_settings', { newSettings: updated })
      setSettings(updated)
      onToast('API key saved.')
    } catch (e) {
      onToast(String(e))
    } finally {
      setApiKeySaving(false)
    }
  }

  async function handleSaveGeminiApiKey() {
    if (!settings) return
    setGeminiApiKeySaving(true)
    try {
      const updated = { ...settings, google_gemini_api_key: geminiApiKey.trim() || null }
      await invoke('save_settings', { newSettings: updated })
      setSettings(updated)
      onToast('Gemini API key saved.')
    } catch (e) {
      onToast(String(e))
    } finally {
      setGeminiApiKeySaving(false)
    }
  }

  async function handleSaveOpenAIApiKey() {
    if (!settings) return
    setOpenaiApiKeySaving(true)
    try {
      const updated = { ...settings, openai_api_key: openaiApiKey.trim() || null }
      await invoke('save_settings', { newSettings: updated })
      setSettings(updated)
      onToast('OpenAI API key saved.')
    } catch (e) {
      onToast(String(e))
    } finally {
      setOpenaiApiKeySaving(false)
    }
  }

  async function handleToggleAutoExport() {
    if (!settings) return
    try {
      const updated = { ...settings, auto_export: !settings.auto_export }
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

  async function handleSetPluginRender(value: string) {
    if (!settings) return
    try {
      const updated = { ...settings, plugin_render: value }
      await invoke('save_settings', { newSettings: updated })
      setSettings(updated)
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

  async function handleOpenSystemSettings(section: string) {
    try {
      await invoke('open_system_settings', { section })
    } catch {
      // best-effort
    }
  }

  async function handleSavePlugin(plugin: PluginConfig) {
    if (!plugin.name.trim() || !plugin.id.trim()) {
      onToast('Plugin name and id are required.')
      return
    }
    setPluginSaving(true)
    try {
      await invoke('save_plugin', { plugin })
      const updated = await invoke<PluginConfig[]>('get_all_plugins')
      setPluginsList(updated)
      setEditingPlugin(null)
      setShowAddPlugin(false)
      setNewPlugin({ id: '', name: '', provider: 'anthropic', model: 'claude-sonnet-4-6', template: '{{selection}}' })
      onToast('Plugin saved.')
    } catch (e) {
      onToast(String(e))
    } finally {
      setPluginSaving(false)
    }
  }

  async function handleDeletePlugin(pluginId: string) {
    try {
      await invoke('delete_plugin', { pluginId })
      const updated = await invoke<PluginConfig[]>('get_all_plugins')
      setPluginsList(updated)
      onToast('Plugin deleted.')
    } catch (e) {
      onToast(String(e))
    }
  }

  async function handleChooseFolder() {
    try {
      const folder = await openDialog({ directory: true, multiple: false })
      if (folder && typeof folder === 'string') {
        setCustomFolder(folder)
        setStorageChoice('custom')
      }
    } catch (e) {
      onToast(String(e))
    }
  }

  const filteredApps = runningApps
    .filter(
      app =>
        search === '' ||
        app.name.toLowerCase().includes(search.toLowerCase()) ||
        app.bundle_id.toLowerCase().includes(search.toLowerCase())
    )
    .sort((a, b) => {
      const aChecked = settings?.selected_apps.includes(a.bundle_id) ? 0 : 1
      const bChecked = settings?.selected_apps.includes(b.bundle_id) ? 0 : 1
      return aChecked - bChecked
    })

  const activeModelEntry = modelStates.find(m => m.id === settings?.confirmed_model)
  const activeModelName = activeModelEntry?.display ?? '—'
  const selectedCount = settings?.selected_apps.length ?? 0
  const captureSummary =
    selectedCount === 0 ? 'None selected' : `${selectedCount} app${selectedCount > 1 ? 's' : ''}`
  const storageLabel =
    storageChoice === 'documents'
      ? '~/Documents/Buddy'
      : storageChoice === 'icloud'
      ? 'iCloud Drive › Buddy'
      : customFolder ?? 'Custom folder'

  return (
    <div className="settings-screen">
      <div className="settings-inner">

        {/* ── Transcription Model ─────────────────────────────────── */}
        <section className="settings-section">
          <div className="settings-section-header" onClick={() => toggleSection('model')}>
            <span className="settings-section-label">Transcription Model</span>
            <span className="settings-section-summary">{activeModelName}</span>
            <div className="settings-flex-gap" />
            <span className={`settings-chevron${expanded.model ? ' open' : ''}`}>▶</span>
          </div>
          {expanded.model && (
            <div className="settings-card anim">
              {modelStates.map((entry, i) => {
                const isCustom = entry.source === 'custom'
                const displayName = entry.display
                const displayParams = entry.params ?? (isCustom ? 'custom' : undefined)
                const { status } = entry.state
                const isActive = settings?.confirmed_model === entry.id
                const pct =
                  status === 'downloading' && entry.state.total
                    ? Math.round(((entry.state.files_done ?? 0) / entry.state.total) * 100)
                    : null

                return (
                  <div
                    key={entry.id}
                    className={[
                      'model-row',
                      i > 0 && 'model-row--divider',
                      status === 'ready' && !isActive && 'model-row--selectable',
                    ]
                      .filter(Boolean)
                      .join(' ')}
                    onClick={() => status === 'ready' && !isActive && handleSwap(entry.id)}
                  >
                    <span className="model-check">{status === 'ready' && isActive ? '✓' : ''}</span>
                    <div className="model-info">
                      <div className="model-name-row">
                        <span className="model-name">{displayName}</span>
                        {status === 'ready' && <span className="model-badge">Installed</span>}
                      </div>
                      <span className="model-meta">
                        {displayParams} · {entry.size_hint}
                      </span>
                      {status === 'downloading' && (
                        <div className="model-progress-row">
                          <div className={`model-progress-track${pct === null ? ' indeterminate' : ''}`}>
                            <div className="model-progress-fill" style={{ width: pct !== null ? `${pct}%` : undefined }} />
                          </div>
                          {pct !== null && <span className="model-progress-pct">{pct}%</span>}
                        </div>
                      )}
                      {status === 'error' && (
                        <span className="model-error">{entry.state.message}</span>
                      )}
                    </div>
                    <div className="model-actions" onClick={e => e.stopPropagation()}>
                      {status === 'needs_download' && (
                        <button className="sa-btn" onClick={() => handleDownload(entry.id)}>
                          ↓ Download
                        </button>
                      )}
                      {status === 'downloading' && (
                        <button className="sa-btn sa-btn--muted">Cancel</button>
                      )}
                      {status === 'ready' && (
                        <button
                          className="sa-btn sa-btn--delete"
                          onClick={() => handleDelete(entry.id)}
                        >
                          {isCustom ? 'Delete Files' : 'Delete'}
                        </button>
                      )}
                      {isCustom && (
                        <button
                          className="sa-btn sa-btn--delete"
                          onClick={() => handleRemoveCustom(entry.id)}
                        >
                          Remove
                        </button>
                      )}
                    </div>
                  </div>
                )
              })}

              {/* Custom Whisper — add / replace button or inline form */}
              <div className="model-row model-row--divider">
                {showCustomForm ? (
                  <div className="custom-whisper-form" onClick={e => e.stopPropagation()}>
                    <div className="custom-whisper-field">
                      <label className="custom-whisper-label">HuggingFace repo</label>
                      <input
                        className="custom-whisper-input"
                        placeholder="ggerganov/whisper.cpp"
                        value={customRepo}
                        onChange={e => setCustomRepo(e.target.value)}
                      />
                    </div>
                    <div className="custom-whisper-field">
                      <label className="custom-whisper-label">File path in repo</label>
                      <input
                        className="custom-whisper-input"
                        placeholder="ggml-small.bin"
                        value={customFile}
                        onChange={e => setCustomFile(e.target.value)}
                      />
                    </div>
                    <div className="custom-whisper-field">
                      <label className="custom-whisper-label">Display label</label>
                      <input
                        className="custom-whisper-input"
                        placeholder="Whisper Small"
                        value={customLabel}
                        onChange={e => setCustomLabel(e.target.value)}
                      />
                    </div>
                    <div className="custom-whisper-field">
                      <label className="custom-whisper-label">Parameters (optional)</label>
                      <input
                        className="custom-whisper-input"
                        placeholder="244M params"
                        value={customParams}
                        onChange={e => setCustomParams(e.target.value)}
                      />
                    </div>
                    <div className="custom-whisper-field">
                      <label className="custom-whisper-label">Download size (optional)</label>
                      <input
                        className="custom-whisper-input"
                        placeholder="~500 MB"
                        value={customSizeHint}
                        onChange={e => setCustomSizeHint(e.target.value)}
                      />
                    </div>
                    <div className="custom-whisper-actions">
                      <button
                        className="sa-btn sa-btn--muted"
                        onClick={() => { setShowCustomForm(false); setCustomRepo(''); setCustomFile(''); setCustomLabel(''); setCustomParams(''); setCustomSizeHint('') }}
                      >
                        Cancel
                      </button>
                      <button
                        className="sa-btn"
                        onClick={handleSaveCustom}
                        disabled={customSaving}
                      >
                        {customSaving ? 'Fetching…' : 'Fetch ↓'}
                      </button>
                    </div>
                  </div>
                ) : (
                  <button
                    className="sa-btn custom-whisper-add-btn"
                    onClick={() => {
                      setCustomRepo('')
                      setCustomFile('')
                      setCustomLabel('')
                      setCustomParams('')
                      setCustomSizeHint('')
                      setShowCustomForm(true)
                    }}
                  >
                    + Add custom Whisper model
                  </button>
                )}
              </div>
            </div>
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
            <div className="capture-body anim">
              <div className="capture-toolbar">
                <div className="capture-search">
                  <span className="capture-search-icon">⌕</span>
                  <input
                    className="capture-search-input"
                    placeholder="Search apps…"
                    value={search}
                    onChange={e => setSearch(e.target.value)}
                  />
                  {search && (
                    <button className="capture-search-clear" onClick={() => setSearch('')}>
                      ✕
                    </button>
                  )}
                </div>
                <button className="sa-btn capture-refresh" onClick={handleRefresh}>
                  {refreshing && <span className="capture-spin" />}
                  Refresh
                </button>
              </div>
              <div className="settings-card capture-list">
                {filteredApps.length === 0 ? (
                  <div className="capture-empty">
                    {search ? `No apps match "${search}".` : 'No running apps found.'}
                  </div>
                ) : (
                  filteredApps.map((app, i) => {
                    const checked = settings?.selected_apps.includes(app.bundle_id) ?? false
                    return (
                      <div
                        key={app.bundle_id}
                        className={`app-row${i > 0 ? ' app-row--divider' : ''}`}
                        onClick={() => handleToggleApp(app.bundle_id)}
                      >
                        <div className={`app-checkbox${checked ? ' checked' : ''}`}>
                          {checked && '✓'}
                        </div>
                        <div className="app-info">
                          <span className="app-name">{app.name}</span>
                          <span className="app-bundle">{app.bundle_id}</span>
                        </div>
                      </div>
                    )
                  })
                )}
              </div>
            </div>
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
            <div className="settings-card anim">
              <div className="perm-row">
                <div className="perm-info">
                  <span className="perm-name">Microphone Input</span>
                  <span className="perm-status">
                    {perms === null ? 'Checking…' : perms.microphone ? 'Granted' : 'Not granted'}
                  </span>
                </div>
                <div className={`perm-dot${perms?.microphone ? ' perm-dot--granted' : perms === null ? ' perm-dot--loading' : ' perm-dot--denied'}`} />
                <div className="settings-flex-gap" />
                <button
                  className="sa-btn"
                  onClick={() => handleOpenSystemSettings('microphone')}
                >
                  Open Settings
                </button>
              </div>
              <div className="perm-row perm-row--divider">
                <div className="perm-info">
                  <span className="perm-name">Screen Recording</span>
                  <span className="perm-status">
                    {perms === null ? 'Checking…' : perms.screen_recording ? 'Granted' : 'Not granted'}
                  </span>
                </div>
                <div className={`perm-dot${perms?.screen_recording ? ' perm-dot--granted' : perms === null ? ' perm-dot--loading' : ' perm-dot--denied'}`} />
                <div className="settings-flex-gap" />
                <button
                  className="sa-btn"
                  onClick={() => handleOpenSystemSettings('screen-recording')}
                >
                  Open Settings
                </button>
              </div>
            </div>
          )}
        </section>

        {/* ── Appearance ──────────────────────────────────────────── */}
        <section className="settings-section">
          <div className="settings-section-header" style={{ cursor: 'default' }}>
            <span className="settings-section-label">Appearance</span>
          </div>
          <div className="settings-card storage-row">
            <span className="storage-label">Transcript layout</span>
            <div className="settings-flex-gap" />
            <select
              className="storage-select"
              value={transcriptVariant}
              onChange={async e => {
                const v = e.target.value as 'toolbar' | 'minimal'
                onSetVariant(v)
                if (settings) {
                  const updated = { ...settings, transcript_variant: v }
                  await invoke('save_settings', { newSettings: updated }).catch(() => {})
                  setSettings(updated)
                }
              }}
            >
              <option value="toolbar">Toolbar</option>
              <option value="minimal">Minimal</option>
            </select>
          </div>
          <div className="settings-card storage-row" style={{ marginTop: 1 }}>
            <div style={{ display: 'flex', flexDirection: 'column', gap: 2 }}>
              <span className="storage-label">Allow editing</span>
              <span className="ai-row-sub">Double-click any transcript line to edit it</span>
            </div>
            <div className="settings-flex-gap" />
            <button
              className={`toggle-switch${allowEditing ? ' toggle-switch--on' : ''}`}
              role="switch"
              aria-checked={allowEditing}
              onClick={async () => {
                const next = !allowEditing
                onSetAllowEditing(next)
                if (settings) {
                  const updated = { ...settings, allow_editing: next }
                  await invoke('save_settings', { newSettings: updated }).catch(() => {})
                  setSettings(updated)
                }
              }}
            />
          </div>
        </section>

        {/* ── Transcript Storage ───────────────────────────────────── */}
        <section className="settings-section">
          <div className="settings-section-header" onClick={() => toggleSection('storage')}>
            <span className="settings-section-label">Transcript Storage</span>
            <span className="settings-section-summary">{storageLabel}</span>
            <div className="settings-flex-gap" />
            <span className={`settings-chevron${expanded.storage ? ' open' : ''}`}>▶</span>
          </div>
          {expanded.storage && (
            <div className="anim">
              <div className="settings-card storage-row">
                <span className="storage-label">Save transcripts to</span>
                <div className="settings-flex-gap" />
                <select
                  className="storage-select"
                  value={storageChoice}
                  onChange={async e => {
                    const val = e.target.value as typeof storageChoice
                    if (val === 'custom') {
                      await handleChooseFolder()
                    } else {
                      setStorageChoice(val)
                    }
                  }}
                >
                  <option value="documents">~/Documents/Buddy</option>
                  <option value="icloud">iCloud Drive › Buddy</option>
                  <option value="custom">
                    {storageChoice === 'custom' && customFolder ? customFolder : 'Choose folder…'}
                  </option>
                </select>
              </div>
              <div className="settings-card storage-row" style={{ marginTop: 1 }}>
                <div style={{ display: 'flex', flexDirection: 'column', gap: 2 }}>
                  <span className="storage-label">Auto Export</span>
                  <span className="ai-row-sub">Automatically save transcript and LLM responses when recording stops</span>
                </div>
                <div className="settings-flex-gap" />
                <button
                  className={`toggle-switch${settings?.auto_export ? ' toggle-switch--on' : ''}`}
                  role="switch"
                  aria-checked={settings?.auto_export ?? false}
                  onClick={handleToggleAutoExport}
                />
              </div>
              <p className="storage-hint">
                {settings?.auto_export
                  ? 'Transcripts are auto-saved to ~/Documents/Buddy when recording stops.'
                  : 'Transcripts are only saved when you click Export. Nothing leaves your Mac unless you choose to.'}
              </p>
            </div>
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
            <div className="anim">
              <div className="settings-card">
                <div className="ai-row">
                  <div className="ai-row-info">
                    <span className="ai-row-label">Anthropic API Key</span>
                    <span className="ai-row-sub">Used by all Anthropic-powered plugins</span>
                  </div>
                  <input
                    className="ai-key-input"
                    type="password"
                    placeholder="sk-ant-…"
                    value={apiKey}
                    onChange={e => setApiKey(e.target.value)}
                    onKeyDown={e => e.key === 'Enter' && handleSaveApiKey()}
                  />
                  <button className="sa-btn" onClick={handleSaveApiKey} disabled={apiKeySaving}>
                    {apiKeySaving ? 'Saving…' : 'Save'}
                  </button>
                </div>
                <div className="ai-row ai-row--divider">
                  <div className="ai-row-info">
                    <span className="ai-row-label">Google Gemini API Key</span>
                    <span className="ai-row-sub">Used by all Gemini-powered plugins</span>
                  </div>
                  <input
                    className="ai-key-input"
                    type="password"
                    placeholder="AIza…"
                    value={geminiApiKey}
                    onChange={e => setGeminiApiKey(e.target.value)}
                    onKeyDown={e => e.key === 'Enter' && handleSaveGeminiApiKey()}
                  />
                  <button className="sa-btn" onClick={handleSaveGeminiApiKey} disabled={geminiApiKeySaving}>
                    {geminiApiKeySaving ? 'Saving…' : 'Save'}
                  </button>
                </div>
                <div className="ai-row ai-row--divider">
                  <div className="ai-row-info">
                    <span className="ai-row-label">OpenAI API Key</span>
                    <span className="ai-row-sub">Used by all OpenAI-powered plugins</span>
                  </div>
                  <input
                    className="ai-key-input"
                    type="password"
                    placeholder="sk-…"
                    value={openaiApiKey}
                    onChange={e => setOpenaiApiKey(e.target.value)}
                    onKeyDown={e => e.key === 'Enter' && handleSaveOpenAIApiKey()}
                  />
                  <button className="sa-btn" onClick={handleSaveOpenAIApiKey} disabled={openaiApiKeySaving}>
                    {openaiApiKeySaving ? 'Saving…' : 'Save'}
                  </button>
                </div>
                <div className="ai-row ai-row--divider">
                  <div className="ai-row-info">
                    <span className="ai-row-label">Response display</span>
                    <span className="ai-row-sub">Where LLM responses appear</span>
                  </div>
                  <div className="ai-segment">
                    <button
                      className={`ai-segment-btn${settings?.plugin_render === 'inline' ? ' active' : ''}`}
                      onClick={() => handleSetPluginRender('inline')}
                    >
                      Inline
                    </button>
                    <button
                      className={`ai-segment-btn${settings?.plugin_render === 'panel' ? ' active' : ''}`}
                      onClick={() => handleSetPluginRender('panel')}
                    >
                      Side panel
                    </button>
                  </div>
                </div>
              </div>
              <p className="storage-hint">
                Responses are saved beside each transcript in a sidecar file (e.g. <code>meeting.llm.json</code>) and never modify the original .txt.
              </p>
            </div>
          )}
        </section>

        {/* ── Plugins ─────────────────────────────────────────────── */}
        <section className="settings-section">
          <div className="settings-section-header" onClick={() => toggleSection('plugins')}>
            <span className="settings-section-label">Plugins</span>
            <span className="settings-section-summary">{pluginsList.length > 0 ? `${pluginsList.filter(p => !(settings?.disabled_plugins ?? []).includes(p.id)).length}/${pluginsList.length} enabled` : 'None'}</span>
            <div className="settings-flex-gap" />
            <span className={`settings-chevron${expanded.plugins ? ' open' : ''}`}>▶</span>
          </div>
          {expanded.plugins && (
            <div className="anim">
              <div className="settings-card">
                {pluginsList.map((plugin, i) => {
                  const isEnabled = !(settings?.disabled_plugins ?? []).includes(plugin.id)
                  const isBuiltin = plugin.id === 'custom'
                  const isEditing = editingPlugin?.id === plugin.id

                  if (isEditing && editingPlugin) {
                    return (
                      <div key={plugin.id} className={`plugin-row plugin-row--form${i > 0 ? ' plugin-row--divider' : ''}`}>
                        <div className="plugin-form">
                          <div className="plugin-form-row">
                            <label className="plugin-form-label">Name</label>
                            <input className="plugin-form-input" value={editingPlugin.name}
                              onChange={e => setEditingPlugin({ ...editingPlugin, name: e.target.value })} />
                          </div>
                          <div className="plugin-form-row">
                            <label className="plugin-form-label">Provider</label>
                            <select className="storage-select" value={editingPlugin.provider}
                              onChange={e => setEditingPlugin({ ...editingPlugin, provider: e.target.value })}>
                              <option value="anthropic">Anthropic</option>
                              <option value="openai">OpenAI</option>
                              <option value="gemini">Gemini</option>
                            </select>
                          </div>
                          <div className="plugin-form-row">
                            <label className="plugin-form-label">Model</label>
                            <input className="plugin-form-input" value={editingPlugin.model}
                              onChange={e => setEditingPlugin({ ...editingPlugin, model: e.target.value })} />
                          </div>
                          {!isBuiltin && (
                            <div className="plugin-form-row">
                              <label className="plugin-form-label">Template</label>
                              <input className="plugin-form-input" value={editingPlugin.template}
                                onChange={e => setEditingPlugin({ ...editingPlugin, template: e.target.value })} />
                            </div>
                          )}
                          <div className="plugin-form-actions">
                            <button className="sa-btn sa-btn--muted" onClick={() => setEditingPlugin(null)}>Cancel</button>
                            <button className="sa-btn" onClick={() => handleSavePlugin(editingPlugin)} disabled={pluginSaving}>
                              {pluginSaving ? 'Saving…' : 'Save'}
                            </button>
                          </div>
                        </div>
                      </div>
                    )
                  }

                  return (
                    <div key={plugin.id} className={`plugin-row${i > 0 ? ' plugin-row--divider' : ''}`}>
                      <div className="plugin-info">
                        <div className="plugin-name-row">
                          <span className="plugin-name">{plugin.name}</span>
                          <span className="plugin-provider-badge">{plugin.provider}</span>
                          {isBuiltin && <span className="plugin-builtin-badge">built-in</span>}
                        </div>
                        <span className="plugin-model">{plugin.model}</span>
                      </div>
                      <div className="plugin-actions" onClick={e => e.stopPropagation()}>
                        <button className="sa-btn sa-btn--muted" onClick={() => setEditingPlugin(plugin)}>Edit</button>
                        {!isBuiltin && (
                          <button className="sa-btn sa-btn--delete" onClick={() => handleDeletePlugin(plugin.id)}>Delete</button>
                        )}
                      </div>
                      <button
                        className={`toggle-switch${isEnabled ? ' toggle-switch--on' : ''}`}
                        role="switch"
                        aria-checked={isEnabled}
                        onClick={() => handleTogglePlugin(plugin.id)}
                      />
                    </div>
                  )
                })}

                {/* Add new plugin form */}
                {showAddPlugin ? (
                  <div className="plugin-row plugin-row--form plugin-row--divider">
                    <div className="plugin-form">
                      <div className="plugin-form-row">
                        <label className="plugin-form-label">ID</label>
                        <input className="plugin-form-input" placeholder="summarize" value={newPlugin.id}
                          onChange={e => setNewPlugin({ ...newPlugin, id: e.target.value })} />
                      </div>
                      <div className="plugin-form-row">
                        <label className="plugin-form-label">Name</label>
                        <input className="plugin-form-input" placeholder="Summarize" value={newPlugin.name}
                          onChange={e => setNewPlugin({ ...newPlugin, name: e.target.value })} />
                      </div>
                      <div className="plugin-form-row">
                        <label className="plugin-form-label">Provider</label>
                        <select className="storage-select" value={newPlugin.provider}
                          onChange={e => setNewPlugin({ ...newPlugin, provider: e.target.value })}>
                          <option value="anthropic">Anthropic</option>
                          <option value="openai">OpenAI</option>
                          <option value="gemini">Gemini</option>
                        </select>
                      </div>
                      <div className="plugin-form-row">
                        <label className="plugin-form-label">Model</label>
                        <input className="plugin-form-input" placeholder="claude-sonnet-4-6" value={newPlugin.model}
                          onChange={e => setNewPlugin({ ...newPlugin, model: e.target.value })} />
                      </div>
                      <div className="plugin-form-row">
                        <label className="plugin-form-label">Template</label>
                        <input className="plugin-form-input" placeholder="Summarize this:\n{{selection}}" value={newPlugin.template}
                          onChange={e => setNewPlugin({ ...newPlugin, template: e.target.value })} />
                      </div>
                      <div className="plugin-form-actions">
                        <button className="sa-btn sa-btn--muted" onClick={() => {
                          setShowAddPlugin(false)
                          setNewPlugin({ id: '', name: '', provider: 'anthropic', model: 'claude-sonnet-4-6', template: '{{selection}}' })
                        }}>Cancel</button>
                        <button className="sa-btn" onClick={() => handleSavePlugin(newPlugin)} disabled={pluginSaving}>
                          {pluginSaving ? 'Saving…' : 'Add Plugin'}
                        </button>
                      </div>
                    </div>
                  </div>
                ) : (
                  <div className="plugin-row plugin-row--divider">
                    <button className="sa-btn" style={{ width: '100%' }} onClick={() => setShowAddPlugin(true)}>
                      + Add Plugin
                    </button>
                  </div>
                )}

                {pluginsList.length > 1 && (
                  <div className="plugin-row plugin-row--divider">
                    <div className="plugin-info">
                      <span className="plugin-name">Default for "Ask…"</span>
                      <span className="ai-row-sub">Provider used by the freeform ask bar</span>
                    </div>
                    <select
                      className="storage-select"
                      value={settings?.default_plugin_id ?? ''}
                      onChange={e => handleSetDefaultPlugin(e.target.value || null)}
                    >
                      {pluginsList.map(p => (
                        <option key={p.id} value={p.id}>{p.name}</option>
                      ))}
                    </select>
                  </div>
                )}
              </div>
              <p className="storage-hint">
                Requires an API key for the plugin's provider — set it in the AI / LLM section above.
                Use <code>{'{{selection}}'}</code> in templates to insert the selected transcript text.
              </p>
            </div>
          )}
        </section>

      </div>
    </div>
  )
}
