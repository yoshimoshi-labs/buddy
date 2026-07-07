import type { EntryDto, NoteDto, SessionEvent, ThreadDto } from './types'

export interface SessionState {
  id: string
  title: string
  status: string
  entries: EntryDto[]
  notes: NoteDto[]
  threads: ThreadDto[]
  audioStatus: string
}

export const emptySession: SessionState = {
  id: '',
  title: '',
  status: 'idle',
  entries: [],
  notes: [],
  threads: [],
  audioStatus: 'disabled',
}

function upsertById<T extends { id: string }>(list: T[], item: T): T[] {
  const idx = list.findIndex(x => x.id === item.id)
  if (idx < 0) return [...list, item]
  const next = list.slice()
  next[idx] = item
  return next
}

/** Pure reducer: folds one `session-event` into the projected session state. */
export function sessionReducer(state: SessionState, event: SessionEvent): SessionState {
  switch (event.kind) {
    case 'entry-upserted': {
      const idx = state.entries.findIndex(e => e.utterance_id === event.entry.utterance_id)
      if (idx < 0) return { ...state, entries: [...state.entries, event.entry] }
      const entries = state.entries.slice()
      entries[idx] = event.entry
      return { ...state, entries }
    }
    case 'entry-edited':
      return {
        ...state,
        entries: state.entries.map(e =>
          e.utterance_id === event.id ? { ...e, text: event.text } : e,
        ),
      }
    case 'note-upserted':
      return { ...state, notes: upsertById(state.notes, event.note) }
    case 'note-deleted':
      return { ...state, notes: state.notes.filter(n => n.id !== event.id) }
    case 'thread-started':
      return { ...state, threads: upsertById(state.threads, event.thread) }
    case 'thread-delta':
    case 'thread-error':
      // View-only: handled in useSession's threadViews state.
      return state
    case 'thread-upserted':
      return { ...state, threads: upsertById(state.threads, event.thread) }
    case 'status-changed':
      return { ...state, status: event.status }
    case 'audio-status':
      return { ...state, audioStatus: event.status }
    case 'session-replaced':
      return { ...event.session, audioStatus: state.audioStatus }
    default:
      return state
  }
}

/** Map the backend session status onto the three UI recording phases. */
export function phaseOf(status: string): 'idle' | 'recording' | 'paused' {
  if (status === 'recording') return 'recording'
  if (status === 'paused') return 'paused'
  return 'idle'
}
