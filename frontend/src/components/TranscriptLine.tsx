import { useState, useRef, useEffect } from 'react'
import './TranscriptLine.css'
import type { TranscriptItem, ActiveThread } from '../session/types'
import type { PluginConfig } from '../plugins/types'
import LineRow from './LineRow'
import LLMThreadCard from './LLMThreadCard'

interface Props {
  item: TranscriptItem
  variant: 'toolbar' | 'minimal'
  lineIndex: number
  speakerLabel?: string
  isSelected?: boolean
  showActionBar?: boolean
  allowEditing?: boolean
  /** This line continues a run from the same speaker as the line above. */
  continuesSpeaker?: boolean
  /** Collapse the speaker pill on continued lines (setting-driven). */
  collapsePill?: boolean
  /** The most recent line while recording — the live edge where text arrives. */
  isLiveTail?: boolean
  plugins?: PluginConfig[]
  threads?: ActiveThread[]
  threadCount?: number
  onLineClick?: (lineIndex: number, extend: boolean) => void
  onRunPlugin?: (pluginId: string) => void
  onRunCustom?: (prompt: string) => void
  onCopy?: () => void
  onRerunThread?: (id: string) => void
  onDismissThread?: (id: string) => void
  onEditItem?: (id: string, text: string) => void
  onDeleteItem?: (id: string) => void
}

function speakerStyle(speaker: string): { color: string; background: string } {
  if (speaker === 'You') return { color: 'var(--speaker-you)', background: 'var(--speaker-you-bg)' }
  if (speaker === 'Them') return { color: 'var(--speaker-them)', background: 'var(--speaker-them-bg)' }
  return { color: 'var(--subtext)', background: 'rgba(134,134,139,0.13)' }
}

export default function TranscriptLine({
  item,
  variant,
  lineIndex,
  speakerLabel,
  isSelected = false,
  showActionBar = false,
  allowEditing = false,
  continuesSpeaker = false,
  collapsePill = false,
  isLiveTail = false,
  plugins = [],
  threads = [],
  threadCount = 0,
  onLineClick,
  onRunPlugin,
  onRunCustom,
  onCopy,
  onRerunThread,
  onDismissThread,
  onEditItem,
  onDeleteItem,
}: Props) {
  const { color, background: pillBg } = speakerStyle(item.speaker)
  const displayLabel = speakerLabel ?? item.speaker
  const isProvisional = item.state === 'provisional'
  const pillCollapsed = collapsePill && continuesSpeaker

  const [editing, setEditing] = useState(false)
  const [draft, setDraft] = useState('')
  const textareaRef = useRef<HTMLTextAreaElement>(null)

  // The "settle": when the fast preview pass is replaced by the confirmed pass,
  // play a one-shot resolve on the text (blur → crisp) so words feel like they
  // lock in rather than snap-swap. Detect the provisional→confirmed edge.
  const prevStateRef = useRef(item.state)
  const [settling, setSettling] = useState(false)
  useEffect(() => {
    if (prevStateRef.current === 'provisional' && item.state === 'confirmed') {
      setSettling(true)
    }
    prevStateRef.current = item.state
  }, [item.state])

  const textClass = (base: string) =>
    `${base}${isProvisional ? ' tl-text--prov' : ''}${settling ? ' tl-text--settle' : ''}`

  const liveCaret = isLiveTail ? <span className="tl-caret" aria-hidden="true" /> : null

  useEffect(() => {
    if (editing && textareaRef.current) {
      textareaRef.current.focus()
      textareaRef.current.selectionStart = textareaRef.current.value.length
    }
  }, [editing])

  function handleDoubleClick(e: React.MouseEvent) {
    if (!allowEditing || isProvisional) return
    e.stopPropagation()
    setDraft(item.text)
    setEditing(true)
  }

  function commitEdit() {
    const trimmed = draft.trim()
    if (trimmed && trimmed !== item.text) {
      onEditItem?.(item.id, trimmed)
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

  const threadCards = threads.map(t => (
    <LLMThreadCard
      key={t.id}
      thread={t}
      onRerun={onRerunThread ?? (() => {})}
      onDismiss={onDismissThread ?? (() => {})}
    />
  ))

  // Delete only when confirmed: deleting a provisional item would resurrect it
  // when the pipeline sends the confirmed upsert for the same utterance.
  const deleteBtn = !isProvisional && onDeleteItem ? (
    <button
      className="tl-delete"
      title="Delete line"
      onClick={e => { e.stopPropagation(); onDeleteItem(item.id) }}
    >×</button>
  ) : null

  const threadBadge = threadCount > 0
    ? <span className="tl-thread-badge">{threadCount}</span>
    : null

  const content = variant === 'toolbar' ? (
    <div
      className="tl-toolbar"
      onDoubleClick={handleDoubleClick}
    >
      {pillCollapsed ? (
        <span className="tl-pill tl-pill--cont" title={displayLabel}>
          <span className="tl-pill-dot" style={{ background: color }} />
        </span>
      ) : (
        <span
          className={`tl-pill${isProvisional ? ' tl-pill--prov' : ''}`}
          style={{ background: pillBg, color }}
        >
          {displayLabel}
        </span>
      )}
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
        <span
          className={textClass('tl-text')}
          onAnimationEnd={() => setSettling(false)}
        >{item.text}{liveCaret}</span>
      )}
      {threadBadge}
      {deleteBtn}
    </div>
  ) : (
    <div className="tl-minimal" onDoubleClick={handleDoubleClick}>
      {pillCollapsed ? (
        <div className="tl-speaker-label tl-speaker-label--cont" title={displayLabel}>
          <span className="tl-pill-dot" style={{ background: color }} />
        </div>
      ) : (
        <div className={`tl-speaker-label${isProvisional ? ' tl-speaker-label--prov' : ''}`} style={{ color }}>{displayLabel}</div>
      )}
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
        <div
          className={textClass('tl-text-minimal')}
          onAnimationEnd={() => setSettling(false)}
        >{item.text}{liveCaret}</div>
      )}
      {threadBadge}
      {deleteBtn}
    </div>
  )

  return (
    <>
      <LineRow
        lineIndex={lineIndex}
        isSelected={isSelected}
        showActionBar={showActionBar}
        plugins={plugins}
        flipDown={lineIndex <= 1}
        onLineClick={onLineClick ?? (() => {})}
        onRunPlugin={onRunPlugin ?? (() => {})}
        onRunCustom={onRunCustom ?? (() => {})}
        onCopy={onCopy}
      >
        {content}
      </LineRow>
      {threadCards}
    </>
  )
}
