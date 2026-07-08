import { useSettings } from '../../hooks/useSettings'

export default function DisplaySection() {
  const { settings, update } = useSettings()
  const transcriptVariant = settings?.transcript_variant ?? 'toolbar'
  const allowEditing = settings?.allow_editing ?? false
  const pluginRender = settings?.plugin_render ?? 'inline'

  return (
    <>
      <div className="settings-card storage-row">
        <span className="storage-label">Transcript layout</span>
        <div className="settings-flex-gap" />
        <select
          className="storage-select"
          value={transcriptVariant}
          onChange={e => {
            void update({ transcript_variant: e.target.value as 'toolbar' | 'minimal' })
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
          onClick={() => { void update({ allow_editing: !allowEditing }) }}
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
            onClick={() => { void update({ plugin_render: 'inline' }) }}
          >
            Inline
          </button>
          <button
            className={`ai-segment-btn${pluginRender === 'panel' ? ' active' : ''}`}
            onClick={() => { void update({ plugin_render: 'panel' }) }}
          >
            Side panel
          </button>
        </div>
      </div>
    </>
  )
}
