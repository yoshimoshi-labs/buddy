import { useCallback, useEffect, useRef, useState } from 'react'
import { invoke } from '@tauri-apps/api/core'
import type { SessionMeta, SessionSnapshot } from '../session/types'
import './Sessions.css'

interface Props {
  onToast: (msg: string) => void
  onRestore: () => void
}

function formatDate(ms: number): string {
  const d = new Date(ms)
  return d.toLocaleString(undefined, {
    month: 'short',
    day: 'numeric',
    year: 'numeric',
    hour: '2-digit',
    minute: '2-digit',
  })
}

export default function Sessions({ onToast, onRestore }: Props) {
  const [sessions, setSessions] = useState<SessionMeta[]>([])
  const [expandedId, setExpandedId] = useState<string | null>(null)
  const [expandedSession, setExpandedSession] = useState<SessionSnapshot | null>(null)
  const [loadingId, setLoadingId] = useState<string | null>(null)
  const [editingId, setEditingId] = useState<string | null>(null)
  const [editTitle, setEditTitle] = useState('')
  const titleInputRef = useRef<HTMLInputElement>(null)

  const loadList = useCallback(() => {
    invoke<SessionMeta[]>('list_sessions')
      .then(setSessions)
      .catch(e => console.error('list_sessions failed:', e))
  }, [])

  useEffect(() => {
    loadList()
  }, [loadList])

  function handleToggleExpand(id: string) {
    if (expandedId === id) {
      setExpandedId(null)
      setExpandedSession(null)
      return
    }
    setExpandedId(id)
    setExpandedSession(null)
    setLoadingId(id)
    invoke<SessionSnapshot>('load_session', { id })
      .then(s => {
        setExpandedSession(s)
        setLoadingId(null)
      })
      .catch(e => {
        console.error('load_session failed:', e)
        setLoadingId(null)
        onToast('Failed to load session.')
      })
  }

  function handleStartRename(e: React.MouseEvent, meta: SessionMeta) {
    e.stopPropagation()
    setEditingId(meta.id)
    setEditTitle(meta.title)
    // Focus the input on next tick.
    setTimeout(() => titleInputRef.current?.focus(), 0)
  }

  function handleRenameCommit(id: string) {
    const trimmed = editTitle.trim()
    if (!trimmed) {
      setEditingId(null)
      return
    }
    invoke('rename_session', { id, title: trimmed })
      .then(() => {
        setSessions(prev => prev.map(s => s.id === id ? { ...s, title: trimmed } : s))
        setEditingId(null)
      })
      .catch(e => {
        console.error('rename_session failed:', e)
        onToast('Failed to rename session.')
        setEditingId(null)
      })
  }

  function handleDelete(e: React.MouseEvent, id: string) {
    e.stopPropagation()
    invoke('delete_session', { id })
      .then(() => {
        setSessions(prev => prev.filter(s => s.id !== id))
        if (expandedId === id) {
          setExpandedId(null)
          setExpandedSession(null)
        }
        onToast('Session deleted.')
      })
      .catch(e => {
        console.error('delete_session failed:', e)
        onToast('Failed to delete session.')
      })
  }

  function handleRestore(e: React.MouseEvent, id: string) {
    e.stopPropagation()
    invoke('restore_session', { id })
      .then(() => {
        onToast('Session restored.')
        onRestore()
      })
      .catch(e => {
        console.error('restore_session failed:', e)
        onToast('Failed to restore session.')
      })
  }

  function handleExport(e: React.MouseEvent, id: string) {
    e.stopPropagation()
    invoke<string | null>('export_session', { id })
      .then(path => {
        if (path) onToast('Session exported.')
      })
      .catch(e => {
        console.error('export_session failed:', e)
        onToast('Failed to export session.')
      })
  }

  return (
    <div className="sessions-screen">
      <div className="sessions-list">
        {sessions.length === 0 ? (
          <div className="sessions-empty">No past sessions yet.</div>
        ) : (
          sessions.map(meta => {
            const isExpanded = expandedId === meta.id
            const isEditing = editingId === meta.id

            return (
              <div key={meta.id} className="session-row">
                <div
                  className="session-row-header"
                  onClick={() => !isEditing && handleToggleExpand(meta.id)}
                >
                  <span className={`session-chevron${isExpanded ? ' session-chevron--open' : ''}`}>
                    ▶
                  </span>

                  <div className="session-row-meta">
                    {isEditing ? (
                      <input
                        ref={titleInputRef}
                        className="session-row-title-input"
                        value={editTitle}
                        onClick={e => e.stopPropagation()}
                        onChange={e => setEditTitle(e.target.value)}
                        onKeyDown={e => {
                          if (e.key === 'Enter') handleRenameCommit(meta.id)
                          if (e.key === 'Escape') setEditingId(null)
                        }}
                        onBlur={() => handleRenameCommit(meta.id)}
                      />
                    ) : (
                      <span className="session-row-title">{meta.title}</span>
                    )}
                    <span className="session-row-subtitle">
                      {formatDate(meta.started_at_ms)} · {meta.entry_count}{' '}
                      {meta.entry_count === 1 ? 'entry' : 'entries'}
                    </span>
                  </div>

                  <div className="session-row-actions">
                    <button
                      className="session-action-btn"
                      title="Restore into transcript"
                      onClick={e => handleRestore(e, meta.id)}
                    >
                      Restore
                    </button>
                    <button
                      className="session-action-btn"
                      title="Rename"
                      onClick={e => handleStartRename(e, meta)}
                    >
                      Rename
                    </button>
                    <button
                      className="session-action-btn"
                      title="Export"
                      onClick={e => handleExport(e, meta.id)}
                    >
                      Export
                    </button>
                    <button
                      className="session-action-btn session-action-btn--danger"
                      title="Delete"
                      onClick={e => handleDelete(e, meta.id)}
                    >
                      Delete
                    </button>
                  </div>
                </div>

                {isExpanded && (
                  <div className="session-transcript">
                    {loadingId === meta.id ? (
                      <span className="session-transcript-loading">Loading…</span>
                    ) : expandedSession ? (
                      expandedSession.items.length === 0 ? (
                        <span className="session-transcript-empty">No transcript entries.</span>
                      ) : (
                        <div className="session-transcript-entries">
                          {expandedSession.items.map(item => (
                            <div key={item.id} className="session-transcript-entry">
                              <span className="session-transcript-entry-speaker">
                                {item.kind === 'transcript' ? item.speaker : 'note'}:
                              </span>
                              {item.text}
                            </div>
                          ))}
                        </div>
                      )
                    ) : null}
                  </div>
                )}
              </div>
            )
          })
        )}
      </div>
    </div>
  )
}
