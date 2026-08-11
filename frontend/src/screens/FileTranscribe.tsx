import { useEffect, useState } from 'react'
import { Eye, FileAudio, FolderOpen, Plus, X } from 'lucide-react'
import * as backend from '../lib/backend'
import type { FileJobDto, FileJobStatus, WatchEntryDto } from '../session/types'
import type { FileTranscription } from '../hooks/useFileTranscription'
import type { FolderWatch } from '../hooks/useFolderWatch'
import './FileTranscribe.css'

interface Props {
  onToast: (msg: string) => void
  files: FileTranscription
  watch: FolderWatch
  /** True while live recording is active — blocks starting a batch (§8). */
  recordingActive: boolean
}

const STATUS_LABEL: Record<FileJobStatus, string> = {
  queued: 'Queued',
  running: 'Transcribing…',
  done: 'Done',
  failed: 'Failed',
  cancelled: 'Cancelled',
}

function basename(path: string): string {
  const parts = path.split(/[\\/]/)
  return parts[parts.length - 1] || path
}

export default function FileTranscribe({ onToast, files, watch, recordingActive }: Props) {
  const { jobs, active, startBatch, cancelJob, cancelBatch } = files

  const [selected, setSelected] = useState<string[]>([])
  const [outputDir, setOutputDir] = useState<string | null>(null)
  const [format, setFormat] = useState<'txt' | 'md'>('txt')

  async function handlePickFiles() {
    try {
      const picked = await backend.pickWavFiles()
      if (picked.length === 0) return
      setSelected(prev => {
        const seen = new Set(prev)
        return [...prev, ...picked.filter(p => !seen.has(p))]
      })
    } catch (e) {
      onToast(String(e))
    }
  }

  async function handlePickOutput() {
    try {
      const dir = await backend.pickOutputDir()
      if (dir) setOutputDir(dir)
    } catch (e) {
      onToast(String(e))
    }
  }

  function removeSelected(path: string) {
    setSelected(prev => prev.filter(p => p !== path))
  }

  async function handleStart() {
    if (!canStart || !outputDir) return
    try {
      await startBatch(selected, outputDir, format)
      setSelected([])
    } catch (e) {
      onToast(String(e))
    }
  }

  const canStart =
    selected.length > 0 && !!outputDir && !active && !recordingActive

  return (
    <div className="files-screen">
      <div className="files-scroll">
        {recordingActive && (
          <div className="files-note files-note--warn">
            Stop the live recording before transcribing files.
          </div>
        )}

        {/* ─── new batch config ─────────────────────────────────────────── */}
        <div className="files-config">
          <div className="files-config-row">
            <button className="files-btn" onClick={handlePickFiles} disabled={active}>
              <FileAudio size={15} />
              Add files…
            </button>
            <span className="files-config-hint">
              {selected.length === 0
                ? 'Select one or more audio files (.wav, .mp3, .m4a)'
                : `${selected.length} file${selected.length === 1 ? '' : 's'} selected`}
            </span>
          </div>

          {selected.length > 0 && (
            <div className="files-staged">
              {selected.map(path => (
                <div key={path} className="files-staged-chip" title={path}>
                  <FileAudio size={13} className="files-staged-icon" />
                  <span className="files-staged-name">{basename(path)}</span>
                  <button
                    className="files-staged-remove"
                    onClick={() => removeSelected(path)}
                    disabled={active}
                    title="Remove"
                  >
                    <X size={13} />
                  </button>
                </div>
              ))}
            </div>
          )}

          <div className="files-config-row">
            <button className="files-btn" onClick={handlePickOutput} disabled={active}>
              <FolderOpen size={15} />
              Output folder…
            </button>
            <span className="files-config-hint files-config-hint--path" title={outputDir ?? ''}>
              {outputDir ?? 'No folder chosen'}
            </span>
          </div>

          <div className="files-config-row">
            <span className="files-config-label">Format</span>
            <div className="files-format-toggle">
              {(['txt', 'md'] as const).map(f => (
                <button
                  key={f}
                  className={`files-format-btn${format === f ? ' files-format-btn--active' : ''}`}
                  onClick={() => setFormat(f)}
                  disabled={active}
                >
                  .{f}
                </button>
              ))}
            </div>

            <div className="files-config-spacer" />

            <button className="files-btn files-btn--accent" onClick={handleStart} disabled={!canStart}>
              <Plus size={15} />
              Start
            </button>
          </div>
        </div>

        {/* ─── queue ────────────────────────────────────────────────────── */}
        {jobs.length > 0 && (
          <div className="files-queue">
            <div className="files-queue-header">
              <span className="files-queue-title">Queue</span>
              {active && (
                <button className="files-btn files-btn--danger files-btn--sm" onClick={cancelBatch}>
                  Cancel all
                </button>
              )}
            </div>
            {jobs.map(job => (
              <QueueRow key={job.index} job={job} onToast={onToast} onCancel={() => cancelJob(job.index)} />
            ))}
          </div>
        )}

        {jobs.length === 0 && selected.length === 0 && (
          <div className="files-note">
            Add audio files (.wav, .mp3, .m4a) and pick an output folder to transcribe them offline.
          </div>
        )}

        {/* ─── watched folder ───────────────────────────────────────────────── */}
        <WatchSection watch={watch} onToast={onToast} />
      </div>
    </div>
  )
}

interface WatchSectionProps {
  watch: FolderWatch
  onToast: (msg: string) => void
}

function WatchSection({ watch, onToast }: WatchSectionProps) {
  const [input, setInput] = useState<string | null>(watch.input)
  const [output, setOutput] = useState<string | null>(watch.output)
  const [format, setFormat] = useState<'txt' | 'md'>(watch.format)
  const [busy, setBusy] = useState(false)

  // Re-sync from the hook after a successful save (it's the source of truth).
  useEffect(() => {
    setInput(watch.input)
    setOutput(watch.output)
    setFormat(watch.format)
  }, [watch.input, watch.output, watch.format])

  // Config is locked while the watcher is running — stop it to change folders.
  const locked = watch.enabled

  async function apply(
    nextInput: string | null,
    nextOutput: string | null,
    nextFormat: 'txt' | 'md',
    enabled: boolean,
  ) {
    setBusy(true)
    try {
      await watch.setConfig(nextInput ?? '', nextOutput ?? '', nextFormat, enabled)
    } catch (e) {
      onToast(String(e))
    } finally {
      setBusy(false)
    }
  }

  async function pickInput() {
    const dir = await backend.pickFolder()
    if (dir) setInput(dir)
  }

  async function pickOutput() {
    const dir = await backend.pickFolder()
    if (dir) setOutput(dir)
  }

  const canStart = !!input && !!output && !busy

  return (
    <div className="files-queue">
      <div className="files-queue-header">
        <span className="files-queue-title">Watch folder</span>
        {watch.enabled && <span className="files-watch-live">Watching</span>}
      </div>

      <div className="files-config">
        <div className="files-config-row">
          <button className="files-btn" onClick={pickInput} disabled={locked || busy}>
            <FolderOpen size={15} />
            Input folder…
          </button>
          <span className="files-config-hint files-config-hint--path" title={input ?? ''}>
            {input ?? 'No folder chosen'}
          </span>
        </div>

        <div className="files-config-row">
          <button className="files-btn" onClick={pickOutput} disabled={locked || busy}>
            <FolderOpen size={15} />
            Output folder…
          </button>
          <span className="files-config-hint files-config-hint--path" title={output ?? ''}>
            {output ?? 'No folder chosen'}
          </span>
        </div>

        <div className="files-config-row">
          <span className="files-config-label">Format</span>
          <div className="files-format-toggle">
            {(['txt', 'md'] as const).map(f => (
              <button
                key={f}
                className={`files-format-btn${format === f ? ' files-format-btn--active' : ''}`}
                onClick={() => setFormat(f)}
                disabled={locked || busy}
              >
                .{f}
              </button>
            ))}
          </div>

          <div className="files-config-spacer" />

          {watch.enabled ? (
            <button
              className="files-btn files-btn--danger"
              onClick={() => apply(input, output, format, false)}
              disabled={busy}
            >
              Stop watching
            </button>
          ) : (
            <button
              className="files-btn files-btn--accent"
              onClick={() => apply(input, output, format, true)}
              disabled={!canStart}
            >
              <Eye size={15} />
              Start watching
            </button>
          )}
        </div>

        <span className="files-config-hint">
          New audio (.wav, .mp3, .m4a) added to the input folder — including its
          subfolders — is transcribed automatically to the matching path in the
          output folder. Originals are left untouched.
        </span>
      </div>

      {watch.entries.length > 0 && (
        <div className="files-queue" style={{ marginTop: 4 }}>
          {watch.entries.map(entry => (
            <WatchRow key={entry.path} entry={entry} onToast={onToast} />
          ))}
        </div>
      )}
    </div>
  )
}

interface WatchRowProps {
  entry: WatchEntryDto
  onToast: (msg: string) => void
}

function WatchRow({ entry, onToast }: WatchRowProps) {
  const pct = Math.round((entry.progress ?? 0) * 100)

  return (
    <div className="files-row">
      <div className="files-row-main">
        <div className="files-row-top">
          <span className="files-row-name" title={entry.path}>{entry.name}</span>
          <span className={`files-chip files-chip--${entry.status}`}>
            {STATUS_LABEL[entry.status]}
          </span>
        </div>

        {entry.status === 'running' && (
          <div className="files-progress">
            <div className="files-progress-fill" style={{ width: `${pct}%` }} />
          </div>
        )}

        {entry.status === 'done' && entry.output && (
          <button
            className="files-row-sub files-row-sub--link"
            title={entry.output}
            onClick={() => {
              navigator.clipboard.writeText(entry.output!).then(() => onToast('Output path copied.'))
            }}
          >
            {entry.output}
          </button>
        )}

        {entry.status === 'failed' && entry.error && (
          <span className="files-row-sub files-row-sub--error">{entry.error}</span>
        )}
      </div>
    </div>
  )
}

interface QueueRowProps {
  job: FileJobDto
  onToast: (msg: string) => void
  onCancel: () => void
}

function QueueRow({ job, onToast, onCancel }: QueueRowProps) {
  const cancellable = job.status === 'queued' || job.status === 'running'
  const pct = Math.round((job.progress ?? 0) * 100)

  return (
    <div className="files-row">
      <div className="files-row-main">
        <div className="files-row-top">
          <span className="files-row-name" title={job.path}>{job.name}</span>
          <span className={`files-chip files-chip--${job.status}`}>{STATUS_LABEL[job.status]}</span>
          {cancellable && (
            <button className="files-row-cancel" onClick={onCancel} title="Cancel">
              <X size={14} />
            </button>
          )}
        </div>

        {job.status === 'running' && (
          <div className="files-progress">
            <div className="files-progress-fill" style={{ width: `${pct}%` }} />
          </div>
        )}

        {job.status === 'done' && job.output && (
          <button
            className="files-row-sub files-row-sub--link"
            title={job.output}
            onClick={() => {
              navigator.clipboard.writeText(job.output!).then(() => onToast('Output path copied.'))
            }}
          >
            {job.output}
          </button>
        )}

        {job.status === 'failed' && job.error && (
          <span className="files-row-sub files-row-sub--error">{job.error}</span>
        )}
      </div>
    </div>
  )
}
