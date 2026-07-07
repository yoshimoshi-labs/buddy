// Mirror of the backend `buddy::session` wire types (src/session.rs).

export interface EntryDto {
  utterance_id: string
  speaker: string
  text: string
  state: 'provisional' | 'confirmed'
  timestamp_ms: number
}

/** `anchor === null` means "before all entries"; otherwise the entry id it follows. */
export interface NoteDto {
  id: string
  text: string
  anchor: string | null
}

export interface SelectionDto {
  entry_ids: string[]
  text: string
}

export interface TurnDto {
  role: 'user' | 'assistant'
  text: string
  ts_ms: number
}

export interface ThreadDto {
  id: string
  plugin_id: string
  plugin_name: string
  anchor: string | null
  selection: SelectionDto
  turns: TurnDto[]
  provider: string
  model: string
}

export interface SessionSnapshot {
  id: string
  title: string
  status: string
  entries: EntryDto[]
  notes: NoteDto[]
  threads: ThreadDto[]
}

export type SessionEvent =
  | { kind: 'entry-upserted'; entry: EntryDto }
  | { kind: 'entry-edited'; id: string; text: string }
  | { kind: 'note-upserted'; note: NoteDto }
  | { kind: 'note-deleted'; id: string }
  | { kind: 'thread-upserted'; thread: ThreadDto }
  | { kind: 'status-changed'; status: string }
  | { kind: 'audio-status'; status: string }
  | { kind: 'session-replaced'; session: SessionSnapshot }

export interface SessionMeta {
  id: string
  title: string
  status: string
  started_at_ms: number
  entry_count: number
}

export type RecordingPhase = 'idle' | 'recording' | 'paused'

/** A thread plus the view-only state (fake streaming reveal / dismissal). */
export interface ActiveThread extends ThreadDto {
  /** The revealed portion of the latest assistant turn. */
  response: string
  /** The originating user prompt (first user turn). */
  prompt: string
  streaming: boolean
  visible: boolean
}

/** Last assistant turn's text, or empty string. */
export function lastAssistantText(thread: ThreadDto): string {
  for (let i = thread.turns.length - 1; i >= 0; i--) {
    if (thread.turns[i].role === 'assistant') return thread.turns[i].text
  }
  return ''
}

/** First user turn's text (the prompt), or empty string. */
export function promptText(thread: ThreadDto): string {
  const turn = thread.turns.find(t => t.role === 'user')
  return turn ? turn.text : ''
}
