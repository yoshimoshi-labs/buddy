import { useEffect, useRef, useState } from 'react'
import {
  ArrowRight,
  Check,
  ChevronRight,
  FileAudio,
  Folder,
  FolderOpen,
  Pause,
  Pencil,
  Play,
  Trash2,
  X,
} from 'lucide-react'
import * as backend from '../lib/backend'
import type { FileJobStatus, FileStage, WatchEntryStatus, WatchRuleDto } from '../session/types'
import type { FileTranscription } from '../hooks/useFileTranscription'
import type { FolderWatch } from '../hooks/useFolderWatch'
import './FileTranscribe.css'

interface Props {
  onToast: (msg: string) => void
  files: FileTranscription
  watch: FolderWatch
  /** True while live recording is active — blocks starting an adhoc batch. */
  recordingActive: boolean
}

type RowStatus = FileJobStatus | WatchEntryStatus

const STATUS_LABEL: Record<RowStatus, string> = {
  queued: 'Queued',
  running: 'Transcribing…',
  done: 'Done',
  failed: 'Failed',
  cancelled: 'Cancelled',
}

/** Per-stage chip text for a running file, so the row says what's actually
 * happening (the model load and VAD pass are slow and used to look frozen). */
const STAGE_LABEL: Record<FileStage, string> = {
  loading: 'Loading model…',
  segmenting: 'Segmenting…',
  transcribing: 'Transcribing…',
}

/** How many nested files a rule shows before the "Show all" expander. */
const RULE_FILE_CAP = 8

/** Audio types the decoder supports; the folder scan can be narrowed to a subset. */
const AUDIO_TYPES = ['wav', 'mp3', 'm4a'] as const
type AudioType = (typeof AUDIO_TYPES)[number]

function basename(path: string): string {
  const parts = path.split(/[\\/]/)
  return parts[parts.length - 1] || path
}

export default function FileTranscribe({ onToast, files, watch, recordingActive }: Props) {
  const { jobs, active, startBatch, cancelJob, cancelBatch, clear } = files
  const { rules, addRule, updateRule, toggleRule, deleteRule } = watch

  // Which transient composer is open, if any.
  const [composer, setComposer] = useState<null | 'adhoc' | 'rule'>(null)

  const trayVisible = jobs.length > 0
  const showEmpty = rules.length === 0 && !trayVisible && composer === null

  // Opening the composer never reaches for the OS file dialog first: the whole
  // staging surface (file and folder chips, type filter, output, format) is
  // present at once, and picking files is a button inside it.
  function beginAdhoc() {
    setComposer('adhoc')
  }

  return (
    <div className="files-screen">
      <div className="files-scroll">
        {/* The "Files" tab in the title bar already names this surface, so the
            page carries no heading. When empty, the centered hero owns both
            actions; only once there's content does the quiet toolbar appear. */}
        {!showEmpty && (
          <header className="files-header">
            <button
              className="files-btn"
              onClick={() => setComposer(c => (c === 'rule' ? null : 'rule'))}
            >
              <Folder size={15} />
              New watch rule
            </button>
            <button
              // One accent per surface: while a composer is open its own
              // primary (Start / Create) leads, so the toolbar steps down.
              className={`files-btn${composer === null ? ' files-btn--accent' : ''}`}
              onClick={beginAdhoc}
              disabled={recordingActive}
              title={recordingActive ? 'Stop the live recording first' : undefined}
            >
              <FileAudio size={15} />
              {active ? 'Add files…' : 'Transcribe files…'}
            </button>
          </header>
        )}

        {recordingActive && (
          <div className="files-note files-note--warn">
            Stop the live recording before transcribing files. Watch rules keep running.
          </div>
        )}

        {composer === 'rule' && (
          <RuleComposer
            onCancel={() => setComposer(null)}
            onCreate={async (input, output, format) => {
              await addRule(input, output, format)
              setComposer(null)
            }}
            onToast={onToast}
          />
        )}

        {composer === 'adhoc' && (
          <AdhocComposer
            disabled={recordingActive}
            onCancel={() => setComposer(null)}
            onStart={async (selected, folders, outputDir, format, extensions) => {
              await startBatch(selected, folders, outputDir, format, extensions)
              setComposer(null)
            }}
            onToast={onToast}
          />
        )}

        {trayVisible && (
          <AdhocTray jobs={jobs} active={active} onCancelJob={cancelJob} onCancelAll={cancelBatch} onClear={clear} onToast={onToast} />
        )}

        {rules.length > 0 && (
          <>
            <div className="files-region-head">
              <span className="files-section-title">Watch rules</span>
            </div>
            {rules.map(rule => (
              <WatchRuleCard
                key={rule.id}
                rule={rule}
                onToggle={toggleRule}
                onRename={(name) => updateRule(rule.id, { name })}
                onUpdateFolders={(patch) => updateRule(rule.id, patch)}
                onDelete={() => deleteRule(rule.id)}
                onToast={onToast}
              />
            ))}
          </>
        )}

        {showEmpty && (
          <FilesEmptyState
            onTranscribe={beginAdhoc}
            onNewRule={() => setComposer('rule')}
            disabled={recordingActive}
          />
        )}
      </div>
    </div>
  )
}

// ─── adhoc composer ──────────────────────────────────────────────────────────

interface AdhocComposerProps {
  disabled: boolean
  onCancel: () => void
  onStart: (
    files: string[],
    folders: string[],
    outputDir: string,
    format: 'txt' | 'md',
    extensions: string[],
  ) => Promise<void>
  onToast: (msg: string) => void
}

/** A folder staged for expansion, with its current match count (under the active
 * type filter) shown on the chip. */
interface StagedFolder {
  path: string
  count: number
}

function AdhocComposer({ disabled, onCancel, onStart, onToast }: AdhocComposerProps) {
  const [selected, setSelected] = useState<string[]>([])
  const [folders, setFolders] = useState<StagedFolder[]>([])
  const [types, setTypes] = useState<Set<AudioType>>(() => new Set(AUDIO_TYPES))
  const [outputDir, setOutputDir] = useState<string | null>(null)
  const [format, setFormat] = useState<'txt' | 'md'>('txt')
  const [busy, setBusy] = useState(false)

  // When the type filter changes, refresh each staged folder's match count so the
  // chips (and the folder-file total) reflect what will actually be transcribed.
  useEffect(() => {
    if (folders.length === 0) return
    let cancelled = false
    Promise.all(
      folders.map(async f => ({
        path: f.path,
        count: (await backend.scanMediaFolder(f.path, [...types])).length,
      })),
    )
      .then(next => {
        if (!cancelled) setFolders(next)
      })
      .catch(() => {})
    return () => {
      cancelled = true
    }
    // Intentionally keyed on `types` only: re-scan existing folders on filter change.
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [types])

  async function addMore() {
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

  async function addFolder() {
    try {
      const dir = await backend.pickFolder()
      if (!dir) return
      if (folders.some(f => f.path === dir)) return
      const matches = await backend.scanMediaFolder(dir, [...types])
      if (matches.length === 0) {
        onToast('No matching audio files in that folder.')
        return
      }
      setFolders(prev => [...prev, { path: dir, count: matches.length }])
    } catch (e) {
      onToast(String(e))
    }
  }

  function toggleType(t: AudioType) {
    setTypes(prev => {
      const next = new Set(prev)
      if (next.has(t)) next.delete(t)
      else next.add(t)
      return next
    })
  }

  async function pickOutput() {
    try {
      const dir = await backend.pickOutputDir()
      if (dir) setOutputDir(dir)
    } catch (e) {
      onToast(String(e))
    }
  }

  // Folders that currently match nothing (all types unchecked, say) contribute no
  // work; drop them from the start payload and the "can start" gate.
  const activeFolders = folders.filter(f => f.count > 0)
  const staged = selected.length > 0 || folders.length > 0
  const hasWork = selected.length > 0 || activeFolders.length > 0
  const canStart = hasWork && !!outputDir && !busy && !disabled

  async function start() {
    if (!canStart || !outputDir) return
    setBusy(true)
    try {
      await onStart(selected, activeFolders.map(f => f.path), outputDir, format, [...types])
    } catch (e) {
      onToast(String(e))
      setBusy(false)
    }
  }

  return (
    <section className="files-composer">
      <div className="files-composer-head">
        <span className="files-composer-title">Transcribe files</span>
        <button className="files-icon-btn" onClick={onCancel} title="Cancel" disabled={busy}>
          <X size={15} />
        </button>
      </div>

      <div className="files-staged">
        {selected.map(path => (
          <span key={path} className="files-chip-file" title={path}>
            <FileAudio size={13} className="files-chip-file-icon" />
            <span className="files-chip-file-name">{basename(path)}</span>
            <button
              className="files-chip-file-x"
              onClick={() => setSelected(prev => prev.filter(p => p !== path))}
              disabled={busy}
              title="Remove"
            >
              <X size={12} />
            </button>
          </span>
        ))}
        {folders.map(f => (
          <span
            key={f.path}
            className={`files-chip-file files-chip-folder${f.count === 0 ? ' files-chip-folder--empty' : ''}`}
            title={`${f.path} — ${f.count} file${f.count === 1 ? '' : 's'}`}
          >
            <Folder size={13} className="files-chip-file-icon" />
            <span className="files-chip-file-name">{basename(f.path)}</span>
            <span className="files-chip-count">{f.count}</span>
            <button
              className="files-chip-file-x"
              onClick={() => setFolders(prev => prev.filter(p => p.path !== f.path))}
              disabled={busy}
              title="Remove"
            >
              <X size={12} />
            </button>
          </span>
        ))}
        <button className="files-add-more" onClick={addMore} disabled={busy}>
          <FileAudio size={13} />
          Add files
        </button>
        <button className="files-add-more" onClick={addFolder} disabled={busy}>
          <Folder size={13} />
          Add folder
        </button>
      </div>

      {!staged && (
        <p className="files-composer-hint">
          Add files to transcribe, or add a folder — every matching audio file in it
          and its subfolders is transcribed, mirroring the folder structure into the
          output.
        </p>
      )}

      <div className="files-form-row">
        <span className="files-form-label">Types</span>
        <TypeChecks types={types} onToggle={toggleType} disabled={busy} />
        <span className="files-types-hint">Applies to folders</span>
      </div>

      <FolderPickRow
        label="Output"
        value={outputDir}
        placeholder="Choose where transcripts are written"
        onPick={pickOutput}
        disabled={busy}
      />

      <div className="files-form-row">
        <span className="files-form-label">Format</span>
        <FormatToggle value={format} onChange={setFormat} disabled={busy} />
        <div className="files-spacer" />
        <button className="files-btn files-btn--accent" onClick={start} disabled={!canStart}>
          {busy ? 'Starting…' : 'Start'}
        </button>
      </div>
    </section>
  )
}

function TypeChecks({ types, onToggle, disabled }: {
  types: Set<AudioType>
  onToggle: (t: AudioType) => void
  disabled?: boolean
}) {
  return (
    <div className="files-types">
      {AUDIO_TYPES.map(t => (
        <label key={t} className={`files-check${types.has(t) ? ' files-check--on' : ''}`}>
          <input
            type="checkbox"
            checked={types.has(t)}
            onChange={() => onToggle(t)}
            disabled={disabled}
          />
          .{t}
        </label>
      ))}
    </div>
  )
}

// ─── adhoc tray ────────────────────────────────────────────────────────────────

interface AdhocTrayProps {
  jobs: FileTranscription['jobs']
  active: boolean
  onCancelJob: (index: number) => void
  onCancelAll: () => void
  onClear: () => void
  onToast: (msg: string) => void
}

function AdhocTray({ jobs, active, onCancelJob, onCancelAll, onClear, onToast }: AdhocTrayProps) {
  const total = jobs.length
  const done = jobs.filter(j => j.status === 'done').length
  const running = jobs.filter(j => j.status === 'running').length
  const summary = running > 0
    ? `${running} transcribing · ${done}/${total} done`
    : `${done}/${total} done`

  return (
    <section className="files-tray">
      <div className="files-section-head">
        <div className="files-section-head-l">
          <span className="files-section-title">In progress</span>
          <span className="files-region-count">{summary}</span>
        </div>
        {active ? (
          <button className="files-linkbtn files-linkbtn--danger" onClick={onCancelAll}>
            Cancel all
          </button>
        ) : (
          <button className="files-linkbtn" onClick={onClear}>
            Clear
          </button>
        )}
      </div>
      <div className="files-list">
        {jobs.map(job => (
          <StatusRow
            key={job.index}
            name={job.name}
            path={job.path}
            status={job.status}
            stage={job.stage}
            progress={job.progress}
            output={job.output}
            error={job.error}
            onCancel={
              job.status === 'queued' || job.status === 'running'
                ? () => onCancelJob(job.index)
                : undefined
            }
            onToast={onToast}
          />
        ))}
      </div>
    </section>
  )
}

// ─── rule composer (new rule) ──────────────────────────────────────────────────

interface RuleComposerProps {
  onCancel: () => void
  onCreate: (input: string, output: string, format: 'txt' | 'md') => Promise<void>
  onToast: (msg: string) => void
}

function RuleComposer({ onCancel, onCreate, onToast }: RuleComposerProps) {
  const [input, setInput] = useState<string | null>(null)
  const [output, setOutput] = useState<string | null>(null)
  const [format, setFormat] = useState<'txt' | 'md'>('txt')
  const [busy, setBusy] = useState(false)

  async function pick(setter: (v: string) => void) {
    try {
      const dir = await backend.pickFolder()
      if (dir) setter(dir)
    } catch (e) {
      onToast(String(e))
    }
  }

  const canCreate = !!input && !!output && !busy

  async function create() {
    if (!canCreate || !input || !output) return
    setBusy(true)
    try {
      await onCreate(input, output, format)
    } catch (e) {
      onToast(String(e))
      setBusy(false)
    }
  }

  return (
    <section className="files-composer">
      <div className="files-composer-head">
        <span className="files-composer-title">New watch rule</span>
        <button className="files-icon-btn" onClick={onCancel} title="Cancel" disabled={busy}>
          <X size={15} />
        </button>
      </div>

      <p className="files-composer-hint">
        New audio (.wav, .mp3, .m4a) dropped into the input folder — including its
        subfolders — is transcribed automatically to the matching path in the
        output folder. Originals are left untouched.
      </p>

      <FolderPickRow label="Watch" value={input} placeholder="Folder to watch for new audio" onPick={() => pick(setInput)} disabled={busy} />
      <FolderPickRow label="Output" value={output} placeholder="Where transcripts are written" onPick={() => pick(setOutput)} disabled={busy} />

      <div className="files-form-row">
        <span className="files-form-label">Format</span>
        <FormatToggle value={format} onChange={setFormat} disabled={busy} />
        <div className="files-spacer" />
        <button className="files-btn files-btn--accent" onClick={create} disabled={!canCreate}>
          {busy ? 'Creating…' : 'Create rule'}
        </button>
      </div>
    </section>
  )
}

// ─── watch rule card ───────────────────────────────────────────────────────────

interface WatchRuleCardProps {
  rule: WatchRuleDto
  onToggle: (id: string, enabled: boolean) => Promise<void>
  onRename: (name: string) => Promise<void>
  onUpdateFolders: (patch: { input?: string; output?: string; format?: 'txt' | 'md' }) => Promise<void>
  onDelete: () => Promise<void>
  onToast: (msg: string) => void
}

function WatchRuleCard({ rule, onToggle, onRename, onUpdateFolders, onDelete, onToast }: WatchRuleCardProps) {
  const [collapsed, setCollapsed] = useState(false)
  const [showAll, setShowAll] = useState(false)
  const [renaming, setRenaming] = useState(false)
  const [editing, setEditing] = useState(false)
  const [busy, setBusy] = useState(false)

  const doneCount = rule.entries.filter(e => e.status === 'done').length
  const visible = showAll ? rule.entries : rule.entries.slice(0, RULE_FILE_CAP)
  const hidden = rule.entries.length - visible.length

  async function guarded(fn: () => Promise<void>) {
    setBusy(true)
    try {
      await fn()
    } catch (e) {
      onToast(String(e))
    } finally {
      setBusy(false)
    }
  }

  return (
    <section className={`files-rule${rule.enabled ? ' files-rule--live' : ''}`}>
      <div className="files-rule-head">
        <button
          className="files-disclosure"
          onClick={() => setCollapsed(c => !c)}
          title={collapsed ? 'Expand' : 'Collapse'}
          aria-expanded={!collapsed}
        >
          <ChevronRight size={15} className={collapsed ? '' : 'files-disclosure--open'} />
        </button>

        <Folder size={16} className="files-rule-glyph" />

        <div className="files-rule-id">
          {renaming ? (
            <RenameField
              initial={rule.name}
              onCommit={async (name) => {
                setRenaming(false)
                if (name !== rule.name) await guarded(() => onRename(name))
              }}
              onCancel={() => setRenaming(false)}
            />
          ) : (
            <button
              className="files-rule-name"
              onClick={() => setRenaming(true)}
              title="Rename"
            >
              {rule.name}
              <Pencil size={12} className="files-rule-name-pencil" />
            </button>
          )}
          <div className="files-rule-path">
            <span className="files-path-seg" title={rule.input}>{rule.input}</span>
            <ArrowRight size={12} className="files-path-arrow" />
            <span className="files-path-seg" title={rule.output}>{rule.output}</span>
          </div>
        </div>

        <span className="files-format-badge">.{rule.format}</span>

        <span className={`files-pill ${rule.enabled ? 'files-pill--live' : 'files-pill--paused'}`}>
          {rule.enabled ? 'Watching' : 'Paused'}
        </span>

        <div className="files-rule-actions">
          <button
            className="files-icon-btn"
            onClick={() => guarded(() => onToggle(rule.id, !rule.enabled))}
            disabled={busy}
            title={rule.enabled ? 'Pause' : 'Resume'}
          >
            {rule.enabled ? <Pause size={15} /> : <Play size={15} />}
          </button>
          <button
            className="files-icon-btn"
            onClick={() => setEditing(e => !e)}
            disabled={busy || rule.enabled}
            title={rule.enabled ? 'Stop the rule to change its folders' : 'Edit folders'}
          >
            <Pencil size={15} />
          </button>
          <button
            className="files-icon-btn files-icon-btn--danger"
            onClick={async () => {
              const ok = await backend.confirmDestructive(
                `Delete the watch rule “${rule.name}”? Transcripts already written are kept.`,
                'Delete',
              )
              if (ok) guarded(onDelete)
            }}
            disabled={busy}
            title="Delete rule"
          >
            <Trash2 size={15} />
          </button>
        </div>
      </div>

      {editing && !rule.enabled && (
        <RuleEditor
          rule={rule}
          onCancel={() => setEditing(false)}
          onSave={async (patch) => {
            await guarded(() => onUpdateFolders(patch))
            setEditing(false)
          }}
          onToast={onToast}
        />
      )}

      {!collapsed && (
        <div className="files-rule-body">
          {rule.entries.length === 0 ? (
            <p className="files-rule-idle">
              {rule.enabled ? 'Waiting for new audio…' : 'Paused — no new files will be picked up.'}
            </p>
          ) : (
            <>
              <div className="files-list files-list--nested">
                {visible.map(entry => (
                  <StatusRow
                    key={entry.path}
                    name={entry.name}
                    path={entry.path}
                    status={entry.status}
                    progress={entry.progress}
                    output={entry.output}
                    error={entry.error}
                    onToast={onToast}
                  />
                ))}
              </div>
              {hidden > 0 && (
                <button className="files-linkbtn files-showall" onClick={() => setShowAll(true)}>
                  Show all {rule.entries.length}
                </button>
              )}
              {showAll && rule.entries.length > RULE_FILE_CAP && (
                <button className="files-linkbtn files-showall" onClick={() => setShowAll(false)}>
                  Show less
                </button>
              )}
            </>
          )}
          {doneCount > 0 && (
            <span className="files-rule-count">{doneCount} transcribed</span>
          )}
        </div>
      )}
    </section>
  )
}

// ─── rule editor (edit folders on a paused rule) ───────────────────────────────

interface RuleEditorProps {
  rule: WatchRuleDto
  onCancel: () => void
  onSave: (patch: { input?: string; output?: string; format?: 'txt' | 'md' }) => Promise<void>
  onToast: (msg: string) => void
}

function RuleEditor({ rule, onCancel, onSave, onToast }: RuleEditorProps) {
  const [input, setInput] = useState(rule.input)
  const [output, setOutput] = useState(rule.output)
  const [format, setFormat] = useState<'txt' | 'md'>(rule.format)
  const [busy, setBusy] = useState(false)

  async function pick(setter: (v: string) => void) {
    try {
      const dir = await backend.pickFolder()
      if (dir) setter(dir)
    } catch (e) {
      onToast(String(e))
    }
  }

  const changed = input !== rule.input || output !== rule.output || format !== rule.format

  return (
    <div className="files-editor">
      <FolderPickRow label="Watch" value={input} placeholder="Folder to watch" onPick={() => pick(setInput)} disabled={busy} />
      <FolderPickRow label="Output" value={output} placeholder="Where transcripts are written" onPick={() => pick(setOutput)} disabled={busy} />
      <div className="files-form-row">
        <span className="files-form-label">Format</span>
        <FormatToggle value={format} onChange={setFormat} disabled={busy} />
        <div className="files-spacer" />
        <button className="files-btn" onClick={onCancel} disabled={busy}>Cancel</button>
        <button
          className="files-btn files-btn--accent"
          disabled={!changed || busy}
          onClick={async () => {
            setBusy(true)
            try {
              await onSave({
                input: input !== rule.input ? input : undefined,
                output: output !== rule.output ? output : undefined,
                format: format !== rule.format ? format : undefined,
              })
            } catch (e) {
              onToast(String(e))
              setBusy(false)
            }
          }}
        >
          Save
        </button>
      </div>
    </div>
  )
}

// ─── empty state ────────────────────────────────────────────────────────────────

function FilesEmptyState({ onTranscribe, onNewRule, disabled }: {
  onTranscribe: () => void
  onNewRule: () => void
  disabled: boolean
}) {
  return (
    <div className="files-empty">
      <div className="files-empty-glyph">
        <FileAudio size={26} />
      </div>
      <h2 className="files-empty-title">Transcribe audio files</h2>
      <p className="files-empty-body">
        Hand-pick files to transcribe now, or set up a watch rule that transcribes
        anything dropped into a folder — all on-device.
      </p>
      <div className="files-empty-actions">
        <button className="files-btn files-btn--accent" onClick={onTranscribe} disabled={disabled}>
          <FileAudio size={15} />
          Transcribe files…
        </button>
        <button className="files-btn" onClick={onNewRule}>
          <Folder size={15} />
          New watch rule
        </button>
      </div>
    </div>
  )
}

// ─── shared building blocks ──────────────────────────────────────────────────────

interface StatusRowProps {
  name: string
  path: string
  status: RowStatus
  stage?: FileStage
  progress?: number
  output?: string
  error?: string
  onCancel?: () => void
  onToast: (msg: string) => void
}

function StatusRow({ name, path, status, stage, progress, output, error, onCancel, onToast }: StatusRowProps) {
  // While running, prefer the stage-specific label ("Loading model…",
  // "Segmenting…", "Transcribing…") so a slow file shows what it's doing.
  const label = status === 'running' && stage ? STAGE_LABEL[stage] : STATUS_LABEL[status]
  return (
    <div className="files-row">
      <div className="files-row-top">
        <span className="files-row-name" title={path}>{name}</span>
        <span className={`files-chip files-chip--${status}`}>{label}</span>
        {onCancel && (
          <button className="files-icon-btn files-icon-btn--sm" onClick={onCancel} title="Cancel">
            <X size={13} />
          </button>
        )}
      </div>

      {status === 'running' && (
        <div className="files-progress">
          <div className="files-progress-fill" style={{ transform: `scaleX(${progress ?? 0})` }} />
        </div>
      )}

      {status === 'done' && output && (
        <button
          className="files-row-sub files-row-sub--link"
          title={`${output} — click to copy`}
          onClick={() => navigator.clipboard.writeText(output).then(() => onToast('Output path copied.'))}
        >
          <Check size={12} className="files-row-check" />
          {output}
        </button>
      )}

      {status === 'failed' && error && (
        <span className="files-row-sub files-row-sub--error">{error}</span>
      )}
    </div>
  )
}

function FolderPickRow({ label, value, placeholder, onPick, disabled }: {
  label: string
  value: string | null
  placeholder: string
  onPick: () => void
  disabled?: boolean
}) {
  return (
    <div className="files-form-row">
      <span className="files-form-label">{label}</span>
      <button className="files-btn files-btn--folder" onClick={onPick} disabled={disabled}>
        <FolderOpen size={15} />
        {value ? basename(value) : 'Choose…'}
      </button>
      <span className="files-path-hint" title={value ?? ''}>
        {value ?? placeholder}
      </span>
    </div>
  )
}

function FormatToggle({ value, onChange, disabled }: {
  value: 'txt' | 'md'
  onChange: (v: 'txt' | 'md') => void
  disabled?: boolean
}) {
  return (
    <div className="files-segment">
      {(['txt', 'md'] as const).map(f => (
        <button
          key={f}
          className={`files-segment-btn${value === f ? ' files-segment-btn--active' : ''}`}
          onClick={() => onChange(f)}
          disabled={disabled}
        >
          .{f}
        </button>
      ))}
    </div>
  )
}

function RenameField({ initial, onCommit, onCancel }: {
  initial: string
  onCommit: (name: string) => void
  onCancel: () => void
}) {
  const [val, setVal] = useState(initial)
  const ref = useRef<HTMLInputElement>(null)
  useEffect(() => {
    ref.current?.focus()
    ref.current?.select()
  }, [])
  return (
    <input
      ref={ref}
      className="files-rename"
      value={val}
      onChange={e => setVal(e.target.value)}
      onBlur={() => onCommit(val.trim() || initial)}
      onKeyDown={e => {
        if (e.key === 'Enter') onCommit(val.trim() || initial)
        else if (e.key === 'Escape') onCancel()
      }}
    />
  )
}
