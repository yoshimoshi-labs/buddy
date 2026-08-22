// Mirror of the backend `buddy::session` wire types (src/session.rs).

export type ItemDto =
  | {
      kind: 'transcript'
      id: string
      text: string
      speaker: string
      state: 'provisional' | 'confirmed'
      timestamp_ms: number
    }
  | { kind: 'note'; id: string; text: string }

export type TranscriptItem = Extract<ItemDto, { kind: 'transcript' }>
export type NoteItem = Extract<ItemDto, { kind: 'note' }>

export interface SelectionDto {
  item_ids: string[]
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
  items: ItemDto[]
  threads: ThreadDto[]
}

export type FileJobStatus = 'queued' | 'running' | 'done' | 'failed' | 'cancelled'

/** Which pass a running file is in — `loading` the engine, `segmenting` (VAD),
 * or `transcribing`. Lets the UI label progress instead of a bare "running". */
export type FileStage = 'loading' | 'segmenting' | 'transcribing'

/** One file-transcription queue row (mirror of the backend `FileJobDto`). The
 * optional fields carry the payload for whichever status is active: `stage` +
 * `progress` (0–1) while running, `output` path when done, `error` when failed. */
export interface FileJobDto {
  index: number
  path: string
  name: string
  status: FileJobStatus
  stage?: FileStage
  progress?: number
  output?: string
  error?: string
}

export type WatchEntryStatus = 'queued' | 'running' | 'done' | 'failed'

/** One watched-folder activity-log entry (mirror of the backend
 * `WatchEntryDto`). Tagged with `rule_id` (the owning rule) and keyed by source
 * `path`; optional fields carry the payload for the active status (`progress`
 * running, `output` done, `error` failed). */
export interface WatchEntryDto {
  rule_id: string
  path: string
  name: string
  status: WatchEntryStatus
  progress?: number
  output?: string
  error?: string
}

/** One watch rule and its activity log (mirror of the backend `WatchRuleDto`). */
export interface WatchRuleDto {
  id: string
  name: string
  input: string
  output: string
  format: 'txt' | 'md'
  enabled: boolean
  entries: WatchEntryDto[]
}

/** The watched-folder state (mirror of the backend `FolderWatchDto`). */
export interface FolderWatchDto {
  rules: WatchRuleDto[]
}

export type SessionEvent =
  /** In-place update, or append-at-end when the id is new (transcript upserts). */
  | { kind: 'item-upserted'; item: ItemDto }
  /** New item at an explicit position. `after`: `null` = top, otherwise the item id it follows. */
  | { kind: 'item-inserted'; item: ItemDto; after: string | null }
  | { kind: 'item-moved'; id: string; after: string | null }
  | { kind: 'item-deleted'; id: string }
  /** Emitted when streaming begins; the thread has only a user turn. */
  | { kind: 'thread-started'; thread: ThreadDto }
  /** Incremental text chunk from an in-flight LLM call. */
  | { kind: 'thread-delta'; thread_id: string; delta: string }
  /** The LLM call failed; streaming stops. */
  | { kind: 'thread-error'; thread_id: string; error: string }
  /** Final, complete thread after streaming finishes. */
  | { kind: 'thread-upserted'; thread: ThreadDto }
  | { kind: 'thread-deleted'; id: string }
  | { kind: 'status-changed'; status: string }
  | { kind: 'audio-status'; status: string }
  | { kind: 'session-replaced'; session: SessionSnapshot }
  /** A file-transcription queue row changed; replace the row at `job.index`. */
  | { kind: 'file-job-update'; job: FileJobDto }
  /** Every file in the batch reached a terminal status; the queue is idle. */
  | { kind: 'file-batch-done' }
  /** A watched-folder activity-log entry changed; upsert it by `entry.path`. */
  | { kind: 'watch-entry-update'; entry: WatchEntryDto }

export interface SessionMeta {
  id: string
  title: string
  status: string
  started_at_ms: number
  entry_count: number
}

export type RecordingPhase = 'idle' | 'recording' | 'paused'

/** A thread plus the view-only state (real streaming / dismissal). */
export interface ActiveThread extends ThreadDto {
  /** The accumulated streaming text, or the last assistant turn when done. */
  response: string
  /** The originating user prompt (first user turn). */
  prompt: string
  streaming: boolean
  visible: boolean
  /** Set when the LLM call failed mid-stream. */
  error: boolean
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
