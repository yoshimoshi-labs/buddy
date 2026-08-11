import { Sun, Moon, Settings, Check, History } from 'lucide-react'
import type { RecordingPhase } from '../session/types'
import './TitleBar.css'

type Tab = 'transcript' | 'files'

interface Props {
  statusText: string
  recordingPhase: RecordingPhase
  view: 'home' | 'settings' | 'sessions'
  activeTab: Tab
  dark: boolean
  onToggleDark: () => void
  onSelectTab: (tab: Tab) => void
  onGoSettings: () => void
  onGoSessions: () => void
  onDone: () => void
}

const TABS: { id: Tab; label: string }[] = [
  { id: 'transcript', label: 'Live' },
  { id: 'files', label: 'Files' },
]

export default function TitleBar({ statusText, recordingPhase, view, activeTab, dark, onToggleDark, onSelectTab, onGoSettings, onGoSessions, onDone }: Props) {
  const isHome = view === 'home'
  const capturing = recordingPhase !== 'idle'
  return (
    <div className="titlebar" data-tauri-drag-region>
      {/* Traffic light spacer — Tauri Overlay renders native buttons here */}
      <div className="titlebar-traffic-spacer" />

      <div className="titlebar-title">
        <span className="titlebar-name">Buddy</span>
        <span className="titlebar-status">
          {capturing && (
            <span
              className={`titlebar-status-dot${recordingPhase === 'recording' ? ' titlebar-status-dot--live' : ''}`}
              aria-hidden="true"
            />
          )}
          {statusText}
        </span>
      </div>

      <div className="titlebar-spacer" />

      {isHome && (
        <div className="titlebar-tabs" role="tablist" data-active={activeTab}>
          <span className="titlebar-tabs-thumb" aria-hidden="true" />
          {TABS.map(t => (
            <button
              key={t.id}
              role="tab"
              aria-selected={activeTab === t.id}
              className={`titlebar-tab${activeTab === t.id ? ' titlebar-tab--active' : ''}`}
              onClick={() => onSelectTab(t.id)}
            >
              {t.label}
            </button>
          ))}
        </div>
      )}

      <div className="titlebar-spacer" />

      <div className="titlebar-actions">
        {isHome && (
          <button className="titlebar-btn titlebar-btn--icon" onClick={onGoSessions} title="Sessions" aria-label="Sessions">
            <History size={15} />
          </button>
        )}
        <button className="titlebar-btn titlebar-btn--icon" onClick={onToggleDark} title={dark ? 'Switch to light' : 'Switch to dark'} aria-label={dark ? 'Switch to light mode' : 'Switch to dark mode'}>
          {dark ? <Sun size={15} /> : <Moon size={15} />}
        </button>
        {isHome && (
          <button className="titlebar-btn titlebar-btn--icon" onClick={onGoSettings} title="Settings" aria-label="Settings">
            <Settings size={15} />
          </button>
        )}
        {!isHome && (
          <button className="titlebar-btn titlebar-btn--accent titlebar-btn--icon" onClick={onDone} title="Done" aria-label="Done"><Check size={15} /></button>
        )}
      </div>
    </div>
  )
}
