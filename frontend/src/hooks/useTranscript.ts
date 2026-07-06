import { useState, useEffect, useCallback, useMemo } from 'react'
import { invoke } from '@tauri-apps/api/core'
import { listen } from '@tauri-apps/api/event'

export interface TranscriptEntry {
  utterance_id: string
  speaker: string
  text: string
  state: 'provisional' | 'confirmed'
  timestamp_ms: number
}

export interface NoteEntry {
  id: string
  text: string
  insertAfterIndex: number  // -1 = before all entries
}

export type Line =
  | { kind: 'transcript'; id: string; entry: TranscriptEntry; entryIndex: number }
  | { kind: 'note'; id: string; note: NoteEntry }

export type RecordingPhase = 'idle' | 'recording' | 'paused'

export interface UseTranscriptReturn {
  entries: TranscriptEntry[]
  notes: NoteEntry[]
  lines: Line[]
  phase: RecordingPhase
  audioStatus: string
  autoscroll: boolean
  setAutoscroll: (v: boolean) => void
  startRecording: () => Promise<void>
  stopRecording: () => Promise<string | null>
  togglePause: () => Promise<void>
  resetTranscript: () => Promise<void>
  exportTranscript: () => Promise<string | null>
  editEntry: (id: string, text: string) => void
  addNote: (insertAfterIndex: number) => string
  updateNote: (id: string, text: string) => void
  deleteNote: (id: string) => void
  moveNote: (id: string, newInsertAfterIndex: number) => void
}

export function useTranscript(onPhaseChange?: (p: RecordingPhase) => void): UseTranscriptReturn {
  const [entries, setEntries] = useState<TranscriptEntry[]>([])
  const [notes, setNotes] = useState<NoteEntry[]>([])
  const [phase, setPhase] = useState<RecordingPhase>('idle')
  const [audioStatus, setAudioStatus] = useState('disabled')
  const [autoscroll, setAutoscroll] = useState(true)

  const updatePhase = useCallback((p: RecordingPhase) => {
    setPhase(p)
    onPhaseChange?.(p)
  }, [onPhaseChange])

  useEffect(() => {
    const unlistenEntry = listen<TranscriptEntry>('transcript-entry', (event) => {
      setEntries(prev => {
        const idx = prev.findIndex(e => e.utterance_id === event.payload.utterance_id)
        if (idx >= 0) {
          const next = [...prev]
          next[idx] = event.payload
          return next
        }
        return [...prev, event.payload]
      })
    })

    const unlistenStatus = listen<string>('system-audio-status', (event) => {
      setAudioStatus(event.payload)
    })

    return () => {
      unlistenEntry.then(u => u())
      unlistenStatus.then(u => u())
    }
  }, [])

  const startRecording = useCallback(async () => {
    await invoke('start_recording')
    updatePhase('recording')
    setAutoscroll(true)
  }, [updatePhase])

  const stopRecording = useCallback(async (): Promise<string | null> => {
    const exportedPath = await invoke<string | null>('stop_recording')
    updatePhase('idle')
    return exportedPath
  }, [updatePhase])

  const togglePause = useCallback(async () => {
    setPhase(p => {
      const next = p === 'recording' ? 'paused' : 'recording'
      onPhaseChange?.(next)
      if (next === 'paused') {
        invoke('pause_recording').catch(e => console.error('pause_recording failed:', e))
      } else {
        invoke('resume_recording').catch(e => console.error('resume_recording failed:', e))
      }
      return next
    })
  }, [onPhaseChange])

  const resetTranscript = useCallback(async () => {
    await invoke('reset_transcript')
    setEntries([])
    setNotes([])
    setAutoscroll(true)
    updatePhase('idle')
  }, [updatePhase])

  const exportTranscript = useCallback(async () => {
    return await invoke<string | null>('export_transcript_with_notes', {
      notes: notes.map(n => ({ insertAfterIndex: n.insertAfterIndex, text: n.text })),
    })
  }, [notes])

  const addNote = useCallback((insertAfterIndex: number): string => {
    const id = crypto.randomUUID()
    setNotes(prev => [...prev, { id, text: '', insertAfterIndex }])
    return id
  }, [])

  const updateNote = useCallback((id: string, text: string) => {
    setNotes(prev => prev.map(n => n.id === id ? { ...n, text } : n))
  }, [])

  const deleteNote = useCallback((id: string) => {
    setNotes(prev => prev.filter(n => n.id !== id))
  }, [])

  const moveNote = useCallback((id: string, newInsertAfterIndex: number) => {
    setNotes(prev => prev.map(n => n.id === id ? { ...n, insertAfterIndex: newInsertAfterIndex } : n))
  }, [])

  const lines = useMemo<Line[]>(() => {
    const result: Line[] = []
    for (const note of notes.filter(n => n.insertAfterIndex < 0)) {
      result.push({ kind: 'note', id: note.id, note })
    }
    for (let i = 0; i < entries.length; i++) {
      result.push({ kind: 'transcript', id: entries[i].utterance_id, entry: entries[i], entryIndex: i })
      for (const note of notes.filter(n => n.insertAfterIndex === i)) {
        result.push({ kind: 'note', id: note.id, note })
      }
    }
    return result
  }, [entries, notes])

  const editEntry = useCallback((id: string, text: string) => {
    setEntries(prev => prev.map(e => e.utterance_id === id ? { ...e, text } : e))
    invoke('edit_entry', { utteranceId: id, text }).catch(e => console.error('edit_entry failed:', e))
  }, [])

  return {
    entries,
    notes,
    lines,
    phase,
    audioStatus,
    autoscroll,
    setAutoscroll,
    startRecording,
    stopRecording,
    togglePause,
    resetTranscript,
    exportTranscript,
    editEntry,
    addNote,
    updateNote,
    deleteNote,
    moveNote,
  }
}
