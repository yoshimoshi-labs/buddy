import { createContext, useContext, useEffect, useState, useCallback } from 'react'
import * as backend from '../lib/backend'
import type { SettingsData } from '../lib/backend'

export type { SettingsData } from '../lib/backend'

interface SettingsContextValue {
  settings: SettingsData | null
  refresh: () => Promise<void>
  update: (patch: Partial<SettingsData>) => Promise<void>
}

const SettingsContext = createContext<SettingsContextValue | null>(null)

export function SettingsProvider({ children }: { children: React.ReactNode }) {
  const [settings, setSettings] = useState<SettingsData | null>(null)

  const refresh = useCallback(async () => {
    setSettings(await backend.getSettings())
  }, [])

  const update = useCallback(async (patch: Partial<SettingsData>) => {
    setSettings(prev => {
      if (!prev) return prev
      const next = { ...prev, ...patch }
      void backend.saveSettings(next)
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
