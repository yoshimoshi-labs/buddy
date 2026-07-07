import { invoke } from '@tauri-apps/api/core'

interface SettingsData {
  transcript_variant: string
  allow_editing: boolean
  [key: string]: unknown
}

interface Props {
  settings: SettingsData | null
  transcriptVariant: 'toolbar' | 'minimal'
  allowEditing: boolean
  onSetVariant: (v: 'toolbar' | 'minimal') => void
  onSetAllowEditing: (v: boolean) => void
  onSettingsChange: (s: SettingsData) => void
}

export default function DisplaySection({
  settings,
  transcriptVariant,
  allowEditing,
  onSetVariant,
  onSetAllowEditing,
  onSettingsChange,
}: Props) {
  return (
    <>
      <div className="settings-card storage-row">
        <span className="storage-label">Transcript layout</span>
        <div className="settings-flex-gap" />
        <select
          className="storage-select"
          value={transcriptVariant}
          onChange={async e => {
            const v = e.target.value as 'toolbar' | 'minimal'
            onSetVariant(v)
            if (settings) {
              const updated = { ...settings, transcript_variant: v }
              await invoke('save_settings', { newSettings: updated }).catch(() => {})
              onSettingsChange(updated as SettingsData)
            }
          }}
        >
          <option value="toolbar">Toolbar</option>
          <option value="minimal">Minimal</option>
        </select>
      </div>
      <div className="settings-card storage-row" style={{ marginTop: 1 }}>
        <div style={{ display: 'flex', flexDirection: 'column', gap: 2 }}>
          <span className="storage-label">Allow editing</span>
          <span className="ai-row-sub">Double-click any transcript line to edit it</span>
        </div>
        <div className="settings-flex-gap" />
        <button
          className={`toggle-switch${allowEditing ? ' toggle-switch--on' : ''}`}
          role="switch"
          aria-checked={allowEditing}
          onClick={async () => {
            const next = !allowEditing
            onSetAllowEditing(next)
            if (settings) {
              const updated = { ...settings, allow_editing: next }
              await invoke('save_settings', { newSettings: updated }).catch(() => {})
              onSettingsChange(updated as SettingsData)
            }
          }}
        />
      </div>
    </>
  )
}
