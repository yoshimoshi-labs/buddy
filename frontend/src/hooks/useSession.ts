import { useCallback, useEffect, useMemo, useReducer, useState } from 'react'
import { invoke } from '@tauri-apps/api/core'
import { listen } from '@tauri-apps/api/event'
import { emptySession, phaseOf, sessionReducer } from '../session/reducer'
import {
  lastAssistantText,
  promptText,
  type ActiveThread,
  type EntryDto,
  type NoteDto,
  type RecordingPhase,
  type SelectionDto,
  type SessionEvent,
  type SessionSnapshot,
  type ThreadDto,
} from '../session/types'

export type Line =
  | { kind: 'transcript'; id: string; entry: EntryDto; entryIndex: number; entryId: string }
  | { kind: 'note'; id: string; note: NoteDto }

/** View-only overlay for a thread: real streaming state + dismissal. */
interface ThreadView {
  response: string
  streaming: boolean
  visible: boolean
  error: boolean
}

export interface InvokeArgs {
  entry_ids: string[]
  text: string
  anchor: string | null
}

export function useSession(onPhaseChange?: (p: RecordingPhase) => void) {
  const [session, dispatch] = useReducer(sessionReducer, emptySession)
  const [threadViews, setThreadViews] = useState<Record<string, ThreadView>>({})
  const [autoscroll, setAutoscroll] = useState(true)
  const [recoveredCount, setRecoveredCount] = useState(0)

  const startStreaming = useCallback((threadId: string) => {
    setThreadViews(v => ({
      ...v,
      [threadId]: { response: '', streaming: true, visible: true, error: false },
    }))
  }, [])

  const appendDelta = useCallback((threadId: string, delta: string) => {
    setThreadViews(v => {
      const prev = v[threadId]
      if (!prev) return v
      return {
        ...v,
        [threadId]: { ...prev, response: prev.response + delta },
      }
    })
  }, [])

  const stopStreaming = useCallback((threadId: string, error = false) => {
    setThreadViews(v => {
      const prev = v[threadId]
      if (!prev) return v
      return { ...v, [threadId]: { ...prev, streaming: false, error } }
    })
  }, [])

  useEffect(() => {
    invoke<{ session: SessionSnapshot; recovered_count: number }>('get_session')
      .then(result => {
        dispatch({ kind: 'session-replaced', session: result.session })
        setRecoveredCount(result.recovered_count)
      })
      .catch(e => console.error('get_session failed:', e))

    const unlisten = listen<SessionEvent>('session-event', e => {
      const ev = e.payload
      dispatch(ev)
      if (ev.kind === 'thread-started') {
        startStreaming(ev.thread.id)
      } else if (ev.kind === 'thread-delta') {
        appendDelta(ev.thread_id, ev.delta)
      } else if (ev.kind === 'thread-error') {
        stopStreaming(ev.thread_id, true)
      } else if (ev.kind === 'thread-upserted') {
        // Streaming complete — finalize the view state.
        stopStreaming(ev.thread.id)
      }
    })

    return () => {
      unlisten.then(u => u())
    }
  }, [startStreaming, appendDelta, stopStreaming])

  const phase = phaseOf(session.status)
  useEffect(() => {
    onPhaseChange?.(phase)
  }, [phase, onPhaseChange])

  const threads = useMemo<ActiveThread[]>(
    () =>
      session.threads.map((t: ThreadDto) => {
        const view = threadViews[t.id]
        return {
          ...t,
          response: view?.streaming ? view.response : lastAssistantText(t),
          prompt: promptText(t),
          streaming: view?.streaming ?? false,
          visible: view?.visible ?? true,
          error: view?.error ?? false,
        }
      }),
    [session.threads, threadViews],
  )

  const lines = useMemo<Line[]>(() => {
    const result: Line[] = []
    for (const note of session.notes.filter((n: NoteDto) => n.anchor === null)) {
      result.push({ kind: 'note', id: note.id, note })
    }
    session.entries.forEach((entry: EntryDto, i: number) => {
      result.push({
        kind: 'transcript',
        id: entry.utterance_id,
        entry,
        entryIndex: i,
        entryId: entry.utterance_id,
      })
      for (const note of session.notes.filter((n: NoteDto) => n.anchor === entry.utterance_id)) {
        result.push({ kind: 'note', id: note.id, note })
      }
    })
    return result
  }, [session.entries, session.notes])

  // ─── command wrappers ────────────────────────────────────────────────────

  const startRecording = useCallback(async () => {
    setAutoscroll(true)
    await invoke('start_recording')
  }, [])

  const stopRecording = useCallback(
    () => invoke<string | null>('stop_recording'),
    [],
  )

  const togglePause = useCallback(() => {
    const cmd = phase === 'recording' ? 'pause_recording' : 'resume_recording'
    invoke(cmd).catch(e => console.error(`${cmd} failed:`, e))
  }, [phase])

  const resetTranscript = useCallback(async () => {
    setAutoscroll(true)
    await invoke('reset_transcript')
  }, [])

  const exportTranscript = useCallback(
    () => invoke<string | null>('export_transcript'),
    [],
  )

  const editEntry = useCallback((id: string, text: string) => {
    invoke('edit_entry', { utteranceId: id, text }).catch(e => console.error('edit_entry failed:', e))
  }, [])

  const addNote = useCallback(
    (anchor: string | null): Promise<string> => invoke<string>('add_note', { anchor, text: '' }),
    [],
  )

  const updateNote = useCallback((id: string, text: string) => {
    invoke('update_note', { id, text }).catch(e => console.error('update_note failed:', e))
  }, [])

  const deleteNote = useCallback((id: string) => {
    invoke('delete_note', { id }).catch(e => console.error('delete_note failed:', e))
  }, [])

  const moveNote = useCallback((id: string, anchor: string | null) => {
    invoke('move_note', { id, anchor }).catch(e => console.error('move_note failed:', e))
  }, [])

  const invokePlugin = useCallback(
    async (
      pluginId: string,
      selection: InvokeArgs,
      customPrompt?: string,
      onError?: (msg: string) => void,
    ) => {
      const sel: SelectionDto = { entry_ids: selection.entry_ids, text: selection.text }
      try {
        await invoke('invoke_plugin', {
          pluginId,
          selection: sel,
          anchor: selection.anchor,
          customPrompt: customPrompt ?? null,
        })
      } catch (e) {
        console.error('invoke_plugin failed:', e)
        onError?.(String(e))
      }
    },
    [],
  )

  const rerunThread = useCallback(async (threadId: string, onError?: (msg: string) => void) => {
    try {
      await invoke('rerun_plugin', { threadId })
    } catch (e) {
      console.error('rerun_plugin failed:', e)
      onError?.(String(e))
    }
  }, [])

  const dismissThread = useCallback((threadId: string) => {
    setThreadViews(v => {
      const prev = v[threadId]
      if (!prev) return { ...v, [threadId]: { response: '', streaming: false, visible: false, error: false } }
      return { ...v, [threadId]: { ...prev, visible: false } }
    })
  }, [])

  return {
    session,
    entries: session.entries,
    notes: session.notes,
    threads,
    lines,
    phase,
    audioStatus: session.audioStatus,
    autoscroll,
    setAutoscroll,
    recoveredCount,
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
    invokePlugin,
    rerunThread,
    dismissThread,
  }
}
