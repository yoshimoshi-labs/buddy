import { useCallback, useEffect, useState } from 'react'
import { invoke } from '@tauri-apps/api/core'
import './styles/tokens.css'
import TitleBar from './components/TitleBar'
import Toast from './components/Toast'
import Transcript from './screens/Transcript'
import Settings from './screens/Settings'
import Sessions from './screens/Sessions'
import Onboarding from './modals/Onboarding'
import type { RecordingPhase } from './session/types'
import './App.css'

type Screen = 'transcript' | 'settings' | 'sessions'

const STATUS_TEXT: Record<RecordingPhase, string> = {
  idle: 'Ready',
  recording: 'Recording…',
  paused: 'Paused',
}

export default function App() {
  const [screen, setScreen] = useState<Screen | null>(null)
  const [showOnboarding, setShowOnboarding] = useState(false)
  const [onboardingMode, setOnboardingMode] = useState<'setup' | 'status'>('setup')
  const [dark, setDark] = useState(false)
  const [transcriptVariant, setTranscriptVariant] = useState<'toolbar' | 'minimal'>('toolbar')
  const [allowEditing, setAllowEditing] = useState(false)
  const [recordingPhase, setRecordingPhase] = useState<RecordingPhase>('idle')
  const [toast, setToast] = useState<string | null>(null)
  const [wordCount, setWordCount] = useState(0)

  useEffect(() => {
    invoke<{ onboarding_complete: boolean; allow_editing: boolean; transcript_variant: string }>('get_settings')
      .then(s => {
        setScreen('transcript')
        setAllowEditing(s.allow_editing ?? false)
        setTranscriptVariant((s.transcript_variant as 'toolbar' | 'minimal') ?? 'toolbar')
        if (!s.onboarding_complete) {
          setOnboardingMode('setup')
          setShowOnboarding(true)
        } else if (localStorage.getItem('hide_onboarding_modal') !== 'true') {
          setOnboardingMode('status')
          setShowOnboarding(true)
        }
      })
      .catch(() => setScreen('transcript'))
  }, [])

  // Apply dark theme to document root so tokens.css vars cascade everywhere
  useEffect(() => {
    document.documentElement.setAttribute('data-theme', dark ? 'dark' : '')
  }, [dark])

  const showToast = useCallback((msg: string) => setToast(msg), [])
  const dismissToast = useCallback(() => setToast(null), [])

  const statusText = STATUS_TEXT[recordingPhase] ?? 'Ready'
  const showFooter = recordingPhase === 'recording' || recordingPhase === 'paused'
  const statusDotColor = recordingPhase === 'recording' ? '#30d158' : 'var(--subtext)'

  if (screen === null) return null

  return (
    <div className="app" data-theme={dark ? 'dark' : undefined}>
      <TitleBar
        statusText={statusText}
        screen={screen ?? 'transcript'}
        dark={dark}
        onToggleDark={() => setDark(d => !d)}
        onGoSettings={() => setScreen('settings')}
        onGoTranscript={() => setScreen('transcript')}
        onGoSessions={() => setScreen('sessions')}
      />

      <div className="app-content">
        <div style={{ display: screen === 'transcript' ? 'contents' : 'none' }}>
          <Transcript onToast={showToast} onPhaseChange={setRecordingPhase} onWordCountChange={setWordCount} variant={transcriptVariant} allowEditing={allowEditing} />
        </div>
        <div style={{ display: screen === 'settings' ? 'contents' : 'none' }}>
          <Settings onToast={showToast} transcriptVariant={transcriptVariant} onSetVariant={setTranscriptVariant} allowEditing={allowEditing} onSetAllowEditing={setAllowEditing} />
        </div>
        {screen === 'sessions' && (
          <Sessions onToast={showToast} onRestore={() => setScreen('transcript')} />
        )}
      </div>

      {showFooter && (
        <div className="app-footer">
          <span className="app-footer-dot" style={{ background: statusDotColor }} />
          <span>{statusText}</span>
          <div style={{ flex: 1 }} />
          <span>{wordCount} words</span>
        </div>
      )}

      {showOnboarding && (
        <Onboarding
          mode={onboardingMode}
          onToast={showToast}
          onComplete={() => setShowOnboarding(false)}
        />
      )}

      <Toast message={toast} onDismiss={dismissToast} />
    </div>
  )
}
