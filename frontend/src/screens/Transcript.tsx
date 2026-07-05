import { useEffect, useRef, useState, useCallback } from 'react'
import './Transcript.css'
import TranscriptLine from '../components/TranscriptLine'
import { useTranscript, type RecordingPhase } from '../hooks/useTranscript'
import type { LineSelection, PluginConfig } from '../plugins/types'

interface Props {
  onToast: (msg: string) => void
  onPhaseChange?: (p: RecordingPhase) => void
  variant?: 'toolbar' | 'minimal'
  plugins?: PluginConfig[]
  onRunPlugin?: (pluginId: string, selection: LineSelection) => void
  onRunCustom?: (prompt: string, selection: LineSelection) => void
}

export default function Transcript({ onToast, onPhaseChange, variant = 'toolbar', plugins = [], onRunPlugin, onRunCustom }: Props) {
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
  } = useTranscript(onPhaseChange)

  const scrollRef = useRef<HTMLDivElement>(null)
  const [selection, setSelection] = useState<LineSelection | null>(null)

  const handleLineClick = useCallback((index: number, extend: boolean) => {
    setSelection(prev => {
      if (!prev || !extend) return { start: index, end: index }
      return { start: Math.min(prev.start, index), end: Math.max(prev.end, index) }
    })
  }, [])

  useEffect(() => {
    function handleKeyDown(e: KeyboardEvent) {
      if (e.key === 'Escape') setSelection(null)
    }
    window.addEventListener('keydown', handleKeyDown)
    return () => window.removeEventListener('keydown', handleKeyDown)
  }, [])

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
      await stopRecording()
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
    <div className="transcript-screen">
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
          <div
            className="transcript-lines"
            onClick={e => {
              if ((e.target as HTMLElement).closest('.tl-toolbar, .tl-minimal') === null &&
                  (e.target as HTMLElement).closest('.fab-bar') === null) {
                setSelection(null)
              }
            }}
          >
            {entries.map((entry, idx) => {
              const isSelected = selection !== null && idx >= selection.start && idx <= selection.end
              const showActionBar = selection !== null && idx === selection.start
              return (
                <TranscriptLine
                  key={entry.utterance_id}
                  entry={entry}
                  variant={variant}
                  index={idx}
                  isSelected={isSelected}
                  showActionBar={showActionBar}
                  plugins={plugins}
                  onLineClick={handleLineClick}
                  onRunPlugin={onRunPlugin ? (id) => onRunPlugin(id, selection!) : undefined}
                  onRunCustom={onRunCustom ? (p) => onRunCustom(p, selection!) : undefined}
                />
              )
            })}
          </div>
        )}
      </div>

      {showFooter && (
        <div className="transcript-footer">
          <span className="transcript-status-dot" style={{ background: statusDotColor }} />
          <span>{statusText}</span>
          <div style={{ flex: 1 }} />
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
