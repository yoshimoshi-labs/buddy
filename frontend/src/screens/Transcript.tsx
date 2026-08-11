import { useEffect, useRef, useCallback, useState } from 'react'
import './Transcript.css'
import TranscriptLine from '../components/TranscriptLine'
import NoteCard from '../components/NoteCard'
import LLMThreadCard from '../components/LLMThreadCard'
import ResponseSidePanel from '../components/ResponseSidePanel'
import { useSession, type InvokeArgs } from '../hooks/useSession'
import { usePluginConfig } from '../hooks/usePluginConfig'
import { useSettings } from '../hooks/useSettings'
import type { RecordingPhase } from '../session/types'

interface Props {
  onToast: (msg: string) => void
  onPhaseChange?: (p: RecordingPhase) => void
  onWordCountChange?: (n: number) => void
  /** True while a file-transcription batch is running — recording is blocked
   * (§8 mutual exclusion). */
  recordingBlocked?: boolean
}

/** An index selection over `items`, plus the joined text. */
interface Selection {
  start: number
  end: number
  text: string
}

export default function Transcript({ onToast, onPhaseChange, onWordCountChange, recordingBlocked = false }: Props) {
  const { settings } = useSettings()
  const variant = settings?.transcript_variant ?? 'toolbar'
  const allowEditing = settings?.allow_editing ?? false
  const collapseSpeakerRuns = settings?.collapse_speaker_runs ?? true
  const micLabel = settings?.mic_label ?? 'MIC'
  const systemLabel = settings?.system_label ?? 'SYSTEM'
  const {
    items,
    entries,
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
    addNote,
    updateItem,
    deleteItem,
    moveItem,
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
  const [allResponsesCollapsed, setAllResponsesCollapsed] = useState(false)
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
      if (key !== null) moveItem(draggingNoteId!, key === 'top' ? null : key)
      setTarget(null)
      setDraggingNoteId(null)
    }

    window.addEventListener('pointermove', onMove)
    window.addEventListener('pointerup', onUp)
    return () => {
      window.removeEventListener('pointermove', onMove)
      window.removeEventListener('pointerup', onUp)
    }
  }, [draggingNoteId, moveItem])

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
    return items.slice(start, end + 1)
      .map(i => i.text)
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
    const slice = items.slice(sel.start, sel.end + 1)
    const item_ids = slice.map(i => i.id)
    const last = slice[slice.length - 1]
    return { item_ids, text: sel.text, anchor: last ? last.id : null }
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
  }, [anchorLine, items])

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
        // Anchor after the cursor item, or at the end if nothing is selected.
        let anchor: string | null = items.length ? items[items.length - 1].id : null
        if (cursorLine !== null && items[cursorLine]) {
          anchor = items[cursorLine].id
        }
        addNote(anchor).then(id => setNewNoteId(id))
        return
      }

      if (e.key === 's' && e.metaKey && items.length > 0) {
        e.preventDefault()
        setAnchorLine(0)
        setCursorLine(0)
        select(0, 0)
        return
      }

      if ((e.key === 'ArrowUp' || e.key === 'ArrowDown') && cursorLine !== null && items.length > 0) {
        e.preventDefault()
        const newCursor = e.key === 'ArrowUp'
          ? Math.max(0, cursorLine - 1)
          : Math.min(items.length - 1, cursorLine + 1)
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
  }, [selection, cursorLine, anchorLine, items, phase, togglePause])

  // Scroll cursor line into view when navigating with keyboard
  useEffect(() => {
    if (cursorLine === null || !scrollRef.current) return
    const el = scrollRef.current.querySelector<HTMLElement>(`[data-line-index="${cursorLine}"]`)
    el?.scrollIntoView({ block: 'nearest', behavior: 'smooth' })
  }, [cursorLine])

  const hasLines = items.length > 0
  const isLive = phase === 'recording'
  const isPaused = phase === 'paused'
  const showLines = hasLines || isLive || isPaused
  const showEmpty = !showLines && phase === 'idle'
  const showControls = hasLines || isLive || isPaused
  const showStop = isLive || isPaused
  const showResetExport = !isLive && !isPaused && hasLines

  const wordCount = entries
    .filter(e => e.state === 'confirmed')
    .reduce((n, e) => n + e.text.split(' ').filter(Boolean).length, 0)

  useEffect(() => { onWordCountChange?.(wordCount) }, [wordCount, onWordCountChange])

  const ctrlBottom = '20px'

  useEffect(() => {
    if (autoscroll && scrollRef.current) {
      const el = scrollRef.current
      el.scrollTop = el.scrollHeight
    }
  }, [items, autoscroll])

  function handleScroll() {
    const el = scrollRef.current
    if (!el) return
    const atBottom = el.scrollHeight - el.clientHeight - el.scrollTop < 4
    if (!atBottom) setAutoscroll(false)
  }

  async function handleStart() {
    if (recordingBlocked) {
      onToast('Finish file transcription before recording.')
      return
    }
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
              <button className="ctrl-start-pill" onClick={handleStart} disabled={recordingBlocked}>
                <span className="ctrl-dot" />
                Start
              </button>
              {recordingBlocked && (
                <p className="transcript-blocked-note">
                  A file transcription batch is running. Finish it before recording.
                </p>
              )}
            </div>
          )}

          {showLines && (
            <div className="transcript-lines">
              {/* Drop zone before all items */}
              <NoteZone
                anchorKey="top"
                droppable={draggingNoteId !== null}
                isDragging={!!draggingNoteId}
                isDropTarget={dropTargetKey === 'top'}
                onAdd={() => addNote(null).then(id => setNewNoteId(id))}
              />
              {items.map((item, lineIndex) => {
                const isSelected = selection !== null && lineIndex >= selection.start && lineIndex <= selection.end
                const showActionBar = selection !== null && lineIndex === selection.start
                const lineThreads = !allResponsesCollapsed && pluginRender === 'inline'
                  ? threads.filter(t => t.visible && t.anchor === item.id)
                  : []
                const lineThreadCount = threads
                  .filter(t => t.anchor === item.id)
                  .reduce((sum, t) => sum + t.turns.filter(turn => turn.role === 'assistant').length, 0)

                if (item.kind === 'note') {
                  return (
                    <div key={item.id}>
                      <NoteCard
                        note={item}
                        variant={variant}
                        lineIndex={lineIndex}
                        isDragging={draggingNoteId === item.id}
                        autoFocus={newNoteId === item.id}
                        isSelected={isSelected}
                        showActionBar={showActionBar}
                        plugins={plugins}
                        threadCount={lineThreadCount}
                        flipDown={lineIndex <= 1}
                        onLineClick={handleLineClick}
                        onUpdate={updateItem}
                        onDelete={deleteItem}
                        onDragStart={(_e, id) => setDraggingNoteId(id)}
                        onRunPlugin={runPlugin}
                        onRunCustom={runCustom}
                        onCopy={() => navigator.clipboard.writeText(selection?.text ?? '').then(() => onToast('Copied!'))}
                      />
                      {lineThreads.map(t => (
                        <LLMThreadCard
                          key={t.id}
                          thread={t}
                          onRerun={(id) => rerunThread(id, onToast)}
                          onDismiss={dismissThread}
                        />
                      ))}
                      <NoteZone
                        anchorKey={item.id}
                        droppable={draggingNoteId !== null && draggingNoteId !== item.id}
                        isDragging={!!draggingNoteId}
                        isDropTarget={dropTargetKey === item.id}
                        onAdd={() => addNote(item.id).then(id => setNewNoteId(id))}
                      />
                    </div>
                  )
                }

                // transcript item
                const prev = items[lineIndex - 1]
                const continuesSpeaker = prev?.kind === 'transcript' && prev.speaker === item.speaker
                const isLiveTail = isLive && lineIndex === items.length - 1 && item.state === 'provisional'
                return (
                  <div key={item.id}>
                    <TranscriptLine
                      item={item}
                      variant={variant}
                      lineIndex={lineIndex}
                      speakerLabel={item.speaker === 'You' ? micLabel : item.speaker === 'Them' ? systemLabel : item.speaker}
                      isSelected={isSelected}
                      showActionBar={showActionBar}
                      allowEditing={allowEditing}
                      continuesSpeaker={continuesSpeaker}
                      collapsePill={collapseSpeakerRuns}
                      isLiveTail={isLiveTail}
                      plugins={plugins}
                      threads={lineThreads}
                      threadCount={lineThreadCount}
                      onLineClick={handleLineClick}
                      onRunPlugin={runPlugin}
                      onRunCustom={runCustom}
                      onCopy={() => navigator.clipboard.writeText(selection?.text ?? '').then(() => onToast('Copied!'))}
                      onRerunThread={(id) => rerunThread(id, onToast)}
                      onDismissThread={dismissThread}
                      onEditItem={updateItem}
                      onDeleteItem={deleteItem}
                    />
                    <NoteZone
                      anchorKey={item.id}
                      droppable={draggingNoteId !== null}
                      isDragging={!!draggingNoteId}
                      isDropTarget={dropTargetKey === item.id}
                      onAdd={() => addNote(item.id).then(id => setNewNoteId(id))}
                    />
                  </div>
                )
              })}
            </div>
          )}
        </div>

        {pluginRender === 'panel' && panelOpen && !allResponsesCollapsed && (
          <ResponseSidePanel
            threads={threads}
            onRerun={(id) => rerunThread(id, onToast)}
            onDismiss={dismissThread}
            onClose={() => setPanelOpen(false)}
          />
        )}
      </div>

      {showControls && (
        <div className="ctrl-bar" style={{ bottom: ctrlBottom }}>
          <div className={`ctrl-capsule${isLive ? ' ctrl-capsule--live' : ''}`}>
            {!isLive && !isPaused && (
              <button
                className="ctrl-seg ctrl-seg--primary"
                onClick={handleStart}
                disabled={recordingBlocked}
                title={recordingBlocked ? 'A file transcription batch is running' : undefined}
              >
                <span className="ctrl-dot" />
                Start
              </button>
            )}
            {isLive && (
              <button className="ctrl-seg ctrl-seg--pause" onClick={togglePause} title="Pause">
                <span className="icon-pause">
                  <span />
                  <span />
                </span>
              </button>
            )}
            {isPaused && (
              <button className="ctrl-seg ctrl-seg--resume" onClick={togglePause} title="Resume">
                <span className="icon-play" />
              </button>
            )}
            {showStop && (
              <button className="ctrl-seg ctrl-seg--stop" onClick={handleStop} title="Stop">
                <span className="icon-stop" />
              </button>
            )}
            {showResetExport && (
              <button className="ctrl-seg" onClick={handleReset} title="Reset transcript">
                <span className="icon-reset">↺</span>
              </button>
            )}
            {showResetExport && (
              <button className="ctrl-seg" onClick={handleExport} title="Export transcript">
                <span className="icon-export">
                  <span className="icon-export-arrow" />
                  <span className="icon-export-chevron" />
                  <span className="icon-export-base" />
                </span>
              </button>
            )}
            {threads.length > 0 && (
              <button
                className="ctrl-seg ctrl-seg--icon"
                onClick={() => setAllResponsesCollapsed(c => !c)}
                title={allResponsesCollapsed ? 'Show all responses' : 'Hide all responses'}
              >
                <span className={`ctrl-caret${allResponsesCollapsed ? ' ctrl-caret--collapsed' : ''}`} />
              </button>
            )}
          </div>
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
