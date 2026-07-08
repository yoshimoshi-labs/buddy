import { invoke } from '@tauri-apps/api/core'
import type { SettingsData } from '../../contexts/SettingsContext'

interface Props {
  settings: SettingsData | null
  transcriptVariant: 'toolbar' | 'minimal'
  allowEditing: boolean
  pluginRender: string
  onSetPluginRender: (v: string) => void
  onSettingsChange: () => void
}

export default function DisplaySection({
  settings,
  transcriptVariant,
  allowEditing,
  pluginRender,
  onSetPluginRender,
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
            if (settings) {
              const updated = { ...settings, transcript_variant: v }
              await invoke('save_settings', { newSettings: updated }).catch(() => {})
              onSettingsChange()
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
            if (settings) {
              const updated = { ...settings, allow_editing: next }
              await invoke('save_settings', { newSettings: updated }).catch(() => {})
              onSettingsChange()
            }
          }}
        />
      </div>
      <div className="settings-card storage-row" style={{ marginTop: 1 }}>
        <div style={{ display: 'flex', flexDirection: 'column', gap: 2 }}>
          <span className="storage-label">Response display</span>
          <span className="ai-row-sub">Where LLM responses appear</span>
        </div>
        <div className="settings-flex-gap" />
        <div className="ai-segment">
          <button
            className={`ai-segment-btn${pluginRender === 'inline' ? ' active' : ''}`}
            onClick={() => onSetPluginRender('inline')}
          >
            Inline
          </button>
          <button
            className={`ai-segment-btn${pluginRender === 'panel' ? ' active' : ''}`}
            onClick={() => onSetPluginRender('panel')}
          >
            Side panel
          </button>
        </div>
      </div>
    </>
  )
}
