import { Sun, Moon, Settings, Check } from 'lucide-react'
import './TitleBar.css'

type Tab = 'transcript' | 'files'

interface Props {
  statusText: string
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

export default function TitleBar({ statusText, view, activeTab, dark, onToggleDark, onSelectTab, onGoSettings, onGoSessions, onDone }: Props) {
  const isHome = view === 'home'
  return (
    <div className="titlebar" data-tauri-drag-region>
      {/* Traffic light spacer — Tauri Overlay renders native buttons here */}
      <div className="titlebar-traffic-spacer" />

      <div className="titlebar-title">
        <span className="titlebar-name">Buddy</span>
        <span className="titlebar-status">{statusText}</span>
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
          <button className="titlebar-btn" onClick={onGoSessions}>Sessions</button>
        )}
        <button className="titlebar-btn titlebar-btn--icon" onClick={onToggleDark} title={dark ? 'Switch to light' : 'Switch to dark'}>
          {dark ? <Sun size={15} /> : <Moon size={15} />}
        </button>
        {isHome && (
          <button className="titlebar-btn titlebar-btn--icon" onClick={onGoSettings} title="Settings">
            <Settings size={15} />
          </button>
        )}
        {!isHome && (
          <button className="titlebar-btn titlebar-btn--accent titlebar-btn--icon" onClick={onDone} title="Done"><Check size={15} /></button>
        )}
      </div>
    </div>
  )
}
