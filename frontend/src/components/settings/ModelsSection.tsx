import { useState } from 'react'

interface ModelUiState {
  status: 'ready' | 'needs_download' | 'downloading' | 'error'
  files_done?: number
  total?: number
  current?: string
  message?: string
}

export interface ModelStateEntry {
  id: string
  display: string
  params: string | null
  size_hint: string
  source: 'builtin' | 'custom'
  state: ModelUiState
}

interface Props {
  modelStates: ModelStateEntry[]
  confirmedModel: string
  previewModel: string
  onDownload: (id: string) => void
  onDelete: (id: string) => void
  onSwap: (id: string) => void
  onSwapPreview: (id: string) => void
  onRemoveCustom: (id: string) => void
  onSaveCustom: (repo: string, file: string, label: string, params: string, sizeHint: string) => Promise<void>
  onToast: (msg: string) => void
}

export default function ModelsSection({
  modelStates,
  confirmedModel,
  previewModel,
  onDownload,
  onDelete,
  onSwap,
  onSwapPreview,
  onRemoveCustom,
  onSaveCustom,
}: Props) {
  const [showCustomForm, setShowCustomForm] = useState(false)
  const [customRepo, setCustomRepo] = useState('')
  const [customFile, setCustomFile] = useState('')
  const [customLabel, setCustomLabel] = useState('')
  const [customParams, setCustomParams] = useState('')
  const [customSizeHint, setCustomSizeHint] = useState('')
  const [customSaving, setCustomSaving] = useState(false)

  async function handleSaveCustom() {
    setCustomSaving(true)
    try {
      await onSaveCustom(customRepo.trim(), customFile.trim(), customLabel.trim(), customParams.trim(), customSizeHint.trim())
      setShowCustomForm(false)
      setCustomRepo('')
      setCustomFile('')
      setCustomLabel('')
      setCustomParams('')
      setCustomSizeHint('')
    } finally {
      setCustomSaving(false)
    }
  }

  return (
    <div className="settings-card anim">
      {modelStates.map((entry, i) => {
        const isCustom = entry.source === 'custom'
        const { status } = entry.state
        const isConfirmed = confirmedModel === entry.id
        const isPreview = previewModel === entry.id
        const pct =
          status === 'downloading' && entry.state.total
            ? Math.round(((entry.state.files_done ?? 0) / entry.state.total) * 100)
            : null

        return (
          <div
            key={entry.id}
            className={[
              'model-row',
              i > 0 && 'model-row--divider',
            ]
              .filter(Boolean)
              .join(' ')}
          >
            <div className="model-info">
              <div className="model-name-row">
                <span className="model-name">{entry.display}</span>
                {status === 'ready' && isConfirmed && <span className="model-badge model-badge--confirmed">Confirmed</span>}
                {status === 'ready' && isPreview && <span className="model-badge model-badge--preview">Preview</span>}
                {status === 'ready' && !isConfirmed && !isPreview && <span className="model-badge">Installed</span>}
              </div>
              <span className="model-meta">
                {entry.params ?? (isCustom ? 'custom' : undefined)} · {entry.size_hint}
              </span>
              {status === 'downloading' && (
                <div className="model-progress-row">
                  <div className={`model-progress-track${pct === null ? ' indeterminate' : ''}`}>
                    <div className="model-progress-fill" style={{ width: pct !== null ? `${pct}%` : undefined }} />
                  </div>
                  {pct !== null && <span className="model-progress-pct">{pct}%</span>}
                </div>
              )}
              {status === 'error' && <span className="model-error">{entry.state.message}</span>}
            </div>
            <div className="model-actions" onClick={e => e.stopPropagation()}>
              {status === 'needs_download' && (
                <button className="sa-btn" onClick={() => onDownload(entry.id)}>↓ Download</button>
              )}
              {status === 'downloading' && (
                <button className="sa-btn sa-btn--muted">Cancel</button>
              )}
              {status === 'ready' && !isPreview && (
                <button className="sa-btn sa-btn--muted" onClick={() => onSwapPreview(entry.id)}>Use for Preview</button>
              )}
              {status === 'ready' && !isConfirmed && (
                <button className="sa-btn" onClick={() => onSwap(entry.id)}>Use for Confirmed</button>
              )}
              {status === 'ready' && (
                <button className="sa-btn sa-btn--delete" onClick={() => onDelete(entry.id)}>
                  {isCustom ? 'Delete Files' : 'Delete'}
                </button>
              )}
              {isCustom && (
                <button className="sa-btn sa-btn--delete" onClick={() => onRemoveCustom(entry.id)}>Remove</button>
              )}
            </div>
          </div>
        )
      })}

      <div className="model-row model-row--divider">
        {showCustomForm ? (
          <div className="custom-whisper-form" onClick={e => e.stopPropagation()}>
            {[
              ['HuggingFace repo', 'ggerganov/whisper.cpp', customRepo, setCustomRepo],
              ['File path in repo', 'ggml-small.bin', customFile, setCustomFile],
              ['Display label', 'Whisper Small', customLabel, setCustomLabel],
              ['Parameters (optional)', '244M params', customParams, setCustomParams],
              ['Download size (optional)', '~500 MB', customSizeHint, setCustomSizeHint],
            ].map(([label, placeholder, value, setter]) => (
              <div key={label as string} className="custom-whisper-field">
                <label className="custom-whisper-label">{label as string}</label>
                <input
                  className="custom-whisper-input"
                  placeholder={placeholder as string}
                  value={value as string}
                  onChange={e => (setter as (v: string) => void)(e.target.value)}
                />
              </div>
            ))}
            <div className="custom-whisper-actions">
              <button
                className="sa-btn sa-btn--muted"
                onClick={() => { setShowCustomForm(false); setCustomRepo(''); setCustomFile(''); setCustomLabel(''); setCustomParams(''); setCustomSizeHint('') }}
              >
                Cancel
              </button>
              <button className="sa-btn" onClick={handleSaveCustom} disabled={customSaving}>
                {customSaving ? 'Fetching…' : 'Fetch ↓'}
              </button>
            </div>
          </div>
        ) : (
          <button
            className="sa-btn custom-whisper-add-btn"
            onClick={() => { setCustomRepo(''); setCustomFile(''); setCustomLabel(''); setCustomParams(''); setCustomSizeHint(''); setShowCustomForm(true) }}
          >
            + Add custom Whisper model
          </button>
        )}
      </div>
    </div>
  )
}
