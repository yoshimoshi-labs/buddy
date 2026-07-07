import { useState } from 'react'
import { invoke } from '@tauri-apps/api/core'
import { open as openDialog } from '@tauri-apps/plugin-dialog'

interface SettingsData {
  auto_export: boolean
  [key: string]: unknown
}

interface Props {
  settings: SettingsData | null
  onSettingsChange: (s: SettingsData) => void
  onToast: (msg: string) => void
}

export default function StorageSection({ settings, onSettingsChange, onToast }: Props) {
  const [storageChoice, setStorageChoice] = useState<'documents' | 'icloud' | 'custom'>('documents')
  const [customFolder, setCustomFolder] = useState<string | null>(null)

  const storageLabel =
    storageChoice === 'documents'
      ? '~/Documents/Buddy'
      : storageChoice === 'icloud'
      ? 'iCloud Drive › Buddy'
      : customFolder ?? 'Custom folder'

  async function handleChooseFolder() {
    try {
      const folder = await openDialog({ directory: true, multiple: false })
      if (folder && typeof folder === 'string') {
        setCustomFolder(folder)
        setStorageChoice('custom')
      }
    } catch (e) {
      onToast(String(e))
    }
  }

  async function handleToggleAutoExport() {
    if (!settings) return
    try {
      const updated = { ...settings, auto_export: !settings.auto_export }
      await invoke('save_settings', { newSettings: updated })
      onSettingsChange(updated as SettingsData)
    } catch (e) {
      onToast(String(e))
    }
  }

  return (
    <div className="anim">
      <div className="settings-card storage-row">
        <span className="storage-label">Save transcripts to</span>
        <div className="settings-flex-gap" />
        <select
          className="storage-select"
          value={storageChoice}
          onChange={async e => {
            const val = e.target.value as typeof storageChoice
            if (val === 'custom') {
              await handleChooseFolder()
            } else {
              setStorageChoice(val)
            }
          }}
        >
          <option value="documents">~/Documents/Buddy</option>
          <option value="icloud">iCloud Drive › Buddy</option>
          <option value="custom">
            {storageChoice === 'custom' && customFolder ? customFolder : 'Choose folder…'}
          </option>
        </select>
      </div>
      <div className="settings-card storage-row" style={{ marginTop: 1 }}>
        <div style={{ display: 'flex', flexDirection: 'column', gap: 2 }}>
          <span className="storage-label">Auto Export</span>
          <span className="ai-row-sub">Automatically save transcript and LLM responses when recording stops</span>
        </div>
        <div className="settings-flex-gap" />
        <button
          className={`toggle-switch${settings?.auto_export ? ' toggle-switch--on' : ''}`}
          role="switch"
          aria-checked={settings?.auto_export ?? false}
          onClick={handleToggleAutoExport}
        />
      </div>
      <p className="storage-hint">
        {settings?.auto_export
          ? 'Transcripts are auto-saved to ~/Documents/Buddy when recording stops.'
          : 'Transcripts are only saved when you click Export. Nothing leaves your Mac unless you choose to.'}
      </p>
      <p className="storage-hint" style={{ display: 'none' }}>{storageLabel}</p>
    </div>
  )
}
