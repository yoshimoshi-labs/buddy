import { useEffect, useRef, useState } from 'react'
import { Bot } from 'lucide-react'
import type { PluginConfig } from '../plugins/types'
import './FloatingActionBar.css'

interface FloatingActionBarProps {
  plugins: PluginConfig[]
  onRunPlugin: (pluginId: string) => void
  onRunCustom: (prompt: string) => void
  onCopy?: () => void
  flipDown?: boolean
}

export default function FloatingActionBar({ plugins, onRunPlugin, onRunCustom, onCopy, flipDown = false }: FloatingActionBarProps) {
  const [customPrompt, setCustomPrompt] = useState('')
  const inputRef = useRef<HTMLInputElement>(null)
  const buttonRefs = useRef<(HTMLButtonElement | null)[]>([])

  useEffect(() => {
    const first = buttonRefs.current.find(b => b !== null) ?? inputRef.current
    first?.focus()
  }, [])

  const copyBtnRef = useRef<HTMLButtonElement>(null)

  function getFocusableItems(): (HTMLButtonElement | HTMLInputElement)[] {
    const btns = buttonRefs.current.filter((b): b is HTMLButtonElement => b !== null)
    const copy = copyBtnRef.current ? [copyBtnRef.current] : []
    return inputRef.current ? [...copy, ...btns, inputRef.current] : [...copy, ...btns]
  }

  function handleBarKeyDown(e: React.KeyboardEvent<HTMLDivElement>) {
    if (e.key !== 'ArrowLeft' && e.key !== 'ArrowRight') return
    // Don't hijack left/right inside the text input when it has content
    if (e.target === inputRef.current && customPrompt.length > 0) return

    const items = getFocusableItems()
    const current = document.activeElement
    const idx = items.indexOf(current as HTMLButtonElement | HTMLInputElement)
    if (idx === -1) return

    e.preventDefault()
    const next = e.key === 'ArrowRight'
      ? (idx + 1) % items.length
      : (idx - 1 + items.length) % items.length
    items[next].focus()
  }

  function handleInputKeyDown(e: React.KeyboardEvent<HTMLInputElement>) {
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
    <div className={`fab-bar${flipDown ? ' fab-bar--flip' : ''}`} onKeyDown={handleBarKeyDown}>
      <span className="fab-accent-dot" />
      {onCopy && (
        <>
          <button
            ref={copyBtnRef}
            className="fab-plugin-btn fab-copy-btn"
            onClick={onCopy}
            title="Copy selected text"
          >
            Copy
          </button>
          <span className="fab-sep" />
        </>
      )}
      <Bot className="fab-label" size={14} />
      <span className="fab-sep" />
      {plugins.map((plugin, i) => (
        <button
          key={plugin.id}
          ref={el => { buttonRefs.current[i] = el }}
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
        onKeyDown={handleInputKeyDown}
      />
    </div>
  )
}
