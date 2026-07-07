import { describe, expect, it } from 'vitest'
import { emptySession, phaseOf, sessionReducer } from './reducer'
import type { ItemDto, SessionSnapshot, ThreadDto } from './types'

function transcript(id: string, text: string, state: 'provisional' | 'confirmed' = 'confirmed'): ItemDto {
  return { kind: 'transcript', id, speaker: 'You', text, state, timestamp_ms: 0 }
}

function note(id: string, text: string): ItemDto {
  return { kind: 'note', id, text }
}

function ids(s: { items: ItemDto[] }): string[] {
  return s.items.map(i => i.id)
}

describe('sessionReducer', () => {
  it('appends a new item on upsert then updates it in place', () => {
    let s = sessionReducer(emptySession, { kind: 'item-upserted', item: transcript('a', 'hi', 'provisional') })
    expect(s.items).toHaveLength(1)
    s = sessionReducer(s, { kind: 'item-upserted', item: transcript('a', 'hi there') })
    expect(s.items).toHaveLength(1)
    expect(s.items[0].text).toBe('hi there')
    expect(s.items[0]).toMatchObject({ kind: 'transcript', state: 'confirmed' })
  })

  it('upserts note text by id', () => {
    let s = sessionReducer(emptySession, { kind: 'item-inserted', item: note('n1', 'orig'), after: null })
    s = sessionReducer(s, { kind: 'item-upserted', item: note('n1', 'edited') })
    expect(s.items).toHaveLength(1)
    expect(s.items[0].text).toBe('edited')
  })

  it('inserts at top when after is null', () => {
    let s = sessionReducer(emptySession, { kind: 'item-upserted', item: transcript('a', 'one') })
    s = sessionReducer(s, { kind: 'item-inserted', item: note('n1', 'top'), after: null })
    expect(ids(s)).toEqual(['n1', 'a'])
  })

  it('inserts after the given item id', () => {
    let s = sessionReducer(emptySession, { kind: 'item-upserted', item: transcript('a', 'one') })
    s = sessionReducer(s, { kind: 'item-upserted', item: transcript('b', 'two') })
    s = sessionReducer(s, { kind: 'item-inserted', item: note('n1', 'mid'), after: 'a' })
    expect(ids(s)).toEqual(['a', 'n1', 'b'])
  })

  it('falls back to appending when the after id is missing', () => {
    let s = sessionReducer(emptySession, { kind: 'item-upserted', item: transcript('a', 'one') })
    s = sessionReducer(s, { kind: 'item-inserted', item: note('n1', 'lost'), after: 'ghost' })
    expect(ids(s)).toEqual(['a', 'n1'])
  })

  it('moves an item to the top and back mid-list', () => {
    let s = sessionReducer(emptySession, { kind: 'item-upserted', item: transcript('a', 'one') })
    s = sessionReducer(s, { kind: 'item-upserted', item: transcript('b', 'two') })
    s = sessionReducer(s, { kind: 'item-inserted', item: note('n1', 'note'), after: 'b' })
    s = sessionReducer(s, { kind: 'item-moved', id: 'n1', after: null })
    expect(ids(s)).toEqual(['n1', 'a', 'b'])
    s = sessionReducer(s, { kind: 'item-moved', id: 'n1', after: 'a' })
    expect(ids(s)).toEqual(['a', 'n1', 'b'])
  })

  it('moves to the end when the after id is missing', () => {
    let s = sessionReducer(emptySession, { kind: 'item-upserted', item: transcript('a', 'one') })
    s = sessionReducer(s, { kind: 'item-inserted', item: note('n1', 'note'), after: null })
    s = sessionReducer(s, { kind: 'item-moved', id: 'n1', after: 'ghost' })
    expect(ids(s)).toEqual(['a', 'n1'])
  })

  it('ignores a move for an unknown id', () => {
    const s = sessionReducer(emptySession, { kind: 'item-upserted', item: transcript('a', 'one') })
    const next = sessionReducer(s, { kind: 'item-moved', id: 'ghost', after: null })
    expect(next).toBe(s)
  })

  it('deletes items of any kind by id', () => {
    let s = sessionReducer(emptySession, { kind: 'item-upserted', item: transcript('a', 'one') })
    s = sessionReducer(s, { kind: 'item-inserted', item: note('n1', 'note'), after: 'a' })
    s = sessionReducer(s, { kind: 'item-deleted', id: 'n1' })
    expect(ids(s)).toEqual(['a'])
    s = sessionReducer(s, { kind: 'item-deleted', id: 'a' })
    expect(s.items).toHaveLength(0)
  })

  it('upserts threads by id', () => {
    const thread: ThreadDto = {
      id: 't1',
      plugin_id: 'summarize',
      plugin_name: 'Summarize',
      anchor: 'a',
      selection: { item_ids: ['a'], text: 'x' },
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
      items: [transcript('x', 'loaded'), note('n1', 'note')],
      threads: [],
    }
    s = sessionReducer(s, { kind: 'session-replaced', session: snap })
    expect(s.id).toBe('s1')
    expect(ids(s)).toEqual(['x', 'n1'])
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
