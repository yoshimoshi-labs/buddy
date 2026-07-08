import { useEffect, useState } from 'react'
import * as backend from '../lib/backend'
import type { PluginConfig } from '../plugins/types'
import { useSettings } from './useSettings'

/** Plugin list + render preference. Refetches plugins on window focus so
 *  hand-edits to plugins.json show up without a restart. The render
 *  preference comes from the shared settings context. */
export function usePluginConfig() {
  const { settings } = useSettings()
  const [plugins, setPlugins] = useState<PluginConfig[]>([])

  const pluginRender: 'inline' | 'panel' = settings?.plugin_render === 'panel' ? 'panel' : 'inline'

  useEffect(() => {
    const fetchPlugins = () => {
      backend.getPlugins().then(setPlugins).catch(() => {})
    }
    fetchPlugins()

    window.addEventListener('focus', fetchPlugins)
    return () => {
      window.removeEventListener('focus', fetchPlugins)
    }
  }, [])

  return { plugins, pluginRender }
}
