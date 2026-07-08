import type { ItemDto, SessionEvent, ThreadDto } from './types'

export interface SessionState {
  id: string
  title: string
  status: string
  items: ItemDto[]
  threads: ThreadDto[]
  audioStatus: string
}

export const emptySession: SessionState = {
  id: '',
  title: '',
  status: 'idle',
  items: [],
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

/** Splice `item` after the item with id `after` (null → index 0; missing id → end). */
function insertAfter(items: ItemDto[], item: ItemDto, after: string | null): ItemDto[] {
  const next = items.slice()
  if (after === null) {
    next.unshift(item)
    return next
  }
  const idx = next.findIndex(x => x.id === after)
  if (idx < 0) next.push(item)
  else next.splice(idx + 1, 0, item)
  return next
}

/** Pure reducer: folds one `session-event` into the projected session state. */
export function sessionReducer(state: SessionState, event: SessionEvent): SessionState {
  switch (event.kind) {
    case 'item-upserted':
      return { ...state, items: upsertById(state.items, event.item) }
    case 'item-inserted':
      return { ...state, items: insertAfter(state.items, event.item, event.after) }
    case 'item-moved': {
      const item = state.items.find(x => x.id === event.id)
      if (!item) return state
      const without = state.items.filter(x => x.id !== event.id)
      return { ...state, items: insertAfter(without, item, event.after) }
    }
    case 'item-deleted':
      return { ...state, items: state.items.filter(x => x.id !== event.id) }
    case 'thread-started':
      return { ...state, threads: upsertById(state.threads, event.thread) }
    case 'thread-delta':
    case 'thread-error':
      // View-only: handled in useSession's threadViews state.
      return state
    case 'thread-upserted':
      return { ...state, threads: upsertById(state.threads, event.thread) }
    case 'thread-deleted':
      return { ...state, threads: state.threads.filter(t => t.id !== event.id) }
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
