import { useState } from 'react'
import { invoke } from '@tauri-apps/api/core'

export interface PluginConfig {
  id: string
  name: string
  provider: string
  model: string
  template: string
}

interface Props {
  plugins: PluginConfig[]
  disabledPlugins: string[]
  defaultPluginId: string | null
  onPluginsChange: (plugins: PluginConfig[]) => void
  onToggle: (id: string) => void
  onSetDefault: (id: string | null) => void
  onToast: (msg: string) => void
}

const emptyPlugin: PluginConfig = {
  id: '',
  name: '',
  provider: 'anthropic',
  model: 'claude-sonnet-4-6',
  template: '{{selection}}',
}

function PluginForm({ plugin, onChange, onCancel, onSave, isBuiltin, saving }: {
  plugin: PluginConfig
  onChange: (p: PluginConfig) => void
  onCancel: () => void
  onSave: () => void
  isBuiltin: boolean
  saving: boolean
}) {
  return (
    <div className="plugin-form">
      {!isBuiltin && (
        <div className="plugin-form-row">
          <label className="plugin-form-label">ID</label>
          <input className="plugin-form-input" value={plugin.id}
            onChange={e => onChange({ ...plugin, id: e.target.value })} />
        </div>
      )}
      <div className="plugin-form-row">
        <label className="plugin-form-label">Name</label>
        <input className="plugin-form-input" value={plugin.name}
          onChange={e => onChange({ ...plugin, name: e.target.value })} />
      </div>
      <div className="plugin-form-row">
        <label className="plugin-form-label">Provider</label>
        <select className="storage-select" value={plugin.provider}
          onChange={e => onChange({ ...plugin, provider: e.target.value })}>
          <option value="anthropic">Anthropic</option>
          <option value="openai">OpenAI</option>
          <option value="gemini">Gemini</option>
          <option value="ollama">Ollama (local)</option>
        </select>
      </div>
      <div className="plugin-form-row">
        <label className="plugin-form-label">Model</label>
        <input className="plugin-form-input" value={plugin.model}
          onChange={e => onChange({ ...plugin, model: e.target.value })} />
      </div>
      {!isBuiltin && (
        <div className="plugin-form-row">
          <label className="plugin-form-label">Template</label>
          <input className="plugin-form-input" value={plugin.template}
            onChange={e => onChange({ ...plugin, template: e.target.value })} />
        </div>
      )}
      <div className="plugin-form-actions">
        <button className="sa-btn sa-btn--muted" onClick={onCancel}>Cancel</button>
        <button className="sa-btn" onClick={onSave} disabled={saving}>
          {saving ? 'Saving…' : 'Save'}
        </button>
      </div>
    </div>
  )
}

export default function PluginsSection({
  plugins,
  disabledPlugins,
  defaultPluginId,
  onPluginsChange,
  onToggle,
  onSetDefault,
  onToast,
}: Props) {
  const [editingPlugin, setEditingPlugin] = useState<PluginConfig | null>(null)
  const [showAddPlugin, setShowAddPlugin] = useState(false)
  const [newPlugin, setNewPlugin] = useState<PluginConfig>(emptyPlugin)
  const [pluginSaving, setPluginSaving] = useState(false)

  async function handleSavePlugin(plugin: PluginConfig) {
    if (!plugin.name.trim() || !plugin.id.trim()) {
      onToast('Plugin name and id are required.')
      return
    }
    setPluginSaving(true)
    try {
      await invoke('save_plugin', { plugin })
      const updated = await invoke<PluginConfig[]>('get_all_plugins')
      onPluginsChange(updated)
      setEditingPlugin(null)
      setShowAddPlugin(false)
      setNewPlugin(emptyPlugin)
      onToast('Plugin saved.')
    } catch (e) {
      onToast(String(e))
    } finally {
      setPluginSaving(false)
    }
  }

  async function handleDeletePlugin(pluginId: string) {
    try {
      await invoke('delete_plugin', { pluginId })
      const updated = await invoke<PluginConfig[]>('get_all_plugins')
      onPluginsChange(updated)
      onToast('Plugin deleted.')
    } catch (e) {
      onToast(String(e))
    }
  }

  return (
    <div className="anim">
      <div className="settings-card">
        {plugins.map((plugin, i) => {
          const isEnabled = !disabledPlugins.includes(plugin.id)
          const isBuiltin = plugin.id === 'custom'
          const isEditing = editingPlugin?.id === plugin.id

          if (isEditing && editingPlugin) {
            return (
              <div key={plugin.id} className={`plugin-row plugin-row--form${i > 0 ? ' plugin-row--divider' : ''}`}>
                <PluginForm
                  plugin={editingPlugin}
                  onChange={setEditingPlugin}
                  onCancel={() => setEditingPlugin(null)}
                  onSave={() => handleSavePlugin(editingPlugin)}
                  isBuiltin={isBuiltin}
                  saving={pluginSaving}
                />
              </div>
            )
          }

          return (
            <div key={plugin.id} className={`plugin-row${i > 0 ? ' plugin-row--divider' : ''}`}>
              <div className="plugin-info">
                <div className="plugin-name-row">
                  <span className="plugin-name">{plugin.name}</span>
                  <span className="plugin-provider-badge">{plugin.provider}</span>
                  {isBuiltin && <span className="plugin-builtin-badge">built-in</span>}
                </div>
                <span className="plugin-model">{plugin.model}</span>
              </div>
              <div className="plugin-actions" onClick={e => e.stopPropagation()}>
                <button className="sa-btn sa-btn--muted" onClick={() => setEditingPlugin(plugin)}>Edit</button>
                {!isBuiltin && (
                  <button className="sa-btn sa-btn--delete" onClick={() => handleDeletePlugin(plugin.id)}>Delete</button>
                )}
              </div>
              <button
                className={`toggle-switch${isEnabled ? ' toggle-switch--on' : ''}`}
                role="switch"
                aria-checked={isEnabled}
                onClick={() => onToggle(plugin.id)}
              />
            </div>
          )
        })}

        {showAddPlugin ? (
          <div className="plugin-row plugin-row--form plugin-row--divider">
            <PluginForm
              plugin={newPlugin}
              onChange={setNewPlugin}
              onCancel={() => { setShowAddPlugin(false); setNewPlugin(emptyPlugin) }}
              onSave={() => handleSavePlugin(newPlugin)}
              isBuiltin={false}
              saving={pluginSaving}
            />
          </div>
        ) : (
          <div className="plugin-row plugin-row--divider">
            <button className="sa-btn" style={{ width: '100%' }} onClick={() => setShowAddPlugin(true)}>
              + Add Plugin
            </button>
          </div>
        )}

        {plugins.length > 1 && (
          <div className="plugin-row plugin-row--divider">
            <div className="plugin-info">
              <span className="plugin-name">Default for "Ask…"</span>
              <span className="ai-row-sub">Provider used by the freeform ask bar</span>
            </div>
            <select
              className="storage-select"
              value={defaultPluginId ?? ''}
              onChange={e => onSetDefault(e.target.value || null)}
            >
              {plugins.map(p => (
                <option key={p.id} value={p.id}>{p.name}</option>
              ))}
            </select>
          </div>
        )}
      </div>
      <p className="storage-hint">
        Requires an API key for the plugin's provider — set it in the AI / LLM section above.
        Use <code>{'{{selection}}'}</code> in templates to insert the selected transcript text.
      </p>
    </div>
  )
}
