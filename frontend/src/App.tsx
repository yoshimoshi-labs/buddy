import { useCallback, useEffect, useState } from 'react'
import { invoke } from '@tauri-apps/api/core'
import './styles/tokens.css'
import TitleBar from './components/TitleBar'
import Toast from './components/Toast'
import Transcript from './screens/Transcript'
import Settings from './screens/Settings'
import Sessions from './screens/Sessions'
import Onboarding from './screens/Onboarding'
import type { RecordingPhase } from './session/types'
import './App.css'

type Screen = 'transcript' | 'settings' | 'sessions' | 'onboarding'

const STATUS_TEXT: Record<RecordingPhase, string> = {
  idle: 'Ready',
  recording: 'Recording…',
  paused: 'Paused',
}

export default function App() {
  const [screen, setScreen] = useState<Screen | null>(null)
  const [dark, setDark] = useState(false)
  const [transcriptVariant, setTranscriptVariant] = useState<'toolbar' | 'minimal'>('toolbar')
  const [allowEditing, setAllowEditing] = useState(false)
  const [recordingPhase, setRecordingPhase] = useState<RecordingPhase>('idle')
  const [toast, setToast] = useState<string | null>(null)

  useEffect(() => {
    invoke<{ onboarding_complete: boolean; allow_editing: boolean; transcript_variant: string }>('get_settings')
      .then(s => {
        setScreen(s.onboarding_complete ? 'transcript' : 'onboarding')
        setAllowEditing(s.allow_editing ?? false)
        setTranscriptVariant((s.transcript_variant as 'toolbar' | 'minimal') ?? 'toolbar')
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

  if (screen === null) return null

  return (
    <div className="app" data-theme={dark ? 'dark' : undefined}>
      {screen !== 'onboarding' && (
        <TitleBar
          statusText={statusText}
          screen={screen}
          dark={dark}
          onToggleDark={() => setDark(d => !d)}
          onGoSettings={() => setScreen('settings')}
          onGoTranscript={() => setScreen('transcript')}
          onGoSessions={() => setScreen('sessions')}
        />
      )}

      <div className="app-content">
        {screen === 'onboarding' ? (
          <Onboarding onToast={showToast} onComplete={() => setScreen('transcript')} />
        ) : (
          <>
            <div style={{ display: screen === 'transcript' ? 'contents' : 'none' }}>
              <Transcript onToast={showToast} onPhaseChange={setRecordingPhase} variant={transcriptVariant} allowEditing={allowEditing} />
            </div>
            <div style={{ display: screen === 'settings' ? 'contents' : 'none' }}>
              <Settings onToast={showToast} transcriptVariant={transcriptVariant} onSetVariant={setTranscriptVariant} allowEditing={allowEditing} onSetAllowEditing={setAllowEditing} />
            </div>
            {screen === 'sessions' && (
              <Sessions onToast={showToast} />
            )}
          </>
        )}
      </div>

      <Toast message={toast} onDismiss={dismissToast} />
    </div>
  )
}
