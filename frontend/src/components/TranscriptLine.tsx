import { useState, useRef, useEffect } from 'react'
import './TranscriptLine.css'
import type { TranscriptEntry } from '../hooks/useTranscript'
import type { ActiveThread, PluginConfig } from '../plugins/types'
import FloatingActionBar from './FloatingActionBar'
import LLMThreadCard from './LLMThreadCard'

interface Props {
  entry: TranscriptEntry
  variant: 'toolbar' | 'minimal'
  index: number
  isSelected?: boolean
  showActionBar?: boolean
  allowEditing?: boolean
  plugins?: PluginConfig[]
  threads?: ActiveThread[]
  onLineClick?: (index: number, extend: boolean) => void
  onRunPlugin?: (pluginId: string) => void
  onRunCustom?: (prompt: string) => void
  onRerunThread?: (id: string) => void
  onDismissThread?: (id: string) => void
  onEditEntry?: (id: string, text: string) => void
}

const SPEAKER_COLORS: Record<string, string> = {
  Mic: '#0a84ff',
  System: '#30d158',
}

function speakerColor(speaker: string): string {
  return SPEAKER_COLORS[speaker] ?? '#86868b'
}

export default function TranscriptLine({
  entry,
  variant,
  index,
  isSelected = false,
  showActionBar = false,
  allowEditing = false,
  plugins = [],
  threads = [],
  onLineClick,
  onRunPlugin,
  onRunCustom,
  onRerunThread,
  onDismissThread,
  onEditEntry,
}: Props) {
  const color = speakerColor(entry.speaker)
  const isProvisional = entry.state === 'provisional'
  const textStyle = {
    opacity: isProvisional ? 0.55 : 1,
    fontStyle: isProvisional ? 'italic' : 'normal',
  } as const

  const [editing, setEditing] = useState(false)
  const [draft, setDraft] = useState('')
  const textareaRef = useRef<HTMLTextAreaElement>(null)

  useEffect(() => {
    if (editing && textareaRef.current) {
      textareaRef.current.focus()
      textareaRef.current.selectionStart = textareaRef.current.value.length
    }
  }, [editing])

  function handleDoubleClick(e: React.MouseEvent) {
    if (!allowEditing || isProvisional) return
    e.stopPropagation()
    setDraft(entry.text)
    setEditing(true)
  }

  function commitEdit() {
    const trimmed = draft.trim()
    if (trimmed && trimmed !== entry.text) {
      onEditEntry?.(entry.utterance_id, trimmed)
    }
    setEditing(false)
  }

  function handleKeyDown(e: React.KeyboardEvent) {
    if (e.key === 'Enter' && !e.shiftKey) {
      e.preventDefault()
      commitEdit()
    } else if (e.key === 'Escape') {
      setEditing(false)
    }
  }

  function handleClick(e: React.MouseEvent) {
    if (editing) return
    onLineClick?.(index, e.shiftKey)
  }

  const threadCards = threads.map(t => (
    <LLMThreadCard
      key={t.id}
      thread={t}
      onRerun={onRerunThread ?? (() => {})}
      onDismiss={onDismissThread ?? (() => {})}
    />
  ))

  if (variant === 'toolbar') {
    return (
      <div className="tl-toolbar-wrapper" style={{ position: 'relative' }}>
        {showActionBar && onRunPlugin && onRunCustom && (
          <FloatingActionBar
            plugins={plugins}
            onRunPlugin={onRunPlugin}
            onRunCustom={onRunCustom}
            flipDown={index <= 1}
          />
        )}
        <div
          className="tl-toolbar"
          style={{ background: isSelected ? 'color-mix(in srgb, var(--accent) 10%, transparent)' : 'transparent', borderRadius: 6 }}
          onClick={handleClick}
          onDoubleClick={handleDoubleClick}
        >
          <span
            className="tl-pill"
            style={{ background: color + '22', color }}
          >
            {entry.speaker}
          </span>
          {editing ? (
            <textarea
              ref={textareaRef}
              className="tl-edit-textarea"
              value={draft}
              onChange={e => setDraft(e.target.value)}
              onBlur={commitEdit}
              onKeyDown={handleKeyDown}
              onClick={e => e.stopPropagation()}
            />
          ) : (
            <span className="tl-text" style={textStyle}>{entry.text}</span>
          )}
        </div>
        {threadCards}
      </div>
    )
  }

  return (
    <div className="tl-minimal-wrapper" style={{ position: 'relative' }}>
      {showActionBar && onRunPlugin && onRunCustom && (
        <FloatingActionBar
          plugins={plugins}
          onRunPlugin={onRunPlugin}
          onRunCustom={onRunCustom}
          flipDown={index <= 1}
        />
      )}
      <div
        className="tl-minimal"
        style={{ background: isSelected ? 'color-mix(in srgb, var(--accent) 10%, transparent)' : 'transparent', borderRadius: 6 }}
        onClick={handleClick}
        onDoubleClick={handleDoubleClick}
      >
        <div className="tl-speaker-label" style={{ color }}>{entry.speaker}</div>
        {editing ? (
          <textarea
            ref={textareaRef}
            className="tl-edit-textarea"
            value={draft}
            onChange={e => setDraft(e.target.value)}
            onBlur={commitEdit}
            onKeyDown={handleKeyDown}
            onClick={e => e.stopPropagation()}
          />
        ) : (
          <div className="tl-text-minimal" style={textStyle}>{entry.text}</div>
        )}
      </div>
      {threadCards}
    </div>
  )
}
