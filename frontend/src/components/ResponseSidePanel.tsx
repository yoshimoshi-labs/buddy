import './ResponseSidePanel.css'
import type { ActiveThread } from '../plugins/types'
import LLMThreadCard from './LLMThreadCard'

interface Props {
  threads: ActiveThread[]
  onRerun: (id: string) => void
  onDismiss: (id: string) => void
  onClose: () => void
}

function rangeLabel(thread: ActiveThread): string {
  const { start, end } = thread.selection
  if (start === end) return `Line ${start + 1}`
  return `Lines ${start + 1}–${end + 1}`
}

export default function ResponseSidePanel({ threads, onRerun, onDismiss, onClose }: Props) {
  const visible = threads.filter(t => t.visible)

  return (
    <div className="rsp-panel">
      <div className="rsp-header">
        <span className="rsp-title">Responses</span>
        <div style={{ flex: 1 }} />
        <button className="rsp-close" onClick={onClose} title="Close">✕</button>
      </div>
      <div className="rsp-body">
        {visible.length === 0 ? (
          <div className="rsp-empty">No responses yet.</div>
        ) : (
          visible.map(t => (
            <LLMThreadCard
              key={t.id}
              thread={t}
              onRerun={onRerun}
              onDismiss={onDismiss}
              rangeLabel={rangeLabel(t)}
            />
          ))
        )}
      </div>
    </div>
  )
}
