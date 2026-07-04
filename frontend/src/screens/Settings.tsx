import { useState, useEffect } from 'react'
import { invoke } from '@tauri-apps/api/core'
import { listen } from '@tauri-apps/api/event'
import { open as openDialog } from '@tauri-apps/plugin-dialog'
import './Settings.css'

type EngineChoice = 'WhisperTiny' | 'WhisperBase' | 'WhisperLargeV3Turbo' | 'MoonshineTiny'

interface ModelUiState {
  status: 'ready' | 'needs_download' | 'downloading' | 'error'
  files_done?: number
  total?: number
  current?: string
  message?: string
}

interface ModelStateEntry {
  choice: EngineChoice
  state: ModelUiState
  size_hint: string
}

interface PermissionStatus {
  microphone: boolean
  screen_recording: boolean
}

interface SettingsData {
  selected_apps: string[]
  confirmed_engine: EngineChoice
  onboarding_complete: boolean
}

interface RunningApp {
  bundle_id: string
  name: string
}

const MODEL_META: Record<EngineChoice, { name: string; params: string }> = {
  WhisperTiny: { name: 'Whisper Tiny', params: '39M params' },
  WhisperBase: { name: 'Whisper Base', params: '74M params' },
  WhisperLargeV3Turbo: { name: 'Whisper Large v3 Turbo', params: '809M params' },
  MoonshineTiny: { name: 'Moonshine Tiny', params: '27M params' },
}

interface Props {
  onToast: (msg: string) => void
  transcriptVariant: 'toolbar' | 'minimal'
  onSetVariant: (v: 'toolbar' | 'minimal') => void
}

export default function Settings({ onToast, transcriptVariant, onSetVariant }: Props) {
  const [expanded, setExpanded] = useState({
    model: true,
    capture: true,
    permissions: true,
    storage: true,
  })
  const [settings, setSettings] = useState<SettingsData | null>(null)
  const [modelStates, setModelStates] = useState<ModelStateEntry[]>([])
  const [runningApps, setRunningApps] = useState<RunningApp[]>([])
  const [search, setSearch] = useState('')
  const [refreshing, setRefreshing] = useState(false)
  const [storageChoice, setStorageChoice] = useState<'documents' | 'icloud' | 'custom'>('documents')
  const [customFolder, setCustomFolder] = useState<string | null>(null)
  const [perms, setPerms] = useState<PermissionStatus | null>(null)

  useEffect(() => {
    invoke<SettingsData>('get_settings').then(setSettings)
    invoke<ModelStateEntry[]>('get_model_states').then(setModelStates)
    invoke<RunningApp[]>('list_running_apps').then(setRunningApps)
    invoke<PermissionStatus>('check_permissions').then(setPerms).catch(() => {})
  }, [])

  useEffect(() => {
    const unlistenProgress = listen<{
      choice: EngineChoice
      files_done: number
      total: number
      current_file: string
    }>('model-progress', (event) => {
      const { choice, files_done, total, current_file } = event.payload
      setModelStates(prev =>
        prev.map(m =>
          m.choice === choice
            ? { ...m, state: { status: 'downloading', files_done, total, current: current_file } }
            : m
        )
      )
    })

    const unlistenReady = listen<{ choice: EngineChoice }>('model-ready', (event) => {
      setModelStates(prev =>
        prev.map(m =>
          m.choice === event.payload.choice ? { ...m, state: { status: 'ready' } } : m
        )
      )
    })

    const unlistenError = listen<{ choice: EngineChoice; message: string }>('model-error', (event) => {
      setModelStates(prev =>
        prev.map(m =>
          m.choice === event.payload.choice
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

  async function handleDownload(choice: EngineChoice) {
    setModelStates(prev =>
      prev.map(m =>
        m.choice === choice ? { ...m, state: { status: 'downloading', files_done: 0, total: 0 } } : m
      )
    )
    try {
      await invoke('download_model', { choice })
    } catch (e) {
      setModelStates(prev =>
        prev.map(m => m.choice === choice ? { ...m, state: { status: 'needs_download' } } : m)
      )
      onToast(String(e))
    }
  }

  async function handleDelete(choice: EngineChoice) {
    try {
      await invoke('delete_model', { choice })
      setModelStates(prev =>
        prev.map(m => m.choice === choice ? { ...m, state: { status: 'needs_download' } } : m)
      )
      onToast('Model deleted.')
    } catch (e) {
      onToast(String(e))
    }
  }

  async function handleSwap(choice: EngineChoice) {
    if (!settings) return
    try {
      await invoke('swap_engine', { choice })
      setSettings({ ...settings, confirmed_engine: choice })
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

  async function handleOpenSystemSettings(section: string) {
    try {
      await invoke('open_system_settings', { section })
    } catch {
      // best-effort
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

  const activeModelEntry = modelStates.find(m => m.choice === settings?.confirmed_engine)
  const activeModelName = activeModelEntry ? MODEL_META[activeModelEntry.choice]?.name : '—'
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
                const meta = MODEL_META[entry.choice]
                const { status } = entry.state
                const isActive = settings?.confirmed_engine === entry.choice
                const pct =
                  status === 'downloading' && entry.state.total
                    ? Math.round(((entry.state.files_done ?? 0) / entry.state.total) * 100)
                    : null

                return (
                  <div
                    key={entry.choice}
                    className={[
                      'model-row',
                      i > 0 && 'model-row--divider',
                      status === 'ready' && !isActive && 'model-row--selectable',
                    ]
                      .filter(Boolean)
                      .join(' ')}
                    onClick={() => status === 'ready' && !isActive && handleSwap(entry.choice)}
                  >
                    <span className="model-check">{status === 'ready' && isActive ? '✓' : ''}</span>
                    <div className="model-info">
                      <div className="model-name-row">
                        <span className="model-name">{meta?.name ?? entry.choice}</span>
                        {status === 'ready' && <span className="model-badge">Installed</span>}
                      </div>
                      <span className="model-meta">
                        {meta?.params} · {entry.size_hint}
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
                        <button className="sa-btn" onClick={() => handleDownload(entry.choice)}>
                          ↓ Download
                        </button>
                      )}
                      {status === 'downloading' && (
                        <button className="sa-btn sa-btn--muted">Cancel</button>
                      )}
                      {status === 'ready' && (
                        <button
                          className="sa-btn sa-btn--delete"
                          onClick={() => handleDelete(entry.choice)}
                        >
                          Delete
                        </button>
                      )}
                    </div>
                  </div>
                )
              })}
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
              onChange={e => onSetVariant(e.target.value as 'toolbar' | 'minimal')}
            >
              <option value="toolbar">Toolbar</option>
              <option value="minimal">Minimal</option>
            </select>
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
              <p className="storage-hint">
                Transcripts are saved locally as .txt with speaker labels. Nothing leaves your Mac.
              </p>
            </div>
          )}
        </section>

      </div>
    </div>
  )
}
