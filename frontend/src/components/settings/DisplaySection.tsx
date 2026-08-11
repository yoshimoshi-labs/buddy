import { useSettings } from '../../hooks/useSettings'

export default function DisplaySection() {
  const { settings, update } = useSettings()
  const transcriptVariant = settings?.transcript_variant ?? 'toolbar'
  const collapseSpeakerRuns = settings?.collapse_speaker_runs ?? true
  const allowEditing = settings?.allow_editing ?? false
  const pluginRender = settings?.plugin_render ?? 'inline'
  const micLabel = settings?.mic_label ?? 'MIC'
  const systemLabel = settings?.system_label ?? 'SYSTEM'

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
          <span className="storage-label">Group speaker labels</span>
          <span className="ai-row-sub">Hide the pill on consecutive lines from the same speaker</span>
        </div>
        <div className="settings-flex-gap" />
        <button
          className={`toggle-switch${collapseSpeakerRuns ? ' toggle-switch--on' : ''}`}
          role="switch"
          aria-checked={collapseSpeakerRuns}
          aria-label="Group speaker labels"
          onClick={() => { void update({ collapse_speaker_runs: !collapseSpeakerRuns }) }}
        />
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
      <div className="settings-card storage-row" style={{ marginTop: 1 }}>
        <div style={{ display: 'flex', flexDirection: 'column', gap: 2 }}>
          <span className="storage-label">Speaker labels</span>
          <span className="ai-row-sub">Names shown on transcript lines</span>
        </div>
        <div className="settings-flex-gap" />
        <div style={{ display: 'flex', flexDirection: 'column', gap: 4, alignItems: 'flex-end' }}>
          <div style={{ display: 'flex', alignItems: 'center', gap: 6 }}>
            <span className="ai-row-sub" style={{ minWidth: 48, textAlign: 'right' }}>Mic</span>
            <input
              style={{ font: 'inherit', fontSize: 13, padding: '6px 12px', borderRadius: 7, border: '1px solid var(--field-border)', background: 'var(--field)', color: 'var(--text)', width: 90, outline: 'none' }}
              value={micLabel}
              maxLength={20}
              onChange={e => { void update({ mic_label: e.target.value }) }}
            />
          </div>
          <div style={{ display: 'flex', alignItems: 'center', gap: 6 }}>
            <span className="ai-row-sub" style={{ minWidth: 48, textAlign: 'right' }}>System</span>
            <input
              style={{ font: 'inherit', fontSize: 13, padding: '6px 12px', borderRadius: 7, border: '1px solid var(--field-border)', background: 'var(--field)', color: 'var(--text)', width: 90, outline: 'none' }}
              value={systemLabel}
              maxLength={20}
              onChange={e => { void update({ system_label: e.target.value }) }}
            />
          </div>
        </div>
      </div>
    </>
  )
}
