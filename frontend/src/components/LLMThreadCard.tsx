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

interface Props {
  thread: ActiveThread
  onRerun: (id: string) => void
  onDismiss: (id: string) => void
  rangeLabel?: string
}

export default function LLMThreadCard({ thread, onRerun, onDismiss, rangeLabel }: Props) {
  const lines = parseBullets(thread.response)

  return (
    <div className="llm-card">
      <div className="llm-card-header">
        <span className="llm-card-dot" />
        <span className="llm-card-plugin">{thread.plugin_name}</span>
        {rangeLabel && <span className="llm-card-range">{rangeLabel}</span>}
        <span className="llm-card-provider">{thread.provider}</span>
        {thread.streaming && <span className="llm-card-spinner" />}
        <div style={{ flex: 1 }} />
        <button className="llm-card-btn" onClick={() => onRerun(thread.id)} title="Re-run">↺</button>
        <button className="llm-card-btn" onClick={() => onDismiss(thread.id)} title="Dismiss">✕</button>
      </div>
      {thread.prompt && thread.plugin_id === 'custom' && (
        <p className="llm-card-prompt">"{thread.prompt}"</p>
      )}
      <div className="llm-card-body">
        {thread.error ? (
          <div className="llm-card-error">Error generating response.</div>
        ) : (
          <>
            {lines.map((line, i) => (
              <div key={i} className={`llm-card-line${line.bullet ? ' llm-card-line--bullet' : ''}`}>
                {line.bullet && <span className="llm-card-bullet">•</span>}
                <span>{line.text}</span>
              </div>
            ))}
            {thread.streaming && <span className="llm-card-cursor">|</span>}
          </>
        )}
      </div>
    </div>
  )
}
