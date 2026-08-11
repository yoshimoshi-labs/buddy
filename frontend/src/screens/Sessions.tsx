import { useCallback, useEffect, useMemo, useRef, useState } from 'react'
import { Search, ChevronLeft, Check } from 'lucide-react'
import * as backend from '../lib/backend'
import {
  lastAssistantText,
  promptText,
  type ItemDto,
  type SessionMeta,
  type SessionSnapshot,
  type ThreadDto,
} from '../session/types'
import './Sessions.css'

interface Props {
  onToast: (msg: string) => void
  onRestore: () => void
}

// ─── formatting ──────────────────────────────────────────────────────────────

function formatDate(ms: number): string {
  return new Date(ms).toLocaleString(undefined, {
    month: 'short',
    day: 'numeric',
    year: 'numeric',
    hour: 'numeric',
    minute: '2-digit',
  })
}

function formatEntries(n: number): string {
  return `${n} ${n === 1 ? 'entry' : 'entries'}`
}

// ─── transcript search index ─────────────────────────────────────────────────
//
// `list_sessions` returns metadata only, so body text has to come from the
// per-session snapshots. We fetch them once in the background and keep both a
// lowercased haystack (for matching) and the original text (for snippets).
// A module-level cache survives remounts so reopening Sessions is free.

interface Indexed { hay: string; raw: string }
const textCache = new Map<string, Indexed>()

/** A one-line excerpt around the first match, with the hit isolated so the row
 * can highlight it. Returns null when the term isn't in the body. */
function matchSnippet(raw: string, q: string): { pre: string; hit: string; post: string } | null {
  const i = raw.toLowerCase().indexOf(q)
  if (i < 0) return null
  const start = Math.max(0, i - 32)
  const end = Math.min(raw.length, i + q.length + 72)
  return {
    pre: (start > 0 ? '… ' : '') + raw.slice(start, i),
    hit: raw.slice(i, i + q.length),
    post: raw.slice(i + q.length, end) + (end < raw.length ? ' …' : ''),
  }
}

/** Session length, derived from the span of transcript timestamps in the loaded
 * snapshot (there is no duration in `SessionMeta`, by design). Returns null when
 * fewer than two timestamped lines exist, so the detail meta simply omits it. */
function sessionDuration(snap: SessionSnapshot): string | null {
  const ts: number[] = []
  for (const item of snap.items) {
    if (item.kind === 'transcript') ts.push(item.timestamp_ms)
  }
  if (ts.length < 2) return null
  const ms = Math.max(...ts) - Math.min(...ts)
  if (ms <= 0) return null
  const totalSec = Math.round(ms / 1000)
  if (totalSec < 60) return `${totalSec} sec`
  const min = Math.round(totalSec / 60)
  if (min < 60) return `${min} min`
  const h = Math.floor(min / 60)
  const m = min % 60
  return m === 0 ? `${h} h` : `${h} h ${m} min`
}

// ─── recency grouping ────────────────────────────────────────────────────────

type GroupKey = 'today' | 'week' | 'earlier'
const GROUP_LABEL: Record<GroupKey, string> = {
  today: 'Today',
  week: 'This week',
  earlier: 'Earlier',
}
const GROUP_ORDER: GroupKey[] = ['today', 'week', 'earlier']

function groupOf(ms: number, now: number): GroupKey {
  const startOfToday = new Date(now)
  startOfToday.setHours(0, 0, 0, 0)
  if (ms >= startOfToday.getTime()) return 'today'
  if (ms >= startOfToday.getTime() - 6 * 86_400_000) return 'week'
  return 'earlier'
}

// ─── AI-thread parsing (mirrors LLMThreadCard's read-only rendering) ─────────

interface Line { bullet: boolean; text: string }

function parseBody(text: string): Line[] {
  return text
    .split('\n')
    .map(l => l.trim())
    .filter(Boolean)
    .map(line => {
      const m = /^[-•*]\s+(.+)/.exec(line) ?? /^\d+\.\s+(.+)/.exec(line)
      return m ? { bullet: true, text: m[1] } : { bullet: false, text: line }
    })
}

function ThreadCard({ thread }: { thread: ThreadDto }) {
  const prompt = promptText(thread)
  const lines = parseBody(lastAssistantText(thread))
  const isCustom = thread.plugin_id === 'custom'
  return (
    <div className="sn-thread">
      <div className="sn-thread-header">
        <span className="sn-thread-dot" />
        <span className="sn-thread-plugin">{thread.plugin_name}</span>
        <span className="sn-thread-provider">{thread.provider}</span>
      </div>
      {isCustom && prompt && <p className="sn-thread-prompt">“{prompt}”</p>}
      <div className="sn-thread-body">
        {lines.map((line, i) => (
          <div key={i} className={`sn-thread-line${line.bullet ? ' sn-thread-line--bullet' : ''}`}>
            {line.bullet && <span className="sn-thread-bullet">•</span>}
            <span>{line.text}</span>
          </div>
        ))}
      </div>
    </div>
  )
}

// ─── detail transcript ───────────────────────────────────────────────────────

function speakerClass(speaker: string): string {
  if (speaker === 'You') return 'sn-pill--you'
  if (speaker === 'Them') return 'sn-pill--them'
  return 'sn-pill--other'
}

function EntryRow({ item }: { item: Extract<ItemDto, { kind: 'transcript' }> }) {
  return (
    <div className="sn-entry">
      <span className={`sn-pill ${speakerClass(item.speaker)}`}>{item.speaker}</span>
      <span className="sn-entry-text">{item.text}</span>
    </div>
  )
}

function NoteRow({ item }: { item: Extract<ItemDto, { kind: 'note' }> }) {
  return (
    <div className="sn-entry sn-entry--note">
      <span className="sn-pill sn-pill--note">note</span>
      <span className="sn-entry-text sn-entry-text--note">{item.text}</span>
    </div>
  )
}

/** Threads are anchored to a transcript item id; render each after its anchor,
 * exactly as the live view interleaves them, and any orphans at the end. */
function DetailBody({ snap }: { snap: SessionSnapshot }) {
  const byAnchor = useMemo(() => {
    const map = new Map<string, ThreadDto[]>()
    for (const t of snap.threads) {
      const key = t.anchor ?? ' orphan'
      const list = map.get(key) ?? []
      list.push(t)
      map.set(key, list)
    }
    return map
  }, [snap])

  const orphans = snap.threads.filter(t => !t.anchor || !snap.items.some(i => i.id === t.anchor))

  if (snap.items.length === 0 && snap.threads.length === 0) {
    return <div className="sn-detail-empty">This session has no transcript.</div>
  }

  return (
    <div className="sn-entries">
      {snap.items.map(item => (
        <div key={item.id} className="sn-entry-group">
          {item.kind === 'transcript' ? <EntryRow item={item} /> : <NoteRow item={item} />}
          {byAnchor.get(item.id)?.map(t => <ThreadCard key={t.id} thread={t} />)}
        </div>
      ))}
      {orphans.map(t => <ThreadCard key={t.id} thread={t} />)}
    </div>
  )
}

// ─── screen ──────────────────────────────────────────────────────────────────

export default function Sessions({ onToast, onRestore }: Props) {
  const [sessions, setSessions] = useState<SessionMeta[]>([])
  const [selectedId, setSelectedId] = useState<string | null>(null)
  const [snapshot, setSnapshot] = useState<SessionSnapshot | null>(null)
  const [loadingDetail, setLoadingDetail] = useState(false)
  const [query, setQuery] = useState('')
  const [editingTitle, setEditingTitle] = useState(false)
  const [titleDraft, setTitleDraft] = useState('')
  const [index, setIndex] = useState<Map<string, Indexed>>(() => new Map(textCache))
  const [indexing, setIndexing] = useState(false)
  const [selectMode, setSelectMode] = useState(false)
  const [checked, setChecked] = useState<Set<string>>(() => new Set())

  const rowRefs = useRef(new Map<string, HTMLButtonElement>())
  const titleInputRef = useRef<HTMLInputElement>(null)
  const searchInputRef = useRef<HTMLInputElement>(null)
  const didAutoSelect = useRef(false)
  // Set when the rename is dismissed via Escape so the blur it triggers cancels
  // instead of committing the draft.
  const renameCancelled = useRef(false)

  const loadList = useCallback(() => {
    backend.listSessions()
      .then(setSessions)
      .catch(e => console.error('list_sessions failed:', e))
  }, [])

  useEffect(() => { loadList() }, [loadList])

  // Build the transcript search index in the background: fetch each snapshot
  // once (bounded concurrency), cache it module-wide, and record its text so
  // search can match inside the transcript, not just the title.
  useEffect(() => {
    const pending = sessions.filter(s => !textCache.has(s.id))
    if (pending.length === 0) return
    let cancelled = false
    setIndexing(true)
    let cursor = 0
    const worker = async () => {
      while (!cancelled && cursor < pending.length) {
        const meta = pending[cursor++]
        try {
          const snap = await backend.loadSession(meta.id)
          const raw = snap.items.map(i => i.text).join('  ')
          const entry: Indexed = { hay: raw.toLowerCase(), raw }
          textCache.set(meta.id, entry)
          if (!cancelled) setIndex(prev => new Map(prev).set(meta.id, entry))
        } catch (e) {
          console.error('index session failed:', meta.id, e)
          textCache.set(meta.id, { hay: '', raw: '' }) // don't retry a bad one
        }
      }
    }
    const pool = Array.from({ length: Math.min(5, pending.length) }, worker)
    Promise.all(pool).then(() => { if (!cancelled) setIndexing(false) })
    return () => { cancelled = true }
    // Re-runs when the session list changes; `index` is intentionally excluded
    // (it's write-through via the module cache) to avoid a fetch loop.
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [sessions])

  // Filter + group. Newest first is the backend's order; preserve it per group.
  const groups = useMemo(() => {
    const now = Date.now()
    const q = query.trim().toLowerCase()
    const filtered = q
      ? sessions.filter(s =>
          s.title.toLowerCase().includes(q) || (index.get(s.id)?.hay.includes(q) ?? false),
        )
      : sessions
    const buckets: Record<GroupKey, SessionMeta[]> = { today: [], week: [], earlier: [] }
    for (const s of filtered) buckets[groupOf(s.started_at_ms, now)].push(s)
    return GROUP_ORDER
      .map(key => ({ key, items: buckets[key] }))
      .filter(g => g.items.length > 0)
  }, [sessions, query, index])

  const flatIds = useMemo(() => groups.flatMap(g => g.items.map(s => s.id)), [groups])

  const selectSession = useCallback((id: string) => {
    setSelectedId(id)
    setEditingTitle(false)
    setSnapshot(null)
    setLoadingDetail(true)
    backend.loadSession(id)
      .then(s => { setSnapshot(s); setLoadingDetail(false) })
      .catch(e => {
        console.error('load_session failed:', e)
        setLoadingDetail(false)
        onToast('Failed to load session.')
      })
  }, [onToast])

  // On wide layouts, open the most recent session so the detail pane is never
  // empty on arrival. On narrow layouts the visitor should land on the list.
  useEffect(() => {
    if (didAutoSelect.current || sessions.length === 0) return
    didAutoSelect.current = true
    if (window.matchMedia('(min-width: 720px)').matches) {
      selectSession(sessions[0].id)
    }
  }, [sessions, selectSession])

  // If the selected session drops out of the filtered view, keep the detail as
  // it is (searching shouldn't yank the reader out); selection just isn't shown
  // as active in the list. Nothing to do here — intentional.

  function handleListKeyDown(e: React.KeyboardEvent) {
    if (e.key !== 'ArrowDown' && e.key !== 'ArrowUp') return
    e.preventDefault()
    const cur = selectedId ? flatIds.indexOf(selectedId) : -1
    const next = e.key === 'ArrowDown'
      ? Math.min(flatIds.length - 1, cur + 1)
      : Math.max(0, cur - 1)
    const id = flatIds[next]
    if (id && id !== selectedId) {
      selectSession(id)
      requestAnimationFrame(() => {
        const el = rowRefs.current.get(id)
        el?.scrollIntoView({ block: 'nearest' })
        el?.focus()
      })
    }
  }

  const selectedMeta = sessions.find(s => s.id === selectedId) ?? null

  // ── rename (inline, in the detail header) ──
  function startRename() {
    if (!selectedMeta) return
    setTitleDraft(selectedMeta.title)
    setEditingTitle(true)
    setTimeout(() => titleInputRef.current?.select(), 0)
  }

  function commitRename() {
    // A blur fired by an Escape dismissal must not save the draft.
    if (renameCancelled.current) {
      renameCancelled.current = false
      setEditingTitle(false)
      return
    }
    if (!selectedId) return
    const trimmed = titleDraft.trim()
    if (!trimmed || trimmed === selectedMeta?.title) {
      setEditingTitle(false)
      return
    }
    backend.renameSession(selectedId, trimmed)
      .then(() => {
        setSessions(prev => prev.map(s => s.id === selectedId ? { ...s, title: trimmed } : s))
        setSnapshot(prev => prev ? { ...prev, title: trimmed } : prev)
        setEditingTitle(false)
      })
      .catch(e => {
        console.error('rename_session failed:', e)
        onToast('Failed to rename session.')
        setEditingTitle(false)
      })
  }

  function handleRestore() {
    if (!selectedId) return
    backend.restoreSession(selectedId)
      .then(() => { onToast('Session restored.'); onRestore() })
      .catch(e => {
        console.error('restore_session failed:', e)
        onToast('Failed to restore session.')
      })
  }

  function handleExport() {
    if (!selectedId) return
    backend.exportSession(selectedId)
      .then(path => { if (path) onToast('Session exported.') })
      .catch(e => {
        console.error('export_session failed:', e)
        onToast('Failed to export session.')
      })
  }

  async function handleDelete() {
    if (!selectedId) return
    const id = selectedId
    const title = selectedMeta?.title ?? 'this session'
    const ok = await backend.confirmDestructive(
      `Delete “${title}”? This can't be undone.`,
      'Delete',
    )
    if (!ok) return
    backend.deleteSession(id)
      .then(() => {
        setSessions(prev => prev.filter(s => s.id !== id))
        setSelectedId(null)
        setSnapshot(null)
        onToast('Session deleted.')
        // The detail pane just unmounted; keep keyboard users oriented.
        requestAnimationFrame(() => searchInputRef.current?.focus())
      })
      .catch(e => {
        console.error('delete_session failed:', e)
        onToast('Failed to delete session.')
      })
  }

  // ── multi-select (bulk delete) ──
  function exitSelect() {
    setSelectMode(false)
    setChecked(new Set())
  }

  function toggleCheck(id: string) {
    setChecked(prev => {
      const next = new Set(prev)
      next.has(id) ? next.delete(id) : next.add(id)
      return next
    })
  }

  async function handleBulkDelete() {
    const ids = [...checked]
    if (ids.length === 0) return
    const noun = `${ids.length} session${ids.length === 1 ? '' : 's'}`
    const ok = await backend.confirmDestructive(
      `Delete ${noun}? This can't be undone.`,
      'Delete',
    )
    if (!ok) return
    // No bulk command exists — fan out single deletes and tolerate partials.
    const results = await Promise.allSettled(ids.map(id => backend.deleteSession(id)))
    const deleted = ids.filter((_, i) => results[i].status === 'fulfilled')
    const failed = ids.length - deleted.length
    if (deleted.length > 0) {
      const gone = new Set(deleted)
      for (const id of deleted) textCache.delete(id)
      setSessions(prev => prev.filter(s => !gone.has(s.id)))
      setIndex(prev => {
        const next = new Map(prev)
        for (const id of deleted) next.delete(id)
        return next
      })
      if (selectedId && gone.has(selectedId)) { setSelectedId(null); setSnapshot(null) }
    }
    exitSelect()
    if (failed > 0) {
      console.error('delete_session failed for', failed, 'sessions')
      onToast(`Deleted ${deleted.length}; ${failed} failed.`)
    } else {
      onToast(`Deleted ${deleted.length} session${deleted.length === 1 ? '' : 's'}.`)
    }
  }

  const duration = snapshot ? sessionDuration(snapshot) : null
  const hasSessions = sessions.length > 0
  const allChecked = flatIds.length > 0 && flatIds.every(id => checked.has(id))
  const q = query.trim().toLowerCase()
  // data-pane drives the single-pane (narrow) swap: 'detail' once a session is
  // chosen, 'index' otherwise. Above the breakpoint both panes always show.
  const pane = selectedId ? 'detail' : 'index'

  return (
    <div className="sessions-screen" data-pane={pane}>
      {/* ─── index (master) ─────────────────────────────────────────────── */}
      <div className="sessions-index">
        <div className="sessions-search">
          <Search size={14} className="sessions-search-icon" />
          <input
            ref={searchInputRef}
            className="sessions-search-input"
            type="search"
            aria-label="Search title or transcript"
            placeholder="Search title or transcript"
            value={query}
            onChange={e => setQuery(e.target.value)}
            spellCheck={false}
          />
          {hasSessions && (
            <button
              className="sessions-select-toggle"
              onClick={() => (selectMode ? exitSelect() : setSelectMode(true))}
            >
              {selectMode ? 'Cancel' : 'Select'}
            </button>
          )}
        </div>

        {selectMode && (
          <div className="sessions-bulkbar">
            <button
              className="sessions-bulk-all"
              onClick={() => setChecked(allChecked ? new Set() : new Set(flatIds))}
              disabled={flatIds.length === 0}
            >
              {allChecked ? 'Deselect all' : 'Select all'}
            </button>
            <span className="sessions-bulk-count">{checked.size} selected</span>
            <button
              className="sessions-bulk-delete"
              onClick={handleBulkDelete}
              disabled={checked.size === 0}
            >
              Delete
            </button>
          </div>
        )}

        <div className="sessions-index-scroll" onKeyDown={handleListKeyDown}>
          {!hasSessions ? (
            <div className="sessions-index-empty">
              <p className="sessions-index-empty-title">No saved sessions yet</p>
              <p className="sessions-index-empty-sub">
                Recorded conversations are saved here automatically once you finish one.
              </p>
            </div>
          ) : groups.length === 0 ? (
            <div className="sessions-index-empty">
              {indexing ? (
                <p className="sessions-index-empty-sub">
                  <span className="sessions-spinner" /> Searching transcripts…
                </p>
              ) : (
                <p className="sessions-index-empty-sub">No sessions match “{query.trim()}”.</p>
              )}
            </div>
          ) : (
            groups.map(group => (
              <div key={group.key} className="sessions-group">
                <div className="sessions-group-label">{GROUP_LABEL[group.key]}</div>
                {group.items.map(meta => {
                  // When the match is in the body (not the title), show the
                  // matching excerpt so the result reads as intentional.
                  const inTitle = q && meta.title.toLowerCase().includes(q)
                  const snip = q && !inTitle ? matchSnippet(index.get(meta.id)?.raw ?? '', q) : null
                  const isChecked = checked.has(meta.id)
                  return (
                    <button
                      key={meta.id}
                      ref={el => {
                        if (el) rowRefs.current.set(meta.id, el)
                        else rowRefs.current.delete(meta.id)
                      }}
                      className={
                        `sessions-row` +
                        (!selectMode && meta.id === selectedId ? ' sessions-row--active' : '') +
                        (selectMode ? ' sessions-row--selectable' : '') +
                        (selectMode && isChecked ? ' sessions-row--checked' : '')
                      }
                      role={selectMode ? 'checkbox' : undefined}
                      aria-checked={selectMode ? isChecked : undefined}
                      aria-current={!selectMode && meta.id === selectedId ? 'true' : undefined}
                      aria-label={selectMode ? meta.title : undefined}
                      onClick={() => (selectMode ? toggleCheck(meta.id) : selectSession(meta.id))}
                    >
                      {selectMode && (
                        <span
                          className={`sessions-check${isChecked ? ' sessions-check--on' : ''}`}
                          aria-hidden="true"
                        >
                          {isChecked && <Check size={12} strokeWidth={3} />}
                        </span>
                      )}
                      <span className="sessions-row-title">{meta.title}</span>
                      <span className="sessions-row-sub">
                        {formatDate(meta.started_at_ms)} · {formatEntries(meta.entry_count)}
                      </span>
                      {snip && (
                        <span className="sessions-row-snippet">
                          {snip.pre}
                          <mark className="sessions-row-hit">{snip.hit}</mark>
                          {snip.post}
                        </span>
                      )}
                    </button>
                  )
                })}
              </div>
            ))
          )}
        </div>
      </div>

      {/* ─── detail ─────────────────────────────────────────────────────── */}
      <div className="sessions-detail">
        {!selectedMeta || (selectMode && checked.size > 0) ? (
          <div className="sessions-detail-placeholder">
            {selectMode && checked.size > 0
              ? `${checked.size} session${checked.size === 1 ? '' : 's'} selected`
              : hasSessions ? 'Select a session to read it here.' : ''}
          </div>
        ) : (
          <>
            <div className="sessions-detail-header">
              <button
                className="sessions-back"
                onClick={() => { setSelectedId(null); setSnapshot(null) }}
                title="Back to sessions"
              >
                <ChevronLeft size={16} />
                Sessions
              </button>

              <div className="sessions-detail-heading">
                {editingTitle ? (
                  <input
                    ref={titleInputRef}
                    className="sessions-detail-title-input"
                    value={titleDraft}
                    onChange={e => setTitleDraft(e.target.value)}
                    onBlur={commitRename}
                    onKeyDown={e => {
                      // Enter/Escape blur the field; the resulting onBlur commits
                      // or (via the cancel flag) discards — never both.
                      if (e.key === 'Enter') e.currentTarget.blur()
                      if (e.key === 'Escape') {
                        renameCancelled.current = true
                        e.currentTarget.blur()
                      }
                    }}
                  />
                ) : (
                  <h1
                    className="sessions-detail-title"
                    onDoubleClick={startRename}
                    title="Double-click to rename"
                  >
                    {selectedMeta.title}
                  </h1>
                )}
                <p className="sessions-detail-meta">
                  {formatDate(selectedMeta.started_at_ms)}
                  {duration && <> · {duration}</>}
                  {' · '}{formatEntries(selectedMeta.entry_count)}
                </p>
              </div>

              <div className="sessions-detail-actions">
                <button className="sn-btn sn-btn--accent" onClick={handleRestore}>Restore</button>
                <button className="sn-btn" onClick={startRename}>Rename</button>
                <button className="sn-btn" onClick={handleExport}>Export</button>
                <button className="sn-btn sn-btn--danger" onClick={handleDelete}>Delete</button>
              </div>
            </div>

            <div className="sessions-detail-scroll">
              {loadingDetail ? (
                <div className="sessions-detail-loading">
                  <span className="sessions-spinner" />
                  Loading transcript…
                </div>
              ) : snapshot ? (
                <DetailBody snap={snapshot} />
              ) : null}
            </div>
          </>
        )}
      </div>
    </div>
  )
}
