import { useState, useEffect } from 'react'
import './LLMThreadCard.css'
import type { ActiveThread } from '../session/types'

interface BulletLine {
  bullet: boolean
  text: string
}

function parseBullets(response: string): BulletLine[] {
  return response
    .split('\n')
    .filter(l => l.trim())
    .map(line => {
      const trimmed = line.trim()
      const match = /^[-•*]\s+(.+)/.exec(trimmed) ?? /^\d+\.\s+(.+)/.exec(trimmed)
      if (match) return { bullet: true, text: match[1] }
      return { bullet: false, text: trimmed }
    })
}

function ResponseBody({ text, streaming, error }: { text: string; streaming: boolean; error: boolean }) {
  const lines = parseBullets(text)
  return (
    <div className="llm-card-body">
      {error ? (
        <div className="llm-card-error">Error generating response.</div>
      ) : (
        <>
          {lines.map((line, i) => (
            <div key={i} className={`llm-card-line${line.bullet ? ' llm-card-line--bullet' : ''}`}>
              {line.bullet && <span className="llm-card-bullet">•</span>}
              <span>{line.text}</span>
            </div>
          ))}
          {streaming && <span className="llm-card-cursor">|</span>}
        </>
      )}
    </div>
  )
}

interface Props {
  thread: ActiveThread
  onRerun: (id: string) => void
  onDismiss: (id: string) => void
  rangeLabel?: string
  collapsedOverride?: boolean
}

export default function LLMThreadCard({ thread, onRerun, onDismiss, rangeLabel, collapsedOverride }: Props) {
  const [collapsed, setCollapsed] = useState(collapsedOverride ?? false)

  useEffect(() => {
    if (collapsedOverride !== undefined) setCollapsed(collapsedOverride)
  }, [collapsedOverride])
  const [showHistory, setShowHistory] = useState(false)

  const historicalTurns = thread.turns.slice(0, -1)
  const hasHistory = historicalTurns.length >= 2

  return (
    <div className="llm-card">
      <div className="llm-card-header">
        <span className="llm-card-dot" />
        <span className="llm-card-plugin">{thread.plugin_name}</span>
        {rangeLabel && <span className="llm-card-range">{rangeLabel}</span>}
        <span className="llm-card-provider">{thread.provider}</span>
        {thread.streaming && <span className="llm-card-spinner" />}
        <div style={{ flex: 1 }} />
        {hasHistory && !collapsed && (
          <button
            className="llm-card-btn"
            onClick={() => setShowHistory(h => !h)}
            title={showHistory ? 'Hide history' : 'Show history'}
          >
            {showHistory ? '⌃' : '⌄'}
          </button>
        )}
        <button
          className="llm-card-btn"
          onClick={() => setCollapsed(c => !c)}
          title={collapsed ? 'Show response' : 'Hide response'}
        >
          {collapsed ? '▸' : '▾'}
        </button>
        <button className="llm-card-btn" onClick={() => onRerun(thread.id)} title="Re-run">↺</button>
        <button className="llm-card-btn" onClick={() => onDismiss(thread.id)} title="Dismiss">✕</button>
      </div>

      {!collapsed && (
        <>
          {thread.prompt && thread.plugin_id === 'custom' && (
            <p className="llm-card-prompt">"{thread.prompt}"</p>
          )}

          {showHistory && hasHistory && (
            <div className="llm-card-history">
              {historicalTurns.map((turn, i) => (
                <div key={i} className={`llm-card-history-turn llm-card-history-turn--${turn.role}`}>
                  {turn.role === 'user'
                    ? <span className="llm-card-history-label">You</span>
                    : <span className="llm-card-history-label">Assistant</span>}
                  <ResponseBody text={turn.text} streaming={false} error={false} />
                </div>
              ))}
              <div className="llm-card-history-divider" />
            </div>
          )}

          <ResponseBody text={thread.response} streaming={thread.streaming} error={thread.error} />
        </>
      )}
    </div>
  )
}
