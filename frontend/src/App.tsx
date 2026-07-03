import { useCallback, useEffect, useState } from 'react'
import './styles/tokens.css'
import TitleBar from './components/TitleBar'
import Toast from './components/Toast'
import Transcript from './screens/Transcript'
import Settings from './screens/Settings'
import type { RecordingPhase } from './hooks/useTranscript'
import './App.css'

type Screen = 'transcript' | 'settings' | 'onboarding'

const STATUS_TEXT: Record<RecordingPhase, string> = {
  idle: 'Ready',
  recording: 'Recording…',
  paused: 'Paused',
}

export default function App() {
  const [screen, setScreen] = useState<Screen>('transcript')
  const [dark, setDark] = useState(false)
  const [transcriptVariant, setTranscriptVariant] = useState<'toolbar' | 'minimal'>('toolbar')
  const [recordingPhase, setRecordingPhase] = useState<RecordingPhase>('idle')
  const [toast, setToast] = useState<string | null>(null)

  // Apply dark theme to document root so tokens.css vars cascade everywhere
  useEffect(() => {
    document.documentElement.setAttribute('data-theme', dark ? 'dark' : '')
  }, [dark])

  const showToast = useCallback((msg: string) => setToast(msg), [])
  const dismissToast = useCallback(() => setToast(null), [])

  const statusText = STATUS_TEXT[recordingPhase] ?? 'Ready'

  return (
    <div className="app" data-theme={dark ? 'dark' : undefined}>
      <TitleBar
        statusText={statusText}
        screen={screen === 'onboarding' ? 'transcript' : screen}
        dark={dark}
        transcriptVariant={transcriptVariant}
        onToggleDark={() => setDark(d => !d)}
        onToggleVariant={() => setTranscriptVariant(v => v === 'toolbar' ? 'minimal' : 'toolbar')}
        onGoSettings={() => setScreen('settings')}
        onGoTranscript={() => setScreen('transcript')}
      />

      <div className="app-content">
        {screen === 'transcript' && (
          <Transcript onToast={showToast} onPhaseChange={setRecordingPhase} variant={transcriptVariant} />
        )}
        {screen === 'settings' && (
          <Settings onToast={showToast} />
        )}
      </div>

      <Toast message={toast} onDismiss={dismissToast} />
    </div>
  )
}
