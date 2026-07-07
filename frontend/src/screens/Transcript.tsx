import { useEffect, useRef, useCallback, useState } from 'react'
import './Transcript.css'
import TranscriptLine from '../components/TranscriptLine'
import NoteCard from '../components/NoteCard'
import LLMThreadCard from '../components/LLMThreadCard'
import ResponseSidePanel from '../components/ResponseSidePanel'
import { useSession, type Line, type InvokeArgs } from '../hooks/useSession'
import { usePluginConfig } from '../hooks/usePluginConfig'
import type { RecordingPhase } from '../session/types'

interface Props {
  onToast: (msg: string) => void
  onPhaseChange?: (p: RecordingPhase) => void
  variant?: 'toolbar' | 'minimal'
  allowEditing?: boolean
}

/** A line-index selection over the interleaved `lines`, plus the joined text. */
interface Selection {
  start: number
  end: number
  text: string
}

export default function Transcript({ onToast, onPhaseChange, variant = 'toolbar', allowEditing = false }: Props) {
  const {
    entries,
    lines,
    notes,
    threads,
    phase,
    autoscroll,
    setAutoscroll,
    recoveredCount,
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
    invokePlugin,
    rerunThread,
    dismissThread,
  } = useSession(onPhaseChange)

  useEffect(() => {
    if (recoveredCount > 0) {
      onToast(
        recoveredCount === 1
          ? '1 session was recovered from a previous crash.'
          : `${recoveredCount} sessions were recovered from a previous crash.`,
      )
    }
  // Only fire once on mount when recoveredCount is first set.
  // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [recoveredCount])

  const { plugins, pluginRender } = usePluginConfig()

  const [newNoteId, setNewNoteId] = useState<string | null>(null)
  const [draggingNoteId, setDraggingNoteId] = useState<string | null>(null)
  const [dropTargetKey, setDropTargetKey] = useState<string | null>(null)
  const dropTargetRef = useRef<string | null>(null)
  const [panelOpen, setPanelOpen] = useState(false)

  // Pointer-driven note dragging. Native HTML5 drag-and-drop is unreliable in
  // Tauri's WKWebView, so we track the pointer ourselves and hit-test the drop
  // zones (`.note-zone[data-drop-anchor]`) with elementFromPoint.
  useEffect(() => {
    if (draggingNoteId === null) return

    function setTarget(key: string | null) {
      dropTargetRef.current = key
      setDropTargetKey(key)
    }

    function onMove(e: PointerEvent) {
      const el = document.elementFromPoint(e.clientX, e.clientY)
      const zone = el?.closest<HTMLElement>('.note-zone[data-drop-anchor]')
      setTarget(zone?.dataset.dropAnchor ?? null)
    }

    function onUp() {
      const key = dropTargetRef.current
      if (key !== null) moveNote(draggingNoteId!, key === 'top' ? null : key)
      setTarget(null)
      setDraggingNoteId(null)
    }

    window.addEventListener('pointermove', onMove)
    window.addEventListener('pointerup', onUp)
    return () => {
      window.removeEventListener('pointermove', onMove)
      window.removeEventListener('pointerup', onUp)
    }
  }, [draggingNoteId, moveNote])

  const [selection, setSelection] = useState<Selection | null>(null)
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

  function select(start: number, end: number) {
    setSelection({ start, end, text: computeSelectedText(start, end) })
  }

  function clearSelection() {
    setSelection(null)
    setAnchorLine(null)
    setCursorLine(null)
  }

  /** Resolve the current selection to the backend invocation payload. */
  function resolveInvokeArgs(sel: Selection): InvokeArgs {
    const slice = lines.slice(sel.start, sel.end + 1)
    const entry_ids = slice.filter(l => l.kind === 'transcript').map(l => (l as Extract<Line, { kind: 'transcript' }>).entryId)
    const lastEntry = [...slice].reverse().find(l => l.kind === 'transcript') as Extract<Line, { kind: 'transcript' }> | undefined
    return { entry_ids, text: sel.text, anchor: lastEntry ? lastEntry.entryId : null }
  }

  function runPlugin(pluginId: string) {
    if (!selection) return
    invokePlugin(pluginId, resolveInvokeArgs(selection), undefined, onToast)
    clearSelection()
  }

  function runCustom(prompt: string) {
    if (!selection) return
    invokePlugin('custom', resolveInvokeArgs(selection), prompt, onToast)
    clearSelection()
  }

  const handleLineClick = useCallback((lineIndex: number, extend: boolean) => {
    if (extend && anchorLine !== null) {
      const start = Math.min(anchorLine, lineIndex)
      const end = Math.max(anchorLine, lineIndex)
      setCursorLine(lineIndex)
      setSelection({ start, end, text: computeSelectedText(start, end) })
    } else {
      setAnchorLine(lineIndex)
      setCursorLine(lineIndex)
      setSelection({ start: lineIndex, end: lineIndex, text: computeSelectedText(lineIndex, lineIndex) })
    }
  // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [anchorLine, lines])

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
        clearSelection()
        return
      }

      if (e.key === 'c' && e.metaKey && selection) {
        e.preventDefault()
        navigator.clipboard.writeText(selection.text).then(() => onToast('Copied!'))
        return
      }

      if (e.key === 'n' && e.metaKey) {
        e.preventDefault()
        // Anchor after the cursor line, or at the end if nothing is selected.
        let anchor: string | null = entries.length ? entries[entries.length - 1].utterance_id : null
        if (cursorLine !== null && lines[cursorLine]) {
          const line = lines[cursorLine]
          anchor = line.kind === 'transcript' ? line.entryId : line.note.anchor
        }
        addNote(anchor).then(id => setNewNoteId(id))
        return
      }

      if (e.key === 's' && e.metaKey && lines.length > 0) {
        e.preventDefault()
        setAnchorLine(0)
        setCursorLine(0)
        select(0, 0)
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
          select(start, end)
        } else {
          setAnchorLine(newCursor)
          setCursorLine(newCursor)
          select(newCursor, newCursor)
        }
      }
    }
    window.addEventListener('keydown', handleKeyDown)
    return () => window.removeEventListener('keydown', handleKeyDown)
  // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [selection, cursorLine, anchorLine, lines, phase, togglePause, entries])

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

  const topThreads = pluginRender === 'inline' ? threads.filter(t => t.visible && t.anchor === null) : []

  return (
    <div
      className="transcript-screen"
      onClick={e => {
        const target = e.target as HTMLElement
        if (!target.closest('.line-row') && !target.closest('.fab-bar')) {
          clearSelection()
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
              {topThreads.map(t => (
                <LLMThreadCard
                  key={t.id}
                  thread={t}
                  onRerun={(id) => rerunThread(id, onToast)}
                  onDismiss={dismissThread}
                />
              ))}
              {/* Drop zone before all entries */}
              <NoteZone
                anchorKey="top"
                droppable={draggingNoteId !== null}
                isDragging={!!draggingNoteId}
                isDropTarget={dropTargetKey === 'top'}
                onAdd={() => addNote(null).then(id => setNewNoteId(id))}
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
                        onDragStart={(_e, id) => setDraggingNoteId(id)}
                        onRunPlugin={runPlugin}
                        onRunCustom={runCustom}
                        onCopy={() => navigator.clipboard.writeText(selection?.text ?? '').then(() => onToast('Copied!'))}
                      />
                      <NoteZone
                        anchorKey={`note-${line.id}`}
                        droppable={false}
                        isDragging={!!draggingNoteId}
                        isDropTarget={false}
                        onAdd={() => addNote(line.note.anchor).then(id => setNewNoteId(id))}
                      />
                    </div>
                  )
                }

                // transcript line
                const lineThreads = pluginRender === 'inline'
                  ? threads.filter(t => t.visible && t.anchor === line.entryId)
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
                      onRunPlugin={runPlugin}
                      onRunCustom={runCustom}
                      onCopy={() => navigator.clipboard.writeText(selection?.text ?? '').then(() => onToast('Copied!'))}
                      onRerunThread={(id) => rerunThread(id, onToast)}
                      onDismissThread={dismissThread}
                      onEditEntry={editEntry}
                    />
                    <NoteZone
                      anchorKey={line.entryId}
                      droppable={draggingNoteId !== null}
                      isDragging={!!draggingNoteId}
                      isDropTarget={dropTargetKey === line.entryId}
                      onAdd={() => addNote(line.entryId).then(id => setNewNoteId(id))}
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
            onRerun={(id) => rerunThread(id, onToast)}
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
  anchorKey: string
  /** Whether this zone participates in the active drag as a drop target. */
  droppable: boolean
  isDragging: boolean
  isDropTarget: boolean
  onAdd: () => void
}

function NoteZone({ anchorKey, droppable, isDragging, isDropTarget, onAdd }: NoteZoneProps) {
  return (
    <div
      className={`note-zone${isDragging ? ' note-zone--drag' : ''}${isDropTarget ? ' note-zone--active' : ''}`}
      data-drop-anchor={droppable ? anchorKey : undefined}
    >
      {!isDragging && (
        <button className="note-zone-add" onClick={onAdd} title="Add note">+</button>
      )}
    </div>
  )
}
