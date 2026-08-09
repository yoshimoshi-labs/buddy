import { Sun, Moon, Settings, Check } from 'lucide-react'
import './TitleBar.css'

interface Props {
  statusText: string
  screen: 'transcript' | 'settings' | 'sessions' | 'files' | 'onboarding'
  dark: boolean
  onToggleDark: () => void
  onGoSettings: () => void
  onGoTranscript: () => void
  onGoSessions: () => void
  onGoFiles: () => void
}

export default function TitleBar({ statusText, screen, dark, onToggleDark, onGoSettings, onGoTranscript, onGoSessions, onGoFiles }: Props) {
  return (
    <div className="titlebar" data-tauri-drag-region>
      {/* Traffic light spacer — Tauri Overlay renders native buttons here */}
      <div className="titlebar-traffic-spacer" />

      <div className="titlebar-title">
        <span className="titlebar-name">Buddy</span>
        <span className="titlebar-status">{statusText}</span>
      </div>

      <div className="titlebar-spacer" />

      <div className="titlebar-actions">
        {screen === 'transcript' && (
          <button className="titlebar-btn" onClick={onGoFiles}>Files</button>
        )}
        {screen === 'transcript' && (
          <button className="titlebar-btn" onClick={onGoSessions}>Sessions</button>
        )}
        <button className="titlebar-btn titlebar-btn--icon" onClick={onToggleDark} title={dark ? 'Switch to light' : 'Switch to dark'}>
          {dark ? <Sun size={15} /> : <Moon size={15} />}
        </button>
        {screen === 'transcript' && (
          <button className="titlebar-btn titlebar-btn--icon" onClick={onGoSettings} title="Settings">
            <Settings size={15} />
          </button>
        )}
        {screen === 'sessions' && (
          <button className="titlebar-btn titlebar-btn--accent titlebar-btn--icon" onClick={onGoTranscript} title="Done"><Check size={15} /></button>
        )}
        {screen === 'settings' && (
          <button className="titlebar-btn titlebar-btn--accent titlebar-btn--icon" onClick={onGoTranscript} title="Done"><Check size={15} /></button>
        )}
        {screen === 'files' && (
          <button className="titlebar-btn titlebar-btn--accent titlebar-btn--icon" onClick={onGoTranscript} title="Done"><Check size={15} /></button>
        )}
      </div>
    </div>
  )
}
