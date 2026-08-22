import { useCallback, useEffect, useState } from 'react'
import * as backend from '../lib/backend'
import type { FileJobDto } from '../session/types'

export interface FileTranscription {
  /** The batch queue, one row per file, indexed by `job.index`. */
  jobs: FileJobDto[]
  /** Whether a batch is currently in flight (used for mutual exclusion with
   * live recording). Derived from the queue: true while any row is queued or
   * running. */
  active: boolean
  startBatch: (
    files: string[],
    folders: string[],
    outputDir: string,
    format: 'txt' | 'md',
    extensions: string[],
  ) => Promise<void>
  cancelJob: (index: number) => void
  cancelBatch: () => void
  /** Dismiss the (terminal) queue. Adhoc runs don't persist — the real output
   * lives in the chosen folder — so this drops the rows locally and in the
   * backend queue (a no-op there while anything is still in flight). */
  clear: () => void
}

/**
 * Owns the file-transcription queue. Hydrates from `file_batch_status` on mount
 * and stays live off the shared `session-event` stream (`file-job-update` /
 * `file-batch-done`) — the frontend never polls.
 *
 * Instantiated once at the app root so both the File Transcribe screen and the
 * record screen can see `active` for the mutual-exclusion guard.
 */
export function useFileTranscription(): FileTranscription {
  const [jobs, setJobs] = useState<FileJobDto[]>([])

  useEffect(() => {
    backend.fileBatchStatus()
      .then(setJobs)
      .catch(e => console.error('file_batch_status failed:', e))

    const unlisten = backend.onSessionEvent(ev => {
      if (ev.kind === 'file-job-update') {
        setJobs(prev => {
          const next = prev.slice()
          const i = ev.job.index
          // Grow the array if an update arrives before hydration filled it in.
          while (next.length <= i) {
            next.push({ index: next.length, path: '', name: '', status: 'queued' })
          }
          next[i] = ev.job
          return next
        })
      }
      // `file-batch-done` needs no handling: every row is terminal by then, so
      // `active` derives to false on its own.
    })

    return () => {
      unlisten.then(u => u())
    }
  }, [])

  const startBatch = useCallback(
    async (
      files: string[],
      folders: string[],
      outputDir: string,
      format: 'txt' | 'md',
      extensions: string[],
    ) => {
      // Appends to the queue (behind anything already running) and returns the
      // whole current queue — the service doesn't emit per-row `queued` events,
      // so hydrate from those rows; live changes then arrive as events.
      const rows = await backend.startFileBatch(files, folders, outputDir, format, extensions)
      // `rows` is a snapshot taken at enqueue time: every row is `queued`. A
      // worker can claim a file and emit a `file-job-update` before this promise
      // resolves, so blindly replacing state would clobber that advanced row back
      // to `queued` (and, since decode emits no events, it would stay stuck there).
      // Jobs only ever move forward, so keep any row we already know is past
      // `queued` and take the snapshot only for rows we haven't advanced yet.
      setJobs(prev =>
        rows.map(row => {
          const existing = prev[row.index]
          return existing && existing.status !== 'queued' ? existing : row
        }),
      )
    },
    [],
  )

  const cancelJob = useCallback((index: number) => {
    backend.cancelFileJob(index).catch(e => console.error('cancel_file_job failed:', e))
  }, [])

  const cancelBatch = useCallback(() => {
    backend.cancelFileBatch().catch(e => console.error('cancel_file_batch failed:', e))
  }, [])

  const clear = useCallback(() => {
    setJobs([])
    backend.clearFileJobs().catch(e => console.error('clear_file_jobs failed:', e))
  }, [])

  const active = jobs.some(j => j.status === 'queued' || j.status === 'running')

  return { jobs, active, startBatch, cancelJob, cancelBatch, clear }
}
