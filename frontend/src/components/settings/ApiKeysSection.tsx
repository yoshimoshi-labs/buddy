import { useState } from 'react'
import { invoke } from '@tauri-apps/api/core'

export interface ApiKeyStatus {
  anthropic: boolean
  gemini: boolean
  openai: boolean
}

interface KeyRowProps {
  label: string
  sub: string
  placeholder: string
  provider: 'anthropic' | 'gemini' | 'openai'
  isSet: boolean
  onToast: (msg: string) => void
  onStatusChange: (provider: 'anthropic' | 'gemini' | 'openai', isSet: boolean) => void
}

function KeyRow({ label, sub, placeholder, provider, isSet, onToast, onStatusChange }: KeyRowProps) {
  const [value, setValue] = useState('')
  const [saving, setSaving] = useState(false)

  async function handleSave() {
    setSaving(true)
    try {
      await invoke('set_api_key', { provider, key: value.trim() || null })
      onStatusChange(provider, value.trim().length > 0)
      setValue('')
      onToast(value.trim() ? 'API key saved.' : 'API key cleared.')
    } catch (e) {
      onToast(String(e))
    } finally {
      setSaving(false)
    }
  }

  return (
    <div className="ai-row-info" style={{ display: 'contents' }}>
      <div className="ai-row-info">
        <span className="ai-row-label">{label}</span>
        <span className="ai-row-sub">{sub}</span>
      </div>
      {isSet && !value && (
        <span className="ai-key-set-badge">● Set</span>
      )}
      <input
        className="ai-key-input"
        type="password"
        placeholder={isSet ? '(leave blank to keep current)' : placeholder}
        value={value}
        onChange={e => setValue(e.target.value)}
        onKeyDown={e => e.key === 'Enter' && handleSave()}
      />
      <button className="sa-btn" onClick={handleSave} disabled={saving}>
        {saving ? 'Saving…' : value.trim() ? 'Save' : isSet ? 'Clear' : 'Save'}
      </button>
    </div>
  )
}

interface Props {
  status: ApiKeyStatus
  pluginRender: string
  onSetPluginRender: (v: string) => void
  onToast: (msg: string) => void
  onStatusChange: (provider: 'anthropic' | 'gemini' | 'openai', isSet: boolean) => void
}

export default function ApiKeysSection({ status, pluginRender, onSetPluginRender, onToast, onStatusChange }: Props) {
  return (
    <div className="anim">
      <div className="settings-card">
        <div className="ai-row">
          <KeyRow
            label="Anthropic API Key"
            sub="Used by all Anthropic-powered plugins"
            placeholder="sk-ant-…"
            provider="anthropic"
            isSet={status.anthropic}
            onToast={onToast}
            onStatusChange={onStatusChange}
          />
        </div>
        <div className="ai-row ai-row--divider">
          <KeyRow
            label="Google Gemini API Key"
            sub="Used by all Gemini-powered plugins"
            placeholder="AIza…"
            provider="gemini"
            isSet={status.gemini}
            onToast={onToast}
            onStatusChange={onStatusChange}
          />
        </div>
        <div className="ai-row ai-row--divider">
          <KeyRow
            label="OpenAI API Key"
            sub="Used by all OpenAI-powered plugins"
            placeholder="sk-…"
            provider="openai"
            isSet={status.openai}
            onToast={onToast}
            onStatusChange={onStatusChange}
          />
        </div>
        <div className="ai-row ai-row--divider">
          <div className="ai-row-info">
            <span className="ai-row-label">Response display</span>
            <span className="ai-row-sub">Where LLM responses appear</span>
          </div>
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
      </div>
      <p className="storage-hint">
        Keys are stored in the macOS Keychain — never in a settings file on disk.
      </p>
    </div>
  )
}
