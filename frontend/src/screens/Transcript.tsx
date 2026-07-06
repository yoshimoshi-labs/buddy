import { useEffect, useRef, useCallback, useState } from 'react'
import './Transcript.css'
import TranscriptLine from '../components/TranscriptLine'
import ResponseSidePanel from '../components/ResponseSidePanel'
import { useTranscript, type RecordingPhase } from '../hooks/useTranscript'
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
    phase,
    autoscroll,
    setAutoscroll,
    startRecording,
    stopRecording,
    togglePause,
    resetTranscript,
    exportTranscript,
    editEntry,
  } = useTranscript(onPhaseChange)

  const { selection, setSelection, threads, plugins, pluginRender, invokePlugin, rerunThread, dismissThread } = usePlugins()
  const [panelOpen, setPanelOpen] = useState(false)

  useEffect(() => {
    if (pluginRender === 'panel' && threads.some(t => t.visible)) {
      setPanelOpen(true)
    }
  }, [threads, pluginRender])

  const scrollRef = useRef<HTMLDivElement>(null)

  const handleLineClick = useCallback((index: number, extend: boolean) => {
    setSelection(prev => {
      if (!prev || !extend) return { start: index, end: index }
      return { start: Math.min(prev.start, index), end: Math.max(prev.end, index) }
    })
  }, [setSelection])

  useEffect(() => {
    function handleKeyDown(e: KeyboardEvent) {
      if (e.key === 'Escape') setSelection(null)
    }
    window.addEventListener('keydown', handleKeyDown)
    return () => window.removeEventListener('keydown', handleKeyDown)
  }, [setSelection])

  const hasLines = entries.length > 0
  const isLive = phase === 'recording'
  const isPaused = phase === 'paused'
  const showEmpty = !hasLines && phase === 'idle'
  const showFooter = hasLines || isLive || isPaused
  const showControls = hasLines || isLive || isPaused
  const showStop = isLive || isPaused
  const showResetExport = !isLive && !isPaused && hasLines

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
        if (!target.closest('.tl-toolbar, .tl-minimal') && !target.closest('.fab-bar')) {
          setSelection(null)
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

        {hasLines && (
          <div className="transcript-lines">
            {entries.map((entry, idx) => {
              const isSelected = selection !== null && idx >= selection.start && idx <= selection.end
              const showActionBar = selection !== null && idx === selection.start
              const lineThreads = pluginRender === 'inline'
                ? threads.filter(t => t.visible && t.anchor === idx)
                : []
              return (
                <TranscriptLine
                  key={entry.utterance_id}
                  entry={entry}
                  variant={variant}
                  index={idx}
                  isSelected={isSelected}
                  showActionBar={showActionBar}
                  allowEditing={allowEditing}
                  plugins={plugins}
                  threads={lineThreads}
                  onLineClick={handleLineClick}
                  onRunPlugin={(id) => invokePlugin(id, undefined, onToast)}
                  onRunCustom={(p) => invokePlugin('custom', p, onToast)}
                  onRerunThread={rerunThread}
                  onDismissThread={dismissThread}
                  onEditEntry={editEntry}
                />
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
          {/* Primary action: Start (idle) / Pause (recording) / Resume (paused) */}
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

          {/* Stop */}
          {showStop && (
            <button className="ctrl-icon-btn ctrl-icon-btn--stop" onClick={handleStop} title="Stop">
              <span className="icon-stop" />
            </button>
          )}

          {/* Reset */}
          {showResetExport && (
            <button className="ctrl-icon-btn ctrl-icon-btn--field" onClick={handleReset} title="Reset transcript">
              ↺
            </button>
          )}

          {/* Export */}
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
