import { describe, expect, it } from 'vitest'
import { emptySession, phaseOf, sessionReducer } from './reducer'
import type { EntryDto, NoteDto, SessionSnapshot, ThreadDto } from './types'

function entry(id: string, text: string, state: 'provisional' | 'confirmed' = 'confirmed'): EntryDto {
  return { utterance_id: id, speaker: 'You', text, state, timestamp_ms: 0 }
}

describe('sessionReducer', () => {
  it('appends a new entry then updates it in place', () => {
    let s = sessionReducer(emptySession, { kind: 'entry-upserted', entry: entry('a', 'hi', 'provisional') })
    expect(s.entries).toHaveLength(1)
    s = sessionReducer(s, { kind: 'entry-upserted', entry: entry('a', 'hi there') })
    expect(s.entries).toHaveLength(1)
    expect(s.entries[0].text).toBe('hi there')
    expect(s.entries[0].state).toBe('confirmed')
  })

  it('edits an entry by id', () => {
    let s = sessionReducer(emptySession, { kind: 'entry-upserted', entry: entry('a', 'orig') })
    s = sessionReducer(s, { kind: 'entry-edited', id: 'a', text: 'edited' })
    expect(s.entries[0].text).toBe('edited')
  })

  it('upserts and deletes notes', () => {
    const note: NoteDto = { id: 'n1', text: 'note', anchor: null }
    let s = sessionReducer(emptySession, { kind: 'note-upserted', note })
    expect(s.notes).toHaveLength(1)
    s = sessionReducer(s, { kind: 'note-upserted', note: { ...note, text: 'edited', anchor: 'a' } })
    expect(s.notes).toHaveLength(1)
    expect(s.notes[0].text).toBe('edited')
    expect(s.notes[0].anchor).toBe('a')
    s = sessionReducer(s, { kind: 'note-deleted', id: 'n1' })
    expect(s.notes).toHaveLength(0)
  })

  it('upserts threads by id', () => {
    const thread: ThreadDto = {
      id: 't1',
      plugin_id: 'summarize',
      plugin_name: 'Summarize',
      anchor: 'a',
      selection: { entry_ids: ['a'], text: 'x' },
      turns: [{ role: 'user', text: 'p', ts_ms: 0 }, { role: 'assistant', text: 'r', ts_ms: 0 }],
      provider: 'anthropic',
      model: 'claude',
    }
    let s = sessionReducer(emptySession, { kind: 'thread-upserted', thread })
    expect(s.threads).toHaveLength(1)
    const grown = { ...thread, turns: [...thread.turns, { role: 'assistant' as const, text: 'r2', ts_ms: 0 }] }
    s = sessionReducer(s, { kind: 'thread-upserted', thread: grown })
    expect(s.threads).toHaveLength(1)
    expect(s.threads[0].turns).toHaveLength(3)
  })

  it('tracks status and audio status separately', () => {
    let s = sessionReducer(emptySession, { kind: 'status-changed', status: 'recording' })
    expect(s.status).toBe('recording')
    s = sessionReducer(s, { kind: 'audio-status', status: 'running' })
    expect(s.audioStatus).toBe('running')
    expect(s.status).toBe('recording')
  })

  it('replaces the whole session but preserves audio status', () => {
    let s = sessionReducer(emptySession, { kind: 'audio-status', status: 'running' })
    const snap: SessionSnapshot = {
      id: 's1',
      title: 'T',
      status: 'idle',
      entries: [entry('x', 'loaded')],
      notes: [],
      threads: [],
    }
    s = sessionReducer(s, { kind: 'session-replaced', session: snap })
    expect(s.id).toBe('s1')
    expect(s.entries).toHaveLength(1)
    expect(s.audioStatus).toBe('running')
  })
})

describe('phaseOf', () => {
  it('maps status to phase', () => {
    expect(phaseOf('recording')).toBe('recording')
    expect(phaseOf('paused')).toBe('paused')
    expect(phaseOf('idle')).toBe('idle')
    expect(phaseOf('ended')).toBe('idle')
  })
})
