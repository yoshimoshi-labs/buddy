import { useEffect, useRef, useCallback, useState } from 'react'
import './Transcript.css'
import TranscriptLine from '../components/TranscriptLine'
import NoteCard from '../components/NoteCard'
import ResponseSidePanel from '../components/ResponseSidePanel'
import { useTranscript, type Line, type RecordingPhase } from '../hooks/useTranscript'
import { usePlugins } from '../hooks/usePlugins'

interface Props {
  onToast: (msg: string) => void
  onPhaseChange?: (p: RecordingPhase) => void
  variant?: 'toolbar' | 'minimal'
  allowEditing?: boolean
}

export default function Transcript({ onToast, onPhaseChange, variant = 'toolbar', allowEditing = false }: Props) {
  const {
    entries,
    lines,
    notes,
    phase,
    autoscroll,
    setAutoscroll,
    startRecording,
    stopRecording,
    togglePause,
    resetTranscript,
    exportTranscript,
    editEntry,
    addNote,
    updateNote,
    deleteNote,
    moveNote,
  } = useTranscript(onPhaseChange)

  const [newNoteId, setNewNoteId] = useState<string | null>(null)
  const [draggingNoteId, setDraggingNoteId] = useState<string | null>(null)
  const [dropTargetIndex, setDropTargetIndex] = useState<number | null>(null)

  const { selection, setSelection, threads, plugins, pluginRender, invokePlugin, rerunThread, dismissThread } = usePlugins()
  const [panelOpen, setPanelOpen] = useState(false)

  // anchor = where selection started; cursor = the moving end (for keyboard nav)
  const [anchorLine, setAnchorLine] = useState<number | null>(null)
  const [cursorLine, setCursorLine] = useState<number | null>(null)

  useEffect(() => {
    if (pluginRender === 'panel' && threads.some(t => t.visible)) {
      setPanelOpen(true)
    }
  }, [threads, pluginRender])

  const scrollRef = useRef<HTMLDivElement>(null)

  function computeSelectedText(start: number, end: number): string {
    return lines.slice(start, end + 1)
      .map((l: Line) => l.kind === 'transcript' ? l.entry.text : l.note.text)
      .join('\n')
  }

  const handleLineClick = useCallback((lineIndex: number, extend: boolean) => {
    if (extend && anchorLine !== null) {
      const start = Math.min(anchorLine, lineIndex)
      const end = Math.max(anchorLine, lineIndex)
      setCursorLine(lineIndex)
      setSelection({ start, end, override_text: computeSelectedText(start, end) })
    } else {
      setAnchorLine(lineIndex)
      setCursorLine(lineIndex)
      setSelection({ start: lineIndex, end: lineIndex, override_text: computeSelectedText(lineIndex, lineIndex) })
    }
  // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [anchorLine, setSelection, lines])

  useEffect(() => {
    function handleKeyDown(e: KeyboardEvent) {
      if (e.key === 'o' && e.metaKey) {
        e.preventDefault()
        if (phase === 'idle') {
          handleStart()
        } else {
          handleStop()
        }
        return
      }

      if (e.key === 'p' && e.metaKey) {
        e.preventDefault()
        if (phase === 'recording' || phase === 'paused') {
          togglePause()
        }
        return
      }

      if (e.key === 'Escape') {
        setSelection(null)
        setAnchorLine(null)
        setCursorLine(null)
        return
      }

      if (e.key === 'c' && e.metaKey && selection) {
        e.preventDefault()
        navigator.clipboard.writeText(selection.override_text ?? '').then(() => onToast('Copied!'))
        return
      }

      if (e.key === 'n' && e.metaKey) {
        e.preventDefault()
        // Insert after cursor line, or at end if nothing selected
        let insertAfterIndex = entries.length - 1
        if (cursorLine !== null) {
          const line = lines[cursorLine]
          insertAfterIndex = line.kind === 'transcript' ? line.entryIndex : line.note.insertAfterIndex
        }
        const id = addNote(insertAfterIndex)
        setNewNoteId(id)
        return
      }

      if (e.key === 's' && e.metaKey && lines.length > 0) {
        e.preventDefault()
        setAnchorLine(0)
        setCursorLine(0)
        setSelection({ start: 0, end: 0, override_text: computeSelectedText(0, 0) })
        return
      }

      if ((e.key === 'ArrowUp' || e.key === 'ArrowDown') && cursorLine !== null && lines.length > 0) {
        e.preventDefault()
        const newCursor = e.key === 'ArrowUp'
          ? Math.max(0, cursorLine - 1)
          : Math.min(lines.length - 1, cursorLine + 1)
        if (newCursor === cursorLine) return

        if (e.shiftKey) {
          const anchor = anchorLine ?? cursorLine
          const start = Math.min(anchor, newCursor)
          const end = Math.max(anchor, newCursor)
          setCursorLine(newCursor)
          setSelection({ start, end, override_text: computeSelectedText(start, end) })
        } else {
          setAnchorLine(newCursor)
          setCursorLine(newCursor)
          setSelection({ start: newCursor, end: newCursor, override_text: computeSelectedText(newCursor, newCursor) })
        }
      }
    }
    window.addEventListener('keydown', handleKeyDown)
    return () => window.removeEventListener('keydown', handleKeyDown)
  // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [setSelection, cursorLine, anchorLine, lines, phase, togglePause])

  // Scroll cursor line into view when navigating with keyboard
  useEffect(() => {
    if (cursorLine === null || !scrollRef.current) return
    const el = scrollRef.current.querySelector<HTMLElement>(`[data-line-index="${cursorLine}"]`)
    el?.scrollIntoView({ block: 'nearest', behavior: 'smooth' })
  }, [cursorLine])

  const hasLines = entries.length > 0
  const hasNotes = notes.length > 0
  const isLive = phase === 'recording'
  const isPaused = phase === 'paused'
  const showLines = hasLines || hasNotes || isLive || isPaused
  const showEmpty = !showLines && phase === 'idle'
  const showFooter = hasLines || hasNotes || isLive || isPaused
  const showControls = hasLines || hasNotes || isLive || isPaused
  const showStop = isLive || isPaused
  const showResetExport = !isLive && !isPaused && (hasLines || hasNotes)

  const hasProvisional = entries.some(e => e.state === 'provisional')
  const wordCount = entries
    .filter(e => e.state === 'confirmed')
    .reduce((n, e) => n + e.text.split(' ').filter(Boolean).length, 0)

  const statusText = isLive
    ? (hasProvisional ? 'Transcribing…' : 'Listening…')
    : isPaused
    ? 'Paused'
    : 'Ready'

  const statusDotColor = isLive ? '#30d158' : 'var(--subtext)'
  const ctrlBottom = showFooter ? '42px' : '20px'

  useEffect(() => {
    if (autoscroll && scrollRef.current) {
      const el = scrollRef.current
      el.scrollTop = el.scrollHeight
    }
  }, [entries, autoscroll])

  function handleScroll() {
    const el = scrollRef.current
    if (!el) return
    const atBottom = el.scrollHeight - el.clientHeight - el.scrollTop < 4
    if (!atBottom) setAutoscroll(false)
  }

  async function handleStart() {
    try {
      await startRecording()
    } catch (e) {
      onToast(String(e))
    }
  }

  async function handleStop() {
    try {
      const path = await stopRecording()
      if (path) onToast('Transcript exported.')
    } catch (e) {
      onToast(String(e))
    }
  }

  async function handleReset() {
    try {
      await resetTranscript()
    } catch (e) {
      onToast(String(e))
    }
  }

  async function handleExport() {
    try {
      const path = await exportTranscript()
      if (path) onToast('Transcript exported.')
    } catch (e) {
      onToast(String(e))
    }
  }

  return (
    <div
      className="transcript-screen"
      onClick={e => {
        const target = e.target as HTMLElement
        if (!target.closest('.line-row') && !target.closest('.fab-bar')) {
          setSelection(null)
          setAnchorLine(null)
          setCursorLine(null)
        }
      }}
    >
      <div className="transcript-body">
        <div
          ref={scrollRef}
          className="transcript-scroll"
          onScroll={handleScroll}
        >
          {showEmpty && (
            <div className="transcript-empty">
              <div className="transcript-mic-icon">
                <div className="transcript-mic-body" />
                <div className="transcript-mic-stand" />
              </div>
              <p className="transcript-empty-text">Press Start and speak into your microphone.</p>
              <button className="ctrl-start-pill" onClick={handleStart}>
                <span className="ctrl-dot" />
                Start
              </button>
            </div>
          )}

          {showLines && (
            <div className="transcript-lines">
              {/* Drop zone before all entries */}
              <NoteZone
                insertAfterIndex={-1}
                isDragging={!!draggingNoteId}
                isDropTarget={dropTargetIndex === -1}
                onDragOver={() => setDropTargetIndex(-1)}
                onDragLeave={() => setDropTargetIndex(null)}
                onDrop={() => {
                  if (draggingNoteId != null) moveNote(draggingNoteId, -1)
                  setDropTargetIndex(null)
                }}
                onAdd={() => {
                  const id = addNote(-1)
                  setNewNoteId(id)
                }}
              />
              {lines.map((line, lineIndex) => {
                const isSelected = selection !== null && lineIndex >= selection.start && lineIndex <= selection.end
                const showActionBar = selection !== null && lineIndex === selection.start

                if (line.kind === 'note') {
                  return (
                    <div key={line.id}>
                      <NoteCard
                        note={line.note}
                        variant={variant}
                        lineIndex={lineIndex}
                        isDragging={draggingNoteId === line.id}
                        autoFocus={newNoteId === line.id}
                        isSelected={isSelected}
                        showActionBar={showActionBar}
                        plugins={plugins}
                        flipDown={lineIndex <= 1}
                        onLineClick={handleLineClick}
                        onUpdate={updateNote}
                        onDelete={deleteNote}
                        onDragStart={(e, id) => { e.dataTransfer.effectAllowed = 'move'; setDraggingNoteId(id) }}
                        onDragEnd={() => setDraggingNoteId(null)}
                        onRunPlugin={(id) => invokePlugin(id, undefined, onToast)}
                        onRunCustom={(p) => invokePlugin('custom', p, onToast)}
                        onCopy={() => navigator.clipboard.writeText(selection?.override_text ?? '').then(() => onToast('Copied!'))}
                      />
                      <NoteZone
                        insertAfterIndex={line.note.insertAfterIndex}
                        isDragging={!!draggingNoteId}
                        isDropTarget={false}
                        onDragOver={() => {}}
                        onDragLeave={() => {}}
                        onDrop={() => {}}
                        onAdd={() => {
                          const id = addNote(line.note.insertAfterIndex)
                          setNewNoteId(id)
                        }}
                      />
                    </div>
                  )
                }

                // transcript line
                const lineThreads = pluginRender === 'inline'
                  ? threads.filter(t => t.visible && t.anchor === lineIndex)
                  : []

                return (
                  <div key={line.id}>
                    <TranscriptLine
                      entry={line.entry}
                      variant={variant}
                      lineIndex={lineIndex}
                      isSelected={isSelected}
                      showActionBar={showActionBar}
                      allowEditing={allowEditing}
                      plugins={plugins}
                      threads={lineThreads}
                      onLineClick={handleLineClick}
                      onRunPlugin={(id) => invokePlugin(id, undefined, onToast)}
                      onRunCustom={(p) => invokePlugin('custom', p, onToast)}
                      onCopy={() => navigator.clipboard.writeText(selection?.override_text ?? '').then(() => onToast('Copied!'))}
                      onRerunThread={rerunThread}
                      onDismissThread={dismissThread}
                      onEditEntry={editEntry}
                    />
                    <NoteZone
                      insertAfterIndex={line.entryIndex}
                      isDragging={!!draggingNoteId}
                      isDropTarget={dropTargetIndex === line.entryIndex}
                      onDragOver={() => setDropTargetIndex(line.entryIndex)}
                      onDragLeave={() => setDropTargetIndex(null)}
                      onDrop={() => {
                        if (draggingNoteId != null) moveNote(draggingNoteId, line.entryIndex)
                        setDropTargetIndex(null)
                      }}
                      onAdd={() => {
                        const id = addNote(line.entryIndex)
                        setNewNoteId(id)
                      }}
                    />
                  </div>
                )
              })}
            </div>
          )}
        </div>

        {pluginRender === 'panel' && panelOpen && (
          <ResponseSidePanel
            threads={threads}
            onRerun={rerunThread}
            onDismiss={dismissThread}
            onClose={() => setPanelOpen(false)}
          />
        )}
      </div>

      {showFooter && (
        <div className="transcript-footer">
          <span className="transcript-status-dot" style={{ background: statusDotColor }} />
          <span>{statusText}</span>
          <div style={{ flex: 1 }} />
          {pluginRender === 'panel' && threads.some(t => t.visible) && (
            <button
              className="transcript-responses-pill"
              onClick={() => setPanelOpen(p => !p)}
            >
              Responses ({threads.filter(t => t.visible).length})
            </button>
          )}
          <span>{wordCount} words</span>
        </div>
      )}

      {showControls && (
        <div className="ctrl-bar" style={{ bottom: ctrlBottom }}>
          {!isLive && !isPaused && (
            <button className="ctrl-start-pill" onClick={handleStart}>
              <span className="ctrl-dot" />
              Start
            </button>
          )}
          {isLive && (
            <button className="ctrl-icon-btn ctrl-icon-btn--accent" onClick={togglePause} title="Pause">
              <span className="icon-pause">
                <span />
                <span />
              </span>
            </button>
          )}
          {isPaused && (
            <button className="ctrl-icon-btn ctrl-icon-btn--accent" onClick={togglePause} title="Resume">
              <span className="icon-play" />
            </button>
          )}
          {showStop && (
            <button className="ctrl-icon-btn ctrl-icon-btn--stop" onClick={handleStop} title="Stop">
              <span className="icon-stop" />
            </button>
          )}
          {showResetExport && (
            <button className="ctrl-icon-btn ctrl-icon-btn--field" onClick={handleReset} title="Reset transcript">
              ↺
            </button>
          )}
          {showResetExport && (
            <button className="ctrl-icon-btn ctrl-icon-btn--field" onClick={handleExport} title="Export transcript">
              <span className="icon-export">
                <span className="icon-export-arrow" />
                <span className="icon-export-chevron" />
                <span className="icon-export-base" />
              </span>
            </button>
          )}
        </div>
      )}
    </div>
  )
}

interface NoteZoneProps {
  insertAfterIndex: number
  isDragging: boolean
  isDropTarget: boolean
  onDragOver: () => void
  onDragLeave: () => void
  onDrop: () => void
  onAdd: () => void
}

function NoteZone({ insertAfterIndex: _insertAfterIndex, isDragging, isDropTarget, onDragOver, onDragLeave, onDrop, onAdd }: NoteZoneProps) {
  return (
    <div
      className={`note-zone${isDragging ? ' note-zone--drag' : ''}${isDropTarget ? ' note-zone--active' : ''}`}
      onDragOver={isDragging ? (e) => { e.preventDefault(); onDragOver() } : undefined}
      onDragLeave={isDragging ? onDragLeave : undefined}
      onDrop={isDragging ? (e) => { e.preventDefault(); onDrop() } : undefined}
    >
      {!isDragging && (
        <button className="note-zone-add" onClick={onAdd} title="Add note">+</button>
      )}
      {isDropTarget && <div className="note-zone-line" />}
    </div>
  )
}
