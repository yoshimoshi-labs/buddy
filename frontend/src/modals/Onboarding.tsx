import { useState, useEffect } from 'react'
import { invoke } from '@tauri-apps/api/core'
import { listen } from '@tauri-apps/api/event'
import { useSettings } from '../hooks/useSettings'
import './Onboarding.css'

interface ModelUiState {
  status: 'ready' | 'needs_download' | 'downloading' | 'error'
  files_done?: number
  total?: number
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

const TOTAL_STEPS = 5

interface PermissionStatus {
  microphone: boolean
  screen_recording: boolean
}

interface Props {
  mode: 'setup' | 'status'
  onComplete: () => void
  onToast: (msg: string) => void
}

export default function Onboarding({ mode, onComplete, onToast }: Props) {
  const { settings, refresh } = useSettings()
  const [step, setStep] = useState(0)
  const [modelStates, setModelStates] = useState<ModelStateEntry[]>([])
  const [perms, setPerms] = useState<PermissionStatus>({ microphone: false, screen_recording: false })
  const [dontShowAgain, setDontShowAgain] = useState(false)

  const hasReadyModel = modelStates.some(m => m.state.status === 'ready')

  useEffect(() => {
    invoke<ModelStateEntry[]>('get_model_states').then(setModelStates).catch(() => {})
  }, [])

  useEffect(() => {
    if (mode === 'status' || step === 1 || step === 2) {
      const check = () => invoke<PermissionStatus>('check_permissions').then(setPerms).catch(() => {})
      check()
      const id = setInterval(check, 2000)
      return () => clearInterval(id)
    }
  }, [step, mode])

  useEffect(() => {
    const up = listen<{ model_id: string; files_done: number; total: number; current_file: string }>(
      'model-progress', e => {
        const { model_id, files_done, total } = e.payload
        setModelStates(prev => prev.map(m =>
          m.id === model_id ? { ...m, state: { status: 'downloading', files_done, total } } : m
        ))
      }
    )
    const ur = listen<{ model_id: string }>('model-ready', e => {
      setModelStates(prev => prev.map(m =>
        m.id === e.payload.model_id ? { ...m, state: { status: 'ready' } } : m
      ))
    })
    const ue = listen<{ model_id: string; message: string }>('model-error', e => {
      setModelStates(prev => prev.map(m =>
        m.id === e.payload.model_id ? { ...m, state: { status: 'error', message: e.payload.message } } : m
      ))
    })
    return () => { up.then(u => u()); ur.then(u => u()); ue.then(u => u()) }
  }, [])

  async function handleDownload(modelId: string) {
    setModelStates(prev => prev.map(m =>
      m.id === modelId ? { ...m, state: { status: 'downloading', files_done: 0, total: 0 } } : m
    ))
    try {
      await invoke('download_model', { modelId })
    } catch (e) {
      setModelStates(prev => prev.map(m =>
        m.id === modelId ? { ...m, state: { status: 'needs_download' } } : m
      ))
      onToast(String(e))
    }
  }

  async function handleOpenSettings(section: string) {
    try { await invoke('open_system_settings', { section }) } catch {}
  }

  async function handleComplete(hideModal?: boolean) {
    try {
      if (mode === 'setup' && settings) {
        await invoke('save_settings', { newSettings: { ...settings, onboarding_complete: true } })
        await refresh()
      }
      if (hideModal) localStorage.setItem('hide_onboarding_modal', 'true')
    } catch (e) {
      onToast(String(e))
    }
    onComplete()
  }

  const next = () => setStep(s => Math.min(s + 1, TOTAL_STEPS - 1))
  const back = () => setStep(s => Math.max(s - 1, 0))

  if (mode === 'status') {
    return (
      <div className="onboarding-overlay">
        <div className="onboarding-card">
          <div className="onboarding-body">
            <StatusSummary
              perms={perms}
              modelStates={modelStates}
              dontShowAgain={dontShowAgain}
              onDontShowAgainChange={setDontShowAgain}
              onClose={() => handleComplete(dontShowAgain)}
            />
          </div>
        </div>
      </div>
    )
  }

  return (
    <div className="onboarding-overlay">
      <div className="onboarding-card">
        <div className="onboarding-dots">
          {Array.from({ length: TOTAL_STEPS }, (_, i) => (
            <div key={i} className={`onboarding-dot${i === step ? ' active' : i < step ? ' done' : ''}`} />
          ))}
        </div>

        <div className="onboarding-body">
          {step === 0 && <StepWelcome onNext={next} />}
          {step === 1 && (
            <StepMic
              granted={perms.microphone}
              onOpen={() => handleOpenSettings('microphone')}
              onNext={next}
              onBack={back}
            />
          )}
          {step === 2 && (
            <StepScreen
              granted={perms.screen_recording}
              onOpen={() => handleOpenSettings('screen-recording')}
              onNext={next}
              onBack={back}
            />
          )}
          {step === 3 && (
            <StepModel
              modelStates={modelStates}
              onDownload={handleDownload}
              onNext={next}
              onBack={back}
              hasReadyModel={hasReadyModel}
            />
          )}
          {step === 4 && <StepDone onComplete={() => handleComplete(false)} onBack={back} />}
        </div>
      </div>
    </div>
  )
}

function StepWelcome({ onNext }: { onNext: () => void }) {
  return (
    <div className="ob-step">
      <div className="ob-icon ob-icon--wave">
        <div className="ob-wave-bar" />
        <div className="ob-wave-bar" />
        <div className="ob-wave-bar" />
        <div className="ob-wave-bar" />
        <div className="ob-wave-bar" />
      </div>
      <h2 className="ob-title">Welcome to Buddy</h2>
      <p className="ob-desc">
        Buddy transcribes your microphone and system audio in real time — fully on-device, nothing leaves your Mac.
      </p>
      <div className="ob-actions ob-actions--center">
        <button className="ob-btn-primary" onClick={onNext}>Get Started</button>
      </div>
    </div>
  )
}

function StepMic({
  granted, onOpen, onNext, onBack,
}: { granted: boolean; onOpen: () => void; onNext: () => void; onBack: () => void }) {
  return (
    <div className="ob-step">
      <div className={`ob-icon ob-icon--mic${granted ? ' ob-icon--granted' : ''}`}>
        <div className="ob-mic-body" />
        <div className="ob-mic-stand" />
      </div>
      <h2 className="ob-title">Microphone Access</h2>
      <div className={`ob-perm-badge${granted ? ' ob-perm-badge--granted' : ''}`}>
        {granted ? '✓ Permission granted' : 'Permission not yet granted'}
      </div>
      <p className="ob-desc">
        {granted
          ? 'Buddy can access your microphone. You\'re ready to continue.'
          : 'Buddy needs microphone access to transcribe your voice. Open System Settings, grant permission, then return here.'}
      </p>
      <div className="ob-actions">
        <button className="ob-btn-secondary" onClick={onBack}>Back</button>
        <div className="ob-spacer" />
        {!granted && (
          <button className="ob-btn-secondary" onClick={onOpen}>Open System Settings</button>
        )}
        <button className="ob-btn-primary" onClick={onNext}>Continue</button>
      </div>
    </div>
  )
}

function StepScreen({
  granted, onOpen, onNext, onBack,
}: { granted: boolean; onOpen: () => void; onNext: () => void; onBack: () => void }) {
  return (
    <div className="ob-step">
      <div className={`ob-icon ob-icon--screen${granted ? ' ob-icon--granted' : ''}`}>
        <div className="ob-screen-body">
          <div className="ob-screen-line" />
          <div className="ob-screen-line" />
          <div className="ob-screen-line" />
        </div>
        <div className="ob-screen-stand" />
      </div>
      <h2 className="ob-title">Screen Recording</h2>
      <div className={`ob-perm-badge${granted ? ' ob-perm-badge--granted' : ''}`}>
        {granted ? '✓ Permission granted' : 'Permission not yet granted'}
      </div>
      <p className="ob-desc">
        {granted
          ? 'Screen Recording access is enabled. Buddy can capture system audio from other apps.'
          : 'To capture system audio from other apps, Buddy needs Screen Recording permission. Grant it in System Settings, then return here.'}
      </p>
      <div className="ob-actions">
        <button className="ob-btn-secondary" onClick={onBack}>Back</button>
        <div className="ob-spacer" />
        {!granted && (
          <button className="ob-btn-secondary" onClick={onOpen}>Open System Settings</button>
        )}
        <button className="ob-btn-primary" onClick={onNext}>Continue</button>
      </div>
    </div>
  )
}

function StepModel({
  modelStates, onDownload, onNext, onBack, hasReadyModel,
}: {
  modelStates: ModelStateEntry[]
  onDownload: (modelId: string) => void
  onNext: () => void
  onBack: () => void
  hasReadyModel: boolean
}) {
  return (
    <div className="ob-step">
      <h2 className="ob-title">Download a Model</h2>
      <p className="ob-desc">
        Buddy uses on-device AI to transcribe speech. Pick a model — Whisper Tiny is fast, Large v3 Turbo is more accurate.
      </p>
      <div className="ob-model-list">
        {modelStates.map((entry, i) => {
          const { status } = entry.state
          const pct =
            status === 'downloading' && entry.state.total
              ? Math.round(((entry.state.files_done ?? 0) / entry.state.total) * 100)
              : null
          return (
            <div key={entry.id} className={`ob-model-row${i > 0 ? ' ob-model-row--divider' : ''}`}>
              <div className="ob-model-info">
                <span className="ob-model-name">{entry.display}</span>
                <span className="ob-model-meta">{entry.params} · {entry.size_hint}</span>
                {status === 'downloading' && (
                  <div className="ob-progress-row">
                    <div className={`ob-progress-track${pct === null ? ' indeterminate' : ''}`}>
                      <div className="ob-progress-fill" style={{ width: pct !== null ? `${pct}%` : undefined }} />
                    </div>
                    {pct !== null && <span className="ob-progress-pct">{pct}%</span>}
                  </div>
                )}
                {status === 'error' && <span className="ob-model-error">{entry.state.message}</span>}
              </div>
              <div className="ob-model-actions">
                {status === 'ready' && <span className="ob-model-ready">✓ Ready</span>}
                {status === 'needs_download' && (
                  <button className="ob-action-btn" onClick={() => onDownload(entry.id)}>
                    ↓ Download
                  </button>
                )}
                {status === 'downloading' && (
                  <button className="ob-action-btn ob-action-btn--muted">Downloading…</button>
                )}
                {status === 'error' && (
                  <button className="ob-action-btn" onClick={() => onDownload(entry.id)}>Retry</button>
                )}
              </div>
            </div>
          )
        })}
      </div>
      <div className="ob-actions">
        <button className="ob-btn-secondary" onClick={onBack}>Back</button>
        <div className="ob-spacer" />
        <button className="ob-btn-primary" onClick={onNext}>
          {hasReadyModel ? 'Continue' : 'Skip for now'}
        </button>
      </div>
    </div>
  )
}

function StatusSummary({
  perms, modelStates, dontShowAgain, onDontShowAgainChange, onClose,
}: {
  perms: PermissionStatus
  modelStates: ModelStateEntry[]
  dontShowAgain: boolean
  onDontShowAgainChange: (v: boolean) => void
  onClose: () => void
}) {
  const readyModel = modelStates.find(m => m.state.status === 'ready')
  return (
    <div className="ob-step ob-step--status">
      <h2 className="ob-title">Setup Status</h2>
      <div className="ob-status-list">
        <div className="ob-status-row">
          <span className="ob-status-label">Microphone</span>
          <span className={`ob-status-badge${perms.microphone ? ' ob-status-badge--ok' : ' ob-status-badge--warn'}`}>
            {perms.microphone ? '✓ Granted' : 'Not granted'}
          </span>
        </div>
        <div className="ob-status-row">
          <span className="ob-status-label">Screen Recording</span>
          <span className={`ob-status-badge${perms.screen_recording ? ' ob-status-badge--ok' : ' ob-status-badge--warn'}`}>
            {perms.screen_recording ? '✓ Granted' : 'Not granted'}
          </span>
        </div>
        <div className="ob-status-row">
          <span className="ob-status-label">Model</span>
          <span className={`ob-status-badge${readyModel ? ' ob-status-badge--ok' : ' ob-status-badge--warn'}`}>
            {readyModel ? `✓ ${readyModel.display}` : 'None downloaded'}
          </span>
        </div>
      </div>
      <label className="ob-dont-show">
        <input
          type="checkbox"
          checked={dontShowAgain}
          onChange={e => onDontShowAgainChange(e.target.checked)}
        />
        Don't show again
      </label>
      <div className="ob-actions ob-actions--center">
        <button className="ob-btn-primary" onClick={onClose}>Close</button>
      </div>
    </div>
  )
}

function StepDone({ onComplete, onBack }: { onComplete: () => void; onBack: () => void }) {
  return (
    <div className="ob-step">
      <div className="ob-icon ob-icon--check">
        <div className="ob-check-mark" />
      </div>
      <h2 className="ob-title">You're all set!</h2>
      <p className="ob-desc">
        Buddy is ready to transcribe. Press Start on the transcript screen to begin recording.
      </p>
      <div className="ob-actions">
        <button className="ob-btn-secondary" onClick={onBack}>Back</button>
        <div className="ob-spacer" />
        <button className="ob-btn-primary" onClick={onComplete}>Start Using Buddy</button>
      </div>
    </div>
  )
}
