import { useCallback, useEffect, useRef, useState } from 'react'
import { useSettings } from './contexts/SettingsContext'
import './styles/tokens.css'
import TitleBar from './components/TitleBar'
import Toast from './components/Toast'
import Transcript from './screens/Transcript'
import Settings from './screens/Settings'
import Sessions from './screens/Sessions'
import FileTranscribe from './screens/FileTranscribe'
import Onboarding from './modals/Onboarding'
import { useFileTranscription } from './hooks/useFileTranscription'
import { useFolderWatch } from './hooks/useFolderWatch'
import type { RecordingPhase } from './session/types'
import './App.css'

/** The two home tabs live side by side in a sliding track. */
type Tab = 'transcript' | 'files'
/** Full-screen views layered over the home tabs. */
type View = 'home' | 'settings' | 'sessions'

const STATUS_TEXT: Record<RecordingPhase, string> = {
  idle: 'Ready',
  recording: 'Recording…',
  paused: 'Paused',
}

export default function App() {
  const { settings } = useSettings()
  const [view, setView] = useState<View | null>(null)
  const [tab, setTab] = useState<Tab>('transcript')
  const [showOnboarding, setShowOnboarding] = useState(false)
  const [onboardingMode, setOnboardingMode] = useState<'setup' | 'status'>('setup')
  const [dark, setDark] = useState(false)
  const [recordingPhase, setRecordingPhase] = useState<RecordingPhase>('idle')
  const [toast, setToast] = useState<string | null>(null)
  const [wordCount, setWordCount] = useState(0)
  const onboardingDecided = useRef(false)
  const fileTx = useFileTranscription()
  const folderWatch = useFolderWatch()

  // Reveal the app immediately; onboarding is decided once settings arrive.
  useEffect(() => { setView('home') }, [])

  useEffect(() => {
    if (settings === null || onboardingDecided.current) return
    onboardingDecided.current = true
    if (!settings.onboarding_complete) {
      setOnboardingMode('setup')
      setShowOnboarding(true)
    } else if (localStorage.getItem('hide_onboarding_modal') !== 'true') {
      setOnboardingMode('status')
      setShowOnboarding(true)
    }
  }, [settings])

  // Apply dark theme to document root so tokens.css vars cascade everywhere
  useEffect(() => {
    document.documentElement.setAttribute('data-theme', dark ? 'dark' : '')
  }, [dark])

  const showToast = useCallback((msg: string) => setToast(msg), [])
  const dismissToast = useCallback(() => setToast(null), [])

  const statusText = STATUS_TEXT[recordingPhase] ?? 'Ready'
  const showFooter = recordingPhase === 'recording' || recordingPhase === 'paused'
  const statusDotColor = recordingPhase === 'recording' ? '#30d158' : 'var(--subtext)'

  if (view === null) return null

  return (
    <div className="app" data-theme={dark ? 'dark' : undefined}>
      <TitleBar
        statusText={statusText}
        recordingPhase={recordingPhase}
        view={view}
        activeTab={tab}
        dark={dark}
        onToggleDark={() => setDark(d => !d)}
        onSelectTab={setTab}
        onGoSettings={() => setView('settings')}
        onGoSessions={() => setView('sessions')}
        onDone={() => setView('home')}
      />

      <div className="app-content">
        {/* Home tabs — Transcript and Files ride a horizontal sliding track. */}
        <div style={{ display: view === 'home' ? 'contents' : 'none' }}>
          <div className="tab-viewport">
            <div className="tab-track" data-tab={tab}>
              <div className="tab-panel">
                <Transcript
                  onToast={showToast}
                  onPhaseChange={setRecordingPhase}
                  onWordCountChange={setWordCount}
                  recordingBlocked={fileTx.active}
                />
              </div>
              <div className="tab-panel">
                <FileTranscribe
                  onToast={showToast}
                  files={fileTx}
                  watch={folderWatch}
                  recordingActive={recordingPhase !== 'idle'}
                />
              </div>
            </div>
          </div>
        </div>
        <div style={{ display: view === 'settings' ? 'contents' : 'none' }}>
          <Settings onToast={showToast} />
        </div>
        {view === 'sessions' && (
          <Sessions
            onToast={showToast}
            onRestore={() => { setTab('transcript'); setView('home') }}
          />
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
