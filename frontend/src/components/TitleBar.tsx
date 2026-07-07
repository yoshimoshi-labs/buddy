import './TitleBar.css'

interface Props {
  statusText: string
  screen: 'transcript' | 'settings' | 'sessions' | 'onboarding'
  dark: boolean
  onToggleDark: () => void
  onGoSettings: () => void
  onGoTranscript: () => void
  onGoSessions: () => void
}

export default function TitleBar({ statusText, screen, dark, onToggleDark, onGoSettings, onGoTranscript, onGoSessions }: Props) {
  return (
    <div className="titlebar">
      {/* Traffic light spacer — Tauri Overlay renders native buttons here */}
      <div className="titlebar-traffic-spacer" />

      <div className="titlebar-title">
        <span className="titlebar-name">Buddy</span>
        <span className="titlebar-status">{statusText}</span>
      </div>

      <div className="titlebar-spacer" />

      <div className="titlebar-actions">
        <button className="titlebar-btn" onClick={onToggleDark}>
          {dark ? 'Light' : 'Dark'}
        </button>
        {screen === 'transcript' && (
          <>
            <button className="titlebar-btn" onClick={onGoSessions}>Sessions</button>
            <button className="titlebar-btn" onClick={onGoSettings}>Settings</button>
          </>
        )}
        {screen === 'sessions' && (
          <button className="titlebar-btn titlebar-btn--accent" onClick={onGoTranscript}>Done</button>
        )}
        {screen === 'settings' && (
          <button className="titlebar-btn titlebar-btn--accent" onClick={onGoTranscript}>Done</button>
        )}
      </div>
    </div>
  )
}
