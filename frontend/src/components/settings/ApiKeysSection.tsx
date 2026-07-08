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

interface OllamaRowProps {
  currentEndpoint: string | null
  onToast: (msg: string) => void
  onEndpointChange: (endpoint: string | null) => void
}

function OllamaRow({ currentEndpoint, onToast, onEndpointChange }: OllamaRowProps) {
  const [value, setValue] = useState('')
  const [saving, setSaving] = useState(false)

  const displayEndpoint = currentEndpoint ?? 'http://localhost:11434'
  const isCustom = currentEndpoint !== null

  async function handleSave() {
    setSaving(true)
    try {
      const trimmed = value.trim() || null
      await invoke('set_ollama_endpoint', { endpoint: trimmed })
      onEndpointChange(trimmed)
      setValue('')
      onToast(trimmed ? 'Ollama endpoint saved.' : 'Ollama endpoint reset to default.')
    } catch (e) {
      onToast(String(e))
    } finally {
      setSaving(false)
    }
  }

  return (
    <div className="ai-row-info" style={{ display: 'contents' }}>
      <div className="ai-row-info">
        <span className="ai-row-label">Ollama Endpoint</span>
        <span className="ai-row-sub">Local Ollama server — default is http://localhost:11434</span>
      </div>
      {isCustom && !value && (
        <span className="ai-key-set-badge">● {displayEndpoint}</span>
      )}
      <input
        className="ai-key-input"
        type="text"
        placeholder={isCustom ? '(leave blank to reset to default)' : 'http://localhost:11434'}
        value={value}
        onChange={e => setValue(e.target.value)}
        onKeyDown={e => e.key === 'Enter' && handleSave()}
      />
      <button className="sa-btn" onClick={handleSave} disabled={saving}>
        {saving ? 'Saving…' : value.trim() ? 'Save' : isCustom ? 'Reset' : 'Save'}
      </button>
    </div>
  )
}

interface Props {
  status: ApiKeyStatus
  ollamaEndpoint: string | null
  useKeychain: boolean
  onToast: (msg: string) => void
  onStatusChange: (provider: 'anthropic' | 'gemini' | 'openai', isSet: boolean) => void
  onOllamaEndpointChange: (endpoint: string | null) => void
  onToggleKeychain: () => void
}

export default function ApiKeysSection({ status, ollamaEndpoint, useKeychain, onToast, onStatusChange, onOllamaEndpointChange, onToggleKeychain }: Props) {
  return (
    <div className="anim">
      <div className="settings-card">
        <div className="ai-row">
          <div className="ai-row-info">
            <span className="ai-row-label">Store keys in Keychain</span>
            <span className="ai-row-sub">When off, keys are stored in ~/.config/buddy/dev-secrets.json</span>
          </div>
          <button
            className={`toggle-switch${useKeychain ? ' toggle-switch--on' : ''}`}
            onClick={onToggleKeychain}
          />
        </div>
        <div className="ai-row ai-row--divider">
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
          <OllamaRow
            currentEndpoint={ollamaEndpoint}
            onToast={onToast}
            onEndpointChange={onOllamaEndpointChange}
          />
        </div>
      </div>
      {useKeychain ? (
        <p className="storage-hint">
          API keys are stored in the macOS Keychain — never in a settings file on disk.
          Ollama runs locally; no API key is required.
        </p>
      ) : (
        <p className="storage-hint">
          API keys are stored in ~/.config/buddy/dev-secrets.json (plain JSON, not encrypted).
          Ollama runs locally; no API key is required.
        </p>
      )}
    </div>
  )
}
