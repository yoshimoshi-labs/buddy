import { createContext, useContext, useEffect, useState, useCallback } from 'react'
import { invoke } from '@tauri-apps/api/core'

export interface SettingsData {
  selected_apps: string[]
  confirmed_model: string
  preview_model: string
  allow_preview: boolean
  onboarding_complete: boolean
  custom_models: unknown[]
  plugin_render: string
  auto_export: boolean
  default_plugin_id: string | null
  allow_editing: boolean
  transcript_variant: 'toolbar' | 'minimal'
  disabled_plugins: string[]
  use_keychain: boolean
}

interface SettingsContextValue {
  settings: SettingsData | null
  refresh: () => Promise<void>
  update: (patch: Partial<SettingsData>) => Promise<void>
}

const SettingsContext = createContext<SettingsContextValue | null>(null)

export function SettingsProvider({ children }: { children: React.ReactNode }) {
  const [settings, setSettings] = useState<SettingsData | null>(null)

  const refresh = useCallback(async () => {
    setSettings(await invoke<SettingsData>('get_settings'))
  }, [])

  const update = useCallback(async (patch: Partial<SettingsData>) => {
    setSettings(prev => {
      if (!prev) return prev
      const next = { ...prev, ...patch }
      void invoke('save_settings', { newSettings: next })
        .then(refresh)
        .catch(() => refresh())
      return next
    })
  }, [refresh])

  useEffect(() => { refresh() }, [refresh])

  return (
    <SettingsContext.Provider value={{ settings, refresh, update }}>
      {children}
    </SettingsContext.Provider>
  )
}

export function useSettings(): SettingsContextValue {
  const ctx = useContext(SettingsContext)
  if (!ctx) throw new Error('useSettings must be used within SettingsProvider')
  return ctx
}
