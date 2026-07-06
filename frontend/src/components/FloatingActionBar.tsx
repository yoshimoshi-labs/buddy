import { useRef, useState } from 'react'
import type { PluginConfig } from '../plugins/types'
import './FloatingActionBar.css'

interface FloatingActionBarProps {
  plugins: PluginConfig[]
  onRunPlugin: (pluginId: string) => void
  onRunCustom: (prompt: string) => void
  flipDown?: boolean
}

export default function FloatingActionBar({ plugins, onRunPlugin, onRunCustom, flipDown = false }: FloatingActionBarProps) {
  const [customPrompt, setCustomPrompt] = useState('')
  const inputRef = useRef<HTMLInputElement>(null)

  function handleKeyDown(e: React.KeyboardEvent<HTMLInputElement>) {
    if (e.key === 'Enter' && customPrompt.trim()) {
      onRunCustom(customPrompt.trim())
      setCustomPrompt('')
    }
    if (e.key === 'Escape') {
      setCustomPrompt('')
      inputRef.current?.blur()
    }
  }

  return (
    <div className={`fab-bar${flipDown ? ' fab-bar--flip' : ''}`}>
      <span className="fab-accent-dot" />
      <span className="fab-label">Ask an LLM</span>
      <span className="fab-sep" />
      {plugins.map(plugin => (
        <button
          key={plugin.id}
          className="fab-plugin-btn"
          onClick={() => onRunPlugin(plugin.id)}
        >
          {plugin.name}
        </button>
      ))}
      <span className="fab-sep" />
      <input
        ref={inputRef}
        className="fab-custom-input"
        placeholder="Ask…"
        value={customPrompt}
        onChange={e => setCustomPrompt(e.target.value)}
        onKeyDown={handleKeyDown}
      />
    </div>
  )
}
