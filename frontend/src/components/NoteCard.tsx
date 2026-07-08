import { useState, useRef, useEffect } from 'react'
import './NoteCard.css'
import type { NoteItem } from '../session/types'
import type { PluginConfig } from '../plugins/types'
import LineRow from './LineRow'

interface Props {
  note: NoteItem
  variant: 'toolbar' | 'minimal'
  lineIndex: number
  isDragging: boolean
  autoFocus: boolean
  isSelected: boolean
  showActionBar: boolean
  plugins: PluginConfig[]
  threadCount?: number
  flipDown?: boolean
  onLineClick: (lineIndex: number, extend: boolean) => void
  onUpdate: (id: string, text: string) => void
  onDelete: (id: string) => void
  onDragStart: (e: React.PointerEvent, id: string) => void
  onRunPlugin: (pluginId: string) => void
  onRunCustom: (prompt: string) => void
  onCopy?: () => void
}

export default function NoteCard({
  note,
  variant,
  lineIndex,
  isDragging,
  autoFocus,
  isSelected,
  showActionBar,
  plugins,
  threadCount = 0,
  flipDown = false,
  onLineClick,
  onUpdate,
  onDelete,
  onDragStart,
  onRunPlugin,
  onRunCustom,
  onCopy,
}: Props) {
  const [editing, setEditing] = useState(autoFocus)
  const [draft, setDraft] = useState(note.text)
  const textareaRef = useRef<HTMLTextAreaElement>(null)

  useEffect(() => {
    if (editing && textareaRef.current) {
      textareaRef.current.focus()
      textareaRef.current.selectionStart = textareaRef.current.value.length
    }
  }, [editing])

  function startEditing(e: React.MouseEvent) {
    e.stopPropagation()
    setDraft(note.text)
    setEditing(true)
  }

  function commitEdit() {
    const trimmed = draft.trim()
    if (!trimmed) {
      onDelete(note.id)
    } else {
      if (trimmed !== note.text) onUpdate(note.id, trimmed)
      setEditing(false)
    }
  }

  function handleKeyDown(e: React.KeyboardEvent) {
    if (e.key === 'Enter' && !e.shiftKey) {
      e.preventDefault()
      commitEdit()
    } else if (e.key === 'Escape') {
      if (!note.text) {
        onDelete(note.id)
      } else {
        setDraft(note.text)
        setEditing(false)
      }
    }
  }

  const draggable = !!note.text && !editing
  const dragHandle = (
    <span
      className="nc-drag-handle"
      title="Drag to move"
      style={{ cursor: draggable ? 'grab' : 'default', touchAction: 'none' }}
      onPointerDown={draggable ? (e) => { e.preventDefault(); e.stopPropagation(); onDragStart(e, note.id) } : undefined}
    >⠿</span>
  )

  const threadBadge = threadCount > 0
    ? <span className="tl-thread-badge">{threadCount}</span>
    : null

  const deleteBtn = (
    <button
      className="nc-delete"
      title="Delete note"
      onClick={e => { e.stopPropagation(); onDelete(note.id) }}
    >×</button>
  )

  if (variant === 'toolbar') {
    const textEl = editing ? (
      <textarea
        ref={textareaRef}
        className="nc-textarea"
        value={draft}
        placeholder="Add a note…"
        onChange={e => setDraft(e.target.value)}
        onBlur={commitEdit}
        onKeyDown={handleKeyDown}
        onClick={e => e.stopPropagation()}
      />
    ) : (
      <span className="nc-text" onDoubleClick={startEditing}>
        {note.text || <span className="nc-placeholder">Add a note…</span>}
      </span>
    )

    return (
      <LineRow
        lineIndex={lineIndex}
        isSelected={isSelected}
        showActionBar={showActionBar}
        plugins={plugins}
        flipDown={flipDown}
        onLineClick={onLineClick}
        onRunPlugin={onRunPlugin}
        onRunCustom={onRunCustom}
        onCopy={onCopy}
      >
        <div className={`nc-toolbar${isDragging ? ' nc-dragging' : ''}`}>
          {dragHandle}
          <span className="nc-pill">note</span>
          {textEl}
          {threadBadge}
          {deleteBtn}
        </div>
      </LineRow>
    )
  }

  const textMinimalEl = editing ? (
    <textarea
      ref={textareaRef}
      className="nc-textarea nc-textarea--minimal"
      value={draft}
      placeholder="Add a note…"
      onChange={e => setDraft(e.target.value)}
      onBlur={commitEdit}
      onKeyDown={handleKeyDown}
      onClick={e => e.stopPropagation()}
    />
  ) : (
    <div className="nc-text-minimal" onDoubleClick={startEditing}>
      {note.text || <span className="nc-placeholder">Add a note…</span>}
    </div>
  )

  return (
    <LineRow
      lineIndex={lineIndex}
      isSelected={isSelected}
      showActionBar={showActionBar}
      plugins={plugins}
      flipDown={flipDown}
      onLineClick={onLineClick}
      onRunPlugin={onRunPlugin}
      onRunCustom={onRunCustom}
    >
      <div className={`nc-minimal${isDragging ? ' nc-dragging' : ''}`}>
        {dragHandle}
        <div className="nc-minimal-body">
          <div className="nc-label">note</div>
          {textMinimalEl}
        </div>
        {threadBadge}
        {deleteBtn}
      </div>
    </LineRow>
  )
}
