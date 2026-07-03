import './TitleBar.css'

interface Props {
  statusText: string
  screen: 'transcript' | 'settings' | 'onboarding'
  dark: boolean
  transcriptVariant: 'toolbar' | 'minimal'
  onToggleDark: () => void
  onToggleVariant: () => void
  onGoSettings: () => void
  onGoTranscript: () => void
}

export default function TitleBar({ statusText, screen, dark, transcriptVariant, onToggleDark, onToggleVariant, onGoSettings, onGoTranscript }: Props) {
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
            <button className="titlebar-btn" onClick={onToggleVariant} title="Toggle transcript layout">
              {transcriptVariant === 'toolbar' ? 'Minimal' : 'Toolbar'}
            </button>
            <button className="titlebar-btn" onClick={onGoSettings}>Settings</button>
          </>
        )}
        {screen === 'settings' && (
          <button className="titlebar-btn titlebar-btn--accent" onClick={onGoTranscript}>Done</button>
        )}
      </div>
    </div>
  )
}
