import { useState, useEffect } from 'react'
import { invoke } from '@tauri-apps/api/core'
import { listen } from '@tauri-apps/api/event'
import './Onboarding.css'

type EngineChoice = 'WhisperTiny' | 'WhisperBase' | 'WhisperLargeV3Turbo' | 'MoonshineTiny'

interface ModelUiState {
  status: 'ready' | 'needs_download' | 'downloading' | 'error'
  files_done?: number
  total?: number
  message?: string
}

interface ModelStateEntry {
  choice: EngineChoice
  state: ModelUiState
  size_hint: string
}

const MODEL_META: Record<EngineChoice, { name: string; params: string }> = {
  WhisperTiny: { name: 'Whisper Tiny', params: '39M params' },
  WhisperBase: { name: 'Whisper Base', params: '74M params' },
  WhisperLargeV3Turbo: { name: 'Whisper Large v3 Turbo', params: '809M params' },
  MoonshineTiny: { name: 'Moonshine Tiny', params: '27M params' },
}

const TOTAL_STEPS = 5

interface PermissionStatus {
  microphone: boolean
  screen_recording: boolean
}

interface Props {
  onComplete: () => void
  onToast: (msg: string) => void
}

export default function Onboarding({ onComplete, onToast }: Props) {
  const [step, setStep] = useState(0)
  const [modelStates, setModelStates] = useState<ModelStateEntry[]>([])
  const [perms, setPerms] = useState<PermissionStatus>({ microphone: false, screen_recording: false })

  const hasReadyModel = modelStates.some(m => m.state.status === 'ready')

  useEffect(() => {
    invoke<ModelStateEntry[]>('get_model_states').then(setModelStates).catch(() => {})
  }, [])

  useEffect(() => {
    if (step !== 1 && step !== 2) return
    const check = () => invoke<PermissionStatus>('check_permissions').then(setPerms).catch(() => {})
    check()
    const id = setInterval(check, 2000)
    return () => clearInterval(id)
  }, [step])

  useEffect(() => {
    const up = listen<{ choice: EngineChoice; files_done: number; total: number; current_file: string }>(
      'model-progress', e => {
        const { choice, files_done, total } = e.payload
        setModelStates(prev => prev.map(m =>
          m.choice === choice ? { ...m, state: { status: 'downloading', files_done, total } } : m
        ))
      }
    )
    const ur = listen<{ choice: EngineChoice }>('model-ready', e => {
      setModelStates(prev => prev.map(m =>
        m.choice === e.payload.choice ? { ...m, state: { status: 'ready' } } : m
      ))
    })
    const ue = listen<{ choice: EngineChoice; message: string }>('model-error', e => {
      setModelStates(prev => prev.map(m =>
        m.choice === e.payload.choice ? { ...m, state: { status: 'error', message: e.payload.message } } : m
      ))
    })
    return () => { up.then(u => u()); ur.then(u => u()); ue.then(u => u()) }
  }, [])

  async function handleDownload(choice: EngineChoice) {
    setModelStates(prev => prev.map(m =>
      m.choice === choice ? { ...m, state: { status: 'downloading', files_done: 0, total: 0 } } : m
    ))
    try {
      await invoke('download_model', { choice })
    } catch (e) {
      setModelStates(prev => prev.map(m =>
        m.choice === choice ? { ...m, state: { status: 'needs_download' } } : m
      ))
      onToast(String(e))
    }
  }

  async function handleOpenSettings(section: string) {
    try { await invoke('open_system_settings', { section }) } catch {}
  }

  async function handleComplete() {
    try {
      const current = await invoke<Record<string, unknown>>('get_settings')
      await invoke('save_settings', { newSettings: { ...current, onboarding_complete: true } })
    } catch (e) {
      onToast(String(e))
    }
    onComplete()
  }

  const next = () => setStep(s => Math.min(s + 1, TOTAL_STEPS - 1))
  const back = () => setStep(s => Math.max(s - 1, 0))

  return (
    <div className="onboarding-screen">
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
          {step === 4 && <StepDone onComplete={handleComplete} onBack={back} />}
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
  onDownload: (c: EngineChoice) => void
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
          const meta = MODEL_META[entry.choice]
          const { status } = entry.state
          const pct =
            status === 'downloading' && entry.state.total
              ? Math.round(((entry.state.files_done ?? 0) / entry.state.total) * 100)
              : null
          return (
            <div key={entry.choice} className={`ob-model-row${i > 0 ? ' ob-model-row--divider' : ''}`}>
              <div className="ob-model-info">
                <span className="ob-model-name">{meta?.name ?? entry.choice}</span>
                <span className="ob-model-meta">{meta?.params} · {entry.size_hint}</span>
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
                  <button className="ob-action-btn" onClick={() => onDownload(entry.choice)}>
                    ↓ Download
                  </button>
                )}
                {status === 'downloading' && (
                  <button className="ob-action-btn ob-action-btn--muted">Downloading…</button>
                )}
                {status === 'error' && (
                  <button className="ob-action-btn" onClick={() => onDownload(entry.choice)}>Retry</button>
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
