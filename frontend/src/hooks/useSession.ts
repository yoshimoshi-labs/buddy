import { useCallback, useEffect, useMemo, useReducer, useState } from 'react'
import * as backend from '../lib/backend'
import { emptySession, phaseOf, sessionReducer } from '../session/reducer'
import {
  lastAssistantText,
  promptText,
  type ActiveThread,
  type RecordingPhase,
  type ThreadDto,
  type TranscriptItem,
} from '../session/types'

/** View-only overlay for a thread: real streaming state + dismissal. */
interface ThreadView {
  response: string
  streaming: boolean
  visible: boolean
  error: boolean
}

export interface InvokeArgs {
  item_ids: string[]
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
    backend.getSession()
      .then(result => {
        dispatch({ kind: 'session-replaced', session: result.session })
        setRecoveredCount(result.recovered_count)
      })
      .catch(e => console.error('get_session failed:', e))

    const unlisten = backend.onSessionEvent(ev => {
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
      } else if (ev.kind === 'thread-deleted') {
        setThreadViews(v => {
          const next = { ...v }
          delete next[ev.id]
          return next
        })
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

  // Transcript items only — for word count / provisional checks.
  const entries = useMemo<TranscriptItem[]>(
    () => session.items.filter((i): i is TranscriptItem => i.kind === 'transcript'),
    [session.items],
  )

  // ─── command wrappers ────────────────────────────────────────────────────

  const startRecording = useCallback(async () => {
    setAutoscroll(true)
    await backend.startRecording()
  }, [])

  const stopRecording = useCallback(
    () => backend.stopRecording(),
    [],
  )

  const togglePause = useCallback(() => {
    const fn = phase === 'recording' ? backend.pauseRecording : backend.resumeRecording
    fn().catch(e => console.error('togglePause failed:', e))
  }, [phase])

  const resetTranscript = useCallback(async () => {
    setAutoscroll(true)
    await backend.resetTranscript()
  }, [])

  const exportTranscript = useCallback(
    () => backend.exportTranscript(),
    [],
  )

  const addNote = useCallback(
    (after: string | null): Promise<string> => backend.addNoteItem(after),
    [],
  )

  const updateItem = useCallback((id: string, text: string) => {
    backend.updateItem(id, text).catch(e => console.error('update_item failed:', e))
  }, [])

  const deleteItem = useCallback((id: string) => {
    backend.deleteItem(id).catch(e => console.error('delete_item failed:', e))
  }, [])

  const moveItem = useCallback((id: string, after: string | null) => {
    backend.moveItem(id, after).catch(e => console.error('move_item failed:', e))
  }, [])

  const invokePlugin = useCallback(
    async (
      pluginId: string,
      selection: InvokeArgs,
      customPrompt?: string,
      onError?: (msg: string) => void,
    ) => {
      try {
        await backend.invokePlugin({
          pluginId,
          selection: { item_ids: selection.item_ids, text: selection.text },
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
      await backend.rerunPlugin(threadId)
    } catch (e) {
      console.error('rerun_plugin failed:', e)
      onError?.(String(e))
    }
  }, [])

  const dismissThread = useCallback((threadId: string) => {
    backend.deleteThread(threadId).catch(e => console.error('delete_thread failed:', e))
    setThreadViews(v => {
      const prev = v[threadId]
      if (!prev) return v
      return { ...v, [threadId]: { ...prev, visible: false } }
    })
  }, [])

  return {
    session,
    items: session.items,
    entries,
    threads,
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
    addNote,
    updateItem,
    deleteItem,
    moveItem,
    invokePlugin,
    rerunThread,
    dismissThread,
  }
}
