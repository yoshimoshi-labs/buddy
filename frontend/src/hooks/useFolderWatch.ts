import { useCallback, useEffect, useState } from 'react'
import * as backend from '../lib/backend'
import type { WatchEntryDto } from '../session/types'

export interface FolderWatch {
  /** Whether the watcher is currently active. */
  enabled: boolean
  /** The configured input/output folders (null until first configured). */
  input: string | null
  output: string | null
  format: 'txt' | 'md'
  /** Most-recent-first activity log. */
  entries: WatchEntryDto[]
  /** Persist config and enable/disable the watcher. Rejects on invalid folders. */
  setConfig: (
    input: string,
    output: string,
    format: 'txt' | 'md',
    enabled: boolean,
  ) => Promise<void>
}

/**
 * Owns the watched-folder state. Hydrates from `get_folder_watch` on mount and
 * stays live off the shared `session-event` stream (`watch-entry-update`) — the
 * frontend never polls.
 *
 * Instantiated once at the app root so both the Files screen (config + log) and
 * anything that needs the enabled flag see the same source of truth.
 */
export function useFolderWatch(): FolderWatch {
  const [enabled, setEnabled] = useState(false)
  const [input, setInput] = useState<string | null>(null)
  const [output, setOutput] = useState<string | null>(null)
  const [format, setFormat] = useState<'txt' | 'md'>('txt')
  const [entries, setEntries] = useState<WatchEntryDto[]>([])

  useEffect(() => {
    backend.getFolderWatch()
      .then(w => {
        setEnabled(w.enabled)
        setInput(w.input ?? null)
        setOutput(w.output ?? null)
        setFormat(w.format)
        setEntries(w.entries)
      })
      .catch(e => console.error('get_folder_watch failed:', e))

    const unlisten = backend.onSessionEvent(ev => {
      if (ev.kind === 'watch-entry-update') {
        setEntries(prev => {
          const rest = prev.filter(e => e.path !== ev.entry.path)
          return [ev.entry, ...rest]
        })
      }
    })

    return () => {
      unlisten.then(u => u())
    }
  }, [])

  const setConfig = useCallback(
    async (
      nextInput: string,
      nextOutput: string,
      nextFormat: 'txt' | 'md',
      nextEnabled: boolean,
    ) => {
      await backend.setFolderWatch(nextInput, nextOutput, nextFormat, nextEnabled)
      setInput(nextInput || null)
      setOutput(nextOutput || null)
      setFormat(nextFormat)
      setEnabled(nextEnabled)
    },
    [],
  )

  return { enabled, input, output, format, entries, setConfig }
}
